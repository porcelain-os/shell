//! What UDisks2 knows about the disks, in our words.

use std::collections::HashMap;
use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::path::PathBuf;

use dbus::Path;
use dbus::arg::{PropMap, RefArg, prop_cast};

pub type Objects = HashMap<Path<'static>, HashMap<String, PropMap>>;

pub const BLOCK: &str = "org.freedesktop.UDisks2.Block";
pub const TABLE: &str = "org.freedesktop.UDisks2.PartitionTable";
pub const PARTITION: &str = "org.freedesktop.UDisks2.Partition";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum State {
    /// Its files are here.
    Open(PathBuf),
    /// It has files, but isn't open.
    #[default]
    Closed,
    /// A password is needed.
    Locked,
    /// Empty, or nothing that is known here.
    Unknown,
}

/// A part of a disk with files on it, or a disk without parts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Volume {
    pub object: Path<'static>,
    /// `/` if UDisks2 knows of none.
    pub drive: Path<'static>,
    /// Like "/dev/sda1".
    pub device: String,
    /// Another one after it was formatted.
    pub id: String,
    /// What people called it, or empty.
    pub label: String,
    /// Like "vfat".
    pub kind: String,
    /// Which one of these: "FAT32". For most it is only a number.
    pub version: String,
    pub size: u64,
    pub read_only: bool,
    /// It may open without anyone asking. Not so for ext4: a rigged one could attack the system,
    /// so its makers want someone to ask for it.
    pub by_itself: bool,
    pub state: State,
}

impl Volume {
    /// Whether they are on the same stick.
    pub fn is_with(&self, other: &Self) -> bool {
        self.object == other.object || (self.drive == other.drive && &*self.drive != "/")
    }

    /// Linux only reads from it, though it could be written to: it broke off once, and nobody
    /// repaired it.
    pub fn needs_repair(&self) -> bool {
        let State::Open(at) = &self.state else {
            return false;
        };
        let mounts = std::fs::read("/proc/self/mountinfo").unwrap_or_default();
        !self.read_only && only_reads(&mounts, at)
    }

    /// Whether it is still in.
    pub fn is_in(&self) -> bool {
        std::path::Path::new(&self.device).exists()
    }
}

/// Whether what is mounted there can only be read.
fn only_reads(mounts: &[u8], at: &std::path::Path) -> bool {
    // Spaces and the like are written there as `\040`.
    let escaped = |path: &std::path::Path| -> Vec<u8> {
        let bytes = path.as_os_str().as_bytes().iter();
        let escape = |&byte: &u8| match byte {
            b' ' | b'\t' | b'\n' | b'\\' => format!("\\{byte:03o}").into_bytes(),
            _ => vec![byte],
        };
        bytes.flat_map(escape).collect()
    };
    let at = escaped(at);
    let lines = mounts.split(|&byte| byte == b'\n');
    // The last one is on top.
    let mut lines = lines.filter(|line| line.split(|&byte| byte == b' ').nth(4) == Some(&at[..]));
    lines.next_back().is_some_and(|line| {
        // For this place, and at the end for the disk itself.
        let mut words = line.split(|&byte| byte == b' ');
        let reads = |options: &[u8]| options.split(|&byte| byte == b',').any(|one| one == b"ro");
        words.nth(5).is_some_and(reads) || words.next_back().is_some_and(reads)
    })
}

pub fn is(map: &PropMap, name: &str) -> bool {
    prop_cast::<bool>(map, name).copied().unwrap_or_default()
}

pub fn text(map: &PropMap, name: &str) -> String {
    prop_cast::<String>(map, name).cloned().unwrap_or_default()
}

pub fn path(map: &PropMap, name: &str) -> Path<'static> {
    prop_cast::<Path>(map, name)
        .cloned()
        .unwrap_or_else(|| "/".into())
}

/// Paths come as bytes with a zero at the end.
fn bytes(value: &dyn RefArg) -> Vec<u8> {
    let bytes = value.as_iter().into_iter().flatten();
    let bytes = bytes.filter_map(|byte| u8::try_from(byte.as_u64()?).ok());
    bytes.take_while(|&byte| byte != 0).collect()
}

/// Like "/dev/sda1".
pub fn device(block: &PropMap) -> String {
    let device = block.get("PreferredDevice").map(|device| bytes(&device.0));
    String::from_utf8_lossy(&device.unwrap_or_default()).into_owned()
}

pub fn read(objects: &Objects) -> Vec<Volume> {
    let mut all: Vec<_> = objects
        .iter()
        .filter_map(|(object, interfaces)| volume(objects, object, interfaces))
        .collect();
    all.sort_by(|a, b| a.device.cmp(&b.device));
    all
}

fn volume(
    objects: &Objects,
    object: &Path<'static>,
    interfaces: &HashMap<String, PropMap>,
) -> Option<Volume> {
    let block = interfaces.get(BLOCK)?;
    let size = prop_cast::<u64>(block, "Size").copied().unwrap_or_default();
    // UDisks2 calls the disks in the computer the system's. Without a size it is a reader without
    // a card.
    if size == 0 || is(block, "HintIgnore") || is(block, "HintSystem") {
        return None;
    }
    let block_in = |other: &HashMap<String, PropMap>, name: &str| {
        let other = other.get(BLOCK).map(|other| path(other, name));
        other.as_ref() == Some(object)
    };
    let part_of_it = |other: &HashMap<String, PropMap>| {
        let part = other.get(PARTITION);
        part.is_some_and(|part| path(part, "Table") == *object)
    };
    let volume = about(object, interfaces)?;
    let hides = match volume.state {
        State::Open(_) | State::Closed => false,
        // Someone unlocked it: what is inside is a volume of its own.
        State::Locked => objects
            .values()
            .any(|other| block_in(other, "CryptoBackingDevice")),
        // The disk around the parts, which are volumes, if there are any.
        State::Unknown if interfaces.contains_key(TABLE) => objects.values().any(part_of_it),
        // One that only holds others.
        State::Unknown => interfaces
            .get(PARTITION)
            .is_some_and(|part| is(part, "IsContainer")),
    };
    (!hides).then_some(volume)
}

/// All about one, whatever it is.
pub fn about(object: &Path<'static>, interfaces: &HashMap<String, PropMap>) -> Option<Volume> {
    let block = interfaces.get(BLOCK)?;
    let mounts = interfaces.get(super::FILESYSTEM).map(|filesystem| {
        let mounts = filesystem.get("MountPoints");
        let mounts = mounts.and_then(|mounts| mounts.0.as_iter());
        let first = mounts.and_then(|mut mounts| mounts.next().map(|first| bytes(&first)));
        first.map(|first| PathBuf::from(OsString::from_vec(first)))
    });
    let state = match (mounts, text(block, "IdUsage").as_str()) {
        (Some(Some(at)), _) => State::Open(at),
        (Some(None), _) => State::Closed,
        (None, "crypto") => State::Locked,
        (None, _) => State::Unknown,
    };
    Some(Volume {
        object: object.clone(),
        drive: path(block, "Drive"),
        device: device(block),
        id: text(block, "IdUUID"),
        label: text(block, "IdLabel"),
        kind: text(block, "IdType"),
        version: text(block, "IdVersion"),
        size: prop_cast::<u64>(block, "Size").copied().unwrap_or_default(),
        read_only: is(block, "ReadOnly"),
        by_itself: is(block, "HintAuto"),
        state,
    })
}

/// The thing in the hand: a stick, or a reader with a card in it.
#[derive(Debug, Default)]
pub struct Drive {
    can_power_off: bool,
    ejectable: bool,
    is_card: bool,
    /// The same for all slots of one reader.
    siblings: String,
    object: Path<'static>,
}

impl Drive {
    pub fn read(objects: &Objects, object: &Path<'static>) -> Option<Self> {
        let drive = objects.get(object)?.get(super::DRIVE)?;
        let media = text(drive, "Media");
        Some(Self {
            can_power_off: is(drive, "CanPowerOff"),
            ejectable: is(drive, "Ejectable"),
            is_card: media.starts_with("flash") || text(drive, "ConnectionBus") == "sdio",
            siblings: text(drive, "SiblingId"),
            object: object.clone(),
        })
    }

    /// What to ask for once nothing on it is open. Nobody can tell a stick from a reader with a card
    /// in it: UDisks2 only knows a few readers by name. Without power a reader wouldn't see the next
    /// card, so only disks that are one piece, like hard disks, are turned off.
    pub fn lets_go_with(&self, objects: &Objects) -> Option<&'static str> {
        let shared = !self.siblings.is_empty()
            && objects.iter().any(|(object, interfaces)| {
                let drive = interfaces.get(super::DRIVE);
                *object != self.object
                    && drive.is_some_and(|drive| text(drive, "SiblingId") == self.siblings)
            });
        if self.ejectable {
            return Some("Eject");
        }
        (self.can_power_off && !self.is_card && !shared).then_some("PowerOff")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_can_only_be_read() {
        let mounts =
            b"30 1 8:1 / /run/media/u/My\\040Stick ro,nosuid shared:1 - ntfs3 /dev/b rw,uid=1\n\
            31 1 8:2 / /run/media/u/ERO rw,nosuid shared:2 - vfat /dev/c rw,errors=remount-ro\n\
            32 1 8:3 / /run/media/u/HURT rw,nosuid - vfat /dev/d ro,uid=1\n";
        let only = |path: &str| only_reads(mounts, std::path::Path::new(path));
        assert!(only("/run/media/u/My Stick"));
        assert!(!only("/run/media/u/ERO"));
        assert!(only("/run/media/u/HURT"));
        assert!(!only("/run/media/u/Other"));
    }

    #[test]
    fn how_it_is_let_go() {
        type Word = (&'static str, Box<dyn RefArg>);
        let drive = |words: Vec<Word>| {
            let words = words.into_iter();
            let words: PropMap = words
                .map(|(name, value)| (name.to_owned(), dbus::arg::Variant(value)))
                .collect();
            HashMap::from([(crate::DRIVE.to_owned(), words)])
        };
        let yes = || Box::new(true) as Box<dyn RefArg>;
        let text = |text: &str| Box::new(text.to_owned()) as Box<dyn RefArg>;
        let one = || text("/usb1/1-1");
        let objects = Objects::from([
            // A stick, or a reader that UDisks2 doesn't know: they look the same.
            (
                "/stick".into(),
                drive(vec![
                    ("Ejectable", yes()),
                    ("CanPowerOff", yes()),
                    ("SiblingId", text("/usb1/1-2")),
                ]),
            ),
            (
                "/hard".into(),
                drive(vec![
                    ("CanPowerOff", yes()),
                    ("SiblingId", text("/usb1/1-3")),
                ]),
            ),
            // Two disks in one box.
            (
                "/box1".into(),
                drive(vec![("CanPowerOff", yes()), ("SiblingId", one())]),
            ),
            (
                "/box2".into(),
                drive(vec![("CanPowerOff", yes()), ("SiblingId", one())]),
            ),
            // In the slot of a laptop.
            (
                "/slot".into(),
                drive(vec![
                    ("CanPowerOff", yes()),
                    ("ConnectionBus", text("sdio")),
                ]),
            ),
        ]);
        let how = |object: &'static str| {
            let drive = Drive::read(&objects, &object.into()).unwrap();
            drive.lets_go_with(&objects)
        };
        assert_eq!(how("/stick"), Some("Eject"));
        assert_eq!(how("/hard"), Some("PowerOff"));
        assert_eq!(how("/box1"), None);
        assert_eq!(how("/slot"), None);
        assert!(Drive::read(&objects, &"/".into()).is_none());
    }
}
