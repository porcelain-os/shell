//! The few things asked of the system directly.

use std::ffi::CString;
use std::fs::{self, File, FileType, Metadata};
use std::io;
use std::os::fd::{AsFd, AsRawFd as _, OwnedFd};
use std::os::unix::fs::{
    DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _,
};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rustix::fs::{AtFlags, CWD, Dir, Mode, OFlags, RenameFlags, openat, renameat_with, unlinkat};
use rustix::io::Errno;

use crate::fault::Fault;

/// Which file it is, whatever it is called.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Id {
    device: u64,
    number: u64,
}

impl Id {
    pub fn of(meta: &Metadata) -> Self {
        Self {
            device: meta.dev(),
            number: meta.ino(),
        }
    }

    /// Of the thing itself, not of what a link leads to.
    pub fn at(path: &Path) -> io::Result<Self> {
        Ok(Self::of(&fs::symlink_metadata(path)?))
    }
}

/// To know a thing again later, for undo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mark {
    id: Id,
    kind: FileType,
    size: u64,
    /// In seconds.
    modified: i64,
}

impl Mark {
    pub fn at(path: &Path) -> io::Result<Self> {
        let meta = fs::symlink_metadata(path)?;
        Ok(Self {
            id: Id::of(&meta),
            kind: meta.file_type(),
            size: meta.size(),
            modified: meta.mtime(),
        })
    }

    /// Whether `path` still is it. A file keeps its number when it is written to, but gets a new
    /// one on its way to another disk and back, or on a stick that was pulled out: then its size
    /// and time tell, the time to 2 seconds, as sticks keep it. For a folder, whose time changes with what is in it, the name is enough.
    pub fn is_still_at(&self, path: &Path) -> io::Result<bool> {
        let now = Self::at(path)?;
        let same = now.size == self.size && now.modified.abs_diff(self.modified) <= 2;
        Ok(now.kind == self.kind && (now.id == self.id || same || now.kind.is_dir()))
    }
}

/// Changes whenever the file does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    size: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl Stamp {
    pub fn of(meta: &Metadata) -> Self {
        Self {
            size: meta.size(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            changed: (meta.ctime(), meta.ctime_nsec()),
        }
    }
}

/// Missing in `libc`.
const F_SETSIG: libc::c_int = 10;

/// Nobody has the file open for writing, and as long as this is held, nobody gets to. Without it, a
/// program that only paused could write on into a file that has gone.
pub struct Held(#[expect(dead_code, reason = "closing it lets go")] Option<File>);

impl Held {
    const FIRST_WAIT: Duration = Duration::from_millis(5); // not a design value
    /// All waits together come to a little more than this.
    const LONGEST_WAIT: Duration = Duration::from_millis(500); // not a design value

    pub fn take(path: &Path, meta: &Metadata) -> Result<Self, Fault> {
        if !meta.is_file() {
            return Ok(Self(None));
        }
        let mut options = File::options();
        options
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        let file = options.open(path)?;
        // SAFETY: plain numbers for a file that is open.
        let ask = |what, value: libc::c_int| unsafe { libc::fcntl(file.as_raw_fd(), what, value) };
        // Whoever wants to write meanwhile waits, and we are sent a signal, which would end us if
        // it weren't one that is ignored.
        if ask(F_SETSIG, libc::SIGURG) != 0 {
            return Ok(Self(Some(file)));
        }
        let mut wait = Self::FIRST_WAIT;
        while ask(libc::F_SETLEASE, libc::F_RDLCK) != 0 {
            match Errno::from_io_error(&io::Error::last_os_error()) {
                // Many are done in a moment. A program that is just being started also has all our
                // files for a blink, which takes longer when there is a lot to do.
                Some(Errno::AGAIN) if wait < Self::LONGEST_WAIT => {
                    std::thread::sleep(wait);
                    wait *= 2;
                }
                Some(Errno::AGAIN) => return Err(Fault::InUse),
                // Someone else's file, or a disk that can't tell.
                _ => break,
            }
        }
        Ok(Self(Some(file)))
    }
}

/// Gives `from` the name `to`, unless something has it. The system checks and does it in one step.
pub fn place(from: &Path, to: &Path) -> io::Result<()> {
    match renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
        // Some disks don't know how to check.
        Err(Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP) => place_by_hand(from, to),
        result => Ok(result?),
    }
}

/// Takes the name with something empty of ours first, which fails if anyone has it, and replaces
/// that.
fn place_by_hand(from: &Path, to: &Path) -> io::Result<()> {
    if fs::symlink_metadata(from)?.is_dir() {
        fs::DirBuilder::new().mode(0o700).create(to)?;
        // Works only while it is still empty.
        return fs::rename(from, to).inspect_err(|_| {
            let _ = fs::remove_dir(to);
        });
    }
    let ours = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(to)?;
    let ours = Id::of(&ours.metadata()?);
    let still_ours =
        || fs::symlink_metadata(to).is_ok_and(|meta| Id::of(&meta) == ours && meta.len() == 0);
    if !still_ours() {
        return Err(Errno::EXIST.into());
    }
    fs::rename(from, to).inspect_err(|_| {
        if still_ours() {
            let _ = fs::remove_file(to);
        }
    })
}

/// Whether we may add to and take from this folder.
pub fn may_change(folder: &Path) -> bool {
    use rustix::fs::{Access, access};
    access(folder, Access::WRITE_OK | Access::EXEC_OK).is_ok()
}

/// Whether `inner` is `outer` or somewhere in it. `inner` has to be a folder that is there.
pub fn is_in(inner: &Path, outer: Id) -> io::Result<bool> {
    let inner = fs::canonicalize(inner)?;
    for folder in inner.ancestors() {
        if Id::at(folder)? == outer {
            return Ok(true);
        }
    }
    Ok(false)
}

pub const FAT: u32 = 0x4d44;
pub const EXFAT: u32 = 0x2011_bab0;
const NTFS3: u32 = 0x7366_746e;

/// What the disk calls itself, or 0.
pub fn kind_of_disk(on_it: impl AsFd) -> u32 {
    rustix::fs::fstatfs(on_it).map_or(0, |stat| stat.f_type as u32)
}

/// Whether empty stretches of a file take no room there. The others fill them with zeros in one
/// go, which can take minutes, can't be stopped and doesn't say how far it is.
pub fn leaves_out(disk: &File) -> bool {
    !matches!(kind_of_disk(disk), FAT | EXFAT | NTFS3)
}

/// How much of a file is empty stretches, about.
pub fn empty(meta: &Metadata) -> u64 {
    meta.len().saturating_sub(meta.blocks() * 512)
}

/// Waits until the disk of this folder has all that was written to it, and fails if it doesn't.
pub fn safe_on_disk(folder: &File) -> io::Result<()> {
    let ask = || match rustix::fs::fsync(folder) {
        // Not something every disk can be asked.
        Err(Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP) => Ok(()),
        result => result,
    };
    // `syncfs` writes out everything, but on some disks (exFAT) it says that all is well even when
    // the stick was pulled out. The folder's own answer goes all the way to the disk, before for
    // what was noted down so far, and after because the disk has to be there still.
    ask()?;
    rustix::fs::syncfs(folder)?;
    ask()?;
    Ok(())
}

/// Removes it and all that is in it, for good. Links are removed, not what they lead to.
pub fn remove(path: &Path) -> io::Result<()> {
    let meta = match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        meta => meta?,
    };
    if !meta.is_dir() {
        return fs::remove_file(path);
    }
    let mut tries = 0;
    loop {
        let Err(error) = remove_folder(path) else {
            return Ok(());
        };
        tries += 1;
        match Errno::from_io_error(&error) {
            _ if tries == 50 => return Err(error),
            // Folders that can only be read hold on to what is in them.
            Some(Errno::ACCESS | Errno::PERM) if tries == 1 => unlock(path)?,
            // NTFS leaves some out of a big folder's list while others go from it, and has too
            // little room to work with when it is full. Each time there is less in it.
            Some(Errno::NOTEMPTY | Errno::NOSPC) => {}
            _ => return Err(error),
        }
    }
}

/// A folder that is being emptied.
struct Level {
    name: CString,
    id: (u64, u64),
    /// The folders in it that still have to go.
    left: Vec<CString>,
}

/// Like `fs::remove_dir_all`, which keeps a file open for every folder in a folder: that fails for
/// very deep ones, and meanwhile the whole program can't open anything. This has three open at most.
/// It goes from folder to folder without their paths, so nobody can lead it elsewhere with a link.
fn remove_folder(path: &Path) -> io::Result<()> {
    let id = |folder: &OwnedFd| -> io::Result<(u64, u64)> {
        let stat = rustix::fs::fstat(folder)?;
        Ok((stat.st_dev as u64, stat.st_ino))
    };
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut here = openat(CWD, path, flags, Mode::empty())?;
    let mut levels = vec![Level {
        name: CString::default(),
        id: id(&here)?,
        left: remove_files(&here)?,
    }];
    while let Some(level) = levels.last_mut() {
        if let Some(name) = level.left.pop() {
            let next = match openat(&here, &name, flags, Mode::empty()) {
                Err(Errno::NOENT) => continue,
                // It isn't a folder anymore.
                Err(Errno::LOOP | Errno::NOTDIR) => {
                    unlinkat(&here, &name, AtFlags::empty())?;
                    continue;
                }
                next => next?,
            };
            levels.push(Level {
                name,
                id: id(&next)?,
                left: remove_files(&next)?,
            });
            here = next;
            continue;
        }
        let empty = levels.pop();
        let (Some(empty), Some(around)) = (empty, levels.last()) else {
            break;
        };
        let up = openat(&here, "..", flags, Mode::empty())?;
        if id(&up)? != around.id {
            // Someone moved it meanwhile, or this disk gives new numbers each time.
            return fs::remove_dir_all(path);
        }
        match unlinkat(&up, &empty.name, AtFlags::REMOVEDIR) {
            Err(Errno::NOENT) => {}
            result => result?,
        }
        here = up;
    }
    fs::remove_dir(path)
}

/// Removes all from a folder but the folders in it, and says which those are.
fn remove_files(folder: &OwnedFd) -> io::Result<Vec<CString>> {
    let mut folders = Vec::new();
    for entry in Dir::read_from(folder)? {
        let entry = entry?;
        let name = entry.file_name();
        if name == c"." || name == c".." {
            continue;
        }
        let is_folder = match entry.file_type() {
            // Not every disk says it right away.
            rustix::fs::FileType::Unknown => {
                match rustix::fs::statat(folder, name, AtFlags::SYMLINK_NOFOLLOW) {
                    Err(Errno::NOENT) => continue,
                    stat => rustix::fs::FileType::from_raw_mode(stat?.st_mode).is_dir(),
                }
            }
            kind => kind.is_dir(),
        };
        if is_folder {
            folders.push(name.to_owned());
            continue;
        }
        match unlinkat(folder, name, AtFlags::empty()) {
            Err(Errno::NOENT) => {}
            result => result?,
        }
    }
    Ok(folders)
}

fn unlock(folder: &Path) -> io::Result<()> {
    let mut waiting = vec![folder.to_path_buf()];
    while let Some(folder) = waiting.pop() {
        let mode = fs::symlink_metadata(&folder)?.permissions().mode();
        if mode & 0o700 != 0o700 {
            fs::set_permissions(&folder, fs::Permissions::from_mode(mode | 0o700))?;
        }
        for entry in fs::read_dir(&folder)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                waiting.push(entry.path());
            }
        }
    }
    Ok(())
}

pub fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|home| home.is_absolute())
}

/// `$XDG_..._HOME`, or its usual place in the home folder.
pub fn xdg(name: &str, usual: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| Some(home()?.join(usual)))
}
