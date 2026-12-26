//! What isn't whole yet: hidden pieces that are gone again when the work ends, whichever way.
//!
//! For when it ends without us, because the power went or the program was killed, a small file
//! says in which folders there may be pieces, and [`clean_up`] removes them the next time.

use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rustix::fs::{FlockOperation, flock};

use crate::{Fault, sys};

const MARK: &str = ".porcelain-part-";
/// A stick that hasn't come back for this long is forgotten.
const FORGET: Duration = Duration::from_secs(90 * 24 * 3600); // not a design value

/// The pieces of one piece of work.
pub struct Parts {
    /// In the names of all of them.
    ours: String,
    made: u64,
    folders: Vec<PathBuf>,
    /// Locked for as long as we are here.
    note: Option<(File, PathBuf)>,
    /// There may still be pieces: the note stays for the next time.
    stuck: bool,
}

/// One piece. Gone when dropped, unless it was given its place.
pub struct Part {
    pub path: PathBuf,
    gone: bool,
}

impl Default for Parts {
    fn default() -> Self {
        Self::new()
    }
}

impl Parts {
    pub fn new() -> Self {
        static COUNT: AtomicU64 = AtomicU64::new(0);
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos() as u64;
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        Self {
            ours: format!("{:x}-{time:x}-{count:x}", std::process::id()),
            made: 0,
            folders: Vec::new(),
            note: None,
            stuck: false,
        }
    }

    /// Where the next piece in this folder goes. Nothing is there yet.
    pub fn next(&mut self, folder: &Path) -> Part {
        if !self.folders.iter().any(|known| known == folder) {
            // Without a note the work goes on: only a power cut would leave a piece behind.
            let _ = self.note_down(folder);
            self.folders.push(folder.to_path_buf());
        }
        self.made += 1;
        Part {
            path: folder.join(format!("{MARK}{}-{}", self.ours, self.made)),
            gone: false,
        }
    }

    fn note_down(&mut self, folder: &Path) -> io::Result<()> {
        if self.note.is_none() {
            let notes = notes().ok_or(io::ErrorKind::NotFound)?;
            fs::create_dir_all(&notes)?;
            let path = notes.join(&self.ours);
            let file = OpenOptions::new()
                .append(true)
                .create_new(true)
                .open(&path)?;
            flock(&file, FlockOperation::NonBlockingLockExclusive)?;
            // The note itself has to be found after a power cut.
            let _ = File::open(&notes)?.sync_all();
            self.note = Some((file, path));
        }
        let (file, _) = self.note.as_mut().ok_or(io::ErrorKind::NotFound)?;
        let folder = fs::canonicalize(folder)?;
        file.write_all(&[folder.as_os_str().as_bytes(), b"\0"].concat())?;
        file.sync_data()
    }

    /// The disk may not know what we did last: when it's back, so may be pieces that were removed or
    /// got their name.
    pub fn may_come_back(&mut self) {
        self.stuck = true;
    }

    /// Removes a piece that won't be finished.
    pub fn remove(&mut self, mut part: Part) {
        part.gone = true;
        if sys::remove(&part.path).is_err() {
            self.stuck = true;
        }
    }
}

impl Drop for Parts {
    fn drop(&mut self) {
        if let Some((_, path)) = &self.note
            && !self.stuck
        {
            let _ = fs::remove_file(path);
        }
    }
}

impl Part {
    /// It has its place and name now.
    pub fn placed(mut self) {
        self.gone = true;
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        if !self.gone {
            let _ = sys::remove(&self.path);
        }
    }
}

fn notes() -> Option<PathBuf> {
    Some(sys::xdg("XDG_STATE_HOME", ".local/state")?.join("porcelain-files"))
}

/// Whether it is a piece of a copy that isn't whole, which Files doesn't show.
pub(crate) fn is_part(name: &OsStr) -> bool {
    name.as_bytes().starts_with(MARK.as_bytes())
}

/// Removes the pieces that work left behind when it was cut off. For when Files starts, and when
/// a disk appears. Work that is still going on, here or in another window, is left alone.
pub fn clean_up() {
    let Some(entries) = notes().and_then(|notes| fs::read_dir(notes).ok()) else {
        return;
    };
    for entry in entries.flatten() {
        let _ = clean_one(&entry.path());
    }
}

fn clean_one(note: &Path) -> Result<(), Fault> {
    let mut file = File::open(note)?;
    // Whoever wrote it is still here.
    flock(&file, FlockOperation::NonBlockingLockExclusive)?;
    let ours = note.file_name().unwrap_or_default().as_bytes();
    let mark = [MARK.as_bytes(), ours, b"-"].concat();
    let mut folders = Vec::new();
    file.read_to_end(&mut folders)?;
    let mut all = true;
    for folder in folders
        .split(|&byte| byte == 0)
        .filter(|path| !path.is_empty())
    {
        let Ok(entries) = fs::read_dir(Path::new(OsStr::from_bytes(folder))) else {
            all = false;
            continue;
        };
        for entry in entries {
            let entry = entry?;
            if entry.file_name().as_bytes().starts_with(&mark) {
                sys::remove(&entry.path())?;
            }
        }
    }
    let old = file.metadata()?.modified()?.elapsed().unwrap_or_default() > FORGET;
    if all || old {
        fs::remove_file(note)?;
    }
    Ok(())
}
