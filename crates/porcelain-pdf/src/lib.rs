//! PDFs for the Viewer. A file from the internet can be made to harm what reads it, so the Viewer
//! never does that itself: a second program, `reader`, reads the file. It is started in a `room`
//! without a network, without any file but this one, and with little it may ask the system for. It
//! answers two questions only: how a part of a page looks, and which letters are where.

mod line;
mod lock;
pub mod reader;
mod room;
mod words;

pub use room::{Bare, Locked, Room, Start};
pub use words::{Index, Wanted, Words};

/// In points, from the page's upper left corner. A point is 1/72 of an inch.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub fn right(&self) -> f32 {
        self.x + self.width
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.height
    }

    /// The smallest one around both.
    pub fn with(self, other: Self) -> Self {
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        Self {
            x,
            y,
            width: self.right().max(other.right()) - x,
            height: self.bottom().max(other.bottom()) - y,
        }
    }
}

/// A part of a page to draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    pub page: u32,
    /// How large the whole page is, in pixels.
    pub whole: (u32, u32),
    /// Which of these pixels are wanted: left, top, width and height.
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Part {
    pub fn whole(page: u32, whole: (u32, u32)) -> Self {
        Self {
            page,
            whole,
            x: 0,
            y: 0,
            width: whole.0,
            height: whole.1,
        }
    }

    pub fn bytes(&self) -> usize {
        self.width as usize * self.height as usize * 4
    }
}

/// The letters of a page in the order they were written, as the file says it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Letters {
    pub text: String,
    /// Where each ends in the text, and where it is on the page.
    pub all: Vec<(u32, Rect)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// It needs a password, or another one.
    Locked,
    /// It can't be read.
    Broken,
    /// The reader stopped, now or before. In a new room it may work.
    Gone,
    /// It took too long.
    Slow,
    /// There is no room to read it in. It isn't read without one.
    NoRoom,
}
