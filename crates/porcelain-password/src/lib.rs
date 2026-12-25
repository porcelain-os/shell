//! The window that asks for a password, when something needs an administrator.
//!
//! polkit decides what needs one. It asks the session's agent, `porcelain-password`, which only
//! waits: it takes the questions one after the other and starts `porcelain-password-window` for
//! each. Only that window has the password, for as long as the question is open, and gives it to
//! nobody but polkit's own helper. The listener learns whether the question is over, not more.

pub mod agent;
pub mod helper;
pub mod people;
pub mod question;
pub mod seal;
pub mod secret;
pub mod words;
