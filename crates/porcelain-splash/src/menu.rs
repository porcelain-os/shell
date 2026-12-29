//! Hides the boot menu, on computers that were installed with it too. Runs whenever the login screen
//! has appeared: that start worked, and the menu can stay hidden the next time.
//!
//! GRUB reads `custom.cfg` after its own settings. The variable is in its environment file, which it
//! can only write on simple file systems: on others the menu is always hidden.

use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::Path;

use anyhow::{Context, Result};
use rustix::fs::{StatVfsMountFlags, statvfs};
use rustix::mount::{MountFlags, mount_remount};

const SETTINGS: &str = include_str!("../../../data/boot/porcelain.cfg");
const HEADER: &str = "# GRUB Environment Block\n";
/// GRUB only accepts exactly this many bytes.
const SIZE: usize = 1024;
const STARTED: &str = "porcelain_started";

/// Adds `name=value` to an environment block, or replaces it there. What isn't one becomes a new one.
fn with(block: &str, name: &str, value: &str) -> Option<String> {
    let lines = block.strip_prefix(HEADER).unwrap_or_default().lines();
    let kept = lines.filter(|line| {
        !line.starts_with('#') && line.split_once('=').is_some_and(|(at, _)| at != name)
    });
    let mut new = String::from(HEADER);
    kept.for_each(|line| new.extend([line, "\n"]));
    new.extend([name, "=", value, "\n"]);
    let left = SIZE.checked_sub(new.len())?;
    new.extend(std::iter::repeat_n('#', left));
    Some(new)
}

/// Whether GRUB can write to files there.
fn writable(folder: &Path) -> Result<bool> {
    const EXT4: u64 = 0xef53;
    const XFS: u64 = 0x5846_5342;
    const FAT: u64 = 0x4d44;
    let kind = rustix::fs::statfs(folder)?.f_type as u64;
    Ok([EXT4, XFS, FAT].contains(&kind))
}

/// Lifts a write protection from a mounted folder, only for this program: its service has mounts of its own.
pub fn unprotect(folder: &Path) -> Result<()> {
    if statvfs(folder)?.f_flag.contains(StatVfsMountFlags::RDONLY) {
        // The file system itself, not only this view of it: an installed system mounts it read-only.
        mount_remount(folder, MountFlags::empty(), "").context("it stays read-only")?;
    }
    Ok(())
}

fn read(path: &Path) -> Result<Option<String>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(String::from_utf8_lossy(&bytes).into_owned())),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).with_context(|| path.display().to_string()),
    }
}

/// GRUB's folder is `/boot/grub2`.
pub fn hide(folder: &Path) -> Result<()> {
    if !folder.join("grub.cfg").exists() {
        return Ok(());
    }
    let custom = folder.join("custom.cfg");
    match read(&custom)? {
        Some(there) if there == SETTINGS => {}
        // Somebody's own settings.
        Some(there) if !there.starts_with("# Porcelain OS") => {}
        _ => {
            // A cut-off file could keep the computer from starting: it is there whole, or not at all.
            let new = folder.join("custom.cfg.new");
            let mut file = File::create(&new)?;
            file.write_all(SETTINGS.as_bytes())?;
            file.sync_all()?;
            fs::rename(&new, &custom)?;
            File::open(folder)?.sync_all()?;
        }
    }
    if !writable(folder)? {
        return Ok(());
    }
    let environment = folder.join("grubenv");
    let there = read(&environment)?.unwrap_or_default();
    let Some(new) = with(&there, STARTED, "1") else {
        return Ok(());
    };
    if new != there {
        // In its place, because GRUB remembers where on the disk it is.
        let options = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&environment);
        let mut file = options?;
        file.write_all(new.as_bytes())?;
        file.set_len(SIZE as u64)?;
        file.sync_all()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_block_keeps_its_size_and_the_other_values() {
        let first = with("", STARTED, "0").unwrap();
        assert_eq!(first.len(), SIZE);
        assert!(first.starts_with("# GRUB Environment Block\nporcelain_started=0\n####"));
        let other = with(&first, "saved_entry", "1").unwrap();
        let both = with(&other, STARTED, "1").unwrap();
        assert!(
            both.contains("\nsaved_entry=1\nporcelain_started=1\n#"),
            "{both}"
        );
        assert_eq!(
            (both.len(), both.matches("porcelain_started").count()),
            (SIZE, 1)
        );
        // A full one is left alone.
        assert_eq!(with(&both, "long", &"x".repeat(SIZE)), None);
    }

    #[test]
    fn the_settings_are_written_once_and_never_over_somebodys_own() {
        let folder = std::env::temp_dir().join(format!("porcelain-menu-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        hide(&folder).unwrap();
        assert!(!folder.join("custom.cfg").exists(), "there is no GRUB here");
        fs::write(folder.join("grub.cfg"), "").unwrap();
        hide(&folder).unwrap();
        let custom = || fs::read_to_string(folder.join("custom.cfg")).unwrap();
        assert_eq!(custom(), SETTINGS);
        fs::write(folder.join("custom.cfg"), "# Porcelain OS, an older one").unwrap();
        hide(&folder).unwrap();
        assert_eq!(custom(), SETTINGS);
        fs::write(folder.join("custom.cfg"), "set timeout=30").unwrap();
        hide(&folder).unwrap();
        assert_eq!(custom(), "set timeout=30");
        fs::remove_dir_all(&folder).unwrap();
    }
}
