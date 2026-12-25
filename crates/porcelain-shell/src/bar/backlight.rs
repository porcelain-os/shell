//! The built-in screen's brightness, from the kernel's backlight. Only used while the control
//! center or the brightness banner shows: inotify says when something else changes it.
//! logind sets it, so it needs no special rights.

use std::fs;
use std::io;
use std::os::fd::{BorrowedFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use dbus::blocking::Connection;
use rustix::fs::inotify::{self, CreateFlags, WatchFlags};

const BACKLIGHTS: &str = "/sys/class/backlight";
const LOGIND: &str = "org.freedesktop.login1";
/// The session this process belongs to, or the user's session on the screen.
const SESSION: &str = "/org/freedesktop/login1/session/auto";
const SESSION_INTERFACE: &str = "org.freedesktop.login1.Session";
const CALL_TIMEOUT: Duration = Duration::from_secs(5); // not a design value

/// The slider's lowest brightness: at 0 many screens go black.
const LOWEST: f64 = 0.01; // not a design value: keeps the screen readable

/// The screen's backlight, and the thread that sets it.
pub struct Backlight {
    dir: PathBuf,
    max: u32,
    changes: OwnedFd,
    setter: mpsc::Sender<u32>,
}

/// The backlight to use and its highest value: the firmware's own control if there is one, then
/// the platform's, then the graphics card's (the kernel's advice).
fn find(root: &Path) -> Option<(PathBuf, u32)> {
    let read = |path: PathBuf| fs::read_to_string(path).map(|s| s.trim().to_owned());
    fs::read_dir(root)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let dir = entry.path();
            let max: u32 = read(dir.join("max_brightness")).ok()?.parse().ok()?;
            let rank = match read(dir.join("type")).as_deref() {
                Ok("firmware") => 0,
                Ok("platform") => 1,
                _ => 2,
            };
            (max > 0).then_some((rank, dir, max))
        })
        .min()
        .map(|(_, dir, max)| (dir, max))
}

fn read(dir: &Path, max: u32) -> Option<f64> {
    let now: u32 = fs::read_to_string(dir.join("brightness"))
        .ok()?
        .trim()
        .parse()
        .ok()?;
    Some((f64::from(now) / f64::from(max)).min(1.))
}

/// The kernel's value for a slider position.
fn raw(value: f64, max: u32) -> u32 {
    ((value.clamp(LOWEST, 1.) * f64::from(max)).round() as u32).max(1)
}

impl Backlight {
    /// The built-in screen's backlight; `None` without one (a desktop PC, a VM).
    pub fn open() -> Option<Self> {
        Self::open_in(Path::new(BACKLIGHTS))
    }

    pub fn open_in(root: &Path) -> Option<Self> {
        let (dir, max) = find(root)?;
        let watch = || -> io::Result<OwnedFd> {
            let fd = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK)?;
            inotify::add_watch(&fd, dir.join("brightness"), WatchFlags::MODIFY)?;
            Ok(fd)
        };
        let changes = watch()
            .inspect_err(|err| log::warn!("can't follow the brightness: {err}"))
            .ok()?;
        let name = dir.file_name()?.to_str()?.to_owned();
        let (setter, values) = mpsc::channel();
        thread::Builder::new()
            .name("brightness".into())
            .spawn(move || set_values(&name, &values))
            .expect("can't start a thread");
        Some(Self {
            dir,
            max,
            changes,
            setter,
        })
    }

    /// 0.0 to 1.0.
    pub fn read(&self) -> Option<f64> {
        read(&self.dir, self.max)
    }

    /// Sets the brightness. Returns the brightness it will have.
    pub fn set(&self, value: f64) -> f64 {
        let raw = raw(value, self.max);
        let _ = self.setter.send(raw);
        f64::from(raw) / f64::from(self.max)
    }

    /// Readable when the brightness changed.
    pub fn changes(&self) -> io::Result<OwnedFd> {
        self.changes.try_clone()
    }

    /// Forgets the changes so far. Call when `changes` is readable, then read again.
    pub fn drain(changes: BorrowedFd) {
        let mut buf = [0u8; 1024];
        while rustix::io::read(changes, &mut buf).is_ok_and(|n| n > 0) {}
    }
}

/// Sets each value, skipping those already outdated. Ends when the `Backlight` is dropped.
fn set_values(name: &str, values: &mpsc::Receiver<u32>) {
    let mut conn = None;
    while let Ok(mut value) = values.recv() {
        while let Ok(newer) = values.try_recv() {
            value = newer;
        }
        if conn.is_none() {
            conn = Connection::new_system()
                .inspect_err(|err| log::warn!("can't set the brightness: {err}"))
                .ok();
        }
        let Some(conn) = &conn else {
            continue;
        };
        let session = conn.with_proxy(LOGIND, SESSION, CALL_TIMEOUT);
        let result: Result<(), _> = session.method_call(
            SESSION_INTERFACE,
            "SetBrightness",
            ("backlight", name, value),
        );
        if let Err(err) = result {
            log::warn!("can't set the brightness: {err}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn backlight(root: &Path, name: &str, kind: &str, now: u32, max: u32) {
        let dir = root.join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("type"), format!("{kind}\n")).unwrap();
        fs::write(dir.join("brightness"), format!("{now}\n")).unwrap();
        fs::write(dir.join("max_brightness"), format!("{max}\n")).unwrap();
    }

    #[test]
    fn prefers_the_firmwares_backlight() {
        let root = std::env::temp_dir().join(format!("backlight-{}", std::process::id()));
        assert_eq!(find(&root), None, "no backlight, no slider");
        backlight(&root, "a_raw", "raw", 1, 100);
        backlight(&root, "b_firmware", "firmware", 300, 400);
        let (dir, max) = find(&root).unwrap();
        assert!(dir.ends_with("b_firmware"));
        assert_eq!(read(&dir, max), Some(0.75));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn never_turns_the_screen_off() {
        assert_eq!(raw(0., 1000), 10);
        assert_eq!(raw(0., 7), 1, "a coarse backlight keeps its lowest step");
        assert_eq!(raw(0.5, 1000), 500);
        assert_eq!(raw(2., 1000), 1000);
    }
}
