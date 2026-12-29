//! porcelain-settings: Porcelain's settings.
//!
//! - `porcelain-settings` (the "Settings" app): a window that shows and changes the settings
//!   file. It only writes the file; the daemon applies it.
//! - `porcelain-settings --daemon` (started with the session): becomes the settings daemon,
//!   `porcelain-settings-daemon`, which applies the file.
//! - `porcelain-settings --check-credits file`: whether the credits can be read, for the build of
//!   the system.

mod controls;
mod credits;
mod hints;
mod pages;
mod pictures;
mod screens;
mod storage;
mod wallpaper;
mod window;

use std::os::unix::process::CommandExt as _;
use std::process::Command;

use anyhow::Context as _;

fn main() -> anyhow::Result<()> {
    // Slint's accessibility support logs every D-Bus handshake at info.
    let filter = env_logger::Env::default().default_filter_or("info,zbus=warn,tracing=warn");
    env_logger::Builder::from_env(filter).init();
    match std::env::args().nth(1).as_deref() {
        None => window::run(),
        Some("--daemon") => daemon(),
        Some("--check-credits") => {
            let file = std::env::args_os().nth(2).context("which file?")?;
            credits::check(file.as_ref())
        }
        Some("--version") => {
            println!("porcelain-settings {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some(other) => anyhow::bail!("unknown argument {other}; use --daemon or nothing"),
    }
}

/// Turns this process into the daemon, which is installed next to it.
fn daemon() -> anyhow::Result<()> {
    let daemon = std::env::current_exe()?.with_file_name("porcelain-settings-daemon");
    let err = Command::new(&daemon).exec();
    Err(err).with_context(|| format!("can't start {}", daemon.display()))
}
