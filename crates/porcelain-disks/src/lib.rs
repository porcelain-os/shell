//! Sticks, cards and other disks that come and go. UDisks2, a service of the system, does the
//! work; this asks it, and says in our words what it answers. Nothing here polls.

mod change;
mod disk;
mod volumes;

use std::collections::HashSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use dbus::arg::{PropMap, Variant};
use dbus::blocking::Connection;
use dbus::blocking::stdintf::org_freedesktop_dbus::ObjectManager as _;
use dbus::message::MatchRule;

use change::Lock;
pub use change::{
    BadName, Change, DOS_MOST, Format, New, SMALLEST, Sizes, Watch, Which, named, renames, sizes,
};
pub use disk::{Disk, Hold, Part, Role, Room, STEP, Table};
use volumes::{Drive, Objects};
pub use volumes::{State, Volume};

const UDISKS: &str = "org.freedesktop.UDisks2";
const ROOT: &str = "/org/freedesktop/UDisks2";
const FILESYSTEM: &str = "org.freedesktop.UDisks2.Filesystem";
const DRIVE: &str = "org.freedesktop.UDisks2.Drive";

const TIMEOUT: Duration = Duration::from_secs(25); // not a design value
/// What is still on its way to a slow stick can take long.
const LONG: Duration = Duration::from_secs(3600); // not a design value
/// Until a signal comes.
const FOREVER: Duration = Duration::from_secs(20 * 24 * 3600); // not a design value
/// One stick brings many signals, which this waits for.
const SETTLE: Duration = Duration::from_millis(50); // not a design value
/// What reads small pictures, or looks for viruses, is done in a moment.
const BUSY: Duration = Duration::from_secs(3); // not a design value
const TRY_AGAIN: Duration = Duration::from_millis(200); // not a design value

/// Why a disk can't be opened or let go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// These programs have something on it open. Empty if it can't be told.
    InUse(Vec<String>),
    /// This kind isn't known here.
    Unknown,
    /// What is on it can't be read.
    Damaged,
    NotAllowed,
    /// It was taken out.
    Gone,
    /// It isn't as it was when someone was asked about it.
    Changed,
    /// Someone stopped it.
    Stopped,
    /// It has a switch that keeps it from being changed.
    ReadOnly,
    /// It can't be called that.
    Name(BadName),
    /// Too small or too large for that.
    Size,
    /// There is more on it than fits.
    Full,
    /// It can't be read or written.
    Broken,
    /// There is no UDisks2, or it says something else.
    Other(String),
}

impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::InUse(_) => write!(f, "it is in use"),
            Self::Unknown => write!(f, "its kind isn't known here"),
            Self::Damaged => write!(f, "it is damaged"),
            Self::NotAllowed => write!(f, "that isn't allowed"),
            Self::Gone => write!(f, "it was taken out"),
            Self::Changed => write!(f, "it changed meanwhile"),
            Self::Stopped => write!(f, "it was stopped"),
            Self::ReadOnly => write!(f, "it can only be read"),
            Self::Name(_) => write!(f, "it can't be called that"),
            Self::Size => write!(f, "that size isn't possible"),
            Self::Full => write!(f, "there is more on it than fits"),
            Self::Broken => write!(f, "it can't be read or written"),
            // The reason may name what is on the disk, and this is for the log.
            Self::Other(_) => write!(f, "it didn't work"),
        }
    }
}

impl From<dbus::Error> for Trouble {
    fn from(error: dbus::Error) -> Self {
        let words = error.message().unwrap_or_default();
        let name = error.name().unwrap_or_default();
        log::info!("UDisks2: {name}: {}", for_the_log(words));
        // The system's own words, which start with a big letter or not.
        let small = words.to_lowercase();
        let has = |what: &str| small.contains(what);
        match error.name().unwrap_or_default() {
            "org.freedesktop.UDisks2.Error.DeviceBusy" => Self::InUse(Vec::new()),
            // Someone was asked for the password, and didn't want to after all.
            "org.freedesktop.UDisks2.Error.Cancelled"
            | "org.freedesktop.UDisks2.Error.NotAuthorizedDismissed" => Self::Stopped,
            "org.freedesktop.UDisks2.Error.NotAuthorized"
            | "org.freedesktop.UDisks2.Error.NotAuthorizedCanObtain" => Self::NotAllowed,
            "org.freedesktop.DBus.Error.UnknownObject"
            | "org.freedesktop.DBus.Error.UnknownMethod"
            | "org.freedesktop.DBus.Error.UnknownInterface" => Self::Gone,
            _ if has("unknown filesystem type") => Self::Unknown,
            _ if has("wrong fs type") || has("superblock") || has("structure needs cleaning") => {
                Self::Damaged
            }
            _ if has("no such device") => Self::Gone,
            _ if has("resource busy") || has("mount point busy") || has("can't open blockdev") => {
                Self::InUse(Vec::new())
            }
            _ if has("input/output error") => Self::Broken,
            _ if has("read-only file system") => Self::ReadOnly,
            _ if has("no space left") || has("smaller than minimum") => Self::Full,
            _ => Self::Other(reason(words)),
        }
    }
}

/// Only why, out of "Error doing this to /dev/sda1: Command-line `…' exited with non-zero exit
/// status 1: why".
fn reason(words: &str) -> String {
    let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut why = words.as_str();
    if why.starts_with("GDBus.Error:") {
        why = why.split_once(": ").map_or("", |(_, rest)| rest);
    }
    if why.starts_with("Error ") {
        why = why.split_once(": ").map_or(why, |(_, rest)| rest);
    }
    let status;
    if why.starts_with("Command-line ")
        && let Some((_, ended)) = why.split_once("exited with non-zero exit status ")
    {
        let (number, said) = ended.split_once(':').unwrap_or((ended, ""));
        status = format!("exit status {}", number.trim());
        why = match said.trim() {
            "" => &status,
            said => said,
        };
    }
    // Some programs say a lot.
    const MOST: usize = 240;
    let mut short: String = why.chars().take(MOST).collect();
    if short.len() < why.len() {
        short.push('…');
    }
    short
}

/// The start, up to where a path or a name may come, and how a program ended.
fn for_the_log(words: &str) -> String {
    let start = words.split(['/', '`', '\'', '"', '“', '\n']).next();
    let start = start.unwrap_or_default().trim_end();
    let status = words.split_once("exit status ").map(|(_, rest)| {
        let number: String = rest.chars().take_while(char::is_ascii_digit).collect();
        format!(" (exit status {number})")
    });
    format!("{start}{}", status.unwrap_or_default())
}

/// A connection to UDisks2.
pub struct Disks {
    bus: Connection,
}

impl Disks {
    pub fn connect() -> Result<Self, Trouble> {
        Ok(Self {
            bus: Connection::new_system()?,
        })
    }

    fn objects(&self) -> Result<Objects, Trouble> {
        let proxy = self.bus.with_proxy(UDISKS, ROOT, TIMEOUT);
        Ok(proxy.get_managed_objects()?)
    }

    /// What people plugged in, whether it is open or not. Never the computer's own disks.
    pub fn volumes(&self) -> Result<Vec<Volume>, Trouble> {
        Ok(volumes::read(&self.objects()?))
    }

    /// Opens it, and says where. Not while it is being changed.
    pub fn mount(&self, volume: &Volume) -> Result<PathBuf, Trouble> {
        let _lock = Lock::of(&self.disk_of(volume)?).try_take()?;
        // It may have opened by itself a moment ago.
        let is_open = || {
            let all = self.volumes().ok()?;
            let now = all.into_iter().find(|one| one.object == volume.object)?;
            match now.state {
                State::Open(at) => Some(at),
                _ => None,
            }
        };
        if let Some(at) = is_open() {
            return Ok(at);
        }
        self.open(volume)
            .or_else(|trouble| is_open().ok_or(trouble))
    }

    fn open(&self, volume: &Volume) -> Result<PathBuf, Trouble> {
        let ask = |more: &[(&str, &str)]| -> Result<PathBuf, Trouble> {
            let mut options = quiet();
            for (name, value) in more {
                let value = Variant(Box::new((*value).to_owned()) as _);
                options.insert((*name).to_owned(), value);
            }
            let proxy = self.bus.with_proxy(UDISKS, volume.object.clone(), LONG);
            let (path,): (String,) = proxy.method_call(FILESYSTEM, "Mount", (options,))?;
            Ok(path.into())
        };
        if volume.kind != "ntfs" {
            return ask(&[]);
        }
        // The driver that Files is tested with. After Windows didn't let go of a disk it only
        // opens it for reading, which leaves all as it is.
        match ask(&[("fstype", "ntfs3")]) {
            Err(Trouble::Damaged | Trouble::Other(_)) => {
                ask(&[("fstype", "ntfs3"), ("options", "ro")])
            }
            result => result,
        }
    }

    /// Opens one that just came. While it is still being made, that waits: nothing may be opened
    /// under the hands of whoever formats it.
    fn open_new(&self, volume: &Volume) -> Result<PathBuf, Trouble> {
        let disk = Lock::of(&self.disk_of(volume)?);
        let start = Instant::now();
        loop {
            let lock = disk.take()?;
            let all = self.volumes()?;
            let now = all.into_iter().find(|one| one.object == volume.object);
            match now {
                Some(now) if now.id == volume.id => {
                    if let State::Open(at) = now.state {
                        return Ok(at);
                    }
                }
                _ => return Err(Trouble::Gone),
            }
            let result = self.open(volume);
            if !matches!(result, Err(Trouble::InUse(_))) || start.elapsed() > BUSY {
                return result;
            }
            drop(lock);
            thread::sleep(TRY_AGAIN);
        }
    }

    /// Lets go of the whole stick, with all that is on it: then it is safe to take out.
    pub fn eject(&self, volume: &Volume) -> Result<(), Trouble> {
        let all = self.volumes()?;
        let mine: Vec<_> = all.iter().filter(|one| one.is_with(volume)).collect();
        if mine.is_empty() {
            return Err(Trouble::Gone);
        }
        for one in &mine {
            if let State::Open(at) = &one.state {
                self.unmount(one, at)?;
            }
        }
        let objects = self.objects()?;
        let Some(drive) = Drive::read(&objects, &volume.drive) else {
            return Ok(());
        };
        let Some(method) = drive.lets_go_with(&objects) else {
            return Ok(());
        };
        let proxy = self.bus.with_proxy(UDISKS, volume.drive.clone(), LONG);
        let result: Result<(), dbus::Error> = proxy.method_call(DRIVE, method, (quiet(),));
        match result.map_err(Trouble::from) {
            Err(Trouble::InUse(_)) => Err(Trouble::InUse(Vec::new())),
            // All was written when it was unmounted. Turning the power off only comes on top.
            Err(trouble) => {
                log::info!("{method}: {trouble}");
                Ok(())
            }
            Ok(()) => Ok(()),
        }
    }

    fn unmount(&self, volume: &Volume, at: &Path) -> Result<(), Trouble> {
        let start = Instant::now();
        loop {
            let proxy = self.bus.with_proxy(UDISKS, volume.object.clone(), LONG);
            let result: Result<(), dbus::Error> =
                proxy.method_call(FILESYSTEM, "Unmount", (quiet(),));
            match result {
                Err(error) if error.name() == Some("org.freedesktop.UDisks2.Error.NotMounted") => {
                    return Ok(());
                }
                result => match result.map_err(Trouble::from) {
                    Err(Trouble::InUse(_)) if start.elapsed() < BUSY => thread::sleep(TRY_AGAIN),
                    Err(Trouble::InUse(_)) => return Err(Trouble::InUse(who_uses(at))),
                    // Someone else was faster, and UDisks2 only heard it from `umount`.
                    Err(Trouble::Other(why)) if why == "not mounted" => return Ok(()),
                    result => return result,
                },
            }
        }
    }

    /// The same as `follow`, for whole disks.
    pub fn follow_disks(&self, mut tell: impl FnMut(Vec<Disk>) -> bool) -> Trouble {
        self.follow(|_, _| tell(self.disks().unwrap_or_default()))
    }

    /// Calls `tell` with all volumes, now and whenever something about them changes. Returns only
    /// if the bus goes away, or when `tell` says that nobody listens.
    pub fn follow(&self, mut tell: impl FnMut(Vec<Volume>, &[String]) -> bool) -> Trouble {
        match self.listen(&mut tell) {
            Ok(()) => Trouble::Gone,
            Err(trouble) => trouble,
        }
    }

    fn listen(&self, tell: &mut dyn FnMut(Vec<Volume>, &[String]) -> bool) -> Result<(), Trouble> {
        let (note, noted) = channel::<Option<String>>();
        self.listen_to(&note)?;
        let mut gone = Vec::new();
        loop {
            // Without the service there are no sticks. It starts by itself when it is asked.
            let volumes = self.volumes().or_else(|trouble| match trouble {
                Trouble::Other(_) if self.bus.channel().is_connected() => {
                    log::warn!("UDisks2: {trouble}");
                    Ok(Vec::new())
                }
                _ => Err(trouble),
            })?;
            if !tell(volumes, &gone) {
                return Ok(());
            }
            gone.clear();
            // Signals also came in with the answers.
            let mut any = false;
            loop {
                while let Ok(removed) = noted.try_recv() {
                    any = true;
                    gone.extend(removed);
                }
                let wait = if any { SETTLE } else { FOREVER };
                if !self.bus.process(wait)? && any {
                    break;
                }
            }
        }
    }

    fn listen_to(&self, note: &Sender<Option<String>>) -> Result<(), Trouble> {
        let ours = |rule: MatchRule<'static>| rule.with_sender(UDISKS).with_namespaced_path(ROOT);
        let objects = "org.freedesktop.DBus.ObjectManager";
        let removed = note.clone();
        self.bus.add_match(
            ours(MatchRule::new_signal(objects, "InterfacesRemoved")),
            move |(path, all): (dbus::Path, Vec<String>), _, _| {
                let gone = all.iter().any(|name| name == FILESYSTEM);
                removed.send(gone.then(|| path.to_string())).is_ok()
            },
        )?;
        for (interface, signal) in [
            (objects, "InterfacesAdded"),
            ("org.freedesktop.DBus.Properties", "PropertiesChanged"),
        ] {
            let changed = note.clone();
            self.bus.add_match(
                ours(MatchRule::new_signal(interface, signal)),
                move |(): (), _, _| changed.send(None).is_ok(),
            )?;
        }
        // The service itself started again.
        let bus = "org.freedesktop.DBus";
        let rule = MatchRule::new_signal(bus, "NameOwnerChanged").with_sender(bus);
        let changed = note.clone();
        self.bus.add_match(
            rule,
            move |(name, _, new): (String, String, String), _, _| {
                if name == UDISKS && !new.is_empty() {
                    return changed.send(None).is_ok();
                }
                true
            },
        )?;
        Ok(())
    }
}

/// Never brings up a question for a password.
fn quiet() -> PropMap {
    let mut options = PropMap::new();
    let yes = Variant(Box::new(true) as _);
    options.insert("auth.no_user_interaction".into(), yes);
    options
}

/// Opens every stick that may open by itself as soon as it is plugged in, and those that are in already, for as long as the
/// program runs. One that was let go stays closed until it comes again.
pub fn open_what_comes() {
    let work = || {
        let disks = match Disks::connect() {
            Ok(disks) => disks,
            Err(trouble) => return log::warn!("sticks don't open by themselves: {trouble}"),
        };
        let mut seen = HashSet::new();
        let end = disks.follow(|volumes, gone| {
            for volume in what_came(&mut seen, volumes, gone) {
                // A broken one can take long, and the next one doesn't wait for it.
                let open = move || {
                    let result = Disks::connect().and_then(|disks| disks.open_new(&volume));
                    match result {
                        Ok(_) => log::info!("opened {}", volume.device),
                        // Something else is there now, which gets a turn of its own.
                        Err(Trouble::Gone) => {}
                        Err(trouble) => log::warn!("can't open {}: {trouble}", volume.device),
                    }
                };
                spawn("disks-open", open);
            }
            true
        });
        log::warn!("sticks don't open by themselves any more: {end}");
    };
    spawn("disks", work);
}

fn spawn(name: &str, work: impl FnOnce() + Send + 'static) {
    if let Err(err) = thread::Builder::new().name(name.into()).spawn(work) {
        log::warn!("no thread for the disks: {err}");
    }
}

/// Those that weren't there last time, and that can be opened.
fn what_came(
    seen: &mut HashSet<(String, String)>,
    volumes: Vec<Volume>,
    gone: &[String],
) -> Vec<Volume> {
    let key = |volume: &Volume| (volume.object.to_string(), volume.id.clone());
    seen.retain(|(object, _)| !gone.contains(object));
    let with_files = volumes
        .into_iter()
        .filter(|one| matches!(one.state, State::Open(_) | State::Closed));
    let with_files: Vec<_> = with_files.collect();
    let now: HashSet<_> = with_files.iter().map(key).collect();
    let came = with_files
        .into_iter()
        .filter(|one| one.state == State::Closed && one.by_itself && !seen.contains(&key(one)));
    let came = came.collect();
    *seen = now;
    came
}

/// The user's programs that have something open there.
fn who_uses(at: &Path) -> Vec<String> {
    let mut names = Vec::new();
    for process in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let process = process.path();
        let leads_there = |link: &Path| std::fs::read_link(link).is_ok_and(|to| to.starts_with(at));
        let files = std::fs::read_dir(process.join("fd"));
        let mut files = files.into_iter().flatten().flatten();
        if leads_there(&process.join("cwd")) || files.any(|file| leads_there(&file.path())) {
            let name = std::fs::read_to_string(process.join("comm")).unwrap_or_default();
            names.push(name.trim().to_owned());
        }
    }
    names.sort();
    names.dedup();
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    fn volume(object: &str, id: &str, state: State) -> Volume {
        Volume {
            object: format!("{ROOT}/block_devices/{object}").into(),
            id: id.into(),
            by_itself: true,
            state,
            ..Volume::default()
        }
    }

    #[test]
    fn no_password() {
        let error = |name: &str| {
            let name = format!("org.freedesktop.UDisks2.Error.{name}");
            Trouble::from(dbus::Error::new_custom(&name, "Not authorized"))
        };
        assert_eq!(error("NotAuthorizedDismissed"), Trouble::Stopped);
        assert_eq!(error("NotAuthorized"), Trouble::NotAllowed);
    }

    #[test]
    fn only_the_reason() {
        let mkfs = "Error creating file system on /dev/sda1: Command-line `mkfs.exfat -n MINE \
                    /dev/sda1' exited with non-zero exit status 1: mkfs.exfat: bad\nblock 5\n";
        assert_eq!(reason(mkfs), "mkfs.exfat: bad block 5");
        assert_eq!(
            for_the_log(mkfs),
            "Error creating file system on (exit status 1)"
        );
        let mount = "GDBus.Error:org.freedesktop.UDisks2.Error.Failed: Error mounting /dev/sda1 \
                     at /run/media/u/MINE: bad option";
        assert_eq!(reason(mount), "bad option");
        assert!(!for_the_log(mount).contains("MINE"));
        let quiet = "Command-line `x' exited with non-zero exit status 2: ";
        assert_eq!(reason(quiet), "exit status 2");
        assert_eq!(reason(&"é".repeat(500)).chars().count(), 241);
    }

    #[test]
    fn why_it_is_not_open() {
        let failed = "org.freedesktop.UDisks2.Error.Failed";
        let says = |name: &str, words: &str| Trouble::from(dbus::Error::new_custom(name, words));
        let mount = |why: &str| {
            let words = format!("Error mounting /dev/sda at /media/a/B: {why}");
            says(failed, &words)
        };
        for damaged in [
            "mount(2) system call failed: Structure needs cleaning",
            "wrong fs type, bad option, bad superblock on /dev/sda, missing codepage or helper \
             program, or other error",
            "can't read superblock on /dev/sda",
        ] {
            assert_eq!(mount(damaged), Trouble::Damaged, "{damaged}");
        }
        assert_eq!(mount("unknown filesystem type 'zfs'"), Trouble::Unknown);
        for busy in [
            "/dev/sda1 already mounted or mount point busy",
            "fsconfig() failed: /dev/sda1: Can't open blockdev",
        ] {
            assert_eq!(mount(busy), Trouble::InUse(Vec::new()), "{busy}");
        }
        assert_eq!(mount("fsconfig() failed: No such device"), Trouble::Gone);
        let other = says(failed, "Something else");
        assert_eq!(other, Trouble::Other("Something else".into()));
        assert_eq!(other.to_string(), "it didn't work");
        let busy = says("org.freedesktop.UDisks2.Error.DeviceBusy", "It is busy");
        assert_eq!(busy, Trouble::InUse(Vec::new()));
    }

    #[test]
    fn each_is_opened_once() {
        let mut seen = HashSet::new();
        let closed = || volume("sda1", "A", State::Closed);
        let mut came = |volumes: Vec<Volume>, gone: &[&str]| -> Vec<String> {
            let gone: Vec<_> = gone
                .iter()
                .map(|one| format!("{ROOT}/block_devices/{one}"))
                .collect();
            let came = what_came(&mut seen, volumes, &gone);
            came.into_iter().map(|one| one.id).collect()
        };
        assert_eq!(came(vec![closed()], &[]), ["A"]);
        // On its way.
        assert!(came(vec![closed()], &[]).is_empty());
        assert!(came(vec![volume("sda1", "A", State::Open("/a".into()))], &[]).is_empty());
        // Let go, but still in.
        assert!(came(vec![closed()], &[]).is_empty());
        // Out and in again, even if both came at once.
        assert_eq!(came(vec![closed()], &["sda1"]), ["A"]);
        assert!(came(Vec::new(), &["sda1"]).is_empty());
        assert_eq!(came(vec![closed()], &[]), ["A"]);
        // Another card in the same reader.
        assert_eq!(came(vec![volume("sda1", "B", State::Closed)], &[]), ["B"]);
        // One that has to be asked for.
        let mut asked = volume("sda2", "D", State::Closed);
        asked.by_itself = false;
        assert!(came(vec![asked], &[]).is_empty());
        // Nothing that could be opened.
        assert!(came(vec![volume("sda1", "C", State::Locked)], &[]).is_empty());
        assert!(came(vec![volume("sda1", "", State::Unknown)], &[]).is_empty());
    }
}
