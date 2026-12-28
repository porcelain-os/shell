//! What the login screen knows of each person: how their desktop looks, and their keyboard.
//!
//! It runs before anyone is logged in, so it can't read anyone's home. Everyone keeps a copy of
//! the few settings it uses, and of their own wallpaper, in one folder. Anyone can put files there
//! but not list or replace those of others, and only a file that belongs to the person counts.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read as _};
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use rustix::fs::OFlags;

use crate::config::{self, Settings};

/// Made by systemd-tmpfiles.
const FOLDER: &str = "/var/lib/porcelain-login/looks";
/// No wallpaper from Settings is larger.
const LARGEST: u64 = 64 << 20;

fn settings_file(folder: &Path, uid: u32) -> PathBuf {
    folder.join(format!("{uid}.json"))
}

fn wallpaper_file(folder: &Path, uid: u32) -> PathBuf {
    folder.join(format!("{uid}.png"))
}

/// Only what the login screen uses.
fn part(settings: &Settings) -> Settings {
    Settings {
        appearance: settings.appearance,
        displays: settings.displays.clone(),
        input: settings.input.clone(),
        wallpaper: settings.wallpaper.clone(),
        ..Settings::default()
    }
}

/// Keeps a copy for the login screen, if anything it uses changed.
pub fn save(settings: &Settings) -> anyhow::Result<()> {
    let folder = Path::new(FOLDER);
    // Not on this computer.
    if !folder.exists() {
        return Ok(());
    }
    save_in(folder, rustix::process::getuid().as_raw(), settings)
}

fn save_in(folder: &Path, uid: u32, settings: &Settings) -> anyhow::Result<()> {
    let new = part(settings);
    let old = read(&settings_file(folder, uid), uid)
        .ok()
        .and_then(|text| config::parse(std::str::from_utf8(&text).ok()?).ok());
    if old.as_ref() == Some(&new) {
        return Ok(());
    }
    // Settings gives every wallpaper a name of its own.
    let picture = wallpaper_file(folder, uid);
    match &new.wallpaper {
        Some(own) if old.is_none_or(|old| old.wallpaper.as_ref() != Some(own)) => {
            let own = fs::read(own).with_context(|| format!("can't read {}", own.display()))?;
            write(&picture, &own)?;
        }
        Some(_) => {}
        None => {
            let _ = fs::remove_file(&picture);
        }
    }
    write(&settings_file(folder, uid), &serde_json::to_vec(&new)?)
}

fn write(path: &Path, what: &[u8]) -> anyhow::Result<()> {
    let new = path.with_extension("new");
    let _ = fs::remove_file(&new);
    let write = || -> io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o644)
            .open(&new)?;
        io::Write::write_all(&mut file, what)?;
        fs::rename(&new, path)
    };
    write().with_context(|| format!("can't write {}", path.display()))
}

/// Reads a file that this person put there themself.
fn read(path: &Path, uid: u32) -> anyhow::Result<Vec<u8>> {
    let flags = OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let file: File = OpenOptions::new()
        .read(true)
        .custom_flags(flags.bits() as i32)
        .open(path)?;
    let about = file.metadata()?;
    anyhow::ensure!(
        about.is_file() && about.uid() == uid,
        "{} isn't theirs",
        path.display()
    );
    let mut what = Vec::new();
    file.take(LARGEST).read_to_end(&mut what)?;
    Ok(what)
}

/// How this person's desktop looks. Without a copy it is as after installing. The wallpaper's path
/// is only a name here: `wallpaper` has the picture.
pub fn look(uid: u32) -> Settings {
    let text = read(&settings_file(Path::new(FOLDER), uid), uid);
    text.ok()
        .and_then(|text| config::parse(std::str::from_utf8(&text).ok()?).ok())
        .unwrap_or_default()
}

/// This person's own wallpaper, as a PNG.
pub fn wallpaper(uid: u32) -> anyhow::Result<Vec<u8>> {
    read(&wallpaper_file(Path::new(FOLDER), uid), uid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_what_it_needs_and_only_from_its_owner() {
        let folder = std::env::temp_dir().join(format!("porcelain-login-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let uid = rustix::process::getuid().as_raw();
        let own = folder.join("own.png");
        fs::write(&own, b"picture").unwrap();

        let mut settings = Settings::default();
        settings.appearance.dark_mode = true;
        settings.dock.pinned = vec!["secret-app".to_owned()];
        settings.wallpaper = Some(own);
        save_in(&folder, uid, &settings).unwrap();

        let text = read(&settings_file(&folder, uid), uid).unwrap();
        let text = String::from_utf8(text).unwrap();
        assert!(!text.contains("secret-app"));
        assert!(config::parse(&text).unwrap().appearance.dark_mode);
        assert_eq!(
            read(&wallpaper_file(&folder, uid), uid).unwrap(),
            b"picture"
        );
        // Someone else's file, and a link to one.
        assert!(read(&settings_file(&folder, uid), uid + 1).is_err());
        let link = folder.join("link");
        std::os::unix::fs::symlink(settings_file(&folder, uid), &link).unwrap();
        assert!(read(&link, uid).is_err());

        settings.wallpaper = None;
        save_in(&folder, uid, &settings).unwrap();
        assert!(!wallpaper_file(&folder, uid).exists());
        fs::remove_dir_all(&folder).unwrap();
    }
}
