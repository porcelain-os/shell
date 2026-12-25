//! `ereset`: starts the bar, the dock and the settings daemon again. Open apps stay open.
//! `ereset all` starts niri again, and with it everything on the screen.

use std::process::ExitCode;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail};
use porcelain_ui::niri;
use rustix::process::{Pid, Signal, kill_process};
use serde_json::json;

use crate::help::Help;
use crate::{system, ui};

pub const HELP: Help = Help {
    name: "ereset",
    short: "Restarts the bar, the dock and the settings",
    usage: "ereset [all]",
    more: "For when something on the desktop is stuck. Your apps stay open.",
    options: &[(
        "all",
        "Restarts the whole desktop, which closes every app. Asks first.",
    )],
    examples: &[],
};
const SHELL: &str = "porcelain-shell.service";
const DAEMON: &str = "porcelain-settings-daemon";
const PATIENCE: Duration = Duration::from_secs(10); // not a design value
const STEP: Duration = Duration::from_millis(20); // not a design value

pub fn run(args: &[String]) -> anyhow::Result<ExitCode> {
    if let Some(done) = ui::usage(args, &HELP) {
        return Ok(done);
    }
    match args {
        [] => desktop(),
        [all] if all == "all" => everything(),
        _ => ui::wrong(&HELP),
    }
}

fn desktop() -> anyhow::Result<ExitCode> {
    forgive();
    system::output("systemctl", &["--user", "restart", SHELL])?;

    let old = system::running(DAEMON);
    for pid in &old {
        if let Some(pid) = Pid::from_raw(*pid) {
            let _ = kill_process(pid, Signal::TERM);
        }
    }
    wait("the settings daemon doesn't stop", || {
        system::running(DAEMON).iter().all(|pid| !old.contains(pid))
    })?;
    // As niri does at login.
    let command = json!({ "command": ["porcelain-settings", "--daemon"] });
    niri::request(&json!({ "Action": { "Spawn": command } }))?;

    wait("the bar and the dock don't come back", || {
        let layers = niri::request(&json!("Layers"))
            .unwrap_or_default()
            .to_string();
        layers.contains("\"porcelain-bar\"") && layers.contains("\"porcelain-dock\"")
    })?;
    wait("the settings daemon doesn't come back", || {
        !system::running(DAEMON).is_empty()
    })?;
    println!("Restarted");
    Ok(ExitCode::SUCCESS)
}

/// systemd gives up on a program that stopped too often. That includes each time niri went away
/// under it.
fn forgive() {
    let _ = system::output("systemctl", &["--user", "reset-failed", SHELL]);
}

fn everything() -> anyhow::Result<ExitCode> {
    if !ui::ask("Close all apps and restart the desktop?")? {
        return Ok(ExitCode::FAILURE);
    }
    forgive();
    // This Terminal goes too, so nobody waits for the end.
    system::output(
        "systemctl",
        &["--user", "--no-block", "restart", "niri.service"],
    )
    .context("can't restart the desktop")?;
    Ok(ExitCode::SUCCESS)
}

fn wait(problem: &str, done: impl Fn() -> bool) -> anyhow::Result<()> {
    let start = Instant::now();
    while !done() {
        if start.elapsed() > PATIENCE {
            bail!("{problem}");
        }
        thread::sleep(STEP);
    }
    Ok(())
}
