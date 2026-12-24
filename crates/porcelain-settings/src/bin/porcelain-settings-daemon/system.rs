//! The system over D-Bus: logind (going to sleep, waking up, locking, apps that keep the
//! computer awake) and UPower (battery or charger).

use std::cell::RefCell;
use std::os::fd::BorrowedFd;
use std::rc::Rc;
use std::time::Duration;

use anyhow::Context as _;
use dbus::arg::{OwnedFd, PropMap};
use dbus::blocking::LocalConnection;
use dbus::blocking::stdintf::org_freedesktop_dbus::Properties as _;
use dbus::channel::{BusType, Channel};
use dbus::message::MatchRule;

const LOGIND: &str = "org.freedesktop.login1";
const LOGIND_PATH: &str = "/org/freedesktop/login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";
const SESSION: &str = "org.freedesktop.login1.Session";
/// logind's name for the session of whoever asks.
const MY_SESSION: &str = "/org/freedesktop/login1/session/auto";

const UPOWER: &str = "org.freedesktop.UPower";
const UPOWER_PATH: &str = "/org/freedesktop/UPower";
const DISPLAY_DEVICE: &str = "/org/freedesktop/UPower/devices/DisplayDevice";

const TIMEOUT: Duration = Duration::from_secs(5); // not a design value

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// The computer goes to sleep as soon as [`System::ready_to_sleep`] is called.
    Sleeping,
    Awake,
    /// Something asked for the lock screen, such as `loginctl lock-session`.
    Lock,
    /// The charger was plugged in or out.
    Power,
    /// An app started or stopped keeping the computer awake.
    Inhibitors,
}

pub struct System {
    bus: LocalConnection,
    events: Rc<RefCell<Vec<Event>>>,
    /// While it's held, logind waits before it goes to sleep.
    delay: Option<OwnedFd>,
}

/// What apps ask logind to hold off.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Inhibited {
    /// Turning the screen off.
    pub idle: bool,
    pub sleep: bool,
}

impl System {
    pub fn connect() -> anyhow::Result<Self> {
        let mut channel = Channel::get_private(BusType::System).context("no system bus")?;
        // So that it tells which descriptor to wait on.
        channel.set_watch_enabled(true);
        let bus = LocalConnection::from(channel);
        let events = Rc::new(RefCell::new(Vec::new()));

        let push = |event: Event| {
            let events = events.clone();
            move || events.borrow_mut().push(event)
        };
        let (sleeping, awake) = (push(Event::Sleeping), push(Event::Awake));
        let rule = MatchRule::new_signal(MANAGER, "PrepareForSleep").with_path(LOGIND_PATH);
        bus.add_match(rule, move |(start,): (bool,), _, _| {
            if start {
                sleeping()
            } else {
                awake()
            }
            true
        })?;
        let changed = |path: &'static str, property: &'static str, tell: Event| {
            let tell = push(tell);
            let rule =
                MatchRule::new_signal("org.freedesktop.DBus.Properties", "PropertiesChanged")
                    .with_path(path);
            bus.add_match(
                rule,
                move |(_, changed, gone): (String, PropMap, Vec<String>), _, _| {
                    if changed.contains_key(property) || gone.iter().any(|name| name == property) {
                        tell();
                    }
                    true
                },
            )
        };
        changed(LOGIND_PATH, "BlockInhibited", Event::Inhibitors)?;
        changed(UPOWER_PATH, "OnBattery", Event::Power)?;

        let system = Self {
            bus,
            events,
            delay: None,
        };
        match system.session() {
            Ok(session) => {
                let lock = {
                    let events = system.events.clone();
                    move || events.borrow_mut().push(Event::Lock)
                };
                let rule = MatchRule::new_signal(SESSION, "Lock").with_path(session);
                system.bus.add_match(rule, move |(): (), _, _| {
                    lock();
                    true
                })?;
            }
            Err(err) => log::warn!("no login session, so only sleep locks the screen: {err:#}"),
        }
        Ok(system)
    }

    /// The path that this session's signals come from.
    fn session(&self) -> anyhow::Result<dbus::Path<'static>> {
        let id: String = self
            .bus
            .with_proxy(LOGIND, MY_SESSION, TIMEOUT)
            .get(SESSION, "Id")?;
        let (path,) = self
            .logind()
            .method_call(MANAGER, "GetSession", (id,))
            .context("logind doesn't know the session")?;
        Ok(path)
    }

    fn logind(&self) -> dbus::blocking::Proxy<'static, &LocalConnection> {
        self.bus.with_proxy(LOGIND, LOGIND_PATH, TIMEOUT)
    }

    /// Makes logind wait for [`Self::ready_to_sleep`] before every sleep, the next one too: a
    /// closed lid, the power button, an app or this daemon.
    pub fn delay_sleep(&mut self) {
        let reply: Result<(OwnedFd,), dbus::Error> = self.logind().method_call(
            MANAGER,
            "Inhibit",
            ("sleep", "Porcelain", "Lock the screen first", "delay"),
        );
        match reply {
            Ok((delay,)) => self.delay = Some(delay),
            Err(err) => log::warn!("can't lock the screen before sleep: {err}"),
        }
    }

    pub fn ready_to_sleep(&mut self) {
        self.delay = None;
    }

    pub fn sleep(&self) -> anyhow::Result<()> {
        // `false`: nobody is there to type a password for it.
        let () = self.logind().method_call(MANAGER, "Suspend", (false,))?;
        Ok(())
    }

    pub fn can_sleep(&self) -> bool {
        let reply: Result<(String,), dbus::Error> =
            self.logind().method_call(MANAGER, "CanSuspend", ());
        reply.is_ok_and(|(answer,)| answer == "yes")
    }

    pub fn inhibited(&self) -> Inhibited {
        let what: String = self
            .logind()
            .get(MANAGER, "BlockInhibited")
            .unwrap_or_default();
        let has = |name| what.split(':').any(|w| w == name);
        Inhibited {
            idle: has("idle"),
            sleep: has("sleep"),
        }
    }

    /// Tells logind, and through it other programs, whether the screen is locked.
    pub fn set_locked(&self, locked: bool) {
        let reply: Result<(), dbus::Error> = self
            .bus
            .with_proxy(LOGIND, MY_SESSION, TIMEOUT)
            .method_call(SESSION, "SetLockedHint", (locked,));
        if let Err(err) = reply {
            log::debug!("logind doesn't note the lock: {err}");
        }
    }

    /// Without UPower, or without a battery, a computer is on the charger.
    pub fn on_battery(&self) -> bool {
        self.bus
            .with_proxy(UPOWER, UPOWER_PATH, TIMEOUT)
            .get(UPOWER, "OnBattery")
            .unwrap_or(false)
    }

    pub fn has_battery(&self) -> bool {
        self.bus
            .with_proxy(UPOWER, DISPLAY_DEVICE, TIMEOUT)
            .get("org.freedesktop.UPower.Device", "IsPresent")
            .unwrap_or(false)
    }

    /// The bus's descriptor, readable when there may be signals.
    pub fn fd(&self) -> BorrowedFd<'_> {
        // SAFETY: the descriptor stays open as long as the connection, which `self` holds.
        unsafe { BorrowedFd::borrow_raw(self.bus.channel().watch().fd) }
    }

    /// What has happened, without waiting.
    pub fn events(&self) -> anyhow::Result<Vec<Event>> {
        while self.bus.process(Duration::ZERO)? {}
        Ok(std::mem::take(&mut self.events.borrow_mut()))
    }
}
