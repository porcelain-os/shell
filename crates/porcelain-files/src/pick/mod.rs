//! The window that every program opens and saves files with. Programs ask the system's portal, and
//! that asks us, over the bus: `portal` hears it and starts a program with this window for each
//! question. The question comes in as JSON, and so does the answer go out.

use std::io::{Read as _, Write as _};
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::path::{Path, PathBuf};
use std::{ffi::OsString, io};

use anyhow::Context as _;
use serde::{Deserialize, Serialize};

mod kept;
pub mod kinds;
pub mod parent;
pub mod portal;
mod window;

pub use kinds::{Rule, Type};
pub use window::{Pick, open};

/// What the window says as soon as it is on the screen.
const SHOWN: u8 = b'\n';

/// A path, or a name. JSON has no words for those that aren't text.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Vec<u8>", into = "Vec<u8>")]
pub struct Raw(pub PathBuf);

impl From<Vec<u8>> for Raw {
    fn from(bytes: Vec<u8>) -> Self {
        Self(OsString::from_vec(bytes).into())
    }
}

impl From<Raw> for Vec<u8> {
    fn from(raw: Raw) -> Self {
        raw.0.into_os_string().into_vec()
    }
}

impl From<PathBuf> for Raw {
    fn from(path: PathBuf) -> Self {
        Self(path)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum What {
    /// One that is there, or several.
    Files {
        several: bool,
    },
    Folders {
        several: bool,
    },
    /// Where to save something, and its name.
    Save {
        name: String,
    },
    /// Where to save all of these, whose names are known.
    SaveAll {
        names: Vec<Raw>,
    },
}

/// Something else that the program wants to know. Without any choices it is on or off, which the
/// portal writes as "true" and "false".
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Extra {
    pub id: String,
    pub name: String,
    /// What the program calls them, and what the person sees.
    pub choices: Vec<(String, String)>,
    pub now: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Question {
    pub what: What,
    pub title: String,
    /// What the button says, if the program has a word for it.
    pub yes: String,
    /// Which program asks, if the system knows it.
    pub app: String,
    /// The name of its window, which this one stays in front of.
    pub parent: String,
    pub folder: Option<Raw>,
    pub types: Vec<Type>,
    pub kind: usize,
    pub extras: Vec<Extra>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    pub files: Vec<Raw>,
    /// Which of the types was picked.
    pub kind: usize,
    pub extras: Vec<(String, String)>,
}

impl Answer {
    pub fn paths(&self) -> Vec<&Path> {
        self.files.iter().map(|raw| raw.0.as_path()).collect()
    }
}

/// Asks what comes in, and prints the answer: nothing if the person thought better of it.
pub fn run() -> anyhow::Result<()> {
    let mut text = Vec::new();
    io::stdin().read_to_end(&mut text)?;
    let question: Question = serde_json::from_slice(&text).context("no question")?;
    let answer = window::run(question)?;
    let mut out = io::stdout().lock();
    serde_json::to_writer(&mut out, &answer)?;
    out.flush()?;
    Ok(())
}

/// Tells who started this that the person sees the window.
fn is_shown() {
    let mut out = io::stdout().lock();
    let _ = out.write_all(&[SHOWN]).and_then(|()| out.flush());
}

/// "file:///home/anna/A%20b" for "/home/anna/A b".
fn uri(path: &Path) -> String {
    let mut uri = String::from("file://");
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            uri.push(byte.into());
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}
