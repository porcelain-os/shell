//! The trash, kept the way all Linux desktops do, so that other apps see the same one:
//! <https://specifications.freedesktop.org/trash-spec/latest/>.
//!
//! Each disk has its own. In it, `files` holds the things and `info` where each one was.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::unix::fs::{DirEntryExt as _, MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::thread;

use chrono::{Local, NaiveDateTime};
use rustix::io::Errno;
use serde::{Deserialize, Serialize};

use crate::job::Teller;
use crate::list::askers;
use crate::parts::is_part;
use crate::person;
use crate::sys::Mounts;
use crate::work::{Way, Work};
use crate::{Control, Fault, Phase, Problem, Quiet, Report, Step, Talk, name, sys, wire};

pub(crate) const INFO: &str = ".trashinfo";
/// So many notes are read by one thread.
const FEW: usize = 512;
/// So often a trash can be emptied right while something is on its way there.
const TRIES: usize = 100;
pub(crate) const TIME: &str = "%Y-%m-%dT%H:%M:%S";

/// Something in the trash.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trashed {
    /// Where it is now.
    #[serde(with = "wire::path")]
    pub item: PathBuf,
    /// Where it was. Not known if whoever put it there didn't say.
    #[serde(with = "wire::maybe_path")]
    pub from: Option<PathBuf>,
    #[serde(with = "wire::when")]
    pub when: Option<NaiveDateTime>,
    #[serde(with = "wire::path")]
    pub(crate) info: PathBuf,
}

/// One disk's trash.
struct Bin {
    folder: PathBuf,
    /// The disk's top folder, which paths in it start from. None for the one at home.
    top: Option<PathBuf>,
}

/// Puts something in the trash of its disk.
pub fn trash(path: &Path) -> Result<Trashed, Fault> {
    trash_from(path, &mut Around::default())
}

/// Puts all these in the trash.
pub fn trash_all(paths: &[PathBuf], control: &Control, talk: &mut dyn Talk) -> Report {
    let mut around = Around::default();
    each(paths, PathBuf::clone, control, talk, |path| {
        trash_from(path, &mut around).map(|one| Some(Step::Trashed(one)))
    })
}

/// The same for what is deleted right after.
pub(crate) fn trash_all_near(paths: &[PathBuf], control: &Control, talk: &mut dyn Talk) -> Report {
    let mut around = Around {
        stays: true,
        ..Around::default()
    };
    each(paths, PathBuf::clone, control, talk, |path| {
        trash_from(path, &mut around).map(|one| Some(Step::Trashed(one)))
    })
}

/// Puts all these back where they were.
pub fn restore_all(trashed: &[Trashed], control: &Control, talk: &mut dyn Talk) -> Report {
    let path = |one: &Trashed| one.from.clone().unwrap_or_else(|| one.item.clone());
    each(trashed, path, control, talk, |one| {
        restore(one).map(|_| None)
    })
}

/// The same for each. What doesn't work is left out, unless nothing else would work either.
fn each<T>(
    all: &[T],
    path: impl Fn(&T) -> PathBuf,
    control: &Control,
    talk: &mut dyn Talk,
    mut one: impl FnMut(&T) -> Result<Option<Step>, Fault>,
) -> Report {
    let mut report = Report::default();
    let mut teller = Teller::new(control, talk);
    teller.now.phase = Phase::Working;
    teller.now.all_items = all.len() as u64;
    for thing in all {
        if let Err(fault) = teller.check() {
            report.ended = Some(fault);
            break;
        }
        match one(thing) {
            Ok(step) => report.done.steps.extend(step),
            Err(fault) if matches!(fault, Fault::DiskGone | Fault::ReadOnly) => {
                report.ended = Some(fault);
                break;
            }
            Err(fault) => report.problems.push(Problem {
                path: path(thing),
                fault,
            }),
        }
        teller.now.items += 1;
    }
    report
}

/// What is the same for many things from one folder, so that it is asked only once.
#[derive(Default)]
struct Around {
    /// What can't just move to the trash isn't taken there. It is to be deleted anyway.
    stays: bool,
    /// As it was given, and its real place.
    folder: Option<(PathBuf, PathBuf)>,
    mounts: Mounts,
}

impl Around {
    fn real(&mut self, folder: &Path) -> io::Result<PathBuf> {
        match &self.folder {
            Some((given, real)) if given == folder => Ok(real.clone()),
            _ => {
                let real = fs::canonicalize(folder)?;
                self.folder = Some((folder.to_path_buf(), real.clone()));
                Ok(real)
            }
        }
    }
}

fn trash_from(path: &Path, around: &mut Around) -> Result<Trashed, Fault> {
    let meta = fs::symlink_metadata(path)?;
    let name = path.file_name().ok_or(Fault::BadName)?;
    // Its folder's real place, but if it is a link, the link itself.
    let folder = around.real(path.parent().unwrap_or(Path::new("/")))?;
    let path = folder.join(name);
    // It would go along, and be emptied with the trash.
    if meta.is_dir() {
        sys::no_disk_among(around.mounts.now()?, &path)?;
    }
    if let Some(home) = home_bin() {
        if path.starts_with(&home.folder) {
            return Err(Fault::NoTrash);
        }
        // The trash can't go into itself.
        if meta.is_dir() && home.folder.starts_with(&path) {
            return Err(Fault::IntoItself);
        }
        if home.device() == Some(meta.dev()) && home.make().is_ok() {
            match home.take(&path, name, meta.is_dir(), sys::place) {
                Err(Fault::Other(error)) if Errno::from_io_error(&error) == Some(Errno::XDEV) => {}
                result => return result,
            }
        }
    }
    let top = top_of(&folder)?;
    if person::is_systems(&top) {
        return match home_bin() {
            Some(home) if !around.stays => {
                home.make()?;
                home.take(&path, name, meta.is_dir(), carry)
            }
            _ => Err(Fault::NoTrash),
        };
    }
    let bin = disk_bin(&top)?;
    if path.starts_with(&bin.folder) {
        return Err(Fault::NoTrash);
    }
    if meta.is_dir() && bin.folder.starts_with(&path) {
        return Err(Fault::IntoItself);
    }
    match bin.take(&path, name, meta.is_dir(), sys::place) {
        // The top folder of the disk isn't where its files are.
        Err(Fault::Other(error)) if Errno::from_io_error(&error) == Some(Errno::XDEV) => {
            Err(Fault::NoTrash)
        }
        result => result,
    }
}

/// Takes it to where nothing can just move from here. The original only goes once all of it is there.
/// If then only a part of it can go, this fails, but the copy stays: it alone has everything.
fn carry(from: &Path, to: &Path) -> io::Result<()> {
    let (Some(into), Some(name)) = (to.parent(), to.file_name()) else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    if fs::symlink_metadata(to).is_ok() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    let meta = fs::symlink_metadata(from)?;
    let other = |fault: Fault| match fault {
        Fault::Other(error) => error,
        fault => io::Error::other(fault),
    };
    let (control, mut quiet) = (Control::new(), Quiet);
    let mut work = Work::new(into, &control, &mut quiet).map_err(other)?;
    work.move_one(from, into, name, Way::Number, &meta)
        .map_err(other)?;
    let mut report = work.finish(None);
    if let Some(fault) = report
        .ended
        .or_else(|| report.problems.pop().map(|one| one.fault))
    {
        let gone = matches!(report.done.steps[..], [Step::Moved { .. }]);
        if !gone {
            // The original is still there, so the copy isn't needed.
            for path in &report.placed {
                let _ = sys::remove(path);
            }
        }
        return Err(other(fault));
    }
    match &report.placed[..] {
        [placed] if placed == to => Ok(()),
        // Someone took the name just now.
        _ => Err(io::ErrorKind::ResourceBusy.into()),
    }
}

/// Puts something back where it was. A taken name gets a number, and a folder that is gone is made
/// again.
pub fn restore(trashed: &Trashed) -> Result<PathBuf, Fault> {
    let from = trashed.from.as_ref().ok_or(Fault::Gone)?;
    let (Some(folder), Some(name)) = (from.parent(), from.file_name()) else {
        return Err(Fault::BadName);
    };
    let is_dir = fs::symlink_metadata(&trashed.item)?.is_dir();
    person::make_again(folder)?;
    for name in name::numbered(name, is_dir) {
        let to = folder.join(name);
        let placed = match sys::place(&trashed.item, &to) {
            Err(error)
                if person::person().is_some()
                    && Errno::from_io_error(&error) == Some(Errno::XDEV) =>
            {
                carry(&trashed.item, &to)
            }
            placed => placed,
        };
        match placed {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => {
                if error.kind() != io::ErrorKind::ResourceBusy && fs::symlink_metadata(&to).is_ok()
                {
                    person::placed(&to);
                }
                return Err(error.into());
            }
            Ok(()) => {
                person::placed(&to);
                let _ = fs::remove_file(&trashed.info);
                return Ok(to);
            }
        }
    }
    unreachable!("the numbers don't end")
}

/// Removes something in the trash for good. There is no way back.
pub fn delete_for_good(trashed: &Trashed) -> Result<(), Fault> {
    sys::remove(&trashed.item)?;
    match fs::remove_file(&trashed.info) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}

/// All that is in the trash, on every disk, newest first.
pub fn trashed() -> Vec<Trashed> {
    Trash::default()
        .read()
        .into_iter()
        .map(|(one, _)| one)
        .collect()
}

/// The trash of all disks, read again and again.
#[derive(Default)]
pub struct Trash {
    /// With the file's number, as another one can take the same name.
    known: HashMap<PathBuf, (u64, Found)>,
}

/// Something in the trash, and what it is, if that can be told.
pub type Found = (Trashed, Option<fs::Metadata>);

impl Trash {
    /// All that is in it now, newest first. What it knows from the last time isn't read again.
    pub fn read(&mut self) -> Vec<Found> {
        let mut old = std::mem::take(&mut self.known);
        for bin in all_bins() {
            let files = bin.folder.join("files");
            let Ok(entries) = fs::read_dir(&files) else {
                continue;
            };
            let mut new = Vec::new();
            for entry in entries.flatten() {
                // On its way here.
                if is_part(&entry.file_name()) {
                    continue;
                }
                let (item, number) = (entry.path(), entry.ino());
                match old.remove(&item).filter(|(known, _)| *known == number) {
                    Some(found) => drop(self.known.insert(item, found)),
                    None => new.push((item, number)),
                }
            }
            let read = |(item, number): &(PathBuf, u64)| {
                let meta = fs::symlink_metadata(item).ok();
                (item.clone(), (*number, (bin.read(item), meta)))
            };
            let threads = askers(&files);
            let share = new.len().div_ceil(threads).max(FEW);
            thread::scope(|scope| {
                let shares = new.chunks(share);
                let shares = shares
                    .map(|share| scope.spawn(move || share.iter().map(read).collect::<Vec<_>>()));
                for share in shares.collect::<Vec<_>>() {
                    self.known
                        .extend(share.join().expect("reading doesn't panic"));
                }
            });
        }
        let mut all: Vec<Found> = self
            .known
            .values()
            .map(|(_, found)| found.clone())
            .collect();
        all.sort_by(|(a, _), (b, _)| b.when.cmp(&a.when).then_with(|| a.item.cmp(&b.item)));
        all
    }
}

/// Whether this really is something in one of the person's trashes, and its note the right one.
pub fn is_in_trash(trashed: &Trashed) -> bool {
    let (Some(files), Some(name)) = (trashed.item.parent(), trashed.item.file_name()) else {
        return false;
    };
    let mut bins = all_bins().into_iter();
    bins.any(|bin| bin.folder.join("files") == files && bin.info_of(name) == trashed.info)
}

/// The folders of all trashes, whether they are there or not.
pub(crate) fn bins() -> Vec<PathBuf> {
    all_bins().into_iter().map(|bin| bin.folder).collect()
}

fn all_bins() -> Vec<Bin> {
    let tops = tops().into_iter().flat_map(|top| {
        let user = person::user();
        let own = Bin {
            folder: top.join(format!(".Trash-{user}")),
            top: Some(top.clone()),
        };
        shared_bin(&top).into_iter().chain([own])
    });
    home_bin().into_iter().chain(tops).collect()
}

impl Bin {
    fn device(&self) -> Option<u64> {
        // It may not be there yet.
        self.folder
            .ancestors()
            .find_map(|path| fs::metadata(path).ok())
            .map(|meta| meta.dev())
    }

    fn make(&self) -> io::Result<()> {
        for part in ["files", "info"] {
            person::make_folders(&self.folder.join(part))?;
        }
        Ok(())
    }

    fn take(
        &self,
        path: &Path,
        name: &OsStr,
        folder: bool,
        place: impl Fn(&Path, &Path) -> io::Result<()>,
    ) -> Result<Trashed, Fault> {
        let files = || fs::metadata(self.folder.join("files")).map(|meta| meta.ino());
        let mut before = files().ok();
        for _ in 1..TRIES {
            match self.take_once(path, name, folder, &place) {
                Err(Fault::Gone) if fs::symlink_metadata(path).is_ok() => {}
                result => return result,
            }
            // Whoever empties the trash gives it new folders. If it was still on its way to the old
            // ones, it goes to the new ones.
            let now = files().ok();
            if now.is_some() && now == before {
                return Err(Fault::Gone);
            }
            self.make()?;
            before = files().ok();
        }
        self.take_once(path, name, folder, &place)
    }

    fn take_once(
        &self,
        path: &Path,
        name: &OsStr,
        folder: bool,
        place: &impl Fn(&Path, &Path) -> io::Result<()>,
    ) -> Result<Trashed, Fault> {
        let from = match &self.top {
            Some(top) => path.strip_prefix(top).unwrap_or(path),
            None => path,
        };
        let now = Local::now().naive_local();
        let text = format!(
            "[Trash Info]\nPath={}\nDeletionDate={}\n",
            encode(from.as_os_str().as_bytes()),
            now.format(TIME)
        );
        // Room for the ending, and a number.
        let short = name::cut(name.as_bytes(), name::LONGEST - INFO.len() - 8);
        for name in name::numbered(OsStr::from_bytes(short), folder) {
            let info = self.info_of(&name);
            // The note takes the name, then the thing follows.
            let mut file = match OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&info)
            {
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                file => file?,
            };
            person::hand_over(&info);
            let item = self.folder.join("files").join(&name);
            let placed = file
                .write_all(text.as_bytes())
                .and_then(|()| place(path, &item));
            if let Err(error) = placed {
                let busy = matches!(
                    error.kind(),
                    io::ErrorKind::AlreadyExists | io::ErrorKind::ResourceBusy
                );
                // All of it is there, only the original couldn't go completely.
                if !busy && fs::symlink_metadata(&item).is_ok() {
                    person::placed(&item);
                    return Err(error.into());
                }
                // Another one can have the name by now, if the trash was just emptied.
                let number = |meta: io::Result<fs::Metadata>| meta.map(|meta| meta.ino()).ok();
                if number(file.metadata()) == number(fs::symlink_metadata(&info)) {
                    let _ = fs::remove_file(&info);
                }
                // Something without a note has the name.
                if error.kind() == io::ErrorKind::AlreadyExists {
                    continue;
                }
                return Err(error.into());
            }
            person::placed(&item);
            return Ok(Trashed {
                item,
                from: Some(path.to_path_buf()),
                // As it is read back.
                when: NaiveDateTime::parse_from_str(&now.format(TIME).to_string(), TIME).ok(),
                info,
            });
        }
        unreachable!("the numbers don't end")
    }

    fn info_of(&self, name: &OsStr) -> PathBuf {
        let mut info = name.to_owned();
        info.push(INFO);
        self.folder.join("info").join(info)
    }

    fn read(&self, item: &Path) -> Trashed {
        let info = self.info_of(item.file_name().unwrap_or_default());
        let text = fs::read(&info).unwrap_or_default();
        let value = |key: &[u8]| {
            text.split(|&byte| byte == b'\n')
                .find_map(|line| line.strip_prefix(key))
        };
        let from = value(b"Path=").and_then(decode).map(PathBuf::from);
        let from = match &self.top {
            // Only what is on this disk: a stick could say anything.
            Some(top) => from
                .filter(|path| !path.components().any(|part| part.as_os_str() == ".."))
                .map(|path| top.join(path))
                .filter(|path| path.starts_with(top)),
            None => from.filter(|path| path.is_absolute()),
        };
        let when = value(b"DeletionDate=")
            .and_then(|when| std::str::from_utf8(when).ok())
            .and_then(|when| NaiveDateTime::parse_from_str(when.trim(), TIME).ok());
        Trashed {
            item: item.to_path_buf(),
            from,
            when,
            info,
        }
    }
}

fn home_bin() -> Option<Bin> {
    let data = sys::xdg("XDG_DATA_HOME", ".local/share")?;
    // The home folder can be behind a link, as /home is here.
    let data = fs::canonicalize(&data).unwrap_or(data);
    Some(Bin {
        folder: data.join("Trash"),
        top: None,
    })
}

/// A disk's trash: ours in the shared one if an administrator made that, or else our own.
fn disk_bin(top: &Path) -> Result<Bin, Fault> {
    if let Some(bin) = shared_bin(top)
        && bin.make().is_ok()
    {
        return Ok(bin);
    }
    let bin = Bin {
        folder: top.join(format!(".Trash-{}", person::user())),
        top: Some(top.to_path_buf()),
    };
    // Never through a link, which could lead anywhere.
    let real = |bin: &Bin| fs::symlink_metadata(&bin.folder).is_ok_and(|meta| meta.is_dir());
    match bin.make() {
        Ok(()) if real(&bin) => Ok(bin),
        Err(error)
            if matches!(
                error.raw_os_error().map(Errno::from_raw_os_error),
                Some(Errno::NOSPC | Errno::IO | Errno::ROFS)
            ) =>
        {
            Err(error.into())
        }
        _ => Err(Fault::NoTrash),
    }
}

/// `.Trash` at the top of a disk counts only if it is a real folder with the sticky bit.
fn shared_bin(top: &Path) -> Option<Bin> {
    let shared = top.join(".Trash");
    let meta = fs::symlink_metadata(&shared).ok()?;
    (meta.is_dir() && meta.mode() & 0o1000 != 0).then(|| Bin {
        folder: shared.join(person::user().to_string()),
        top: Some(top.to_path_buf()),
    })
}

/// The top folder of the disk that `folder` is on.
fn top_of(folder: &Path) -> Result<PathBuf, Fault> {
    let mount = |path: &Path| {
        let flags = rustix::fs::StatxFlags::MNT_ID;
        let nothing = rustix::fs::AtFlags::empty();
        rustix::fs::statx(rustix::fs::CWD, path, nothing, flags)
            .map(|stat| (stat.stx_mnt_id, stat.stx_dev_major, stat.stx_dev_minor))
    };
    let ours = mount(folder)?;
    let mut top = folder;
    while let Some(parent) = top.parent() {
        if mount(parent)? != ours {
            break;
        }
        top = parent;
    }
    Ok(top.to_path_buf())
}

/// The top folders of all disks.
fn tops() -> Vec<PathBuf> {
    // Not the system's own, which aren't disks.
    let made_up = [
        "proc",
        "sysfs",
        "cgroup2",
        "devpts",
        "devtmpfs",
        "mqueue",
        "autofs",
        "debugfs",
        "tracefs",
        "securityfs",
        "pstore",
        "bpf",
        "configfs",
        "fusectl",
        "hugetlbfs",
        "efivarfs",
        "selinuxfs",
        "binfmt_misc",
        "nsfs",
    ];
    let mut tops: Vec<PathBuf> = sys::mounts()
        .unwrap_or_default()
        .into_iter()
        .filter(|mount| !made_up.contains(&&*mount.kind))
        .map(|mount| mount.at)
        .collect();
    tops.sort();
    tops.dedup();
    tops
}

/// As in web addresses: `ž` is `%C5%BE`.
pub(crate) fn encode(path: &[u8]) -> String {
    let mut text = String::with_capacity(path.len());
    for &byte in path {
        if byte.is_ascii_alphanumeric() || b"/-_.~".contains(&byte) {
            text.push(byte as char);
        } else {
            text.push_str(&format!("%{byte:02X}"));
        }
    }
    text
}

pub(crate) fn decode(text: &[u8]) -> Option<OsString> {
    let mut path = Vec::with_capacity(text.len());
    let mut rest = text;
    while let Some((&byte, after)) = rest.split_first() {
        rest = after;
        if byte == b'%' {
            let code = std::str::from_utf8(after.get(..2)?).ok()?;
            path.push(u8::from_str_radix(code, 16).ok()?);
            rest = &after[2..];
        } else {
            path.push(byte);
        }
    }
    (!path.is_empty() && !path.contains(&0)).then(|| OsString::from_vec(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_written_as_in_web_addresses() {
        let path = "/home/žofie/Moje věci/100% (2).txt";
        let text = encode(path.as_bytes());
        assert_eq!(
            text,
            "/home/%C5%BEofie/Moje%20v%C4%9Bci/100%25%20%282%29.txt"
        );
        assert_eq!(decode(text.as_bytes()).unwrap(), path);
        assert_eq!(decode(b"a%0"), None);
        assert_eq!(decode(b"a%00b"), None);
    }

    /// The trash is emptied between the note and the thing: its folders are other ones then.
    #[test]
    fn emptied_on_the_way() {
        let at = std::env::temp_dir().join(format!("porcelain-way-{}", std::process::id()));
        let _ = fs::remove_dir_all(&at);
        let bin = Bin {
            folder: at.join("Trash"),
            top: None,
        };
        bin.make().unwrap();
        let thing = at.join("a.txt");
        fs::write(&thing, "a").unwrap();
        let tries = std::cell::Cell::new(0);
        let emptied = |times: usize| {
            let (tries, folder) = (&tries, &bin.folder);
            move |from: &Path, to: &Path| {
                tries.set(tries.get() + 1);
                if tries.get() <= times {
                    fs::remove_dir_all(folder)?;
                }
                sys::place(from, to)
            }
        };
        let name = OsStr::new("a.txt");
        let one = bin.take(&thing, name, false, emptied(2)).unwrap();
        assert_eq!(tries.get(), 3);
        assert_eq!(fs::read(&one.item).unwrap(), b"a");
        assert_eq!(bin.read(&one.item).from.as_deref(), Some(&*thing));
        // It has an end, and nothing is lost.
        fs::write(&thing, "b").unwrap();
        tries.set(0);
        let result = bin.take(&thing, name, false, emptied(usize::MAX));
        assert!(matches!(result, Err(Fault::Gone)), "{result:?}");
        assert_eq!(tries.get(), TRIES);
        assert_eq!(fs::read(&thing).unwrap(), b"b");
        // Nobody waits for what isn't there, or for a disk that says so for no reason.
        bin.make().unwrap();
        for there in [true, false] {
            tries.set(0);
            let no = |_: &Path, _: &Path| {
                tries.set(tries.get() + 1);
                Err(Errno::NOENT.into())
            };
            if !there {
                fs::remove_file(&thing).unwrap();
            }
            let result = bin.take(&thing, name, false, no);
            assert!(matches!(result, Err(Fault::Gone)), "{result:?}");
            assert_eq!(tries.get(), 1);
        }
        assert_eq!(fs::read_dir(bin.folder.join("info")).unwrap().count(), 0);
        fs::remove_dir_all(&at).unwrap();
    }
}
