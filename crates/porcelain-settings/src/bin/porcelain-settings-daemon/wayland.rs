//! The daemon as a client of niri: it tints the displays (gamma control) and hears when nobody
//! has used the computer for a while (idle notifications). It has no windows.

use std::collections::BTreeMap;
use std::io::{Seek as _, Write as _};
use std::os::fd::{AsFd as _, BorrowedFd};

use anyhow::Context as _;
use porcelain_ui::config::Idle;
use rustix::fs::{MemfdFlags, memfd_create};
use wayland_client::backend::{ReadEventsGuard, WaylandError};
use wayland_client::protocol::wl_output::{self, WlOutput};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_seat::{self, WlSeat};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, delegate_noop};
use wayland_protocols::ext::idle_notify::v1::client::ext_idle_notification_v1::{
    self, ExtIdleNotificationV1,
};
use wayland_protocols::ext::idle_notify::v1::client::ext_idle_notifier_v1::ExtIdleNotifierV1;
use wayland_protocols_wlr::gamma_control::v1::client::zwlr_gamma_control_manager_v1::ZwlrGammaControlManagerV1;
use wayland_protocols_wlr::gamma_control::v1::client::zwlr_gamma_control_v1::{
    self, ZwlrGammaControlV1,
};

use crate::night_light;

/// What to do once nobody has used the computer for long enough.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wait {
    ScreenOff,
    Sleep,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// Nobody has used the computer for that long, and no app keeps the screen on.
    Idle(Wait),
    /// Someone is back.
    Back,
    /// A display was plugged in or out, or turned out to be able to do night light or not.
    Displays,
}

struct Display {
    /// The registry's number for it.
    global: u32,
    output: WlOutput,
    name: Option<String>,
    /// Held while it's tinted, or while finding out whether it can be.
    gamma: Option<ZwlrGammaControlV1>,
    /// How many steps its table has, once known.
    size: Option<usize>,
    /// Whether it can be tinted; not known yet at first.
    works: Option<bool>,
}

impl Display {
    fn release(&mut self) {
        // The display goes back to its own colors.
        if let Some(gamma) = self.gamma.take() {
            gamma.destroy();
        }
        self.size = None;
    }
}

struct State {
    displays: Vec<Display>,
    gamma: Option<ZwlrGammaControlManagerV1>,
    idle: Option<ExtIdleNotifierV1>,
    seat: Option<WlSeat>,
    waits: Vec<ExtIdleNotificationV1>,
    /// What is left of red, green and blue; `None` leaves the displays alone.
    white: Option<[f64; 3]>,
    events: Vec<Event>,
}

pub struct Wayland {
    connection: Connection,
    queue: EventQueue<State>,
    state: State,
}

impl Wayland {
    pub fn connect() -> anyhow::Result<Self> {
        let connection = Connection::connect_to_env().context("can't connect to niri")?;
        let mut queue = connection.new_event_queue();
        connection.display().get_registry(&queue.handle(), ());
        let mut state = State {
            displays: Vec::new(),
            gamma: None,
            idle: None,
            seat: None,
            waits: Vec::new(),
            white: None,
            events: Vec::new(),
        };
        // What there is, then each display's name and whether it can be tinted.
        for _ in 0..3 {
            queue.roundtrip(&mut state)?;
            state.probe(&queue.handle());
        }
        Ok(Self {
            connection,
            queue,
            state,
        })
    }

    /// Whether each display can be tinted, by name.
    pub fn night_light(&self) -> BTreeMap<String, bool> {
        // Without gamma control in the compositor, none can.
        let none = self.state.gamma.is_none();
        let displays = self.state.displays.iter();
        displays
            .filter_map(|d| Some((d.name.clone()?, d.works.or(none.then_some(false))?)))
            .collect()
    }

    /// Tints every display that can be, those plugged in later too. `None` lets go of them.
    pub fn tint(&mut self, white: Option<[f64; 3]>) {
        if self.state.white == white {
            return;
        }
        self.state.white = white;
        self.state.probe(&self.queue.handle());
        for display in &mut self.state.displays {
            show(display, white);
        }
    }

    /// Waits for nobody to use the computer, from now on.
    pub fn wait(&mut self, idle: Idle) {
        for wait in self.state.waits.drain(..) {
            wait.destroy();
        }
        let (Some(notifier), Some(seat)) = (&self.state.idle, &self.state.seat) else {
            return;
        };
        for (wait, after) in [
            (Wait::ScreenOff, idle.screen_off),
            (Wait::Sleep, idle.sleep),
        ] {
            if let Some(after) = after.duration() {
                let ms = u32::try_from(after.as_millis()).unwrap_or(u32::MAX);
                let handle = self.queue.handle();
                let notification = notifier.get_idle_notification(ms, seat, &handle, wait);
                self.state.waits.push(notification);
            }
        }
    }

    pub fn can_wait(&self) -> bool {
        self.state.idle.is_some() && self.state.seat.is_some()
    }

    /// Sends what is waiting, handles what has come, and gets ready to sleep until more does.
    /// An error means that niri is gone.
    pub fn prepare(&mut self) -> anyhow::Result<ReadEventsGuard> {
        loop {
            self.queue.dispatch_pending(&mut self.state)?;
            if let Some(guard) = self.queue.prepare_read() {
                match self.connection.flush() {
                    // A full socket empties by the next time.
                    Err(WaylandError::Io(err)) if err.kind() == std::io::ErrorKind::WouldBlock => {}
                    flushed => flushed?,
                }
                return Ok(guard);
            }
        }
    }

    pub fn events(&mut self) -> anyhow::Result<Vec<Event>> {
        self.queue.dispatch_pending(&mut self.state)?;
        Ok(std::mem::take(&mut self.state.events))
    }

    /// Reads after waking. Reading fails if another wake emptied the socket, which is fine.
    pub fn read(guard: ReadEventsGuard) -> anyhow::Result<()> {
        match guard.read() {
            Err(WaylandError::Io(err)) if err.kind() == std::io::ErrorKind::WouldBlock => Ok(()),
            read => Ok(read.map(drop)?),
        }
    }
}

impl State {
    /// Asks for control of the displays that are to be tinted, and of new ones, to find out
    /// whether they can be.
    fn probe(&mut self, handle: &QueueHandle<Self>) {
        let Some(manager) = &self.gamma else {
            return;
        };
        for display in &mut self.displays {
            let wanted = match display.works {
                None => true,
                Some(works) => works && self.white.is_some(),
            };
            if wanted && display.gamma.is_none() {
                let gamma = manager.get_gamma_control(&display.output, handle, display.global);
                display.gamma = Some(gamma);
            }
        }
    }
}

fn show(display: &mut Display, white: Option<[f64; 3]>) {
    let Some(white) = white else {
        // One that is still being asked lets go when it has answered.
        if display.size.is_some() {
            display.release();
        }
        return;
    };
    let (Some(gamma), Some(size)) = (&display.gamma, display.size) else {
        return;
    };
    let table = || -> anyhow::Result<std::fs::File> {
        let mut file = std::fs::File::from(memfd_create("gamma", MemfdFlags::CLOEXEC)?);
        file.write_all(&night_light::ramp(size, white))?;
        file.rewind()?;
        Ok(file)
    };
    match table() {
        Ok(file) => gamma.set_gamma(file.as_fd()),
        Err(err) => log::warn!("can't write a color table: {err:#}"),
    }
}

impl Dispatch<WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        registry: &WlRegistry,
        event: wl_registry::Event,
        (): &(),
        _: &Connection,
        handle: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name: global,
                interface,
                version,
            } => {
                if interface == WlOutput::interface().name {
                    // Version 4 brings the name.
                    let output = registry.bind(global, version.min(4), handle, global);
                    state.displays.push(Display {
                        global,
                        output,
                        name: None,
                        gamma: None,
                        size: None,
                        works: None,
                    });
                    state.probe(handle);
                } else if interface == ZwlrGammaControlManagerV1::interface().name {
                    state.gamma = Some(registry.bind(global, 1, handle, ()));
                } else if interface == ExtIdleNotifierV1::interface().name {
                    state.idle = Some(registry.bind(global, 1, handle, ()));
                } else if interface == WlSeat::interface().name && state.seat.is_none() {
                    state.seat = Some(registry.bind(global, 1, handle, ()));
                }
            }
            wl_registry::Event::GlobalRemove { name: global } => {
                if let Some(i) = state.displays.iter().position(|d| d.global == global) {
                    let mut display = state.displays.swap_remove(i);
                    display.release();
                    if display.output.version() >= 3 {
                        display.output.release();
                    }
                    state.events.push(Event::Displays);
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<WlOutput, u32> for State {
    fn event(
        state: &mut Self,
        _: &WlOutput,
        event: wl_output::Event,
        global: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Name { name } = event
            && let Some(display) = state.displays.iter_mut().find(|d| d.global == *global)
        {
            display.name = Some(name);
            state.events.push(Event::Displays);
        }
    }
}

impl Dispatch<ZwlrGammaControlV1, u32> for State {
    fn event(
        state: &mut Self,
        gamma: &ZwlrGammaControlV1,
        event: zwlr_gamma_control_v1::Event,
        global: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(display) = state
            .displays
            .iter_mut()
            .find(|d| d.global == *global && d.gamma.as_ref() == Some(gamma))
        else {
            return;
        };
        let works = match event {
            zwlr_gamma_control_v1::Event::GammaSize { size } => {
                display.size = Some(size as usize);
                show(display, state.white);
                true
            }
            // Also when the display is about to go: then it is forgotten anyway.
            zwlr_gamma_control_v1::Event::Failed => {
                display.release();
                false
            }
            _ => return,
        };
        if display.works != Some(works) {
            display.works = Some(works);
            state.events.push(Event::Displays);
        }
    }
}

impl Dispatch<ExtIdleNotificationV1, Wait> for State {
    fn event(
        state: &mut Self,
        notification: &ExtIdleNotificationV1,
        event: ext_idle_notification_v1::Event,
        wait: &Wait,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // One that was just replaced may still speak.
        if !state.waits.contains(notification) {
            return;
        }
        match event {
            ext_idle_notification_v1::Event::Idled => state.events.push(Event::Idle(*wait)),
            ext_idle_notification_v1::Event::Resumed => state.events.push(Event::Back),
            _ => {}
        }
    }
}

impl Dispatch<WlSeat, ()> for State {
    fn event(
        _: &mut Self,
        _: &WlSeat,
        _: wl_seat::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(State: ZwlrGammaControlManagerV1);
delegate_noop!(State: ExtIdleNotifierV1);

/// The connection's descriptor, readable when niri has something to say.
pub fn fd(guard: &ReadEventsGuard) -> BorrowedFd<'_> {
    guard.connection_fd()
}
