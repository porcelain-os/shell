//! The login screen. greetd starts it, and starts the desktop once it has ended.
//!
//! - Without anything after its name it opens niri, with only the login screen in it. If that
//!   can't be, on a computer whose graphics don't work, it falls back to greetd's text login.
//! - `--screen` is the first program inside that niri: it runs the window, and ends niri after it,
//!   however the window ended.
//! - `--window` is the window.
//! - `--niri-config` prints niri's settings, to check them when the image is built.

mod greetd;
mod people;
mod window;

use std::ffi::{OsStr, OsString};
use std::fs;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context as _, bail};
use porcelain_theme::DARK;
use porcelain_ui::niri;
use serde_json::json;

/// How often the login screen is tried before the text login.
const TRIES: usize = 3;

/// The desktop's own look, and nothing a person could start or see before they are logged in.
fn niri_config() -> String {
    // Between the start-up dots and the window's first picture.
    let color = DARK.desktop_top.mix(DARK.desktop_bottom, 0.5);
    let [r, g, b] = [color.r, color.g, color.b].map(|v| (v * 255.).round() as u8);
    let color = format!("#{r:02x}{g:02x}{b:02x}");
    format!(
        r##"// Written by porcelain-login.
include "/usr/share/niri/porcelain.kdl"
input {{
    keyboard {{
        numlock
    }}
    touchpad {{
        tap
        natural-scroll
    }}
}}
layout {{
    background-color "{color}"
}}
overview {{
    backdrop-color "{color}"
}}
hotkey-overlay {{
    skip-at-startup
}}
gestures {{
    hot-corners {{
        off
    }}
}}
recent-windows {{
    off
}}
xwayland-satellite {{
    off
}}
screenshot-path null
prefer-no-csd
animations {{
    window-open {{
        off
    }}
    window-close {{
        off
    }}
}}
window-rule {{
    open-fullscreen true
}}
"##
    )
}

fn runtime(name: &str) -> anyhow::Result<PathBuf> {
    let folder = std::env::var_os("XDG_RUNTIME_DIR").context("no XDG_RUNTIME_DIR")?;
    Ok(PathBuf::from(folder).join(name))
}

/// The window writes it when someone is logged in.
fn done_file() -> anyhow::Result<PathBuf> {
    runtime("porcelain-login.done")
}

fn itself() -> OsString {
    std::env::current_exe().map_or_else(|_| "porcelain-login".into(), Into::into)
}

/// Runs a program with what it says kept in the journal. On the console, the first word would take
/// the start-up picture off the screen; and niri throws away what the programs in it say.
fn to_journal(program: impl AsRef<OsStr>) -> Command {
    if !Path::new("/run/systemd/journal/stdout").exists() {
        return Command::new(program);
    }
    let mut told = Command::new("systemd-cat");
    told.args(["--identifier", "porcelain-login"]).arg(program);
    told
}

fn open_niri() -> anyhow::Result<()> {
    let done = done_file()?;
    let config = runtime("porcelain-login.kdl")?;
    fs::write(&config, niri_config())?;
    for _ in 0..TRIES {
        let _ = fs::remove_file(&done);
        let ended = to_journal("niri")
            .arg("-c")
            .arg(&config)
            .arg("--")
            .arg(itself())
            .arg("--screen")
            .status()
            .context("can't start niri")?;
        if done.exists() {
            return Ok(());
        }
        log::error!("the login screen ended without a login: {ended}");
    }
    bail!("the login screen doesn't work here");
}

fn screen() -> anyhow::Result<()> {
    let ended = to_journal(itself()).arg("--window").status();
    niri::request(&json!({ "Action": { "Quit": { "skip_confirmation": true } } }))?;
    let ended = ended.context("can't start the window")?;
    anyhow::ensure!(ended.success(), "the window: {ended}");
    Ok(())
}

fn main() -> anyhow::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    match std::env::args().nth(1).as_deref() {
        None => {
            let Err(err) = open_niri() else {
                return Ok(());
            };
            log::error!("{err:#}");
            let text = ["--cmd", greetd::DESKTOP];
            Err(Command::new("agreety").args(text).exec()).context("no text login either")
        }
        Some("--screen") => screen(),
        Some("--window") => {
            let done = done_file()?;
            window::run(&done)
        }
        Some("--niri-config") => {
            print!("{}", niri_config());
            Ok(())
        }
        Some(other) => bail!("unknown: {other}"),
    }
}
