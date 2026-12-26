//! Starts the reader in its room, and asks it.

use std::fs::File;
use std::io::{self, Read};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::line::{self, Ask};
use crate::{Fault, Letters, Part, reader};

/// Longer than this a page doesn't take, or it isn't worth waiting for.
const PATIENCE: Duration = Duration::from_secs(5); // not a design value

/// What it has to end by itself.
const ENDING: Duration = Duration::from_millis(250); // not a design value

/// How the reader is started.
pub trait Start: Send + Sync {
    fn start(&self, file: File, line: UnixStream) -> io::Result<Option<Child>>;
}

const PROGRAM: &str = "porcelain-pdf-reader";

/// In its room.
pub struct Locked {
    pub program: PathBuf,
}

impl Default for Locked {
    /// The one next to this program, when that was just built; otherwise the installed one.
    fn default() -> Self {
        let here = std::env::current_exe().ok();
        let near = here.map(|here| here.with_file_name(PROGRAM));
        let near = near.filter(|near| near.exists());
        Self {
            program: near.unwrap_or_else(|| PathBuf::from("/usr/libexec").join(PROGRAM)),
        }
    }
}

impl Start for Locked {
    fn start(&self, file: File, line: UnixStream) -> io::Result<Option<Child>> {
        let mut room = Command::new("/usr/bin/bwrap");
        // Nothing is shared: no network, no other programs. It sees the system's libraries and
        // itself, and ends with the thread that started it.
        room.args(["--unshare-all", "--die-with-parent", "--new-session"])
            .args(["--cap-drop", "ALL", "--clearenv", "--chdir", "/"])
            .args(["--ro-bind", "/usr", "/usr"])
            .args(["--symlink", "usr/lib", "/lib"])
            .args(["--symlink", "usr/lib64", "/lib64"])
            .args(["--ro-bind-try", "/etc/ld.so.cache", "/etc/ld.so.cache"])
            .arg("--ro-bind")
            .arg(&self.program)
            .args(["/reader", "--", "/reader"])
            .env_clear()
            .stdin(OwnedFd::from(line))
            .stdout(Stdio::from(file));
        room.spawn().map(Some)
    }
}

/// On a thread of this program, for tests with files of our own.
pub struct Bare;

impl Start for Bare {
    fn start(&self, file: File, line: UnixStream) -> io::Result<Option<Child>> {
        thread::spawn(move || {
            if let Err(err) = reader::bare(&line, &file) {
                log::info!("the reader stopped: {err:#}");
            }
        });
        Ok(None)
    }
}

/// A reader with an open document.
pub struct Room {
    child: Option<Child>,
    line: UnixStream,
    patience: Duration,
}

impl Drop for Room {
    fn drop(&mut self) {
        if let Some(child) = &mut self.child {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Reads until a point in time, however slowly it comes.
struct Until<'a>(&'a UnixStream, Instant);

impl Read for Until<'_> {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        let left = self.1.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.0.set_read_timeout(Some(left))?;
        self.0.read(to)
    }
}

impl Room {
    /// Also says how large each page is, in points.
    pub fn open(
        start: &dyn Start,
        file: &File,
        password: &str,
    ) -> Result<(Self, Vec<(f32, f32)>), Fault> {
        let started = UnixStream::pair().and_then(|(line, theirs)| {
            let child = start.start(file.try_clone()?, theirs)?;
            Ok(Self {
                child,
                line,
                patience: PATIENCE,
            })
        });
        let mut room = started.map_err(|err| {
            log::warn!("there is no room to read a PDF in: {err}");
            Fault::NoRoom
        })?;
        if file.metadata().is_ok_and(|about| about.len() == 0) {
            return Err(Fault::Broken);
        }
        let ask = Ask::Open(password.into());
        let sizes = room.ask(&ask, |from| line::hear_sizes(from));
        let sizes = sizes.map_err(|fault| {
            // It never got to the file.
            let ended = room.child.as_mut().and_then(|child| child.try_wait().ok()?);
            match ended.and_then(|status| status.code()) {
                Some(1) if fault == Fault::Gone => Fault::NoRoom,
                _ => fault,
            }
        })?;
        Ok((room, sizes))
    }

    fn ask<T>(
        &mut self,
        ask: &Ask,
        hear: impl FnOnce(&mut Until<'_>) -> io::Result<Result<T, Fault>>,
    ) -> Result<T, Fault> {
        let until = Instant::now() + self.patience;
        let _ = self.line.set_write_timeout(Some(self.patience));
        let heard = ask
            .send(&mut &self.line)
            .and_then(|()| hear(&mut Until(&self.line, until)));
        heard.unwrap_or_else(|err| {
            log::info!("the reader stopped: {err}");
            // Whatever it would still say belongs to this question.
            if let Some(child) = &mut self.child {
                // How it ended by itself says why.
                let ends = err.kind() == io::ErrorKind::UnexpectedEof;
                let ended = |child: &mut Child| child.try_wait().is_ok_and(|end| end.is_some());
                let until = Instant::now() + ENDING;
                while ends && !ended(child) && Instant::now() < until {
                    thread::sleep(ENDING / 50);
                }
                let _ = child.kill();
            }
            let _ = self.line.shutdown(std::net::Shutdown::Both);
            Err(match err.kind() {
                io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => Fault::Slow,
                _ => Fault::Gone,
            })
        })
    }

    /// Red, green, blue and how much it covers, for each pixel.
    pub fn draw(&mut self, part: Part, to: &mut [u8]) -> Result<(), Fault> {
        if to.len() != part.bytes() {
            return Err(Fault::Broken);
        }
        self.ask(&Ask::Draw(part), |from| line::hear_pixels(from, to))
    }

    pub fn letters(&mut self, page: u32) -> Result<Letters, Fault> {
        self.ask(&Ask::Letters(page), |from| line::hear_letters(from))
    }

    /// For tests.
    pub fn is_patient_for(&mut self, patience: Duration) {
        self.patience = patience;
    }
}
