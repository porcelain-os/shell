//! `update` and `unupdate`: bootc's upgrade and rollback.
//!
//! `porcelain-update.service` does the work, so closing the Terminal doesn't stop it halfway,
//! and writes how far it is to a file that other programs can follow too. Everyone at the
//! computer may start it: the system fetches the same updates by itself.

use std::fs;
use std::io::{BufRead as _, BufReader};
use std::os::fd::AsRawFd as _;
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail};
use porcelain_ui::config::Watcher;
use porcelain_ui::{about, lockdown};
use rustix::event::{PollFd, PollFlags, poll};
use rustix::io::FdFlags;
use rustix::process::{Pid, PidfdFlags, pidfd_open};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::help::Help;
use crate::{system, ui};

pub const HELP: Help = Help {
    name: "update",
    short: "Gets the newest version of Porcelain OS",
    usage: "update",
    more: "The next restart uses it. After unupdate, this also turns automatic updates back\non.",
    options: &[],
    examples: &[],
};
pub const HELP_BACK: Help = Help {
    name: "unupdate",
    short: "Goes back to the version before the last update",
    usage: "unupdate",
    more: "Asks first, and the next restart uses it. Automatic updates stay off until the\nnext update. Your files stay as they are.",
    options: &[],
    examples: &[],
};
const SERVICE: &str = "porcelain-update.service";
const DIR: &str = lockdown::DIR;
const STATE: &str = "/run/porcelain/update.json";
/// While this is there, the system doesn't fetch updates by itself: it would undo going back.
/// Not in /etc, which goes back with the system.
const HELD: &str = "/var/lib/porcelain/updates-held";
/// Between two reports of the download.
const REPORT: Duration = Duration::from_millis(100); // not a design value

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum State {
    Looking,
    Downloading {
        bytes: u64,
        total: u64,
    },
    Installing,
    /// Used after the next restart.
    Ready {
        name: String,
    },
    UpToDate {
        name: String,
    },
    Failed {
        problem: String,
    },
}

pub fn run(args: &[String]) -> anyhow::Result<ExitCode> {
    match args {
        [] => follow(),
        [service] if service == "--service" => serve(),
        _ => ui::usage(args, &HELP).map_or_else(|| ui::wrong(&HELP), Ok),
    }
}

/// Starts the service and shows how it goes.
fn follow() -> anyhow::Result<ExitCode> {
    let watcher = Watcher::of(Path::new(DIR)).with_context(|| format!("can't watch {DIR}"))?;
    // Comes back when the update is done. One that is running already is simply followed.
    let service = Command::new("systemctl")
        .args(["--no-ask-password", "start", SERVICE])
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .context("can't start the update")?;
    let pid = Pid::from_raw(service.id().cast_signed()).context("no process")?;
    let ended = pidfd_open(pid, PidfdFlags::empty())?;
    let mut line = ui::Line::new();
    line.show("Looking for updates".to_owned());
    loop {
        let mut fds = [
            PollFd::new(&watcher, PollFlags::IN),
            PollFd::new(&ended, PollFlags::IN),
        ];
        match poll(&mut fds, None) {
            Ok(_) | Err(rustix::io::Errno::INTR) => {}
            Err(err) => return Err(err).context("can't wait"),
        }
        if !fds[1].revents().is_empty() {
            break;
        }
        watcher.drain();
        match load() {
            Some(State::Downloading { bytes, total }) if total > 0 => {
                let share = bytes as f64 / total as f64;
                let size = ui::dim(format!("{} of {}", ui::bytes(bytes), ui::bytes(total)));
                line.show(format!("{}  {:3.0}%  {size}", ui::bar(share), share * 100.));
            }
            Some(State::Installing) => line.show("Installing".to_owned()),
            _ => {}
        }
    }
    line.clear();
    let service = service.wait_with_output()?;
    match load() {
        Some(State::Failed { problem }) => bail!("{problem}"),
        Some(State::Ready { name }) if service.status.success() => {
            println!("{name} is ready, restart to use it");
        }
        Some(State::UpToDate { name }) if service.status.success() => {
            println!("Porcelain is up to date\n{}", ui::dim(name));
        }
        _ => bail!("{}", String::from_utf8_lossy(&service.stderr).trim()),
    }
    Ok(ExitCode::SUCCESS)
}

fn load() -> Option<State> {
    serde_json::from_str(&fs::read_to_string(STATE).ok()?).ok()
}

fn save(state: &State) -> anyhow::Result<()> {
    replace(Path::new(STATE), &serde_json::to_string(state)?)
}

/// At once, so that a reader never sees half of it.
pub fn replace(path: &Path, text: &str) -> anyhow::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let new = path.with_extension("new");
    fs::write(&new, text)?;
    fs::rename(&new, path).with_context(|| format!("can't write {}", path.display()))
}

/// The service, as root.
fn serve() -> anyhow::Result<ExitCode> {
    save(&State::Looking)?;
    let result = upgrade();
    let state = match result {
        Ok(state) => state,
        Err(err) => {
            eprintln!("{err:#}");
            let problem = system::offline().map_or_else(|| format!("{err:#}"), str::to_owned);
            State::Failed { problem }
        }
    };
    save(&state)?;
    Ok(match state {
        State::Failed { .. } => ExitCode::FAILURE,
        _ => ExitCode::SUCCESS,
    })
}

fn upgrade() -> anyhow::Result<State> {
    // Whoever asks for updates wants them again.
    if system::exists(HELD) {
        fs::remove_file(HELD).context("can't let updates in again")?;
    }
    let (progress, theirs) = std::io::pipe()?;
    let number = theirs.as_raw_fd();
    let mut command = Command::new("bootc");
    command
        .args(["upgrade", "--progress-fd", &number.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    // SAFETY: only a system call between fork and exec. The descriptor is open until then: the
    // command below is dropped after it started.
    unsafe {
        command.pre_exec(move || {
            let fd = std::os::fd::BorrowedFd::borrow_raw(number);
            Ok(rustix::io::fcntl_setfd(fd, FdFlags::empty())?)
        });
    }
    let bootc = command.spawn().context("can't run bootc")?;
    drop(command);
    // Or reading would never end.
    drop(theirs);
    let mut reported: Option<Instant> = None;
    for line in BufReader::new(progress).lines() {
        let Some(state) = step(&line?) else { continue };
        let downloading = matches!(state, State::Downloading { .. });
        let soon = reported.is_some_and(|at| at.elapsed() < REPORT);
        if !(downloading && soon) {
            save(&state)?;
            reported = downloading.then(Instant::now);
        }
    }
    let out = bootc.wait_with_output()?;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr);
        let last = said.lines().rev().find(|line| !line.trim().is_empty());
        bail!(
            "{}",
            last.unwrap_or("bootc failed").trim_start_matches("error: ")
        );
    }
    let versions = Versions::load()?;
    Ok(match (versions.staged, versions.booted) {
        (Some(staged), _) => State::Ready { name: staged.name },
        (None, booted) => State::UpToDate {
            name: booted.map(|booted| booted.name).unwrap_or_default(),
        },
    })
}

/// One line of bootc's progress.
fn step(line: &str) -> Option<State> {
    let step: Value = serde_json::from_str(line).ok()?;
    match step["type"].as_str()? {
        "ProgressBytes" => Some(State::Downloading {
            bytes: step["bytes"].as_u64()?,
            total: step["bytesTotal"].as_u64()?,
        }),
        // Pulling is counted in layers too; what comes after it is the installing.
        "ProgressSteps" if step["task"] != "pulling" => Some(State::Installing),
        _ => None,
    }
}

/// A version of the system on the disk.
#[derive(Debug, Clone, PartialEq)]
struct Version {
    /// "Porcelain OS 0.1 (24 December 2026)".
    name: String,
    /// When it was made, for comparing.
    built: String,
}

struct Versions {
    booted: Option<Version>,
    staged: Option<Version>,
    /// The other one: before an update the older, after going back the newer.
    rollback: Option<Version>,
    /// Whether that one is used after the next restart.
    queued: bool,
}

impl Versions {
    fn load() -> anyhow::Result<Self> {
        let status = system::output("bootc", &["status", "--format", "json"])?;
        let status: Value = serde_json::from_str(&status).context("can't read bootc's status")?;
        let status = &status["status"];
        let version = |which: &str| {
            let folder = folder(&status[which]["ostree"])?;
            let release = format!("{folder}/usr/share/porcelain/release");
            Some(describe(&fs::read_to_string(release).unwrap_or_default()))
        };
        Ok(Self {
            booted: version("booted"),
            staged: version("staged"),
            rollback: version("rollback"),
            queued: status["rollbackQueued"].as_bool().unwrap_or(false),
        })
    }
}

fn folder(ostree: &Value) -> Option<String> {
    let root = ostree["stateroot"].as_str().unwrap_or("default");
    let checksum = ostree["checksum"].as_str()?;
    let serial = ostree["deploySerial"].as_u64()?;
    Some(format!(
        "/sysroot/ostree/deploy/{root}/deploy/{checksum}.{serial}"
    ))
}

/// From what the image's build wrote about itself.
fn describe(release: &str) -> Version {
    let name = release.lines().next().unwrap_or("Porcelain OS");
    let built = release.lines().find_map(|line| line.strip_prefix("Built:"));
    Version {
        name: match about::built(release) {
            Some(day) => format!("{name} ({day})"),
            None => name.to_owned(),
        },
        built: built.unwrap_or_default().trim().to_owned(),
    }
}

pub fn back(args: &[String]) -> anyhow::Result<ExitCode> {
    if !args.is_empty() {
        return ui::usage(args, &HELP_BACK).map_or_else(|| ui::wrong(&HELP_BACK), Ok);
    }
    if !system::is_admin() {
        return Err(system::as_admin("unupdate", args));
    }
    // The earlier version may not know lockdown, and then nobody could turn it off.
    if lockdown::load().is_some() {
        bail!("lockdown is on");
    }
    let versions = Versions::load()?;
    let older = |version: &Version| {
        let booted = versions.booted.as_ref();
        booted.is_none_or(|booted| version.built < booted.built)
    };
    let Some(earlier) = versions.rollback.clone().filter(older) else {
        bail!("there is no earlier version");
    };
    // Doing it twice would go forward again.
    if !versions.queued {
        if !ui::ask(&format!("Go back to {}?", earlier.name))? {
            return Ok(ExitCode::FAILURE);
        }
        replace(Path::new(HELD), "")?;
        if let Err(err) = system::output("bootc", &["rollback"]) {
            let _ = fs::remove_file(HELD);
            return Err(err);
        }
        // What is ready isn't the update any more.
        let _ = fs::remove_file(STATE);
    }
    println!("{} is ready, restart to use it", earlier.name);
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_have_a_name_and_a_day() {
        let version = describe("Porcelain OS 0.1\nBase: x\nBuilt: 2026-12-24T12:00Z\n");
        assert_eq!(version.name, "Porcelain OS 0.1 (24 December 2026)");
        assert_eq!(version.built, "2026-12-24T12:00Z");
        assert_eq!(describe("").name, "Porcelain OS");
    }

    #[test]
    fn follows_bootcs_progress() {
        let bytes = r#"{"type":"ProgressBytes","task":"pulling","bytes":5,"bytesTotal":10}"#;
        assert_eq!(
            step(bytes),
            Some(State::Downloading {
                bytes: 5,
                total: 10
            })
        );
        let steps = r#"{"type":"ProgressSteps","task":"staging","steps":1,"stepsTotal":3}"#;
        assert_eq!(step(steps), Some(State::Installing));
        assert_eq!(step(r#"{"type":"Start","version":"1"}"#), None);
        assert_eq!(step("not json"), None);
    }

    #[test]
    fn finds_a_version_on_the_disk() {
        let ostree = serde_json::json!({"stateroot":"default","checksum":"ab12","deploySerial":1});
        let expected = "/sysroot/ostree/deploy/default/deploy/ab12.1";
        assert_eq!(folder(&ostree).as_deref(), Some(expected));
        assert_eq!(folder(&Value::Null), None);
    }
}
