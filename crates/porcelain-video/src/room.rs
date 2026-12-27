//! Starts the decoder in its room.

use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd as _, OwnedFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt as _;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use rustix::io::fcntl_dupfd_cloexec;

use crate::decoder;
use crate::line::Tell;
use crate::picture::Area;
use crate::{Ask, Fault};

/// So long the decoder may take until it says that it is there, and until it knows the video.
const PATIENCE: Duration = Duration::from_secs(20); // not a design value

/// The libraries that nothing stands in for are called like this in the room.
const STANDS_IN: &str = include_str!("../../porcelain-video-nothing/libraries.txt");

/// How the decoder is started.
pub trait Start: Send + Sync {
    fn start(&self, file: OwnedFd, line: OwnedFd, area: OwnedFd) -> io::Result<Child>;
}

/// In its room.
pub struct Locked {
    pub program: PathBuf,
    pub nothing: PathBuf,
    /// The folder with FFmpeg.
    pub decoder: PathBuf,
}

impl Locked {
    pub fn new(decoder: PathBuf) -> Self {
        Self {
            program: porcelain_room::program("porcelain-video-decoder"),
            nothing: porcelain_room::program("libporcelain_video_nothing.so"),
            decoder,
        }
    }
}

impl Start for Locked {
    fn start(&self, file: OwnedFd, line: OwnedFd, area: OwnedFd) -> io::Result<Child> {
        let mut room = porcelain_room::command(&self.program, line, file, |room| {
            room.arg("--ro-bind").arg(&self.decoder).arg("/decoder");
            room.arg("--ro-bind").arg(&self.nothing).arg("/nothing.so");
            for name in STANDS_IN.split_whitespace() {
                let there = format!("/nothing/{name}");
                room.args(["--symlink", "/nothing.so", &there]);
            }
            room.args(["--setenv", "LD_LIBRARY_PATH", "/decoder:/nothing"]);
        });
        give(&mut room, area)?;
        room.spawn()
    }
}

/// Without a room, for the script that tries new decoders in the system's image, where there is no
/// right to make one. The file is one of our own then.
pub struct Bare(pub Locked, pub PathBuf);

impl Start for Bare {
    fn start(&self, file: OwnedFd, line: OwnedFd, area: OwnedFd) -> io::Result<Child> {
        for name in STANDS_IN.split_whitespace() {
            let _ = std::os::unix::fs::symlink(&self.0.nothing, self.1.join(name));
        }
        let mut both = self.0.decoder.clone().into_os_string();
        both.push(":");
        both.push(&self.1);
        let mut bare = Command::new(&self.0.program);
        bare.env("LD_LIBRARY_PATH", both)
            .stdin(line)
            .stdout(Stdio::from(file));
        give(&mut bare, area)?;
        bare.spawn()
    }
}

/// Lets the program have the memory as its `decoder::AREA`.
fn give(program: &mut Command, area: OwnedFd) -> io::Result<()> {
    // Higher than what it will be called there, so that it can't be in its own way.
    let area = fcntl_dupfd_cloexec(&area, decoder::AREA + 1)?;
    // SAFETY: between the start of the other program and its beginning, this only gives something
    // that is open another number.
    unsafe {
        program.pre_exec(move || match libc::dup2(area.as_raw_fd(), decoder::AREA) {
            -1 => Err(io::Error::last_os_error()),
            _ => Ok(()),
        });
    }
    Ok(())
}

/// A running decoder, which has said that it is there.
pub struct Room {
    child: Child,
    pub line: UnixStream,
    pub area: Area,
}

impl Drop for Room {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Room {
    /// Also says what the video is.
    pub fn open(start: &dyn Start, file: &File) -> Result<(Self, crate::Facts), Fault> {
        let room = Self::start(start, file)?;
        let _ = room.line.set_read_timeout(Some(PATIENCE));
        let told = Tell::hear(&mut &room.line);
        let _ = room.line.set_read_timeout(None);
        match told {
            Ok(Tell::Open(facts)) => Ok((room, facts)),
            Ok(Tell::Not(fault)) => Err(fault),
            told => {
                log::info!("the decoder stopped: {told:?}");
                Err(Fault::Gone)
            }
        }
    }

    /// Whether the decoder in this folder works with this program at all.
    pub fn fits(start: &dyn Start) -> Result<(), Fault> {
        let nothing = File::open("/dev/null").map_err(|_| Fault::NoRoom)?;
        Self::start(start, &nothing).map(|_| ())
    }

    fn start(start: &dyn Start, file: &File) -> Result<Self, Fault> {
        let started = Area::new().and_then(|area| {
            let (line, theirs) = UnixStream::pair()?;
            let file = file.try_clone()?.into();
            let child = start.start(file, theirs.into(), area.fd.try_clone()?)?;
            Ok(Self { child, line, area })
        });
        let mut room = started.map_err(|err| {
            log::warn!("there is no room to read a video in: {err}");
            Fault::NoRoom
        })?;
        let _ = room.line.set_read_timeout(Some(PATIENCE));
        match Tell::hear(&mut &room.line) {
            Ok(Tell::Ready) => Ok(room),
            told => {
                // Unless it hangs, it says why by how it ends.
                if told
                    .as_ref()
                    .is_err_and(|err| err.kind() != io::ErrorKind::UnexpectedEof)
                {
                    let _ = room.child.kill();
                }
                let ended = room.child.wait().ok().and_then(|ended| ended.code());
                log::warn!("the decoder isn't ready: {told:?}, it ended with {ended:?}");
                Err(match ended {
                    Some(decoder::UNFIT) => Fault::Unfit,
                    _ => Fault::NoRoom,
                })
            }
        }
    }

    pub fn ask(&self, ask: Ask) -> io::Result<()> {
        ask.send(&mut &self.line)
    }
}
