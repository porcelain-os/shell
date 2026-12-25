//! One open folder. A thread of its own reads it, follows it and sorts it, and the window only
//! ever takes the finished result: with 100,000 files, too, nothing here holds up drawing.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use porcelain_files_engine::{
    By, Control, Entry, Fault, Follow, Kind, News, Order, Trash, Trashed, follow, sort,
};

use crate::{places, sudo};

/// While a big folder is read, what is there so far shows this often.
const SHOWS: Duration = Duration::from_millis(100); // not a design value
/// The trash is looked at again after this at the latest, when something changed.
const LONGEST_REST: Duration = Duration::from_secs(1); // not a design value

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    Folder(PathBuf),
    Trash,
}

impl Place {
    pub fn folder(&self) -> Option<&Path> {
        match self {
            Place::Folder(path) => Some(path),
            Place::Trash => None,
        }
    }
}

/// What is in a folder, as the window shows it.
#[derive(Default)]
pub struct Shown {
    pub entries: Arc<Vec<Entry>>,
    /// Which of them are shown, in their order.
    pub order: Vec<u32>,
    /// In the trash only: where each is from.
    pub trashed: Arc<Vec<Trashed>>,
    /// There is more to come.
    pub reading: bool,
    pub ended: Option<Arc<Fault>>,
    /// Room on its disk.
    pub free: Option<u64>,
    /// Nobody follows it anymore, though it is still there.
    pub lost: bool,
}

impl Shown {
    pub fn len(&self) -> usize {
        self.order.len()
    }

    pub fn entry(&self, row: usize) -> &Entry {
        &self.entries[self.order[row] as usize]
    }

    pub fn trashed(&self, row: usize) -> Option<&Trashed> {
        self.trashed.get(self.order[row] as usize)
    }

    /// What tells it from all others here. In the trash two can have the same name.
    pub fn key(&self, row: usize) -> &OsStr {
        match self.trashed(row) {
            Some(trashed) => trashed.item.as_os_str(),
            None => &self.entry(row).name,
        }
    }

    pub fn find(&self, key: &OsStr) -> Option<usize> {
        (0..self.len()).find(|&row| self.key(row) == key)
    }
}

enum Say {
    /// From the so-manieth time it was read.
    News(u32, News),
    /// It changed. The so-manieth time it was followed has ended with that, maybe.
    Trash(Option<u32>),
    Fresh,
    Order(Order),
    Hidden(bool),
}

/// The newest result, until the window takes it.
#[derive(Default)]
struct Slot {
    shown: Mutex<Option<Shown>>,
    came: Condvar,
}

pub struct Pane {
    pub place: Place,
    say: Sender<Say>,
    slot: Arc<Slot>,
    follow: Option<Follow>,
    times: u32,
    /// Stops the helper, if that reads it.
    asks: Control,
    /// Only the helper may read it. Then nobody follows it.
    helped: Arc<AtomicBool>,
}

impl Drop for Pane {
    fn drop(&mut self) {
        self.asks.stop();
    }
}

impl Pane {
    /// `tell` is called from another thread whenever there is something to `take`.
    pub fn open(
        place: Place,
        order: Order,
        hidden: bool,
        tell: impl Fn() + Send + 'static,
    ) -> Self {
        let (say, said) = channel();
        let slot = Arc::new(Slot::default());
        let reader = Reader {
            folder: match &place {
                Place::Folder(path) => path.clone(),
                Place::Trash => places::home(),
            },
            order,
            hidden,
            times: 0,
            fresh: false,
            entries: Arc::default(),
            trashed: Arc::default(),
            trash: Trash::default(),
            trash_waits: false,
            next_trash: Instant::now(),
            lost: false,
            reading: true,
            ended: None,
        };
        let theirs = slot.clone();
        let show = move |shown| {
            *theirs.shown.lock().unwrap() = Some(shown);
            theirs.came.notify_all();
            tell();
        };
        thread::Builder::new()
            .name("files-folder".into())
            .spawn(move || reader.run(&said, show))
            .expect("there is room for a thread");
        let mut pane = Self {
            place,
            say,
            slot,
            follow: None,
            times: 0,
            asks: Control::new(),
            helped: Arc::default(),
        };
        pane.again();
        pane
    }

    /// Reads all of it again.
    pub fn again(&mut self) {
        self.times += 1;
        let (say, times) = (self.say.clone(), self.times);
        let _ = self.say.send(Say::Fresh);
        self.asks.stop();
        self.asks = Control::new();
        self.helped.store(false, Ordering::Relaxed);
        self.follow = Some(match &self.place {
            Place::Folder(path) => {
                let (asks, helped, folder) = (self.asks.clone(), self.helped.clone(), path.clone());
                follow(path, move |news| {
                    let send = |news| drop(say.send(Say::News(times, news)));
                    if !matches!(news, News::Ended(Fault::NotAllowed)) || !sudo::is_on() {
                        return send(news);
                    }
                    helped.store(true, Ordering::Relaxed);
                    let read = sudo::list(&folder, &asks, |some| send(News::More(some)));
                    send(match read {
                        Ok(()) => News::Read { follows: false },
                        Err(fault) => News::Ended(fault),
                    });
                })
            }
            // Whatever happens in there, or if there is none yet: a look at all of it.
            Place::Trash => follow(&places::trash_files(), move |news| {
                let _ = match news {
                    News::More(_) => Ok(()),
                    // Emptied in one step: another folder has its place now.
                    News::Ended(Fault::Gone) => say.send(Say::Trash(Some(times))),
                    _ => say.send(Say::Trash(None)),
                };
            }),
        });
    }

    /// Whether only the helper can read it. What changes in it isn't noticed.
    pub fn is_helped(&self) -> bool {
        self.helped.load(Ordering::Relaxed)
    }

    pub fn sort(&self, order: Order) {
        let _ = self.say.send(Say::Order(order));
    }

    pub fn show_hidden(&self, on: bool) {
        let _ = self.say.send(Say::Hidden(on));
    }

    /// What is new since the last time.
    pub fn take(&self) -> Option<Shown> {
        self.slot.shown.lock().unwrap().take()
    }

    /// Waits a little until there is something. Nearly always it is there at once, and then the
    /// window never shows an empty folder first.
    pub fn wait(&self, most: Duration) {
        let shown = self.slot.shown.lock().unwrap();
        let waits = |shown: &mut Option<Shown>| shown.is_none();
        drop(self.slot.came.wait_timeout_while(shown, most, waits));
    }
}

struct Reader {
    folder: PathBuf,
    order: Order,
    hidden: bool,
    times: u32,
    fresh: bool,
    entries: Arc<Vec<Entry>>,
    trashed: Arc<Vec<Trashed>>,
    trash: Trash,
    /// Something in the trash changed that isn't read yet.
    trash_waits: bool,
    next_trash: Instant,
    lost: bool,
    reading: bool,
    ended: Option<Arc<Fault>>,
}

impl Reader {
    /// Until the pane is gone.
    fn run(mut self, said: &Receiver<Say>, show: impl Fn(Shown)) {
        let mut last: Option<Instant> = None;
        let mut new = false;
        loop {
            // The first ones show at once, the next ones together.
            let wait = last.filter(|_| new && self.reading);
            let wait = wait.map(|last| SHOWS.saturating_sub(last.elapsed()));
            let trash = self.next_trash.saturating_duration_since(Instant::now());
            let wait = if self.trash_waits { Some(trash) } else { wait };
            let say = match wait {
                Some(wait) => said.recv_timeout(wait),
                None => said.recv().map_err(RecvTimeoutError::from),
            };
            match say {
                Ok(say) => new |= self.hear(say),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            while let Ok(say) = said.try_recv() {
                new |= self.hear(say);
            }
            if self.trash_waits && Instant::now() >= self.next_trash {
                self.read_trash();
                new = true;
            }
            let early = self.reading && last.is_some_and(|last| last.elapsed() < SHOWS);
            if new && !early {
                show(self.look());
                last = Some(Instant::now());
                new = false;
            }
        }
    }

    /// Whether there is something new to show.
    fn hear(&mut self, say: Say) -> bool {
        match say {
            Say::Fresh => {
                self.times += 1;
                // The old ones stay until there is something new.
                self.fresh = true;
                self.reading = true;
                self.ended = None;
                self.lost = false;
                self.next_trash = Instant::now();
                return false;
            }
            Say::Order(order) => self.order = order,
            Say::Hidden(hidden) => self.hidden = hidden,
            Say::Trash(ended) => {
                self.trash_waits = true;
                if ended == Some(self.times) && places::trash_files().is_dir() {
                    self.lost = true;
                    self.next_trash = Instant::now();
                }
                return false;
            }
            Say::News(times, _) if times != self.times => return false,
            Say::News(_, news) => match news {
                News::More(more) => {
                    self.start_anew();
                    Arc::make_mut(&mut self.entries).extend(more);
                }
                News::Read { follows } => {
                    if !follows {
                        log::warn!("changes in a folder aren't followed");
                    }
                    self.start_anew();
                    self.reading = false;
                }
                News::All(all) => self.entries = Arc::new(all),
                News::Changed { now, gone } => self.change(now, gone),
                News::Ended(fault) => {
                    self.reading = false;
                    self.entries = Arc::default();
                    self.ended = Some(Arc::new(fault));
                }
            },
        }
        true
    }

    /// Lets go of what was there before it was read again.
    fn start_anew(&mut self) {
        if std::mem::take(&mut self.fresh) {
            self.entries = Arc::default();
        }
    }

    fn change(&mut self, now: Vec<Entry>, gone: Vec<OsString>) {
        let mut now: HashMap<Box<OsStr>, Entry> =
            now.into_iter().map(|e| (e.name.clone(), e)).collect();
        let gone: std::collections::HashSet<OsString> = gone.into_iter().collect();
        let entries = Arc::make_mut(&mut self.entries);
        entries.retain_mut(|entry| {
            if let Some(new) = now.remove(&entry.name) {
                *entry = new;
            }
            !gone.contains(&*entry.name)
        });
        entries.extend(now.into_values());
    }

    fn read_trash(&mut self) {
        let start = Instant::now();
        self.reading = false;
        self.ended = None;
        self.trash_waits = false;
        let all = self.trash.read();
        let entries = all.iter().map(|(trashed, meta)| {
            let name = trashed.from.as_deref().unwrap_or(&trashed.item);
            let is = |f: fn(&fs::FileType) -> bool| {
                meta.as_ref().is_some_and(|meta| f(&meta.file_type()))
            };
            Entry {
                name: name.file_name().unwrap_or_default().into(),
                kind: if is(fs::FileType::is_dir) {
                    Kind::Folder
                } else if is(fs::FileType::is_symlink) {
                    Kind::BrokenLink
                } else {
                    Kind::File
                },
                size: meta
                    .as_ref()
                    .filter(|meta| meta.is_file())
                    .map_or(0, |meta| meta.len()),
                modified: trashed.when.map_or(0, |when| {
                    when.and_local_timezone(chrono::Local)
                        .earliest()
                        .map_or(0, |when| when.timestamp())
                }),
                hidden: false,
            }
        });
        self.entries = Arc::new(entries.collect());
        self.trashed = Arc::new(all.into_iter().map(|(one, _)| one).collect());
        // Not all the time, if there is a lot in it.
        self.next_trash = Instant::now() + (start.elapsed() * 4).clamp(SHOWS, LONGEST_REST);
    }

    fn look(&self) -> Shown {
        let mut order = sort(&self.entries, self.order);
        if !self.hidden {
            order.retain(|&at| !self.entries[at as usize].hidden);
        }
        let disk = rustix::fs::statvfs(&self.folder).ok();
        Shown {
            entries: self.entries.clone(),
            order,
            trashed: self.trashed.clone(),
            reading: self.reading,
            ended: self.ended.clone(),
            free: disk.map(|disk| disk.f_bavail * disk.f_frsize),
            lost: self.lost,
        }
    }
}

/// What a heading in the list sorts by.
pub fn by(column: i32) -> By {
    match column {
        1 => By::Modified,
        2 => By::Size,
        3 => By::Kind,
        _ => By::Name,
    }
}
