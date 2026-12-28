//! What the sidebar leads to: the folders at home, the trash, and the disks.

use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::OsStringExt as _;
use std::path::{Path, PathBuf};

use porcelain_disks::Volume;

use crate::{Place, sticks};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spot {
    pub icon: &'static str,
    pub name: String,
    /// No folder at all for a stick that isn't open.
    pub place: Place,
    pub is_disk: bool,
    /// The stick that it is.
    pub stick: Option<Volume>,
    /// What the Disks window knows it by, if that shows it.
    pub device: Option<String>,
}

/// The disk that the running system is on, whatever the installer called it.
pub const SYSTEM: &str = "Porcelain";

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| "/".into(), PathBuf::from)
}

/// The folder whose files are on the desktop.
pub fn desktop() -> PathBuf {
    let home = home();
    let folder = user_folder(&user_dirs(&home), "DESKTOP", &home);
    folder
        .filter(|path| *path != home)
        .unwrap_or_else(|| home.join("Desktop"))
}

/// What the user calls the usual folders.
fn user_dirs(home: &Path) -> String {
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    let config = config.unwrap_or_else(|| home.join(".config"));
    fs::read_to_string(config.join("user-dirs.dirs")).unwrap_or_default()
}

/// Where the trash of the home folder's disk keeps what is in it.
pub fn trash_files() -> PathBuf {
    let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from);
    let data = data.filter(|path| path.is_absolute());
    data.unwrap_or_else(|| home().join(".local/share"))
        .join("Trash/files")
}

pub fn all(volumes: &[Volume]) -> Vec<Spot> {
    let home = home();
    let user = user_dirs(&home);
    let mounts = fs::read("/proc/self/mountinfo").unwrap_or_default();
    let spot = |icon, name: &str, path: PathBuf, is_disk| Spot {
        icon,
        name: name.into(),
        place: Place::Folder(path),
        is_disk,
        stick: None,
        device: None,
    };
    let mut spots = vec![spot("home", "Home", home.clone(), false)];
    let folders = [
        ("monitor", "Desktop", "DESKTOP"),
        ("file-text", "Documents", "DOCUMENTS"),
        ("download", "Downloads", "DOWNLOAD"),
        ("image", "Pictures", "PICTURES"),
        ("music", "Music", "MUSIC"),
        ("film", "Videos", "VIDEOS"),
    ];
    for (icon, name, key) in folders {
        let path = user_folder(&user, key, &home).unwrap_or_else(|| home.join(name));
        // The home folder itself means that there is none.
        if path != home && path.is_dir() {
            spots.push(spot(icon, name, path, false));
        }
    }
    spots.push(Spot {
        icon: "trash-2",
        name: "Trash".into(),
        place: Place::Trash,
        is_disk: false,
        stick: None,
        device: None,
    });
    spots.push(Spot {
        device: Some("/".into()),
        ..spot("hard-drive", SYSTEM, "/".into(), true)
    });
    for volume in volumes {
        let path = sticks::place(volume).unwrap_or(Path::new(""));
        let name = sticks::name(volume);
        spots.push(Spot {
            stick: Some(volume.clone()),
            device: Some(volume.device.clone()),
            ..spot("hard-drive", &name, path.to_path_buf(), true)
        });
    }
    let known = |path: &PathBuf| volumes.iter().any(|one| sticks::place(one) == Some(path));
    for (path, device) in disks(&mounts) {
        if known(&path) {
            continue;
        }
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        spots.push(Spot {
            device,
            ..spot("hard-drive", &name, path.clone(), true)
        });
    }
    spots
}

/// One line of user-dirs.dirs, like `XDG_MUSIC_DIR="$HOME/Music"`.
fn user_folder(text: &str, key: &str, home: &Path) -> Option<PathBuf> {
    let start = format!("XDG_{key}_DIR=");
    let line = text
        .lines()
        .find_map(|line| line.trim().strip_prefix(&start))?;
    let path = line.trim().trim_matches('"').replace("\\", "");
    match path.strip_prefix("$HOME") {
        Some(rest) => Some(home.join(rest.trim_start_matches('/'))),
        None => Some(PathBuf::from(path)).filter(|path| path.is_absolute()),
    }
}

/// Sticks and other disks that are in now, from what the system says is mounted, with their
/// devices. Folders of other computers have none, and neither has what is put together from
/// several disks.
fn disks(mounts: &[u8]) -> Vec<(PathBuf, Option<String>)> {
    let mut disks: Vec<_> = mounts
        .split(|&byte| byte == b'\n')
        .filter_map(|line| {
            let words: Vec<_> = line.split(|&byte| byte == b' ').collect();
            let path = PathBuf::from(OsString::from_vec(unescape(words.get(4)?)));
            let end = words.iter().position(|word| *word == b"-");
            let source = end.and_then(|end| words.get(end + 2));
            let device = source.and_then(|source| String::from_utf8(unescape(source)).ok());
            let is_one = |device: &String| {
                let name = device.strip_prefix("/dev/");
                name.is_some_and(|name| !name.contains('/') && !name.starts_with("dm-"))
            };
            Some((path, device.filter(is_one)))
        })
        .filter(|(path, _)| {
            let depth = path.components().count();
            // /run/media/user/NAME, and what is mounted by hand.
            (path.starts_with("/run/media") && depth == 5)
                || (path.starts_with("/media") && depth >= 3)
                || (path.starts_with("/mnt") && depth >= 2)
        })
        .collect();
    disks.sort();
    disks.dedup_by(|(a, _), (b, _)| a == b);
    disks
}

/// Spaces and the like are written there as `\040`.
fn unescape(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut rest = text;
    while let Some((&first, more)) = rest.split_first() {
        let code = more
            .get(..3)
            .and_then(|code| std::str::from_utf8(code).ok());
        let code = code.and_then(|code| u8::from_str_radix(code, 8).ok());
        match code.filter(|_| first == b'\\') {
            Some(byte) => {
                out.push(byte);
                rest = &more[3..];
            }
            None => {
                out.push(first);
                rest = more;
            }
        }
    }
    out
}

/// The spot that a folder is in: the one closest to it.
pub fn around(spots: &[Spot], place: &Place) -> Option<usize> {
    let depth = |spot: &Spot| match (&spot.place, place) {
        (Place::Trash, Place::Trash) => Some(usize::MAX),
        (Place::Folder(spot), Place::Folder(path)) if path.starts_with(spot) => {
            Some(spot.components().count())
        }
        _ => None,
    };
    let near = spots.iter().enumerate();
    let near = near.filter_map(|(i, spot)| Some((depth(spot)?, i)));
    // The first one of two that are the same.
    near.max_by_key(|&(depth, i)| (depth, usize::MAX - i))
        .map(|(_, i)| i)
}

/// The way to a folder, from home or from its disk.
pub fn way(spots: &[Spot], place: &Place) -> Vec<(String, Place)> {
    let Place::Folder(path) = place else {
        return vec![("Trash".into(), Place::Trash)];
    };
    let start = spots
        .iter()
        .filter(|spot| spot.is_disk || spot.name == "Home");
    let start: Vec<Spot> = start.cloned().collect();
    let Some(start) = around(&start, place).map(|i| start[i].clone()) else {
        return vec![(path.to_string_lossy().into(), place.clone())];
    };
    let Place::Folder(mut at) = start.place else {
        return Vec::new();
    };
    let rest = path
        .strip_prefix(&at)
        .unwrap_or(Path::new(""))
        .to_path_buf();
    let mut way = vec![(start.name, Place::Folder(at.clone()))];
    for part in &rest {
        at.push(part);
        way.push((part.to_string_lossy().into(), Place::Folder(at.clone())));
    }
    way
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_of_the_user() {
        let text = "# comment\nXDG_MUSIC_DIR=\"$HOME/Moje hudba\"\nXDG_VIDEOS_DIR=\"/big/v\"\nXDG_PICTURES_DIR=\"$HOME/\"\n";
        let home = Path::new("/home/u");
        let folder = |key| user_folder(text, key, home);
        assert_eq!(folder("MUSIC"), Some("/home/u/Moje hudba".into()));
        assert_eq!(folder("VIDEOS"), Some("/big/v".into()));
        assert_eq!(folder("PICTURES"), Some("/home/u/".into()));
        assert_eq!(folder("DOCUMENTS"), None);
    }

    #[test]
    fn disks_that_are_in() {
        let mounts = b"22 1 0:1 / / rw - xfs /dev/a rw\n\
            30 1 8:1 / /run/media/u/My\\040Stick rw - vfat /dev/b rw\n\
            31 1 8:2 / /home rw - xfs /dev/c rw\n\
            32 1 8:3 / /mnt rw - ext4 /dev/d rw\n\
            33 1 0:9 / /mnt/nas rw - nfs4 nas:/dev/x rw\n\
            34 1 0:8 / /mnt/pool rw - ext4 /dev/mapper/pool-all rw\n";
        let is = |path: &str, device: Option<&str>| (path.into(), device.map(str::to_owned));
        assert_eq!(
            disks(mounts),
            [
                is("/mnt", Some("/dev/d")),
                is("/mnt/nas", None),
                is("/mnt/pool", None),
                is("/run/media/u/My Stick", Some("/dev/b")),
            ]
        );
    }

    #[test]
    fn the_way_to_a_folder() {
        let spot = |name: &str, path: &str, is_disk| Spot {
            icon: "",
            name: name.into(),
            place: Place::Folder(path.into()),
            is_disk,
            stick: None,
            device: None,
        };
        let spots = [
            spot("Home", "/home/u", false),
            spot("Pictures", "/home/u/Pictures", false),
            spot("Porcelain", "/", true),
            // One that isn't open.
            spot("Closed", "", true),
            spot("Stick", "/run/media/u/Stick", true),
        ];
        let names = |path: &str| -> Vec<String> {
            let way = way(&spots, &Place::Folder(path.into()));
            assert_eq!(way.last().unwrap().1, Place::Folder(path.into()));
            way.into_iter().map(|(name, _)| name).collect()
        };
        assert_eq!(
            names("/home/u/Pictures/Norway"),
            ["Home", "Pictures", "Norway"]
        );
        assert_eq!(names("/run/media/u/Stick/a"), ["Stick", "a"]);
        assert_eq!(names("/"), ["Porcelain"]);
        assert_eq!(names("/usr/share"), ["Porcelain", "usr", "share"]);
        let at = |path: &str| around(&spots, &Place::Folder(path.into()));
        assert_eq!(at("/home/u/Pictures/Norway"), Some(1));
        assert_eq!(at("/home/u/Else"), Some(0));
        assert_eq!(at("/home/u2"), Some(2));
    }
}
