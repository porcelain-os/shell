//! An open folder: what is in it, and then every change to it, whoever makes it.
//!
//! The folder isn't kept open, because then its disk couldn't be taken out.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::mem::MaybeUninit;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use rustix::event::{EventfdFlags, PollFd, PollFlags, Timespec, eventfd, poll};
use rustix::fs::FileType;
use rustix::fs::inotify::{self, CreateFlags, ReadFlags, WatchFlags};
use rustix::io::Errno;

use crate::list::{ask, list, mixes_cases};
use crate::{Control, Entry, Fault, parts};

/// The first change is handed over at once, the next ones together, this much later.
const PAUSE: Duration = Duration::from_millis(100); // not a design value
/// Wakes up no more often than this while something changes all the time.
const REST: Duration = Duration::from_millis(10); // not a design value

#[derive(Debug)]
pub enum News {
    /// Some of what is in the folder, while it is read for the first time.
    More(Vec<Entry>),
    /// That was all. Without `follows` the system has no room to watch one more folder, and nothing
    /// else will come.
    Read { follows: bool },
    /// These are new or different, and these names are gone.
    Changed {
        now: Vec<Entry>,
        gone: Vec<OsString>,
    },
    /// All that is in the folder now, instead of all from before.
    All(Vec<Entry>),
    /// Nothing more will come. [`Fault::Gone`] if the folder was deleted, moved or renamed, or its
    /// disk was taken out.
    Ended(Fault),
}

/// Follows a folder until it is dropped. One last bit of news may still be on its way then.
pub struct Follow {
    control: Control,
    wake: Option<Arc<OwnedFd>>,
}

impl Drop for Follow {
    // Not waiting for the thread: a broken disk could hold it, and the window with it.
    fn drop(&mut self) {
        self.control.stop();
        if let Some(wake) = &self.wake {
            let _ = rustix::io::write(wake, &1u64.to_ne_bytes());
        }
    }
}

/// Reads a folder, as [`list`] does, and goes on with what changes. `got` is called from another
/// thread.
pub fn follow(folder: &Path, mut got: impl FnMut(News) + Send + 'static) -> Follow {
    let control = Control::new();
    let wake = eventfd(0, EventfdFlags::CLOEXEC).ok().map(Arc::new);
    let follow = Follow {
        control: control.clone(),
        wake: wake.clone(),
    };
    let folder = folder.to_path_buf();
    let run = move || match run(&folder, &control, wake.as_deref(), &mut got) {
        Ok(()) | Err(Fault::Stopped) => {}
        Err(fault) => got(News::Ended(fault)),
    };
    thread::Builder::new()
        .name("files-follow".into())
        .spawn(run)
        .expect("there is room for a thread");
    follow
}

fn run(
    folder: &Path,
    control: &Control,
    wake: Option<&OwnedFd>,
    got: &mut impl FnMut(News),
) -> Result<(), Fault> {
    let folder = fs::canonicalize(folder)?;
    // Before reading, so that nothing is missed in between.
    let ears = wake.and_then(|wake| Ears::new(&folder, wake).ok());
    list(&folder, control, |some| got(News::More(some)))?;
    got(News::Read {
        follows: ears.is_some(),
    });
    let Some(ears) = ears else { return Ok(()) };
    let mixes_cases = mixes_cases(&File::open(&folder)?);

    let mut heard = Heard::default();
    let mut next = Instant::now();
    loop {
        let waits = heard.something();
        ears.wait(waits.then(|| next.saturating_duration_since(Instant::now())))?;
        control.check()?;
        ears.hear(&mut heard)?;
        if heard.something() && Instant::now() >= next {
            let start = Instant::now();
            let heard = std::mem::take(&mut heard);
            // Such a disk may call the same file `a` here and `A` there.
            let news = if heard.too_much || mixes_cases {
                let mut all = Vec::new();
                list(&folder, control, |some| all.extend(some))?;
                News::All(all)
            } else {
                look(&File::open(&folder)?, heard.names)
            };
            control.check()?;
            got(news);
            next = Instant::now() + PAUSE.max(start.elapsed() * 4);
        }
        ears.rest()?;
        control.check()?;
    }
}

/// How these are now.
fn look(folder: &File, mut names: HashMap<OsString, bool>) -> News {
    let there = names.iter().filter(|&(_, &there)| there);
    let there = there.map(|(name, _)| (name.clone(), FileType::Unknown));
    let now = ask(folder, there.collect());
    for entry in &now {
        names.remove(&*entry.name);
    }
    News::Changed {
        now,
        gone: names.into_keys().collect(),
    }
}

#[derive(Default)]
struct Heard {
    /// Whether each was there after the last change to it.
    names: HashMap<OsString, bool>,
    /// The system couldn't remember all of it.
    too_much: bool,
}

impl Heard {
    fn something(&self) -> bool {
        self.too_much || !self.names.is_empty()
    }
}

struct Ears<'a> {
    inotify: OwnedFd,
    wake: &'a OwnedFd,
    folder: i32,
    /// What the folder around calls it.
    name: &'a OsStr,
}

impl<'a> Ears<'a> {
    fn new(folder: &'a Path, wake: &'a OwnedFd) -> Result<Self, Errno> {
        let inotify = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK)?;
        let changes = WatchFlags::CREATE
            | WatchFlags::DELETE
            | WatchFlags::MOVED_FROM
            | WatchFlags::MOVED_TO
            | WatchFlags::MODIFY
            | WatchFlags::ATTRIB
            | WatchFlags::CLOSE_WRITE
            | WatchFlags::DELETE_SELF
            | WatchFlags::MOVE_SELF
            | WatchFlags::EXCL_UNLINK
            | WatchFlags::ONLYDIR;
        let ears = Self {
            folder: inotify::add_watch(&inotify, folder, changes)?,
            name: folder.file_name().unwrap_or_default(),
            inotify,
            wake,
        };
        // When a folder further up gets another name, this one has another place. And a deleted
        // folder that a terminal is still in says nothing itself, only the one around it does.
        let mut also = WatchFlags::DELETE;
        for around in folder.ancestors().skip(1) {
            let flags = WatchFlags::MOVE_SELF | WatchFlags::ONLYDIR | also;
            // Not allowed to look into some of them, maybe.
            let _ = inotify::add_watch(&ears.inotify, around, flags);
            also = WatchFlags::empty();
        }
        Ok(ears)
    }

    /// Sleeps until something happens, or for so long.
    fn wait(&self, most: Option<Duration>) -> Result<(), Errno> {
        let ears = [&self.inotify, self.wake];
        sleep(&mut ears.map(|ear| PollFd::new(ear, PollFlags::IN)), most)
    }

    /// Sleeps a little, unless it is to stop.
    fn rest(&self) -> Result<(), Errno> {
        sleep(&mut [PollFd::new(self.wake, PollFlags::IN)], Some(REST))
    }

    fn hear(&self, heard: &mut Heard) -> Result<(), Fault> {
        let mut buffer = [MaybeUninit::uninit(); 8192];
        let mut events = inotify::Reader::new(&self.inotify, &mut buffer);
        loop {
            let event = match events.next() {
                Ok(event) => event,
                Err(Errno::AGAIN) => return Ok(()),
                Err(Errno::INTR) => continue,
                Err(error) => return Err(error.into()),
            };
            let what = event.events();
            let name = event
                .file_name()
                .map(|name| OsStr::from_bytes(name.to_bytes()));
            if what.contains(ReadFlags::QUEUE_OVERFLOW) {
                heard.too_much = true;
                continue;
            }
            let over = ReadFlags::DELETE_SELF
                | ReadFlags::MOVE_SELF
                | ReadFlags::UNMOUNT
                | ReadFlags::IGNORED;
            if what.intersects(over) {
                return Err(Fault::Gone);
            }
            let Some(name) = name else { continue };
            let removed = what.intersects(ReadFlags::DELETE | ReadFlags::MOVED_FROM);
            if event.wd() != self.folder {
                if removed && name == self.name {
                    return Err(Fault::Gone);
                }
            } else if !parts::is_part(name) {
                heard.names.insert(name.to_owned(), !removed);
            }
        }
    }
}

fn sleep(until: &mut [PollFd], most: Option<Duration>) -> Result<(), Errno> {
    let most = most.map(|most| Timespec {
        tv_sec: most.as_secs() as _,
        tv_nsec: most.subsec_nanos() as _,
    });
    match poll(until, most.as_ref()) {
        Ok(_) | Err(Errno::INTR) => Ok(()),
        Err(error) => Err(error),
    }
}
