//! Whether sudo mode is on: the same for all windows of Files, until it is turned off or the
//! person logs out. It only says what Files asks for. What the helper does depends on the
//! permission, which only root can change.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};

use rustix::fs::{FlockOperation, flock};

/// The system throws it away when the person logs out.
pub fn folder() -> Option<PathBuf> {
    let run = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    let run = run.filter(|path| path.is_absolute())?;
    Some(run.join("porcelain-files"))
}

fn mark() -> Option<PathBuf> {
    Some(folder()?.join("sudo"))
}

fn made() -> io::Result<PathBuf> {
    let folder = folder().ok_or(io::ErrorKind::NotFound)?;
    match fs::DirBuilder::new().mode(0o700).create(&folder) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => Err(error),
        _ => Ok(folder),
    }
}

pub fn is_on() -> bool {
    mark().is_some_and(|mark| Path::exists(&mark))
}

pub fn turn(on: bool) -> io::Result<()> {
    let mark = made()?.join("sudo");
    if on {
        return File::create(mark).map(drop);
    }
    match fs::remove_file(mark) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Held by every window of Files while it is open.
pub struct Here {
    _held: File,
    /// No other one was open.
    pub first: bool,
}

pub fn enter() -> io::Result<Here> {
    let at = made()?.join("windows");
    let held = OpenOptions::new().create(true).append(true).open(at)?;
    let first = flock(&held, FlockOperation::NonBlockingLockExclusive).is_ok();
    // Never waits: the others hold it like this, too.
    flock(&held, FlockOperation::NonBlockingLockShared).or_else(|error| match error {
        rustix::io::Errno::WOULDBLOCK => Ok(()),
        error => Err(error),
    })?;
    Ok(Here { _held: held, first })
}
