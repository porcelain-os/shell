//! Output volume and mute from PipeWire, through its PulseAudio interface.
//!
//! A thread runs libpulse's main loop and subscribes to sink and server events, so it wakes
//! only when the volume, mute or default output changes.

use std::cell::RefCell;
use std::rc::Rc;
use std::thread;
use std::time::Duration;

use anyhow::{Context as _, bail};
use libpulse_binding as pulse;
use pulse::context::subscribe::{Facility, InterestMaskSet};
use pulse::context::{Context, FlagSet, State};
use pulse::mainloop::standard::{IterateResult, Mainloop};
use pulse::proplist::{Proplist, properties};
use pulse::volume::Volume;

use crate::Message;

/// The default output.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sound {
    /// 1.0 is 100%.
    pub volume: f64,
    pub muted: bool,
}

/// PipeWire's placeholder output when there is no sound device.
const DUMMY_SINK: &str = "auto_null";

pub fn spawn(sender: calloop::channel::Sender<Message>) {
    thread::Builder::new()
        .name("sound".into())
        .spawn(move || {
            // If PipeWire isn't up yet, or restarts, connect again (backing off), so the icon
            // comes back. This is not polling: it only runs after a failure.
            let mut delay = Duration::from_secs(1);
            loop {
                match follow(&sender) {
                    Ok(()) => return,
                    Err(err) => log::debug!("sound status: {err:#}"),
                }
                if sender.send(Message::Sound(None)).is_err() {
                    return;
                }
                thread::sleep(delay);
                delay = (delay * 2).min(Duration::from_secs(60));
            }
        })
        .expect("can't start a thread");
}

/// Follows the default output until the connection fails. Returns Ok only if the bar is gone.
fn follow(sender: &calloop::channel::Sender<Message>) -> anyhow::Result<()> {
    let mut proplist = Proplist::new().context("no proplist")?;
    let _ = proplist.set_str(properties::APPLICATION_NAME, "Porcelain top bar");
    let _ = proplist.set_str(properties::APPLICATION_ID, "org.porcelainos.Bar");

    let mut mainloop = Mainloop::new().context("no PulseAudio main loop")?;
    let context = Rc::new(RefCell::new(
        Context::new_with_proplist(&mainloop, "porcelain-bar", &proplist)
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
    let refresh = {
        let context = context.clone();
        let sender = sender.clone();
        let gone = gone.clone();
        Rc::new(move || refresh(&context, &sender, &gone))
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
    }
}

/// Reads the default output and sends it.
fn refresh(
    context: &Rc<RefCell<Context>>,
    sender: &calloop::channel::Sender<Message>,
    gone: &Rc<RefCell<bool>>,
) {
    let introspector = context.borrow().introspect();
    let context = context.clone();
    let sender = sender.clone();
    let gone = gone.clone();
    introspector.get_server_info(move |info| {
        let Some(name) = info.default_sink_name.as_ref().map(|n| n.to_string()) else {
            if sender.send(Message::Sound(None)).is_err() {
                *gone.borrow_mut() = true;
            }
            return;
        };
        let sender = sender.clone();
        let gone = gone.clone();
        context
            .borrow()
            .introspect()
            .get_sink_info_by_name(&name, move |result| {
                if let pulse::callbacks::ListResult::Item(sink) = result {
                    let dummy = sink.name.as_deref() == Some(DUMMY_SINK);
                    let sound = (!dummy).then(|| Sound {
                        volume: f64::from(sink.volume.avg().0) / f64::from(Volume::NORMAL.0),
                        muted: sink.mute,
                    });
                    if sender.send(Message::Sound(sound)).is_err() {
                        *gone.borrow_mut() = true;
                    }
                }
            });
    });
}
