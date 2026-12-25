//! Changing what is on a disk: formatting, and partitions. All of it is UDisks2's work. What this
//! adds is that nothing is lost that nobody asked for: it looks at everything that can go wrong
//! before anything is touched, and once more right before the first byte is written.

use std::fs::{self, File};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::thread;
use std::time::{Duration, Instant};

use dbus::arg::{PropMap, RefArg, Variant, prop_cast};
use rustix::fs::{FlockOperation, flock};
use rustix::io::Errno;

use crate::disk::{self, Disk, Hold, Part, STEP, System, Table};
use crate::volumes::{self, State, Volume};
use crate::{Disks, FILESYSTEM, FOREVER, Trouble, UDISKS, quiet};

const BLOCK: &str = volumes::BLOCK;
pub const JOB: &str = "org.freedesktop.UDisks2.Job";
const ENCRYPTED: &str = "org.freedesktop.UDisks2.Encrypted";

/// How long a disk that was pulled out may still be listed after its first error.
const GOES: Duration = Duration::from_secs(2); // not a design value

/// How often it looks how far something is.
const LOOK: Duration = Duration::from_millis(250); // not a design value
/// What was just changed shows up a moment later.
const SHOWS_UP: Duration = Duration::from_secs(10); // not a design value
/// UDisks2 hears of what is opened a moment after Linux.
const HEARS: Duration = Duration::from_secs(1); // not a design value

/// An MBR has no room for larger numbers.
pub const DOS_MOST: u64 = 2 << 40;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Format {
    /// Every computer from the last years can read it.
    #[default]
    ExFat,
    Fat32,
    Ntfs,
    Ext4,
    Btrfs,
    Xfs,
}

impl Format {
    pub const ALL: [Self; 6] = [
        Self::ExFat,
        Self::Fat32,
        Self::Ntfs,
        Self::Ext4,
        Self::Btrfs,
        Self::Xfs,
    ];
    /// With sectors of 512 bytes.
    pub const FAT32_MOST: u64 = 2 << 40;

    /// What UDisks2 calls it.
    pub fn kind(self) -> &'static str {
        match self {
            Self::ExFat => "exfat",
            Self::Fat32 => "vfat",
            Self::Ntfs => "ntfs",
            Self::Ext4 => "ext4",
            Self::Btrfs => "btrfs",
            Self::Xfs => "xfs",
        }
    }

    pub fn of(kind: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|one| one.kind() == kind)
    }

    /// Linux's own. They know whose a file is.
    fn has_owners(self) -> bool {
        matches!(self, Self::Ext4 | Self::Btrfs | Self::Xfs)
    }

    /// Windows only shows partitions that say they are for it.
    fn part_type(self, table: Table) -> &'static str {
        match (self, table) {
            (Self::ExFat | Self::Ntfs, Table::Dos) => "0x07",
            (Self::Fat32, Table::Dos) => "0x0c",
            (_, Table::Dos) => "0x83",
            (Self::ExFat | Self::Fat32 | Self::Ntfs, _) => "ebd0a0a2-b9e5-4433-87c0-68b6b72699c7",
            (_, _) => "0fc63daf-8483-4772-8e79-3d69d8477de4",
        }
    }

    /// The smallest it can be made.
    pub fn least(self) -> u64 {
        match self {
            Self::ExFat | Self::Ntfs | Self::Ext4 => 8 * STEP,
            // Any smaller has too few clusters to be FAT32.
            Self::Fat32 => 40 * STEP,
            Self::Btrfs => 128 * STEP,
            Self::Xfs => 300 * STEP,
        }
    }

    /// Whether it can be made that large.
    pub fn fits(self, size: u64) -> bool {
        size >= self.least() && (self != Self::Fat32 || size <= Self::FAT32_MOST)
    }
}

/// Why something can't be called that.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadName {
    /// More letters than this.
    Long(usize),
    /// Only plain letters and numbers, without accents.
    Plain,
    /// It has this in it.
    Has(char),
}

/// The name as it will be, if this format can have it. UDisks2 looks at names only after it wiped
/// what was there.
pub fn named(name: &str, kind: &str) -> Result<String, BadName> {
    let name = name.trim();
    let most = |most: usize, length: usize| {
        if length > most {
            Err(BadName::Long(most))
        } else {
            Ok(())
        }
    };
    if let Some(odd) = name.chars().find(|letter| letter.is_control()) {
        return Err(BadName::Has(odd));
    }
    let mut has = name.chars();
    match kind {
        "vfat" => {
            if let Some(odd) = has.find(|letter| "*?.,;:/\\|+=<>[]\"".contains(*letter)) {
                return Err(BadName::Has(odd));
            }
            if !name.is_ascii() {
                return Err(BadName::Plain);
            }
            most(11, name.len())?;
            return Ok(name.to_uppercase());
        }
        "exfat" => most(11, name.encode_utf16().count())?,
        "ntfs" => most(128, name.encode_utf16().count())?,
        "ext2" | "ext3" | "ext4" => most(16, name.len())?,
        "xfs" => {
            if has.any(|letter| letter == ' ') {
                return Err(BadName::Has(' '));
            }
            most(12, name.len())?;
        }
        _ => most(255, name.len())?,
    }
    Ok(name.to_owned())
}

/// How it will be.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct New {
    pub name: String,
    pub format: Format,
    /// Writes over everything, so that nothing old can be found again. Takes long.
    pub overwrite: bool,
}

/// Which partition, by its place in UDisks2.
pub type Which = dbus::Path<'static>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// All of the disk: this table, with one partition on it.
    FormatAll(New, Table),
    Format(Which, New),
    Create {
        offset: u64,
        size: u64,
        new: New,
    },
    Rename(Which, String),
    Resize(Which, u64),
    Delete(Which),
}

impl Change {
    /// For the log, where no names belong.
    fn what(&self) -> &'static str {
        match self {
            Self::FormatAll(..) => "formatting all",
            Self::Format(..) => "formatting",
            Self::Create { .. } => "creating",
            Self::Rename(..) => "renaming",
            Self::Resize(..) => "resizing",
            Self::Delete(_) => "deleting",
        }
    }
}

/// btrfs can't be made any smaller than that.
pub const SMALLEST: u64 = 256 * STEP;

/// How a partition can get another size.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sizes {
    pub smaller: bool,
    pub larger: bool,
}

/// What was tried with UDisks2 2.12. NTFS is left out: after that, Windows wants to check it before
/// it can be changed again.
pub fn sizes(kind: &str) -> Sizes {
    match kind {
        "btrfs" | "ext4" => Sizes {
            smaller: true,
            larger: true,
        },
        "xfs" => Sizes {
            smaller: false,
            larger: true,
        },
        _ => Sizes::default(),
    }
}

/// Whether its name can be changed.
pub fn renames(kind: &str) -> bool {
    ["exfat", "vfat", "btrfs", "ext4", "xfs", "ntfs"].contains(&kind)
}

/// What a change touches.
#[derive(Clone, Copy)]
enum Touches<'a> {
    All,
    One(&'a Which),
    /// Only where nothing is.
    Room,
}

impl Touches<'_> {
    fn touch(self, part: &Part) -> bool {
        match self {
            Self::All => true,
            Self::One(which) => part.volume.object == *which,
            Self::Room => false,
        }
    }
}

/// How far something is, and the way to stop it.
#[derive(Debug, Default)]
pub struct Watch {
    /// From 0 to 1, while it is known.
    far: Mutex<Option<f64>>,
    stop: AtomicBool,
    /// It can be stopped right now without leaving a mess behind.
    stops: AtomicBool,
}

impl Watch {
    pub fn far(&self) -> Option<f64> {
        *self.far.lock().unwrap()
    }

    /// Only while it writes over everything. Before and after that, stopping does nothing.
    pub fn can_stop(&self) -> bool {
        self.stops.load(Ordering::Relaxed)
    }

    pub fn set_can_stop(&self, can: bool) {
        self.stops.store(can, Ordering::Relaxed);
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    pub fn is_stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    fn check(&self) -> Result<(), Trouble> {
        if self.is_stopped() {
            Err(Trouble::Stopped)
        } else {
            Ok(())
        }
    }
}

fn with(mut options: PropMap, name: &str, value: impl RefArg + 'static) -> PropMap {
    options.insert(name.to_owned(), Variant(Box::new(value)));
    options
}

impl Disks {
    /// All disks with their partitions, also those in the computer.
    pub fn disks(&self) -> Result<Vec<Disk>, Trouble> {
        Ok(disk::read(&self.objects()?, &system()?))
    }

    /// Does it, if the disk is still exactly as `disk` says. On an error before the first step
    /// nothing was touched.
    pub fn change(&self, disk: &Disk, change: &Change, watch: &Watch) -> Result<(), Trouble> {
        // Nobody opens it meanwhile, and nobody else changes it.
        let ours = Lock::of(&disk.object).try_take();
        let result = ours.and_then(|_lock| self.change_it(disk, change, watch));
        let Err(trouble) = result else { return Ok(()) };
        log::warn!("{} on {}: {trouble}", change.what(), disk.device);
        if matches!(
            trouble,
            Trouble::Other(_) | Trouble::Broken | Trouble::Unknown
        ) {
            // A disk that was pulled out has many ways to say so, and the error can come a moment
            // before the system knows that it's gone.
            let start = Instant::now();
            loop {
                let here = self
                    .disks()
                    .is_ok_and(|all| all.iter().any(|one| one.is_still(disk)));
                if !here {
                    return Err(Trouble::Gone);
                }
                if start.elapsed() > GOES {
                    break;
                }
                thread::sleep(Duration::from_millis(50)); // not a design value
            }
        }
        Err(trouble)
    }

    /// The disk as it is now, if it is still the same and may be changed.
    fn still(&self, disk: &Disk) -> Result<Disk, Trouble> {
        let all = self.disks()?;
        let Some(now) = all.into_iter().find(|one| one.object == disk.object) else {
            return Err(Trouble::Gone);
        };
        if !now.is_still(disk) {
            // Another one is in its place.
            return Err(Trouble::Gone);
        }
        match now.hold {
            Hold::Free => {}
            Hold::ReadOnly => return Err(Trouble::ReadOnly),
            Hold::System | Hold::BuiltIn => return Err(Trouble::NotAllowed),
        }
        if !now.is_same(disk) {
            return Err(Trouble::Changed);
        }
        Ok(now)
    }

    fn change_it(&self, disk: &Disk, change: &Change, watch: &Watch) -> Result<(), Trouble> {
        let now = self.still(disk)?;
        possible(&now, change)?;
        match change {
            Change::FormatAll(new, table) => {
                let end = now.size.saturating_sub(2 * STEP);
                let word = if *table == Table::Gpt { "gpt" } else { "dos" };
                self.close_for(&now, Touches::All)?;
                self.format(
                    &now,
                    &now.object,
                    word,
                    erase(quiet(), new.overwrite),
                    watch,
                )?;
                self.ready_empty(&now)?;
                self.create(
                    &now,
                    *table,
                    STEP,
                    end,
                    &New {
                        overwrite: false,
                        ..new.clone()
                    },
                    watch,
                )
            }
            Change::Format(which, new) => {
                let part = part(&now, which)?;
                let options = self.how(new, erase(quiet(), new.overwrite))?;
                let options = with(options, "update-partition-type", true);
                self.close_for(&now, Touches::One(which))?;
                self.format(&now, which, new.format.kind(), options, watch)?;
                self.open_made(&now, part.offset);
                Ok(())
            }
            Change::Create { offset, size, new } => {
                self.ready(&now, Touches::Room)?;
                self.create(&now, now.table, *offset, *size, new, watch)
            }
            Change::Rename(which, name) => {
                let part = part(&now, which)?;
                let kind = part.volume.kind.as_str();
                let name = named(name, kind).map_err(Trouble::Name)?;
                let was_open = self.close_for(&now, Touches::One(which))?;
                let result = self.ask(which, FILESYSTEM, "SetLabel", (name, quiet()));
                self.open_again(which, was_open)?;
                result
            }
            Change::Resize(which, size) => self.resize(&now, part(&now, which)?, *size),
            Change::Delete(which) => {
                // UDisks2 would delete one that is open without a word.
                self.close_for(&now, Touches::One(which))?;
                self.ask::<_, ()>(which, volumes::PARTITION, "Delete", (quiet(),))?;
                self.settle(&now, |now| now.part(which).is_none())?;
                Ok(())
            }
        }
    }

    /// Closes what is about to be changed, and looks once more. Says whether something was open.
    /// It can open again in between, or UDisks2 still shows it as open for a moment.
    fn close_for(&self, disk: &Disk, touches: Touches) -> Result<bool, Trouble> {
        let mut was_open = false;
        let mut tries = 3;
        loop {
            for part in disk.parts.iter().filter(|part| touches.touch(part)) {
                was_open |= self.close(&part.volume)?;
            }
            tries -= 1;
            match self.ready(disk, touches) {
                Err(Trouble::InUse(_)) if tries > 0 => thread::sleep(LOOK),
                result => return result.map(|()| was_open),
            }
        }
    }

    /// Right before something is written: it is still the same disk, nothing on it is any
    /// different, and what is changed isn't open. UDisks2 doesn't look at all of that.
    fn ready(&self, disk: &Disk, touches: Touches) -> Result<(), Trouble> {
        let now = self.still(disk)?;
        // Linux itself knows it first.
        let system = system()?;
        let open = now.parts.iter().any(|part| {
            let touched = touches.touch(part);
            let volume = &part.volume;
            let shows = matches!(volume.state, State::Open(_));
            let is = system.is_open(&volume.device);
            if touched && (shows || is) {
                log::info!(
                    "{}: open for UDisks2: {shows}, for Linux: {is}",
                    volume.device
                );
            }
            touched && (shows || is)
        });
        if open {
            Err(Trouble::InUse(Vec::new()))
        } else {
            Ok(())
        }
    }

    /// The same between two steps, when what was on it is already gone. UDisks2 can still show it
    /// for a moment.
    fn ready_empty(&self, disk: &Disk) -> Result<(), Trouble> {
        let now = self.settle(disk, |now| now.parts.is_empty())?;
        if now.hold == Hold::Free {
            Ok(())
        } else {
            Err(Trouble::NotAllowed)
        }
    }

    /// Lets go of what is open on it, and says whether something was.
    fn close(&self, volume: &Volume) -> Result<bool, Trouble> {
        if volume.state == State::Locked {
            // What is inside, if someone unlocked it.
            let objects = self.objects()?;
            for (object, interfaces) in &objects {
                let Some(block) = interfaces.get(BLOCK) else {
                    continue;
                };
                if volumes::path(block, "CryptoBackingDevice") != volume.object {
                    continue;
                }
                if let Some(inside) = volumes::about(object, interfaces) {
                    self.close(&inside)?;
                }
                self.ask::<_, ()>(&volume.object, ENCRYPTED, "Lock", (quiet(),))?;
            }
            return Ok(false);
        }
        let mut was_open = false;
        let start = Instant::now();
        // It can be open at more than one place.
        loop {
            let objects = self.objects()?;
            let now = objects
                .get(&volume.object)
                .and_then(|interfaces| volumes::about(&volume.object, interfaces));
            let now = now.ok_or(Trouble::Gone)?;
            if let State::Open(at) = &now.state {
                was_open = true;
                self.unmount(volume, at)?;
            } else if !system()?.is_open(&volume.device) {
                return Ok(was_open);
            } else if start.elapsed() < HEARS {
                thread::sleep(Duration::from_millis(20)); // not a design value
            } else {
                // It didn't hear of it, but closes it all the same when it is asked.
                log::info!("{} is open, and UDisks2 doesn't show it", volume.device);
                let at = system()?.place(&volume.device);
                self.unmount(volume, &at.unwrap_or_else(|| volume.device.clone().into()))?;
                thread::sleep(LOOK);
            }
            if start.elapsed() > SHOWS_UP {
                log::info!("{} doesn't close", volume.device);
                return Err(Trouble::InUse(Vec::new()));
            }
        }
    }

    fn open_again(&self, which: &Which, was_open: bool) -> Result<(), Trouble> {
        if was_open {
            let objects = self.objects()?;
            let volume = objects
                .get(which)
                .and_then(|interfaces| volumes::about(which, interfaces));
            if let Some(volume) = volume.filter(|volume| volume.state == State::Closed) {
                self.open(&volume)?;
            }
        }
        Ok(())
    }

    fn ask<A: dbus::arg::AppendAll, R: dbus::arg::ReadAll>(
        &self,
        object: &Which,
        interface: &str,
        method: &str,
        args: A,
    ) -> Result<R, Trouble> {
        let proxy = self.bus.with_proxy(UDISKS, object.clone(), FOREVER);
        Ok(proxy.method_call(interface, method, args)?)
    }

    fn how(&self, new: &New, options: PropMap) -> Result<PropMap, Trouble> {
        let name = named(&new.name, new.format.kind()).map_err(Trouble::Name)?;
        let options = with(options, "label", name);
        Ok(match new.format {
            // It belongs to who made it, and not to the system.
            format if format.has_owners() => with(options, "take-ownership", true),
            // On its own it makes small ones FAT16.
            Format::Fat32 => {
                let args = ["-F", "32"].map(str::to_owned);
                with(options, "mkfs-args", args.to_vec())
            }
            _ => options,
        })
    }

    fn format(
        &self,
        disk: &Disk,
        which: &Which,
        kind: &str,
        options: PropMap,
        watch: &Watch,
    ) -> Result<(), Trouble> {
        watch.check()?;
        let again = !options.contains_key("erase");
        let copy = |options: &PropMap| -> PropMap {
            let copies = options
                .iter()
                .map(|(name, value)| (name.clone(), Variant(value.0.box_clone())));
            copies.collect()
        };
        let first = self.watched(watch, which, || {
            self.ask(which, BLOCK, "Format", (kind, copy(&options)))
        });
        match first {
            // Linux keeps an old write error, and tells whoever asks next.
            Err(Trouble::Broken) if again => {
                let now = self.disks()?;
                if !now.iter().any(|one| one.is_still(disk)) {
                    return Err(Trouble::Gone);
                }
                self.ask(which, BLOCK, "Format", (kind, options))
            }
            result => result,
        }
    }

    fn create(
        &self,
        disk: &Disk,
        table: Table,
        offset: u64,
        size: u64,
        new: &New,
        watch: &Watch,
    ) -> Result<(), Trouble> {
        watch.check()?;
        let mut options = quiet();
        if table == Table::Dos {
            options = with(options, "partition-type", "primary".to_owned());
        }
        let kind = new.format;
        let args = (
            offset,
            size,
            kind.part_type(table),
            "",
            options,
            kind.kind(),
            self.how(new, erase(quiet(), new.overwrite))?,
        );
        let table = "org.freedesktop.UDisks2.PartitionTable";
        let made = self.watched(watch, &disk.object, || {
            let made: Result<(dbus::Path,), Trouble> =
                self.ask(&disk.object, table, "CreatePartitionAndFormat", args);
            made.map(|_| ())
        });
        let Err(Trouble::InUse(_)) = made else {
            return made.map(|()| self.open_made(disk, offset));
        };
        // What was in the same place long ago came to light again, and something opened it.
        let new_one = |now: &Disk| {
            let mut parts = now.parts.iter();
            let part = parts.find(|part| part.offset / STEP == offset / STEP);
            part.map(|part| part.volume.clone())
        };
        let now = self.settle(disk, |now| new_one(now).is_some())?;
        let Some(volume) = new_one(&now) else {
            return made;
        };
        self.close(&volume)?;
        let options = self.how(new, erase(quiet(), new.overwrite))?;
        let options = with(options, "update-partition-type", true);
        self.format(&now, &volume.object, new.format.kind(), options, watch)?;
        self.open_made(disk, offset);
        Ok(())
    }

    /// Opens what was just made there, if nothing else does. ext4 waits for someone to ask, as a
    /// rigged one could attack the system, but this one is ours. If it stays closed, it is made
    /// all the same.
    fn open_made(&self, disk: &Disk, offset: u64) {
        let new = |now: &Disk| {
            let mut parts = now.parts.iter();
            let part = parts.find(|part| part.offset / STEP == offset / STEP)?;
            (!part.volume.kind.is_empty()).then(|| part.volume.clone())
        };
        let now = self.settle(disk, |now| new(now).is_some());
        let opened = now.and_then(|now| match new(&now) {
            Some(new) if new.state == State::Closed && !new.by_itself => {
                self.open(&new).map(|_| ())
            }
            _ => Ok(()),
        });
        if let Err(trouble) = opened {
            log::warn!("{} stays closed: {trouble}", disk.device);
        }
    }

    /// First what is on it and then the partition, or the other way around: whenever it breaks
    /// off, the files have at least the room they need.
    fn resize(&self, disk: &Disk, part: &Part, size: u64) -> Result<(), Trouble> {
        let which = &part.volume.object;
        let size = size / STEP * STEP;
        // ext4 has to be closed to get smaller, the others have to be open.
        let closed = part.volume.kind == "ext4";
        let mut was_open = matches!(part.volume.state, State::Open(_));
        if closed {
            was_open = self.close_for(disk, Touches::One(which))?;
            let (fine,): (bool,) = self.ask(which, FILESYSTEM, "Check", (quiet(),))?;
            if !fine {
                self.open_again(which, was_open)?;
                return Err(Trouble::Damaged);
            }
            // Only this one writes down that it was looked at, and without that ext4 refuses to
            // get smaller. There is nothing to repair.
            let (fine,): (bool,) = self.ask(which, FILESYSTEM, "Repair", (quiet(),))?;
            if !fine {
                self.open_again(which, was_open)?;
                return Err(Trouble::Damaged);
            }
        } else {
            self.still(disk)?;
            if !was_open {
                self.open(&part.volume)?;
            }
        }
        let files = |size: u64| self.ask::<_, ()>(which, FILESYSTEM, "Resize", (size, quiet()));
        let frame =
            |size: u64| self.ask::<_, ()>(which, volumes::PARTITION, "Resize", (size, quiet()));
        let result = if size < part.size {
            files(size).and_then(|()| {
                stops_here("smaller");
                frame(size).inspect_err(|_| {
                    // As it was before.
                    if let Err(trouble) = files(0) {
                        log::warn!("{}: {trouble}", part.volume.device);
                    }
                })
            })
        } else {
            frame(size).and_then(|()| {
                stops_here("larger");
                files(0)
            })
        };
        if closed {
            self.open_again(which, was_open)?;
        } else if !was_open {
            self.close(&part.volume)?;
        }
        result
    }

    /// Runs it while another thread looks how far it is, and stops it if someone wants that.
    fn watched<T>(
        &self,
        watch: &Watch,
        which: &Which,
        run: impl FnOnce() -> Result<T, Trouble>,
    ) -> Result<T, Trouble> {
        let (done, is_done) = channel::<()>();
        thread::scope(|scope| {
            scope.spawn(move || {
                let Ok(disks) = Self::connect() else { return };
                while is_done.recv_timeout(LOOK) == Err(RecvTimeoutError::Timeout) {
                    disks.look(watch, which);
                }
                *watch.far.lock().unwrap() = None;
                watch.set_can_stop(false);
            });
            let result = run();
            drop(done);
            result
        })
    }

    /// The disk that this is on.
    pub(crate) fn disk_of(&self, volume: &Volume) -> Result<Which, Trouble> {
        let objects = self.objects()?;
        let part = objects
            .get(&volume.object)
            .and_then(|own| own.get(volumes::PARTITION));
        Ok(part.map_or(volume.object.clone(), |part| volumes::path(part, "Table")))
    }

    fn look(&self, watch: &Watch, which: &Which) {
        let Ok(objects) = self.objects() else { return };
        let mut erases = false;
        for (object, interfaces) in &objects {
            let Some(job) = interfaces.get(JOB) else {
                continue;
            };
            // What writes over everything is the only one that takes long, and the only one that
            // can be stopped with nothing half done: all was to go anyway.
            if !is_about(job, which) || volumes::text(job, "Operation") != "format-erase" {
                continue;
            }
            erases = true;
            let far = prop_cast::<f64>(job, "Progress").copied();
            let known = volumes::is(job, "ProgressValid");
            *watch.far.lock().unwrap() = far.filter(|_| known);
            if watch.is_stopped() {
                let _ = self.ask::<_, ()>(object, JOB, "Cancel", (quiet(),));
            }
        }
        if !erases {
            *watch.far.lock().unwrap() = None;
        }
        watch.set_can_stop(erases);
    }

    /// Waits until UDisks2 knows about what was changed.
    pub fn settle(&self, disk: &Disk, so: impl Fn(&Disk) -> bool) -> Result<Disk, Trouble> {
        let start = Instant::now();
        loop {
            let now = self.disks()?;
            let now = now.into_iter().find(|one| one.is_still(disk));
            match now {
                None => return Err(Trouble::Gone),
                Some(now) if so(&now) => return Ok(now),
                _ if start.elapsed() > SHOWS_UP => {
                    return Err(Trouble::Other("what was done doesn't show".into()));
                }
                _ => thread::sleep(Duration::from_millis(20)), // not a design value
            }
        }
    }
}

/// Whether UDisks2 is working on this disk or a partition on it.
pub fn is_about(job: &PropMap, disk: &str) -> bool {
    let about = prop_cast::<Vec<dbus::Path>>(job, "Objects");
    about.is_some_and(|about| about.iter().any(|one| is_on(one, disk)))
}

/// What the operations that change something start with.
pub fn is_change(operation: &str) -> bool {
    let changes = ["format-", "partition-", "filesystem-"];
    changes.iter().any(|one| operation.starts_with(one)) && !operation.ends_with("mount")
}

/// Whether it is this disk or a partition on it. "sda1" is on "sda", but "sdaa" isn't, and "loop10"
/// isn't on "loop1".
fn is_on(one: &str, disk: &str) -> bool {
    let Some(rest) = one.strip_prefix(disk) else {
        return false;
    };
    let numbered = disk.ends_with(|letter: char| letter.is_ascii_digit());
    let number = if numbered {
        rest.strip_prefix('p')
    } else {
        Some(rest)
    };
    rest.is_empty()
        || number.is_some_and(|number| {
            !number.is_empty() && number.bytes().all(|digit| digit.is_ascii_digit())
        })
}

fn erase(options: PropMap, overwrite: bool) -> PropMap {
    match overwrite {
        true => with(options, "erase", "zero".to_owned()),
        false => options,
    }
}

fn part<'a>(disk: &'a Disk, which: &Which) -> Result<&'a Part, Trouble> {
    disk.part(which).ok_or(Trouble::Gone)
}

fn system() -> Result<System, Trouble> {
    System::read().map_err(|err| Trouble::Other(err.to_string()))
}

/// Whoever has it is the only one of ours that changes or opens something on this disk. It ends
/// with the program.
pub struct Lock(PathBuf);

impl Lock {
    pub fn of(disk: &Which) -> Self {
        let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
        let dir = dir.unwrap_or_else(|| "/run".into()).join("porcelain-disks");
        Self(dir.join(disk.rsplit('/').next().unwrap_or_default()))
    }

    fn file(&self) -> Result<File, Trouble> {
        let made = self.0.parent().map_or(Ok(()), fs::create_dir_all);
        let file = made.and_then(|()| File::create(&self.0));
        file.map_err(|err| Trouble::Other(format!("{}: {err}", self.0.display())))
    }

    pub fn try_take(&self) -> Result<File, Trouble> {
        let file = self.file()?;
        // Whoever opens a new stick has it for a moment.
        let start = Instant::now();
        loop {
            match flock(&file, FlockOperation::NonBlockingLockExclusive) {
                Ok(()) => return Ok(file),
                Err(Errno::WOULDBLOCK) if start.elapsed() < SHOWS_UP => thread::sleep(LOOK),
                Err(Errno::WOULDBLOCK) => {
                    log::info!("another program of ours is at work on it");
                    return Err(Trouble::InUse(Vec::new()));
                }
                Err(err) => return Err(Trouble::Other(err.to_string())),
            }
        }
    }

    /// Waits for it.
    pub fn take(&self) -> Result<File, Trouble> {
        let file = self.file()?;
        let taken = flock(&file, FlockOperation::LockExclusive).map(|()| file);
        taken.map_err(|err| Trouble::Other(err.to_string()))
    }
}

/// Everything that can be told before anything is touched.
fn possible(disk: &Disk, change: &Change) -> Result<(), Trouble> {
    let new = |new: &New, size: u64| {
        named(&new.name, new.format.kind()).map_err(Trouble::Name)?;
        if new.format.fits(size) {
            Ok(())
        } else {
            Err(Trouble::Size)
        }
    };
    let real = |which: &Which| {
        let part = part(disk, which)?;
        // One that is the whole disk has no partition around it.
        if part.offset == 0 {
            Err(Trouble::NotAllowed)
        } else {
            Ok(part)
        }
    };
    match change {
        Change::FormatAll(how, table) => {
            let can = match table {
                Table::Gpt => true,
                Table::Dos => disk.size <= DOS_MOST,
                Table::None | Table::Other => false,
            };
            if !can {
                return Err(Trouble::Size);
            }
            new(how, disk.size.saturating_sub(2 * STEP))
        }
        Change::Format(which, how) => new(how, real(which)?.size),
        Change::Create {
            offset,
            size,
            new: how,
        } => {
            new(how, *size)?;
            let room = disk.room().ok_or(Trouble::Size)?;
            let inside = offset.is_multiple_of(STEP)
                && *offset >= room.offset
                && offset + size <= room.offset + room.size;
            if inside { Ok(()) } else { Err(Trouble::Size) }
        }
        Change::Rename(which, name) => {
            let kind = &part(disk, which)?.volume.kind;
            if !renames(kind) {
                return Err(Trouble::Unknown);
            }
            named(name, kind).map(|_| ()).map_err(Trouble::Name)
        }
        Change::Resize(which, size) => {
            let part = real(which)?;
            let can = sizes(&part.volume.kind);
            let fits = match *size {
                size if size < part.size => can.smaller && size >= SMALLEST,
                size => can.larger && size <= disk.most(part),
            };
            if fits { Ok(()) } else { Err(Trouble::Size) }
        }
        Change::Delete(which) => real(which).map(|_| ()),
    }
}

/// Between the two steps of another size. A test ends the program here, as a power cut would.
fn stops_here(step: &str) {
    if cfg!(debug_assertions) && std::env::var("DISKS_TEST_STOP").is_ok_and(|at| at == step) {
        std::process::abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disk::Room;

    fn stick(parts: &[(&str, u64, u64)], table: Table) -> Disk {
        let part = |(number, (kind, from, size)): (usize, &(&str, u64, u64))| Part {
            volume: Volume {
                object: format!("/sda{number}").into(),
                kind: (*kind).into(),
                ..Volume::default()
            },
            offset: from * STEP,
            size: size * STEP,
            ..Part::default()
        };
        Disk {
            object: "/sda".into(),
            size: 1000 * STEP,
            table,
            parts: (1..).zip(parts).map(part).collect(),
            hold: Hold::Free,
            ..Disk::default()
        }
    }

    #[test]
    fn names_are_looked_at_first() {
        let exfat = |name| named(name, "exfat");
        assert_eq!(exfat(" Holiday "), Ok("Holiday".into()));
        assert_eq!(exfat("žluťoučký k"), Ok("žluťoučký k".into()));
        assert_eq!(exfat("twelve chars"), Err(BadName::Long(11)));
        // Two places for one letter.
        assert_eq!(exfat("123456789🏖"), Ok("123456789🏖".into()));
        assert_eq!(exfat("1234567890🏖"), Err(BadName::Long(11)));
        assert_eq!(named("Holiday", "vfat"), Ok("HOLIDAY".into()));
        assert_eq!(named("žluť", "vfat"), Err(BadName::Plain));
        assert_eq!(named("a.b", "vfat"), Err(BadName::Has('.')));
        assert_eq!(named("a\nb", "btrfs"), Err(BadName::Has('\n')));
        assert_eq!(named("two words", "xfs"), Err(BadName::Has(' ')));
        assert_eq!(named("", "exfat"), Ok(String::new()));
    }

    #[test]
    fn whose_job_it_is() {
        assert!(is_on("/a/sda", "/a/sda") && is_on("/a/sda1", "/a/sda"));
        assert!(!is_on("/a/sdaa", "/a/sda") && !is_on("/a/sdb1", "/a/sda"));
        assert!(is_on("/a/loop1p2", "/a/loop1") && !is_on("/a/loop10", "/a/loop1"));
        assert!(!is_on("/a/loop1p", "/a/loop1") && !is_on("/a/loop10p1", "/a/loop1"));
    }

    #[test]
    fn where_partitions_fit() {
        let empty = stick(&[], Table::Gpt);
        let all = Room {
            offset: STEP,
            size: 998 * STEP,
        };
        assert_eq!(empty.room(), Some(all));
        assert_eq!(stick(&[], Table::None).room(), None);
        let two = stick(&[("exfat", 1, 300), ("btrfs", 401, 200)], Table::Gpt);
        let rooms = two.rooms();
        let rooms: Vec<_> = rooms
            .iter()
            .map(|r| (r.offset / STEP, r.size / STEP))
            .collect();
        assert_eq!(rooms, [(301, 100), (601, 398)]);
        assert_eq!(two.room().unwrap().offset, 601 * STEP);
        assert_eq!(two.most(&two.parts[0]), 400 * STEP);
        assert_eq!(two.most(&two.parts[1]), 598 * STEP);
        let four: Vec<_> = (0..4).map(|n| ("exfat", 1 + n * 100, 100)).collect();
        assert_eq!(stick(&four, Table::Dos).room(), None);
        assert!(stick(&four, Table::Gpt).room().is_some());
        // Not at a whole step, as others may have made it.
        let mut odd = two.clone();
        odd.parts[0].size += 512;
        assert_eq!(odd.rooms()[0].offset, 302 * STEP);
        assert_eq!(odd.most(&odd.parts[0]), 400 * STEP);
    }

    #[test]
    fn what_is_possible() {
        let disk = stick(&[("exfat", 1, 300), ("btrfs", 401, 280)], Table::Gpt);
        let new = |name: &str, format| New {
            name: name.into(),
            format,
            overwrite: false,
        };
        let ask = |change: Change| possible(&disk, &change);
        let huge = Disk {
            size: 3 << 40,
            ..disk.clone()
        };
        let all = |format, table| possible(&huge, &Change::FormatAll(new("A", format), table));
        assert_eq!(all(Format::ExFat, Table::Gpt), Ok(()));
        assert_eq!(all(Format::ExFat, Table::Dos), Err(Trouble::Size));
        assert_eq!(all(Format::Fat32, Table::Gpt), Err(Trouble::Size));
        assert_eq!(all(Format::ExFat, Table::Other), Err(Trouble::Size));
        let which = |number: u32| -> Which { format!("/sda{number}").into() };
        let bad = Err(Trouble::Name(BadName::Long(11)));
        assert_eq!(
            ask(Change::FormatAll(new("A", Format::ExFat), Table::Dos)),
            Ok(())
        );
        assert_eq!(
            ask(Change::FormatAll(
                new("twelve chars", Format::ExFat),
                Table::Dos
            )),
            bad
        );
        assert_eq!(
            ask(Change::Format(which(3), new("A", Format::ExFat))),
            Err(Trouble::Gone)
        );
        let create = |from: u64, size: u64, format| {
            ask(Change::Create {
                offset: from * STEP,
                size: size * STEP,
                new: new("A", format),
            })
        };
        assert_eq!(create(681, 318, Format::Btrfs), Ok(()));
        assert_eq!(create(681, 100, Format::Btrfs), Err(Trouble::Size));
        for (from, size) in [(681, 319), (680, 50), (301, 50), (401, 100)] {
            assert_eq!(
                create(from, size, Format::ExFat),
                Err(Trouble::Size),
                "{from}"
            );
        }
        let resize = |number, size: u64| ask(Change::Resize(which(number), size * STEP));
        // exFAT keeps its size.
        assert_eq!(resize(1, 200), Err(Trouble::Size));
        assert_eq!(resize(1, 350), Err(Trouble::Size));
        assert_eq!(resize(2, 250), Err(Trouble::Size));
        assert_eq!(resize(2, 598), Ok(()));
        assert_eq!(resize(2, 599), Err(Trouble::Size));
        assert_eq!(resize(2, 260), Ok(()));
        // One without a table: there is no partition that could go.
        let mut whole = stick(&[("vfat", 0, 1000)], Table::None);
        whole.parts[0].volume.object = "/sda".into();
        assert_eq!(
            possible(&whole, &Change::Delete("/sda".into())),
            Err(Trouble::NotAllowed)
        );
        assert_eq!(
            possible(&whole, &Change::Rename("/sda".into(), "B".into())),
            Ok(())
        );
    }
}
