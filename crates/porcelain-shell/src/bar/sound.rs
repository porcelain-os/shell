//! Outputs, volume and mute from PipeWire, through its PulseAudio interface.
//!
//! A thread runs libpulse's main loop and subscribes to sink, card and server events, so it
//! wakes only when the volume, mute or outputs change, or when the bar sends it a command.
//! Plugging in a screen only makes a card event: the output was there, its port was not.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use anyhow::{Context as _, bail};
use libpulse_binding as pulse;
use pulse::callbacks::ListResult;
use pulse::context::introspect::CardInfo;
use pulse::context::subscribe::{Facility, InterestMaskSet};
use pulse::context::{Context, FlagSet, State};
use pulse::def::PortAvailable;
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
    /// What the user sees ("Speakers", "Headphones", a screen's name...).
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
    SetMuted(bool),
    /// Mutes or unmutes the default input. `Message::Microphone` answers, if there is one.
    ToggleMicrophone,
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

/// What reading the outputs needs, and where the result goes.
#[derive(Clone)]
struct Reader {
    context: Rc<RefCell<Context>>,
    sender: calloop::channel::Sender<Message>,
    /// The bar is gone.
    gone: Rc<RefCell<bool>>,
    current: Rc<RefCell<Current>>,
}

/// An output as the sound server describes it.
#[derive(Debug, Default)]
struct Sink {
    name: String,
    description: String,
    /// The default output.
    active: bool,
    /// None without ports, as for a virtual output.
    port: Option<Port>,
}

/// The port an output plays on.
#[derive(Debug, Default)]
struct Port {
    name: String,
    description: String,
    /// The hardware says nothing is plugged in. False if it can't tell.
    unplugged: bool,
    /// The name of the screen on it.
    screen: Option<String>,
}

/// The screens on the cards' ports, by card and port name.
type Screens = HashMap<(u32, String), String>;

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

    let reader = Reader {
        context: context.clone(),
        sender: sender.clone(),
        gone: Rc::default(),
        current: Rc::default(),
    };

    {
        let reader = reader.clone();
        context.borrow_mut().set_subscribe_callback(Some(Box::new(
            move |facility, _op, _index| {
                if matches!(
                    facility,
                    Some(Facility::Sink | Facility::Card | Facility::Server)
                ) {
                    reader.refresh();
                }
            },
        )));
    }
    context.borrow_mut().subscribe(
        InterestMaskSet::SINK | InterestMaskSet::CARD | InterestMaskSet::SERVER,
        |_| {},
    );
    reader.refresh();

    *waker.lock().unwrap() = Some(Waker(mainloop._inner.get_ptr()));
    let result = (|| {
        loop {
            match mainloop.iterate(true) {
                IterateResult::Success(_) => {}
                IterateResult::Quit(_) => bail!("main loop quit"),
                IterateResult::Err(err) => bail!("main loop error: {err}"),
            }
            if *reader.gone.borrow() {
                return Ok(());
            }
            if matches!(
                context.borrow().get_state(),
                State::Failed | State::Terminated
            ) {
                bail!("connection lost");
            }
            while let Ok(command) = commands.try_recv() {
                if command == Command::ToggleMicrophone {
                    toggle_microphone(&context, sender);
                } else {
                    run(&context, &reader.current.borrow(), command);
                }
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
        Command::SetMuted(muted) => {
            introspector.set_sink_mute_by_name(name, muted, None);
        }
        Command::SetOutput(_) | Command::ToggleMicrophone => {}
    }
}

/// Mutes or unmutes the default input, and says which. It's looked up now: nothing shows its state,
/// so nothing follows it.
fn toggle_microphone(context: &Rc<RefCell<Context>>, sender: &calloop::channel::Sender<Message>) {
    let (outer, sender) = (context.clone(), sender.clone());
    context.borrow().introspect().get_server_info(move |info| {
        let Some(name) = info.default_source_name.as_deref() else {
            return;
        };
        let (context, sender) = (outer.clone(), sender.clone());
        outer
            .borrow()
            .introspect()
            .get_source_info_by_name(name, move |result| {
                let ListResult::Item(source) = result else {
                    return;
                };
                // Without a microphone, the default input is a recording of the output.
                if source.monitor_of_sink.is_some() {
                    return;
                }
                let muted = !source.mute;
                context
                    .borrow()
                    .introspect()
                    .set_source_mute_by_index(source.index, muted, None);
                let _ = sender.send(Message::Microphone(muted));
            });
    });
}

impl Reader {
    /// Reads the default output, the screens and the outputs, and sends them to the bar.
    fn refresh(&self) {
        let reader = self.clone();
        self.context
            .borrow()
            .introspect()
            .get_server_info(move |info| {
                reader.read_cards(info.default_sink_name.as_ref().map(|n| n.to_string()));
            });
    }

    fn read_cards(&self, default: Option<String>) {
        let reader = self.clone();
        let mut screens = Screens::new();
        self.context
            .borrow()
            .introspect()
            .get_card_info_list(move |result| match result {
                ListResult::Item(card) => add_screens(&mut screens, card),
                // Without cards there are no screen names, but there can be outputs.
                ListResult::End | ListResult::Error => {
                    reader.read_sinks(default.clone(), std::mem::take(&mut screens));
                }
            });
    }

    fn read_sinks(&self, default: Option<String>, screens: Screens) {
        let reader = self.clone();
        let mut sound = None;
        let mut current = Current::default();
        let mut sinks = Vec::new();
        self.context
            .borrow()
            .introspect()
            .get_sink_info_list(move |result| match result {
                ListResult::Item(sink) => {
                    let Some(name) = sink.name.as_deref() else {
                        return;
                    };
                    if name == DUMMY_SINK {
                        return;
                    }
                    let active = default.as_deref() == Some(name);
                    if active {
                        let volume = f64::from(sink.volume.avg().0) / f64::from(Volume::NORMAL.0);
                        sound = Some(Sound {
                            volume,
                            muted: sink.mute,
                        });
                        current = Current {
                            name: Some(name.to_string()),
                            channels: sink.volume.len(),
                            volume,
                            muted: sink.mute,
                        };
                    }
                    let port = sink.active_port.as_ref().map(|port| {
                        let name = port.name.as_deref().unwrap_or_default().to_string();
                        Port {
                            description: port.description.as_deref().unwrap_or_default().into(),
                            unplugged: port.available == PortAvailable::No,
                            screen: sink
                                .card
                                .and_then(|card| screens.get(&(card, name.clone())).cloned()),
                            name,
                        }
                    });
                    sinks.push(Sink {
                        name: name.to_string(),
                        description: sink.description.as_deref().unwrap_or(name).to_string(),
                        active,
                        port,
                    });
                }
                ListResult::End => {
                    *reader.current.borrow_mut() = std::mem::take(&mut current);
                    let audio = Audio {
                        sound: sound.take(),
                        outputs: outputs(std::mem::take(&mut sinks)),
                    };
                    if reader.sender.send(Message::Audio(audio)).is_err() {
                        *reader.gone.borrow_mut() = true;
                    }
                }
                ListResult::Error => {}
            });
    }
}

/// Notes the names of the screens plugged into a card.
fn add_screens(screens: &mut Screens, card: &CardInfo) {
    for port in &card.ports {
        if let Some(name) = &port.name
            && let Some(screen) = port.proplist.get_str(properties::DEVICE_PRODUCT_NAME)
            && !screen.trim().is_empty()
        {
            screens.insert((card.index, name.to_string()), screen.trim().to_string());
        }
    }
}

/// The outputs to show: those with nothing plugged in are left out, unless in use.
fn outputs(sinks: Vec<Sink>) -> Vec<Output> {
    let shown: Vec<_> = sinks
        .into_iter()
        .filter(|sink| sink.active || !sink.port.as_ref().is_some_and(|port| port.unplugged))
        .map(|sink| (screen_label(&sink), sink))
        .collect();
    // Screens with the same name get a number.
    let mut total = HashMap::new();
    for label in shown.iter().filter_map(|(label, _)| label.as_ref()) {
        *total.entry(label.clone()).or_insert(0) += 1;
    }
    let mut seen = HashMap::new();
    shown
        .into_iter()
        .map(|(label, sink)| Output {
            label: match label {
                Some(label) if total[&label] > 1 => {
                    let number = seen.entry(label.clone()).or_insert(0);
                    *number += 1;
                    format!("{label} {number}")
                }
                Some(label) => label,
                None => output_label(&sink),
            },
            name: sink.name,
            active: sink.active,
        })
        .collect()
}

/// The screen's name for an HDMI or DisplayPort output, or the kind of plug if it isn't known.
/// None for other outputs.
fn screen_label(sink: &Sink) -> Option<String> {
    let mut text = sink.description.to_lowercase();
    if let Some(port) = &sink.port {
        text += &format!(" {} {}", port.name, port.description).to_lowercase();
    }
    // Most ports say "HDMI / DisplayPort", whichever they are.
    let plug = if text.contains("hdmi") {
        "HDMI"
    } else if text.contains("displayport") {
        "DisplayPort"
    } else {
        return None;
    };
    let screen = sink.port.as_ref().and_then(|port| port.screen.clone());
    Some(screen.unwrap_or_else(|| plug.into()))
}

/// A friendlier name for an output than PipeWire's description, where it's a generic one.
fn output_label(sink: &Sink) -> String {
    let kind = |text: &str| {
        let text = text.to_lowercase();
        if text.contains("headphone") || text.contains("headset") {
            Some("Headphones")
        } else if text.contains("speaker") || text.contains("analog stereo") {
            Some("Speakers")
        } else {
            None
        }
    };
    // A laptop's speakers and headphones can be two ports of one output. Bluetooth devices
    // have a name of their own.
    let port = sink
        .port
        .as_ref()
        .filter(|_| !sink.name.starts_with("bluez_"))
        .and_then(|port| kind(&port.description));
    match port.or_else(|| kind(&sink.description)) {
        Some(label) => label.into(),
        None => sink.description.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CARD: &str = "500 Series Chipset Family On-Package High Definition Audio Controller";

    fn sink(id: &str, port: &str, unplugged: bool) -> Sink {
        Sink {
            name: format!("alsa_output.pci-0000_00_1f.3.HiFi__{id}__sink"),
            description: format!("{CARD} {port}"),
            active: false,
            port: Some(Port {
                name: format!("[Out] {id}"),
                description: port.into(),
                unplugged,
                screen: None,
            }),
        }
    }

    /// Three HDMI outputs with nothing plugged in, and the speakers, in use.
    fn laptop() -> Vec<Sink> {
        let mut sinks: Vec<_> = (1..=3)
            .map(|n| {
                let port = format!("HDMI / DisplayPort {n} Output");
                sink(&format!("HDMI{n}"), &port, true)
            })
            .collect();
        sinks.push(Sink {
            active: true,
            ..sink("Speaker", "Speaker", false)
        });
        sinks
    }

    fn plug_in(sink: &mut Sink, screen: Option<&str>) {
        let port = sink.port.as_mut().unwrap();
        port.unplugged = false;
        port.screen = screen.map(Into::into);
    }

    fn labels(sinks: Vec<Sink>) -> Vec<String> {
        outputs(sinks).into_iter().map(|o| o.label).collect()
    }

    #[test]
    fn unplugged_screens_are_hidden() {
        let outputs = outputs(laptop());
        assert_eq!(outputs.len(), 1);
        assert_eq!(outputs[0].label, "Speakers");
        assert!(outputs[0].active);
    }

    #[test]
    fn a_plugged_in_screen_shows_its_name() {
        let mut sinks = laptop();
        let name = sinks[1].name.clone();
        plug_in(&mut sinks[1], Some("DELL U2720Q"));
        let outputs = outputs(sinks);
        assert_eq!(outputs.len(), 2);
        assert_eq!(outputs[0].label, "DELL U2720Q");
        assert_eq!(outputs[0].name, name);
        assert_eq!(outputs[1].label, "Speakers");
    }

    #[test]
    fn a_screen_without_a_name_shows_its_plug() {
        let mut sinks = laptop();
        plug_in(&mut sinks[2], None);
        assert_eq!(labels(sinks), ["HDMI", "Speakers"]);

        let displayport = sink("DP", "DisplayPort Output", false);
        assert_eq!(labels(vec![displayport]), ["DisplayPort"]);
    }

    #[test]
    fn only_several_of_a_name_get_numbers() {
        let mut sinks = laptop();
        plug_in(&mut sinks[0], None);
        plug_in(&mut sinks[1], Some("DELL U2720Q"));
        plug_in(&mut sinks[2], None);
        assert_eq!(
            labels(sinks),
            ["HDMI 1", "DELL U2720Q", "HDMI 2", "Speakers"]
        );
    }

    #[test]
    fn the_output_in_use_stays() {
        let mut sinks = laptop();
        sinks[3].active = false;
        sinks[0].active = true;
        assert_eq!(labels(sinks), ["HDMI", "Speakers"]);
    }

    #[test]
    fn an_output_without_ports_stays() {
        let virtual_output = Sink {
            name: "studio".into(),
            description: "Studio".into(),
            ..Sink::default()
        };
        assert_eq!(labels(vec![virtual_output]), ["Studio"]);
    }

    #[test]
    fn headphones_show_only_when_plugged_in() {
        let mut sinks = laptop();
        sinks.push(sink("Headphones", "Headphones", true));
        assert_eq!(labels(sinks), ["Speakers"]);

        let mut sinks = laptop();
        sinks.push(sink("Headphones", "Headphones", false));
        assert_eq!(labels(sinks), ["Speakers", "Headphones"]);
    }

    #[test]
    fn one_output_is_named_after_the_port_it_plays_on() {
        let analog = |port: &str| {
            let mut sink = sink("analog-stereo", port, false);
            sink.description = "Built-in Audio Analog Stereo".into();
            vec![sink]
        };
        assert_eq!(labels(analog("Speakers")), ["Speakers"]);
        assert_eq!(labels(analog("Headphones")), ["Headphones"]);
        assert_eq!(labels(analog("Analog Output")), ["Speakers"]);
    }

    #[test]
    fn bluetooth_devices_keep_their_name() {
        let mut earbuds = sink("bluetooth", "Headset", false);
        earbuds.name = "bluez_output.00_11_22_33_44_55.1".into();
        earbuds.description = "Living Room".into();
        assert_eq!(labels(vec![earbuds]), ["Living Room"]);
    }
}
