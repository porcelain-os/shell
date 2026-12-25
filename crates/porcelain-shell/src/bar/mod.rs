//! The top bar: a layer-shell surface on every output, with workspace dots on the left, the
//! date and time in the middle, and Wi-Fi, sound, battery, the control center and notifications on
//! the right. It
//! wakes for Wayland input, a timer at each new minute, D-Bus signals, PipeWire and niri events,
//! and a change to the settings. Nothing polls.

pub mod app;
pub mod backlight;
#[cfg(not(feature = "preview"))]
pub mod check;
pub mod clock;
pub mod control;
pub mod dots;
pub mod menu;
pub mod popup;
#[cfg(feature = "preview")]
pub mod preview;
pub mod slider;
pub mod sound;
pub mod system;
pub mod view;

pub use app::Panel;

/// Updates from the threads that follow the system, for the main loop.
pub enum Message {
    Network(system::Network),
    NetworkDetails(system::NetworkDetails),
    /// Joining this Wi-Fi network failed.
    JoinFailed(String),
    Battery(Option<system::Battery>),
    Audio(sound::Audio),
    /// A key muted (true) or unmuted the microphone.
    Microphone(bool),
}
