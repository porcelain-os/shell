//! What isn't saved yet, kept in case the program or the power goes. Each text has a file of its
//! own, only for the user to read, and a lock that goes with the program: what nobody holds is
//! left over, and comes back.

use std::ffi::OsString;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, BufRead as _, BufReader, BufWriter, Read as _, Write as _};
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use porcelain_files_engine::xdg;
use ropey::Rope;
use rustix::fs::{FlockOperation, flock};
use serde::{Deserialize, Serialize};

use crate::Chosen;
use crate::file::{Encoding, Ending, Stamp};

/// What there is to know about a text besides the text.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    /// A name can be any bytes.
    path: Option<Vec<u8>>,
    pub encoding: Encoding,
    pub ending: Ending,
    /// How the file was when it was opened.
    pub stamp: Option<Stamp>,
    from: usize,
    caret: usize,
}

impl Note {
    pub fn new(
        path: Option<&Path>,
        encoding: Encoding,
        ending: Ending,
        stamp: Option<Stamp>,
        chosen: Chosen,
    ) -> Self {
        Self {
            path: path.map(|path| path.as_os_str().as_bytes().to_vec()),
            encoding,
            ending,
            stamp,
            from: chosen.from,
            caret: chosen.caret,
        }
    }

    pub fn path(&self) -> Option<PathBuf> {
        self.path
            .clone()
            .map(|path| OsString::from_vec(path).into())
    }

    /// Inside of the text, whatever the note says.
    pub fn chosen(&self, rope: &Rope) -> Chosen {
        let inside = |at: usize| rope.char_to_byte(rope.byte_to_char(at.min(rope.len_bytes())));
        Chosen {
            from: inside(self.from),
            caret: inside(self.caret),
        }
    }
}

/// The place of one text. As long as this is there, nobody else takes it.
#[derive(Debug)]
pub struct Place {
    path: PathBuf,
    lock: PathBuf,
    /// Closing it lets go.
    _held: File,
}

fn folder() -> io::Result<PathBuf> {
    let state = xdg("XDG_STATE_HOME", ".local/state").ok_or(io::ErrorKind::NotFound)?;
    Ok(state.join("porcelain/text-editor"))
}

fn hold(lock: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(lock)?;
    flock(&file, FlockOperation::NonBlockingLockExclusive)?;
    Ok(file)
}

impl Place {
    pub fn new() -> io::Result<Self> {
        static COUNT: AtomicU64 = AtomicU64::new(0);
        let folder = folder()?;
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&folder)?;
        let time = SystemTime::now().duration_since(UNIX_EPOCH);
        let time = time.unwrap_or_default().as_nanos() as u64;
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let name = format!("{time:x}-{:x}-{count:x}", std::process::id());
        Self::at(folder.join(name))
    }

    fn at(path: PathBuf) -> io::Result<Self> {
        let lock = path.with_extension("lock");
        Ok(Self {
            _held: hold(&lock)?,
            path,
            lock,
        })
    }

    /// Keeps this. What was kept before stays until the new one is safe on the disk.
    pub fn keep(&self, note: &Note, rope: &Rope) -> io::Result<()> {
        let new = self.path.with_extension("new");
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&new)?;
        let mut to = BufWriter::with_capacity(1 << 20, &file);
        serde_json::to_writer(&mut to, note)?;
        to.write_all(b"\n")?;
        rope.chunks()
            .try_for_each(|chunk| to.write_all(chunk.as_bytes()))?;
        to.flush()?;
        drop(to);
        file.sync_all()?;
        fs::rename(&new, &self.path)?;
        if let Some(folder) = self.path.parent() {
            File::open(folder)?.sync_all()?;
        }
        Ok(())
    }

    pub fn read(&self) -> io::Result<(Note, Rope)> {
        let mut file = BufReader::new(File::open(&self.path)?);
        let mut note = String::new();
        file.read_line(&mut note)?;
        let mut text = String::new();
        file.read_to_string(&mut text)?;
        Ok((serde_json::from_str(&note)?, Rope::from_str(&text)))
    }

    /// It is saved, or nobody wants it.
    pub fn forget(&self) {
        let _ = fs::remove_file(&self.path);
        let _ = fs::remove_file(self.path.with_extension("new"));
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        // What is still kept needs its name for later, but not the lock.
        let _ = fs::remove_file(&self.lock);
    }
}

/// What is left over from before, the oldest first. Whoever has it now, has it alone.
pub fn left() -> Vec<Place> {
    let Ok(entries) = folder().and_then(fs::read_dir) else {
        return Vec::new();
    };
    let mut paths: Vec<_> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_none())
        .collect();
    paths.sort();
    let places = paths.into_iter().filter_map(|path| Place::at(path).ok());
    // Someone may have finished with it just before we got the lock.
    places.filter(|place| place.path.exists()).collect()
}
