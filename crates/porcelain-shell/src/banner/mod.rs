//! The banner: a small pill at the bottom of the screen that shows for a moment what a key
//! changed (volume, mute, microphone, brightness, keyboard language). It exists only while it
//! shows: at rest there is no surface and no timer.
//!
//! `Panel::show` takes any `Content`, and showing again changes the banner that is there.

mod app;
pub mod keys;
mod view;

pub use app::Panel;
use porcelain_ui::paint::Icon;

/// What a banner shows.
#[derive(Debug, Clone, PartialEq)]
pub enum Content {
    /// An icon and a line, filled from 0.0 to 1.0.
    Level { icon: Icon, level: f64 },
    /// The keyboard's languages, with the one in use filled.
    Languages { names: Vec<String>, current: usize },
    /// Only an icon.
    Icon(Icon),
}
