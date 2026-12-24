//! What is in a folder, fast also with 100,000 files in it.

use std::cmp::Ordering;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::path::Path;
use std::sync::mpsc;
use std::thread;

use rustix::fs::{AtFlags, Dir, FileType, OFlags, StatxFlags, statx};
use unicode_normalization::UnicodeNormalization as _;

use crate::{Control, Fault, parts};

/// Handed over at once. Small enough that the first ones are there right away.
const BATCH: usize = 512;
/// Asking about a file mostly waits for the disk, which answers several at a time.
const ASKERS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

#[derive(Clone, Debug)]
pub struct Entry {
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
    thread::scope(|scope| {
        let (to_ask, waiting) = mpsc::sync_channel::<Vec<(OsString, FileType)>>(ASKERS * 2);
        let (answer, answers) = mpsc::channel();
        let waiting = std::sync::Arc::new(std::sync::Mutex::new(waiting));
        for _ in 0..ASKERS {
            let (waiting, answer, folder) = (waiting.clone(), answer.clone(), &folder);
            scope.spawn(move || {
                loop {
                    let batch = waiting.lock().unwrap().recv();
                    let Ok(batch) = batch else { return };
                    if answer.send(ask(folder, batch)).is_err() {
                        return;
                    }
                }
            });
        }
        drop((answer, waiting));
        let reader = scope.spawn(move || {
            let mut batch = first;
            while !batch.is_empty() {
                if to_ask.send(batch).is_err() {
                    break;
                }
                batch = names.batch(control)?;
            }
            Ok(())
        });
        answers.into_iter().for_each(&mut got);
        reader.join().expect("the reader doesn't panic")
    })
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
fn ask(folder: &File, names: Vec<(OsString, FileType)>) -> Vec<Entry> {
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

/// The order to show them in: folders first, then as people count, so 2 comes before 10.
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
    let by_name = |a: usize, b: usize| {
        keys[a]
            .cmp(&keys[b])
            .then_with(|| entries[a].name.cmp(&entries[b].name))
    };
    let mut sorted: Vec<u32> = (0..entries.len() as u32).collect();
    sorted.sort_unstable_by(|&a, &b| {
        let (a, b) = (a as usize, b as usize);
        let (one, other) = (&entries[a], &entries[b]);
        let folders = other.kind.is_folder().cmp(&one.kind.is_folder());
        let turned = |found: Ordering| if order.down { found.reverse() } else { found };
        folders.then_with(|| match order.by {
            By::Name => turned(by_name(a, b)),
            By::Size => turned(one.size.cmp(&other.size)).then_with(|| by_name(a, b)),
            By::Modified => turned(one.modified.cmp(&other.modified)).then_with(|| by_name(a, b)),
            By::Kind => turned(ending(one).cmp(&ending(other))).then_with(|| by_name(a, b)),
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
        sort(entries, Order { by, down })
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
