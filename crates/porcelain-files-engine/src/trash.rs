//! The trash, kept the way all Linux desktops do, so that other apps see the same one:
//! <https://specifications.freedesktop.org/trash-spec/latest/>.
//!
//! Each disk has its own. In it, `files` holds the things and `info` where each one was.

use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use chrono::{Local, NaiveDateTime};
use rustix::io::Errno;

use crate::{Fault, name, sys};

const INFO: &str = ".trashinfo";
const TIME: &str = "%Y-%m-%dT%H:%M:%S";

/// Something in the trash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trashed {
    /// Where it is now.
    pub item: PathBuf,
    /// Where it was. Not known if whoever put it there didn't say.
    pub from: Option<PathBuf>,
    pub when: Option<NaiveDateTime>,
    info: PathBuf,
}

/// One disk's trash.
struct Bin {
    folder: PathBuf,
    /// The disk's top folder, which paths in it start from. None for the one at home.
    top: Option<PathBuf>,
}

/// Puts something in the trash of its disk.
pub fn trash(path: &Path) -> Result<Trashed, Fault> {
    let meta = fs::symlink_metadata(path)?;
    let name = path.file_name().ok_or(Fault::BadName)?;
    // Its folder's real place, but if it is a link, the link itself.
    let folder = fs::canonicalize(path.parent().unwrap_or(Path::new("/")))?;
    let path = folder.join(name);
    if let Some(home) = home_bin() {
        if path.starts_with(&home.folder) {
            return Err(Fault::NoTrash);
        }
        // The trash can't go into itself.
        if meta.is_dir() && home.folder.starts_with(&path) {
            return Err(Fault::IntoItself);
        }
        if home.device() == Some(meta.dev()) && home.make().is_ok() {
            match home.take(&path, name, meta.is_dir()) {
                Err(Fault::Other(error)) if Errno::from_io_error(&error) == Some(Errno::XDEV) => {}
                result => return result,
            }
        }
    }
    let top = top_of(&folder)?;
    let bin = disk_bin(&top)?;
    if path.starts_with(&bin.folder) {
        return Err(Fault::NoTrash);
    }
    if meta.is_dir() && bin.folder.starts_with(&path) {
        return Err(Fault::IntoItself);
    }
    match bin.take(&path, name, meta.is_dir()) {
        // The top folder of the disk isn't where its files are.
        Err(Fault::Other(error)) if Errno::from_io_error(&error) == Some(Errno::XDEV) => {
            Err(Fault::NoTrash)
        }
        result => result,
    }
}

/// Puts something back where it was. A taken name gets a number, and a folder that is gone is made
/// again.
pub fn restore(trashed: &Trashed) -> Result<PathBuf, Fault> {
    let from = trashed.from.as_ref().ok_or(Fault::Gone)?;
    let (Some(folder), Some(name)) = (from.parent(), from.file_name()) else {
        return Err(Fault::BadName);
    };
    let is_dir = fs::symlink_metadata(&trashed.item)?.is_dir();
    fs::create_dir_all(folder)?;
    for name in name::numbered(name, is_dir) {
        let to = folder.join(name);
        match sys::place(&trashed.item, &to) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            result => {
                result?;
                let _ = fs::remove_file(&trashed.info);
                return Ok(to);
            }
        }
    }
    unreachable!("the numbers don't end")
}

/// Removes something in the trash for good. There is no way back.
pub fn delete_for_good(trashed: &Trashed) -> Result<(), Fault> {
    sys::remove(&trashed.item)?;
    match fs::remove_file(&trashed.info) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}

/// All that is in the trash, on every disk, newest first.
pub fn trashed() -> Vec<Trashed> {
    let tops = tops().into_iter().flat_map(|top| {
        let user = user();
        let own = Bin {
            folder: top.join(format!(".Trash-{user}")),
            top: Some(top.clone()),
        };
        shared_bin(&top).into_iter().chain([own])
    });
    let mut all: Vec<Trashed> = home_bin()
        .into_iter()
        .chain(tops)
        .flat_map(|bin| bin.all())
        .collect();
    all.sort_by(|a, b| b.when.cmp(&a.when).then_with(|| a.item.cmp(&b.item)));
    all.dedup_by(|a, b| a.item == b.item);
    all
}

impl Bin {
    fn device(&self) -> Option<u64> {
        // It may not be there yet.
        self.folder
            .ancestors()
            .find_map(|path| fs::metadata(path).ok())
            .map(|meta| meta.dev())
    }

    fn make(&self) -> io::Result<()> {
        for part in ["files", "info"] {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(self.folder.join(part))?;
        }
        Ok(())
    }

    fn take(&self, path: &Path, name: &OsStr, folder: bool) -> Result<Trashed, Fault> {
        let from = match &self.top {
            Some(top) => path.strip_prefix(top).unwrap_or(path),
            None => path,
        };
        let now = Local::now().naive_local();
        let text = format!(
            "[Trash Info]\nPath={}\nDeletionDate={}\n",
            encode(from.as_os_str().as_bytes()),
            now.format(TIME)
        );
        // Room for the ending, and a number.
        let short = name::cut(name.as_bytes(), name::LONGEST - INFO.len() - 8);
        for name in name::numbered(OsStr::from_bytes(short), folder) {
            let info = self.info_of(&name);
            // The note takes the name, then the thing follows.
            let mut file = match OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&info)
            {
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                file => file?,
            };
            let item = self.folder.join("files").join(&name);
            let placed = file
                .write_all(text.as_bytes())
                .and_then(|()| sys::place(path, &item));
            if let Err(error) = placed {
                let _ = fs::remove_file(&info);
                // Something without a note has the name.
                if error.kind() == io::ErrorKind::AlreadyExists {
                    continue;
                }
                return Err(error.into());
            }
            return Ok(Trashed {
                item,
                from: Some(path.to_path_buf()),
                // As it is read back.
                when: NaiveDateTime::parse_from_str(&now.format(TIME).to_string(), TIME).ok(),
                info,
            });
        }
        unreachable!("the numbers don't end")
    }

    fn info_of(&self, name: &OsStr) -> PathBuf {
        let mut info = name.to_owned();
        info.push(INFO);
        self.folder.join("info").join(info)
    }

    fn all(&self) -> Vec<Trashed> {
        let Ok(entries) = fs::read_dir(self.folder.join("files")) else {
            return Vec::new();
        };
        let read = |entry: fs::DirEntry| {
            let info = self.info_of(&entry.file_name());
            let text = fs::read(&info).unwrap_or_default();
            let value = |key: &[u8]| {
                text.split(|&byte| byte == b'\n')
                    .find_map(|line| line.strip_prefix(key))
            };
            let from = value(b"Path=").and_then(decode).map(PathBuf::from);
            let from = match &self.top {
                // Only what is on this disk: a stick could say anything.
                Some(top) => from
                    .filter(|path| !path.components().any(|part| part.as_os_str() == ".."))
                    .map(|path| top.join(path))
                    .filter(|path| path.starts_with(top)),
                None => from.filter(|path| path.is_absolute()),
            };
            let when = value(b"DeletionDate=")
                .and_then(|when| std::str::from_utf8(when).ok())
                .and_then(|when| NaiveDateTime::parse_from_str(when.trim(), TIME).ok());
            Trashed {
                item: entry.path(),
                from,
                when,
                info,
            }
        };
        entries.flatten().map(read).collect()
    }
}

fn user() -> u32 {
    rustix::process::getuid().as_raw()
}

fn home_bin() -> Option<Bin> {
    let data = sys::xdg("XDG_DATA_HOME", ".local/share")?;
    // The home folder can be behind a link, as /home is here.
    let data = fs::canonicalize(&data).unwrap_or(data);
    Some(Bin {
        folder: data.join("Trash"),
        top: None,
    })
}

/// A disk's trash: ours in the shared one if an administrator made that, or else our own.
fn disk_bin(top: &Path) -> Result<Bin, Fault> {
    if let Some(bin) = shared_bin(top)
        && bin.make().is_ok()
    {
        return Ok(bin);
    }
    let bin = Bin {
        folder: top.join(format!(".Trash-{}", user())),
        top: Some(top.to_path_buf()),
    };
    // Never through a link, which could lead anywhere.
    let real = |bin: &Bin| fs::symlink_metadata(&bin.folder).is_ok_and(|meta| meta.is_dir());
    match bin.make() {
        Ok(()) if real(&bin) => Ok(bin),
        Err(error)
            if matches!(
                error.raw_os_error().map(Errno::from_raw_os_error),
                Some(Errno::NOSPC | Errno::IO | Errno::ROFS)
            ) =>
        {
            Err(error.into())
        }
        _ => Err(Fault::NoTrash),
    }
}

/// `.Trash` at the top of a disk counts only if it is a real folder with the sticky bit.
fn shared_bin(top: &Path) -> Option<Bin> {
    let shared = top.join(".Trash");
    let meta = fs::symlink_metadata(&shared).ok()?;
    (meta.is_dir() && meta.mode() & 0o1000 != 0).then(|| Bin {
        folder: shared.join(user().to_string()),
        top: Some(top.to_path_buf()),
    })
}

/// The top folder of the disk that `folder` is on.
fn top_of(folder: &Path) -> Result<PathBuf, Fault> {
    let mount = |path: &Path| {
        let flags = rustix::fs::StatxFlags::MNT_ID;
        let nothing = rustix::fs::AtFlags::empty();
        rustix::fs::statx(rustix::fs::CWD, path, nothing, flags)
            .map(|stat| (stat.stx_mnt_id, stat.stx_dev_major, stat.stx_dev_minor))
    };
    let ours = mount(folder)?;
    let mut top = folder;
    while let Some(parent) = top.parent() {
        if mount(parent)? != ours {
            break;
        }
        top = parent;
    }
    Ok(top.to_path_buf())
}

/// The top folders of all disks.
fn tops() -> Vec<PathBuf> {
    let Ok(mounts) = fs::read("/proc/self/mountinfo") else {
        return Vec::new();
    };
    let mut tops: Vec<PathBuf> = mounts
        .split(|&byte| byte == b'\n')
        .filter_map(|line| {
            let line = String::from_utf8_lossy(line);
            let (mount, kind) = line.split_once(" - ")?;
            let kind = kind.split(' ').next()?;
            // Not the system's own, which aren't disks.
            let made_up = [
                "proc",
                "sysfs",
                "cgroup2",
                "devpts",
                "devtmpfs",
                "mqueue",
                "autofs",
                "debugfs",
                "tracefs",
                "securityfs",
                "pstore",
                "bpf",
                "configfs",
                "fusectl",
                "hugetlbfs",
                "efivarfs",
                "selinuxfs",
                "binfmt_misc",
                "nsfs",
            ];
            if made_up.contains(&kind) {
                return None;
            }
            Some(PathBuf::from(OsString::from_vec(unescape(
                mount.split(' ').nth(4)?.as_bytes(),
            ))))
        })
        .collect();
    tops.sort();
    tops.dedup();
    tops
}

/// The system writes a space in a path as `\040`.
fn unescape(path: &[u8]) -> Vec<u8> {
    let mut plain = Vec::with_capacity(path.len());
    let mut rest = path;
    while let Some((&byte, after)) = rest.split_first() {
        let code = after
            .get(..3)
            .filter(|_| byte == b'\\')
            .and_then(|code| std::str::from_utf8(code).ok())
            .and_then(|code| u8::from_str_radix(code, 8).ok());
        plain.push(code.unwrap_or(byte));
        rest = if code.is_some() { &after[3..] } else { after };
    }
    plain
}

/// As in web addresses: `ž` is `%C5%BE`.
fn encode(path: &[u8]) -> String {
    let mut text = String::with_capacity(path.len());
    for &byte in path {
        if byte.is_ascii_alphanumeric() || b"/-_.~".contains(&byte) {
            text.push(byte as char);
        } else {
            text.push_str(&format!("%{byte:02X}"));
        }
    }
    text
}

fn decode(text: &[u8]) -> Option<OsString> {
    let mut path = Vec::with_capacity(text.len());
    let mut rest = text;
    while let Some((&byte, after)) = rest.split_first() {
        rest = after;
        if byte == b'%' {
            let code = std::str::from_utf8(after.get(..2)?).ok()?;
            path.push(u8::from_str_radix(code, 16).ok()?);
            rest = &after[2..];
        } else {
            path.push(byte);
        }
    }
    (!path.is_empty() && !path.contains(&0)).then(|| OsString::from_vec(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_written_as_in_web_addresses() {
        let path = "/home/žofie/Moje věci/100% (2).txt";
        let text = encode(path.as_bytes());
        assert_eq!(
            text,
            "/home/%C5%BEofie/Moje%20v%C4%9Bci/100%25%20%282%29.txt"
        );
        assert_eq!(decode(text.as_bytes()).unwrap(), path);
        assert_eq!(decode(b"a%0"), None);
        assert_eq!(decode(b"a%00b"), None);
    }

    #[test]
    fn mounted_paths_with_spaces() {
        assert_eq!(
            unescape(br"/run/media/My\040Stick\134a"),
            br"/run/media/My Stick\a"
        );
        assert_eq!(unescape(br"/a\0"), br"/a\0");
    }
}
