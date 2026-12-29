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
//!   "control_center": { "items": ["network", "dark_mode", "brightness", "volume", "battery"] },
//!   "dock": { "pinned": ["foot", "porcelain-settings"] },
//!   "files": { "always_sudo": false },
//!   "text_editor": { "tabs": false, "save_after": 0.5 },
//!   "input": {
//!     "mouse": { "natural_scroll": false, "speed": 0.0, "scroll_speed": 1.0, "left_handed": false },
//!     "touchpad": {
//!       "natural_scroll": true, "speed": 0.0, "scroll_speed": 1.0, "left_handed": false,
//!       "tap_to_click": true, "right_click": "corner", "ignore_while_typing": true
//!     },
//!     "keyboard": {
//!       "layouts": [{ "layout": "us", "variant": "" }, { "layout": "cz", "variant": "qwerty" }],
//!       "switch_shortcut": "super_space", "repeat_delay": 600, "repeat_rate": 25
//!     }
//!   },
//!   "night_light": { "enabled": true, "start": "20:00", "end": "07:00", "strength": 50 },
//!   "power": {
//!     "battery": { "screen_off": 5, "sleep": 15 },
//!     "charger": { "screen_off": 10, "sleep": "never" }
//!   }
//! }
//! ```
//!
//! `available` is written by Porcelain for reference: the resolutions the display offers.
//! The settings daemon (`porcelain-settings --daemon`) applies the file: niri gets the
//! appearance, the displays and the input settings; night light and power are the daemon's own
//! work. The bar and dock read the appearance and the pinned apps here.

use std::collections::BTreeMap;
use std::env;
use std::fmt;
use std::fs;
use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::Duration;

use anyhow::Context as _;
use rustix::fs::inotify::{self, CreateFlags, WatchFlags};
use serde::de::{self, Deserializer};
use serde::{Deserialize, Serialize, Serializer};

use crate::apps;
use crate::theme::Appearance;

/// The wallpapers of light and dark mode, from the OS image, and Porcelain's logo.
pub const LIGHT_WALLPAPER: &str = "/usr/share/backgrounds/porcelain/porcelain-light.png";
pub const DARK_WALLPAPER: &str = "/usr/share/backgrounds/porcelain/porcelain-dark.png";
pub const LOGO: &str = "/usr/share/porcelain-shell/logo.png";

/// What the file says at the top, for whoever opens it.
pub const ABOUT: &str = "Porcelain settings. Change a value and save: it applies at once. \
    appearance: dark_mode, reduce_transparency (solid instead of glass) and reduce_motion \
    (fades instead of slides), true or false, and accent (optional, like \"#A3485E\"). \
    control_center: items, any of network, dark_mode, night_light, brightness, volume and battery. displays: resolution (\"WIDTHxHEIGHT\", one of \
    \"available\"), refresh_rate (optional) and scale (1.0 = 100%, 1.25, 1.5, 2.0...) for each \
    display. dock: pinned apps, by the name of their .desktop file. files: always_sudo \
    (starts in sudo mode, once that was allowed). text_editor: tabs (files open in tabs, not \
    in a window each) and save_after (minutes until a change is saved by itself, or \"never\"). input: mouse and touchpad \
    (speed -1.0 to 1.0, scroll_speed 1.0 = normal, right_click: corner or two_fingers) and keyboard (layouts, by xkb name, up to 4; \
    none keeps the one chosen when installing; switch_shortcut: super_space, alt_shift, \
    caps_lock or none; repeat_delay in milliseconds, repeat_rate per second). night_light: \
    start and end (\"HH:MM\") and strength (0 to 100). power: minutes until the screen turns \
    off and until the computer sleeps, or \"never\", on battery and on the charger. \
    wallpaper: a PNG picture of your own.";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    #[serde(rename = "_about", default = "about")]
    pub about: String,
    #[serde(default)]
    pub appearance: Appearance,
    #[serde(default)]
    pub control_center: ControlCenter,
    #[serde(default)]
    pub displays: BTreeMap<String, Display>,
    #[serde(default)]
    pub dock: Dock,
    #[serde(default)]
    pub files: Files,
    #[serde(default)]
    pub input: Input,
    #[serde(default)]
    pub night_light: NightLight,
    #[serde(default)]
    pub power: Power,
    #[serde(default)]
    pub text_editor: TextEditor,
    /// The user's own wallpaper: a PNG. Without one it is Porcelain's, light or dark.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wallpaper: Option<PathBuf>,
}

fn about() -> String {
    ABOUT.to_owned()
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            about: about(),
            appearance: Appearance::default(),
            control_center: ControlCenter::default(),
            displays: BTreeMap::new(),
            dock: Dock::default(),
            files: Files::default(),
            input: Input::default(),
            night_light: NightLight::default(),
            power: Power::default(),
            text_editor: TextEditor::default(),
            wallpaper: None,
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

/// What the control center has, in this order. Settings is always there.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ControlCenter {
    /// The names of [`Control`]s.
    pub items: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Network,
    DarkMode,
    NightLight,
    Brightness,
    Volume,
    Battery,
}

impl Control {
    pub const ALL: [(Self, &str); 6] = [
        (Self::Network, "network"),
        (Self::DarkMode, "dark_mode"),
        (Self::NightLight, "night_light"),
        (Self::Brightness, "brightness"),
        (Self::Volume, "volume"),
        (Self::Battery, "battery"),
    ];

    pub fn key(self) -> &'static str {
        Self::ALL[self as usize].1
    }
}

impl Default for ControlCenter {
    fn default() -> Self {
        let usual = Control::ALL.iter();
        let usual = usual.filter(|(control, _)| *control != Control::NightLight);
        Self {
            items: usual.map(|(_, key)| (*key).to_owned()).collect(),
        }
    }
}

impl ControlCenter {
    /// Each once. Names from a newer version are left alone, and not shown.
    pub fn controls(&self) -> Vec<Control> {
        let mut controls = Vec::new();
        for item in &self.items {
            let known = Control::ALL.iter().find(|(_, key)| key == item);
            if let Some((control, _)) = known
                && !controls.contains(control)
            {
                controls.push(*control);
            }
        }
        controls
    }
}

/// The Files app.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Files {
    /// It starts in sudo mode, once an administrator allowed that with their password.
    pub always_sudo: bool,
}

/// The Text Editor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TextEditor {
    /// Files open in tabs, and not in a window each.
    pub tabs: bool,
    /// How long after a change a file is saved by itself.
    pub save_after: After,
}

impl Default for TextEditor {
    fn default() -> Self {
        Self {
            tabs: false,
            save_after: After::minutes(0.5),
        }
    }
}

/// Mouse, touchpad and keyboard. niri's `SetInput` request takes it as it is.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Input {
    pub mouse: Mouse,
    pub touchpad: Touchpad,
    pub keyboard: Keyboard,
}

/// The slowest and fastest pointer, as libinput counts it; 0 is its own default.
pub const POINTER_SPEED: (f64, f64) = (-1., 1.);
/// The slowest and fastest scrolling; 1 is normal.
pub const SCROLL_SPEED: (f64, f64) = (0.1, 10.);
/// The shortest and longest time a key is held before it repeats, in milliseconds.
pub const REPEAT_DELAY: (u16, u16) = (100, 5000);
/// The slowest and fastest repeat, in letters per second; 0 never repeats.
pub const REPEAT_RATE: (u16, u16) = (0, 100);
/// How many keyboard layouts there can be at once.
pub const MAX_LAYOUTS: usize = 4;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mouse {
    /// The page follows the fingers, as on a phone or a Mac. Off is how Windows scrolls.
    pub natural_scroll: bool,
    /// Within [`POINTER_SPEED`].
    pub speed: f64,
    /// Within [`SCROLL_SPEED`].
    pub scroll_speed: f64,
    /// Swaps the left and right buttons.
    pub left_handed: bool,
}

impl Default for Mouse {
    fn default() -> Self {
        Self {
            natural_scroll: false,
            speed: 0.,
            scroll_speed: 1.,
            left_handed: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Touchpad {
    pub natural_scroll: bool,
    /// Within [`POINTER_SPEED`].
    pub speed: f64,
    /// Within [`SCROLL_SPEED`].
    pub scroll_speed: f64,
    pub left_handed: bool,
    pub tap_to_click: bool,
    /// For a touchpad that is one big button.
    pub right_click: RightClick,
    /// The touchpad rests while the keyboard is in use, so a palm doesn't move the pointer.
    pub ignore_while_typing: bool,
}

impl Default for Touchpad {
    fn default() -> Self {
        Self {
            natural_scroll: true,
            speed: 0.,
            scroll_speed: 1.,
            left_handed: false,
            tap_to_click: true,
            right_click: RightClick::Corner,
            ignore_while_typing: true,
        }
    }
}

/// What makes pressing the touchpad down a right click.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", from = "String")]
pub enum RightClick {
    /// A finger in the bottom right corner, or the left one when left-handed.
    #[default]
    Corner,
    /// Two fingers, wherever they are. One finger is a left click everywhere.
    TwoFingers,
}

impl From<String> for RightClick {
    /// Anything else is the corner too, which every such touchpad has.
    fn from(name: String) -> Self {
        match name.as_str() {
            "two_fingers" => Self::TwoFingers,
            _ => Self::Corner,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Keyboard {
    /// In the order the shortcut goes through them. Empty keeps the layout chosen in the
    /// installer; at most [`MAX_LAYOUTS`].
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub layouts: Vec<Layout>,
    /// Until one is picked, the one chosen in the installer stays; with `layouts` set here, it's
    /// Super+Space.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub switch_shortcut: Option<SwitchShortcut>,
    /// Within [`REPEAT_DELAY`].
    pub repeat_delay: u16,
    /// Within [`REPEAT_RATE`].
    pub repeat_rate: u16,
}

impl Default for Keyboard {
    fn default() -> Self {
        Self {
            layouts: Vec::new(),
            switch_shortcut: None,
            repeat_delay: 600,
            repeat_rate: 25,
        }
    }
}

/// A keyboard layout by its xkb names, such as "cz" and "qwerty". The variant may be empty.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Layout {
    pub layout: String,
    #[serde(default)]
    pub variant: String,
}

/// The keys that go to the next keyboard layout.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SwitchShortcut {
    #[default]
    SuperSpace,
    AltShift,
    /// Shift+Caps Lock is the real Caps Lock then.
    CapsLock,
    None,
}

impl Input {
    /// The same settings with every number inside its range.
    pub fn clamped(&self) -> Self {
        let within = |value: f64, (low, high): (f64, f64)| value.clamp(low, high);
        let mut input = self.clone();
        for (speed, scroll_speed) in [
            (&mut input.mouse.speed, &mut input.mouse.scroll_speed),
            (&mut input.touchpad.speed, &mut input.touchpad.scroll_speed),
        ] {
            *speed = within(*speed, POINTER_SPEED);
            *scroll_speed = within(*scroll_speed, SCROLL_SPEED);
        }
        let keyboard = &mut input.keyboard;
        keyboard.repeat_delay = keyboard.repeat_delay.clamp(REPEAT_DELAY.0, REPEAT_DELAY.1);
        keyboard.repeat_rate = keyboard.repeat_rate.clamp(REPEAT_RATE.0, REPEAT_RATE.1);
        input
    }
}

/// Warmer colors in the evening. The status file says which displays can do it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NightLight {
    /// Whether it comes on at `start`, every day.
    pub enabled: bool,
    pub start: TimeOfDay,
    /// May be earlier than `start`: then it is the next morning. The same time means all day.
    pub end: TimeOfDay,
    /// 0 (no change) to 100 (the warmest).
    pub strength: u8,
}

impl Default for NightLight {
    fn default() -> Self {
        Self {
            enabled: false,
            start: TimeOfDay::new(20, 0),
            end: TimeOfDay::new(7, 0),
            strength: 50,
        }
    }
}

/// A time on the clock, "HH:MM" in the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimeOfDay {
    /// Since midnight.
    minutes: u16,
}

impl TimeOfDay {
    /// Hours past 23 and minutes past 59 go around.
    pub const fn new(hour: u16, minute: u16) -> Self {
        Self {
            minutes: (hour % 24) * 60 + minute % 60,
        }
    }

    pub const fn hour(self) -> u16 {
        self.minutes / 60
    }

    pub const fn minute(self) -> u16 {
        self.minutes % 60
    }
}

impl fmt::Display for TimeOfDay {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{:02}:{:02}", self.hour(), self.minute())
    }
}

impl FromStr for TimeOfDay {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let parse = || {
            let (hour, minute) = text.trim().split_once(':')?;
            let (hour, minute) = (hour.parse().ok()?, minute.parse().ok()?);
            (hour < 24 && minute < 60).then(|| Self::new(hour, minute))
        };
        parse().ok_or("a time is written \"HH:MM\", from 00:00 to 23:59")
    }
}

impl Serialize for TimeOfDay {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for TimeOfDay {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(de::Error::custom)
    }
}

/// When an unused computer turns its screen off and goes to sleep.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(from = "WrittenPower")]
pub struct Power {
    pub battery: Idle,
    /// Also computers without a battery.
    pub charger: Idle,
}

impl Default for Power {
    fn default() -> Self {
        Self {
            battery: Idle {
                screen_off: After::minutes(5.),
                sleep: After::minutes(15.),
            },
            // It isn't draining, and may be busy: only the screen goes off.
            charger: Idle {
                screen_off: After::minutes(10.),
                sleep: After::NEVER,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Idle {
    pub screen_off: After,
    pub sleep: After,
}

/// Power as it may be written: what is missing has another default on battery than on the
/// charger.
#[derive(Default, Deserialize)]
#[serde(default)]
struct WrittenPower {
    battery: WrittenIdle,
    charger: WrittenIdle,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct WrittenIdle {
    screen_off: Option<After>,
    sleep: Option<After>,
}

impl From<WrittenPower> for Power {
    fn from(written: WrittenPower) -> Self {
        let or = |written: WrittenIdle, default: Idle| Idle {
            screen_off: written.screen_off.unwrap_or(default.screen_off),
            sleep: written.sleep.unwrap_or(default.sleep),
        };
        let default = Self::default();
        Self {
            battery: or(written.battery, default.battery),
            charger: or(written.charger, default.charger),
        }
    }
}

/// How long to wait without anyone at the computer: minutes in the file, or "never".
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct After(Option<f64>);

impl After {
    pub const NEVER: Self = Self(None);

    /// Zero and less mean never: a screen that is always off helps nobody.
    pub const fn minutes(minutes: f64) -> Self {
        if minutes > 0. {
            Self(Some(minutes))
        } else {
            Self::NEVER
        }
    }

    /// `None` is never.
    pub const fn as_minutes(self) -> Option<f64> {
        self.0
    }

    pub fn duration(self) -> Option<Duration> {
        self.0
            .and_then(|minutes| Duration::try_from_secs_f64(minutes * 60.).ok())
    }
}

impl Serialize for After {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            None => serializer.serialize_str("never"),
            Some(minutes) if minutes.fract() == 0. => serializer.serialize_u64(minutes as u64),
            Some(minutes) => serializer.serialize_f64(minutes),
        }
    }
}

impl<'de> Deserialize<'de> for After {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Written {
            Minutes(f64),
            Word(String),
        }
        match Written::deserialize(deserializer) {
            Ok(Written::Minutes(minutes)) => Ok(Self::minutes(minutes)),
            Ok(Written::Word(word)) if word.trim().eq_ignore_ascii_case("never") => Ok(Self::NEVER),
            _ => Err(de::Error::custom("write minutes, or \"never\"")),
        }
    }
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
        Ok(text) => {
            let mut settings =
                parse(&text).with_context(|| format!("{} isn't valid", path.display()))?;
            follow_apps(&mut settings.dock.pinned, apps::is_installed);
            Ok(settings)
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Settings::default()),
        Err(err) => Err(err).with_context(|| format!("can't read {}", path.display())),
    }
}

/// Apps that another one replaced: its place in the dock is the new one's, unless someone installed
/// the old one again.
fn follow_apps(pinned: &mut Vec<String>, installed: impl Fn(&str) -> bool) {
    const REPLACED: [(&str, &str); 1] = [("org.gnome.TextEditor", "porcelain-text-editor")];
    for (old, new) in REPLACED {
        let Some(at) = pinned.iter().position(|id| id == old) else {
            continue;
        };
        if installed(old) || !installed(new) {
            continue;
        }
        if pinned.iter().any(|id| id == new) {
            pinned.remove(at);
        } else {
            pinned[at] = new.into();
        }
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

/// Turns night light on or off, the same way.
pub fn set_night_light(on: bool) -> anyhow::Result<()> {
    let mut settings = load()?;
    settings.night_light.enabled = on;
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
/// The folder's descriptor turns readable when a file in it changes.
pub struct Watcher {
    fd: OwnedFd,
}

impl Watcher {
    pub fn new() -> io::Result<Self> {
        Self::of(&dir())
    }

    /// Watches another folder instead, which is made if it's missing.
    pub fn of(dir: &Path) -> io::Result<Self> {
        let _ = fs::create_dir_all(dir);
        let fd = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK)?;
        let flags = WatchFlags::CLOSE_WRITE
            | WatchFlags::MOVED_TO
            | WatchFlags::CREATE
            | WatchFlags::DELETE
            | WatchFlags::ONLYDIR;
        inotify::add_watch(&fd, dir, flags)?;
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
    fn a_replaced_app_keeps_its_place_in_the_dock() {
        let old = ["foot", "org.gnome.TextEditor", "firefox"].map(str::to_owned);
        let mut pinned = old.to_vec();
        follow_apps(&mut pinned, |id| id == "porcelain-text-editor");
        assert_eq!(pinned, ["foot", "porcelain-text-editor", "firefox"]);
        follow_apps(&mut pinned, |_| true);
        assert_eq!(pinned, ["foot", "porcelain-text-editor", "firefox"]);
        // Both are there, or neither: it means what it says.
        for all in [true, false] {
            let mut pinned = old.to_vec();
            follow_apps(&mut pinned, |_| all);
            assert_eq!(pinned, old);
        }
    }

    #[test]
    fn text_opens_in_windows_unless_tabs_are_on() {
        assert!(!parse("{}").unwrap().text_editor.tabs);
        assert!(
            parse(r#"{"text_editor":{"tabs":true}}"#)
                .unwrap()
                .text_editor
                .tabs
        );
    }

    #[test]
    fn text_is_saved_by_itself_unless_never() {
        let after = |text| parse(text).unwrap().text_editor.save_after;
        assert_eq!(after("{}"), After::minutes(0.5));
        let tabs = r#"{"text_editor":{"tabs":true}}"#;
        assert_eq!(after(tabs), After::minutes(0.5));
        let never = r#"{"text_editor":{"save_after":"never"}}"#;
        assert_eq!(after(never), After::NEVER);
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
                ..Appearance::default()
            }
        );
        assert_eq!(parse("{}").unwrap().appearance, Appearance::default());
    }

    #[test]
    fn the_control_center_shows_what_it_knows_once() {
        let of = |items: &str| {
            let text = format!(r#"{{"control_center":{{"items":{items}}}}}"#);
            parse(&text).unwrap().control_center
        };
        let odd = of(r#"["volume", "teleport", "network", "volume"]"#);
        assert_eq!(odd.controls(), [Control::Volume, Control::Network]);
        assert_eq!(odd.items.len(), 4);
        assert!(of("[]").controls().is_empty());
        assert_eq!(parse("{}").unwrap().control_center.controls().len(), 5);
        assert!(
            Control::ALL
                .iter()
                .all(|(control, key)| control.key() == *key)
        );
    }

    #[test]
    fn the_accent_is_written_like_on_the_web() {
        let own = |accent: &str| {
            let settings = parse(&format!(r#"{{"appearance":{{"accent":{accent}}}}}"#));
            settings.unwrap().appearance
        };
        let green = own(r##""#2E7D32""##);
        assert_eq!(green.accent.unwrap().to_string(), "#2E7D32");
        assert_ne!(
            green.palette().accent,
            Appearance::default().palette().accent
        );
        let text = serde_json::to_value(green).unwrap();
        assert_eq!(text["accent"], "#2E7D32");
        // Not a color, or none: Porcelain's own.
        assert_eq!(own(r#""blueish""#), Appearance::default());
        assert_eq!(own("null"), Appearance::default());
        let text = serde_json::to_value(Appearance::default()).unwrap();
        assert!(text.get("accent").is_none());
    }

    #[test]
    fn broken_json_is_an_error() {
        assert!(parse("{\"displays\": ").is_err());
    }

    #[test]
    fn input_starts_as_agreed() {
        let input = serde_json::to_value(Settings::default().input).unwrap();
        assert_eq!(
            input,
            serde_json::json!({
                "mouse": {
                    "natural_scroll": false, "speed": 0.0, "scroll_speed": 1.0, "left_handed": false
                },
                "touchpad": {
                    "natural_scroll": true, "speed": 0.0, "scroll_speed": 1.0,
                    "left_handed": false, "tap_to_click": true, "right_click": "corner",
                    "ignore_while_typing": true
                },
                "keyboard": { "repeat_delay": 600, "repeat_rate": 25 }
            })
        );
    }

    #[test]
    fn a_missing_field_keeps_its_own_default() {
        let input = parse(
            r#"{"input":{"touchpad":{"speed":0.5},"keyboard":{"layouts":[{"layout":"cz"}]}}}"#,
        )
        .unwrap()
        .input;
        assert_eq!(input.mouse, Mouse::default());
        assert!(input.touchpad.natural_scroll && input.touchpad.tap_to_click);
        assert_eq!(input.touchpad.speed, 0.5);
        assert_eq!(input.keyboard.layouts[0].variant, "");
        assert_eq!(input.keyboard.repeat_rate, 25);
    }

    #[test]
    fn an_unknown_right_click_is_the_corner() {
        let right_click = |touchpad: &str| {
            let settings = parse(&format!(r#"{{"input":{{"touchpad":{touchpad}}}}}"#)).unwrap();
            settings.input.touchpad.right_click
        };
        assert_eq!(right_click("{}"), RightClick::Corner);
        assert_eq!(
            right_click(r#"{"right_click":"corner"}"#),
            RightClick::Corner
        );
        assert_eq!(
            right_click(r#"{"right_click":"elbow"}"#),
            RightClick::Corner
        );
        let two = r#"{"right_click":"two_fingers"}"#;
        assert_eq!(right_click(two), RightClick::TwoFingers);
        assert_eq!(
            serde_json::to_value(RightClick::TwoFingers).unwrap(),
            "two_fingers"
        );
    }

    #[test]
    fn input_numbers_stay_in_range() {
        let input = parse(
            r#"{"input":{"mouse":{"speed":9,"scroll_speed":0},"keyboard":{"repeat_delay":1,"repeat_rate":0}}}"#,
        )
        .unwrap()
        .input
        .clamped();
        assert_eq!((input.mouse.speed, input.mouse.scroll_speed), (1., 0.1));
        assert_eq!(input.keyboard.repeat_delay, 100);
        assert_eq!(input.keyboard.repeat_rate, 0);
    }

    #[test]
    fn times_of_day() {
        let light = parse(r#"{"night_light":{"enabled":true,"start":"9:05"}}"#)
            .unwrap()
            .night_light;
        assert_eq!((light.start.hour(), light.start.minute()), (9, 5));
        assert_eq!(light.start.to_string(), "09:05");
        assert_eq!(light.end, TimeOfDay::new(7, 0));
        for bad in ["24:00", "12:60", "noon", "", "-1:00"] {
            assert!(bad.parse::<TimeOfDay>().is_err(), "{bad}");
        }
    }

    #[test]
    fn minutes_or_never() {
        let power = parse(r#"{"power":{"battery":{"screen_off":0.5,"sleep":"Never"},"charger":{"screen_off":0}}}"#)
            .unwrap()
            .power;
        assert_eq!(
            power.battery.screen_off.duration(),
            Some(Duration::from_secs(30))
        );
        assert_eq!(power.battery.sleep, After::NEVER);
        assert_eq!(power.charger.screen_off, After::NEVER);
        let power = parse(r#"{"power":{"battery":{"screen_off":1}}}"#)
            .unwrap()
            .power;
        assert_eq!(power.battery.sleep, Power::default().battery.sleep);
        assert_eq!(power.charger, Power::default().charger);
        assert!(parse(r#"{"power":{"battery":{"sleep":"soon"}}}"#).is_err());
        assert_eq!(
            serde_json::to_string(&Power::default()).unwrap(),
            r#"{"battery":{"screen_off":5,"sleep":15},"charger":{"screen_off":10,"sleep":"never"}}"#
        );
    }
}
