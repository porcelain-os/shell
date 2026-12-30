//! What fills the disk: the folders of the person, the apps, and the system.

use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::MetadataExt as _;
use std::path::PathBuf;

use porcelain_ui::folders;

/// Where everything of the person and the apps is. The system's own folders are on the same disk.
const DISK: &str = "/var";

#[derive(Debug, Clone, PartialEq)]
pub struct Folder {
    pub icon: &'static str,
    pub name: &'static str,
    /// What opens it in Files.
    pub path: PathBuf,
}

/// The disk's size and what is left of it, in bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Disk {
    pub total: u64,
    pub free: u64,
}

pub fn disk() -> Disk {
    let Ok(disk) = rustix::fs::statvfs(DISK) else {
        return Disk::default();
    };
    Disk {
        total: disk.f_blocks * disk.f_frsize,
        free: disk.f_bavail * disk.f_frsize,
    }
}

/// The person's folders that are there, and the trash.
pub fn folders() -> Vec<Folder> {
    let names = folders::Names::load();
    let known = [
        ("DESKTOP", "monitor", "Desktop"),
        ("DOCUMENTS", "file-text", "Documents"),
        ("DOWNLOAD", "download", "Downloads"),
        ("MUSIC", "music", "Music"),
        ("PICTURES", "image", "Pictures"),
        ("VIDEOS", "film", "Videos"),
    ];
    let folders = known.into_iter().filter_map(|(key, icon, name)| {
        Some(Folder {
            icon,
            name,
            path: names.folder(key, name)?,
        })
    });
    let trash = Folder {
        icon: "trash-2",
        name: "Trash",
        path: folders::data().join("Trash/files"),
    };
    let all = folders.chain([trash]);
    all.filter(|folder| folder.path.is_dir()).collect()
}

/// Where apps are: those for everyone, and the person's own.
pub fn apps() -> [PathBuf; 2] {
    ["/var/lib/flatpak".into(), folders::data().join("flatpak")]
}

/// How much is taken up in these folders. Files with several names count once, and other disks not at
/// all. `None` once nobody wants to know it anymore.
pub fn taken(folders: &[PathBuf], wanted: impl Fn() -> bool) -> Option<u64> {
    let mut seen = HashSet::new();
    let mut taken = 0;
    for folder in folders {
        let Ok(start) = fs::symlink_metadata(folder) else {
            continue;
        };
        let disk = start.dev();
        let mut left = vec![folder.clone()];
        while let Some(folder) = left.pop() {
            if !wanted() {
                return None;
            }
            let Ok(entries) = fs::read_dir(&folder) else {
                continue;
            };
            for entry in entries.flatten() {
                // Of a link itself, not of where it leads.
                let Ok(about) = entry.metadata() else {
                    continue;
                };
                if about.dev() != disk
                    || (about.nlink() > 1 && about.is_file() && !seen.insert(about.ino()))
                {
                    continue;
                }
                taken += about.blocks() * 512; // not a design value: what a block is, for the kernel
                if about.is_dir() {
                    left.push(entry.path());
                }
            }
        }
    }
    Some(taken)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn counts_each_file_once() {
        let folder = std::env::temp_dir().join(format!("storage-{}", std::process::id()));
        let inside = folder.join("a/b");
        fs::create_dir_all(&inside).unwrap();
        fs::write(inside.join("one"), vec![1; 100_000]).unwrap();
        let count = |of: &Path| taken(&[of.to_owned()], || true).unwrap();
        let once = count(&folder);
        assert!((100_000..200_000).contains(&once), "{once}");
        fs::hard_link(inside.join("one"), folder.join("again")).unwrap();
        std::os::unix::fs::symlink("/usr", folder.join("link")).unwrap();
        let again = count(&folder);
        assert!(again - once < 10_000, "{again}");
        assert_eq!(count(&folder.join("none")), 0);
        assert_eq!(taken(std::slice::from_ref(&folder), || false), None);
        fs::remove_dir_all(folder).unwrap();
    }
}
