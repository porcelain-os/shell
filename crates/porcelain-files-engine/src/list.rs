//! What is in a folder, fast also with 100,000 files in it.

use std::cmp::Ordering;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;

use rustix::fs::{AtFlags, Dir, FileType, OFlags, StatxFlags, statx};
use unicode_normalization::UnicodeNormalization as _;

use serde::{Deserialize, Serialize};

use crate::sys::{EXFAT, FAT, kind_of_disk};
use crate::wire;
use crate::{Control, Fault, parts};

/// Handed over at once. Small enough that the first ones are there right away.
const BATCH: usize = 512;
/// More make no disk faster.
const ASKERS: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    File,
    Folder,
    /// Leads to a folder.
    FolderLink,
    /// Leads to a file.
    FileLink,
    /// Leads nowhere.
    BrokenLink,
    /// A device, a socket or a pipe.
    Other,
}

impl Kind {
    pub fn is_folder(self) -> bool {
        matches!(self, Kind::Folder | Kind::FolderLink)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    #[serde(with = "wire::name")]
    pub name: Box<OsStr>,
    pub kind: Kind,
    /// 0 for folders.
    pub size: u64,
    /// In seconds since 1970.
    pub modified: i64,
    pub hidden: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    Name,
    Size,
    Modified,
    /// The ending of the name.
    Kind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Order {
    pub by: By,
    pub down: bool,
    /// Files don't mix with them.
    pub folders_first: bool,
}

/// Reads a folder and hands over what is in it, some at a time, in no order. Pieces of copies that
/// aren't whole yet are left out.
pub fn list(
    folder: &Path,
    control: &Control,
    mut got: impl FnMut(Vec<Entry>),
) -> Result<(), Fault> {
    let flags = (OFlags::DIRECTORY | OFlags::CLOEXEC).bits() as i32;
    let folder = {
        use std::os::unix::fs::OpenOptionsExt as _;
        File::options()
            .read(true)
            .custom_flags(flags)
            .open(folder)?
    };
    let mut names = Names(Dir::read_from(&folder)?);
    // Most folders fit in the first batch, and need no help.
    let first = names.batch(control)?;
    if first.len() < BATCH {
        got(ask(&folder, first));
        return Ok(());
    }
    // Alone, so that there is something to see as early as can be.
    let turns = Turns::new(&folder);
    got(turns.ask(&folder, first));
    thread::scope(|scope| {
        let (to_ask, waiting) = mpsc::sync_channel::<Vec<(OsString, FileType)>>(ASKERS * 2);
        let (answer, answers) = mpsc::channel();
        let waiting = Arc::new(Mutex::new(waiting));
        for _ in 0..turns.askers {
            let (waiting, answer) = (waiting.clone(), answer.clone());
            let (folder, turns) = (&folder, &turns);
            scope.spawn(move || {
                loop {
                    let batch = waiting.lock().unwrap().recv();
                    let Ok(batch) = batch else { return };
                    if answer.send(turns.ask(folder, batch)).is_err() {
                        return;
                    }
                }
            });
        }
        drop((answer, waiting));
        let reader = scope.spawn(move || {
            loop {
                let batch = names.batch(control)?;
                if batch.is_empty() || to_ask.send(batch).is_err() {
                    return Ok(());
                }
            }
        });
        answers.into_iter().for_each(&mut got);
        reader.join().expect("the reader doesn't panic")
    })
}

/// Asking several things at once is faster on ext4 and btrfs, and on every disk once the answers are
/// in memory. While xfs still has to read, though, it gets 5 times slower, because all wait for each
/// other. So there, and where we don't know, it is one at a time until nothing waits. And exFAT gets
/// 25 times slower if it isn't asked in the order in which it listed them.
struct Turns {
    /// Whether the last one had to wait for the disk.
    waits: AtomicBool,
    turn: Mutex<()>,
    all_at_once: bool,
    askers: usize,
}

impl Turns {
    fn new(folder: &File) -> Self {
        let kind = kind_of_disk(folder);
        Self {
            waits: AtomicBool::new(true),
            turn: Mutex::new(()),
            all_at_once: matches!(kind, EXT4 | BTRFS),
            askers: match kind {
                EXFAT | FAT => 1,
                _ => ASKERS,
            },
        }
    }

    fn ask(&self, folder: &File, names: Vec<(OsString, FileType)>) -> Vec<Entry> {
        if self.all_at_once {
            return ask(folder, names);
        }
        let waits = self.waits.load(Relaxed);
        let _turn = waits.then(|| self.turn.lock().unwrap());
        let before = times_waited();
        let entries = ask(folder, names);
        self.waits.store(times_waited() != before, Relaxed);
        entries
    }
}

/// How often this thread had to wait for something so far.
fn times_waited() -> i64 {
    // SAFETY: all of it is numbers, for which 0 is fine, and it is there for the call.
    unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        libc::getrusage(libc::RUSAGE_THREAD, &mut usage);
        usage.ru_nvcsw as i64
    }
}

/// How many threads to ask with where each has much to wait for, by the same rules as above.
pub(crate) fn askers(folder: &Path) -> usize {
    let kind = File::open(folder).map_or(0, |folder| kind_of_disk(&folder));
    // They only wait for the disk, so there can be more than for asking alone.
    if matches!(kind, EXT4 | BTRFS) {
        ASKERS * 4
    } else {
        1
    }
}

const EXT4: u32 = 0xef53;
const BTRFS: u32 = 0x9123_683e;

/// Whether `a` and `A` are the same file there.
pub(crate) fn mixes_cases(folder: &File) -> bool {
    matches!(kind_of_disk(folder), EXFAT | FAT)
}

struct Names(Dir);

impl Names {
    fn batch(&mut self, control: &Control) -> Result<Vec<(OsString, FileType)>, Fault> {
        control.check()?;
        let mut batch = Vec::with_capacity(BATCH);
        while batch.len() < BATCH {
            let Some(entry) = self.0.read() else { break };
            let entry = entry.map_err(io::Error::from)?;
            let name = OsString::from_vec(entry.file_name().to_bytes().to_vec());
            if name != "." && name != ".." && !parts::is_part(&name) {
                batch.push((name, entry.file_type()));
            }
        }
        Ok(batch)
    }
}

/// Size and time of each. What is gone by now is left out.
pub(crate) fn ask(folder: &File, names: Vec<(OsString, FileType)>) -> Vec<Entry> {
    let wanted = StatxFlags::TYPE | StatxFlags::SIZE | StatxFlags::MTIME;
    let one = |(name, listed): (OsString, FileType)| {
        // Not waiting for a network, and not waking disks that are only linked here.
        let quick = AtFlags::STATX_DONT_SYNC | AtFlags::NO_AUTOMOUNT;
        let stat = match statx(folder, &name, quick | AtFlags::SYMLINK_NOFOLLOW, wanted) {
            Err(rustix::io::Errno::NOENT) => return None,
            stat => stat.ok(),
        };
        let kind = stat.map_or(listed, |stat| FileType::from_raw_mode(stat.stx_mode.into()));
        let kind = match kind {
            FileType::RegularFile => Kind::File,
            FileType::Directory => Kind::Folder,
            FileType::Symlink => match statx(folder, &name, quick, StatxFlags::TYPE) {
                Ok(to) if FileType::from_raw_mode(to.stx_mode.into()) == FileType::Directory => {
                    Kind::FolderLink
                }
                Ok(_) => Kind::FileLink,
                Err(_) => Kind::BrokenLink,
            },
            _ => Kind::Other,
        };
        Some(Entry {
            hidden: name.as_bytes().starts_with(b"."),
            name: name.into_boxed_os_str(),
            kind,
            size: stat
                .filter(|_| kind == Kind::File)
                .map_or(0, |stat| stat.stx_size),
            modified: stat.map_or(0, |stat| stat.stx_mtime.tv_sec),
        })
    };
    names.into_iter().filter_map(one).collect()
}

/// The order to show them in, as people count, so 2 comes before 10.
pub fn sort(entries: &[Entry], order: Order) -> Vec<u32> {
    // Comparing plain bytes is much faster than working out each name again and again.
    let keys: Vec<Box<[u8]>> = {
        let threads = thread::available_parallelism()
            .map_or(1, usize::from)
            .min(8);
        let share = entries.len().div_ceil(threads).max(2048);
        thread::scope(|scope| {
            let shares: Vec<_> = entries
                .chunks(share)
                .map(|share| {
                    scope.spawn(|| {
                        share
                            .iter()
                            .map(|entry| key(&entry.name))
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            shares
                .into_iter()
                .flat_map(|share| share.join().expect("making keys doesn't panic"))
                .collect()
        })
    };
    let endings: Vec<_> = match order.by {
        By::Kind => entries.iter().map(ending).collect(),
        _ => Vec::new(),
    };
    let by_name = |a: usize, b: usize| {
        keys[a]
            .cmp(&keys[b])
            .then_with(|| entries[a].name.cmp(&entries[b].name))
    };
    let mut sorted: Vec<u32> = (0..entries.len() as u32).collect();
    sorted.sort_unstable_by(|&a, &b| {
        let (a, b) = (a as usize, b as usize);
        let (one, other) = (&entries[a], &entries[b]);
        let folders = match order.folders_first {
            true => other.kind.is_folder().cmp(&one.kind.is_folder()),
            false => Ordering::Equal,
        };
        let turned = |found: Ordering| if order.down { found.reverse() } else { found };
        folders.then_with(|| match order.by {
            By::Name => turned(by_name(a, b)),
            By::Size => turned(one.size.cmp(&other.size)).then_with(|| by_name(a, b)),
            By::Modified => turned(one.modified.cmp(&other.modified)).then_with(|| by_name(a, b)),
            By::Kind => turned(endings[a].cmp(&endings[b])).then_with(|| by_name(a, b)),
        })
    });
    sorted
}

fn ending(entry: &Entry) -> Option<Vec<u8>> {
    let ending = Path::new(&*entry.name).extension()?;
    Some(ending.as_bytes().to_ascii_lowercase())
}

/// Sorts as people do: upper and lower case the same, `é` next to `e`, and numbers by their size.
fn key(name: &OsStr) -> Box<[u8]> {
    let text = name.to_string_lossy();
    let mut key = Vec::with_capacity(text.len() + 4);
    let mut letters = Letters::new(&text).peekable();
    while let Some(letter) = letters.next() {
        if !letter.is_ascii_digit() {
            key.extend_from_slice(letter.encode_utf8(&mut [0; 4]).as_bytes());
            continue;
        }
        // How many digits it has, then the digits: a longer number is a bigger one.
        let mut digits = vec![letter as u8];
        while let Some(next) = letters.next_if(char::is_ascii_digit) {
            digits.push(next as u8);
        }
        let zeros = digits.iter().take_while(|&&digit| digit == b'0').count();
        let number = &digits[zeros.min(digits.len() - 1)..];
        key.push(b'0');
        key.push(number.len().min(255) as u8);
        key.extend_from_slice(number);
    }
    key.into_boxed_slice()
}

/// Lower case, without accents.
enum Letters<'a> {
    /// Nearly all names.
    Plain(std::str::Bytes<'a>),
    Any(Box<dyn Iterator<Item = char> + 'a>),
}

impl<'a> Letters<'a> {
    fn new(text: &'a str) -> Self {
        if text.is_ascii() {
            return Letters::Plain(text.bytes());
        }
        Letters::Any(Box::new(
            text.nfd()
                .filter(|&letter| !unicode_normalization::char::is_combining_mark(letter))
                .flat_map(char::to_lowercase),
        ))
    }
}

impl Iterator for Letters<'_> {
    type Item = char;
    fn next(&mut self) -> Option<char> {
        match self {
            Letters::Plain(bytes) => bytes.next().map(|byte| byte.to_ascii_lowercase() as char),
            Letters::Any(letters) => letters.next(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, kind: Kind, size: u64) -> Entry {
        Entry {
            name: OsString::from(name).into_boxed_os_str(),
            kind,
            size,
            modified: size as i64,
            hidden: false,
        }
    }

    fn sorted(entries: &[Entry], by: By, down: bool) -> Vec<&str> {
        let folders_first = true;
        in_order(
            entries,
            Order {
                by,
                down,
                folders_first,
            },
        )
    }

    fn in_order(entries: &[Entry], order: Order) -> Vec<&str> {
        sort(entries, order)
            .into_iter()
            .map(|at| entries[at as usize].name.to_str().unwrap())
            .collect()
    }

    #[test]
    fn names_sort_as_people_do() {
        let names = [
            "photo 10.jpg",
            "Photo 2.jpg",
            "photo 02b.jpg",
            "zebra",
            "Émile",
            "emil",
            "éclair",
            "Eva",
            "photo.jpg",
            "Žofie",
            "čaj",
            "cukr",
        ];
        let entries = names.map(|name| entry(name, Kind::File, 0));
        assert_eq!(
            sorted(&entries, By::Name, false),
            [
                "čaj",
                "cukr",
                "éclair",
                "emil",
                "Émile",
                "Eva",
                "photo 2.jpg",
                "photo 02b.jpg",
                "photo 10.jpg",
                "photo.jpg",
                "zebra",
                "Žofie",
            ]
            .map(|name| if name == "photo 2.jpg" {
                "Photo 2.jpg"
            } else {
                name
            })
        );
    }

    #[test]
    fn folders_among_the_files() {
        let entries = [
            entry("b.txt", Kind::File, 5),
            entry("Music", Kind::Folder, 0),
            entry("a.zip", Kind::File, 9),
            entry("zoo.txt", Kind::File, 1),
        ];
        let order = |by, down| Order {
            by,
            down,
            folders_first: false,
        };
        let names = in_order(&entries, order(By::Name, false));
        assert_eq!(names, ["a.zip", "b.txt", "Music", "zoo.txt"]);
        let names = in_order(&entries, order(By::Name, true));
        assert_eq!(names, ["zoo.txt", "Music", "b.txt", "a.zip"]);
    }

    #[test]
    fn folders_stay_first_both_ways() {
        let entries = [
            entry("b.txt", Kind::File, 5),
            entry("a.zip", Kind::File, 9),
            entry("Music", Kind::Folder, 0),
            entry("Old", Kind::FolderLink, 0),
            entry("c.txt", Kind::File, 5),
        ];
        let by = |by, down| sorted(&entries, by, down);
        assert_eq!(
            by(By::Name, false),
            ["Music", "Old", "a.zip", "b.txt", "c.txt"]
        );
        assert_eq!(
            by(By::Name, true),
            ["Old", "Music", "c.txt", "b.txt", "a.zip"]
        );
        assert_eq!(
            by(By::Size, true),
            ["Music", "Old", "a.zip", "b.txt", "c.txt"]
        );
        assert_eq!(
            by(By::Size, false),
            ["Music", "Old", "b.txt", "c.txt", "a.zip"]
        );
        assert_eq!(
            by(By::Kind, false),
            ["Music", "Old", "b.txt", "c.txt", "a.zip"]
        );
    }

    #[test]
    fn a_name_of_many_digits() {
        let long = "9".repeat(250);
        let entries = [entry(&long, Kind::File, 0), entry("10", Kind::File, 0)];
        assert_eq!(sorted(&entries, By::Name, false), ["10", long.as_str()]);
    }
}
