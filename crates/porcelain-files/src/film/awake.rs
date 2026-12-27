//! Keeps the screen on while a video plays.

use std::sync::mpsc::{Sender, channel};
use std::thread;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(2); // not a design value

/// For as long as this is there. The system is asked on another thread, as it may take its time.
pub struct Awake {
    _until_dropped: Sender<()>,
}

impl Awake {
    pub fn new() -> Self {
        let (keep, end) = channel();
        thread::spawn(move || match lock() {
            Ok(_lock) => {
                // Until the other end is gone.
                let _ = end.recv();
            }
            Err(err) => log::info!("the screen may turn off during the video: {err}"),
        });
        Self {
            _until_dropped: keep,
        }
    }
}

fn lock() -> Result<dbus::arg::OwnedFd, dbus::Error> {
    let bus = dbus::blocking::Connection::new_system()?;
    let logind = bus.with_proxy("org.freedesktop.login1", "/org/freedesktop/login1", TIMEOUT);
    let (lock,): (dbus::arg::OwnedFd,) = logind.method_call(
        "org.freedesktop.login1.Manager",
        "Inhibit",
        ("idle", "Viewer", "A video is playing", "block"),
    )?;
    Ok(lock)
}
