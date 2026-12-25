//! A whole disk with its partitions, as it is right now, and whether it may be changed.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::path::{Path, PathBuf};

use dbus::arg::{PropMap, prop_cast};

use crate::change;
use crate::volumes::{self, BLOCK, Objects, PARTITION, State, TABLE, Volume};

/// Partitions start and end at whole ones of these, as every tool does it.
pub const STEP: u64 = 1 << 20;
/// Less room than this isn't worth a partition.
const LEAST_ROOM: u64 = 16 * STEP;

/// Who may change it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Hold {
    /// It is the user's to change.
    Free,
    /// The running system is on it. Whatever isn't known counts as this.
    #[default]
    System,
    /// It is built in.
    BuiltIn,
    /// It has a switch that keeps it from being changed.
    ReadOnly,
}

/// How the partitions are written down.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Table {
    #[default]
    None,
    Dos,
    Gpt,
    Other,
}

/// What a partition is there for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Role {
    /// Files.
    #[default]
    Files,
    /// The computer starts from it.
    Efi,
    /// More of what a computer starts from.
    Boot,
    /// The start of a computer without EFI.
    BiosBoot,
    /// Windows keeps it for itself.
    Reserved,
    /// To repair Windows, or to bring it back.
    Recovery,
}

impl Role {
    /// By the types that the makers of the systems gave them.
    fn of(kind: &str) -> Self {
        match kind {
            "c12a7328-f81f-11d2-ba4b-00a0c93ec93b" | "0xef" => Self::Efi,
            "bc13c2ff-59e6-4262-a352-b275fd6f7172" => Self::Boot,
            "21686148-6449-6e6f-744e-656564454649" => Self::BiosBoot,
            "e3c9e316-0b5c-4db8-817d-f92df00215ae" => Self::Reserved,
            "de94bba4-06d1-4d40-a16a-bfd50179d6ac" | "0x27" => Self::Recovery,
            _ => Self::Files,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Part {
    pub volume: Volume,
    pub offset: u64,
    /// Of the partition. What is on it can be smaller.
    pub size: u64,
    /// How much of it is full, while it is open.
    pub used: Option<u64>,
    pub role: Role,
    /// The running system uses it.
    pub system: bool,
    /// The running system itself is on it, and not only something that it uses.
    pub root: bool,
}

/// How much is on what is open there.
fn used(volume: &Volume) -> Option<u64> {
    let State::Open(at) = &volume.state else {
        return None;
    };
    let about = rustix::fs::statvfs(at).ok()?;
    Some((about.f_blocks.saturating_sub(about.f_bfree)) * about.f_frsize)
}

/// Room without a partition.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Room {
    pub offset: u64,
    pub size: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Disk {
    pub object: dbus::Path<'static>,
    /// `/` if UDisks2 knows of none.
    pub drive: dbus::Path<'static>,
    /// Like "/dev/sda".
    pub device: String,
    pub maker: String,
    pub model: String,
    pub serial: String,
    /// How it is connected, like "usb". Empty for most that are built in.
    pub bus: String,
    /// Linux counts everything that is plugged in: the same disk gets another number when it
    /// comes again.
    pub turn: u64,
    pub size: u64,
    pub table: Table,
    /// In their order on the disk. One without a table is one part, if anything is on it.
    pub parts: Vec<Part>,
    /// It is in the computer, and wasn't plugged in.
    pub built_in: bool,
    /// Something is being done with it right now, by anyone.
    pub busy: bool,
    /// Parts in here that aren't shown, like the frame around the fifth and later ones.
    pub hidden: bool,
    pub hold: Hold,
}

impl Disk {
    /// Whether it is the very same disk with the same things on it. Being open or closed isn't a
    /// difference.
    pub fn is_same(&self, other: &Self) -> bool {
        let part = |part: &Part| {
            let volume = &part.volume;
            (
                volume.object.clone(),
                volume.id.clone(),
                volume.kind.clone(),
                volume.label.clone(),
                part.offset,
                part.size,
            )
        };
        self.is_still(other)
            && self.table == other.table
            && self.hidden == other.hidden
            && self.parts.len() == other.parts.len()
            && self.parts.iter().map(part).eq(other.parts.iter().map(part))
    }

    /// Whether it is the very same disk, whatever is on it.
    pub fn is_still(&self, other: &Self) -> bool {
        self.object == other.object
            && self.turn == other.turn
            && self.serial == other.serial
            && self.size == other.size
    }

    pub fn has(&self, volume: &Volume) -> bool {
        self.object == volume.object || self.part(&volume.object).is_some()
    }

    pub fn part(&self, object: &dbus::Path) -> Option<&Part> {
        self.parts.iter().find(|part| part.volume.object == *object)
    }

    /// Where partitions fit, in their order on the disk.
    pub fn rooms(&self) -> Vec<Room> {
        // The start and the end belong to the table.
        let end = self.size.saturating_sub(STEP) / STEP * STEP;
        let mut rooms = Vec::new();
        let mut from = STEP;
        let ends = self
            .parts
            .iter()
            .map(|part| (part.offset, part.offset + part.size));
        for (start, stop) in ends.chain([(end, end)]) {
            let start = start / STEP * STEP;
            if start >= from + LEAST_ROOM {
                rooms.push(Room {
                    offset: from,
                    size: start - from,
                });
            }
            from = from.max(stop.div_ceil(STEP) * STEP);
        }
        rooms
    }

    /// The largest place for one more partition, if there can be one more.
    pub fn room(&self) -> Option<Room> {
        let more = match self.table {
            Table::Gpt => true,
            // Four are written down in it. More would need a partition around them.
            Table::Dos => self.parts.len() < 4 && !self.hidden,
            Table::None | Table::Other => false,
        };
        let rooms = self.rooms().into_iter().filter(|_| more);
        rooms.max_by_key(|room| room.size)
    }

    /// How large this one can get: up to what comes next.
    pub fn most(&self, part: &Part) -> u64 {
        let end = part.offset + part.size;
        let rooms = self.rooms();
        let behind = rooms
            .iter()
            .find(|room| room.offset >= end && room.offset - end < STEP);
        behind.map_or(part.size, |room| room.offset + room.size - part.offset)
    }
}

pub fn read(objects: &Objects, system: &System) -> Vec<Disk> {
    let mut all: Vec<_> = objects
        .iter()
        .filter_map(|(object, interfaces)| disk(objects, object, interfaces, system))
        .collect();
    all.sort_by(|a, b| a.device.cmp(&b.device));
    all
}

fn number(map: &PropMap, name: &str) -> u64 {
    prop_cast::<u64>(map, name).copied().unwrap_or_default()
}

fn disk(
    objects: &Objects,
    object: &dbus::Path<'static>,
    interfaces: &HashMap<String, PropMap>,
    system: &System,
) -> Option<Disk> {
    let block = interfaces.get(BLOCK)?;
    let size = number(block, "Size");
    // What is on top of others, like something unlocked, isn't a disk.
    let inner = interfaces.contains_key(PARTITION)
        || &*volumes::path(block, "CryptoBackingDevice") != "/"
        || &*volumes::path(block, "MDRaid") != "/";
    if size == 0 || inner || volumes::is(block, "HintIgnore") {
        return None;
    }
    let device = volumes::device(block);
    let name = Path::new(&device).file_name()?.to_owned();
    let drive = volumes::path(block, "Drive");
    let known = objects
        .get(&drive)
        .and_then(|drive| drive.get(crate::DRIVE));
    // Without a drive it is something made up, like the disks that hold parts of the system.
    if known.is_none() && volumes::is(block, "HintSystem") {
        return None;
    }
    let word = |name: &str| {
        known
            .map(|known| volumes::text(known, name))
            .unwrap_or_default()
    };
    let table = interfaces.get(TABLE);
    let mut parts = Vec::new();
    let mut hidden = false;
    let mut names = vec![name.clone()];
    if table.is_some() {
        for (inner, other) in objects {
            let Some(part) = other.get(PARTITION) else {
                continue;
            };
            if volumes::path(part, "Table") != *object {
                continue;
            }
            let Some(block) = other.get(BLOCK) else {
                continue;
            };
            let device = volumes::device(block);
            let name = Path::new(&device).file_name();
            names.extend(name.map(OsStr::to_owned));
            if volumes::is(part, "IsContainer") {
                hidden = true;
                continue;
            }
            let volume = volumes::about(inner, other)?;
            parts.push(Part {
                used: used(&volume),
                system: name.is_some_and(|name| system.is_on(name)),
                root: name.is_some_and(|name| system.is_root(name, 8)),
                volume,
                offset: number(part, "Offset"),
                size: number(part, "Size"),
                role: Role::of(&volumes::text(part, "Type")),
            });
        }
        parts.sort_by_key(|part| part.offset);
    } else {
        let whole = volumes::about(object, interfaces)?;
        if !whole.kind.is_empty() {
            let part = Part {
                used: used(&whole),
                system: system.is_on(&name),
                root: system.is_root(&name, 8),
                volume: whole,
                size,
                ..Part::default()
            };
            parts.push(part);
        }
    }
    let hold = if names.iter().any(|name| system.is_on(name)) {
        Hold::System
    } else if volumes::is(block, "HintSystem") {
        Hold::BuiltIn
    } else if volumes::is(block, "ReadOnly") {
        Hold::ReadOnly
    } else {
        Hold::Free
    };
    let busy = objects.values().filter_map(|other| other.get(change::JOB));
    let busy = busy.filter(|job| change::is_change(&volumes::text(job, "Operation")));
    Some(Disk {
        built_in: volumes::is(block, "HintSystem"),
        busy: { busy }.any(|job| change::is_about(job, object)),
        object: object.clone(),
        drive,
        turn: system.turn(&name),
        device,
        maker: word("Vendor"),
        model: word("Model"),
        serial: word("Serial"),
        bus: word("ConnectionBus"),
        size,
        table: match table.map(|table| volumes::text(table, "Type")).as_deref() {
            None => Table::None,
            Some("dos") => Table::Dos,
            Some("gpt") => Table::Gpt,
            Some(_) => Table::Other,
        },
        parts,
        hidden,
        hold,
    })
}

/// What the running system uses, straight from Linux. Not asked of UDisks2: it is what keeps the
/// system safe, so it doesn't rest on one source.
#[derive(Clone, Debug, Default)]
pub struct System {
    /// Where Linux tells about disks, "/sys/class/block".
    blocks: std::path::PathBuf,
    mounts: Vec<u8>,
    swaps: Vec<u8>,
}

impl System {
    pub fn read() -> std::io::Result<Self> {
        let swaps = match fs::read("/proc/swaps") {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            swaps => swaps?,
        };
        Ok(Self {
            blocks: "/sys/class/block".into(),
            mounts: fs::read("/proc/self/mountinfo")?,
            swaps,
        })
    }

    fn turn(&self, name: &OsStr) -> u64 {
        let turn = fs::read_to_string(self.blocks.join(name).join("diskseq"));
        turn.ok()
            .and_then(|turn| turn.trim().parse().ok())
            .unwrap_or_default()
    }

    /// Whether the system runs from it, or from something that lies on it: it is open anywhere
    /// but where sticks open, or memory is swapped to it.
    fn is_on(&self, name: &OsStr) -> bool {
        self.is_on_within(name, 8)
    }

    fn is_on_within(&self, name: &OsStr, depth: usize) -> bool {
        // One that can't be looked at: better not.
        let Some(names) = self.names(name) else {
            return true;
        };
        let for_sticks = [&b"/run/media/"[..], b"/media/"];
        let mounted = self
            .places(&names)
            .any(|at| !for_sticks.iter().any(|place| at.starts_with(place)));
        let swapped = self.swaps.split(|&byte| byte == b'\n').any(|line| {
            let mut words = line.split(|&byte| byte == b' ' || byte == b'\t');
            words.next().is_some_and(|word| names.contains(word))
        });
        if mounted || swapped {
            return true;
        }
        let Ok(holders) = fs::read_dir(self.blocks.join(name).join("holders")) else {
            return false;
        };
        let mut holders = holders.flatten().map(|one| one.file_name());
        holders.any(|one| depth == 0 || self.is_on_within(&one, depth - 1))
    }

    /// Whether the system itself is on it, or on something that lies on it. Where the system is an
    /// image, `/` is only put together from what is in `/sysroot`.
    fn is_root(&self, name: &OsStr, depth: usize) -> bool {
        let root = [&b"/"[..], b"/sysroot"];
        let names = self.names(name);
        if names.is_some_and(|names| self.places(&names).any(|at| root.contains(&at))) {
            return true;
        }
        let holders = fs::read_dir(self.blocks.join(name).join("holders"));
        let mut holders = holders.into_iter().flatten().flatten();
        depth > 0 && holders.any(|one| self.is_root(&one.file_name(), depth - 1))
    }

    /// Whether what is on it is open anywhere, or unlocked. One that can't be looked at is.
    pub fn is_open(&self, device: &str) -> bool {
        let name = Path::new(device).file_name().unwrap_or_default();
        let holders = fs::read_dir(self.blocks.join(name).join("holders"));
        let held = holders.is_ok_and(|mut holders| holders.next().is_some());
        let names = self.names(name);
        held || names.is_none_or(|names| self.places(&names).next().is_some())
    }

    fn names(&self, name: &OsStr) -> Option<Names> {
        let block = self.blocks.join(name);
        // Things like LVM have names of their own.
        let mapped = fs::read_to_string(block.join("dm/name")).unwrap_or_default();
        Some(Names {
            number: fs::read_to_string(block.join("dev")).ok()?.trim().into(),
            device: [b"/dev/", name.as_bytes()].concat(),
            mapped: format!("/dev/mapper/{}", mapped.trim()).into(),
        })
    }

    /// One place where it is open.
    pub fn place(&self, device: &str) -> Option<PathBuf> {
        let names = self.names(Path::new(device).file_name()?)?;
        let at = self.places(&names).next()?;
        Some(OsString::from_vec(unescaped(at)).into())
    }

    /// Where it is open.
    fn places<'a>(&'a self, names: &'a Names) -> impl Iterator<Item = &'a [u8]> {
        self.mounts.split(|&byte| byte == b'\n').filter_map(|line| {
            let words: Vec<_> = line.split(|&byte| byte == b' ').collect();
            let (dev, at) = (words.get(2)?, words.get(4)?);
            // btrfs has a number of its own there, but says what it is on.
            let end = words.iter().position(|word| *word == b"-");
            let source = end.and_then(|end| words.get(end + 2));
            let is_it = names.contains(dev) || source.is_some_and(|one| names.contains(one));
            is_it.then_some(*at)
        })
    }
}

/// Spaces and the like are written there as `\040`.
fn unescaped(word: &[u8]) -> Vec<u8> {
    let mut all = Vec::new();
    let mut left = word;
    while let [first, rest @ ..] = left {
        let number = rest.get(..3).filter(|_| *first == b'\\');
        let number = number.and_then(|number| std::str::from_utf8(number).ok());
        let byte = number.and_then(|number| u8::from_str_radix(number, 8).ok());
        all.push(byte.unwrap_or(*first));
        left = if byte.is_some() { &rest[3..] } else { rest };
    }
    all
}

/// All that Linux calls one disk.
struct Names {
    number: Vec<u8>,
    device: Vec<u8>,
    mapped: Vec<u8>,
}

impl Names {
    fn contains(&self, name: &[u8]) -> bool {
        [&self.number, &self.device, &self.mapped]
            .iter()
            .any(|one| *one == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_with_spaces() {
        let is = |word: &str, path: &str| assert_eq!(unescaped(word.as_bytes()), path.as_bytes());
        is(r"/run/media/u/My\040Stick", "/run/media/u/My Stick");
        is(r"/a\134b\04", r"/a\b\04");
        is("/plain", "/plain");
    }

    #[test]
    fn what_the_system_runs_from() {
        let dir = std::env::temp_dir().join(format!("disks-{}", std::process::id()));
        let make = |name: &str, number: &str, holder: Option<&str>| {
            let block = dir.join(name);
            fs::create_dir_all(block.join("holders")).unwrap();
            fs::write(block.join("dev"), format!("{number}\n")).unwrap();
            if let Some(holder) = holder {
                fs::write(block.join("holders").join(holder), "").unwrap();
            }
        };
        for (name, number, holder) in [
            ("sda1", "8:1", None),
            ("sdb1", "8:17", None),
            ("sdc1", "8:33", Some("dm-0")),
            ("dm-0", "253:0", None),
            ("sdd1", "8:49", None),
            ("sde1", "8:65", None),
            ("sdf1", "8:81", Some("dm-7")),
        ] {
            make(name, number, holder);
        }
        fs::create_dir_all(dir.join("dm-0/dm")).unwrap();
        fs::write(dir.join("dm-0/dm/name"), "luks-1\n").unwrap();
        let system = System {
            blocks: dir.clone(),
            mounts: b"30 1 8:1 / /boot rw - ext4 /dev/sda1 rw\n\
                31 1 8:17 / /run/media/u/A rw - vfat /dev/sdb1 rw\n\
                32 1 0:40 / /sysroot rw shared:1 - btrfs /dev/mapper/luks-1 rw\n\
                33 1 8:65 / /run/media/u/B rw - vfat /dev/sde1 rw\n\
                34 1 8:65 / /home rw - vfat /dev/sde1 rw\n"
                .to_vec(),
            swaps: b"Filename Type\n/dev/sdd1 partition 1 2\n".to_vec(),
        };
        let is_on = |name: &str| system.is_on(OsStr::new(name));
        assert!(is_on("sda1"), "open as part of the system");
        assert!(!is_on("sdb1"), "open as a stick");
        assert!(
            is_on("sdc1"),
            "with something unlocked on it that the system is on"
        );
        assert!(is_on("sdd1"), "swapped to");
        assert!(is_on("sde1"), "open at both");
        assert!(
            is_on("sdf1"),
            "with something on it that can't be looked at"
        );
        assert!(is_on("sdz1"), "unknown");
        // Of all these only the one with the system itself, not /boot or /home.
        let mut root = system.clone();
        let is_root = |system: &System| {
            let all = ["sda1", "sdb1", "sdc1", "sdd1", "sde1", "sdf1", "sdz1"];
            let mut all = all.into_iter();
            all.find(|name| system.is_root(OsStr::new(name), 8))
        };
        assert_eq!(is_root(&system), Some("sdc1"));
        root.mounts = b"30 1 8:49 / / rw - ext4 /dev/sdd1 rw\n".to_vec();
        assert_eq!(is_root(&root), Some("sdd1"));
        root.mounts = b"30 1 8:49 / /mnt/data rw - ext4 /dev/sdd1 rw\n".to_vec();
        assert_eq!(is_root(&root), None);
        let is_open = |device: &str| system.is_open(device);
        assert!(is_open("/dev/sdb1") && !is_open("/dev/sdd1") && is_open("/dev/dm-0"));
        assert!(is_open("/dev/sdc1"), "unlocked");
        assert!(is_open("/dev/sdz1"), "unknown");
        fs::remove_dir_all(dir).unwrap();
    }
}
