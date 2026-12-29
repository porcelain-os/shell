//! What is installed, and where everything is: all of it in the person's own data folder.

use std::ffi::CStr;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use rustix::fs::{FlockOperation, flock};
use serde::{Deserialize, Serialize};

use crate::reader::Kind;

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Debian => "debian",
            Self::Fedora => "fedora",
        }
    }
}

/// Whose apps these are.
#[derive(Clone, Debug)]
pub struct Person {
    pub name: String,
    pub id: u32,
    pub group: u32,
    /// As it's said, like /home/anna, and where that really is, like /var/home/anna.
    pub home: PathBuf,
    pub real_home: PathBuf,
}

impl Person {
    pub fn me() -> anyhow::Result<Self> {
        let id = rustix::process::getuid().as_raw();
        // SAFETY: what it points to is copied before anything else can ask.
        let name = unsafe {
            let entry = libc::getpwuid(id);
            anyhow::ensure!(!entry.is_null(), "nobody has the number {id}");
            CStr::from_ptr((*entry).pw_name).to_str()?.to_owned()
        };
        let home = PathBuf::from(std::env::var_os("HOME").context("no home")?);
        Ok(Self {
            name,
            id,
            group: rustix::process::getgid().as_raw(),
            real_home: fs::canonicalize(&home).context("no home")?,
            home,
        })
    }
}

/// Which app: like "debian/discord".
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Id {
    pub kind: Kind,
    pub package: String,
}

impl Id {
    pub fn read(text: &str) -> Option<Self> {
        let (kind, package) = text.split_once('/')?;
        let kind = [Kind::Debian, Kind::Fedora]
            .into_iter()
            .find(|one| one.name() == kind)?;
        crate::look::is_name(package).then(|| Self {
            kind,
            package: package.to_owned(),
        })
    }

    /// In the name of a file: "debian.discord".
    pub fn file(&self) -> String {
        format!("{}.{}", self.kind.name(), self.package)
    }
}

impl std::fmt::Display for Id {
    fn fmt(&self, to: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(to, "{}/{}", self.kind.name(), self.package)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Installed {
    pub id: Id,
    pub name: String,
    pub version: String,
    /// What its files take, without what it keeps itself.
    pub bytes: u64,
    /// Entries and pictures that were put among the person's own.
    pub files: Vec<PathBuf>,
    /// The entry that opens it, without ".desktop".
    pub opens: Option<String>,
    /// How the newest download looked the last time, where updates come that way.
    #[serde(default)]
    pub newest: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    pub apps: Vec<Installed>,
}

impl State {
    pub fn find(&self, id: &Id) -> Option<&Installed> {
        self.apps.iter().find(|app| app.id == *id)
    }
}

/// Where a person's apps are.
#[derive(Clone, Debug)]
pub struct Store {
    pub folder: PathBuf,
}

impl Store {
    pub fn new() -> anyhow::Result<Self> {
        Ok(Self {
            folder: data()?.join("porcelain-apps"),
        })
    }

    fn state(&self) -> PathBuf {
        self.folder.join("apps.json")
    }

    /// What is installed. Nothing, before the first one.
    pub fn load(&self) -> anyhow::Result<State> {
        match fs::read(self.state()) {
            Ok(text) => serde_json::from_slice(&text).context("the list of apps is broken"),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(State::default()),
            Err(err) => Err(err).context("can't read the list of apps"),
        }
    }

    pub fn save(&self, state: &State) -> anyhow::Result<()> {
        write(&self.state(), serde_json::to_vec_pretty(state)?)
    }

    /// Only one program changes anything at a time. Waits for the other one.
    pub fn hold(&self) -> anyhow::Result<File> {
        fs::create_dir_all(&self.folder)?;
        let lock = File::create(self.folder.join("lock"))?;
        flock(&lock, FlockOperation::LockExclusive)?;
        Ok(lock)
    }

    /// What an app keeps for itself.
    pub fn home(&self, id: &Id) -> PathBuf {
        self.folder.join("homes").join(id.file())
    }

    /// How many bytes an app keeps for itself.
    pub fn keeps(&self, id: &Id) -> u64 {
        fn all(folder: &Path) -> u64 {
            let entries = fs::read_dir(folder).into_iter().flatten().flatten();
            let sizes = entries.filter_map(|entry| {
                let about = entry.metadata().ok()?;
                Some(if about.is_dir() {
                    all(&entry.path())
                } else {
                    about.len()
                })
            });
            sizes.sum()
        }
        all(&self.home(id))
    }

    pub fn kind(&self, kind: Kind) -> PathBuf {
        self.folder.join(kind.name())
    }

    /// The system that apps of this kind run in now. None if there is none yet.
    pub fn system(&self, kind: Kind) -> Option<PathBuf> {
        let folder = self.kind(kind);
        let now = fs::read_link(folder.join("now")).ok()?;
        let system = folder.join(now);
        system.is_dir().then_some(system)
    }
}

pub fn data() -> anyhow::Result<PathBuf> {
    let set = std::env::var_os("XDG_DATA_HOME").filter(|folder| !folder.is_empty());
    match set {
        Some(folder) => Ok(folder.into()),
        None => {
            let home = std::env::var_os("HOME").context("no home")?;
            Ok(PathBuf::from(home).join(".local/share"))
        }
    }
}

/// At once, so that nobody ever reads half of it.
pub fn write(path: &Path, what: impl AsRef<[u8]>) -> anyhow::Result<()> {
    let folder = path.parent().context("no folder")?;
    fs::create_dir_all(folder)?;
    let name = path.file_name().context("no name")?.to_string_lossy();
    let new = folder.join(format!(".{name}.new"));
    fs::write(&new, what)
        .and_then(|()| fs::rename(&new, path))
        .with_context(|| format!("can't write {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_has_one_name() {
        let id = Id::read("debian/g++-13").unwrap();
        assert_eq!(id.to_string(), "debian/g++-13");
        assert_eq!(id.file(), "debian.g++-13");
        for bad in ["discord", "arch/x", "debian/../x", "debian/-x", "debian/"] {
            assert_eq!(Id::read(bad), None, "{bad}");
        }
    }
}
