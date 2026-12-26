//! Plays a video's sound through PipeWire's PulseAudio side. All of it happens on one thread, which
//! sleeps until the sound card wants more or somebody rings its `bell`.

use std::io;
use std::os::fd::{AsRawFd as _, OwnedFd};
use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};
use std::thread;
use std::time::Duration;

use anyhow::{Context as _, bail, ensure};
use libpulse_binding::context::{Context, FlagSet as ContextFlags, State as ContextState};
use libpulse_binding::def::BufferAttr;
use libpulse_binding::mainloop::api::Mainloop as _;
use libpulse_binding::mainloop::events::io::FlagSet as IoFlags;
use libpulse_binding::mainloop::standard::{IterateResult, Mainloop};
use libpulse_binding::proplist::{Proplist, properties};
use libpulse_binding::sample::{Format, Spec};
use libpulse_binding::stream::{FlagSet, Latency, SeekMode, State, Stream};
use porcelain_video::RATE;
use rustix::event::{EventfdFlags, eventfd};

use super::player::Deck;

/// So much is given to the sound card ahead, and it is topped up after so much of it.
const AHEAD: u32 = 120; // not a design value
const STEP: u32 = 40; // not a design value
const OFTEN: u32 = 12; // not a design value
/// Four bytes for each of the two sides.
const EACH: usize = 8;
/// A sound server that doesn't answer in this time isn't waited for.
const PATIENCE: Duration = Duration::from_secs(1); // not a design value

/// Wakes the thread, which then looks at the reel.
#[derive(Clone)]
pub struct Sound(Arc<OwnedFd>);

impl Sound {
    pub fn look(&self) {
        let _ = rustix::io::write(&*self.0, &1u64.to_ne_bytes());
    }
}

/// None if there is nothing to play it on. The video plays without sound then.
pub fn open(deck: &Arc<Deck>) -> Option<Sound> {
    let bell = eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK).ok()?;
    let sound = Sound(Arc::new(bell));
    let (tell, told) = channel();
    let (theirs, bell) = (deck.clone(), sound.0.clone());
    let name = thread::Builder::new().name("video-sound".into());
    name.spawn(move || {
        if let Err(err) = play(&theirs, &bell, &tell) {
            log::warn!("a video plays without sound: {err:#}");
        }
        // From now on only the clock counts.
        let mut reel = theirs.reel();
        if std::mem::take(&mut reel.by_sound) && reel.playing {
            let (start, at) = (reel.start, reel.ring.at());
            reel.ring = Default::default();
            reel.heard(start, at);
            reel.free_run();
        }
        drop(reel);
        theirs.notice();
    })
    .ok()?;
    told.recv_timeout(PATIENCE).ok()?;
    Some(sound)
}

fn play(deck: &Deck, bell: &Arc<OwnedFd>, ready: &Sender<()>) -> anyhow::Result<()> {
    let mut main = Mainloop::new().context("there is no loop")?;
    let mut about = Proplist::new().context("there is no list")?;
    for (key, value) in [
        (properties::APPLICATION_NAME, "Viewer"),
        (properties::APPLICATION_ID, "porcelain-viewer"),
        (properties::APPLICATION_ICON_NAME, "porcelain-viewer"),
        (properties::MEDIA_ROLE, "video"),
    ] {
        let _ = about.set_str(key, value);
    }
    let context = Context::new_with_proplist(&main, "Viewer", &about);
    let mut context = context.context("there is no connection")?;
    context.connect(None, ContextFlags::NOAUTOSPAWN, None)?;
    loop {
        turn(&mut main)?;
        match context.get_state() {
            ContextState::Ready => break,
            state => ensure!(state.is_good(), "there is no sound server"),
        }
    }
    let spec = Spec {
        format: Format::FLOAT32NE,
        channels: 2,
        rate: RATE,
    };
    let bytes = |milliseconds: u32| RATE / 1000 * milliseconds * EACH as u32;
    let wants = BufferAttr {
        maxlength: u32::MAX,
        tlength: bytes(AHEAD),
        prebuf: bytes(STEP),
        minreq: bytes(STEP),
        fragsize: u32::MAX,
    };
    let stream = Stream::new(&mut context, "Video", &spec, None);
    let mut stream = stream.context("there is no stream")?;
    // It is asked how late it is after writing, so that nothing wakes up while it stands still.
    let flags = FlagSet::INTERPOLATE_TIMING;
    stream.connect_playback(None, Some(&wants), flags, None, None)?;
    loop {
        turn(&mut main)?;
        match stream.get_state() {
            State::Ready => break,
            state => ensure!(state.is_good(), "there is nothing to play it on"),
        }
    }
    let rings = bell.clone();
    let _bell = main.new_io_event(
        bell.as_raw_fd(),
        IoFlags::INPUT,
        Box::new(move |_, _, _| {
            let _ = rustix::io::read(&*rings, &mut [0; 8]);
        }),
    );
    deck.reel().by_sound = true;
    ready.send(()).context("it took too long")?;

    let (mut start, mut corked, mut loud) = (deck.reel().start, false, 1f32);
    let (mut pushed, mut written) = (false, 0u32);
    loop {
        {
            let mut reel = deck.reel();
            if reel.closed {
                return Ok(());
            }
            if reel.start != start {
                // What is on its way to the card is from somewhere else.
                start = reel.start;
                (pushed, written) = (false, 0);
                stream.flush(None);
            }
            if reel.playing == corked {
                (corked, written) = (!reel.playing, 0);
                stream.set_corked_state(corked, None);
            }
            let room = stream.writable_size().unwrap_or(0) / EACH * 2;
            let mut some = if corked {
                Vec::new()
            } else {
                reel.ring.take(room)
            };
            if !some.is_empty() {
                // Without a click.
                let (to, each) = (if reel.quiet { 0. } else { 1. }, 2. / some.len() as f32);
                let from = loud;
                for (i, both) in some.chunks_mut(2).enumerate() {
                    let now = from + (to - from) * (i + 1) as f32 * each;
                    both.iter_mut().for_each(|v| *v *= now);
                }
                loud = to;
                let bytes: Vec<u8> = some.iter().flat_map(|v| v.to_ne_bytes()).collect();
                stream.write_copy(&bytes, 0, SeekMode::Relative)?;
                // Often at first, then only to stay right.
                if written < OFTEN || written.is_multiple_of(OFTEN) {
                    stream.update_timing_info(None);
                }
                written += 1;
            }
            if reel.is_over() && !pushed && !corked {
                // Less than it waits for before it begins, but there is nothing more.
                pushed = true;
                stream.trigger(None);
            }
            if !corked && let Ok(Latency::Positive(late)) = stream.get_latency() {
                let at = reel.ring.at() - late.0 as f64 / 1e6;
                if reel.ring.at() > 0. {
                    reel.heard(start, at);
                    drop(reel);
                    deck.notice();
                }
            }
        }
        turn(&mut main)?;
        ensure!(
            stream.get_state().is_good() && context.get_state().is_good(),
            "the sound server is gone"
        );
    }
}

/// Sleeps until something happens, and does what is due.
fn turn(main: &mut Mainloop) -> anyhow::Result<()> {
    match main.iterate(true) {
        IterateResult::Success(_) => Ok(()),
        IterateResult::Quit(_) => bail!("it was told to stop"),
        IterateResult::Err(err) => Err(err).context(io::Error::last_os_error()),
    }
}
