//! One line of JSON for everything that is said.

use std::ffi::OsStr;
use std::io::{self, BufRead, Read as _, Write};
use std::path::{Path, PathBuf};

use porcelain_files_engine::{
    About, Clash, Count, Done, Entry, Fault, Id, OnClash, Progress, Report, Trashed, wire,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// The longest order. Some hundred thousand paths fit in.
pub const LONGEST: u64 = 64 << 20; // not a design value
/// The longest from someone who may only ask whether they may, and for all that comes later.
pub const SHORT: u64 = 64 << 10; // not a design value

/// A file or folder, and which one it was when it was shown. If another one has its name by now,
/// nothing happens to that.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Thing {
    #[serde(with = "wire::path")]
    pub path: PathBuf,
    pub id: Id,
}

/// The first thing that Files says, and the only one it asks for on this connection.
#[derive(Debug, Serialize, Deserialize)]
pub enum Ask {
    State,
    /// Opens the password window.
    Allow,
    TakeBack,
    Do(Order),
}

/// All that the helper can do. There is nothing here that runs a program, or that shows or changes
/// what is in a file.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Order {
    List(#[serde(with = "wire::path")] PathBuf),
    About(#[serde(with = "wire::path")] PathBuf),
    Count(#[serde(with = "wire::paths")] Vec<PathBuf>),
    Copy {
        from: Vec<Thing>,
        #[serde(with = "wire::path")]
        into: PathBuf,
    },
    Move {
        from: Vec<Thing>,
        #[serde(with = "wire::path")]
        into: PathBuf,
    },
    Rename {
        what: Thing,
        #[serde(with = "wire::name")]
        name: Box<OsStr>,
    },
    Folder {
        #[serde(with = "wire::path")]
        into: PathBuf,
        #[serde(with = "wire::name")]
        name: Box<OsStr>,
    },
    Trash(Vec<Thing>),
    PutBack(Vec<Trashed>),
    /// For good, from the trash.
    Empty(Vec<Trashed>),
    /// For good, from where it is.
    Delete(Vec<Thing>),
    Rights {
        #[serde(with = "wire::path")]
        path: PathBuf,
        seen: Box<About>,
        mode: u32,
        inside: bool,
    },
    Owner {
        #[serde(with = "wire::path")]
        path: PathBuf,
        seen: Box<About>,
        user: u32,
        group: u32,
        inside: bool,
    },
    Undo(Done),
}

/// What Files says while something goes on. If it says nothing anymore because it's gone, the
/// work stops.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub enum Tell {
    Clash(OnClash),
    Pause(bool),
    Stop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    /// The password was given once, and not taken back since.
    pub allowed: bool,
    /// Only they can allow it.
    pub administrator: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Refusal {
    NotAnAdministrator,
    /// The password wasn't given yet.
    NotAllowed,
    /// The question was closed.
    Dismissed,
    /// There is no window that could ask for the password.
    NoWindow,
    /// More than it takes in one go.
    TooMuch,
    /// Something isn't as it should be on this computer. The system's log says what.
    Broken,
}

/// What the helper says. The last one is always one of the first group.
#[derive(Debug, Serialize, Deserialize)]
pub enum Say {
    State(State),
    Refused(Refusal),
    Ended(Report),
    /// The same, and how many steps are still to be undone.
    Undone(Report, usize),
    /// It didn't work at all.
    Failed(Fault),
    About(Box<About>),
    Count(Count),
    /// How many inside a folder were left as they are.
    Left(u64),

    Progress(Progress),
    Clash(Clash),
    /// Some of what is in a folder. An end follows.
    Entries(Vec<Entry>),
}

/// The answer to an [`Ask`], or why there is none.
pub type Answer<T> = Result<T, crate::Trouble>;

pub fn write(to: &mut impl Write, what: &impl Serialize) -> io::Result<()> {
    let mut line = serde_json::to_vec(what)?;
    line.push(b'\n');
    to.write_all(&line)
}

/// The line for what Files asks. The helper doesn't wait for it to be made, so this comes before
/// the connection. One that is too long would be sent back anyway.
pub fn line_of(ask: &Ask) -> io::Result<Vec<u8>> {
    let mut line = Vec::new();
    write(&mut line, ask)?;
    if line.len() as u64 > LONGEST {
        return Err(too_long());
    }
    Ok(line)
}

fn too_long() -> io::Error {
    io::Error::new(io::ErrorKind::FileTooLarge, "That's too much at once")
}

/// `None` when the other side is gone. An answer says more than its order: where things were, and
/// where they are now.
pub fn read<T: DeserializeOwned>(from: &mut impl BufRead) -> io::Result<Option<T>> {
    read_up_to(from, 8 * LONGEST)
}

/// The same, with a limit of its own.
pub fn read_up_to<T: DeserializeOwned>(
    from: &mut impl BufRead,
    most: u64,
) -> io::Result<Option<T>> {
    let mut line = Vec::new();
    from.by_ref().take(most).read_until(b'\n', &mut line)?;
    if line.is_empty() {
        return Ok(None);
    }
    if line.len() as u64 == most && line.last() != Some(&b'\n') {
        return Err(too_long());
    }
    if line.pop() != Some(b'\n') {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(Some(serde_json::from_slice(&line)?))
}

impl Thing {
    pub fn at(path: &Path) -> Result<Self, Fault> {
        Ok(Self {
            path: path.to_path_buf(),
            id: Id::at(path)?,
        })
    }
}
