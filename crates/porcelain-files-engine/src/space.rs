//! How much may still be written.
//!
//! The size a file or an archive states is only a first guess: what counts is what is really
//! written, and the disk is asked again and again while other programs fill it too.

use std::fs;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use crate::{Fault, sys};

/// Kept free on the disk the system is on, which stops working when it is full: 2%, but at most
/// 1 GiB. Other disks may be filled to the end.
const KEEP_PART: u64 = 50;
const KEEP_MOST: u64 = 1 << 30;
/// Asks the disk again after this much.
const ASK_AGAIN: u64 = 64 << 20;

pub struct Space {
    folder: PathBuf,
    keep: u64,
    /// What may be written before asking again.
    left: u64,
}

impl Space {
    pub fn on(folder: &Path) -> Result<Self, Fault> {
        let stat = rustix::fs::statvfs(folder)?;
        let keep = if is_the_systems(folder) {
            (stat.f_blocks * stat.f_frsize / KEEP_PART).min(KEEP_MOST)
        } else {
            0
        };
        Ok(Self {
            folder: folder.to_path_buf(),
            keep,
            left: 0,
        })
    }

    /// Free for us now.
    pub fn free(&self) -> Result<u64, Fault> {
        let stat = rustix::fs::statvfs(&self.folder)?;
        Ok((stat.f_bavail * stat.f_frsize).saturating_sub(self.keep))
    }

    /// Whether `needed` fits, before anything is written.
    pub fn fits(&self, needed: u64) -> Result<(), Fault> {
        let free = self.free()?;
        // Some disks don't know how much they have.
        let unknown = rustix::fs::statvfs(&self.folder)?.f_blocks == 0;
        if needed > free && !unknown {
            return Err(Fault::NoSpace { needed, free });
        }
        Ok(())
    }

    /// Before each piece that is written.
    pub fn take(&mut self, bytes: u64) -> Result<(), Fault> {
        if bytes > self.left {
            self.fits(bytes)?;
            self.left = self.free()?.min(ASK_AGAIN).max(bytes);
        }
        self.left -= bytes;
        Ok(())
    }
}

fn is_the_systems(folder: &Path) -> bool {
    let device = |path: &Path| fs::metadata(path).ok().map(|meta| meta.dev());
    let Some(ours) = device(folder) else {
        return false;
    };
    let system = ["/", "/var", "/home"].map(PathBuf::from);
    system
        .into_iter()
        .chain(sys::home())
        .any(|path| device(&path) == Some(ours))
}
