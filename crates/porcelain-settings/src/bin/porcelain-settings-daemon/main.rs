//! The settings daemon, started with the session by `porcelain-settings --daemon`: applies the
//! settings file at login and whenever it is saved.
//!
//! - The appearance goes to niri, the Terminal and GTK apps; the displays' settings and those of
//!   the mouse, touchpad and keyboard go to niri.
//! - Night light tints the displays between two times of day.
//! - When nobody uses the computer, the screen goes off and the computer goes to sleep. The
//!   screen is locked before every sleep, whatever caused it.
//!
//! It sleeps until something happens: a save, a time that was set, a signal from niri or the
//! system. Nothing polls.
//!
//! It is a program of its own because it always runs: with the window's code it would take three
//! times the memory.

mod clock;
mod lock;
mod night_light;
mod system;
mod touchpad;
mod wayland;

use std::os::fd::AsFd as _;
use std::time::{Duration, Instant};

use anyhow::Context as _;
use porcelain_settings::status::{self, Status};
use porcelain_settings::{apps, displays, layouts};
use porcelain_ui::config::{self, Input, Settings};
use porcelain_ui::niri;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use serde_json::json;

use clock::Alarm;
use lock::{Ended, Lock};
use system::System;
use touchpad::Touchpads;
use wayland::{Wait, Wayland};

/// Editors save in a few steps (write a copy, rename it): let them finish.
const SAVING: Duration = Duration::from_millis(100); // not a design value

fn main() -> anyhow::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let watcher = config::Watcher::new().context("can't watch the settings folder")?;
    let mut daemon = Daemon::new()?;
    daemon.load();
    daemon.start();
    daemon.run(&watcher)
}

struct Daemon {
    /// The last settings that could be read.
    settings: Settings,
    /// What niri was last told about the mouse, touchpad and keyboard.
    input: Option<Input>,
    /// niri; `None` without a display server.
    wayland: Option<Wayland>,
    /// logind and UPower; `None` without a system bus.
    system: Option<System>,
    /// `None` if they can't be watched.
    touchpads: Option<Touchpads>,
    alarm: Alarm,
    lock: Lock,
    /// How warm the displays are now, 0 to 1.
    warmth: f64,
    /// When the next step of a quick change of the warmth is due.
    step: Option<Instant>,
    /// Until when the displays show the strength that was just chosen, whatever the time is.
    preview: Option<Instant>,
    /// When to read the settings file, which was just saved.
    reload: Option<Instant>,
    /// What is due since nobody uses the computer, but held off by an app.
    held: Vec<Wait>,
    status: Status,
    /// The status as it is in the file.
    saved_status: Option<Status>,
}

/// Without `niri::action`'s thread, whose stack would stay in memory.
fn niri_action(action: &serde_json::Value) {
    if let Err(err) = niri::request(&json!({ "Action": action })) {
        log::warn!("niri action failed: {err:#}");
    }
}

impl Daemon {
    fn new() -> anyhow::Result<Self> {
        Ok(Self {
            settings: Settings::default(),
            input: None,
            wayland: None,
            system: None,
            touchpads: None,
            alarm: Alarm::new().context("can't make a timer")?,
            lock: Lock::default(),
            warmth: 0.,
            step: None,
            preview: None,
            reload: None,
            held: Vec::new(),
            status: Status::default(),
            saved_status: None,
        })
    }

    /// Reads the settings file and applies it, or keeps what it had if the file is broken.
    fn load(&mut self) {
        match config::load() {
            Ok(settings) => self.settings = settings,
            Err(err) => {
                // Probably halfway through an edit; the next save brings a new try.
                log::warn!("{err:#}");
                return;
            }
        }
        // niri's title bars follow the appearance; it skips a change that changes nothing.
        let request = json!({ "SetPorcelain": self.settings.appearance });
        if let Err(err) = niri::request(&request) {
            log::warn!("can't set the appearance: {err:#}");
        }
        // After niri, so its crossfade covers the apps switching.
        apps::set_dark_mode(self.settings.appearance.dark_mode);
        self.set_input();
        self.set_displays();
    }

    /// Connects to what the settings above don't need, so that those apply first.
    fn start(&mut self) {
        match System::connect() {
            Ok(mut system) => {
                system.delay_sleep();
                self.status.sleep = system.can_sleep();
                self.status.battery = system.has_battery();
                self.system = Some(system);
            }
            Err(err) => log::warn!("no sleep, and no lock before it: {err:#}"),
        }
        match Touchpads::new() {
            Ok(touchpads) => {
                self.status.touchpad = touchpads.any();
                self.touchpads = Some(touchpads);
            }
            Err(err) => log::warn!("can't look for touchpads: {err}"),
        }
        match Wayland::connect() {
            Ok(wayland) => {
                if !wayland.can_wait() {
                    log::warn!("this compositor doesn't tell when nobody uses the computer");
                }
                self.wayland = Some(wayland);
            }
            Err(err) => log::warn!("no night light, and the screen stays on: {err:#}"),
        }
        self.wait_for_idle();
    }

    fn run(&mut self, watcher: &config::Watcher) -> anyhow::Result<()> {
        loop {
            // Handling one thing can bring the next: a call over D-Bus also collects signals.
            loop {
                match self.handle_events() {
                    Ok(true) => {}
                    Ok(false) => break,
                    Err(err) => {
                        // The session is over.
                        log::info!("niri is gone: {err:#}");
                        return Ok(());
                    }
                }
            }
            if self.reload.is_some_and(|at| at <= Instant::now()) {
                self.reload = None;
                self.reload();
            }
            self.set_night_light();
            self.save_status();

            let guard = match &mut self.wayland {
                Some(wayland) => match wayland.prepare() {
                    Ok(guard) => Some(guard),
                    Err(err) => {
                        log::info!("niri is gone: {err:#}");
                        return Ok(());
                    }
                },
                None => None,
            };
            let readable = |fd| PollFd::from_borrowed_fd(fd, PollFlags::IN);
            let mut fds = vec![PollFd::new(watcher, PollFlags::IN)];
            fds.extend(guard.as_ref().map(|guard| readable(wayland::fd(guard))));
            fds.extend(self.system.as_ref().map(|system| readable(system.fd())));
            fds.extend(self.lock.fd().map(readable));
            fds.extend(self.alarm.fds().map(readable));
            let touchpads = fds.len();
            fds.extend(self.touchpads.as_ref().map(|pads| readable(pads.as_fd())));
            // At rest there is none of these, and it waits for something to happen.
            let next = [self.step, self.preview, self.reload].into_iter().flatten();
            let timeout = next
                .min()
                .map(|at| Timespec::try_from(at.saturating_duration_since(Instant::now())))
                .transpose()?;
            match poll(&mut fds, timeout.as_ref()) {
                Ok(_) | Err(rustix::io::Errno::INTR) => {}
                Err(err) => return Err(err).context("can't wait"),
            }
            let woke = |fd: &PollFd| !fd.revents().is_empty();
            let saved = woke(&fds[0]);
            let from_niri = guard.is_some() && woke(&fds[1]);
            let plugged = fds.get(touchpads).is_some_and(woke);
            drop(fds);
            if let Some(guard) = guard
                && from_niri
                && let Err(err) = Wayland::read(guard)
            {
                log::info!("niri is gone: {err:#}");
                return Ok(());
            }
            self.alarm.drain();
            if saved {
                watcher.drain();
                self.reload.get_or_insert_with(|| Instant::now() + SAVING);
            }
            if plugged && let Some(touchpads) = &self.touchpads {
                touchpads.drain();
                self.status.touchpad = touchpads.any();
            }
        }
    }

    /// Applies the file after it was saved.
    fn reload(&mut self) {
        let before = self.settings.clone();
        self.load();
        if self.settings.power != before.power {
            self.wait_for_idle();
        }
        // By day a new strength would show nothing, so show it for a moment.
        let light = &self.settings.night_light;
        if !light.enabled {
            self.preview = None;
        } else if before.night_light.enabled && light.strength != before.night_light.strength {
            self.preview = Some(Instant::now() + night_light::PREVIEW);
        }
    }

    /// Handles what niri, the system and the lock screen have to say. Returns whether there was
    /// anything; an error means that niri is gone.
    fn handle_events(&mut self) -> anyhow::Result<bool> {
        let system = match self.system.as_ref().map(System::events) {
            Some(Ok(events)) => events,
            Some(Err(err)) => {
                log::warn!("lost the system bus: {err:#}");
                self.system = None;
                Vec::new()
            }
            None => Vec::new(),
        };
        let wayland = match &mut self.wayland {
            Some(wayland) => wayland.events()?,
            None => Vec::new(),
        };
        let lock = self.lock.ended();
        let any = !(system.is_empty() && wayland.is_empty() && lock.is_none());

        if let Some(ended) = lock {
            match ended {
                Ended::Unlocked => {
                    if let Some(system) = &self.system {
                        system.set_locked(false);
                    }
                }
                Ended::Crashed => self.lock(),
            }
        }
        for event in system {
            match event {
                system::Event::Sleeping => {
                    self.lock();
                    if let Some(system) = &mut self.system {
                        system.ready_to_sleep();
                    }
                }
                system::Event::Awake => {
                    if let Some(system) = &mut self.system {
                        system.delay_sleep();
                    }
                    // A lid that opens is no key press: show the lock screen anyway, and start
                    // counting again, or it would stay awake until someone comes.
                    niri_action(&json!({ "PowerOnMonitors": {} }));
                    self.wait_for_idle();
                }
                system::Event::Lock => self.lock(),
                system::Event::Power => self.wait_for_idle(),
                system::Event::Inhibitors => {
                    for wait in std::mem::take(&mut self.held) {
                        self.idle(wait);
                    }
                }
            }
        }
        for event in wayland {
            match event {
                wayland::Event::Idle(wait) => self.idle(wait),
                wayland::Event::Back => self.held.clear(),
                wayland::Event::Displays => {}
            }
        }
        Ok(any)
    }

    /// Starts counting the time that nobody uses the computer, for the battery or the charger.
    fn wait_for_idle(&mut self) {
        self.held.clear();
        let on_battery = self.system.as_ref().is_some_and(System::on_battery);
        let power = &self.settings.power;
        let idle = if on_battery {
            power.battery
        } else {
            power.charger
        };
        if let Some(wayland) = &mut self.wayland {
            wayland.wait(idle);
        }
    }

    /// Nobody has used the computer for long enough. Apps that keep the screen on through niri
    /// (video players) have already been heard; logind has a list of its own.
    fn idle(&mut self, wait: Wait) {
        let inhibited = self
            .system
            .as_ref()
            .map(System::inhibited)
            .unwrap_or_default();
        if inhibited.idle || (wait == Wait::Sleep && inhibited.sleep) {
            self.held.push(wait);
            return;
        }
        match wait {
            Wait::ScreenOff => niri_action(&json!({ "PowerOffMonitors": {} })),
            Wait::Sleep => {
                if let Some(system) = &self.system
                    && let Err(err) = system.sleep()
                {
                    log::warn!("can't go to sleep: {err:#}");
                }
            }
        }
    }

    fn lock(&mut self) {
        if self.lock.is_locked() {
            return;
        }
        match self.lock.lock(self.settings.appearance.dark_mode) {
            Ok(()) => {
                if let Some(system) = &self.system {
                    system.set_locked(true);
                }
            }
            Err(err) => log::error!("can't lock the screen: {err:#}"),
        }
    }

    /// Shows the warmth that is right for this moment, and sets the alarm for the next change.
    fn set_night_light(&mut self) {
        let now = Instant::now();
        self.preview = self.preview.filter(|until| *until > now);
        let Some(wayland) = &mut self.wayland else {
            return;
        };
        let light = &self.settings.night_light;
        let plan = night_light::plan(clock::now(), light, clock::local);
        let level = if self.preview.is_some() {
            1.
        } else {
            plan.level
        };
        let target = level * f64::from(light.strength.min(100)) / 100.;
        // Whatever else wakes the daemon meanwhile doesn't make it faster.
        if self.step.is_none_or(|at| at <= now) {
            self.warmth = night_light::approach(self.warmth, target);
            self.step = (self.warmth != target).then(|| now + night_light::QUICK_STEP);
        }
        wayland.tint((self.warmth > 0.).then(|| night_light::white(self.warmth)));
        self.status.night_light = wayland.night_light();
        if let Err(err) = self.alarm.set(plan.next) {
            log::warn!("can't set the time for night light: {err}");
        }
    }

    fn save_status(&mut self) {
        if self.saved_status.as_ref() == Some(&self.status) {
            return;
        }
        if let Err(err) = status::save(&self.status) {
            log::warn!("{err:#}");
        }
        self.saved_status = Some(self.status.clone());
    }

    /// Sends the mouse, touchpad and keyboard settings if they changed: every field, so one that
    /// is back at its default goes back in niri too.
    fn set_input(&mut self) {
        let mut input = self.settings.input.clamped();
        if self.input.as_ref() == Some(&input) {
            return;
        }
        self.input = Some(input.clone());
        if !input.keyboard.layouts.is_empty() {
            match layouts::all() {
                Ok(all) => input.keyboard.layouts.retain(|layout| {
                    let known = all.iter().any(|choice| choice.layout == *layout);
                    if !known {
                        log::warn!("there is no keyboard layout {layout:?}");
                    }
                    known
                }),
                Err(err) => log::warn!("can't check the keyboard layouts: {err:#}"),
            }
            input.keyboard.layouts.truncate(config::MAX_LAYOUTS);
        }
        // The installer's layouts keep the installer's shortcut, until another one is picked.
        if !input.keyboard.layouts.is_empty() {
            input.keyboard.switch_shortcut.get_or_insert_default();
        }
        let reply = niri::request(&json!({ "SetInput": input }));
        self.status.input = reply.is_ok();
        if let Err(err) = reply {
            log::warn!("can't set the mouse, touchpad and keyboard: {err:#}");
        }
    }

    /// Applies the display settings where they differ from what niri shows now.
    fn set_displays(&self) {
        let outputs = match displays::outputs() {
            Ok(outputs) => outputs,
            Err(err) => {
                log::warn!("can't list the displays: {err:#}");
                return;
            }
        };
        for (name, display) in &self.settings.displays {
            let Some(output) = outputs.get(name) else {
                continue;
            };
            for change in displays::changes(output, display) {
                log::info!("{name}: {change:?}");
                let request = json!({
                    "Output": { "output": name, "action": change.action() }
                });
                if let Err(err) = niri::request(&request) {
                    log::warn!("can't change {name}: {err:#}");
                }
            }
        }
    }
}
