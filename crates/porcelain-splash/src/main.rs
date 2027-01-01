//! What the screen shows from the moment Linux runs until the login screen: the kit's round loader.
//!
//! It starts in the initial RAM disk and lives on when the real system takes over. systemd leaves it
//! alone because its name starts with `@` (see systemd's "Root Storage Daemons"). From then on its
//! own folders are gone, so it holds on to the two that it looks into, `/dev` and `/run`.
//!
//! `--quit` makes room for the login screen: the dots fade, the background stays, and the program
//! ends once something else is on the screen. `--hide-menu` keeps the boot menu hidden (`menu.rs`).

mod menu;
mod picture;
mod screen;

use std::fs::File;
use std::io::{Read, Write};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};
use std::path::Path;
use std::thread::sleep;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use porcelain_theme::motion;
use rustix::fs::{Dir, Mode, OFlags, openat};

use screen::Screens;

/// About 60 pictures a second.
const FRAME: Duration = Duration::from_millis(16); // not a design value: a screen's usual pace
/// How often it looks for a new graphics driver, or a question about a password.
const LOOK: Duration = Duration::from_millis(100); // not a design value
/// Nothing took its place after `--quit`: don't keep the screen for ever.
const PATIENCE: Duration = Duration::from_secs(20); // not a design value

fn address() -> Result<SocketAddr> {
    Ok(SocketAddr::from_abstract_name("porcelain-splash")?)
}

/// The names in a folder below `at`; none if it isn't there.
fn names(at: &File, folder: &str) -> Vec<String> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let Ok(folder) = openat(at, folder, flags, Mode::empty()) else {
        return Vec::new();
    };
    let entries = Dir::read_from(&folder).into_iter().flatten().flatten();
    entries
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect()
}

struct Splash {
    dev: File,
    run: File,
    listener: UnixListener,
    /// The graphics devices in use, by name.
    screens: Vec<(String, Screens)>,
    started: Instant,
    /// When something was first on the screen: the dots fade in.
    shown: Option<Instant>,
    /// The last thing it said about a screen: it tries again ten times a second.
    told: String,
}

impl Splash {
    /// Takes the graphics devices that weren't there before.
    fn look_for_screens(&mut self) {
        for name in names(&self.dev, "dri") {
            if !name.starts_with("card") || self.screens.iter().any(|(at, _)| *at == name) {
                continue;
            }
            let flags = OFlags::RDWR | OFlags::CLOEXEC;
            let opened = openat(&self.dev, format!("dri/{name}"), flags, Mode::empty());
            // One without a screen is tried again: its screen may only be found a little later.
            let taken = opened
                .map_err(Into::into)
                .and_then(|file| Screens::take(file.into()));
            // The journal keeps it, for when the screen stayed black.
            let news = match taken {
                Ok(screens) => {
                    self.screens.push((name.clone(), screens));
                    self.shown.get_or_insert_with(Instant::now);
                    format!("{name} shows the dots")
                }
                Err(err) => format!("{name} can't show the dots yet: {err:#}"),
            };
            if news != self.told {
                eprintln!("{news}");
                self.told = news;
            }
        }
    }

    /// Whether systemd asks for a password, as for an encrypted disk. It does that in plain text.
    fn password_wanted(&self) -> bool {
        let asked = names(&self.run, "systemd/ask-password");
        asked.iter().any(|name| name.starts_with("ask."))
    }

    fn draw(&mut self, strength: f32) {
        let time = self.started.elapsed().as_secs_f64() * 1000.;
        // The firmware's picture is gone once the real driver is there.
        self.screens.retain_mut(|(name, screens)| {
            let drawn = screens.draw(time, strength);
            if let Err(err) = &drawn {
                eprintln!("{name} is gone: {err}");
            }
            drawn.is_ok()
        });
    }

    /// Runs until `--quit`, and returns who asked.
    fn show(&mut self) -> Result<UnixStream> {
        let mut looked = None::<Instant>;
        loop {
            if looked.is_none_or(|at| at.elapsed() >= LOOK) {
                looked = Some(Instant::now());
                if self.password_wanted() {
                    self.screens.clear();
                    self.shown = None;
                } else {
                    self.look_for_screens();
                }
            }
            let since = self
                .shown
                .map_or(0., |at| at.elapsed().as_secs_f64() * 1000.);
            let strength = motion::GLIDE.y(since / f64::from(motion::WORKSPACE_SWITCH.ms));
            self.draw(strength as f32);
            if let Ok((asked, _)) = self.listener.accept() {
                return Ok(asked);
            }
            sleep(if self.screens.is_empty() { LOOK } else { FRAME });
        }
    }

    fn quit(mut self, mut asked: UnixStream) -> Result<()> {
        let from = Instant::now();
        let fade = f64::from(motion::REDUCED_FADE_MS);
        loop {
            let done = from.elapsed().as_secs_f64() * 1000. / fade;
            self.draw(1. - done.min(1.) as f32);
            if done >= 1. {
                break;
            }
            sleep(FRAME);
        }
        for (_, screens) in &self.screens {
            screens.release().context("couldn't let go of the screen")?;
        }
        asked.write_all(b"k").ok();
        drop(asked);
        let from = Instant::now();
        while from.elapsed() < PATIENCE && self.screens.iter().any(|(_, s)| !s.replaced()) {
            sleep(LOOK);
        }
        Ok(())
    }
}

fn run() -> Result<()> {
    let listener = UnixListener::bind_addr(&address()?).context("it runs already")?;
    listener.set_nonblocking(true)?;
    let mut splash = Splash {
        dev: File::open("/dev")?,
        run: File::open("/run")?,
        listener,
        screens: Vec::new(),
        started: Instant::now(),
        shown: None,
        told: String::new(),
    };
    let asked = splash.show()?;
    splash.quit(asked)
}

/// Waits until the screen is free. It is fine if nothing runs.
fn quit() -> Result<()> {
    let Ok(mut running) = UnixStream::connect_addr(&address()?) else {
        return Ok(());
    };
    // How long it may take is not a design value.
    running.set_read_timeout(Some(Duration::from_secs(3)))?;
    running.read_exact(&mut [0]).ok();
    Ok(())
}

fn main() -> Result<()> {
    match std::env::args().nth(1).as_deref() {
        None => run(),
        Some("--quit") => quit(),
        Some("--hide-menu") => {
            menu::unprotect(Path::new("/boot"))?;
            menu::hide(Path::new("/boot/grub2"))
        }
        Some(other) => bail!("unknown: {other}"),
    }
}
