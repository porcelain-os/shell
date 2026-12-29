//! Where a person's things are: the home folder, what apps keep in it, and the usual folders,
//! which can have other names (`Dokumenty`) or be somewhere else.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

pub fn home() -> PathBuf {
    env::var_os("HOME").map_or_else(|| "/".into(), PathBuf::from)
}

/// Settings of apps.
pub fn config() -> PathBuf {
    own("XDG_CONFIG_HOME", ".config")
}

/// What apps keep.
pub fn data() -> PathBuf {
    own("XDG_DATA_HOME", ".local/share")
}

/// What apps remember for the next time.
pub fn state() -> PathBuf {
    own("XDG_STATE_HOME", ".local/state")
}

/// The specification says to ignore paths that aren't absolute.
fn own(variable: &str, usual: &str) -> PathBuf {
    let set = env::var_os(variable).map(PathBuf::from);
    set.filter(|path| path.is_absolute())
        .unwrap_or_else(|| home().join(usual))
}

/// Where apps, icons and kinds of files are listed: the person's own first, then the system's.
pub fn all_data() -> Vec<PathBuf> {
    let system = env::var("XDG_DATA_DIRS").unwrap_or_default();
    let system = match system.as_str() {
        "" => "/usr/local/share:/usr/share",
        set => set,
    };
    let system = system.split(':').filter(|path| !path.is_empty());
    let system = system.map(PathBuf::from);
    [data()].into_iter().chain(system).collect()
}

/// The person's names for the usual folders.
pub struct Names {
    text: String,
    home: PathBuf,
}

impl Names {
    pub fn load() -> Self {
        let text = fs::read_to_string(config().join("user-dirs.dirs"));
        Self {
            text: text.unwrap_or_default(),
            home: home(),
        }
    }

    /// The folder for `key`, like `MUSIC`; `usual` in the home folder if the person has said
    /// nothing. `None` if it was turned off, which is written as the home folder itself.
    pub fn folder(&self, key: &str, usual: &str) -> Option<PathBuf> {
        let folder = named(&self.text, key, &self.home);
        let folder = folder.unwrap_or_else(|| self.home.join(usual));
        Some(folder).filter(|folder| *folder != self.home)
    }
}

/// One line of user-dirs.dirs, like `XDG_MUSIC_DIR="$HOME/Music"`.
fn named(text: &str, key: &str, home: &Path) -> Option<PathBuf> {
    let start = format!("XDG_{key}_DIR=");
    let line = text
        .lines()
        .find_map(|line| line.trim().strip_prefix(&start))?;
    let path = line.trim().trim_matches('"').replace('\\', "");
    match path.strip_prefix("$HOME") {
        Some(rest) => Some(home.join(rest.trim_start_matches('/'))),
        None => Some(PathBuf::from(path)).filter(|path| path.is_absolute()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_with_other_names() {
        let names = Names {
            text: "# comment\nXDG_MUSIC_DIR=\"$HOME/Moje\\ hudba\"\nXDG_VIDEOS_DIR=\"/big/v\"\n\
                   XDG_PICTURES_DIR=\"$HOME/\"\nXDG_DOWNLOAD_DIR=\"somewhere\"\n"
                .into(),
            home: "/home/u".into(),
        };
        let folder = |key| names.folder(key, "Usual");
        assert_eq!(folder("MUSIC"), Some("/home/u/Moje hudba".into()));
        assert_eq!(folder("VIDEOS"), Some("/big/v".into()));
        assert_eq!(folder("PICTURES"), None, "turned off");
        assert_eq!(folder("DOCUMENTS"), Some("/home/u/Usual".into()));
        assert_eq!(folder("DOWNLOAD"), Some("/home/u/Usual".into()));
    }
}
