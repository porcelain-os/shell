//! Files, Porcelain's file browser: the window around `porcelain-files-engine`.

pub mod disks;
pub mod film;
mod looks;
mod model;
mod openers;
mod pane;
pub mod paper;
pub mod pick;
pub mod pinch;
pub mod places;
pub mod properties;
pub mod sticks;
mod sudo;
pub mod text;
pub mod viewer;
mod window;
mod words;
mod work;

pub use pane::Place;
pub use window::{Files, open, run};

/// What Slint makes of ui/windows.slint.
#[allow(clippy::all, clippy::pedantic)]
pub mod ui {
    slint::include_modules!();
}
