//! The editor's other windows. Each is a program of its own; they ask each other who has a file
//! open, so that nobody has two windows that save over each other.

use std::ffi::OsStr;
use std::fs::{self, DirBuilder};
use std::io::{self, Read as _, Write as _};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::DirBuilderExt as _;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use porcelain_ui::niri;

/// A window that doesn't answer for so long doesn't count.
// How long to wait for another program, not a design value.
const PATIENCE: Duration = Duration::from_millis(500);
/// No path is longer.
const LONGEST: u64 = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wish {
    /// Show this file if it is open there.
    Show = b's' as isize,
    /// Open this file in a new tab.
    Take = b't' as isize,
}

fn folder() -> io::Result<PathBuf> {
    let run = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    let run = run.filter(|path| path.is_absolute());
    let run = run.ok_or(io::ErrorKind::NotFound)?;
    Ok(run.join("porcelain/text-editor"))
}

/// Others can ask this window from now on. `answer` runs on another thread, and says whether the
/// window did it.
pub fn listen(answer: impl Fn(Wish, PathBuf) -> bool + Send + 'static) -> io::Result<Mine> {
    let folder = folder()?;
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&folder)?;
    let path = folder.join(std::process::id().to_string());
    // One from a program that crashed and had the same number.
    let _ = fs::remove_file(&path);
    let listener = UnixListener::bind(&path)?;
    let hear = move |mut other: UnixStream| -> io::Result<()> {
        other.set_read_timeout(Some(PATIENCE))?;
        other.set_write_timeout(Some(PATIENCE))?;
        let mut words = Vec::new();
        (&mut other).take(LONGEST).read_to_end(&mut words)?;
        let done = match words.split_first() {
            Some((b's', path)) => answer(Wish::Show, OsStr::from_bytes(path).into()),
            Some((b't', path)) => answer(Wish::Take, OsStr::from_bytes(path).into()),
            _ => false,
        };
        other.write_all(if done { b"y" } else { b"n" })
    };
    thread::Builder::new()
        .name("text-others".into())
        .spawn(move || {
            for other in listener.incoming() {
                if let Err(err) = other.and_then(&hear) {
                    log::warn!("another window asked something: {err}");
                }
            }
        })?;
    Ok(Mine(path))
}

/// Going away takes the address along.
pub struct Mine(PathBuf);

impl Drop for Mine {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Asks the other windows, the newest first, until one did it.
pub fn ask(wish: Wish, path: &Path) -> bool {
    let me = std::process::id().to_string();
    let entries = folder().and_then(fs::read_dir).into_iter().flatten();
    let mut others: Vec<_> = entries
        .flatten()
        .filter(|entry| entry.file_name() != *me)
        .map(|entry| {
            let time = entry.metadata().and_then(|meta| meta.modified()).ok();
            (time, entry.path())
        })
        .collect();
    others.sort();
    others.into_iter().rev().any(|(_, other)| {
        let asked = ask_one(&other, wish, path);
        if let Err(err) = &asked
            && err.kind() == io::ErrorKind::ConnectionRefused
        {
            // Nobody is there anymore.
            let _ = fs::remove_file(&other);
        }
        asked.unwrap_or(false)
    })
}

fn ask_one(other: &Path, wish: Wish, path: &Path) -> io::Result<bool> {
    let mut other = UnixStream::connect(other)?;
    // The window may be busy for a moment, and it is asked again by nobody.
    other.set_read_timeout(Some(PATIENCE * 2))?;
    other.set_write_timeout(Some(PATIENCE))?;
    other.write_all(&[wish as u8])?;
    other.write_all(path.as_os_str().as_bytes())?;
    other.shutdown(std::net::Shutdown::Write)?;
    let mut answer = [0];
    other.read_exact(&mut answer)?;
    Ok(answer == *b"y")
}

/// Puts this program's window in front.
pub fn come_forward() {
    thread::spawn(|| {
        let windows = match niri::request(&serde_json::json!("Windows")) {
            Ok(windows) => windows,
            Err(err) => return log::warn!("can't ask for the windows: {err:#}"),
        };
        let mine = windows["Windows"].as_array().and_then(|all| {
            let mut all = all.iter();
            all.find(|one| one["pid"].as_u64() == Some(std::process::id().into()))
        });
        if let Some(id) = mine.and_then(|one| one["id"].as_u64()) {
            niri::focus_window(id);
        }
    });
}
