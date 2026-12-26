//! `stimulant`: keeps the computer awake, with the flags of macOS's caffeinate.
//!
//! It holds logind's locks, which the settings daemon follows: "sleep" keeps the computer awake
//! while the screen may turn off, "idle" keeps the screen on too. They end with the process,
//! however it ends.

use std::cell::Cell;
use std::os::fd::{AsFd as _, BorrowedFd, OwnedFd};
use std::os::unix::process::ExitStatusExt as _;
use std::process::{Command, ExitCode};
use std::rc::Rc;
use std::time::Duration;

use anyhow::{Context as _, bail};
use chrono::Local;
use dbus::arg::PropMap;
use dbus::blocking::LocalConnection;
use dbus::blocking::stdintf::org_freedesktop_dbus::Properties as _;
use dbus::channel::{BusType, Channel, MatchingReceiver as _};
use dbus::message::MatchRule;
use rustix::event::{PollFd, PollFlags, poll};
use rustix::process::{Pid, PidfdFlags, pidfd_open};
use rustix::time::{
    Itimerspec, TimerfdClockId, TimerfdFlags, TimerfdTimerFlags, Timespec, timerfd_create,
    timerfd_settime,
};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::{Connection, Dispatch, QueueHandle, delegate_noop};
use wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1;
use wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1;

use crate::help::Help;
use crate::{time, ui};

pub const HELP: Help = Help {
    name: "stimulant",
    short: "Keeps the computer awake",
    usage: "stimulant [-dimsu] [-t seconds] [-w pid] [2h | until 18:00 | command ...]",
    more: "Until Ctrl+C, or as long as you say. The screen may turn off.",
    options: &[
        (
            "-i",
            "Keeps the computer awake, the same as without options",
        ),
        ("-d", "Keeps the screen on too"),
        ("-s", "Only while charging, but also with the lid closed"),
        (
            "-u",
            "Turns the screen on and keeps it on, 5 seconds by itself",
        ),
        (
            "-m",
            "Has no effect here, it's only there because Macs have it",
        ),
        ("-t seconds", "For this long"),
        ("-w pid", "Until this process ends"),
        ("2h", "For this long, also 90m or 1h30m"),
        ("until 18:00", "Until this time"),
        ("command ...", "Runs it, and ends with it"),
    ],
    examples: &[
        ("stimulant 2h", "Awake for two hours"),
        (
            "stimulant -d until 18:00",
            "With the screen on, until 18:00",
        ),
        ("stimulant -s make", "On the charger, as long as make runs"),
    ],
};

const LOGIND: &str = "org.freedesktop.login1";
const LOGIND_PATH: &str = "/org/freedesktop/login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";
/// logind's answer while the computer goes to sleep.
const SLEEPING: &str = "org.freedesktop.login1.OperationInProgress";
const UPOWER: &str = "org.freedesktop.UPower";
const UPOWER_PATH: &str = "/org/freedesktop/UPower";
const TIMEOUT: Duration = Duration::from_secs(5); // not a design value
/// How long `-u` lasts by itself, as on a Mac.
const ACTIVE: Duration = Duration::from_secs(5); // not a design value

#[derive(Debug, Default, PartialEq)]
struct Options {
    display: bool,
    idle: bool,
    disk: bool,
    system: bool,
    active: bool,
    end: Option<End>,
    process: Option<i32>,
    command: Vec<String>,
}

#[derive(Debug, PartialEq, Clone)]
enum End {
    After(Duration),
    /// A time of day.
    At(String),
}

fn parse(args: &[String]) -> Option<Options> {
    let mut options = Options::default();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let Some(flags) = arg.strip_prefix('-').filter(|flags| !flags.is_empty()) else {
            // The first word that is no flag: a time, or a command with its own arguments.
            let words: Vec<String> = std::iter::once(arg).chain(rest).cloned().collect();
            match words.as_slice() {
                [word] if time::length(word).is_some() => {
                    options.end = time::length(word).map(End::After);
                }
                [word, at] if word == "until" => {
                    time::next(at, Local::now())?;
                    options.end = Some(End::At(at.clone()));
                }
                _ => options.command = words,
            }
            break;
        };
        if flags == "-" {
            options.command = rest.cloned().collect();
            break;
        }
        for (i, flag) in flags.char_indices() {
            match flag {
                'd' => options.display = true,
                'i' => options.idle = true,
                'm' => options.disk = true,
                's' => options.system = true,
                'u' => options.active = true,
                't' | 'w' => {
                    // "-t60" and "-t 60".
                    let value = match &flags[i + 1..] {
                        "" => rest.next()?.as_str(),
                        value => value,
                    };
                    if flag == 'w' {
                        options.process = Some(value.parse().ok().filter(|pid| *pid > 0)?);
                    } else {
                        let seconds = || time::length(&format!("{value}s"));
                        let length = seconds().or_else(|| time::length(value))?;
                        options.end = Some(End::After(length));
                    }
                    break;
                }
                _ => return None,
            }
        }
    }
    Some(options)
}

pub fn run(args: &[String]) -> anyhow::Result<ExitCode> {
    // A command's own -h is not for us.
    let Some(mut options) = parse(args) else {
        return ui::usage(args, &HELP).map_or_else(|| ui::wrong(&HELP), Ok);
    };
    let commanded = !options.command.is_empty();
    let useless = [
        (options.disk, "-m"),
        // As on a Mac: the command decides when it's over.
        (options.end.take_if(|_| commanded).is_some(), "-t"),
        (options.process.take_if(|_| commanded).is_some(), "-w"),
    ];
    for (_, flag) in useless.iter().filter(|(given, _)| *given) {
        eprintln!("{flag} has no effect here");
    }
    let nothing = !(options.display || options.idle || options.system || options.active);
    if options.disk && nothing && !commanded {
        return Ok(ExitCode::FAILURE);
    }
    options.idle |= nothing;
    if options.active && options.end.is_none() && options.process.is_none() && !commanded {
        options.end = Some(End::After(ACTIVE));
    }
    keep(&options)
}

fn keep(options: &Options) -> anyhow::Result<ExitCode> {
    // First, so that a process that isn't there keeps nothing awake.
    let process = options.process.map(watch).transpose()?;
    let mut locks = Locks::connect(options)?;
    locks.update()?;
    if options.active {
        touch().context("can't turn the screen on")?;
    }

    if let [program, args @ ..] = options.command.as_slice() {
        let mut child = Command::new(program)
            .args(args)
            .spawn()
            .with_context(|| program.clone())?;
        // Ctrl+C is for the command; its answer is ours.
        // SAFETY: ignoring a signal runs none of our code.
        unsafe { libc::signal(libc::SIGINT, libc::SIG_IGN) };
        let ended = watch(child.id().cast_signed())?;
        locks.wait(&[ended.as_fd()])?;
        let status = child.wait()?;
        if let Some(signal) = status.signal() {
            return Ok(ExitCode::from(128 + signal as u8));
        }
        return Ok(ExitCode::from(status.code().unwrap_or(1) as u8));
    }

    let now = Local::now();
    let (timer, until) = match &options.end {
        Some(End::After(length)) => (Some(timer(*length)?), Some(now + *length)),
        Some(End::At(at)) => {
            let at = time::next(at, now).context("no such time")?;
            (Some(alarm(at.timestamp())?), Some(at))
        }
        None => (None, None),
    };
    // -u by itself is over in a moment.
    if options.display || options.idle || options.system {
        let until = until.map(|at| format!(" until {}", time::show(at, now)));
        let until = until.unwrap_or_default();
        if locks.waiting() {
            println!("Awake{until} once charging");
        } else {
            println!("Awake{until}");
        }
    }
    let ends: Vec<_> = timer.iter().chain(&process).map(|fd| fd.as_fd()).collect();
    locks.wait(&ends)?;
    Ok(ExitCode::SUCCESS)
}

/// Readable once the process is gone.
fn watch(pid: i32) -> anyhow::Result<OwnedFd> {
    let pid = Pid::from_raw(pid).context("no such process")?;
    pidfd_open(pid, PidfdFlags::empty()).context("no such process")
}

/// Counts on while the computer sleeps.
fn timer(length: Duration) -> anyhow::Result<OwnedFd> {
    let timer = timerfd_create(TimerfdClockId::Boottime, TimerfdFlags::CLOEXEC)?;
    set(&timer, TimerfdTimerFlags::empty(), length.as_secs() as i64)?;
    Ok(timer)
}

/// Follows the clock when it's set.
fn alarm(at: i64) -> anyhow::Result<OwnedFd> {
    let timer = timerfd_create(TimerfdClockId::Realtime, TimerfdFlags::CLOEXEC)?;
    set(&timer, TimerfdTimerFlags::ABSTIME, at)?;
    Ok(timer)
}

fn set(timer: &OwnedFd, flags: TimerfdTimerFlags, seconds: i64) -> anyhow::Result<()> {
    let at = |tv_sec| Timespec { tv_sec, tv_nsec: 0 };
    let value = Itimerspec {
        it_interval: at(0),
        it_value: at(seconds),
    };
    timerfd_settime(timer, flags, &value)?;
    Ok(())
}

/// logind's locks. Closing one lets go of it.
struct Locks {
    bus: LocalConnection,
    /// Something happened that can change which locks are due.
    changed: Rc<Cell<bool>>,
    /// As long as the process runs.
    always: String,
    /// Only while charging: the computer in a bag must be able to sleep.
    charging: bool,
    /// UPower's last answer.
    on_battery: bool,
    held: Option<dbus::arg::OwnedFd>,
    held_charging: Option<dbus::arg::OwnedFd>,
}

impl Locks {
    fn connect(options: &Options) -> anyhow::Result<Self> {
        let mut channel = Channel::get_private(BusType::System).context("no system bus")?;
        // So that it tells which descriptor to wait on.
        channel.set_watch_enabled(true);
        let bus = LocalConnection::from(channel);
        let changed = Rc::new(Cell::new(true));
        let note = |changed: &Rc<Cell<bool>>, it_does: bool| {
            changed.set(changed.get() || it_does);
            true
        };
        // Awake again: what was refused before is possible now.
        let sleep = MatchRule::new_signal(MANAGER, "PrepareForSleep").with_path(LOGIND_PATH);
        let it = changed.clone();
        bus.add_match(sleep, move |(starts,): (bool,), _, _| note(&it, !starts))?;
        if options.system {
            let power =
                MatchRule::new_signal("org.freedesktop.DBus.Properties", "PropertiesChanged");
            let it = changed.clone();
            bus.add_match(
                power.with_path(UPOWER_PATH),
                move |_: (String, PropMap, Vec<String>), _, _| note(&it, true),
            )?;
            // A new UPower says nothing about what changed while there was none. Only its own
            // coming and going may wake us, which MatchRule can't tell the bus.
            let it = changed.clone();
            let owner = MatchRule::new_signal("org.freedesktop.DBus", "NameOwnerChanged");
            bus.start_receive(owner, Box::new(move |_, _| note(&it, true)));
            bus.add_match_no_cb(&format!(
                "type='signal',sender='org.freedesktop.DBus',member='NameOwnerChanged',arg0='{UPOWER}'"
            ))?;
        }
        let mut always = Vec::new();
        if options.display || options.active {
            always.push("idle");
        }
        if options.idle {
            always.push("sleep");
        }
        let mut locks = Self {
            bus,
            changed,
            always: always.join(":"),
            charging: options.system,
            on_battery: false,
            held: None,
            held_charging: None,
        };
        if locks.charging {
            locks.on_battery = locks
                .ask_on_battery()
                .context("can't tell whether the computer is charging")?;
        }
        Ok(locks)
    }

    /// Takes the locks that are due, and lets go of the others.
    fn update(&mut self) -> anyhow::Result<()> {
        // What changes during one of these calls is looked at after it.
        while self.changed.replace(false) {
            if self.held.is_none() && !self.always.is_empty() {
                self.held = self.lock(&self.always)?;
            }
            if !self.charging {
                continue;
            }
            // No answer is no news: what was true before still counts.
            self.on_battery = self.ask_on_battery().unwrap_or(self.on_battery);
            if self.on_battery {
                self.held_charging = None;
            } else if self.held_charging.is_none() {
                self.held_charging = self.lock("sleep:handle-lid-switch")?;
            }
        }
        Ok(())
    }

    /// Never on a computer without a battery.
    fn ask_on_battery(&self) -> Result<bool, dbus::Error> {
        self.bus
            .with_proxy(UPOWER, UPOWER_PATH, TIMEOUT)
            .get(UPOWER, "OnBattery")
    }

    /// Whether nothing is due until the charger comes.
    fn waiting(&self) -> bool {
        self.always.is_empty() && self.charging && self.on_battery
    }

    /// None while the computer goes to sleep. It's asked again when it has woken up.
    fn lock(&self, what: &str) -> anyhow::Result<Option<dbus::arg::OwnedFd>> {
        let logind = self.bus.with_proxy(LOGIND, LOGIND_PATH, TIMEOUT);
        let answer: Result<(dbus::arg::OwnedFd,), dbus::Error> = logind.method_call(
            MANAGER,
            "Inhibit",
            (what, "stimulant", "Keeping the computer awake", "block"),
        );
        match answer {
            Ok((lock,)) => Ok(Some(lock)),
            Err(err) if err.name() == Some(SLEEPING) => Ok(None),
            Err(err) => Err(err).context("can't keep the computer awake"),
        }
    }

    /// Sleeps until one of these is readable.
    fn wait(&mut self, ends: &[BorrowedFd<'_>]) -> anyhow::Result<()> {
        loop {
            while self.bus.process(Duration::ZERO)? {}
            self.update()?;
            // SAFETY: the descriptor stays open as long as the connection, which `self` holds.
            let bus = unsafe { BorrowedFd::borrow_raw(self.bus.channel().watch().fd) };
            let mut fds: Vec<_> = ends
                .iter()
                .map(|fd| PollFd::from_borrowed_fd(*fd, PollFlags::IN))
                .collect();
            fds.push(PollFd::from_borrowed_fd(bus, PollFlags::IN));
            match poll(&mut fds, None) {
                Ok(_) | Err(rustix::io::Errno::INTR) => {}
                Err(err) => return Err(err).context("can't wait"),
            }
            if fds[..ends.len()].iter().any(|fd| !fd.revents().is_empty()) {
                return Ok(());
            }
        }
    }
}

#[derive(Default)]
struct Pointer {
    manager: Option<ZwlrVirtualPointerManagerV1>,
}

/// Tells niri that someone is here: a mouse that moves by nothing. That turns the screen on, and
/// starts the time until it turns off again.
fn touch() -> anyhow::Result<()> {
    let connection = Connection::connect_to_env()?;
    let mut queue = connection.new_event_queue();
    connection.display().get_registry(&queue.handle(), ());
    let mut state = Pointer::default();
    queue.roundtrip(&mut state)?;
    let Some(manager) = &state.manager else {
        bail!("not possible on this desktop");
    };
    let pointer = manager.create_virtual_pointer(None, &queue.handle(), ());
    pointer.motion(0, 0., 0.);
    pointer.frame();
    queue.roundtrip(&mut state)?;
    pointer.destroy();
    queue.roundtrip(&mut state)?;
    Ok(())
}

impl Dispatch<WlRegistry, ()> for Pointer {
    fn event(
        state: &mut Self,
        registry: &WlRegistry,
        event: wl_registry::Event,
        (): &(),
        _: &Connection,
        handle: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name, interface, ..
        } = event
            && interface == "zwlr_virtual_pointer_manager_v1"
        {
            state.manager = Some(registry.bind(name, 1, handle, ()));
        }
    }
}

delegate_noop!(Pointer: ZwlrVirtualPointerManagerV1);
delegate_noop!(Pointer: ZwlrVirtualPointerV1);

#[cfg(test)]
mod tests {
    use super::*;

    fn of(text: &str) -> Option<Options> {
        let args: Vec<String> = text.split_whitespace().map(str::to_owned).collect();
        parse(&args)
    }

    #[test]
    fn flags_like_caffeinate() {
        let all = of("-dims").unwrap();
        assert!(all.display && all.idle && all.disk && all.system && !all.active);
        let minute = Some(End::After(Duration::from_secs(60)));
        assert_eq!(of("-t 60").unwrap().end, minute);
        assert_eq!(of("-ut60").unwrap().end, minute);
        assert_eq!(of("-t 1m").unwrap().end, minute);
        assert_eq!(of("-w 12").unwrap().process, Some(12));
        for wrong in ["-x", "-t", "-t soon", "-w", "-w 0", "until 25:00", "-h"] {
            assert_eq!(of(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn help_has_every_flag() {
        for flag in 'a'..='z' {
            let told = HELP
                .options
                .iter()
                .any(|(option, _)| option.starts_with(&format!("-{flag}")));
            let known = of(&format!("-{flag}")).is_some() || of(&format!("-{flag} 1")).is_some();
            assert_eq!(told, known, "-{flag}");
        }
    }

    #[test]
    fn a_command_keeps_its_own_flags() {
        let options = of("-i make -j 8 -t").unwrap();
        assert!(options.idle);
        assert_eq!(options.command, ["make", "-j", "8", "-t"]);
        assert_eq!(options.end, None);
        assert_eq!(of("-- 2h").unwrap().command, ["2h"]);
        assert_eq!(of("until").unwrap().command, ["until"]);
    }

    #[test]
    fn times_in_words() {
        assert_eq!(
            of("2h").unwrap().end,
            Some(End::After(Duration::from_secs(7200)))
        );
        let until = of("-s until 23:00").unwrap();
        assert_eq!(until.end, Some(End::At("23:00".into())));
        assert!(until.system && until.command.is_empty());
    }
}
