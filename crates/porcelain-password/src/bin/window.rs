//! porcelain-password-window: asks one question of polkit's and ends with it. The listener starts
//! it and tells it what to say. The password is typed here, goes to polkit's own helper, and is
//! nowhere else.

#[path = "window/check.rs"]
mod check;
#[path = "window/keys.rs"]
mod keys;
#[path = "window/screen.rs"]
mod screen;
#[path = "window/watch.rs"]
mod watch;

use std::os::fd::AsFd as _;
use std::os::unix::net::UnixStream;

use anyhow::{Context as _, bail};
use porcelain_password::question::Question;
use porcelain_password::seal;

slint::include_modules!();

fn main() -> anyhow::Result<()> {
    seal::seal();
    watch::within(watch::START);
    let mut listener = UnixStream::from(std::io::stdin().as_fd().try_clone_to_owned()?);
    // Otherwise any program could have the real window say what it likes.
    if !seal::is_ours(listener.as_fd()).context("nobody asked")? {
        bail!("only porcelain-password may ask");
    }
    let question = Question::receive(&mut listener).context("no question")?;
    screen::run(question, listener)
}
