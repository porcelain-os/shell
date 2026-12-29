//! What this computer can do, as the settings daemon found out: the pages show only what works
//! here, and say so where something doesn't. The daemon writes it to a file that is gone after
//! logging out, `$XDG_RUNTIME_DIR/porcelain/status.json`, whenever it changes.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::{env, fs, io};

use anyhow::Context as _;
use porcelain_ui::config::Watcher;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Status {
    /// Each connected display by its connector name, and whether night light works on it.
    pub night_light: BTreeMap<String, bool>,
    /// Whether niri takes the mouse, touchpad and keyboard settings.
    pub input: bool,
    /// Whether the computer has a battery.
    pub battery: bool,
    /// Whether there is a touchpad now. It changes when one is plugged in or out.
    pub touchpad: bool,
    /// Whether a touchpad can take a right click both in a corner and with two fingers.
    pub right_click: bool,
    /// Whether a touchpad has something that left-handed swaps even when a right click is two
    /// fingers, such as real buttons.
    pub touchpad_buttons: bool,
    /// Whether the computer can sleep.
    pub sleep: bool,
}

pub fn dir() -> PathBuf {
    env::var_os("XDG_RUNTIME_DIR")
        .filter(|dir| !dir.is_empty())
        .map_or_else(|| PathBuf::from("/nonexistent"), PathBuf::from)
        .join("porcelain")
}

/// `None` if the daemon isn't running or hasn't got that far.
pub fn load() -> Option<Status> {
    serde_json::from_str(&fs::read_to_string(dir().join("status.json")).ok()?).ok()
}

/// Wakes when the status changes: when its descriptor is readable, call `drain`, then `load`.
pub fn watcher() -> io::Result<Watcher> {
    Watcher::of(&dir())
}

/// Replaces the file at once, so a reader never sees half of it.
pub fn save(status: &Status) -> anyhow::Result<()> {
    let dir = dir();
    fs::create_dir_all(&dir).with_context(|| format!("can't create {}", dir.display()))?;
    let tmp = dir.join(".status.json.tmp");
    fs::write(&tmp, serde_json::to_string_pretty(status)?)
        .with_context(|| format!("can't write {}", tmp.display()))?;
    fs::rename(&tmp, dir.join("status.json")).context("can't replace the status file")
}
