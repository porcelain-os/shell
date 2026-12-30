//! .deb: an `ar` archive with two packed tar archives in it, the package's head and its files.

use std::io::{BufRead, Read, Seek, SeekFrom, copy, sink};

use anyhow::{Context as _, bail, ensure};

use super::{About, Finds, Kind, unpacked};

/// The head is a few kilobytes of text and scripts.
const LARGEST_HEAD: u64 = 16 << 20;

pub const START: &[u8; 8] = b"!<arch>\n";

/// One of the parts of an `ar` archive: its name and its size.
fn part(head: &[u8; 60]) -> anyhow::Result<(&str, u64)> {
    let text = |range: std::ops::Range<usize>| std::str::from_utf8(&head[range]).map(str::trim);
    let size = text(48..58)?.parse().context("a broken archive")?;
    Ok((text(0..16)?.trim_end_matches('/'), size))
}

/// A download that stopped halfway should be noticed at once, not after half a minute of installing.
pub fn is_whole(file: &mut (impl Read + Seek), length: u64) -> anyhow::Result<()> {
    let mut at = START.len() as u64;
    while at < length {
        file.seek(SeekFrom::Start(at))?;
        let mut head = [0; 60];
        file.read_exact(&mut head)?;
        let (_, size) = part(&head)?;
        at = at.saturating_add(60).saturating_add(size);
        ensure!(at <= length, "a part of it is missing");
        at += size % 2;
    }
    Ok(())
}

pub fn look(mut file: impl BufRead, finds: &mut Finds) -> anyhow::Result<()> {
    file.read_exact(&mut [0; 8])?;
    let mut knows = false;
    loop {
        let mut head = [0; 60];
        if file.fill_buf()?.is_empty() {
            return Ok(());
        }
        file.read_exact(&mut head)?;
        let (name, size) = part(&head)?;
        let mut part = (&mut file).take(size);
        if let Some(how) = name.strip_prefix("control.tar") {
            let about = control(unpacked(&mut part, how.trim_start_matches('.'))?)?;
            finds.about(about)?;
            knows = true;
        } else if let Some(how) = name.strip_prefix("data.tar") {
            if !knows {
                bail!("a package without a head");
            }
            return files(unpacked(&mut part, how.trim_start_matches('.'))?, finds);
        }
        copy(&mut part, &mut sink())?;
        if size % 2 == 1 {
            file.read_exact(&mut [0])?;
        }
    }
}

fn control(packed: impl Read) -> anyhow::Result<About> {
    let mut archive = tar::Archive::new(packed.take(LARGEST_HEAD));
    for entry in archive.entries()? {
        let mut entry = entry?;
        if super::clean(&entry.path()?.to_string_lossy()) != "control" {
            continue;
        }
        let mut text = String::new();
        entry.read_to_string(&mut text)?;
        return about(&text);
    }
    bail!("a package without a head")
}

fn about(text: &str) -> anyhow::Result<About> {
    let get = |name: &str| {
        let mut lines = text.lines().filter_map(|line| line.split_once(':'));
        let found = lines.find(|(key, _)| key.eq_ignore_ascii_case(name));
        found.map(|(_, value)| value.trim())
    };
    let needs = [get("Depends"), get("Pre-Depends")];
    let mut needs = needs
        .into_iter()
        .flatten()
        .flat_map(|all| all.split([',', '|']));
    Ok(About {
        kind: Kind::Debian,
        package: get("Package").context("no name")?.to_owned(),
        version: get("Version").unwrap_or_default().to_owned(),
        machine: get("Architecture").unwrap_or("all").to_owned(),
        driver: needs.any(|one| one.split_whitespace().next() == Some("dkms")),
    })
}

fn files(unpacked: impl Read, finds: &mut Finds) -> anyhow::Result<()> {
    let mut archive = tar::Archive::new(unpacked);
    for entry in archive.entries()? {
        let mut entry = entry?;
        let path = entry.path()?.to_string_lossy().into_owned();
        let kind = entry.header().entry_type();
        if kind.is_symlink() {
            if let Some(target) = entry.link_name()? {
                finds.link(&path, &target.to_string_lossy());
            }
        } else if kind.is_file() {
            let size = entry.size();
            finds.file(&path, size, &mut entry)?;
        }
        if finds.done {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notices_what_is_missing() {
        let mut file = START.to_vec();
        for (name, size) in [("debian-binary", 3), ("data.tar.xz", 40)] {
            file.extend(format!("{name:<48}{size:<10}`\n").bytes());
            file.extend(vec![0; size + size % 2]);
        }
        let whole = |n: usize| is_whole(&mut std::io::Cursor::new(&file[..n]), n as u64).is_ok();
        assert!(whole(file.len()));
        assert!(!whole(file.len() - 1) && !whole(100));
    }

    #[test]
    fn reads_a_head() {
        let text = "Package: virtualbox-7.1\nVersion: 7.1.4\nArchitecture: amd64\nDepends: libc6 (>= 2.34)\nPre-Depends: x | dkms (>= 2)\n";
        let about = about(text).unwrap();
        assert_eq!(about.package, "virtualbox-7.1");
        assert_eq!(about.machine, "amd64");
        assert!(about.driver);
        assert!(super::about("Version: 1\n").is_err());
    }
}
