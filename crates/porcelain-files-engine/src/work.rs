//! Copying, moving and renaming, with all that can get in the way.

use std::ffi::OsStr;
use std::fs::{self, File, Metadata};
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

use rustix::io::Errno;

use crate::copy::{Copier, Taken, remove_taken, unchanged};
use crate::job::Teller;
use crate::parts::Parts;
use crate::person::{self, Owner};
use crate::space::Space;
use crate::sys::{self, Id, Mark};
use crate::{
    Clash, Control, Done, Fault, OnClash, OnProblem, Phase, Problem, Report, Step, Talk, name,
    trash,
};

/// Copies things into a folder.
pub fn copy(from: &[PathBuf], into: &Path, control: &Control, talk: &mut dyn Talk) -> Report {
    run(from, into, false, control, talk)
}

/// Moves things into a folder.
pub fn move_to(from: &[PathBuf], into: &Path, control: &Control, talk: &mut dyn Talk) -> Report {
    run(from, into, true, control, talk)
}

/// Gives something a new name, where it is.
pub fn rename(path: &Path, new: &OsStr) -> Result<Done, Fault> {
    name::check(new)?;
    let to = path.with_file_name(new);
    if path == to {
        return Ok(Done::default());
    }
    let (id, mark) = (Id::at(path)?, Mark::at(path)?);
    match sys::place(path, &to) {
        // "photo" to "Photo", on a stick that takes both for the same.
        Err(error)
            if is_taken(&error) && only_case(path, &to) && Id::at(&to).is_ok_and(|to| to == id) =>
        {
            change_case(path, &to)?;
        }
        Err(error) if Errno::from_io_error(&error) == Some(Errno::INVAL) => {
            return Err(Fault::BadName);
        }
        result => result?,
    }
    person::placed(&to);
    Ok(Done::one(Step::Moved {
        from: path.to_path_buf(),
        to,
        mark,
    }))
}

/// A new, empty folder. A taken name gets a number.
pub fn new_folder(folder: &Path, name: &OsStr) -> Result<(PathBuf, Done), Fault> {
    name::check(name)?;
    for name in name::numbered(name, true) {
        let path = folder.join(name);
        match fs::create_dir(&path) {
            Err(error) if is_taken(&error) => continue,
            result => result?,
        }
        person::like_its_folder(&path);
        let step = Step::Made {
            path: path.clone(),
            mark: Mark::at(&path)?,
        };
        return Ok((path, Done::one(step)));
    }
    unreachable!("the numbers don't end")
}

/// The disk sees no difference between the names, so it goes over a third one. Not a hidden one:
/// it has to be found if this is cut off.
fn change_case(path: &Path, to: &Path) -> Result<(), Fault> {
    let folder = path.parent().ok_or(Fault::BadName)?;
    let name = to.file_name().ok_or(Fault::BadName)?;
    for between in name::numbered(name, false).skip(1) {
        let between = folder.join(between);
        match sys::place(path, &between) {
            Err(error) if is_taken(&error) => continue,
            result => result?,
        }
        return sys::place(&between, to).map_err(|error| {
            let _ = sys::place(&between, path);
            error.into()
        });
    }
    unreachable!("the numbers don't end")
}

fn only_case(one: &Path, other: &Path) -> bool {
    let low = |path: &Path| path.to_string_lossy().to_lowercase();
    low(one) == low(other)
}

fn is_taken(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::AlreadyExists
}

fn run(
    from: &[PathBuf],
    into: &Path,
    moves: bool,
    control: &Control,
    talk: &mut dyn Talk,
) -> Report {
    let mut work = match Work::new(into, control, talk) {
        Ok(work) => work,
        Err(fault) => {
            return Report {
                ended: Some(fault),
                ..Report::default()
            };
        }
    };
    let from = outermost(from);
    let mut result = work.count(&from, moves);
    if result.is_ok() {
        work.teller.phase(Phase::Working);
        result = from
            .iter()
            .try_for_each(|path| work.ask_through(path, into, moves));
    }
    work.finish(result.err())
}

/// Without what is there twice, or in another one that goes along anyway.
fn outermost(paths: &[PathBuf]) -> Vec<PathBuf> {
    let all: std::collections::HashSet<_> = paths.iter().map(PathBuf::as_path).collect();
    let mut seen = std::collections::HashSet::new();
    paths
        .iter()
        .filter(|path| !path.ancestors().skip(1).any(|outer| all.contains(outer)))
        .filter(|path| seen.insert(path.as_path()))
        .cloned()
        .collect()
}

/// What is left to do once the other disk really has everything.
enum Later {
    Remove {
        from: PathBuf,
        taken: Taken,
        /// Which step placed it. It says "made" until the original is gone.
        step: usize,
    },
    /// A folder whose things went into another one.
    RemoveFolder { path: PathBuf, mode: u32 },
}

/// How the name was asked for.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Way {
    Number,
    Replace,
}

pub(crate) struct Work<'a> {
    pub teller: Teller<'a>,
    pub report: Report,
    parts: Parts,
    space: Space,
    /// The folder everything goes to, open, so that the disk can say if it lost something.
    disk: File,
    device: u64,
    shares: bool,
    /// The disk can leave out empty stretches.
    leaves_out: bool,
    /// The disk has to say that it has everything before this ends.
    sync: bool,
    later: Vec<Later>,
}

impl<'a> Work<'a> {
    pub fn new(into: &Path, control: &'a Control, talk: &'a mut dyn Talk) -> Result<Self, Fault> {
        let disk = File::open(into)?;
        let meta = disk.metadata()?;
        if !meta.is_dir() {
            return Err(Fault::NotAFile);
        }
        Ok(Self {
            teller: Teller::new(control, talk),
            report: Report::default(),
            parts: Parts::new(),
            space: Space::on(into)?,
            leaves_out: sys::leaves_out(&disk),
            disk,
            device: meta.dev(),
            shares: true,
            sync: false,
            later: Vec::new(),
        })
    }

    /// How much there is. A move on the same disk is one step however much it is.
    pub fn count(&mut self, from: &[PathBuf], moves: bool) -> Result<(), Fault> {
        for path in from {
            let mut waiting = vec![path.clone()];
            while let Some(path) = waiting.pop() {
                // What can't be read is asked about when its turn comes.
                let Ok(meta) = fs::symlink_metadata(&path) else {
                    continue;
                };
                self.teller.now.all_items += 1;
                if moves && meta.dev() == self.device {
                    continue;
                }
                self.teller.check()?;
                if meta.is_file() {
                    self.teller.now.all_bytes += meta.len();
                    if self.leaves_out {
                        self.teller.now.all_empty += sys::empty(&meta);
                    }
                } else if meta.is_dir()
                    && let Ok(entries) = fs::read_dir(&path)
                {
                    waiting.extend(entries.flatten().map(|entry| entry.path()));
                }
            }
        }
        Ok(())
    }

    /// One thing, and asks what to do when it doesn't work.
    fn ask_through(&mut self, from: &Path, into: &Path, moves: bool) -> Result<(), Fault> {
        loop {
            let fault = match self.one(from, into, moves) {
                Ok(()) => return Ok(()),
                Err(fault) if fault.ends_all() => return Err(fault),
                Err(fault) => fault,
            };
            let problem = Problem {
                path: from.to_path_buf(),
                fault,
            };
            match self.teller.talk.problem(&problem) {
                OnProblem::TryAgain => continue,
                OnProblem::Stop => return Err(Fault::Stopped),
                OnProblem::Skip => {}
            }
            self.report.problems.push(problem);
            return Ok(());
        }
    }

    fn one(&mut self, from: &Path, into: &Path, moves: bool) -> Result<(), Fault> {
        self.teller.at(from);
        self.teller.check()?;
        let meta = fs::symlink_metadata(from)?;
        let name = from.file_name().ok_or(Fault::BadName)?;
        let id = Id::of(&meta);
        if meta.is_dir() && sys::is_in(into, id)? {
            return Err(Fault::IntoItself);
        }
        let to = into.join(name);
        let mut way = Way::Number;
        if let Ok(there) = fs::symlink_metadata(&to) {
            let at_home = from.parent().is_some_and(|parent| {
                fs::metadata(parent).ok().map(|p| Id::of(&p)) == Id::at_folder(into)
            });
            if at_home {
                // Moved to where it is. A copy next to itself gets a number, without a question.
                if moves {
                    return Ok(());
                }
            } else {
                let both_folders = meta.is_dir() && there.is_dir();
                let clash = Clash {
                    from: from.to_path_buf(),
                    to: to.clone(),
                    both_folders,
                };
                match self.teller.talk.clash(&clash) {
                    OnClash::KeepBoth => {}
                    OnClash::Replace if there.is_dir() && is_around(&to, from)? => {
                        return Err(Fault::IntoItself);
                    }
                    OnClash::Replace => {
                        // Better known before copying gigabytes, here too.
                        if there.is_dir() {
                            sys::no_disk_in(&to)?;
                        }
                        way = Way::Replace;
                    }
                    OnClash::Merge if both_folders => return self.merge(from, &to, &meta, moves),
                    OnClash::Merge | OnClash::Skip => return Ok(()),
                    OnClash::Stop => return Err(Fault::Stopped),
                }
            }
        }
        if moves {
            self.move_one(from, into, name, way, &meta)
        } else {
            self.copy_one(from, into, name, way, false)
        }
    }

    /// The things in one folder go into the other one, each on its own.
    fn merge(&mut self, from: &Path, to: &Path, meta: &Metadata, moves: bool) -> Result<(), Fault> {
        // Another disk is in that place: this work only knows its own.
        if fs::symlink_metadata(to)?.dev() != self.device {
            return Err(Fault::NameTaken);
        }
        let mut names = Vec::new();
        for entry in fs::read_dir(from)? {
            names.push(entry?.file_name());
        }
        names.sort();
        for name in names {
            self.ask_through(&from.join(name), to, moves)?;
        }
        if moves {
            self.later.push(Later::RemoveFolder {
                path: from.to_path_buf(),
                mode: meta.permissions().mode() & 0o777,
            });
        }
        Ok(())
    }

    /// `name` is what it gets there, if it is free.
    pub fn move_one(
        &mut self,
        from: &Path,
        into: &Path,
        name: &OsStr,
        way: Way,
        meta: &Metadata,
    ) -> Result<(), Fault> {
        let mark = Mark::at(from)?;
        if meta.dev() == self.device {
            match self.settle(from, into, name, way, meta.is_dir()) {
                Ok(to) => {
                    self.teller.now.items += 1;
                    self.report.placed.push(to.clone());
                    self.report.done.steps.push(Step::Moved {
                        from: from.to_path_buf(),
                        to,
                        mark,
                    });
                    return Ok(());
                }
                // Two parts of one disk, which can't move between them.
                Err(Fault::Other(error)) if Errno::from_io_error(&error) == Some(Errno::XDEV) => {}
                Err(fault) => return Err(fault),
            }
        }
        // Better known before copying gigabytes.
        if !from.parent().is_some_and(sys::may_change) {
            return Err(Fault::NotAllowed);
        }
        // On the same disk it goes along with its folder. Here all that is on it would go.
        if meta.is_dir() {
            sys::no_disk_in(from)?;
        }
        self.copy_one(from, into, name, way, true)
    }

    fn copy_one(
        &mut self,
        from: &Path,
        into: &Path,
        name: &OsStr,
        way: Way,
        moves: bool,
    ) -> Result<(), Fault> {
        let meta = fs::symlink_metadata(from)?;
        let other_disk = meta.dev() != self.device;
        let before = self.teller.now.clone();
        let part = self.parts.next(into);
        let owner = Owner::of(&File::open(into)?, moves);
        let mut copier = Copier {
            teller: &mut self.teller,
            space: &mut self.space,
            problems: &mut self.report.problems,
            other_disk,
            shares: &mut self.shares,
            leaves_out: self.leaves_out,
            missed: false,
            depth: 0,
            owner,
        };
        let copied = copier.copy(from, &part.path);
        let missed = copier.missed;
        let placed = copied.and_then(|taken| {
            let mark = Mark::at(&part.path)?;
            let to = self.settle(&part.path, into, name, way, meta.is_dir())?;
            Ok((taken, mark, to))
        });
        let (taken, mark, to) = match placed {
            Ok(placed) => placed,
            Err(fault) => {
                self.parts.remove(part);
                self.teller.now = before;
                return Err(fault);
            }
        };
        part.placed();
        // Before an original goes, too, the disk has to have the copy.
        self.sync |= other_disk || moves;
        self.report.placed.push(to.clone());
        // If something was left out, the original stays, all of it.
        if moves && !missed {
            self.later.push(Later::Remove {
                from: from.to_path_buf(),
                taken,
                step: self.report.done.steps.len(),
            });
        }
        self.report.done.steps.push(Step::Made { path: to, mark });
        Ok(())
    }

    /// Gives something that is whole its name.
    fn settle(
        &mut self,
        what: &Path,
        into: &Path,
        name: &OsStr,
        way: Way,
        folder: bool,
    ) -> Result<PathBuf, Fault> {
        let to = into.join(name);
        if way == Way::Replace && fs::symlink_metadata(&to).is_ok() {
            let old = trash::trash(&to)?;
            match sys::place(what, &to) {
                Ok(()) => {
                    person::placed(&to);
                    self.report.done.steps.push(Step::Trashed(old));
                    return Ok(to);
                }
                // Someone was quicker. The old one is in the trash, and this one gets a number.
                Err(error) if is_taken(&error) => {
                    self.report.done.steps.push(Step::Trashed(old));
                }
                Err(error) => {
                    trash::restore(&old)?;
                    return Err(error.into());
                }
            }
        }
        for name in name::numbered(name, folder) {
            let to = into.join(name);
            match sys::place(what, &to) {
                Ok(()) => {
                    person::placed(&to);
                    return Ok(to);
                }
                Err(error) if is_taken(&error) => {}
                Err(error) => {
                    return Err(match Errno::from_io_error(&error) {
                        Some(Errno::INVAL) => Fault::BadName,
                        _ => error.into(),
                    });
                }
            }
        }
        unreachable!("the numbers don't end")
    }

    /// The end, whether all was done or not: what is there by now is whole, and is finished.
    pub fn finish(mut self, ended: Option<Fault>) -> Report {
        self.report.ended = ended;
        if self.sync {
            self.teller.phase(Phase::Finishing);
            if let Err(error) = sys::safe_on_disk(&self.disk) {
                // It lost something of what we wrote, and doesn't say what: no original goes.
                self.later.clear();
                self.report.ended = Some(match error.into() {
                    fault @ (Fault::NoSpace { .. } | Fault::ReadOnly) => fault,
                    _ => Fault::DiskGone,
                });
            }
        }
        if let Some(Fault::DiskGone | Fault::ReadOnly | Fault::NoSpace { .. }) = self.report.ended {
            self.parts.may_come_back();
        }
        for later in std::mem::take(&mut self.later) {
            match later {
                Later::Remove { from, taken, step } => {
                    let begun = unchanged(&taken, &from);
                    let begins = begun.is_ok();
                    let removed = begun.and_then(|()| remove_taken(&taken, &from));
                    let step = &mut self.report.done.steps[step];
                    match (removed, step.clone()) {
                        // A part of the original is gone, and only the copy has all of it. So it
                        // was moved, and undo brings it back.
                        (Err(fault), Step::Made { path: to, mark })
                            if begins && unchanged(&taken, &from).is_err() =>
                        {
                            self.report.problems.push(Problem {
                                path: from.clone(),
                                fault,
                            });
                            *step = Step::Moved { from, to, mark };
                        }
                        (Ok(()), Step::Made { path: to, mark }) => {
                            *step = Step::Moved { from, to, mark };
                        }
                        (Ok(()), _) => {}
                        // Both stay. Undo takes the copy away.
                        (Err(fault), _) => {
                            self.report.problems.push(Problem { path: from, fault });
                        }
                    }
                }
                Later::RemoveFolder { path, mode } => {
                    // Still something in it: that was left out, and has its problem already.
                    if fs::remove_dir(&path).is_ok() {
                        self.report.done.steps.push(Step::Emptied { path, mode });
                    }
                }
            }
        }
        self.teller.tell();
        self.report
    }

    /// For undo: puts something back to exactly where it was, or next to it with a number.
    pub fn put_back(&mut self, from: &Path, to: &Path) -> Result<(), Fault> {
        let meta = fs::symlink_metadata(from)?;
        let (Some(into), Some(name)) = (to.parent(), to.file_name()) else {
            return Err(Fault::BadName);
        };
        self.move_one(from, into, name, Way::Number, &meta)
    }

    pub fn make_folder(path: &Path, mode: u32) -> Result<Step, Fault> {
        fs::DirBuilder::new().mode(mode).create(path)?;
        person::like_its_folder(path);
        Ok(Step::Made {
            path: path.to_path_buf(),
            mark: Mark::at(path)?,
        })
    }
}

/// Whether the folder `outer` has `inner` somewhere in it.
fn is_around(outer: &Path, inner: &Path) -> Result<bool, Fault> {
    let parent = inner.parent().unwrap_or(Path::new("/"));
    Ok(sys::is_in(parent, Id::at(outer)?)?)
}

impl Id {
    fn at_folder(path: &Path) -> Option<Self> {
        fs::metadata(path).ok().map(|meta| Self::of(&meta))
    }
}
