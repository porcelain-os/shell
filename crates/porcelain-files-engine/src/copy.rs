//! Copies one thing, with all that is in it, to a place where nothing is yet.

use std::ffi::OsString;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::os::fd::AsRawFd as _;
use std::os::unix::fs::{
    DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _,
};
use std::path::Path;

use rustix::fs::{AtFlags, CWD, OFlags, SeekFrom, Timespec, Timestamps};
use rustix::io::Errno;

use crate::job::Teller;
use crate::person::Owner;
use crate::space::Space;
use crate::sys::{self, Held, Stamp};
use crate::{Fault, OnProblem, Problem};

/// Copied at once. Stopping waits for this much at most.
const PIECE: u64 = 8 << 20;
/// Folders in each other. Each takes room in memory until it is done.
const DEEPEST: usize = 500;
/// The most a file on FAT can hold.
const FAT_MOST: u64 = u32::MAX as u64;

/// What was copied and how it was then, to remove the original after a move.
pub struct Taken {
    name: OsString,
    stamp: Stamp,
    /// For a folder.
    inside: Option<Vec<Taken>>,
}

/// One run of copying, to one disk.
pub struct Copier<'a, 'b> {
    pub teller: &'a mut Teller<'b>,
    pub space: &'a mut Space,
    pub problems: &'a mut Vec<Problem>,
    /// The other side is another disk.
    pub other_disk: bool,
    /// The disk can share the content, so that a copy takes no time and no room.
    pub shares: &'a mut bool,
    /// The disk can leave out empty stretches.
    pub leaves_out: bool,
    /// Something was left out.
    pub missed: bool,
    /// How many folders in we are.
    pub depth: usize,
    pub owner: Owner,
}

impl Copier<'_, '_> {
    /// Never touches a `to` that is there already. When this fails, nothing of it is left, except
    /// when everything ends: then the whole piece goes, which is up to the caller.
    pub fn copy(&mut self, from: &Path, to: &Path) -> Result<Taken, Fault> {
        self.teller.at(from);
        self.teller.check()?;
        let meta = fs::symlink_metadata(from).map_err(reading)?;
        let kind = meta.file_type();
        let name = from.file_name().unwrap_or_default().to_owned();
        let (stamp, inside) = if kind.is_dir() {
            if self.depth == DEEPEST {
                return Err(Fault::TooDeep);
            }
            self.depth += 1;
            let inside = self.folder(from, to, &meta);
            self.depth -= 1;
            (Stamp::of(&meta), Some(inside?))
        } else if kind.is_symlink() {
            self.link(from, to, &meta)?;
            (Stamp::of(&meta), None)
        } else if kind.is_file() {
            (self.file(from, to)?, None)
        } else {
            return Err(Fault::NotAFile);
        };
        self.teller.now.items += 1;
        Ok(Taken {
            name,
            stamp,
            inside,
        })
    }

    fn folder(&mut self, from: &Path, to: &Path, meta: &Metadata) -> Result<Vec<Taken>, Fault> {
        // All names first, so that what appears meanwhile doesn't make it endless.
        let names = fs::read_dir(from)
            .and_then(|entries| entries.map(|entry| Ok(entry?.file_name())).collect())
            .map_err(reading)?;
        let names: Vec<OsString> = names;
        fs::DirBuilder::new()
            .mode(0o700)
            .create(to)
            .map_err(making)?;
        let mut inside = Vec::with_capacity(names.len());
        for name in names {
            let (from, to) = (from.join(&name), to.join(&name));
            loop {
                match self.copy(&from, &to) {
                    Ok(taken) => {
                        inside.push(taken);
                        break;
                    }
                    Err(fault) if fault.ends_all() => return Err(fault),
                    // Also a name that is taken: a stick takes "A" and "a" for the same.
                    Err(fault) => {
                        let problem = Problem {
                            path: from.clone(),
                            fault,
                        };
                        match self.teller.talk.problem(&problem) {
                            OnProblem::TryAgain => continue,
                            OnProblem::Stop => return Err(Fault::Stopped),
                            OnProblem::Skip => {}
                        }
                        self.problems.push(problem);
                        self.missed = true;
                        break;
                    }
                }
            }
        }
        // Last, because a folder that can only be read takes nothing in, and its time changes
        // with every file.
        let place = to;
        if let (Ok(from), Ok(to)) = (File::open(from), File::open(to)) {
            copy_notes(&from, &to);
            self.owner.give(place, meta);
            let _ = to.set_permissions(fs::Permissions::from_mode(meta.mode() & 0o777));
            let _ = rustix::fs::futimens(&to, &times(meta));
        }
        Ok(inside)
    }

    fn link(&mut self, from: &Path, to: &Path, meta: &Metadata) -> Result<(), Fault> {
        let leads = fs::read_link(from)?;
        std::os::unix::fs::symlink(leads, to).map_err(|error| {
            match Errno::from_io_error(&error) {
                Some(Errno::PERM | Errno::OPNOTSUPP | Errno::NOSYS) => Fault::NotOnThisDisk,
                _ => making(error),
            }
        })?;
        self.owner.give(to, meta);
        let _ = rustix::fs::utimensat(CWD, to, &times(meta), AtFlags::SYMLINK_NOFOLLOW);
        Ok(())
    }

    fn file(&mut self, from: &Path, to: &Path) -> Result<Stamp, Fault> {
        let mut again = false;
        loop {
            let (bytes, empty) = (self.teller.now.bytes, self.teller.now.empty);
            match self.file_once(from, to) {
                // Once more, for a program that was just saving it.
                Err(Fault::Changed) if !again => {
                    again = true;
                    (self.teller.now.bytes, self.teller.now.empty) = (bytes, empty);
                }
                result => return result,
            }
        }
    }

    fn file_once(&mut self, from: &Path, to: &Path) -> Result<Stamp, Fault> {
        // Never waits, should it have become a pipe since we looked.
        let flags = (OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32;
        let source = OpenOptions::new()
            .read(true)
            .custom_flags(flags)
            .open(from)
            .map_err(reading)?;
        let meta = source.metadata()?;
        if !meta.is_file() {
            return Err(Fault::NotAFile);
        }
        let mut target = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(to)
            .map_err(making)?;
        self.owner.give(to, &meta);
        self.fill(&source, &mut target, &meta).inspect_err(|_| {
            let _ = fs::remove_file(to);
        })
    }

    fn fill(&mut self, source: &File, target: &mut File, meta: &Metadata) -> Result<Stamp, Fault> {
        let shared = *self.shares && {
            let shared = rustix::fs::ioctl_ficlone(&*target, source);
            // "Invalid" is only this file, like a virtual machine's disk on btrfs.
            if !matches!(shared, Ok(()) | Err(Errno::INVAL)) {
                *self.shares = false;
                self.space.fits(self.teller.now.to_write())?;
            }
            shared.is_ok()
        };
        if shared {
            self.teller.now.bytes += meta.len();
            if self.leaves_out {
                self.teller.now.empty += sys::empty(meta);
            }
        } else {
            if meta.len() > FAT_MOST && sys::kind_of_disk(&*target) == sys::FAT {
                return Err(Fault::TooBig);
            }
            self.content(source, target, meta)?;
        }
        let stamp = Stamp::of(meta);
        if Stamp::of(&source.metadata()?) != stamp {
            return Err(Fault::Changed);
        }
        copy_notes(source, target);
        // Not every disk has permissions, or times.
        let _ = target.set_permissions(fs::Permissions::from_mode(meta.mode() & 0o777));
        let _ = rustix::fs::futimens(&*target, &times(meta));
        Ok(stamp)
    }

    fn content(&mut self, from: &File, to: &mut File, meta: &Metadata) -> Result<(), Fault> {
        let size = meta.len();
        let holes = self.leaves_out && sys::empty(meta) > 0;
        let mut at = 0;
        while at < size {
            let mut end = size;
            if holes {
                // Empty stretches aren't written, as in a virtual machine's disk.
                match rustix::fs::seek(from, SeekFrom::Data(at)) {
                    Ok(data) => {
                        let data = data.min(size);
                        self.left_out(data - at);
                        at = data;
                        end = rustix::fs::seek(from, SeekFrom::Hole(at))?.min(size);
                    }
                    // Nothing but emptiness from here.
                    Err(Errno::NXIO) => {
                        self.left_out(size - at);
                        break;
                    }
                    Err(_) => {}
                }
            }
            self.stretch(from, to, at, end)?;
            at = end;
        }
        // It grew.
        if rustix::io::pread(from, &mut [0; 1], size)? > 0 {
            return Err(Fault::Changed);
        }
        if holes {
            to.set_len(size)?;
        }
        Ok(())
    }

    fn left_out(&mut self, bytes: u64) {
        self.teller.now.bytes += bytes;
        self.teller.now.empty += bytes;
    }

    /// One stretch of content. Counts what is really written.
    fn stretch(&mut self, from: &File, to: &mut File, start: u64, end: u64) -> Result<(), Fault> {
        let (mut read_at, mut write_at) = (start, start);
        let mut buffer = Vec::new();
        while read_at < end {
            self.teller.check()?;
            let piece = (end - read_at).min(PIECE);
            self.space.take(piece)?;
            let before = write_at;
            if buffer.is_empty() {
                // The system copies it without us. Moves both places on.
                match rustix::fs::copy_file_range(
                    from,
                    Some(&mut read_at),
                    &*to,
                    Some(&mut write_at),
                    piece as usize,
                ) {
                    Ok(done) if done > 0 => {}
                    Err(error @ (Errno::NOSPC | Errno::FBIG | Errno::DQUOT)) => {
                        return Err(error.into());
                    }
                    // Not between these two disks, or one of them fails and it isn't known which:
                    // by hand from here.
                    _ => buffer = vec![0; 1 << 20],
                }
            }
            if !buffer.is_empty() {
                let most = piece.min(buffer.len() as u64) as usize;
                let mut source = from;
                rustix::fs::seek(source, SeekFrom::Start(read_at))?;
                let done = match source.read(&mut buffer[..most]) {
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    done => done.map_err(reading)?,
                };
                // It shrank.
                if done == 0 {
                    return Err(Fault::Changed);
                }
                rustix::fs::seek(&*to, SeekFrom::Start(write_at))?;
                to.write_all(&buffer[..done])?;
                read_at += done as u64;
                write_at += done as u64;
            }
            self.teller.now.bytes += write_at - before;
            if self.other_disk {
                keep_pace(to, before, write_at - before);
            }
        }
        Ok(())
    }
}

/// Has the disk take in what was just written, and waits for the piece before. Otherwise a slow
/// stick looks done long before it is, and the memory fills up.
fn keep_pace(file: &File, start: u64, length: u64) {
    let sync = |start: u64, length: u64, flags| unsafe {
        // SAFETY: only numbers, and a file that is open.
        libc::sync_file_range(file.as_raw_fd(), start as i64, length as i64, flags);
    };
    sync(start, length, libc::SYNC_FILE_RANGE_WRITE);
    let before = start.min(PIECE);
    if before > 0 {
        sync(
            start - before,
            before,
            libc::SYNC_FILE_RANGE_WAIT_BEFORE
                | libc::SYNC_FILE_RANGE_WRITE
                | libc::SYNC_FILE_RANGE_WAIT_AFTER,
        );
    }
}

/// One file that can't be read, on a disk that wears out, doesn't end it for the others.
fn reading(error: io::Error) -> Fault {
    match Errno::from_io_error(&error) {
        Some(Errno::IO | Errno::UCLEAN) => Fault::Unreadable,
        _ => error.into(),
    }
}

/// The disk doesn't take a name it can't hold, like `a:b` on a USB stick.
fn making(error: io::Error) -> Fault {
    match Errno::from_io_error(&error) {
        Some(Errno::INVAL | Errno::ILSEQ) => Fault::BadName,
        _ => error.into(),
    }
}

fn times(meta: &Metadata) -> Timestamps {
    let time = |seconds, nanoseconds| Timespec {
        tv_sec: seconds,
        tv_nsec: nanoseconds,
    };
    Timestamps {
        last_access: time(meta.atime(), meta.atime_nsec() as _),
        last_modification: time(meta.mtime(), meta.mtime_nsec() as _),
    }
}

/// What programs noted about a file, like where it was downloaded from. Nice to have.
fn copy_notes(from: &File, to: &File) {
    let mut names = [0u8; 4096];
    let Ok(length) = rustix::fs::flistxattr(from, &mut names) else {
        return;
    };
    for name in names[..length].split(|&byte| byte == 0) {
        if !name.starts_with(b"user.") {
            continue;
        }
        let mut value = vec![0u8; 64 << 10];
        if let Ok(length) = rustix::fs::fgetxattr(from, name, &mut value) {
            let flags = rustix::fs::XattrFlags::empty();
            let _ = rustix::fs::fsetxattr(to, name, &value[..length], flags);
        }
    }
}

/// Whether the original is still as it was copied, all of it, and may be removed.
pub fn unchanged(taken: &Taken, path: &Path) -> Result<(), Fault> {
    let meta = fs::symlink_metadata(path)?;
    let Some(inside) = &taken.inside else {
        let _held = Held::take(path, &meta)?;
        return if Stamp::of(&fs::symlink_metadata(path)?) == taken.stamp {
            Ok(())
        } else {
            Err(Fault::Changed)
        };
    };
    if !meta.is_dir() || Stamp::of(&meta) != taken.stamp {
        return Err(Fault::Changed);
    }
    if !inside.is_empty() && !crate::sys::may_change(path) {
        return Err(Fault::NotAllowed);
    }
    for child in inside {
        unchanged(child, &path.join(&child.name))?;
    }
    Ok(())
}

/// Removes the original, but only what was copied. A folder that got something new stays, with it.
pub fn remove_taken(taken: &Taken, path: &Path) -> Result<(), Fault> {
    let Some(inside) = &taken.inside else {
        let _held = Held::take(path, &fs::symlink_metadata(path)?)?;
        if Stamp::of(&fs::symlink_metadata(path)?) != taken.stamp {
            return Err(Fault::Changed);
        }
        return Ok(fs::remove_file(path)?);
    };
    for child in inside {
        remove_taken(child, &path.join(&child.name))?;
    }
    fs::remove_dir(path).map_err(|error| match error.into() {
        Fault::NameTaken => Fault::Changed,
        fault => fault,
    })
}
