//! Files, Porcelain's file browser: the window around `porcelain-files-engine`.

pub mod desk;
pub mod disks;
mod drags;
pub mod film;
mod held;
pub mod install;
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

use porcelain_ui::theme::Appearance;

pub use pane::Place;
pub use window::{Files, open, open_desktop, run};

/// What Slint makes of ui/windows.slint.
#[allow(clippy::all, clippy::pedantic)]
pub mod ui {
    slint::include_modules!();
}

/// Gives a window the user's colors.
fn dress<'a, W>(window: &'a W, appearance: Appearance)
where
    ui::Colors<'a>: slint::Global<'a, W>,
    ui::Theme<'a>: slint::Global<'a, W>,
{
    use ui::{Colors, Shades, Theme};
    porcelain_kit::dress!(window, appearance);
}
