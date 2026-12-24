//! Undo, and undoing that again. Nothing is deleted here: what was made goes to the trash.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use crate::sys::Mark;
use crate::work::Work;
use crate::{Control, Fault, Phase, Problem, Report, Talk, Trashed, trash};

/// How many things can be undone.
const MOST: usize = 100;

/// One thing that was done.
#[derive(Clone, Debug)]
pub enum Step {
    /// Something new: a copy, a folder, or something back from the trash.
    Made {
        path: PathBuf,
        mark: Mark,
    },
    Moved {
        from: PathBuf,
        to: PathBuf,
        mark: Mark,
    },
    Trashed(Trashed),
    /// An empty folder that was removed, with its permissions.
    Emptied {
        path: PathBuf,
        mode: u32,
    },
}

/// All that one action did, in its order.
#[derive(Clone, Debug, Default)]
pub struct Done {
    pub steps: Vec<Step>,
}

impl Done {
    pub(crate) fn one(step: Step) -> Self {
        Self { steps: vec![step] }
    }

    pub fn is_nothing(&self) -> bool {
        self.steps.is_empty()
    }
}

/// Undoes it. What the report says was done undoes this again.
///
/// Something that isn't what it was, because it was moved or replaced since, is left alone and
/// is a problem in the report.
pub fn undo(done: &Done, control: &Control, talk: &mut dyn Talk) -> Report {
    undo_some(done, control, talk).0
}

/// Also says how many steps are still to be undone, if it ended early.
fn undo_some(done: &Done, control: &Control, talk: &mut dyn Talk) -> (Report, usize) {
    let mut report = Report::default();
    for (left, step) in done.steps.iter().enumerate().rev() {
        let one = control
            .check()
            .and_then(|()| undo_one(step, control, talk, &mut report));
        if let Err(fault) = one {
            if fault.ends_all() {
                report.ended = Some(fault);
                return (report, left + 1);
            }
            let path = match step {
                Step::Made { path, .. } | Step::Emptied { path, .. } => path.clone(),
                Step::Moved { to, .. } => to.clone(),
                Step::Trashed(trashed) => trashed.item.clone(),
            };
            report.problems.push(Problem { path, fault });
        }
    }
    (report, 0)
}

fn undo_one(
    step: &Step,
    control: &Control,
    talk: &mut dyn Talk,
    report: &mut Report,
) -> Result<(), Fault> {
    match step {
        Step::Made { path, mark } => {
            still(path, mark)?;
            let meta = fs::symlink_metadata(path)?;
            // An empty folder isn't worth a place in the trash.
            if meta.is_dir() && fs::remove_dir(path).is_ok() {
                report.done.steps.push(Step::Emptied {
                    path: path.clone(),
                    mode: meta.permissions().mode() & 0o777,
                });
            } else {
                report.done.steps.push(Step::Trashed(trash::trash(path)?));
            }
        }
        Step::Moved { from, to, mark } => {
            still(to, mark)?;
            let into = from.parent().ok_or(Fault::BadName)?;
            let mut work = Work::new(into, control, talk)?;
            work.count(std::slice::from_ref(to), true)?;
            work.teller.phase(Phase::Working);
            let result = work.put_back(to, from);
            let mut one = work.finish(None);
            report.done.steps.append(&mut one.done.steps);
            report.placed.append(&mut one.placed);
            report.problems.append(&mut one.problems);
            result?;
            if let Some(fault) = one.ended {
                return Err(fault);
            }
        }
        Step::Trashed(trashed) => {
            let mark = Mark::at(&trashed.item)?;
            let path = trash::restore(trashed)?;
            report.placed.push(path.clone());
            report.done.steps.push(Step::Made { path, mark });
        }
        Step::Emptied { path, mode } => {
            let step = Work::make_folder(path, *mode)?;
            report.done.steps.push(step);
        }
    }
    Ok(())
}

fn still(path: &Path, mark: &Mark) -> Result<(), Fault> {
    if mark.is_still_at(path)? {
        Ok(())
    } else {
        Err(Fault::Changed)
    }
}

/// What can be undone, and what can be done again.
#[derive(Default)]
pub struct History {
    done: Vec<Done>,
    undone: Vec<Done>,
}

impl History {
    /// Something new was done. What was undone before can't be done again.
    pub fn add(&mut self, done: Done) {
        if done.is_nothing() {
            return;
        }
        self.undone.clear();
        self.done.push(done);
        if self.done.len() > MOST {
            self.done.remove(0);
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.done.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.undone.is_empty()
    }

    pub fn undo(&mut self, control: &Control, talk: &mut dyn Talk) -> Option<Report> {
        back(&mut self.done, &mut self.undone, control, talk)
    }

    pub fn redo(&mut self, control: &Control, talk: &mut dyn Talk) -> Option<Report> {
        back(&mut self.undone, &mut self.done, control, talk)
    }
}

/// Undoes the last of `from`, and adds how to do it again to `to`. What a stop left undone stays.
fn back(
    from: &mut Vec<Done>,
    to: &mut Vec<Done>,
    control: &Control,
    talk: &mut dyn Talk,
) -> Option<Report> {
    let mut done = from.pop()?;
    let (report, left) = undo_some(&done, control, talk);
    done.steps.truncate(left);
    if !done.is_nothing() {
        from.push(done);
    }
    if !report.done.is_nothing() {
        to.push(report.done.clone());
    }
    Some(report)
}
