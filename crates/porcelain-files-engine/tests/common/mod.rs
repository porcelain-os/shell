//! Folders to try things in, and pictures of them to compare.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

use porcelain_files_engine::{
    Clash, Control, Fault, OnClash, OnProblem, Problem, Progress, Quiet, Report, Talk,
};

/// The disk with the home folder. All tests share one home, as they share one environment.
fn base() -> &'static Path {
    static BASE: OnceLock<PathBuf> = OnceLock::new();
    BASE.get_or_init(|| {
        let base = std::env::var_os("FILES_TEST_HOME").map(PathBuf::from);
        let base = base.unwrap_or_else(|| PathBuf::from(env!("CARGO_TARGET_TMPDIR")));
        let base = base.join(format!("files-{}", std::process::id()));
        fs::create_dir_all(base.join("home")).unwrap();
        // SAFETY: before any other thread here reads it, as they all wait for this.
        unsafe {
            std::env::set_var("HOME", base.join("home"));
            std::env::remove_var("XDG_DATA_HOME");
            std::env::remove_var("XDG_STATE_HOME");
        }
        fs::canonicalize(base).unwrap()
    })
}

/// Another disk: the one given, or the one in memory.
pub fn other_base() -> PathBuf {
    base();
    std::env::var_os("FILES_TEST_DISK").map_or_else(|| "/dev/shm".into(), PathBuf::from)
}

pub fn home() -> PathBuf {
    base().join("home")
}

/// A folder that is gone after the test.
pub struct Temp(pub PathBuf);

impl Temp {
    pub fn here() -> Self {
        Self::in_(base())
    }

    pub fn other_disk() -> Self {
        let temp = Self::in_(&other_base());
        let device = |path: &Path| fs::metadata(path).unwrap().dev();
        assert_ne!(device(&temp.0), device(base()), "it has to be another disk");
        temp
    }

    fn in_(folder: &Path) -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let path = folder.join(format!("try-{}-{count}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    pub fn path(&self, path: &str) -> PathBuf {
        self.0.join(path)
    }

    /// A file, and the folders around it.
    pub fn file(&self, path: &str, content: impl AsRef<[u8]>) -> PathBuf {
        let path = self.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
        path
    }

    pub fn folder(&self, path: &str) -> PathBuf {
        let path = self.path(path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    pub fn look(&self) -> Tree {
        look(&self.0)
    }

    /// Whether the disk has links and permissions.
    pub fn is_full_disk(&self) -> bool {
        let link = self.path("a-link");
        let works = std::os::unix::fs::symlink("x", &link).is_ok();
        let _ = fs::remove_file(&link);
        works
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::process::Command::new("chmod")
            .args(["-R", "u+rwx"])
            .arg(&self.0)
            .stderr(std::process::Stdio::null())
            .status();
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn is_root() -> bool {
    rustix::process::geteuid().is_root()
}

/// All that is in a folder: what each thing is, and its content.
pub type Tree = BTreeMap<String, String>;

pub fn look(folder: &Path) -> Tree {
    let mut tree = Tree::new();
    let mut waiting = vec![folder.to_path_buf()];
    while let Some(path) = waiting.pop() {
        for entry in fs::read_dir(&path).unwrap() {
            let path = entry.unwrap().path();
            let name = path.strip_prefix(folder).unwrap().to_string_lossy();
            let meta = fs::symlink_metadata(&path).unwrap();
            let what = if meta.is_dir() {
                waiting.push(path.clone());
                "folder".to_owned()
            } else if meta.is_symlink() {
                format!("link to {}", fs::read_link(&path).unwrap().display())
            } else {
                let content = fs::read(&path).unwrap();
                // Long ones by their sum.
                let sum = content.iter().fold(content.len() as u64, |sum, &byte| {
                    sum.wrapping_mul(1_099_511_628_211)
                        .wrapping_add(byte.into())
                });
                match std::str::from_utf8(&content) {
                    Ok(text) if text.len() < 100 => format!("file {text}"),
                    _ => format!("file of {} {sum:x}", content.len()),
                }
            };
            tree.insert(name.into_owned(), what);
        }
    }
    tree
}

pub fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().permissions().mode() & 0o777
}

/// No hidden pieces anywhere in there.
pub fn has_pieces(folder: &Path) -> bool {
    look(folder)
        .keys()
        .any(|name| name.contains(".porcelain-part-"))
}

pub fn copy(from: &[&PathBuf], into: &Path) -> Report {
    let from: Vec<_> = from.iter().map(|path| path.to_path_buf()).collect();
    porcelain_files_engine::copy(&from, into, &Control::new(), &mut Quiet)
}

pub fn move_to(from: &[&PathBuf], into: &Path) -> Report {
    let from: Vec<_> = from.iter().map(|path| path.to_path_buf()).collect();
    porcelain_files_engine::move_to(&from, into, &Control::new(), &mut Quiet)
}

pub fn undo(report: &Report) -> Report {
    porcelain_files_engine::undo(&report.done, &Control::new(), &mut Quiet)
}

#[track_caller]
pub fn whole(report: Report) -> Report {
    assert!(report.is_whole(), "{report:?}");
    report
}

/// Answers every clash the same way, and calls `on` with every bit of news.
pub struct Answers<F: FnMut(&Progress)> {
    pub clash: OnClash,
    pub on: F,
}

impl<F: FnMut(&Progress)> Talk for Answers<F> {
    fn progress(&mut self, now: &Progress) {
        (self.on)(now);
    }
    fn clash(&mut self, _: &Clash) -> OnClash {
        self.clash
    }
    fn problem(&mut self, _: &Problem) -> OnProblem {
        OnProblem::Skip
    }
}

pub fn answer(clash: OnClash) -> Answers<fn(&Progress)> {
    Answers { clash, on: |_| {} }
}

#[track_caller]
pub fn one_problem(report: &Report) -> &Fault {
    assert_eq!(report.problems.len(), 1, "{report:?}");
    &report.problems[0].fault
}
