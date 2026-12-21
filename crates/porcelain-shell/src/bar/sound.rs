//! Outputs, volume and mute from PipeWire, through its PulseAudio interface.
//!
//! A thread runs libpulse's main loop and subscribes to sink and server events, so it wakes
//! only when the volume, mute or outputs change, or when the bar sends it a command.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use anyhow::{Context as _, bail};
use libpulse_binding as pulse;
use pulse::context::subscribe::{Facility, InterestMaskSet};
use pulse::context::{Context, FlagSet, State};
use pulse::mainloop::api::MainloopInnerType;
use pulse::mainloop::standard::{IterateResult, Mainloop};
use pulse::proplist::{Proplist, properties};
use pulse::volume::{ChannelVolumes, Volume};

use crate::bar::Message;

/// The default output.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sound {
    /// 1.0 is 100%.
    pub volume: f64,
    pub muted: bool,
}

/// A sound output (speakers, headphones, HDMI...).
#[derive(Debug, Clone, PartialEq)]
pub struct Output {
    pub name: String,
    /// What the user sees ("Speakers", "Headphones"...).
    pub label: String,
    pub active: bool,
}

/// Everything the bar and the sound menu show.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Audio {
    /// None without an output device (or without a sound server).
    pub sound: Option<Sound>,
    pub outputs: Vec<Output>,
}

/// What the sound menu asks for.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// 0.0 to 1.0.
    SetVolume(f64),
    /// Up or down by this much (scrolling on the icon).
    Step(f64),
    ToggleMute,
    SetOutput(String),
}

/// PipeWire's placeholder output when there is no sound device.
const DUMMY_SINK: &str = "auto_null";

/// Sends commands to the sound thread and wakes its main loop.
#[derive(Clone)]
pub struct Control {
    commands: mpsc::Sender<Command>,
    waker: Arc<Mutex<Option<Waker>>>,
}

/// The running main loop, to interrupt its poll.
struct Waker(*mut libpulse_sys::pa_mainloop);

// pa_mainloop_wakeup is meant to be called from other threads; the pointer is cleared (under
// the mutex) before the main loop is freed.
unsafe impl Send for Waker {}

impl Control {
    pub fn send(&self, command: Command) {
        if self.commands.send(command).is_err() {
            return;
        }
        if let Ok(waker) = self.waker.lock()
            && let Some(waker) = waker.as_ref()
        {
            unsafe { libpulse_sys::pa_mainloop_wakeup(waker.0) };
        }
    }
}

pub fn spawn(sender: calloop::channel::Sender<Message>) -> Control {
    let (commands, receiver) = mpsc::channel();
    let waker = Arc::new(Mutex::new(None));
    let control = Control {
        commands,
        waker: waker.clone(),
    };
    thread::Builder::new()
        .name("sound".into())
        .spawn(move || {
            // If PipeWire isn't up yet, or restarts, connect again (backing off), so the icon
            // comes back. This is not polling: it only runs after a failure.
            let mut delay = Duration::from_secs(1); // not a design value: reconnect backoff
            loop {
                match follow(&sender, &receiver, &waker) {
                    Ok(()) => return,
                    Err(err) => log::debug!("sound status: {err:#}"),
                }
                if sender.send(Message::Audio(Audio::default())).is_err() {
                    return;
                }
                // Commands sent while disconnected are stale.
                while receiver.try_recv().is_ok() {}
                thread::sleep(delay);
                delay = (delay * 2).min(Duration::from_secs(60)); // not a design value
            }
        })
        .expect("can't start a thread");
    control
}

/// The default output, as the commands need it.
#[derive(Debug, Default)]
struct Current {
    name: Option<String>,
    channels: u8,
    volume: f64,
    muted: bool,
}

/// Follows the outputs until the connection fails. Returns Ok only if the bar is gone.
fn follow(
    sender: &calloop::channel::Sender<Message>,
    commands: &mpsc::Receiver<Command>,
    waker: &Arc<Mutex<Option<Waker>>>,
) -> anyhow::Result<()> {
    let mut proplist = Proplist::new().context("no proplist")?;
    let _ = proplist.set_str(properties::APPLICATION_NAME, "Porcelain top bar");
    let _ = proplist.set_str(properties::APPLICATION_ID, "org.porcelainos.Bar");

    let mut mainloop = Mainloop::new().context("no PulseAudio main loop")?;
    let context = Rc::new(RefCell::new(
        Context::new_with_proplist(&mainloop, "porcelain-shell", &proplist)
            .context("no PulseAudio context")?,
    ));
    context
        .borrow_mut()
        .connect(None, FlagSet::NOAUTOSPAWN, None)
        .context("can't connect to PipeWire")?;

    loop {
        match mainloop.iterate(true) {
            IterateResult::Success(_) => {}
            IterateResult::Quit(_) => bail!("main loop quit"),
            IterateResult::Err(err) => bail!("main loop error: {err}"),
        }
        match context.borrow().get_state() {
            State::Ready => break,
            State::Failed | State::Terminated => bail!("connection failed"),
            _ => {}
        }
    }

    let gone = Rc::new(RefCell::new(false));
    let current = Rc::new(RefCell::new(Current::default()));
    let refresh = {
        let context = context.clone();
        let sender = sender.clone();
        let gone = gone.clone();
        let current = current.clone();
        Rc::new(move || refresh(&context, &sender, &gone, &current))
    };

    {
        let refresh = refresh.clone();
        context.borrow_mut().set_subscribe_callback(Some(Box::new(
            move |facility, _op, _index| {
                if matches!(facility, Some(Facility::Sink | Facility::Server)) {
                    refresh();
                }
            },
        )));
    }
    context
        .borrow_mut()
        .subscribe(InterestMaskSet::SINK | InterestMaskSet::SERVER, |_| {});
    refresh();

    *waker.lock().unwrap() = Some(Waker(mainloop._inner.get_ptr()));
    let result = (|| {
        loop {
            match mainloop.iterate(true) {
                IterateResult::Success(_) => {}
                IterateResult::Quit(_) => bail!("main loop quit"),
                IterateResult::Err(err) => bail!("main loop error: {err}"),
            }
            if *gone.borrow() {
                return Ok(());
            }
            if matches!(
                context.borrow().get_state(),
                State::Failed | State::Terminated
            ) {
                bail!("connection lost");
            }
            while let Ok(command) = commands.try_recv() {
                run(&context, &current.borrow(), command);
            }
        }
    })();
    *waker.lock().unwrap() = None;
    result
}

/// Carries out a command on the default output.
fn run(context: &Rc<RefCell<Context>>, current: &Current, command: Command) {
    if let Command::SetOutput(output) = &command {
        context.borrow_mut().set_default_sink(output, |_| {});
        return;
    }
    let Some(name) = current.name.as_deref() else {
        return;
    };
    let mut introspector = context.borrow().introspect();
    let mut set_volume = |v: f64| {
        let mut volumes = ChannelVolumes::default();
        let v = (v.clamp(0., 1.) * f64::from(Volume::NORMAL.0)).round() as u32;
        volumes.set(current.channels.max(1), Volume(v));
        introspector.set_sink_volume_by_name(name, &volumes, None);
    };
    match command {
        Command::SetVolume(v) => set_volume(v),
        Command::Step(step) => {
            set_volume(current.volume + step);
            if current.muted && step > 0. {
                introspector.set_sink_mute_by_name(name, false, None);
            }
        }
        Command::ToggleMute => {
            introspector.set_sink_mute_by_name(name, !current.muted, None);
        }
        Command::SetOutput(_) => {}
    }
}

/// Reads the outputs and the default one, and sends them.
fn refresh(
    context: &Rc<RefCell<Context>>,
    sender: &calloop::channel::Sender<Message>,
    gone: &Rc<RefCell<bool>>,
    current: &Rc<RefCell<Current>>,
) {
    let introspector = context.borrow().introspect();
    let context = context.clone();
    let sender = sender.clone();
    let gone = gone.clone();
    let current = current.clone();
    introspector.get_server_info(move |info| {
        let default = info.default_sink_name.as_ref().map(|n| n.to_string());
        let sender = sender.clone();
        let gone = gone.clone();
        let current = current.clone();
        let mut audio = Audio::default();
        let mut found: Option<Current> = None;
        context
            .borrow()
            .introspect()
            .get_sink_info_list(move |result| match result {
                pulse::callbacks::ListResult::Item(sink) => {
                    let Some(name) = sink.name.as_deref() else {
                        return;
                    };
                    if name == DUMMY_SINK {
                        return;
                    }
                    let active = default.as_deref() == Some(name);
                    let volume = f64::from(sink.volume.avg().0) / f64::from(Volume::NORMAL.0);
                    if active {
                        audio.sound = Some(Sound {
                            volume,
                            muted: sink.mute,
                        });
                        found = Some(Current {
                            name: Some(name.to_string()),
                            channels: sink.volume.len(),
                            volume,
                            muted: sink.mute,
                        });
                    }
                    let label = sink
                        .description
                        .as_deref()
                        .map(output_label)
                        .unwrap_or_else(|| name.to_string());
                    audio.outputs.push(Output {
                        name: name.to_string(),
                        label,
                        active,
                    });
                }
                pulse::callbacks::ListResult::End => {
                    *current.borrow_mut() = found.take().unwrap_or_default();
                    if sender
                        .send(Message::Audio(std::mem::take(&mut audio)))
                        .is_err()
                    {
                        *gone.borrow_mut() = true;
                    }
                }
                pulse::callbacks::ListResult::Error => {}
            });
    });
}

/// A friendlier name for an output than PipeWire's description, where it's a generic one.
fn output_label(description: &str) -> String {
    let lower = description.to_lowercase();
    if lower.contains("headphone") || lower.contains("headset") {
        "Headphones".into()
    } else if lower.contains("hdmi") || lower.contains("displayport") {
        description.into()
    } else if lower.contains("speaker") || lower.contains("analog stereo") {
        "Speakers".into()
    } else {
        description.into()
    }
}
