//! Undo, and undoing that again. Nothing is deleted here: what was made goes to the trash.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::job::TELL;
use crate::sys::Mark;
use crate::work::Work;
use crate::{Control, Fault, Phase, Problem, Progress, Report, Talk, Trashed, trash, wire};

/// How many things can be undone.
const MOST: usize = 100;

/// One thing that was done.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Step {
    /// Something new: a copy, a folder, or something back from the trash.
    Made {
        #[serde(with = "wire::path")]
        path: PathBuf,
        mark: Mark,
    },
    Moved {
        #[serde(with = "wire::path")]
        from: PathBuf,
        #[serde(with = "wire::path")]
        to: PathBuf,
        mark: Mark,
    },
    Trashed(Trashed),
    /// An empty folder that was removed, with its permissions.
    Emptied {
        #[serde(with = "wire::path")]
        path: PathBuf,
        mode: u32,
    },
}

/// All that one action did, in its order.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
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
pub fn undo_some(done: &Done, control: &Control, talk: &mut dyn Talk) -> (Report, usize) {
    let mut report = Report::default();
    // What was moved tells it by itself, byte by byte.
    let tells = !done
        .steps
        .iter()
        .any(|step| matches!(step, Step::Moved { .. }));
    let mut now = Progress {
        phase: Phase::Working,
        all_items: done.steps.len() as u64,
        ..Progress::default()
    };
    let mut told: Option<Instant> = None;
    for (left, step) in done.steps.iter().enumerate().rev() {
        if tells && told.is_none_or(|at| at.elapsed() >= TELL) {
            told = Some(Instant::now());
            talk.progress(&now);
        }
        now.items += 1;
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
        let back = self.take(false)?;
        Some(back.run(control, talk, |keep| keep(self)))
    }

    pub fn redo(&mut self, control: &Control, talk: &mut dyn Talk) -> Option<Report> {
        let back = self.take(true)?;
        Some(back.run(control, talk, |keep| keep(self)))
    }

    /// The last thing that was done, or undone, to undo it with [`Back::run`]. Meanwhile new things
    /// can be added.
    pub fn take(&mut self, redo: bool) -> Option<Back> {
        let from = if redo {
            &mut self.undone
        } else {
            &mut self.done
        };
        let done = from.pop()?;
        Some(Back { done, redo })
    }
}

/// Something that is about to be undone.
pub struct Back {
    done: Done,
    redo: bool,
}

impl Back {
    /// Undoes it, and then has `with` note down how to do it again. What a stop left undone stays.
    pub fn run(
        self,
        control: &Control,
        talk: &mut dyn Talk,
        with: impl FnOnce(&mut dyn FnMut(&mut History)),
    ) -> Report {
        self.run_by(|done| undo_some(done, control, talk), with)
    }

    /// The same, but someone else undoes it, and says how many steps are left.
    pub fn run_by(
        self,
        undo: impl FnOnce(&Done) -> (Report, usize),
        with: impl FnOnce(&mut dyn FnMut(&mut History)),
    ) -> Report {
        let Self { mut done, redo } = self;
        let (report, left) = undo(&done);
        done.steps.truncate(left);
        with(&mut |history| {
            let (from, to) = match redo {
                true => (&mut history.undone, &mut history.done),
                false => (&mut history.done, &mut history.undone),
            };
            if !done.is_nothing() {
                from.push(std::mem::take(&mut done));
            }
            if !report.done.is_nothing() {
                to.push(report.done.clone());
            }
        });
        report
    }
}
