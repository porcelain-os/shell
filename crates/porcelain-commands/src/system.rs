//! Running the system's own tools, and asking for administrator rights.

use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{Context as _, bail};

pub const PROGRAM: &str = "porcelain-commands";
const PATH: &str = "/usr/libexec/porcelain-commands";
pub const SUDO: [&str; 3] = ["/usr/bin/sudo", "-p", "Password: "];

pub fn is_admin() -> bool {
    rustix::process::geteuid().is_root()
}

/// Starts this command again as an administrator, who types the password. Only comes back if
/// that failed.
pub fn as_admin(name: &str, args: &[String]) -> anyhow::Error {
    let [sudo, options @ ..] = SUDO;
    let err = Command::new(sudo)
        .args(options)
        .args([PATH, name])
        .args(args)
        .exec();
    anyhow::Error::new(err).context("can't run sudo")
}

/// Runs a tool and returns what it prints. Its own words are the error.
pub fn output(program: &str, args: &[&str]) -> anyhow::Result<String> {
    let out = Command::new(program)
        .args(args)
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("can't run {program}"))?;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr);
        let said = said.trim();
        bail!(
            "{program}: {}",
            if said.is_empty() { "failed" } else { said }
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// The process ids of this user's programs with this name.
pub fn running(name: &str) -> Vec<i32> {
    let me = rustix::process::getuid().as_raw();
    processes()
        .filter(|pid| {
            use std::os::unix::fs::MetadataExt as _;
            let folder = format!("/proc/{pid}");
            let mine = std::fs::metadata(&folder).is_ok_and(|meta| meta.uid() == me);
            mine && program(*pid).is_some_and(|program| program == name)
        })
        .collect()
}

pub fn processes() -> impl Iterator<Item = i32> {
    std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
}

/// The file name of the program a process runs.
pub fn program(pid: i32) -> Option<String> {
    let path = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    let name = path.file_name()?.to_str()?;
    // An update replaced the file while it runs.
    Some(name.trim_end_matches(" (deleted)").to_owned())
}

pub fn exists(path: &str) -> bool {
    Path::new(path).exists()
}

/// Why nothing from the internet arrives, if that is clear.
pub fn offline() -> Option<&'static str> {
    if porcelain_ui::lockdown::load().is_some() {
        return Some("lockdown is on");
    }
    // Whether any network leads out of the house.
    let route = |file: &str, to: &str| {
        std::fs::read_to_string(file)
            .unwrap_or_default()
            .lines()
            .any(|line| line.contains(to) && !line.trim_end().ends_with(" lo"))
    };
    let out = route("/proc/net/route", "\t00000000\t")
        || route(
            "/proc/net/ipv6_route",
            "00000000000000000000000000000000 00 ",
        );
    (!out).then_some("no internet connection")
}
