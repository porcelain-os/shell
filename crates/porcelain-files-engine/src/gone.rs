//! Deleting for good, so that nobody has to wait for it.
//!
//! What goes is first moved aside, inside the same trash: if it is all of it, that is one step,
//! however much there is. From then on the trash is empty for everyone, and what is aside is
//! removed file by file. If that is stopped, what is left goes back into the trash with its notes.
//! If it is cut off, because the power went or the program was killed, [`leftovers`] finds it the
//! next time.

use std::collections::{HashMap, HashSet};
use std::ffi::{CString, OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rustix::fs::{
    AtFlags, CWD, Dir, FlockOperation, RenameFlags, flock, renameat, renameat_with, unlinkat,
};
use rustix::io::Errno;

use crate::job::Teller;
use crate::list::askers;
use crate::person;
use crate::trash::{self, INFO, Trashed, bins};
use crate::{Control, Fault, Phase, Problem, Report, Step, Talk, name, sys};

/// Everything in these is to be deleted.
const GONE: &str = ".porcelain-gone-";
/// Everything in these belongs back in the trash: nobody looked yet at what came along.
const SORTING: &str = ".porcelain-sorting-";
/// Another program writes the note first, and then moves the thing. By then it did.
const SOON: Duration = Duration::from_secs(60); // not a design value
/// So many folders are counted by one thread.
const FEW: usize = 64;

/// Deletes these for good. There is no way back, but it can be stopped: then what is still there
/// is in the trash again.
pub fn delete_all(trashed: &[Trashed], control: &Control, talk: &mut dyn Talk) -> Report {
    let mut report = Report::default();
    let mut teller = Teller::new(control, talk);
    // Each disk has a trash of its own.
    let mut bins: Vec<(&Path, Vec<&Trashed>)> = Vec::new();
    let mut at: HashMap<&Path, usize> = HashMap::new();
    for one in trashed {
        let Some(bin) = one.item.parent().and_then(Path::parent) else {
            continue;
        };
        let at = *at.entry(bin).or_insert_with(|| {
            bins.push((bin, Vec::new()));
            bins.len() - 1
        });
        bins[at].1.push(one);
    }
    let mut asides: Vec<Aside> = Vec::new();
    let mut in_place = Vec::new();
    for (bin, all) in bins {
        match Aside::take(bin, &all, control, &mut report) {
            Ok(aside) => asides.push(aside),
            Err(Fault::Stopped) => {
                report.ended = Some(Fault::Stopped);
                break;
            }
            // Full, or in some other way not as it should be. Then right where it is.
            Err(_) => in_place.extend(all),
        }
    }
    if report.ended.is_none() {
        let left = in_place.iter().map(|one| one.item.clone()).collect();
        remove_all(&mut asides, left, &mut teller, &mut report);
    } else {
        asides.iter_mut().for_each(Aside::back);
    }
    if report.ended.is_none() {
        for one in in_place {
            match remove_here(one, &mut teller) {
                Err(fault @ (Fault::Stopped | Fault::DiskGone | Fault::ReadOnly)) => {
                    report.ended = Some(fault);
                    break;
                }
                Err(fault) => report.problems.push(problem(one, fault)),
                Ok(()) => {}
            }
        }
    }
    report
}

/// Deletes these for good from where they are, by way of the trash: what is cut off by a power cut
/// is found there. Where there is no trash it is right there. If it is stopped, or something can't
/// be deleted, what is still there goes back to its place.
pub fn delete(paths: &[PathBuf], control: &Control, talk: &mut dyn Talk) -> Report {
    let moved = trash::trash_all_near(paths, control, talk);
    let steps = moved.done.steps.into_iter();
    let trashed: Vec<Trashed> = steps
        .filter_map(|step| match step {
            Step::Trashed(one) => Some(one),
            _ => None,
        })
        .collect();
    let (no_trash, mut problems): (Vec<_>, Vec<_>) = moved
        .problems
        .into_iter()
        .partition(|problem| matches!(problem.fault, Fault::NoTrash));
    let mut report = Report {
        ended: moved.ended,
        ..Default::default()
    };
    if report.ended.is_none() {
        report = delete_all(&trashed, control, talk);
    }
    for one in &trashed {
        let is_left = |path: &Path| fs::symlink_metadata(path).is_ok();
        if is_left(&one.item)
            && is_left(&one.info)
            && let Err(fault) = trash::restore(one)
        {
            report.problems.push(problem(one, fault));
        }
    }
    problems.append(&mut report.problems);
    report.problems = problems;
    let mut teller = Teller::new(control, talk);
    teller.phase(Phase::Working);
    for Problem { path, .. } in no_trash {
        if report.ended.is_some() {
            break;
        }
        let gone = teller
            .check()
            .and_then(|()| sys::remove_with(&path, &mut || teller.did_one()));
        match gone {
            Err(fault @ (Fault::Stopped | Fault::DiskGone | Fault::ReadOnly)) => {
                report.ended = Some(fault);
            }
            Err(fault) => report.problems.push(Problem { path, fault }),
            Ok(()) => {}
        }
    }
    report
}

/// What was cut off in the middle of being deleted, on all disks, for [`finish`]. What only just
/// began goes back to the trash here.
pub fn leftovers() -> Vec<PathBuf> {
    let mut left = Vec::new();
    for bin in bins() {
        for entry in fs::read_dir(&bin).into_iter().flatten().flatten() {
            let name = entry.file_name();
            let is = |mark: &str| name.as_bytes().starts_with(mark.as_bytes());
            if is(GONE) {
                // Whoever deletes it now is still here.
                if let Ok(aside) = Aside::open(&bin, entry.path()) {
                    aside.fetch_notes();
                    left.push(entry.path());
                }
            } else if is(SORTING)
                && let Ok(mut aside) = Aside::open(&bin, entry.path())
            {
                aside.fetch_notes();
                aside.back();
            }
        }
    }
    left
}

/// Deletes what [`leftovers`] found.
pub fn finish(left: &[PathBuf], control: &Control, talk: &mut dyn Talk) -> Report {
    let mut report = Report::default();
    let mut teller = Teller::new(control, talk);
    let open = |path: &PathBuf| Aside::open(path.parent()?, path.clone()).ok();
    let mut asides: Vec<_> = left.iter().filter_map(open).collect();
    remove_all(&mut asides, Vec::new(), &mut teller, &mut report);
    report
}

fn problem(one: &Trashed, fault: Fault) -> Problem {
    Problem {
        path: one.from.clone().unwrap_or_else(|| one.item.clone()),
        fault,
    }
}

/// Counts first, so that it is known how far it is, and then removes.
fn remove_all(asides: &mut [Aside], more: Vec<PathBuf>, teller: &mut Teller, report: &mut Report) {
    // The trash is empty by now: whoever shows it should look.
    teller.tell();
    let folders = asides.iter().map(Aside::files).chain(more.iter().cloned());
    let result = count(folders.collect(), teller.control).and_then(|all| {
        // The folders that hold them aren't theirs.
        teller.now.all_items = all.saturating_sub(asides.len() as u64);
        teller.phase(Phase::Working);
        asides
            .iter_mut()
            .try_for_each(|aside| aside.remove(teller, report))
    });
    if let Err(fault) = result {
        report.ended = Some(fault);
    }
    for aside in asides {
        aside.back();
    }
}

/// How many files and folders these are. Those that can't be read count as one.
fn count(folders: Vec<PathBuf>, control: &Control) -> Result<u64, Fault> {
    let threads = folders.first().map_or(1, |first| askers(first));
    let mut all = folders.len() as u64;
    let mut level = folders;
    // One level after the other. Most of it is waiting for the disk, folder by folder.
    while !level.is_empty() {
        let share = level.len().div_ceil(threads).max(FEW);
        let counted = thread::scope(|scope| {
            let shares = level.chunks(share);
            let shares = shares.map(|share| scope.spawn(move || count_in(share, control)));
            let shares: Vec<_> = shares.collect();
            let shares = shares.into_iter().map(|share| share.join());
            shares
                .map(|share| share.expect("counting doesn't panic"))
                .collect::<Result<Vec<_>, _>>()
        })?;
        level = Vec::new();
        for (count, mut inside) in counted {
            all += count;
            level.append(&mut inside);
        }
    }
    Ok(all)
}

/// How much is right in these folders, and the folders among that.
fn count_in(folders: &[PathBuf], control: &Control) -> Result<(u64, Vec<PathBuf>), Fault> {
    let (mut count, mut inside) = (0, Vec::new());
    for folder in folders {
        control.check()?;
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            count += 1;
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                inside.push(entry.path());
            }
            if count % 1024 == 0 {
                control.check()?;
            }
        }
    }
    Ok((count, inside))
}

/// Without moving it first.
fn remove_here(one: &Trashed, teller: &mut Teller) -> Result<(), Fault> {
    teller.check()?;
    sys::remove_with(&one.item, &mut || teller.did_one())?;
    match fs::remove_file(&one.info) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}

fn note_of(name: &OsStr) -> OsString {
    [name, OsStr::new(INFO)].into_iter().collect()
}

/// A folder in the trash that nobody shows, with `files` and `info` in it like the trash itself.
struct Aside {
    bin: PathBuf,
    folder: PathBuf,
    /// If it was the whole trash: the names of what is to go. Another program that was just moving
    /// something there can be so late that it still lands in here.
    ours: Option<HashSet<OsString>>,
    /// The notes that went back without a thing, which is about to follow.
    waiting: HashSet<OsString>,
    /// Locked for as long as we are here.
    #[expect(dead_code, reason = "closing it lets go")]
    lock: File,
}

impl Aside {
    fn files(&self) -> PathBuf {
        self.folder.join("files")
    }

    fn info(&self) -> PathBuf {
        self.folder.join("info")
    }

    fn open(bin: &Path, folder: PathBuf) -> Result<Self, Fault> {
        let lock = OpenOptions::new()
            .read(true)
            // Never through a link, which could lead anywhere.
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(&folder)?;
        flock(&lock, FlockOperation::NonBlockingLockExclusive)?;
        Ok(Self {
            bin: bin.to_path_buf(),
            folder,
            ours: None,
            waiting: HashSet::new(),
            lock,
        })
    }

    fn new(bin: &Path, mark: &str) -> Result<Self, Fault> {
        static COUNT: AtomicU64 = AtomicU64::new(0);
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos() as u64;
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let ours = format!("{mark}{:x}-{time:x}-{count:x}", std::process::id());
        let folder = bin.join(ours);
        person::make_folder(&folder)?;
        let aside = Self::open(bin, folder)?;
        for part in [aside.files(), aside.info()] {
            if let Err(error) = person::make_folder(&part) {
                aside.close();
                return Err(error.into());
            }
        }
        Ok(aside)
    }

    /// The note of what was moved last, if we were cut off right before it could follow.
    fn fetch_notes(&self) {
        let when = |path: &Path| fs::symlink_metadata(path)?.modified();
        let Ok(last) = when(&self.files()) else {
            return;
        };
        for entry in fs::read_dir(self.files()).into_iter().flatten().flatten() {
            let name = entry.file_name();
            let note = note_of(&name);
            let (from, to) = (self.bin.join("info").join(&note), self.info().join(&note));
            let there = |path: &Path| fs::symlink_metadata(path).is_ok();
            // A later one belongs to something new.
            let is_its = when(&from).is_ok_and(|when| when <= last);
            if is_its && !there(&to) && !there(&self.bin.join("files").join(&name)) {
                let _ = sys::place(&from, &to);
            }
        }
    }

    /// Only if nothing is in it anymore but notes.
    fn close(&self) {
        let gone = |error: &io::Error| error.kind() == io::ErrorKind::NotFound;
        if fs::remove_dir(self.files()).as_ref().err().is_none_or(gone) {
            let _ = sys::remove_inside(&self.info(), &mut || Ok(()));
            let _ = fs::remove_dir(&self.folder);
        }
    }

    /// Moves all these aside. What has to stay is in the report.
    fn take(
        bin: &Path,
        all: &[&Trashed],
        control: &Control,
        report: &mut Report,
    ) -> Result<Self, Fault> {
        control.check()?;
        let files = bin.join("files");
        if !fs::symlink_metadata(&files)?.is_dir() {
            return Err(Fault::NoTrash);
        }
        // What is on a disk that is open in there would go, too.
        let blocked = sys::disks_in(&files)?;
        let mut ours: HashSet<&OsStr> = HashSet::with_capacity(all.len());
        let mut stay = Vec::new();
        for one in all {
            let name = one.item.file_name().unwrap_or_default();
            if blocked.contains(name) {
                stay.push(problem(one, Fault::DiskInside));
            } else {
                ours.insert(name);
            }
        }
        let is_all = blocked.is_empty()
            && fs::read_dir(&files)?
                .all(|entry| entry.is_ok_and(|entry| ours.contains(&*entry.file_name())));
        if is_all && let Ok(aside) = Self::take_whole(bin, &ours) {
            return Ok(aside);
        }
        let mut aside = Self::new(bin, GONE)?;
        for name in ours {
            if let Err(fault) = control.check() {
                aside.back();
                return Err(fault);
            }
            match sys::with_the_right(&files.join(name), |from| {
                Ok(renameat(CWD, from, CWD, aside.files().join(name))?)
            }) {
                Ok(()) => {
                    let note = note_of(name);
                    let from = bin.join("info").join(&note);
                    let _ = renameat(CWD, from, CWD, aside.info().join(note));
                }
                // Someone else was faster.
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => {
                    let fault = match Errno::from_io_error(&error) {
                        Some(Errno::BUSY) => Fault::DiskInside,
                        _ => error.into(),
                    };
                    stay.push(Problem {
                        path: files.join(name),
                        fault,
                    });
                }
            }
        }
        report.problems.append(&mut stay);
        Ok(aside)
    }

    /// The whole trash in one step. What came since it was looked at goes back.
    fn take_whole(bin: &Path, ours: &HashSet<&OsStr>) -> Result<Self, Fault> {
        let mut aside = Self::new(bin, SORTING)?;
        let result = aside.sort_whole(ours);
        if result.is_err() {
            aside.back();
        }
        result.map(|()| aside)
    }

    fn sort_whole(&mut self, ours: &HashSet<&OsStr>) -> Result<(), Fault> {
        let bin = self.bin.clone();
        swap(&bin.join("files"), &self.files())?;
        // Without any notes there may be no such folder.
        match swap(&bin.join("info"), &self.info()) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            result => result?,
        }
        for entry in fs::read_dir(self.files())? {
            let name = entry?.file_name();
            if !ours.contains(&*name) {
                self.put_back(&name, &self.info())?;
            }
        }
        self.ours = Some(ours.iter().map(|&name| name.to_owned()).collect());
        self.notes_back()?;
        // From here on it doesn't go back by itself.
        self.mark(SORTING, GONE)
    }

    fn is_ours(&self, name: &OsStr) -> bool {
        self.ours.as_ref().is_none_or(|ours| ours.contains(name))
    }

    /// The notes of what isn't ours.
    fn notes_back(&mut self) -> Result<(), Fault> {
        for entry in fs::read_dir(self.info())?.flatten() {
            let note = entry.file_name();
            let name = note.as_bytes().strip_suffix(INFO.as_bytes());
            let name = OsStr::from_bytes(name.unwrap_or_default());
            if self.is_ours(name) {
                continue;
            }
            // Its thing came after us, or is about to.
            let new = || {
                let meta = entry.metadata().ok()?;
                Some(
                    meta.modified()
                        .ok()?
                        .elapsed()
                        .map_or(true, |age| age < SOON),
                )
            };
            let there = self.bin.join("files").join(name).symlink_metadata().is_ok();
            if (there || new() == Some(true))
                && sys::place(&entry.path(), &self.bin.join("info").join(&note)).is_ok()
                && !there
            {
                self.waiting.insert(name.to_owned());
            }
        }
        Ok(())
    }

    /// What is to happen with it, if we don't get to.
    fn mark(&mut self, old: &str, new: &str) -> Result<(), Fault> {
        let name = self.folder.file_name().unwrap_or_default().as_bytes();
        if let Some(ours) = name.strip_prefix(old.as_bytes()) {
            let name = [new.as_bytes(), ours].concat();
            let folder = self.bin.join(OsStr::from_bytes(&name));
            fs::rename(&self.folder, &folder)?;
            self.folder = folder;
        }
        Ok(())
    }

    /// Removes all that is ours. What can't be removed stays, and is in the report.
    fn remove(&mut self, teller: &mut Teller, report: &mut Report) -> Result<(), Fault> {
        self.remove_listed(teller, report, |files| {
            let list = Dir::read_from(files)?;
            Ok(list.map(|entry| Ok(entry?.file_name().to_owned())))
        })
    }

    /// `list` says what is in a folder. It isn't believed: each name is removed once and put back
    /// once at most, so this ends even if the disk goes on about what is gone.
    fn remove_listed<L: Iterator<Item = io::Result<CString>>>(
        &mut self,
        teller: &mut Teller,
        report: &mut Report,
        list: impl Fn(&File) -> io::Result<L>,
    ) -> Result<(), Fault> {
        let files = match File::open(self.files()) {
            // Cut off when it was already empty, or not even filled yet.
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            files => files?,
        };
        match person::make_folder(&self.info()) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            made => made?,
        }
        let info = File::open(self.info())?;
        // Removed. If something has that name again, it came later.
        let mut gone: HashSet<CString> = HashSet::new();
        // Put back, or it can't be.
        let mut done: HashSet<CString> = HashSet::new();
        let mut stuck = false;
        // Some disks leave a few out of a big folder's list while others go from it.
        loop {
            let (mut some, mut again) = (false, 0);
            for entry in list(&files)? {
                let name = &*entry?;
                if name == c"." || name == c".." {
                    continue;
                }
                teller.control.check()?;
                if done.contains(name) {
                    again += 1;
                    // More than there can be: this list has no end.
                    if again > done.len() {
                        break;
                    }
                    continue;
                }
                let known = OsStr::from_bytes(name.to_bytes());
                if gone.contains(name) || !self.is_ours(known) {
                    // If it can't now, it can the next time.
                    some |= self.put_back(known, &self.info()).is_ok();
                    done.insert(name.to_owned());
                    continue;
                }
                let result = match unlinkat(&files, name, AtFlags::empty()) {
                    Ok(()) => teller.did_one(),
                    Err(Errno::NOENT) => Ok(()),
                    // Linux says the one, others may say the other.
                    Err(Errno::ISDIR | Errno::PERM | Errno::ACCESS) => {
                        let path = self.files().join(OsStr::from_bytes(name.to_bytes()));
                        sys::remove_inside(&path, &mut || teller.did_one())
                    }
                    Err(error) => Err(error.into()),
                };
                let note = [name.to_bytes(), INFO.as_bytes()].concat();
                match result {
                    Err(fault @ (Fault::Stopped | Fault::DiskGone | Fault::ReadOnly)) => {
                        // It may have been the last thing that just went.
                        if self.has(name) == Some(false) {
                            let _ = unlinkat(&info, &*OsString::from_vec(note), AtFlags::empty());
                        }
                        return Err(fault);
                    }
                    Err(fault) => {
                        let path = self.bin.join("files").join(known);
                        report.problems.push(Problem { path, fault });
                        done.insert(name.to_owned());
                        stuck = true;
                    }
                    Ok(()) => {
                        some = true;
                        gone.insert(name.to_owned());
                        let _ = unlinkat(&info, &*OsString::from_vec(note), AtFlags::empty());
                    }
                }
            }
            if !some {
                break;
            }
        }
        self.notes_back()?;
        // Notes without a thing.
        if !stuck && fs::read_dir(self.files())?.next().is_none() {
            sys::remove_inside(&self.info(), &mut || teller.control.check())?;
        }
        Ok(())
    }

    fn has(&self, name: &std::ffi::CStr) -> Option<bool> {
        let path = self.files().join(OsStr::from_bytes(name.to_bytes()));
        match fs::symlink_metadata(path) {
            Ok(_) => Some(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Some(false),
            Err(_) => None,
        }
    }

    /// All that is still in it goes back to the trash, and then it is gone.
    fn back(&mut self) {
        // What can't go back now does the next time. It isn't deleted then.
        let _ = self.mark(GONE, SORTING);
        let (info, files) = (self.bin.join("info"), self.bin.join("files"));
        // In one step each, if nothing else is there by now: only an empty folder can be replaced.
        // The notes first, as they take the names.
        let any = fs::read_dir(self.files()).is_ok_and(|mut all| all.next().is_some());
        let went = any && fs::rename(self.info(), &info).is_ok();
        if !(went && fs::rename(self.files(), &files).is_ok()) {
            let notes = if went { info } else { self.info() };
            let left = fs::read_dir(self.files()).into_iter().flatten().flatten();
            for name in left.map(|entry| entry.file_name()).collect::<Vec<_>>() {
                let _ = self.put_back(&name, &notes);
            }
        }
        self.close();
    }

    /// The note first, as it takes the name, then the thing. `notes` is where the notes are.
    fn put_back(&self, name: &OsStr, notes: &Path) -> Result<(), Fault> {
        let from = self.files().join(name);
        let is_dir = fs::symlink_metadata(&from)?.is_dir();
        let note = notes.join(note_of(name));
        let noted = fs::symlink_metadata(&note).is_ok();
        let short = name::cut(name.as_bytes(), name::LONGEST - INFO.len() - 8);
        let same = [name.to_owned()].into_iter();
        let numbered = name::numbered(OsStr::from_bytes(short), is_dir).skip(1);
        for new in same.chain(numbered) {
            let to = self.bin.join("info").join(note_of(&new));
            // Another program has the name, and moves its thing there any moment.
            let is_its = self.waiting.contains(&new);
            if !noted && !is_its && fs::symlink_metadata(&to).is_ok() {
                continue;
            }
            if noted && to != note {
                match sys::place(&note, &to) {
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                    result => result?,
                }
            }
            let to_files = self.bin.join("files").join(&new);
            match sys::with_the_right(&from, |from| sys::place(from, &to_files)) {
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    if noted && to != note {
                        fs::rename(&to, &note)?;
                    }
                }
                result => return Ok(result?),
            }
        }
        unreachable!("the numbers don't end")
    }
}

/// Each gets the other's place.
fn swap(one: &Path, empty: &Path) -> io::Result<()> {
    match renameat_with(CWD, one, CWD, empty, RenameFlags::EXCHANGE) {
        // Some disks don't know how.
        Err(Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP) => {
            fs::rename(one, empty)?;
            match person::make_folder(one) {
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
                made => made,
            }
        }
        result => Ok(result?),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Quiet;

    /// Another program looked up the trash right before it was moved aside, and only then puts its
    /// thing there. Some disks don't even show it to who began to look before.
    #[test]
    fn who_comes_too_late_stays() {
        let bin = std::env::temp_dir().join(format!("porcelain-late-{}", std::process::id()));
        let _ = fs::remove_dir_all(&bin);
        for part in ["files", "info"] {
            fs::create_dir_all(bin.join(part)).unwrap();
        }
        let thing = |at: &Path, name: &str| fs::write(at.join("files").join(name), name).unwrap();
        let note = |at: &Path, name: &str| {
            fs::write(at.join("info").join(format!("{name}.trashinfo")), name).unwrap();
        };
        for name in ["one", "two"] {
            note(&bin, name);
            thing(&bin, name);
        }
        // Its note is here in time.
        note(&bin, "a bit late");
        let ours = HashSet::from(["one", "two"].map(OsStr::new));
        let mut aside = Aside::take_whole(&bin, &ours).unwrap();
        thing(&aside.folder, "a bit late");
        // Nothing of this one is.
        note(&aside.folder, "late");
        thing(&aside.folder, "late");
        // And of this one only the note is late.
        note(&aside.folder, "half");
        thing(&bin, "half");

        let control = Control::new();
        let mut quiet = Quiet;
        let mut teller = Teller::new(&control, &mut quiet);
        let mut report = Report::default();
        aside.remove(&mut teller, &mut report).unwrap();
        aside.back();
        assert!(report.problems.is_empty(), "{:?}", report.problems);

        let list = |part: &str| {
            let all = fs::read_dir(bin.join(part)).unwrap();
            let mut all: Vec<_> = all.map(|one| one.unwrap().file_name()).collect();
            all.sort();
            all
        };
        assert_eq!(list("files"), ["a bit late", "half", "late"]);
        let notes = ["a bit late.trashinfo", "half.trashinfo", "late.trashinfo"];
        assert_eq!(list("info"), notes);
        assert_eq!(list("").len(), 2, "nothing is left aside");
        fs::remove_dir_all(&bin).unwrap();
    }

    /// The disk goes on listing what is gone, again and again.
    #[test]
    fn a_list_without_an_end() {
        let bin = std::env::temp_dir().join(format!("porcelain-list-{}", std::process::id()));
        let _ = fs::remove_dir_all(&bin);
        for part in ["files", "info"] {
            fs::create_dir_all(bin.join(part)).unwrap();
        }
        let put = |at: &Path, name: &str, text: &str| {
            fs::write(at.join("files").join(name), text).unwrap();
            fs::write(at.join("info").join(format!("{name}.trashinfo")), text).unwrap();
        };
        put(&bin, "one", "old");
        put(&bin, "two", "old");
        let ours = HashSet::from(["one", "two"].map(OsStr::new));
        let mut aside = Aside::take_whole(&bin, &ours).unwrap();
        put(&aside.folder, "late", "new");

        let control = Control::new();
        let mut quiet = Quiet;
        let mut teller = Teller::new(&control, &mut quiet);
        let mut report = Report::default();
        let (folder, asked) = (aside.folder.clone(), std::cell::Cell::new(0));
        let list = |_: &File| {
            asked.set(asked.get() + 1);
            assert!(asked.get() < 10, "it has to end");
            // Something else gets a name that was just deleted.
            if asked.get() == 2 {
                put(&folder, "one", "new");
            }
            let names = [c".", c"one", c"two", c"late", c"never there"];
            let mut left = 1000;
            Ok(names.into_iter().cycle().map(move |name| {
                left -= 1;
                assert!(left > 0, "it has to end");
                Ok(name.to_owned())
            }))
        };
        aside.remove_listed(&mut teller, &mut report, list).unwrap();
        aside.back();
        assert!(report.problems.is_empty(), "{:?}", report.problems);
        let mut left: Vec<_> = fs::read_dir(bin.join("files"))
            .unwrap()
            .map(|one| one.unwrap().path())
            .collect();
        left.sort();
        let left: Vec<_> = left.iter().map(|one| fs::read(one).unwrap()).collect();
        assert_eq!(left, [b"new", b"new"], "only what came later stays");
        assert_eq!(fs::read_dir(bin.join("info")).unwrap().count(), 2);
        assert_eq!(fs::read_dir(&bin).unwrap().count(), 2);
        fs::remove_dir_all(&bin).unwrap();
    }
}
