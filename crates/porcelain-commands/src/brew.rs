//! `brew`: Homebrew, which isn't part of the system. The first time, it's installed with
//! Homebrew's own installer; from then on this hands over to it.

use std::fs::{self, File};
use std::os::unix::process::CommandExt as _;
use std::process::{Command, ExitCode, Stdio};
use std::{env, io};

use anyhow::{Context as _, bail};

use crate::help::Help;
use crate::{system, ui};

pub const HELP: Help = Help {
    name: "brew",
    short: "Installs more programs, with Homebrew",
    usage: "brew [command ...]",
    more: "The first time, it installs Homebrew itself, 230 MB, and asks before. brew help\nshows everything it can do.",
    options: &[],
    examples: &[
        ("brew search video", "Looks for programs"),
        ("brew install ffmpeg", "Installs one"),
        ("brew upgrade", "Updates all of them"),
    ],
};
const BREW: &str = "/home/linuxbrew/.linuxbrew/bin/brew";
const INSTALLER: &str = "https://raw.githubusercontent.com/Homebrew/install/HEAD/install.sh";

pub fn run(args: &[String]) -> anyhow::Result<ExitCode> {
    if !system::exists(BREW) {
        // From then on Homebrew's own.
        if let Some(done) = ui::usage(args, &HELP) {
            return Ok(done);
        }
        if system::is_admin() {
            bail!("Homebrew doesn't run as an administrator");
        }
        if !ui::ask("Install Homebrew, 230 MB?")? {
            return Ok(ExitCode::FAILURE);
        }
        install()?;
        if args.is_empty() {
            println!("Homebrew is installed");
            return Ok(ExitCode::SUCCESS);
        }
    }
    Err(Command::new(BREW).args(args).exec()).context("can't start Homebrew")
}

fn install() -> anyhow::Result<()> {
    let installer = system::output("curl", &["-fsSL", "--retry", "2", INSTALLER])
        .context("can't get Homebrew")?;
    // It asks for no password itself without a Terminal of its own.
    let [sudo, options @ ..] = system::SUDO;
    let status = Command::new(sudo).args(options).arg("-v").status()?;
    if !status.success() {
        bail!("needs an administrator");
    }

    let folder = env::var_os("XDG_RUNTIME_DIR").map_or_else(env::temp_dir, Into::into);
    let said = folder.join(format!("brew-{}.log", std::process::id()));
    let log = File::create(&said).context("can't write a log")?;
    let mut line = ui::Line::new();
    line.show("Installing Homebrew".to_owned());
    let status = Command::new("/bin/bash")
        .args(["-c", &installer])
        .env("NONINTERACTIVE", "1")
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .status()?;
    line.clear();
    let words = fs::read_to_string(&said).unwrap_or_default();
    let _ = fs::remove_file(&said);
    if !status.success() || !system::exists(BREW) {
        let end: Vec<_> = words.lines().rev().take(10).collect();
        for line in end.iter().rev() {
            eprintln!("{line}");
        }
        bail!("Homebrew couldn't be installed");
    }
    // Homebrew counts what people install unless it's told not to.
    let quiet = Command::new(BREW)
        .args(["analytics", "off"])
        .stdout(io::stderr())
        .status()?;
    if !quiet.success() {
        eprintln!("brew: Homebrew's analytics are still on");
    }
    Ok(())
}
