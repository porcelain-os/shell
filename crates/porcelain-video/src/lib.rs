//! Videos for the Viewer. Like a PDF, a video isn't read by the Viewer itself: a second program, the
//! `decoder`, does that in a locked room (see `porcelain_room`). What it decodes with is FFmpeg,
//! which isn't a part of Porcelain: the person downloads it from Flathub when they first open a
//! video. The pictures come back in memory that both see, the sound and everything else on a line.

pub mod decoder;
#[allow(clippy::all, dead_code, nonstandard_style, unsafe_op_in_unsafe_fn)]
mod ff;
mod line;
pub mod picture;
mod room;
pub mod tries;

pub use line::{Ask, Tell};
pub use picture::{Area, Facts, Light, Look, Matrix};
pub use room::{Locked, Room, Start};

/// The sound always comes like this: so many a second, left and right.
pub const RATE: u32 = 48_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// It can't be read, or there is no picture in it.
    Broken,
    /// Its picture is larger than anything that can be shown.
    TooLarge,
    /// The decoder doesn't know what it is written in.
    Unknown,
    /// The decoder stopped.
    Gone,
    /// The downloaded files don't work with this program.
    Unfit,
    /// There is no room to read it in. It isn't read without one.
    NoRoom,
}
