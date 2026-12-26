//! The sudo mode of Files. The window never runs as root: it asks a small program that does, over a
//! socket, for one action at a time. This is what the two say to each other, and Files' side of it.
//!
//! The other side is `porcelain-files-helper`, which the system starts anew for each action.

mod client;
pub mod mode;
mod words;

pub use client::{
    Trouble, Way, about, allow, count, list, may_offer, run, set_owner, set_rights, state,
    take_back, undo,
};
pub use words::{
    Answer, Ask, LONGEST, Order, Refusal, SHORT, Say, State, Tell, Thing, line_of, read,
    read_up_to, write,
};

pub use porcelain_files_engine::Control;

/// Where the system listens for Files.
pub const SOCKET: &str = "/run/porcelain-files-helper.socket";
