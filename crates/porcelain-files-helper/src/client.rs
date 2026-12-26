//! Files' side. Everything here waits, so it never runs on the thread that draws the window.

use std::ffi::OsStr;
use std::io::{self, BufRead, BufReader, ErrorKind, Write as _};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{env, fs};

use porcelain_files_engine::{
    self as engine, About, Control, Count, Done, Entry, Fault, OnClash, Report, Talk, Trashed,
};

use crate::words::{Answer, Ask, Order, Refusal, Say, State, Tell, Thing, line_of, read, write};

/// How soon the helper hears that something was stopped or paused.
const LOOK: Duration = Duration::from_millis(100); // not a design value

#[derive(Debug)]
pub enum Trouble {
    Refused(Refusal),
    Fault(Fault),
    /// The helper isn't there, or ended in the middle.
    Gone(io::Error),
}

impl From<io::Error> for Trouble {
    fn from(error: io::Error) -> Self {
        Self::Gone(error)
    }
}

impl From<Trouble> for Fault {
    fn from(trouble: Trouble) -> Self {
        match trouble {
            Trouble::Fault(fault) => fault,
            Trouble::Refused(Refusal::TooMuch) => {
                Fault::Other(io::Error::other("That's too much at once"))
            }
            Trouble::Refused(_) => Fault::NotAllowed,
            Trouble::Gone(error) => Fault::Other(error),
        }
    }
}

/// What the window does with files, as it does it by itself or asks for it.
#[derive(Clone, Debug)]
pub enum Way {
    Copy(Vec<PathBuf>, PathBuf),
    Move(Vec<PathBuf>, PathBuf),
    Rename(PathBuf, Box<OsStr>),
    Folder(PathBuf, Box<OsStr>),
    Trash(Vec<PathBuf>),
    PutBack(Vec<Trashed>),
    Empty(Vec<Trashed>),
    Delete(Vec<PathBuf>),
}

struct Line {
    to: UnixStream,
    from: BufReader<UnixStream>,
}

impl Line {
    fn open(ask: &Ask) -> io::Result<Self> {
        let line = line_of(ask)?;
        let mut to = UnixStream::connect(socket())?;
        to.write_all(&line)?;
        let from = BufReader::new(to.try_clone()?);
        Ok(Self { to, from })
    }

    fn next(&mut self) -> Answer<Say> {
        match read(&mut self.from)? {
            Some(Say::Refused(why)) => Err(Trouble::Refused(why)),
            Some(Say::Failed(fault)) => Err(Trouble::Fault(fault)),
            Some(say) => Ok(say),
            None => Err(io::Error::from(ErrorKind::UnexpectedEof).into()),
        }
    }

    /// The same, but passes on what the window does meanwhile.
    fn next_with(&mut self, control: &Control, told: &mut (bool, bool)) -> Answer<Say> {
        self.to.set_read_timeout(Some(LOOK))?;
        loop {
            let (stopped, paused) = control.now();
            if stopped && !told.0 {
                write(&mut self.to, &Tell::Stop)?;
            }
            if paused != told.1 {
                write(&mut self.to, &Tell::Pause(paused))?;
            }
            *told = (stopped, paused);
            // Nothing is taken out of the line until it is whole.
            match self.from.fill_buf() {
                Err(error)
                    if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                Err(error) => return Err(error.into()),
                Ok(_) => break,
            }
        }
        // The rest of a line that has begun comes at once.
        self.to.set_read_timeout(None)?;
        self.next()
    }
}

fn socket() -> PathBuf {
    env::var_os("PORCELAIN_FILES_HELPER").map_or(crate::SOCKET.into(), PathBuf::from)
}

/// Whether there is any use in asking: the helper is on this computer, and the person was an
/// administrator when they logged in. It costs nothing. Only the helper knows for certain.
pub fn may_offer() -> bool {
    // SAFETY: the number is copied before anything else can ask for a group.
    let administrators = unsafe {
        libc::getgrnam(c"wheel".as_ptr())
            .as_ref()
            .map(|it| it.gr_gid)
    };
    let ours = rustix::process::getgroups().unwrap_or_default();
    administrators.is_some_and(|id| ours.iter().any(|one| one.as_raw() == id)) && socket().exists()
}

fn odd<T>() -> Answer<T> {
    Err(io::Error::from(ErrorKind::InvalidData).into())
}

pub fn state() -> Answer<State> {
    match Line::open(&Ask::State)?.next()? {
        Say::State(state) => Ok(state),
        _ => odd(),
    }
}

/// Asks for the password, and waits for it.
pub fn allow(control: &Control) -> Answer<State> {
    let mut line = Line::open(&Ask::Allow)?;
    loop {
        line.to.set_read_timeout(Some(LOOK))?;
        match line.from.fill_buf() {
            Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                // Hanging up takes the question back.
                if control.now().0 {
                    return Err(Trouble::Refused(Refusal::Dismissed));
                }
            }
            Err(error) => return Err(error.into()),
            Ok(_) => break,
        }
    }
    match line.next()? {
        Say::State(state) => Ok(state),
        _ => odd(),
    }
}

/// From now on the password is needed again, and sudo mode is off in every window.
pub fn take_back() -> Answer<State> {
    let _ = crate::mode::turn(false);
    match Line::open(&Ask::TakeBack)?.next()? {
        Say::State(state) => Ok(state),
        _ => odd(),
    }
}

/// Reads a folder, like [`engine::list`].
pub fn list(folder: &Path, control: &Control, mut got: impl FnMut(Vec<Entry>)) -> Answer<()> {
    let mut line = Line::open(&Ask::Do(Order::List(real(folder))))?;
    let mut told = (false, false);
    loop {
        match line.next_with(control, &mut told)? {
            Say::Entries(some) => got(some),
            Say::Ended(_) => return Ok(()),
            _ => return odd(),
        }
    }
}

pub fn about(path: &Path) -> Answer<About> {
    match Line::open(&Ask::Do(Order::About(real_of(path))))?.next()? {
        Say::About(about) => Ok(*about),
        _ => odd(),
    }
}

pub fn count(paths: &[PathBuf], control: &Control, mut tell: impl FnMut(&Count)) -> Answer<Count> {
    let paths = paths.iter().map(|path| real_of(path)).collect();
    let mut line = Line::open(&Ask::Do(Order::Count(paths)))?;
    match line.next_with(control, &mut (false, false))? {
        Say::Count(count) => {
            tell(&count);
            Ok(count)
        }
        _ => odd(),
    }
}

/// Says how many inside it were left as they are.
pub fn set_rights(
    path: &Path,
    seen: &About,
    mode: u32,
    inside: bool,
    control: &Control,
) -> Answer<u64> {
    let seen = Box::new(seen.clone());
    let path = real_of(path);
    left(
        Order::Rights {
            path,
            seen,
            mode,
            inside,
        },
        control,
    )
}

pub fn set_owner(
    path: &Path,
    seen: &About,
    (user, group): (u32, u32),
    inside: bool,
    control: &Control,
) -> Answer<u64> {
    let seen = Box::new(seen.clone());
    let path = real_of(path);
    left(
        Order::Owner {
            path,
            seen,
            user,
            group,
            inside,
        },
        control,
    )
}

fn left(order: Order, control: &Control) -> Answer<u64> {
    let mut line = Line::open(&Ask::Do(order))?;
    match line.next_with(control, &mut (false, false))? {
        Say::Left(left) => Ok(left),
        _ => odd(),
    }
}

/// Undoes it, like [`engine::undo_some`]: also says how many steps are still to be undone.
pub fn undo(done: &Done, control: &Control, talk: &mut dyn Talk) -> (Report, usize) {
    let result = ask(Order::Undo(done.clone()), control, talk);
    result.unwrap_or_else(|trouble| {
        let report = Report {
            ended: Some(trouble.into()),
            ..Report::default()
        };
        (report, done.steps.len())
    })
}

/// Has the helper do it.
pub fn run(way: &Way, control: &Control, talk: &mut dyn Talk) -> Report {
    let mut early = Vec::new();
    let result = order(way, &mut early).and_then(|order| match order {
        Some(order) => ask(order, control, talk).map(|(report, _)| report),
        None => Ok(Report::default()),
    });
    let mut report = result.unwrap_or_else(|trouble| Report {
        ended: Some(trouble.into()),
        ..Report::default()
    });
    report.problems.splice(0..0, early);
    report
}

fn ask(order: Order, control: &Control, talk: &mut dyn Talk) -> Answer<(Report, usize)> {
    let mut line = Line::open(&Ask::Do(order))?;
    let mut told = (false, false);
    loop {
        match line.next_with(control, &mut told)? {
            Say::Progress(now) => talk.progress(&now),
            Say::Clash(clash) => {
                let answer: OnClash = talk.clash(&clash);
                write(&mut line.to, &Tell::Clash(answer))?;
            }
            Say::Ended(report) => return Ok((report, 0)),
            Say::Undone(report, left) => return Ok((report, left)),
            _ => return odd(),
        }
    }
}

/// With the real places, as the helper follows no links. What isn't there anymore is a problem.
fn order(way: &Way, problems: &mut Vec<engine::Problem>) -> Answer<Option<Order>> {
    let mut things = |paths: &[PathBuf]| -> Vec<Thing> {
        let mut found = Vec::with_capacity(paths.len());
        for path in paths {
            match thing(path) {
                Ok(one) => found.push(one),
                Err(fault) => problems.push(engine::Problem {
                    path: path.clone(),
                    fault,
                }),
            }
        }
        found
    };
    let some = |things: Vec<Thing>, order: fn(Vec<Thing>) -> Order| {
        (!things.is_empty()).then(|| order(things))
    };
    Ok(match way {
        Way::Copy(from, into) => {
            let (from, into) = (things(from), real(into));
            (!from.is_empty()).then_some(Order::Copy { from, into })
        }
        Way::Move(from, into) => {
            let (from, into) = (things(from), real(into));
            (!from.is_empty()).then_some(Order::Move { from, into })
        }
        Way::Rename(path, name) => Some(Order::Rename {
            what: thing(path).map_err(Trouble::Fault)?,
            name: name.clone(),
        }),
        Way::Folder(into, name) => Some(Order::Folder {
            into: real(into),
            name: name.clone(),
        }),
        Way::Trash(paths) => some(things(paths), Order::Trash),
        Way::Delete(paths) => some(things(paths), Order::Delete),
        Way::PutBack(all) => Some(Order::PutBack(all.clone())),
        Way::Empty(all) => Some(Order::Empty(all.clone())),
    })
}

fn thing(path: &Path) -> Result<Thing, Fault> {
    let path = real_of(path);
    match Thing::at(&path) {
        // Only the helper can look into its folder.
        Err(Fault::NotAllowed) => Ok(Thing {
            id: about(&path)?.id(),
            path,
        }),
        thing => thing,
    }
}

/// Where a folder really is. If we may not look that far, it is taken as it is.
fn real(folder: &Path) -> PathBuf {
    if let Ok(real) = fs::canonicalize(folder) {
        return real;
    }
    match (folder.parent(), folder.file_name()) {
        (Some(parent), Some(name)) => real(parent).join(name),
        _ => folder.to_path_buf(),
    }
}

/// The same for anything: a link stays the link.
fn real_of(path: &Path) -> PathBuf {
    match (path.parent(), path.file_name()) {
        (Some(folder), Some(name)) => real(folder).join(name),
        _ => path.to_path_buf(),
    }
}
