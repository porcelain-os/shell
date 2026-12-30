//! Who the work is for. Usually that is whoever runs it. The helper of the sudo mode runs as root
//! and works for a person: with their trash, and so that things have the right owner afterwards.

use std::fs::{self, DirBuilder, File, Metadata};
use std::io;
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, lchown};
use std::path::Path;
use std::sync::OnceLock;

use crate::sys;

#[derive(Clone, Debug)]
pub struct Person {
    pub user: u32,
    pub group: u32,
    /// Hears of everything that got a new place or name.
    pub placed: fn(&Path),
}

static PERSON: OnceLock<Person> = OnceLock::new();

/// From here on, all work in this program is done as root for this person. `$HOME` has to be theirs.
/// Only the first call counts.
pub fn works_for(person: Person) {
    let _ = PERSON.set(person);
}

pub(crate) fn person() -> Option<&'static Person> {
    PERSON.get()
}

/// Whose trash it is.
pub(crate) fn user() -> u32 {
    person().map_or_else(|| rustix::process::getuid().as_raw(), |one| one.user)
}

/// What was made here belongs to the person. On a disk without owners nothing happens.
pub(crate) fn hand_over(path: &Path) {
    if let Some(one) = person() {
        let _ = lchown(path, Some(one.user), Some(one.group));
    }
}

/// A folder in the person's trash.
pub(crate) fn make_folder(path: &Path) -> io::Result<()> {
    DirBuilder::new().mode(0o700).create(path)?;
    hand_over(path);
    Ok(())
}

/// The same with all the folders it is in.
pub(crate) fn make_folders(path: &Path) -> io::Result<()> {
    let made = match make_folder(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            make_folders(path.parent().ok_or(error)?)?;
            make_folder(path)
        }
        made => made,
    };
    match made {
        // It was there, or somebody else just made it.
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists && path.is_dir() => Ok(()),
        made => made,
    }
}

/// Something is where it should be now.
pub(crate) fn placed(path: &Path) {
    if let Some(one) = person() {
        (one.placed)(path);
    }
}

/// Who gets what is copied.
#[derive(Clone, Copy)]
pub(crate) enum Owner {
    /// Whoever copies it, which the system does by itself.
    Us,
    /// The one of the folder it goes to.
    Folder(u32, u32),
    /// The same as before.
    Same,
}

impl Owner {
    pub fn of(into: &File, moves: bool) -> Self {
        match (person(), into.metadata()) {
            (None, _) | (_, Err(_)) => Self::Us,
            (Some(_), _) if moves => Self::Same,
            (Some(_), Ok(meta)) => Self::Folder(meta.uid(), meta.gid()),
        }
    }

    /// Before it gets its rights, so that nobody can read it in between who shouldn't.
    pub fn give(self, to: &Path, before: &Metadata) {
        let (user, group) = match self {
            Self::Us => return,
            Self::Folder(user, group) => (user, group),
            Self::Same => (before.uid(), before.gid()),
        };
        // Sticks have no owners.
        let _ = lchown(to, Some(user), Some(group));
    }
}

/// The system's own disks, where nobody finds a trash. What is thrown away there goes to the one at
/// home. For all others it is on the disk itself, as always.
pub(crate) fn is_systems(top: &Path) -> bool {
    let extra = ["/run/media", "/media", "/mnt", "/var/mnt"];
    person().is_some() && !extra.iter().any(|folder| top.starts_with(folder))
}

/// A folder that is made again has the owner of the one it is in.
pub(crate) fn make_again(path: &Path) -> io::Result<()> {
    if person().is_none() {
        return fs::create_dir_all(path);
    }
    if sys::is_folder(path) {
        return Ok(());
    }
    let parent = path.parent().ok_or(io::ErrorKind::NotFound)?;
    make_again(parent)?;
    fs::create_dir(path)?;
    like_its_folder(path);
    Ok(())
}

pub(crate) fn like_its_folder(path: &Path) {
    let parent = path.parent().unwrap_or(Path::new("/"));
    if let (Some(_), Ok(folder)) = (person(), fs::metadata(parent)) {
        let _ = lchown(path, Some(folder.uid()), Some(folder.gid()));
    }
    placed(path);
}

#[cfg(test)]
mod tests {
    use std::sync::Barrier;
    use std::{env, fs, process, thread};

    use super::make_folders;

    /// As when two things are thrown away at once on a disk without a trash.
    #[test]
    fn two_make_the_same_folder() {
        let dir = env::temp_dir().join(format!("porcelain-folders-{}", process::id()));
        for round in 0..300 {
            let path = dir.join(round.to_string()).join("trash/files");
            let start = Barrier::new(4);
            thread::scope(|all| {
                for _ in 0..4 {
                    all.spawn(|| {
                        start.wait();
                        make_folders(&path).unwrap();
                    });
                }
            });
        }
        fs::remove_dir_all(&dir).unwrap();
        fs::write(&dir, "").unwrap();
        assert!(make_folders(&dir).is_err(), "a file is no folder");
        fs::remove_file(&dir).unwrap();
    }
}
