//! Files, Porcelain's file browser: the window around `porcelain-files-engine`.

mod looks;
mod model;
mod pane;
pub mod places;
pub mod sticks;
mod window;
mod words;
mod work;

pub use pane::Place;
pub use window::{Files, open, run};

/// What Slint makes of ui/files.slint.
#[allow(clippy::all, clippy::pedantic)]
pub mod ui {
    slint::include_modules!();
}
