//! One order: checks every place in it, does it with Files' own engine, and writes it down.

use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;

use crate::note::note;
use porcelain_files_engine::{
    self as engine, Clash, Control, Done, Fault, Id, OnClash, Problem, Progress, RIGHTS, Report,
    Step, Talk, Trashed,
};
use porcelain_files_helper::{Order, Say, Thing, write};

use crate::person::Person;
use crate::places::{into, known, look, open, whole};

/// As many names as the system's log gets for one order.
const FEW: usize = 20;

struct Line {
    to: UnixStream,
    answers: Receiver<OnClash>,
}

impl Talk for Line {
    fn progress(&mut self, now: &Progress) {
        let _ = write(&mut self.to, &Say::Progress(now.clone()));
    }

    fn clash(&mut self, clash: &Clash) -> OnClash {
        let _ = write(&mut self.to, &Say::Clash(clash.clone()));
        // Without an answer, Files is gone.
        self.answers.recv().unwrap_or(OnClash::Stop)
    }
}

pub fn run(
    order: Order,
    person: &Person,
    control: &Control,
    to: UnixStream,
    answers: Receiver<OnClash>,
) -> Say {
    let title = title(&order);
    let mut line = Line { to, answers };
    // Only looking isn't worth a place in the log.
    let changes = !matches!(order, Order::List(_) | Order::About(_) | Order::Count(_));
    if changes {
        engine::clean_up();
        // First, in case it doesn't get to the end.
        note!(5, "{person}: {title}");
    }
    let say = act(order, control, &mut line).unwrap_or_else(Say::Failed);
    if changes {
        match &say {
            Say::Failed(fault) => note!(5, "{person}: {title}: {fault}"),
            Say::Ended(report) | Say::Undone(report, _) => {
                let Report {
                    problems, ended, ..
                } = report;
                for one in problems.iter().take(FEW) {
                    note!(5, "{person}: {:?}: {}", one.path, one.fault);
                }
                let ended = ended.as_ref().map_or("done".into(), Fault::to_string);
                note!(5, "{person}: {title}: {ended}, {} problems", problems.len());
            }
            _ => note!(5, "{person}: {title}: done"),
        }
    }
    say
}

fn act(order: Order, control: &Control, line: &mut Line) -> Result<Say, Fault> {
    Ok(Say::Ended(match order {
        Order::List(folder) => {
            look(&folder)?;
            engine::list(&folder, control, |some| {
                let _ = write(&mut line.to, &Say::Entries(some));
            })?;
            Report::default()
        }
        Order::About(path) => {
            look(&path)?;
            return Ok(Say::About(Box::new(engine::about(&path)?)));
        }
        Order::Count(paths) => {
            paths.iter().try_for_each(|path| look(path))?;
            return Ok(Say::Count(engine::count(&paths, control, |_| {})?));
        }
        Order::Copy { from, into: folder } => {
            into(&folder)?;
            some(from, look, |paths| {
                engine::copy(paths, &folder, control, line)
            })
        }
        Order::Move { from, into: folder } => {
            into(&folder)?;
            some(from, whole, |paths| {
                engine::move_to(paths, &folder, control, line)
            })
        }
        Order::Rename { what, name } => {
            whole(&what.path)?;
            same(&what)?;
            Report {
                done: engine::rename(&what.path, &name)?,
                ..Report::default()
            }
        }
        Order::Folder { into: folder, name } => {
            into(&folder)?;
            let (path, done) = engine::new_folder(&folder, &name)?;
            Report {
                done,
                placed: vec![path],
                ..Report::default()
            }
        }
        Order::Trash(things) => some(things, whole, |paths| {
            engine::trash_all(paths, control, line)
        }),
        Order::Delete(things) => some(things, whole, |paths| engine::delete(paths, control, line)),
        Order::PutBack(all) => {
            all.iter().try_for_each(back)?;
            engine::restore_all(&all, control, line)
        }
        Order::Empty(all) => {
            all.iter().try_for_each(ours)?;
            engine::delete_all(&all, control, line)
        }
        Order::Rights {
            path,
            seen,
            mode,
            inside,
        } => {
            whole(&path)?;
            // Never what lets a program run as its owner, unless it is like that already.
            if mode & !RIGHTS != 0 {
                let now = engine::about(&path)?;
                if now.id() != seen.id() {
                    return Err(Fault::Changed);
                }
                if mode & !RIGHTS & !now.mode != 0 {
                    return Err(Fault::NotAllowed);
                }
            }
            let mut left = 0;
            if inside {
                left = engine::set_rights_inside(&path, &seen, mode, control)?;
            }
            engine::set_rights(&path, &seen, mode)?;
            return Ok(Say::Left(left));
        }
        Order::Owner {
            path,
            seen,
            user,
            group,
            inside,
        } => {
            whole(&path)?;
            // Only someone who is here, or who it belongs to already.
            let known = known(user, group);
            let same = [user == seen.owner, group == seen.group];
            if !(0..2).all(|i| known[i] || (same[i] && !inside)) {
                return Err(Fault::NotAllowed);
            }
            let mut left = 0;
            if inside {
                left = engine::set_owner_inside(&path, &seen, user, group, control)?;
            }
            engine::set_owner(&path, &seen, user, group)?;
            return Ok(Say::Left(left));
        }
        Order::Undo(done) => {
            done.steps.iter().try_for_each(step)?;
            let (report, left) = engine::undo_some(&done, control, line);
            return Ok(Say::Undone(report, left));
        }
    }))
}

/// Leaves out what may not be, or isn't what it was, and does the rest.
fn some(
    things: Vec<Thing>,
    may: fn(&Path) -> Result<(), Fault>,
    act: impl FnOnce(&[PathBuf]) -> Report,
) -> Report {
    let (mut paths, mut problems) = (Vec::with_capacity(things.len()), Vec::new());
    for one in things {
        match may(&one.path).and_then(|()| same(&one)) {
            Ok(()) => paths.push(one.path),
            Err(fault) => problems.push(Problem {
                path: one.path,
                fault,
            }),
        }
    }
    if paths.is_empty() {
        return Report {
            problems,
            ..Report::default()
        };
    }
    let mut report = act(&paths);
    report.problems.splice(0..0, problems);
    report
}

fn same(one: &Thing) -> Result<(), Fault> {
    if Id::at(&one.path)? == one.id {
        Ok(())
    } else {
        Err(Fault::Changed)
    }
}

/// Really in this person's trash.
fn ours(one: &Trashed) -> Result<(), Fault> {
    look(&one.item)?;
    if engine::is_in_trash(one) {
        Ok(())
    } else {
        Err(Fault::NotAllowed)
    }
}

fn back(one: &Trashed) -> Result<(), Fault> {
    ours(one)?;
    // Its folder may be gone: the nearest one that is there counts.
    let from = one.from.as_deref().ok_or(Fault::Gone)?;
    look(from)?;
    there(from.parent().ok_or(Fault::NotAllowed)?)
}

fn there(folder: &Path) -> Result<(), Fault> {
    // Also one that isn't there: it would be made.
    open(folder)?;
    let mut folder = folder;
    // A link counts as there, and is refused.
    while folder.symlink_metadata().is_err() {
        folder = folder.parent().ok_or(Fault::Gone)?;
    }
    into(folder)
}

fn step(step: &Step) -> Result<(), Fault> {
    match step {
        Step::Made { path, .. } => whole(path),
        Step::Moved { from, to, .. } => {
            whole(to)?;
            look(from)?;
            there(from.parent().ok_or(Fault::NotAllowed)?)
        }
        Step::Trashed(one) => back(one),
        Step::Emptied { path, mode } => {
            look(path)?;
            if mode & !RIGHTS != 0 {
                return Err(Fault::NotAllowed);
            }
            there(path.parent().ok_or(Fault::NotAllowed)?)
        }
    }
}

/// For the system's log.
fn title(order: &Order) -> String {
    let some = |paths: &mut dyn Iterator<Item = &Path>, all: usize| {
        let names: Vec<_> = paths.take(FEW).map(|path| format!("{path:?}")).collect();
        let more = match all.saturating_sub(FEW) {
            0 => String::new(),
            more => format!(" and {more} more"),
        };
        names.join(", ") + &more
    };
    let things = |all: &Vec<Thing>| some(&mut all.iter().map(|one| &*one.path), all.len());
    let trashed = |all: &Vec<Trashed>| some(&mut all.iter().map(|one| &*one.item), all.len());
    let inside = |on: &bool| if *on { ", and all in it," } else { "" };
    match order {
        Order::List(path) | Order::About(path) => format!("look at {path:?}"),
        Order::Count(paths) => format!(
            "count {}",
            some(&mut paths.iter().map(|one| &**one), paths.len())
        ),
        Order::Copy { from, into } => format!("copy {} into {into:?}", things(from)),
        Order::Move { from, into } => format!("move {} into {into:?}", things(from)),
        Order::Rename { what, name } => format!("rename {:?} to {name:?}", what.path),
        Order::Folder { into, name } => format!("make the folder {name:?} in {into:?}"),
        Order::Trash(all) => format!("move to the trash: {}", things(all)),
        Order::PutBack(all) => format!("put back {}", trashed(all)),
        Order::Empty(all) => format!("delete from the trash: {}", trashed(all)),
        Order::Delete(all) => format!("delete {}", things(all)),
        Order::Rights {
            path,
            mode,
            inside: on,
            ..
        } => {
            format!("give {path:?}{} the permissions {mode:o}", inside(on))
        }
        Order::Owner {
            path,
            user,
            group,
            inside: on,
            ..
        } => {
            format!("give {path:?}{} to {user}:{group}", inside(on))
        }
        Order::Undo(done) => format!("undo {}", steps(done)),
    }
}

fn steps(done: &Done) -> String {
    let some = done.steps.iter().take(FEW).map(|step| match step {
        Step::Made { path, .. } => format!("made {path:?}"),
        Step::Moved { from, to, .. } => format!("moved {from:?} to {to:?}"),
        Step::Trashed(one) => format!("moved {:?} to the trash", one.from),
        Step::Emptied { path, .. } => format!("removed the folder {path:?}"),
    });
    let text = some.collect::<Vec<_>>().join(", ");
    match done.steps.len().saturating_sub(FEW) {
        0 => text,
        more => format!("{text} and {more} more"),
    }
}
