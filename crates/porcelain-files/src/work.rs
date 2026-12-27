//! Copying, moving and the like, each on a thread of its own. The window hears how far it is, and
//! is asked when a name is taken.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::time::Instant;

use porcelain_disks::{Trouble, Volume};
use porcelain_files_engine::{
    Clash, Control, Count, Fault, OnClash, Phase, Progress, Report, Talk,
};
use porcelain_files_helper::{State, Trouble as Refused};

use crate::openers::Openers;
use crate::words;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Deed {
    Copy,
    Move,
    Trash,
    PutBack,
    Delete,
    Undo,
    Redo,
}

impl Deed {
    pub fn icon(self) -> &'static str {
        match self {
            Deed::Copy => "copy",
            Deed::Move => "folder",
            Deed::Trash | Deed::Delete => "trash-2",
            Deed::PutBack | Deed::Undo | Deed::Redo => "rotate-ccw",
        }
    }

    fn doing(self) -> &'static str {
        match self {
            Deed::Copy => "Copying",
            Deed::Move => "Moving",
            Deed::Trash => "Moving to Trash:",
            Deed::PutBack => "Putting back",
            Deed::Delete => "Deleting",
            Deed::Undo => "Undoing:",
            Deed::Redo => "Doing again:",
        }
    }

    /// For "3 items weren't copied".
    fn done(self) -> &'static str {
        match self {
            Deed::Copy => "copied",
            Deed::Move => "moved",
            Deed::Trash => "moved to Trash",
            Deed::PutBack => "put back",
            Deed::Delete => "deleted",
            Deed::Undo => "undone",
            Deed::Redo => "done again",
        }
    }
}

/// What the thread says.
pub enum Told {
    Progress(u64, Progress),
    /// What it asks, whether it asked before, and where the answer goes: also
    /// whether it is meant for all the others.
    Clash(Clash, bool, Sender<(OnClash, bool)>),
    Ended(u64, Report),
    /// What was cut off in the middle of being deleted, the last time.
    Leftovers(Vec<PathBuf>),
    /// No app is set for it: these say that they open it.
    Unopened(PathBuf, Openers),
    /// A video, and there is no decoder for it.
    Needs(PathBuf),
    /// How it goes with the decoder.
    Getter(u64, crate::film::fetch::Step),
    /// All sticks that are in now.
    Sticks(Vec<Volume>),
    /// One that was asked for is open, or not.
    Opened(Volume, Result<PathBuf, Trouble>),
    /// These are let go, or not.
    Ejected(Vec<Volume>, Result<(), Trouble>),
    /// What is in the things that the question with this number is about.
    Inside(i32, Count),
    /// Whether sudo mode can be offered.
    Sudo(bool),
    /// It may be turned on, or not. And whether the password was given for it just now.
    MaySudo(Result<State, Refused>, bool),
}

/// One piece of work that is going on.
pub struct Work {
    pub id: u64,
    pub deed: Deed,
    /// The name of where it goes, if it goes somewhere.
    pub to: Option<String>,
    /// Where it reads and writes. `None` if it can't be told.
    touches: Option<Vec<PathBuf>>,
    pub control: Control,
    pub paused: bool,
    pub start: Instant,
    pub now: Progress,
    /// When the first byte was written.
    moving: Option<(Instant, u64)>,
    /// Whether it said anything yet.
    pub told: bool,
}

impl Work {
    pub fn new(id: u64, deed: Deed, to: Option<String>, touches: Option<Vec<PathBuf>>) -> Self {
        Self {
            id,
            deed,
            to,
            touches,
            control: Control::new(),
            paused: false,
            start: Instant::now(),
            now: Progress::default(),
            moving: None,
            told: false,
        }
    }

    /// Whether it may still need what is there.
    pub fn needs(&self, folder: &Path) -> bool {
        let touches = self.touches.as_ref();
        touches.is_none_or(|all| all.iter().any(|path| path.starts_with(folder)))
    }

    pub fn progress(&mut self, now: Progress) {
        if self.moving.is_none() && now.phase == Phase::Working {
            self.moving = Some((Instant::now(), now.written()));
        }
        self.now = now;
        self.told = true;
    }

    /// "Copying 248 items to Backup"
    pub fn title(&self) -> String {
        let mut title = self.deed.doing().to_owned();
        if self.now.all_items > 0 {
            title = format!("{title} {}", words::items(self.now.all_items));
        }
        match &self.to {
            Some(to) => format!("{title} to {to}"),
            None => title,
        }
    }

    /// "3.1 of 7.4 GB, about 2 minutes left"
    pub fn under(&self) -> String {
        let now = &self.now;
        match now.phase {
            Phase::Counting => "Counting".into(),
            // Pulling a stick out now would lose it.
            Phase::Finishing => "Finishing".into(),
            // One file, however big, goes all at once. Nobody can tell how far it is.
            Phase::Working if now.all_bytes == 0 && now.all_items <= 1 => "Working".into(),
            Phase::Working if now.all_bytes == 0 => {
                format!("{} of {}", now.items, words::items(now.all_items))
            }
            Phase::Working => {
                let far = format!(
                    "{} of {}",
                    words::size(now.bytes),
                    words::size(now.all_bytes)
                );
                match self.left() {
                    Some(left) if !self.paused => format!("{far}, {}", words::left(left)),
                    _ => far,
                }
            }
        }
    }

    /// Seconds, once it is known how fast it goes.
    fn left(&self) -> Option<f64> {
        let (start, before) = self.moving?;
        let took = start.elapsed().as_secs_f64();
        let done = self.now.written().saturating_sub(before) as f64;
        (took > 2. && done > 0.).then(|| self.now.to_write() as f64 * took / done)
    }

    pub fn value(&self) -> f32 {
        let part = |done: u64, all: u64| done as f32 / all.max(1) as f32;
        match self.now.phase {
            Phase::Counting => 0.,
            Phase::Finishing => 1.,
            Phase::Working if self.now.all_bytes > 0 => part(self.now.bytes, self.now.all_bytes),
            Phase::Working => part(self.now.items, self.now.all_items),
        }
    }
}

/// What to say when not all of it was done: a title, and why.
pub fn trouble(deed: Deed, report: &Report) -> Option<(String, String)> {
    let name = |path: &PathBuf| {
        let name = path.file_name().unwrap_or(path.as_os_str());
        name.to_string_lossy().into_owned()
    };
    match &report.ended {
        Some(Fault::Stopped) => return None,
        Some(fault) => {
            let text = match fault {
                Fault::NoSpace { needed, free } if *needed > 0 => format!(
                    "{} needed, {} free",
                    words::size(*needed),
                    words::size(*free)
                ),
                _ => format!("Not everything was {}", deed.done()),
            };
            return Some((fault.to_string(), text));
        }
        None => {}
    }
    match &report.problems[..] {
        [] => None,
        [one] => Some((
            format!("“{}” wasn't {}", name(&one.path), deed.done()),
            one.fault.to_string(),
        )),
        [first, ..] => Some((
            format!(
                "{} weren't {}",
                words::items(report.problems.len() as u64),
                deed.done()
            ),
            format!("“{}”: {}", name(&first.path), first.fault),
        )),
    }
}

/// The folders that these are in, each once, as far as they are next to each other. There can be
/// 100,000 things in one.
pub fn folders<'a>(all: impl Iterator<Item = &'a Path>) -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = Vec::new();
    for folder in all.filter_map(Path::parent) {
        if folders.last().is_none_or(|last| last != folder) {
            folders.push(folder.to_path_buf());
        }
    }
    folders
}

/// Speaks for the work to the window.
pub struct Talker<F: Fn(Told)> {
    pub id: u64,
    pub tell: F,
    /// The answer for all others, for files and for two folders.
    pub always: [Option<OnClash>; 2],
    pub asked: bool,
}

impl<F: Fn(Told)> Talk for Talker<F> {
    fn progress(&mut self, now: &Progress) {
        (self.tell)(Told::Progress(self.id, now.clone()));
    }

    fn clash(&mut self, clash: &Clash) -> OnClash {
        let always = &mut self.always[usize::from(clash.both_folders)];
        if let Some(answer) = *always {
            return answer;
        }
        let (reply, answer) = channel();
        (self.tell)(Told::Clash(clash.clone(), self.asked, reply));
        self.asked = true;
        // Without an answer the window is gone.
        let (answer, all) = answer.recv().unwrap_or((OnClash::Stop, false));
        if all {
            *always = Some(answer);
        }
        answer
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use porcelain_files_engine::Problem;
    use std::time::Duration;

    #[test]
    fn empty_stretches_are_no_speed() {
        let mut work = Work::new(1, Deed::Copy, None, None);
        work.moving = Some((Instant::now() - Duration::from_secs(10), 0));
        work.now = Progress {
            phase: Phase::Working,
            bytes: 31_000_000_000,
            all_bytes: 40_000_000_000,
            empty: 30_000_000_000,
            all_empty: 37_000_000_000,
            ..Progress::default()
        };
        // 1 GB in 10 seconds, and 2 more to write.
        let left = work.left().unwrap();
        assert!((20. ..21.).contains(&left), "{left}");
    }

    #[test]
    fn what_went_wrong() {
        let problem = |path: &str| Problem {
            path: path.into(),
            fault: Fault::NotAllowed,
        };
        let mut report = Report::default();
        assert_eq!(trouble(Deed::Copy, &report), None);
        report.problems.push(problem("/a/b.txt"));
        assert_eq!(
            trouble(Deed::Copy, &report),
            Some(("“b.txt” wasn't copied".into(), "Not allowed".into()))
        );
        report.problems.push(problem("/a/c.txt"));
        assert_eq!(
            trouble(Deed::Move, &report),
            Some((
                "2 items weren't moved".into(),
                "“b.txt”: Not allowed".into()
            ))
        );
        report.ended = Some(Fault::NoSpace {
            needed: 2_000_000,
            free: 5000,
        });
        assert_eq!(
            trouble(Deed::Copy, &report),
            Some((
                "The disk is full".into(),
                "2.0 MB needed, 5.0 KB free".into()
            ))
        );
        report.ended = Some(Fault::Stopped);
        assert_eq!(trouble(Deed::Copy, &report), None);
    }
}
