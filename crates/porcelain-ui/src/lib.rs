//! What the Porcelain OS shell's clients (the top bar, the dock, the settings helper) share:
//! the GPU renderer and the pieces drawn with it, the design deck's theme and motion, the
//! settings, and niri's IPC.

pub mod about;
pub mod apps;
pub mod autohide;
pub mod canvas;
pub mod config;
pub mod folders;
pub mod liquid;
pub mod lockdown;
pub mod login;
pub mod motion;
pub mod niri;
pub mod paint;
pub mod render;
pub mod theme;
pub mod update;
