//! Sudo mode: what the person may not do by themselves goes to a small program that runs as root,
//! one action at a time. Everything else is done here as always, and this window never runs as
//! root. What is opened from here doesn't either.

use std::ffi::OsStr;
use std::fs;
use std::io::{ErrorKind, Read as _};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

use porcelain_files_engine::{
    self as engine, About, Control, Count, Done, Entry, Fault, Quiet, Report, Step, Talk, Trashed,
};
use porcelain_files_helper::{self as helper, Answer, State, mode};
use porcelain_ui::config;
use rustix::fs::{Access, access};
use rustix::io::Errno;

pub use porcelain_files_helper::Way;

/// Files that do something when they are opened, by their endings.
const PROGRAMS: [&str; 13] = [
    "appimage",
    "bash",
    "bin",
    "desktop",
    "flatpak",
    "flatpakref",
    "pl",
    "py",
    "rb",
    "rpm",
    "run",
    "sh",
    "zsh",
];
/// What browsers and others write on a file from the internet.
const FROM: &str = "user.xdg.origin.url";

// ---- Turning it on

/// This window never uses it, even if Files does.
static LEFT_OUT: AtomicBool = AtomicBool::new(false);

pub fn leave_out() {
    LEFT_OUT.store(true, Ordering::Relaxed);
}

pub fn is_on() -> bool {
    !LEFT_OUT.load(Ordering::Relaxed) && mode::is_on()
}

/// How it is for this person, and whether the window may offer it: only an administrator, and only
/// where something can ask for their password.
pub fn offers() -> Option<State> {
    let state = helper::state().ok()?;
    (state.administrator && (state.allowed || asks())).then_some(state)
}

/// Whether the password window waits for questions.
fn asks() -> bool {
    let mut service = Command::new("systemctl");
    service.args([
        "--user",
        "--quiet",
        "is-active",
        "porcelain-password.service",
    ]);
    service.status().is_ok_and(|status| status.success())
}

/// Whether Files starts in it.
pub fn is_always() -> bool {
    config::load().is_ok_and(|settings| settings.files.always_sudo)
}

// ---- Doing something

/// Does it, and asks the helper for what we may not do.
pub fn run(way: Way, control: &Control, talk: &mut dyn Talk) -> Report {
    if !is_on() {
        return ours(&way, control, talk);
    }
    let (mine, theirs) = split(way, control);
    let mut report = mine.map_or_else(Report::default, |way| ours(&way, control, talk));
    if report.ended.is_none()
        && let Some(way) = theirs
    {
        let mut more = helper::run(&way, control, talk);
        report.done.steps.append(&mut more.done.steps);
        report.placed.append(&mut more.placed);
        report.problems.append(&mut more.problems);
        report.ended = more.ended;
    }
    report
}

fn ours(way: &Way, control: &Control, talk: &mut dyn Talk) -> Report {
    let one = |result: Result<Done, Fault>| match result {
        Ok(done) => Report {
            done,
            ..Report::default()
        },
        Err(fault) => Report {
            ended: Some(fault),
            ..Report::default()
        },
    };
    match way {
        Way::Copy(from, into) => engine::copy(from, into, control, talk),
        Way::Move(from, into) => engine::move_to(from, into, control, talk),
        Way::Trash(paths) => engine::trash_all(paths, control, talk),
        Way::PutBack(all) => engine::restore_all(all, control, talk),
        Way::Empty(all) => engine::delete_all(all, control, talk),
        Way::Delete(paths) => engine::delete(paths, control, talk),
        Way::Rename(path, name) => one(engine::rename(path, name)),
        Way::Folder(into, name) => one(engine::new_folder(into, name).map(|(_, done)| done)),
    }
}

/// What we do ourselves, and what we may not.
fn split(way: Way, control: &Control) -> (Option<Way>, Option<Way>) {
    fn parts<T>(
        all: Vec<T>,
        theirs: impl Fn(&T) -> bool,
        way: impl Fn(Vec<T>) -> Way,
    ) -> (Option<Way>, Option<Way>) {
        let (theirs, mine): (Vec<_>, Vec<_>) = all.into_iter().partition(theirs);
        let some = |part: Vec<T>| (!part.is_empty()).then(|| way(part));
        (some(mine), some(theirs))
    }
    let back = |one: &Trashed| {
        let from = one.from.as_deref();
        is_held(&one.item, false, control) || from.is_some_and(|from| is_closed(there(from)))
    };
    match way {
        Way::Copy(_, ref into) | Way::Move(_, ref into) | Way::Folder(ref into, _)
            if is_closed(into) =>
        {
            (None, Some(way))
        }
        Way::Copy(from, into) => parts(
            from,
            |path| refuses(path, true, false, control),
            |part| Way::Copy(part, into.clone()),
        ),
        Way::Move(from, into) => {
            let to = disk(&into);
            // On the same disk nothing of it is read.
            let held = |path: &PathBuf| is_held(path, disk(path) != to, control);
            parts(from, held, |part| Way::Move(part, into.clone()))
        }
        Way::Trash(paths) => parts(paths, |path| is_held(path, false, control), Way::Trash),
        Way::Delete(paths) => parts(paths, |path| is_held(path, false, control), Way::Delete),
        Way::PutBack(all) => parts(all, back, Way::PutBack),
        Way::Empty(all) => {
            let held = |one: &Trashed| is_held(&one.item, false, control);
            parts(all, held, Way::Empty)
        }
        Way::Rename(ref path, _) if is_held(path, false, control) => (None, Some(way)),
        way => (Some(way), None),
    }
}

/// Undoes it, all of it in one place: its steps depend on each other. Also says how many are left.
pub fn undo(done: &Done, control: &Control, talk: &mut dyn Talk) -> (Report, usize) {
    let closed = |step: &Step| match step {
        Step::Made { path, .. } => is_held(path, false, control),
        Step::Moved { from, to, .. } => {
            is_held(to, disk(to) != disk(there(from)), control) || is_closed(there(from))
        }
        Step::Trashed(one) => {
            let from = one.from.as_deref();
            is_held(&one.item, false, control) || from.is_some_and(|from| is_closed(there(from)))
        }
        Step::Emptied { path, .. } => is_closed(there(path)),
    };
    if is_on() && done.steps.iter().any(closed) {
        helper::undo(done, control, talk)
    } else {
        engine::undo_some(done, control, talk)
    }
}

// ---- What we may not

fn is_no(errno: Errno) -> bool {
    matches!(errno, Errno::ACCESS | Errno::PERM)
}

/// We may not put anything into this folder. Not so if nobody can, as on a disk that is
/// write-protected.
fn is_closed(folder: &Path) -> bool {
    access(folder, Access::WRITE_OK | Access::EXEC_OK).is_err_and(is_no)
}

/// We may not take this away from where it is, or something in it.
fn is_held(path: &Path, reads: bool, control: &Control) -> bool {
    let me = rustix::process::geteuid().as_raw();
    let folder = path.parent().unwrap_or(path);
    // In a folder like /tmp, everyone only takes away their own.
    let kept = || {
        let sticky = fs::metadata(folder).is_ok_and(|on| on.mode() & 0o1000 != 0 && on.uid() != me);
        sticky && fs::symlink_metadata(path).is_ok_and(|on| on.uid() != me)
    };
    is_closed(folder) || kept() || refuses(path, reads, true, control)
}

/// Something in it can't be read by us, or not be taken out.
fn refuses(path: &Path, reads: bool, takes: bool, control: &Control) -> bool {
    let disk = disk(path);
    let mut waiting = vec![path.to_path_buf()];
    while let Some(path) = waiting.pop() {
        if control.now().0 {
            return false;
        }
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == ErrorKind::PermissionDenied => return true,
            Err(_) => continue,
        };
        let needs = match (meta.is_dir(), meta.is_file()) {
            (true, _) if takes => Access::READ_OK | Access::WRITE_OK | Access::EXEC_OK,
            (true, _) => Access::READ_OK | Access::EXEC_OK,
            (_, true) if reads => Access::READ_OK,
            _ => continue,
        };
        if access(&path, needs).is_err_and(is_no) {
            return true;
        }
        if meta.is_dir() && Some(meta.dev()) == disk {
            let inside = fs::read_dir(&path).into_iter().flatten().flatten();
            waiting.extend(inside.map(|entry| entry.path()));
        }
    }
    false
}

fn disk(path: &Path) -> Option<u64> {
    fs::symlink_metadata(path).ok().map(|meta| meta.dev())
}

/// The closest folder around it that is still there.
fn there(path: &Path) -> &Path {
    let mut around = path.ancestors().skip(1);
    let found = around.find(
        |folder| !matches!(fs::metadata(folder), Err(error) if error.kind() == ErrorKind::NotFound),
    );
    found.unwrap_or(Path::new("/"))
}

// ---- One thing at a time

/// First by ourselves, then by the helper if we may not.
fn or_ask<T>(ours: Result<T, Fault>, theirs: impl FnOnce() -> Answer<T>) -> Result<T, Fault> {
    match ours {
        Err(Fault::NotAllowed) if is_on() => Ok(theirs()?),
        ours => ours,
    }
}

pub fn about(path: &Path) -> Result<About, Fault> {
    or_ask(engine::about(path), || helper::about(path))
}

/// Reads a folder that only the helper can.
pub fn list(folder: &Path, control: &Control, got: impl FnMut(Vec<Entry>)) -> Result<(), Fault> {
    Ok(helper::list(folder, control, got)?)
}

pub fn count(
    paths: &[PathBuf],
    control: &Control,
    tell: impl FnMut(&Count),
) -> Result<Count, Fault> {
    let refused = |path: &PathBuf| refuses(path, false, false, control);
    if is_on() && paths.iter().any(refused) {
        return Ok(helper::count(paths, control, tell)?);
    }
    engine::count(paths, control, tell)
}

fn whole(report: Report) -> Result<Report, Fault> {
    let Report {
        mut problems,
        ended,
        ..
    } = report;
    match ended.or_else(|| problems.pop().map(|problem| problem.fault)) {
        Some(fault) => Err(fault),
        None => Ok(Report {
            done: report.done,
            placed: report.placed,
            ..Report::default()
        }),
    }
}

pub fn rename(path: &Path, name: &OsStr) -> Result<Done, Fault> {
    match engine::rename(path, name) {
        Err(Fault::NotAllowed) if is_on() => {
            let way = Way::Rename(path.into(), name.into());
            Ok(whole(helper::run(&way, &Control::new(), &mut Quiet))?.done)
        }
        ours => ours,
    }
}

pub fn new_folder(into: &Path, name: &OsStr) -> Result<(PathBuf, Done), Fault> {
    match engine::new_folder(into, name) {
        Err(Fault::NotAllowed) if is_on() => {
            let way = Way::Folder(into.into(), name.into());
            let report = whole(helper::run(&way, &Control::new(), &mut Quiet))?;
            Ok((into.join(name), report.done))
        }
        ours => ours,
    }
}

pub fn set_rights(path: &Path, seen: &About, mode: u32) -> Result<(), Fault> {
    or_ask(engine::set_rights(path, seen, mode), || {
        helper::set_rights(path, seen, mode, false, &Control::new()).map(drop)
    })
}

pub fn set_read_only(path: &Path, seen: &About, on: bool, before: u32) -> Result<(), Fault> {
    or_ask(engine::set_read_only(path, seen, on, before), || {
        let write = match before & engine::WRITE {
            0 => 0o200,
            before => before,
        };
        let mode = match on {
            true => seen.mode & !engine::WRITE,
            false => seen.mode | write,
        };
        helper::set_rights(path, seen, mode, false, &Control::new()).map(drop)
    })
}

/// Says how many inside were left as they are.
pub fn set_rights_inside(
    folder: &Path,
    seen: &About,
    mode: u32,
    control: &Control,
) -> Result<u64, Fault> {
    match is_on() {
        true => Ok(helper::set_rights(folder, seen, mode, true, control)?),
        false => engine::set_rights_inside(folder, seen, mode, control),
    }
}

/// Only root can give something to someone else.
pub fn set_owner(
    path: &Path,
    seen: &About,
    to: (u32, u32),
    inside: bool,
    control: &Control,
) -> Result<u64, Fault> {
    match is_on() {
        true => Ok(helper::set_owner(path, seen, to, inside, control)?),
        false => Err(Fault::NotAllowed),
    }
}

// ---- What comes from the internet

/// Whether opening this starts something that could do what we can, and that came from the
/// internet. Only a reminder: nothing can tell that for certain.
pub fn is_risky(path: &Path, downloads: Option<&Path>) -> bool {
    is_program(path)
        && (downloads.is_some_and(|folder| path.starts_with(folder)) || is_marked(path))
}

fn is_marked(path: &Path) -> bool {
    let mut mark = [0; 1];
    // Too long for this is one, too.
    !matches!(
        rustix::fs::getxattr(path, FROM, &mut mark),
        Err(Errno::NODATA | Errno::OPNOTSUPP | Errno::NOENT | Errno::ACCESS)
    )
}

fn is_program(path: &Path) -> bool {
    let ending = path.extension().map(|ending| ending.to_ascii_lowercase());
    if ending.is_some_and(|ending| PROGRAMS.iter().any(|&one| ending == one)) {
        return true;
    }
    // On sticks everything may be executed, so what is in it counts.
    let mut start = [0; 4];
    let read = fs::File::open(path).and_then(|mut file| file.read(&mut start));
    read.is_ok_and(|_| start == *b"\x7fELF" || start.starts_with(b"#!"))
}

/// Turns it on or off, everywhere.
pub fn turn(on: bool) {
    if let Err(error) = mode::turn(on) {
        log::warn!(
            "sudo mode can't be turned {}: {error}",
            if on { "on" } else { "off" }
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_from_the_internet() {
        let base = std::env::temp_dir().join(format!("files-risky-{}", std::process::id()));
        let downloads = base.join("Downloads");
        fs::create_dir_all(downloads.join("deep")).unwrap();
        let file = |path: &str, words: &[u8]| {
            let path = base.join(path);
            fs::write(&path, words).unwrap();
            path
        };
        let risky = |path: &Path| is_risky(path, Some(&downloads));
        assert!(risky(&file("Downloads/setup.sh", b"echo")));
        assert!(risky(&file("Downloads/deep/Game.AppImage", b"")));
        assert!(risky(&file("Downloads/nameless", b"#!/bin/sh")));
        assert!(risky(&file("Downloads/tool", b"\x7fELF\x02\x01")));
        for harmless in ["photo.jpg", "notes.txt", "paper.pdf", "all.zip"] {
            assert!(!risky(&file(
                &format!("Downloads/{harmless}"),
                b"PK\x03\x04"
            )));
        }
        let own = file("setup.sh", b"#!/bin/sh");
        assert!(!risky(&own));
        let set = rustix::fs::setxattr(
            &own,
            FROM,
            b"https://example.org",
            rustix::fs::XattrFlags::empty(),
        );
        if set.is_ok() {
            assert!(risky(&own));
        }
        fs::remove_dir_all(&base).unwrap();
    }
}
