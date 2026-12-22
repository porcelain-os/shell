//! The settings daemon, started with the session by `porcelain-settings --daemon`: applies the
//! settings file at login and whenever it is saved: the appearance to niri, the Terminal and GTK
//! apps, and the displays' settings to niri. It sleeps on inotify between saves; nothing polls.
//!
//! It is a program of its own because it always runs: with the window's code it would take three
//! times the memory.

use std::time::Duration;

use anyhow::Context as _;
use porcelain_settings::{apps, displays};
use porcelain_ui::config;
use rustix::event::{PollFd, PollFlags, poll};

fn main() -> anyhow::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let watcher = config::Watcher::new().context("can't watch the settings folder")?;
    apply();
    loop {
        let mut fds = [PollFd::new(&watcher, PollFlags::IN)];
        match poll(&mut fds, None) {
            Ok(_) => {}
            Err(rustix::io::Errno::INTR) => continue,
            Err(err) => return Err(err).context("can't wait for the settings file"),
        }
        // Editors save in a few steps (write a copy, rename it): let them finish.
        std::thread::sleep(Duration::from_millis(100)); // not a design value
        watcher.drain();
        apply();
    }
}

/// Applies the file's appearance, and its display settings where they differ from what niri
/// shows now.
fn apply() {
    let settings = match config::load() {
        Ok(settings) => settings,
        Err(err) => {
            // Probably halfway through an edit; the next save brings a new try.
            log::warn!("{err:#}");
            return;
        }
    };
    // niri's title bars follow the appearance; it skips a change that changes nothing.
    let request = serde_json::json!({ "SetPorcelain": settings.appearance });
    if let Err(err) = porcelain_ui::niri::request(&request) {
        log::warn!("can't set the appearance: {err:#}");
    }
    // After niri, so its crossfade covers the apps switching.
    apps::set_dark_mode(settings.appearance.dark_mode);
    let outputs = match displays::outputs() {
        Ok(outputs) => outputs,
        Err(err) => {
            log::warn!("can't list the displays: {err:#}");
            return;
        }
    };
    for (name, display) in &settings.displays {
        let Some(output) = outputs.get(name) else {
            continue;
        };
        for change in displays::changes(output, display) {
            log::info!("{name}: {change:?}");
            let request = serde_json::json!({
                "Output": { "output": name, "action": change.action() }
            });
            if let Err(err) = porcelain_ui::niri::request(&request) {
                log::warn!("can't change {name}: {err:#}");
            }
        }
    }
}
