//! What a piece of work and the window say to each other.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::{Done, Fault, wire};

/// How often the window hears how far it is, at most.
pub(crate) const TELL: Duration = Duration::from_millis(100); // not a design value

/// To pause or stop the work, from any thread.
#[derive(Clone, Default)]
pub struct Control(Arc<Inner>);

#[derive(Default)]
struct Inner {
    stopped: AtomicBool,
    paused: Mutex<bool>,
    go_on: Condvar,
    /// In tests: stops by itself after this many looks, plus one. 0 is never.
    fuse: AtomicU64,
}

impl Control {
    pub fn new() -> Self {
        Self::default()
    }

    /// Stops by itself after `looks` places where it could stop, for tests.
    #[doc(hidden)]
    pub fn stops_after(looks: u64) -> Self {
        let control = Self::new();
        control.0.fuse.store(looks + 1, Ordering::Relaxed);
        control
    }

    pub fn stop(&self) {
        // Held, so that it can't fall between someone's look and their wait, who would then sleep on.
        let _paused = self.0.paused.lock().unwrap();
        self.0.stopped.store(true, Ordering::Relaxed);
        self.0.go_on.notify_all();
    }

    pub fn pause(&self, on: bool) {
        *self.0.paused.lock().unwrap() = on;
        self.0.go_on.notify_all();
    }

    /// Whether it was stopped, and whether it is paused, to pass that on to where the work is.
    pub fn now(&self) -> (bool, bool) {
        let stopped = self.0.stopped.load(Ordering::Relaxed);
        (stopped, *self.0.paused.lock().unwrap())
    }

    /// Waits while paused, and fails once it was stopped.
    pub fn check(&self) -> Result<(), Fault> {
        if self.0.fuse.load(Ordering::Relaxed) > 0
            && self.0.fuse.fetch_sub(1, Ordering::Relaxed) == 1
        {
            self.stop();
        }
        let paused = self.0.paused.lock().unwrap();
        let stopped = || self.0.stopped.load(Ordering::Relaxed);
        drop(self.0.go_on.wait_while(paused, |on| *on && !stopped()));
        if stopped() {
            Err(Fault::Stopped)
        } else {
            Ok(())
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Phase {
    /// Finding out how much there is to do.
    #[default]
    Counting,
    Working,
    /// Everything is written, and the disk takes it in. Pulling out a stick now loses it.
    Finishing,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Progress {
    pub phase: Phase,
    pub bytes: u64,
    pub all_bytes: u64,
    /// How many of `bytes` were empty stretches, which aren't written.
    pub empty: u64,
    pub all_empty: u64,
    pub items: u64,
    pub all_items: u64,
    /// What it is at.
    #[serde(with = "wire::path")]
    pub at: PathBuf,
}

impl Progress {
    pub fn written(&self) -> u64 {
        self.bytes.saturating_sub(self.empty)
    }

    /// What is still to be written, as far as we know.
    pub fn to_write(&self) -> u64 {
        let all = self.all_bytes.saturating_sub(self.all_empty);
        all.saturating_sub(self.written())
    }
}

/// Something with that name is there already.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Clash {
    #[serde(with = "wire::path")]
    pub from: PathBuf,
    #[serde(with = "wire::path")]
    pub to: PathBuf,
    /// Two folders can become one.
    pub both_folders: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OnClash {
    /// The new one gets a number.
    KeepBoth,
    /// The old one goes to the trash.
    Replace,
    /// The new folder's things go into the old one. Only for two folders.
    Merge,
    Skip,
    Stop,
}

/// Something that wasn't done.
#[derive(Debug, Serialize, Deserialize)]
pub struct Problem {
    #[serde(with = "wire::path")]
    pub path: PathBuf,
    pub fault: Fault,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnProblem {
    Skip,
    TryAgain,
    Stop,
}

/// What the window answers. It is asked on the thread that works, which waits for the answer.
pub trait Talk {
    fn progress(&mut self, _now: &Progress) {}
    fn clash(&mut self, _clash: &Clash) -> OnClash {
        OnClash::KeepBoth
    }
    fn problem(&mut self, _problem: &Problem) -> OnProblem {
        OnProblem::Skip
    }
}

/// Asks nobody: keeps both, and leaves out what doesn't work.
pub struct Quiet;
impl Talk for Quiet {}

/// How it went.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Report {
    /// What was done, to undo it.
    pub done: Done,
    /// Where the things are now that were copied or moved.
    #[serde(with = "wire::paths")]
    pub placed: Vec<PathBuf>,
    /// What was left out.
    pub problems: Vec<Problem>,
    /// Why it ended before all was done.
    pub ended: Option<Fault>,
}

impl Report {
    pub fn is_whole(&self) -> bool {
        self.ended.is_none() && self.problems.is_empty()
    }
}

/// Counts, and tells the window now and then.
pub(crate) struct Teller<'a> {
    pub control: &'a Control,
    pub talk: &'a mut dyn Talk,
    pub now: Progress,
    told: Option<Instant>,
}

impl<'a> Teller<'a> {
    pub fn new(control: &'a Control, talk: &'a mut dyn Talk) -> Self {
        Self {
            control,
            talk,
            now: Progress::default(),
            told: None,
        }
    }

    /// Whether to go on, and time to tell how far it is.
    pub fn check(&mut self) -> Result<(), Fault> {
        self.control.check()?;
        if self.told.is_none_or(|at| at.elapsed() >= TELL) {
            self.tell();
        }
        Ok(())
    }

    /// One more thing is done. Whether to go on.
    pub fn did_one(&mut self) -> Result<(), Fault> {
        self.now.items += 1;
        // More came while it was counted.
        self.now.all_items = self.now.all_items.max(self.now.items);
        self.check()
    }

    pub fn tell(&mut self) {
        self.told = Some(Instant::now());
        self.talk.progress(&self.now);
    }

    pub fn phase(&mut self, phase: Phase) {
        self.now.phase = phase;
        self.tell();
    }

    pub fn at(&mut self, path: &Path) {
        self.now.at.clear();
        self.now.at.push(path);
    }
}
