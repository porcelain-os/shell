//! What Files does with files, without a window: list a folder, copy, move, rename, trash, undo.
//!
//! The one rule here is that nobody loses a file:
//!
//! - Nothing is ever overwritten. A taken name gets a number, or the old one goes to the trash
//!   first when the user chose to replace it. The system checks the name as it puts the file
//!   there, so a file that appears at the last moment is safe too.
//! - What is copied grows under a hidden name next to its place, and gets its name when it is
//!   whole. If the copy stops or fails, that hidden piece is removed; if the power goes, it is
//!   removed the next time ([`clean_up`]).
//! - A move to another disk removes the original only after all of it is on the other disk and only
//!   if nobody changed it meanwhile.
//! - Undo never deletes: a copy that is undone goes to the trash.
//!
//! Everything here waits for the disk, so it never runs on the thread that draws the window.

mod about;
mod copy;
mod fault;
mod follow;
mod gone;
mod job;
mod list;
mod name;
mod parts;
mod person;
mod space;
mod sums;
mod sys;
mod trash;
mod undo;
pub mod wire;
mod work;

pub use about::{
    About, Count, RIGHTS, WRITE, about, count, set_owner, set_owner_inside, set_read_only,
    set_rights, set_rights_inside,
};
pub use fault::Fault;
pub use follow::{Follow, News, follow};
pub use gone::{delete, delete_all, finish, leftovers};
pub use job::{Clash, Control, OnClash, OnProblem, Phase, Problem, Progress, Quiet, Report, Talk};
pub use list::{By, Entry, Kind, Order, list, sort};
pub use name::{check as check_name, numbered};
pub use parts::{Part, Parts, clean_up};
pub use person::{Person, works_for};
pub use sums::{Sums, sums};
pub use sys::{Id, holds_fewer_names, xdg};
pub use trash::{
    Trash, Trashed, delete_for_good, is_in_trash, restore, restore_all, trash, trash_all, trashed,
};
pub use undo::{Back, Done, History, Step, undo, undo_some};
pub use work::{copy, move_to, new_folder, rename};
