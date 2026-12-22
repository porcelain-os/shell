//! porcelain-settings: Porcelain's settings, as a JSON file until there is a settings app.
//!
//! - `porcelain-settings` (the "Settings" app): fills in the displays niri knows about, with
//!   their current resolution and scale and the resolutions they offer, then opens the file in
//!   Text Editor.
//! - `porcelain-settings --daemon` (started with the session): applies the file at login and
//!   whenever it is saved: the appearance to niri, the Terminal and GTK apps, and the displays'
//!   settings to niri. It sleeps on inotify between saves; nothing polls.

mod apps;
mod displays;

use std::os::unix::process::CommandExt as _;
use std::process::Command;
use std::time::Duration;

use anyhow::Context as _;
use porcelain_ui::config;
use rustix::event::{PollFd, PollFlags, poll};

/// The app that opens the settings file.
const EDITOR: &str = "gnome-text-editor";

fn main() -> anyhow::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    match std::env::args().nth(1).as_deref() {
        None => open(),
        Some("--daemon") => daemon(),
        Some("--version") => {
            println!("porcelain-settings {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some(other) => anyhow::bail!("unknown argument {other}; use --daemon or nothing"),
    }
}

/// Brings the file up to date with the connected displays, then opens it.
fn open() -> anyhow::Result<()> {
    match config::load() {
        Ok(mut settings) => {
            let before = settings.clone();
            match displays::outputs() {
                Ok(outputs) => displays::fill_in(&mut settings, &outputs),
                Err(err) => log::warn!("can't list the displays: {err:#}"),
            }
            if settings != before || !config::path().exists() {
                config::save(&settings)?;
            }
        }
        // A broken file is opened as it is, to be fixed.
        Err(err) => log::warn!("{err:#}"),
    }
    let err = Command::new(EDITOR).arg(config::path()).exec();
    Err(err).with_context(|| format!("can't start {EDITOR}"))
}

fn daemon() -> anyhow::Result<()> {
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
