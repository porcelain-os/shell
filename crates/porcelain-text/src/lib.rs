//! What the Text Editor does with text, without a window: changing it and taking that back,
//! finding, opening and saving files, and keeping what isn't saved yet.
//!
//! The text is a rope, so a change costs the same anywhere in it, however long it is, and a copy
//! for another thread is free.

pub mod file;
pub mod find;
pub mod kept;
mod tables;
mod text;

pub use ropey::Rope;
pub use text::{Changed, Chosen, How, Text};
