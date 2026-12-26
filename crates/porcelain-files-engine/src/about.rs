//! What is known about one thing, and what everyone may do with it, for the window that shows that.

use std::collections::HashSet;
use std::ffi::{CStr, CString};
use std::fs;
use std::os::fd::{AsFd, AsRawFd as _, OwnedFd};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rustix::fs::{
    AtFlags, CWD, Dir, FileType, Mode, OFlags, StatxAttributes, StatxFlags, chmod, chownat, fstat,
    open, openat, statfs, statx,
};
use rustix::fs::{Gid, Uid};
use rustix::io::Errno;
use serde::{Deserialize, Serialize};

use crate::list::Kind;
use crate::person::person;
use crate::sys::{EXFAT, FAT, Id};
use crate::{Control, Fault, wire};

/// Often enough to see it grow.
const TELL: Duration = Duration::from_millis(100); // not a design value
/// Folders in folders, each of which stays open while it is worked on.
const DEEPEST: usize = 400;

/// Reading, writing and executing for the owner, the group and all others.
pub const RIGHTS: u32 = 0o777;
/// Everyone's right to write.
pub const WRITE: u32 = 0o222;
const EXECUTE: u32 = 0o111;
const OWNER: u32 = 0o700;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct About {
    pub kind: Kind,
    pub size: u64,
    pub on_disk: u64,
    /// These are in seconds since 1970. Not every disk keeps the first one.
    pub created: Option<i64>,
    pub changed: i64,
    pub opened: i64,
    /// The disk only keeps the day of the last one.
    pub opened_day: bool,
    /// The last 12 bits, like 0o644.
    pub mode: u32,
    pub owner: u32,
    pub group: u32,
    /// The disk keeps rights for each file. FAT and exFAT don't.
    pub keeps_rights: bool,
    /// Where a link leads. What else is known is about the link itself.
    #[serde(with = "wire::maybe_path")]
    pub leads_to: Option<PathBuf>,
    id: Id,
}

impl About {
    pub fn id(&self) -> Id {
        self.id
    }

    /// Whether this is about the same thing, whatever it is called now.
    pub fn is_same(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

pub fn about(path: &Path) -> Result<About, Fault> {
    let meta = fs::symlink_metadata(path)?;
    let leads_to = meta.is_symlink().then(|| fs::read_link(path)).transpose()?;
    let kind = match (&leads_to, fs::metadata(path)) {
        (Some(_), Ok(to)) if to.is_dir() => Kind::FolderLink,
        (Some(_), Ok(_)) => Kind::FileLink,
        (Some(_), Err(_)) => Kind::BrokenLink,
        _ if meta.is_dir() => Kind::Folder,
        _ if meta.is_file() => Kind::File,
        _ => Kind::Other,
    };
    // A link may lead to another disk; the folder it is in doesn't.
    let on = if leads_to.is_some() {
        path.parent().unwrap_or(path)
    } else {
        path
    };
    let disk = statfs(on)?.f_type as u32;
    let created = meta.created().ok();
    let created = created.and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok());
    Ok(About {
        kind,
        size: meta.size(),
        on_disk: meta.blocks() * 512,
        created: created.map(|time| time.as_secs() as i64),
        changed: meta.mtime(),
        opened: meta.atime(),
        opened_day: disk == FAT,
        mode: meta.mode() & 0o7777,
        owner: meta.uid(),
        group: meta.gid(),
        keeps_rights: ![FAT, EXFAT].contains(&disk),
        leads_to,
        id: Id::of(&meta),
    })
}

// ---- How much is in folders

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Count {
    /// Inside, without what was asked about itself.
    pub files: u64,
    pub folders: u64,
    /// Of all of it.
    pub size: u64,
    pub on_disk: u64,
    /// Folders that we may not look into.
    pub closed: u64,
}

/// Counts what these are and what is in them, and tells now and then how far it is. Links aren't
/// followed, and what else is mounted in there isn't part of it.
pub fn count(
    paths: &[PathBuf],
    control: &Control,
    mut tell: impl FnMut(&Count),
) -> Result<Count, Fault> {
    let mut count = Count::default();
    // Files with several names take their room only once.
    let mut twice = HashSet::new();
    let mut folders = Vec::new();
    let mut told = Instant::now();
    let flags = AtFlags::SYMLINK_NOFOLLOW | AtFlags::NO_AUTOMOUNT;
    let mask = StatxFlags::BASIC_STATS;
    let mut add = |count: &mut Count, about: &rustix::fs::Statx| {
        let is_folder = FileType::from_raw_mode(about.stx_mode.into()) == FileType::Directory;
        let id = (about.stx_dev_major, about.stx_dev_minor, about.stx_ino);
        if is_folder || about.stx_nlink < 2 || twice.insert(id) {
            count.on_disk += about.stx_blocks * 512;
        }
        if !is_folder {
            count.size += about.stx_size;
        }
        is_folder
    };
    for path in paths {
        let about = statx(CWD, path, flags, mask)?;
        if add(&mut count, &about) {
            folders.push(path.clone());
        }
    }
    while let Some(path) = folders.pop() {
        let flags_open = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let opened = open(&path, flags_open, Mode::empty());
        let Ok(names) = opened.and_then(Dir::new) else {
            count.closed += 1;
            continue;
        };
        let mut names = names;
        while let Some(Ok(entry)) = names.read() {
            control.check()?;
            let name = entry.file_name();
            if name == c"." || name == c".." {
                continue;
            }
            // Gone meanwhile.
            let Ok(about) = statx(names.fd()?, name, flags, mask) else {
                continue;
            };
            let mounted = about.stx_attributes.contains(StatxAttributes::MOUNT_ROOT);
            if FileType::from_raw_mode(about.stx_mode.into()) == FileType::Directory {
                count.folders += 1;
                if mounted {
                    continue;
                }
            } else {
                count.files += 1;
            }
            if add(&mut count, &about) {
                use std::os::unix::ffi::OsStrExt as _;
                let name = std::ffi::OsStr::from_bytes(name.to_bytes());
                folders.push(path.join(name));
            }
            if told.elapsed() > TELL {
                told = Instant::now();
                tell(&count);
            }
        }
    }
    Ok(count)
}

// ---- Who may do what

/// Holds the thing itself, so that a name that leads elsewhere a moment later changes nothing.
fn hold(at: impl AsFd, name: &CStr) -> Result<(OwnedFd, rustix::fs::Stat), Fault> {
    let flags = OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let held = openat(at, name, flags, Mode::empty())?;
    let about = fstat(&held)?;
    Ok((held, about))
}

fn change(held: &OwnedFd, mode: u32) -> Result<(), Errno> {
    // Linux changes no rights through what is only held, but does through its name there.
    let name = format!("/proc/self/fd/{}", held.as_raw_fd());
    chmod(name, Mode::from_raw_mode(mode))
}

fn c_name(path: &Path) -> Result<CString, Fault> {
    use std::os::unix::ffi::OsStrExt as _;
    CString::new(path.as_os_str().as_bytes()).map_err(|_| Fault::BadName)
}

/// Gives it these rights, if it still is what someone looked at.
pub fn set_rights(path: &Path, seen: &About, mode: u32) -> Result<(), Fault> {
    let (held, now) = hold(CWD, &c_name(path)?)?;
    if Id::new(now.st_dev, now.st_ino) != seen.id {
        return Err(Fault::Changed);
    }
    if FileType::from_raw_mode(now.st_mode) == FileType::Symlink {
        return Err(Fault::NotAFile);
    }
    Ok(change(&held, mode & 0o7777)?)
}

/// Gives it to someone else. Linux takes away what let it run as its owner.
pub fn set_owner(path: &Path, seen: &About, user: u32, group: u32) -> Result<(), Fault> {
    let (held, now) = hold(CWD, &c_name(path)?)?;
    if Id::new(now.st_dev, now.st_ino) != seen.id {
        return Err(Fault::Changed);
    }
    Ok(own(&held, user, group)?)
}

/// The same for all that is in a folder. Says how many didn't work. A file that also has a name
/// somewhere else is left alone.
pub fn set_owner_inside(
    folder: &Path,
    seen: &About,
    user: u32,
    group: u32,
    control: &Control,
) -> Result<u64, Fault> {
    let (held, now) = hold(CWD, &c_name(folder)?)?;
    if Id::new(now.st_dev, now.st_ino) != seen.id {
        return Err(Fault::Changed);
    }
    let mut failed = 0;
    own_inside(&held, user, group, 0, control, &mut failed)?;
    Ok(failed)
}

fn own(held: &OwnedFd, user: u32, group: u32) -> Result<(), Errno> {
    let (user, group) = (Uid::from_raw(user), Gid::from_raw(group));
    chownat(held, c"", Some(user), Some(group), AtFlags::EMPTY_PATH)
}

fn own_inside(
    held: &OwnedFd,
    user: u32,
    group: u32,
    depth: usize,
    control: &Control,
    failed: &mut u64,
) -> Result<(), Fault> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let opened = openat(held, c".", flags, Mode::empty());
    let (Ok(folder), true) = (opened, depth < DEEPEST) else {
        *failed += 1;
        return Ok(());
    };
    for entry in Dir::read_from(&folder)? {
        control.check()?;
        let Ok(entry) = entry else {
            *failed += 1;
            break;
        };
        let name = entry.file_name();
        if name == c"." || name == c".." {
            continue;
        }
        let (inner, about) = match hold(&folder, name) {
            Ok(held) => held,
            Err(Fault::Gone) => continue,
            Err(_) => {
                *failed += 1;
                continue;
            }
        };
        let is_folder = FileType::from_raw_mode(about.st_mode) == FileType::Directory;
        if is_folder && is_another_disk(&inner) {
            continue;
        }
        if is_folder {
            own_inside(&inner, user, group, depth + 1, control, failed)?;
        }
        let elsewhere = !is_folder && about.st_nlink > 1;
        if elsewhere || own(&inner, user, group).is_err() {
            *failed += 1;
        }
    }
    Ok(())
}

/// Makes it one that can only be read, or that its owner can change again. Sticks with FAT only know
/// both for everyone at once.
pub fn set_read_only(path: &Path, seen: &About, on: bool, before: u32) -> Result<(), Fault> {
    if on {
        return set_rights(path, seen, seen.mode & !WRITE);
    }
    // As it was, if that is known.
    let was = if before & WRITE == 0 {
        0o200
    } else {
        before & WRITE
    };
    let mut result = Err(Fault::NotAllowed);
    for write in [was, WRITE, 0o220] {
        result = set_rights(path, seen, seen.mode | write);
        if !matches!(result, Err(Fault::NotAllowed)) {
            break;
        }
    }
    result
}

/// Gives all that is in a folder the same rights. A file can only be executed if anyone could execute
/// it before. Says how many didn't work.
pub fn set_rights_inside(
    folder: &Path,
    seen: &About,
    mode: u32,
    control: &Control,
) -> Result<u64, Fault> {
    let name = c_name(folder)?;
    let (held, now) = hold(CWD, &name)?;
    if Id::new(now.st_dev, now.st_ino) != seen.id {
        return Err(Fault::Changed);
    }
    let mut failed = 0;
    inside(
        &held,
        now.st_mode,
        None,
        mode & RIGHTS,
        0,
        control,
        &mut failed,
    )?;
    Ok(failed)
}

/// `after` is what the folder itself gets once all in it is done: without the right to look into it,
/// nothing in it could be reached.
fn inside(
    held: &OwnedFd,
    now: u32,
    after: Option<u32>,
    mode: u32,
    depth: usize,
    control: &Control,
    failed: &mut u64,
) -> Result<(), Fault> {
    let now = now & 0o7777;
    let opens = now & OWNER == OWNER || change(held, now | OWNER).is_ok();
    let result = if opens && depth < DEEPEST {
        all_in(held, mode, depth, control, failed)
    } else {
        *failed += 1;
        Ok(())
    };
    let last = match (&result, after) {
        // Stopped: as it was.
        (Ok(()), Some(after)) => after,
        _ => now,
    };
    if (last != now || now & OWNER != OWNER) && change(held, last).is_err() {
        *failed += 1;
    }
    result
}

fn all_in(
    held: &OwnedFd,
    mode: u32,
    depth: usize,
    control: &Control,
    failed: &mut u64,
) -> Result<(), Fault> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let Ok(folder) = openat(held, c".", flags, Mode::empty()) else {
        *failed += 1;
        return Ok(());
    };
    for entry in Dir::read_from(&folder)? {
        control.check()?;
        let Ok(entry) = entry else {
            *failed += 1;
            break;
        };
        let name = entry.file_name();
        if name == c"." || name == c".." {
            continue;
        }
        let (inner, about) = match hold(&folder, name) {
            Ok(held) => held,
            Err(Fault::Gone) => continue,
            Err(_) => {
                *failed += 1;
                continue;
            }
        };
        let now = about.st_mode;
        // Rights that aren't shown stay as they are.
        let rest = now & 0o7000;
        match FileType::from_raw_mode(now) {
            FileType::Directory if is_another_disk(&inner) => {}
            FileType::Directory => {
                let after = Some(rest | mode);
                inside(&inner, now, after, mode, depth + 1, control, failed)?;
            }
            FileType::RegularFile => {
                let no_program = now & EXECUTE == 0;
                let mode = if no_program { mode & !EXECUTE } else { mode };
                // Root would change it where nobody looks.
                if person().is_some() && about.st_nlink > 1 {
                    *failed += 1;
                    continue;
                }
                if now & 0o7777 != rest | mode && change(&inner, rest | mode).is_err() {
                    *failed += 1;
                }
            }
            // A link has none of its own, and the rest isn't anyone's file.
            _ => {}
        }
    }
    Ok(())
}

fn is_another_disk(held: &OwnedFd) -> bool {
    let about = statx(held, c"", AtFlags::EMPTY_PATH, StatxFlags::empty());
    about.is_ok_and(|about| about.stx_attributes.contains(StatxAttributes::MOUNT_ROOT))
}
