//! Shows each picture when it is due. What comes from the decoder is kept in a `Reel`, which three
//! threads look at: one hears what the decoder says, one waits for the next picture, and one, in
//! `sound`, plays. While nothing plays, all of them sleep.

use std::collections::VecDeque;
use std::fs::File;
use std::net::Shutdown;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use porcelain_video::{Ask, Facts, Fault, Look, RATE, Room, Start, Tell};

use super::sound::{self, Sound};

/// The decoder hears about this often how far it is, to leave out what would be late anyway.
const SAY: Duration = Duration::from_millis(100); // not a design value
/// Closer than this, a picture is due: a screen shows it a bit later anyway.
const EARLY: f64 = 0.002; // not a design value
/// The sound card's clock and ours are rarely this far apart. Then ours was wrong.
const APART: f64 = 0.08; // not a design value
/// Otherwise it only goes a part of the way, so that pictures don't jump.
const NEARER: f64 = 0.15; // not a design value
/// The decoder sends about a second of sound ahead. One that sends this many isn't ours anymore.
const TOO_MUCH: usize = RATE as usize * 2 * 30; // not a design value

/// A picture in the memory that the decoder shares. It is given back when this goes.
pub struct Frame {
    room: Arc<Room>,
    slot: u32,
    pub look: Look,
    pub at: f64,
}

impl Frame {
    /// The bytes of all three planes, which mean nothing by themselves: the decoder could still
    /// write to them.
    pub fn bytes(&self, facts: &Facts) -> *const u8 {
        self.room.area.slot(facts, self.slot as usize)
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        // If the decoder is gone, nobody needs it back.
        let _ = self.room.ask(Ask::Free(self.slot));
    }
}

/// Which second it is. It never goes further than there is something to hear.
#[derive(Clone, Copy, Debug)]
pub struct Clock {
    at: f64,
    since: Option<Instant>,
    until: f64,
}

impl Clock {
    fn stopped(at: f64) -> Self {
        let until = f64::INFINITY;
        let since = None;
        Self { at, since, until }
    }

    pub fn now(&self) -> f64 {
        let gone = self.since.map_or(0., |since| since.elapsed().as_secs_f64());
        (self.at + gone).min(self.until.max(self.at))
    }

    fn stop(&mut self) {
        *self = Self::stopped(self.now());
    }

    fn go(&mut self) {
        if self.since.is_none() {
            self.since = Some(Instant::now());
        }
    }

    /// What is heard now is from this second, and what comes after it goes until then.
    fn heard(&mut self, at: f64, until: f64) {
        let now = self.now();
        let apart = at - now;
        self.at = match self.since.is_none() || apart.abs() > APART {
            true => at,
            false => now + apart * NEARER,
        };
        (self.since, self.until) = (Some(Instant::now()), until);
    }
}

/// The sound that wasn't played yet, without gaps.
#[derive(Default)]
pub struct Ring {
    samples: VecDeque<f32>,
    /// The second it begins with.
    at: f64,
}

impl Ring {
    pub fn take(&mut self, most: usize) -> Vec<f32> {
        let some: Vec<f32> = self.samples.drain(..most.min(self.samples.len())).collect();
        self.at += some.len() as f64 / 2. / f64::from(RATE);
        some
    }
    pub fn at(&self) -> f64 {
        self.at
    }
}

/// What all three threads look at.
pub struct Reel {
    /// Counts where it went on from.
    pub start: u64,
    pub playing: bool,
    pub quiet: bool,
    pub ring: Ring,
    pub closed: bool,
    /// Whether the sound says what time it is. Otherwise only the clock does.
    pub by_sound: bool,
    clock: Clock,
    frames: VecDeque<Frame>,
    /// For the window.
    shown: Option<Frame>,
    /// Nothing of this start was shown yet.
    fresh: bool,
    end: Option<f64>,
    ended: bool,
    fault: Option<Fault>,
    said: Option<Instant>,
}

impl Reel {
    /// The sound says that this is what is heard.
    pub fn heard(&mut self, start: u64, at: f64) {
        if self.playing && self.start == start {
            // After its last bit there may still be a picture.
            let until = match self.end {
                Some(_) if self.ring.samples.is_empty() => f64::INFINITY,
                _ => self.ring.at,
            };
            self.clock.heard(at, until);
        }
    }
    /// There is no sound anymore that could say when to wait.
    pub fn free_run(&mut self) {
        self.clock.until = f64::INFINITY;
    }
    /// Whether everything there is was already taken out of the ring.
    pub fn is_over(&self) -> bool {
        self.end.is_some() && self.ring.samples.is_empty()
    }
}

pub struct Deck {
    room: Arc<Room>,
    reel: Mutex<Reel>,
    changed: Condvar,
    news: Box<dyn Fn() + Send + Sync>,
}

impl Deck {
    pub fn reel(&self) -> MutexGuard<'_, Reel> {
        self.reel.lock().unwrap_or_else(PoisonError::into_inner)
    }
    /// The clock runs differently now.
    pub fn notice(&self) {
        self.changed.notify_all();
    }
}

/// What the window shows of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Now {
    pub at: f64,
    pub playing: bool,
    pub ended: bool,
    pub fault: Option<Fault>,
}

pub struct Player {
    deck: Arc<Deck>,
    sound: Option<Sound>,
    pub facts: Facts,
    /// Where to go to once the last jump was seen.
    next: Mutex<Option<f64>>,
}

impl Drop for Player {
    fn drop(&mut self) {
        let mut reel = self.deck.reel();
        reel.closed = true;
        reel.frames.clear();
        reel.shown = None;
        drop(reel);
        // The decoder ends, and so do the threads that listen to it.
        let _ = self.deck.room.line.shutdown(Shutdown::Both);
        self.deck.notice();
        if let Some(sound) = &self.sound {
            sound.look();
        }
    }
}

impl Player {
    /// Opens it, which takes a moment, and shows its first picture, standing still. `news` is called when there is something new for
    /// the window. This is for a thread of its own, which stays until the player is gone: the
    /// decoder's room ends with the thread that opened it.
    pub fn run(
        start: &dyn Start,
        path: &Path,
        news: impl Fn() + Send + Sync + 'static,
        opened: impl FnOnce(Result<Self, Fault>),
    ) {
        match Self::open(start, path, news) {
            Ok(player) => {
                let (deck, sound) = (player.deck.clone(), player.sound.clone());
                let slots = player.facts.slots();
                opened(Ok(player));
                listen(&deck, sound.as_ref(), slots);
            }
            Err(fault) => opened(Err(fault)),
        }
    }

    fn open(
        start: &dyn Start,
        path: &Path,
        news: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self, Fault> {
        let file = File::open(path).map_err(|_| Fault::Broken)?;
        let (room, facts) = Room::open(start, &file)?;
        let room = Arc::new(room);
        room.ask(Ask::From { start: 1, at: 0. })
            .map_err(|_| Fault::Gone)?;
        let deck = Arc::new(Deck {
            room,
            reel: Mutex::new(Reel {
                start: 1,
                playing: false,
                quiet: false,
                ring: Ring::default(),
                closed: false,
                by_sound: false,
                clock: Clock::stopped(0.),
                frames: VecDeque::new(),
                shown: None,
                fresh: true,
                end: None,
                ended: false,
                fault: None,
                said: None,
            }),
            changed: Condvar::new(),
            news: Box::new(news),
        });
        let sound = facts.has_sound.then(|| sound::open(&deck)).flatten();
        let shows = deck.clone();
        let name = thread::Builder::new().name("video-show".into());
        let begun = name.spawn(move || show(&shows));
        let player = Self {
            deck,
            sound,
            facts,
            next: Mutex::default(),
        };
        begun.map(|_| player).map_err(|_| Fault::NoRoom)
    }

    pub fn now(&self) -> Now {
        let reel = self.deck.reel();
        let at = reel.clock.now();
        Now {
            at: match reel.end {
                Some(end) if reel.ended => end,
                _ => at,
            },
            playing: reel.playing,
            ended: reel.ended,
            fault: reel.fault,
        }
    }

    /// The picture that is due now, if it wasn't asked for yet.
    pub fn picture(&self) -> Option<Frame> {
        let shown = self.deck.reel().shown.take();
        let next = shown.is_some().then(|| self.wanted().take()).flatten();
        if let Some(at) = next {
            self.jump(at);
        }
        shown
    }

    pub fn play(&self, on: bool) {
        let mut reel = self.deck.reel();
        if reel.fault.is_some() || reel.playing == on {
            return;
        }
        if on && reel.ended {
            drop(reel);
            self.jump(0.);
            reel = self.deck.reel();
        }
        reel.playing = on;
        if !on {
            reel.clock.stop();
        } else if !reel.by_sound && !reel.fresh {
            reel.clock.go();
        }
        drop(reel);
        self.tell();
    }

    pub fn quiet(&self, on: bool) {
        self.deck.reel().quiet = on;
    }

    /// Goes to this second. While the last jump wasn't seen yet, it waits: only the last of many
    /// counts, as when the mouse is dragged along the line.
    pub fn go(&self, at: f64) {
        let at = match self.facts.long {
            long if long > 0. => at.clamp(0., long),
            _ => at.max(0.),
        };
        let waits = {
            let reel = self.deck.reel();
            reel.fresh && !reel.ended && reel.fault.is_none()
        };
        if waits {
            *self.wanted() = Some(at);
        } else {
            self.jump(at);
        }
    }

    /// Where it is going to, if it isn't there yet.
    pub fn going(&self) -> Option<f64> {
        *self.wanted()
    }

    fn wanted(&self) -> MutexGuard<'_, Option<f64>> {
        self.next.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn jump(&self, at: f64) {
        let start = {
            let mut reel = self.deck.reel();
            if reel.fault.is_some() {
                return;
            }
            reel.start += 1;
            reel.clock = Clock::stopped(at);
            reel.frames.clear();
            reel.ring = Ring::default();
            (reel.fresh, reel.end, reel.ended) = (true, None, false);
            reel.said = None;
            reel.start
        };
        let _ = self.deck.room.ask(Ask::From { start, at });
        self.tell();
    }

    fn tell(&self) {
        self.deck.notice();
        if let Some(sound) = &self.sound {
            sound.look();
        }
    }
}

/// Puts what the decoder says where it belongs. There is room for so many pictures.
fn listen(deck: &Arc<Deck>, sound: Option<&Sound>, slots: usize) {
    let fault = loop {
        let told = Tell::hear(&mut &deck.room.line);
        let mut reel = deck.reel();
        if reel.closed {
            return;
        }
        match told {
            // A harmful video could have taken it over. It ends with this, and the Viewer doesn't.
            Ok(Tell::Picture { slot, .. })
                if slot as usize >= slots || reel.frames.len() >= slots =>
            {
                log::warn!("the decoder sent a picture that can't be there");
                break Fault::Gone;
            }
            Ok(Tell::Sound { .. }) if reel.ring.samples.len() > TOO_MUCH => {
                log::warn!("the decoder sent too much sound");
                break Fault::Gone;
            }
            Ok(Tell::Picture {
                start,
                slot,
                look,
                at,
            }) => {
                let room = deck.room.clone();
                let frame = Frame {
                    room,
                    slot,
                    look,
                    at,
                };
                if start == reel.start {
                    reel.frames.push_back(frame);
                    drop(reel);
                    deck.notice();
                }
            }
            Ok(Tell::Sound {
                start,
                at,
                sound: some,
            }) => {
                if start == reel.start && reel.by_sound {
                    if reel.ring.samples.is_empty() {
                        reel.ring.at = at;
                    }
                    reel.ring.samples.extend(some);
                    drop(reel);
                    if let Some(sound) = sound {
                        sound.look();
                    }
                }
            }
            Ok(Tell::End { start, at }) => {
                if start == reel.start {
                    reel.end = Some(at);
                    drop(reel);
                    deck.notice();
                    if let Some(sound) = sound {
                        sound.look();
                    }
                }
            }
            Ok(Tell::Not(fault)) => break fault,
            Ok(Tell::Ready | Tell::Open(_)) => {}
            Err(err) => {
                log::warn!("the decoder is gone: {err}");
                break Fault::Gone;
            }
        }
    };
    let mut reel = deck.reel();
    reel.fault = Some(fault);
    reel.playing = false;
    reel.clock.stop();
    drop(reel);
    deck.notice();
    (deck.news)();
}

/// Waits for the next picture that is due, and hands it to the window.
fn show(deck: &Arc<Deck>) {
    let mut reel = deck.reel();
    while !reel.closed {
        let now = reel.clock.now();
        let mut news = false;
        // What another one is due after is late, and left out.
        while reel.playing && !reel.fresh && reel.frames.get(1).is_some_and(|next| next.at <= now) {
            reel.frames.pop_front();
        }
        let due = reel.frames.front().is_some_and(|frame| {
            // The first one is shown at once, also while it stands still.
            reel.fresh || (reel.playing && frame.at <= now + EARLY)
        });
        if due {
            reel.shown = reel.frames.pop_front();
            news = true;
            if std::mem::take(&mut reel.fresh) && reel.playing && !reel.by_sound {
                reel.clock.go();
            }
        }
        // All of it was seen and heard. Without a single picture there is nothing to wait for.
        if let Some(end) = reel.end
            && reel.frames.is_empty()
            && !reel.ended
            && (reel.fresh || now >= end - EARLY)
        {
            (reel.ended, reel.playing, reel.fresh) = (true, false, false);
            reel.clock = Clock::stopped(end);
            news = true;
        }
        if reel.playing && reel.said.is_none_or(|said| said.elapsed() >= SAY) {
            reel.said = Some(Instant::now());
            let start = reel.start;
            let _ = deck.room.ask(Ask::Now { start, at: now });
        }
        if news {
            drop(reel);
            (deck.news)();
            reel = deck.reel();
            continue;
        }
        let next = match (reel.frames.front(), reel.end) {
            (Some(frame), _) => Some(frame.at),
            (None, Some(end)) if !reel.ended => Some(end),
            _ => None,
        };
        let runs = reel.playing && reel.clock.since.is_some();
        reel = match next.filter(|_| runs) {
            // It may stand still because the sound isn't there yet, which is noticed.
            Some(at) if at - now > EARLY && now < reel.clock.until => {
                let wait = Duration::from_secs_f64((at - now).clamp(0.0005, 1.));
                let woken = deck.changed.wait_timeout(reel, wait);
                woken.unwrap_or_else(PoisonError::into_inner).0
            }
            Some(at) if at - now <= EARLY => {
                // The end, while a picture is still missing for it.
                let moment = Duration::from_millis(1); // not a design value
                let woken = deck.changed.wait_timeout(reel, moment);
                woken.unwrap_or_else(PoisonError::into_inner).0
            }
            _ => deck
                .changed
                .wait(reel)
                .unwrap_or_else(PoisonError::into_inner),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clock_never_runs_past_what_can_be_heard() {
        let mut clock = Clock::stopped(3.);
        assert_eq!(clock.now(), 3.);
        clock.heard(3., 3.02);
        thread::sleep(Duration::from_millis(40));
        assert_eq!(clock.now(), 3.02);
        // A bit further, it follows softly; much further, at once.
        clock.heard(3.04, 9.);
        assert!((3.02..3.03).contains(&clock.now()), "{clock:?}");
        clock.heard(5., 9.);
        assert!((5. ..5.02).contains(&clock.now()));
        clock.stop();
        let at = clock.now();
        thread::sleep(Duration::from_millis(5));
        assert_eq!(clock.now(), at);
    }

    #[test]
    fn the_ring_knows_which_second_it_is() {
        let mut ring = Ring {
            samples: vec![0.; RATE as usize * 2].into(),
            at: 2.,
        };
        assert_eq!(ring.take(RATE as usize).len(), RATE as usize);
        assert_eq!(ring.at(), 2.5);
        assert_eq!(ring.take(usize::MAX).len(), RATE as usize);
        assert_eq!(ring.at(), 3.);
    }

    /// A decoder that a video took over: it says what it wants.
    struct Taken(std::path::PathBuf);

    impl Start for Taken {
        fn start(
            &self,
            _: std::os::fd::OwnedFd,
            line: std::os::fd::OwnedFd,
            _: std::os::fd::OwnedFd,
        ) -> std::io::Result<std::process::Child> {
            let mut says = std::process::Command::new("/bin/sh");
            says.args(["-c", "cat \"$0\" >&0; exec sleep 20"]);
            says.arg(&self.0).stdin(line).spawn()
        }
    }

    #[test]
    fn a_decoder_that_was_taken_over_ends_alone() {
        let facts = Facts {
            width: 64,
            height: 64,
            deep: false,
            turn: 0,
            stretch: 1.,
            long: 9.,
            rate: 25.,
            has_sound: false,
        };
        let picture = |slot| Tell::Picture {
            start: 1,
            slot,
            look: Look::default(),
            at: 0.,
        };
        let many = facts.slots() + 2;
        let nonsense = [vec![picture(99)], vec![picture(0); many]];
        for (i, says) in nonsense.into_iter().enumerate() {
            let all = [Tell::Ready, Tell::Open(facts)].into_iter().chain(says);
            let mut bytes = Vec::new();
            all.for_each(|one| one.send(&mut bytes).unwrap());
            let file = std::env::temp_dir().join(format!("taken-{}-{i}", std::process::id()));
            std::fs::write(&file, bytes).unwrap();
            let (say, hear) = std::sync::mpsc::channel();
            let start = Taken(file.clone());
            thread::spawn(move || {
                Player::run(
                    &start,
                    Path::new("/dev/null"),
                    || (),
                    |player| {
                        let _ = say.send(player);
                    },
                );
            });
            let player = hear.recv().unwrap().expect("it opens");
            let until = Instant::now() + Duration::from_secs(10);
            while player.now().fault.is_none() && Instant::now() < until {
                thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(player.now().fault, Some(Fault::Gone));
            let _ = std::fs::remove_file(file);
        }
    }
}
