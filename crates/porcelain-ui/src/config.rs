//! Porcelain's settings file, `~/.config/porcelain/settings.json`. The Settings app reads and
//! writes it, and it can be edited by hand; a change applies as soon as the file is saved.
//!
//! ```json
//! {
//!   "appearance": { "dark_mode": true, "reduce_transparency": false, "reduce_motion": false },
//!   "displays": {
//!     "Virtual-1": {
//!       "resolution": "1920x1080",
//!       "refresh_rate": 60.0,
//!       "scale": 1.25,
//!       "available": ["1920x1080@60", "1280x800@60"]
//!     }
//!   },
//!   "dock": { "pinned": ["foot", "porcelain-settings"] }
//! }
//! ```
//!
//! `available` is written by Porcelain for reference: the resolutions the display offers.
//! The settings daemon (`porcelain-settings --daemon`) passes the appearance to niri, for its
//! title bars; the bar and dock read it here.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::path::PathBuf;

use anyhow::Context as _;
use rustix::fs::inotify::{self, CreateFlags, WatchFlags};
use serde::{Deserialize, Serialize};

use crate::theme::Appearance;

/// The wallpapers of light and dark mode, from the OS image, and Porcelain's logo.
pub const LIGHT_WALLPAPER: &str = "/usr/share/backgrounds/porcelain/porcelain-light.png";
pub const DARK_WALLPAPER: &str = "/usr/share/backgrounds/porcelain/porcelain-dark.png";
pub const LOGO: &str = "/usr/share/porcelain-shell/logo.png";

/// What the file says at the top, for whoever opens it.
pub const ABOUT: &str = "Porcelain settings. Change a value and save: it applies at once. \
    appearance: dark_mode, reduce_transparency (solid instead of glass) and reduce_motion \
    (fades instead of slides), true or false. displays: resolution (\"WIDTHxHEIGHT\", one of \"available\"), refresh_rate (optional) and \
    scale (1.0 = 100%, 1.25, 1.5, 2.0...) for each display. dock: pinned apps, by the name of \
    their .desktop file.";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    #[serde(rename = "_about", default = "about")]
    pub about: String,
    #[serde(default)]
    pub appearance: Appearance,
    #[serde(default)]
    pub displays: BTreeMap<String, Display>,
    #[serde(default)]
    pub dock: Dock,
}

fn about() -> String {
    ABOUT.to_owned()
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            about: about(),
            appearance: Appearance::default(),
            displays: BTreeMap::new(),
            dock: Dock::default(),
        }
    }
}

/// One display, by its connector name (as niri names outputs).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Display {
    /// "WIDTHxHEIGHT"; `None` keeps the display's preferred mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<String>,
    /// Hz; `None` picks the highest for the resolution.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_rate: Option<f64>,
    /// 1.0 is 100%; `None` lets niri choose.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<f64>,
    /// Written by Porcelain: the modes the display offers, "WIDTHxHEIGHT@HZ".
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub available: Vec<String>,
}

impl Display {
    /// The resolution as width and height, if it's set and well formed.
    pub fn size(&self) -> Option<(u16, u16)> {
        let text = self.resolution.as_deref()?.trim();
        let (w, h) = text.split_once(['x', 'X', '×'])?;
        let (w, h) = (w.trim().parse().ok()?, h.trim().parse().ok()?);
        (w > 0 && h > 0).then_some((w, h))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Dock {
    /// Desktop entry ids (the .desktop file's name without the extension), in order.
    #[serde(default = "default_pinned")]
    pub pinned: Vec<String>,
}

impl Default for Dock {
    fn default() -> Self {
        Self {
            pinned: default_pinned(),
        }
    }
}

fn default_pinned() -> Vec<String> {
    vec!["foot".to_owned(), "porcelain-settings".to_owned()]
}

pub fn user_config_dir() -> PathBuf {
    env::var_os("XDG_CONFIG_HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .unwrap_or_else(|| PathBuf::from("/nonexistent"))
}

pub fn dir() -> PathBuf {
    user_config_dir().join("porcelain")
}

pub fn path() -> PathBuf {
    dir().join("settings.json")
}

/// Reads the settings. A missing file means the defaults; a broken one is an error (the user
/// may be halfway through an edit, so callers keep what they had).
pub fn load() -> anyhow::Result<Settings> {
    let path = path();
    match fs::read_to_string(&path) {
        Ok(text) => parse(&text).with_context(|| format!("{} isn't valid", path.display())),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Settings::default()),
        Err(err) => Err(err).with_context(|| format!("can't read {}", path.display())),
    }
}

/// The appearance settings, or `None` if the file is broken (the caller keeps what it has).
pub fn appearance() -> Option<Appearance> {
    match load() {
        Ok(settings) => Some(settings.appearance),
        Err(err) => {
            log::warn!("{err:#}");
            None
        }
    }
}

pub fn parse(text: &str) -> anyhow::Result<Settings> {
    Ok(serde_json::from_str(text)?)
}

/// Turns dark mode on or off in the settings file; everything that watches it follows.
pub fn set_dark_mode(on: bool) -> anyhow::Result<()> {
    let mut settings = load()?;
    settings.appearance.dark_mode = on;
    save(&settings)
}

/// Writes the settings, replacing the file at once (so a reader never sees half of it).
pub fn save(settings: &Settings) -> anyhow::Result<()> {
    let dir = dir();
    fs::create_dir_all(&dir).with_context(|| format!("can't create {}", dir.display()))?;
    let mut text = serde_json::to_string_pretty(settings)?;
    text.push('\n');
    let tmp = dir.join(".settings.json.tmp");
    fs::write(&tmp, text).with_context(|| format!("can't write {}", tmp.display()))?;
    fs::rename(&tmp, path()).context("can't replace the settings file")?;
    Ok(())
}

/// Watches the settings folder with inotify (editors replace files, so not the file itself).
pub struct Watcher {
    fd: OwnedFd,
}

impl Watcher {
    pub fn new() -> io::Result<Self> {
        let _ = fs::create_dir_all(dir());
        let fd = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK)?;
        let flags = WatchFlags::CLOSE_WRITE
            | WatchFlags::MOVED_TO
            | WatchFlags::CREATE
            | WatchFlags::DELETE
            | WatchFlags::ONLYDIR;
        inotify::add_watch(&fd, dir(), flags)?;
        Ok(Self { fd })
    }

    /// Drains pending events. Call when the fd is readable, then reload the settings.
    pub fn drain(&self) {
        let mut buf = [0u8; 4096];
        while let Ok(n) = rustix::io::read(&self.fd, &mut buf) {
            if n == 0 {
                break;
            }
        }
    }
}

impl AsFd for Watcher {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_file_means_the_defaults() {
        let settings = parse("{}").unwrap();
        assert_eq!(settings, Settings::default());
        assert_eq!(settings.dock.pinned, ["foot", "porcelain-settings"]);
    }

    #[test]
    fn reads_a_display() {
        let settings =
            parse(r#"{"displays":{"Virtual-1":{"resolution":"1920 x 1080","scale":1.25}}}"#)
                .unwrap();
        let display = &settings.displays["Virtual-1"];
        assert_eq!(display.size(), Some((1920, 1080)));
        assert_eq!(display.scale, Some(1.25));
        assert_eq!(display.refresh_rate, None);
    }

    #[test]
    fn a_bad_resolution_is_ignored() {
        for bad in ["1920", "axb", "0x1080", ""] {
            let display = Display {
                resolution: Some(bad.to_owned()),
                ..Display::default()
            };
            assert_eq!(display.size(), None, "{bad}");
        }
    }

    #[test]
    fn round_trips() {
        let mut settings = Settings::default();
        settings.displays.insert(
            "eDP-1".to_owned(),
            Display {
                resolution: Some("2560x1600".to_owned()),
                refresh_rate: Some(120.),
                scale: Some(1.5),
                available: vec!["2560x1600@120".to_owned()],
            },
        );
        let text = serde_json::to_string_pretty(&settings).unwrap();
        assert!(text.contains("_about"));
        assert_eq!(parse(&text).unwrap(), settings);
    }

    #[test]
    fn reads_the_appearance() {
        let settings = parse(r#"{"appearance":{"dark_mode":true}}"#).unwrap();
        assert_eq!(
            settings.appearance,
            Appearance {
                dark_mode: true,
                reduce_transparency: false,
                reduce_motion: false,
            }
        );
        assert_eq!(parse("{}").unwrap().appearance, Appearance::default());
    }

    #[test]
    fn broken_json_is_an_error() {
        assert!(parse("{\"displays\": ").is_err());
    }
}
