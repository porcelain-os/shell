//! Text files: opening them, whatever encoding they have, and saving them so that there is always
//! a whole one on the disk, the old or the new one.

use std::ffi::OsStr;
use std::fmt;
use std::fs::{self, File, Metadata, OpenOptions, Permissions};
use std::io::{self, BufWriter, Read as _, Write};
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

use porcelain_files_engine::{Fault, Parts};
use ropey::Rope;
use rustix::fs::{Access, XattrFlags, access};
use rustix::io::Errno;
use serde::{Deserialize, Serialize};

use crate::tables;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Encoding {
    #[default]
    Utf8,
    /// With the three bytes in front that some Windows programs want.
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Windows1250,
    Windows1251,
    Windows1252,
    Iso8859_2,
}

impl Encoding {
    pub const ALL: [Self; 8] = [
        Self::Utf8,
        Self::Utf8Bom,
        Self::Utf16Le,
        Self::Utf16Be,
        Self::Windows1250,
        Self::Windows1251,
        Self::Windows1252,
        Self::Iso8859_2,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Utf8Bom => "UTF-8 with BOM",
            Self::Utf16Le => "UTF-16 LE",
            Self::Utf16Be => "UTF-16 BE",
            Self::Windows1250 => "Windows-1250",
            Self::Windows1251 => "Windows-1251",
            Self::Windows1252 => "Windows-1252",
            Self::Iso8859_2 => "ISO 8859-2",
        }
    }

    /// One byte for each letter, so any file could be any of these.
    pub fn is_old(self) -> bool {
        self.table().is_some()
    }

    fn table(self) -> Option<&'static [u16; 128]> {
        match self {
            Self::Windows1250 => Some(&tables::WINDOWS_1250),
            Self::Windows1251 => Some(&tables::WINDOWS_1251),
            Self::Windows1252 => Some(&tables::WINDOWS_1252),
            Self::Iso8859_2 => Some(&tables::ISO_8859_2),
            _ => None,
        }
    }

    fn mark(self) -> &'static [u8] {
        match self {
            Self::Utf8Bom => b"\xEF\xBB\xBF",
            Self::Utf16Le => b"\xFF\xFE",
            Self::Utf16Be => b"\xFE\xFF",
            _ => b"",
        }
    }
}

/// How lines end in the file. In the text it is always one character.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Ending {
    #[default]
    Lf,
    CrLf,
}

/// Which file it was and how it was, to notice when someone else changes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    size: u64,
    seconds: i64,
    nanoseconds: i64,
}

impl Stamp {
    fn of(meta: &Metadata) -> Self {
        Self {
            size: meta.size(),
            seconds: meta.mtime(),
            nanoseconds: meta.mtime_nsec(),
        }
    }

    /// `None` when there is no such file.
    pub fn at(path: &Path) -> Option<Self> {
        let meta = fs::metadata(path).ok()?;
        meta.is_file().then(|| Self::of(&meta))
    }
}

#[derive(Debug)]
pub enum Trouble {
    /// It has something else than text in it.
    NotText,
    /// It wouldn't fit into the memory that is free.
    TooLarge,
    /// The encoding has no such letter.
    NoLetter(char, Encoding),
    Fault(Fault),
}

impl<E: Into<Fault>> From<E> for Trouble {
    fn from(error: E) -> Self {
        Self::Fault(error.into())
    }
}

impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::NotText => f.write_str("Not a text file"),
            Self::TooLarge => f.write_str("Too large for the free memory"),
            Self::NoLetter(letter, encoding) => {
                write!(f, "{} has no “{letter}”", encoding.name())
            }
            Self::Fault(fault) => fault.fmt(f),
        }
    }
}

impl std::error::Error for Trouble {}

#[derive(Debug)]
pub struct Opened {
    /// The real one, if it was a link.
    pub path: PathBuf,
    pub rope: Rope,
    pub encoding: Encoding,
    pub ending: Ending,
    pub stamp: Stamp,
    /// It can't be written.
    pub read_only: bool,
}

/// Whether this file is there and can't be written.
pub fn is_read_only(path: &Path) -> bool {
    path.exists() && access(path, Access::WRITE_OK).is_err()
}

/// Opens a file, in this encoding or the one it seems to have.
pub fn open(path: &Path, encoding: Option<Encoding>) -> Result<Opened, Trouble> {
    let path = fs::canonicalize(path)?;
    // Without waiting for the other end of a pipe.
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32)
        .open(&path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(Fault::NotAFile.into());
    }
    // The bytes and the text are there together for a moment.
    if free_memory().is_some_and(|free| meta.len().saturating_mul(3) > free) {
        return Err(Trouble::TooLarge);
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize + 1);
    file.read_to_end(&mut bytes)?;
    // Someone wrote to it meanwhile: with the earlier stamp, that will be noticed.
    let stamp = Stamp::of(&meta);
    let (encoding, text) = decode(bytes, encoding)?;
    let (ending, text) = lines(text);
    Ok(Opened {
        read_only: access(&path, Access::WRITE_OK).is_err(),
        rope: Rope::from_str(&text),
        path,
        encoding,
        ending,
        stamp,
    })
}

/// What programs could still use, in bytes.
fn free_memory() -> Option<u64> {
    let text = fs::read_to_string("/proc/meminfo").ok()?;
    let line = text
        .lines()
        .find_map(|line| line.strip_prefix("MemAvailable:"))?;
    Some(line.trim().strip_suffix("kB")?.trim().parse::<u64>().ok()? * 1024)
}

/// One character for each end of a line, if they are all the same. Otherwise they stay as they
/// are, so that saving doesn't change lines nobody touched.
fn lines(text: String) -> (Ending, String) {
    let bytes = text.as_bytes();
    let mut any = false;
    for at in memchr::memchr_iter(b'\n', bytes) {
        if at == 0 || bytes[at - 1] != b'\r' {
            return (Ending::Lf, text);
        }
        any = true;
    }
    if !any {
        return (Ending::Lf, text);
    }
    (Ending::CrLf, text.replace("\r\n", "\n"))
}

fn decode(bytes: Vec<u8>, encoding: Option<Encoding>) -> Result<(Encoding, String), Trouble> {
    let marked = [Encoding::Utf8Bom, Encoding::Utf16Le, Encoding::Utf16Be]
        .into_iter()
        .find(|encoding| bytes.starts_with(encoding.mark()));
    if let Some(encoding) = encoding.or(marked) {
        let text = decode_as(&bytes, encoding).ok_or(Trouble::NotText)?;
        return Ok((encoding, text));
    }
    let bytes = match String::from_utf8(bytes) {
        Ok(text) if !text.contains('\0') => return Ok((Encoding::Utf8, text)),
        Ok(text) => text.into_bytes(),
        Err(error) => error.into_bytes(),
    };
    if bytes.contains(&0) {
        // Every other byte of plain words in UTF-16 is zero.
        let zeros = |odd: usize| {
            bytes
                .iter()
                .skip(odd)
                .step_by(2)
                .filter(|&&b| b == 0)
                .count()
        };
        let (even, odd) = (zeros(0), zeros(1));
        let most = bytes.len() / 5;
        let encoding = match () {
            () if odd > most && even * 10 < odd => Encoding::Utf16Le,
            () if even > most && odd * 10 < even => Encoding::Utf16Be,
            () => return Err(Trouble::NotText),
        };
        let text = decode_as(&bytes, encoding).filter(|text| !text.contains('\0'));
        return Ok((encoding, text.ok_or(Trouble::NotText)?));
    }
    // Text has none of these; pictures and programs are full of them.
    let odd = |byte: &&u8| matches!(byte, 1..=8 | 14..=26 | 28..=31 | 127);
    if bytes.iter().filter(odd).count() * 50 > bytes.len() {
        return Err(Trouble::NotText);
    }
    let encoding = guess(&bytes, &language());
    let text = decode_as(&bytes, encoding).ok_or(Trouble::NotText)?;
    Ok((encoding, text))
}

/// `None` if these bytes can't be that.
fn decode_as(bytes: &[u8], encoding: Encoding) -> Option<String> {
    let bytes = bytes.strip_prefix(encoding.mark()).unwrap_or(bytes);
    if let Some(table) = encoding.table() {
        let letter = |&byte: &u8| match byte {
            0..128 => char::from(byte),
            _ => char::from_u32(table[usize::from(byte) - 128].into()).unwrap_or('\u{FFFD}'),
        };
        return Some(bytes.iter().map(letter).collect());
    }
    let big = match encoding {
        Encoding::Utf16Le => false,
        Encoding::Utf16Be => true,
        _ => return String::from_utf8(bytes.to_vec()).ok(),
    };
    let (pairs, rest) = bytes.as_chunks::<2>();
    let pairs = pairs.iter().map(|&pair| match big {
        true => u16::from_be_bytes(pair),
        false => u16::from_le_bytes(pair),
    });
    let text: Result<String, _> = char::decode_utf16(pairs).collect();
    text.ok().filter(|_| rest.is_empty())
}

/// The language of the system, like "cs".
fn language() -> String {
    let set = ["LC_ALL", "LC_CTYPE", "LANG"].map(std::env::var);
    let set = set.into_iter().flatten().find(|set| !set.is_empty());
    set.unwrap_or_default().chars().take(2).collect()
}

/// Which old encoding it most likely is, going by the letters that are common in one of them and
/// make no sense in the other.
fn guess(bytes: &[u8], language: &str) -> Encoding {
    // Long enough to know.
    let bytes = &bytes[..bytes.len().min(1 << 20)];
    let count = |wanted: &[u8]| bytes.iter().filter(|byte| wanted.contains(byte)).count();
    let letters = bytes.iter().filter(|byte| byte.is_ascii_alphabetic());
    let upper = bytes.iter().filter(|&&byte| byte >= 0xC0).count();
    // Whole words of them: another alphabet.
    if upper > letters.count() {
        return Encoding::Windows1251;
    }
    // ě ř ň ď ť ą ł ś ż ć ő ű Ě Ř, and à ê å ñ ã â û where those would be.
    let central = count(b"\xEC\xF8\xF2\xEF\x9D\xB9\xB3\x9C\xBF\xE6\xF5\xFB\xCC\xD8");
    let western = count(b"\xE0\xEA\xE5\xF1\xE3\xE2\xC5");
    // š ť ž where Windows has none of them.
    let iso = count(b"\xB9\xBB\xBE\xA9\xAE");
    let windows = count(b"\x9A\x9D\x9E\x8A\x8E\x84\x93");
    let ours = matches!(language, "cs" | "sk" | "pl" | "hu" | "sl" | "hr" | "ro");
    match () {
        () if language == "ru" || language == "uk" || language == "bg" => Encoding::Windows1251,
        () if iso > 0 && windows == 0 && central > western && ours => Encoding::Iso8859_2,
        () if central > western => Encoding::Windows1250,
        () if central == western && ours => Encoding::Windows1250,
        () => Encoding::Windows1252,
    }
}

/// The same bytes, read as another old encoding.
pub fn read_as(rope: &Rope, was: Encoding, is: Encoding) -> Result<Rope, Trouble> {
    let mut bytes = Vec::with_capacity(rope.len_bytes());
    write(rope, was, Ending::Lf, &mut bytes)?;
    let text = decode_as(&bytes, is).ok_or(Trouble::NotText)?;
    Ok(Rope::from_str(&text))
}

/// The first letter that this encoding doesn't have.
pub fn missing(rope: &Rope, encoding: Encoding) -> Option<char> {
    let table = encoding.table()?;
    let missing = |letter: &char| !letter.is_ascii() && byte(*letter, table).is_none();
    // Most text is plain letters, which is quick to see.
    rope.chunks()
        .filter(|chunk| !chunk.is_ascii())
        .find_map(|chunk| chunk.chars().find(missing))
}

fn byte(letter: char, table: &[u16; 128]) -> Option<u8> {
    let at = table
        .iter()
        .position(|&one| u32::from(one) == u32::from(letter))?;
    Some(at as u8 + 128)
}

fn write(
    rope: &Rope,
    encoding: Encoding,
    ending: Ending,
    to: &mut impl Write,
) -> Result<(), Trouble> {
    to.write_all(encoding.mark())?;
    for chunk in rope.chunks() {
        match ending {
            Ending::Lf => write_part(chunk, encoding, to)?,
            Ending::CrLf => {
                for part in chunk.split_inclusive('\n') {
                    match part.strip_suffix('\n') {
                        Some(line) => {
                            write_part(line, encoding, to)?;
                            write_part("\r\n", encoding, to)?;
                        }
                        None => write_part(part, encoding, to)?,
                    }
                }
            }
        }
    }
    Ok(())
}

fn write_part(text: &str, encoding: Encoding, to: &mut impl Write) -> Result<(), Trouble> {
    if let Some(table) = encoding.table()
        && !text.is_ascii()
    {
        for letter in text.chars() {
            let byte = match letter.is_ascii() {
                true => letter as u8,
                false => byte(letter, table).ok_or(Trouble::NoLetter(letter, encoding))?,
            };
            to.write_all(&[byte])?;
        }
        return Ok(());
    }
    match encoding {
        Encoding::Utf16Le => {
            for unit in text.encode_utf16() {
                to.write_all(&unit.to_le_bytes())?;
            }
        }
        Encoding::Utf16Be => {
            for unit in text.encode_utf16() {
                to.write_all(&unit.to_be_bytes())?;
            }
        }
        _ => to.write_all(text.as_bytes())?,
    }
    Ok(())
}

/// How a file is replaced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    /// The new one is written next to it and takes its name when it is whole.
    Swap,
    /// Over the old one. If the power goes meanwhile, half of it is left, so what is written has
    /// to be kept somewhere else until it is done.
    Over,
}

/// How this file would be saved.
fn way(path: &Path) -> Way {
    let Ok(path) = fs::canonicalize(path) else {
        return Way::Swap;
    };
    let Ok(meta) = fs::metadata(&path) else {
        return Way::Swap;
    };
    let folder = path.parent().unwrap_or(Path::new("/"));
    let may_swap = access(folder, Access::WRITE_OK | Access::EXEC_OK).is_ok();
    // Another name for it would keep the old text. A new file would be ours, not its owner's.
    let ours = meta.uid() == rustix::process::geteuid().as_raw();
    if meta.nlink() > 1 || !ours || !may_swap {
        Way::Over
    } else {
        Way::Swap
    }
}

/// Saves the text. When it returns, it is on the disk, also if the power goes right then. If it has
/// to be written over the old one, `first` is called before that, to keep it somewhere else.
pub fn save(
    rope: &Rope,
    path: &Path,
    encoding: Encoding,
    ending: Ending,
    first: impl FnOnce(),
) -> Result<Stamp, Trouble> {
    // Before anything is touched.
    if let Some(letter) = missing(rope, encoding) {
        return Err(Trouble::NoLetter(letter, encoding));
    }
    // Through a link, to the file it leads to. A new one isn't there yet.
    let path = match fs::canonicalize(path) {
        Ok(path) => path,
        Err(error) if error.kind() == io::ErrorKind::NotFound => new_place(path)?,
        Err(error) => return Err(error.into()),
    };
    if path.is_dir() {
        return Err(Fault::NotAFile.into());
    }
    if way(&path) == Way::Swap {
        match swap(rope, &path, encoding, ending) {
            // Something about the file or the folder doesn't let us; writing over it may work.
            Err(Trouble::Fault(Fault::NotAllowed | Fault::Other(_))) if path.exists() => {}
            result => return result,
        }
    }
    first();
    over(rope, &path, encoding, ending)
}

/// Where a file that isn't there yet will be. A link that leads nowhere is followed, too.
fn new_place(path: &Path) -> io::Result<PathBuf> {
    let mut path = path.to_path_buf();
    for _ in 0..40 {
        let Ok(to) = fs::read_link(&path) else { break };
        path = path.parent().unwrap_or(Path::new("/")).join(to);
    }
    let folder = path.parent().filter(|folder| *folder != Path::new(""));
    let folder = fs::canonicalize(folder.unwrap_or(Path::new(".")))?;
    let name = path.file_name().ok_or(io::ErrorKind::InvalidFilename)?;
    Ok(folder.join(name))
}

#[cfg(test)]
thread_local! {
    /// The power goes after so many steps.
    static LEFT: std::cell::Cell<usize> = const { std::cell::Cell::new(usize::MAX) };
}

fn step() -> io::Result<()> {
    #[cfg(test)]
    {
        let left = LEFT.get();
        if left == 0 {
            return Err(io::Error::other("no power"));
        }
        LEFT.set(left - 1);
    }
    Ok(())
}

fn swap(rope: &Rope, path: &Path, encoding: Encoding, ending: Ending) -> Result<Stamp, Trouble> {
    swap_with(path, |to| write(rope, encoding, ending, to))
}

/// Gives a file, not a link, other bytes in one go: the old ones or the new ones are there, never
/// half of each, also if the power goes. It keeps who may do what, and what programs noted about it.
/// A file with several names, which would come apart, isn't changed.
pub fn replace(path: &Path, bytes: &[u8]) -> Result<Stamp, Trouble> {
    if way(path) != Way::Swap {
        return Err(Fault::NotAllowed.into());
    }
    swap_with(path, |to| Ok(to.write_all(bytes)?))
}

fn swap_with(
    path: &Path,
    write: impl FnOnce(&mut BufWriter<&File>) -> Result<(), Trouble>,
) -> Result<Stamp, Trouble> {
    let folder = path.parent().unwrap_or(Path::new("/"));
    let mut parts = Parts::new();
    let part = parts.next(folder);
    step()?;
    let old = match File::open(path) {
        Ok(old) => Some(old),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    // What is secret stays so while it is being written.
    let mode = if old.is_some() { 0o600 } else { 0o666 };
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&part.path)?;
    step()?;
    let mut to = BufWriter::with_capacity(1 << 20, &file);
    write(&mut to)?;
    to.flush()?;
    drop(to);
    step()?;
    if let Some(old) = &old {
        stay_the_same(old, &file)?;
    }
    file.sync_all()?;
    step()?;
    let stamp = Stamp::of(&file.metadata()?);
    fs::rename(&part.path, path)?;
    part.placed();
    step()?;
    // So that the name is safe, too. Not every disk can be asked.
    let _ = File::open(folder)?.sync_all();
    Ok(stamp)
}

/// Gives the new file what the old one has besides its text: its group, who may do what, and what
/// programs noted about it.
fn stay_the_same(old: &File, new: &File) -> io::Result<()> {
    let (was, is) = (old.metadata()?, new.metadata()?);
    if was.gid() != is.gid() {
        std::os::unix::fs::fchown(new, None, Some(was.gid()))?;
    }
    let mut names = [0u8; 16 << 10];
    let length = rustix::fs::flistxattr(old, &mut names).unwrap_or(0);
    for name in names[..length].split(|&byte| byte == 0) {
        if name.is_empty() {
            continue;
        }
        let mut value = vec![0u8; 64 << 10];
        let Ok(length) = rustix::fs::fgetxattr(old, name, &mut value) else {
            continue;
        };
        let set = rustix::fs::fsetxattr(new, name, &value[..length], XattrFlags::empty());
        // More people may read it than its list says, or fewer: then rather not at all this way.
        if name.starts_with(b"system.posix_acl") {
            set?;
        }
    }
    let mode = was.permissions().mode() & 0o7777;
    match new.set_permissions(Permissions::from_mode(mode)) {
        // A stick has the same for every file.
        Err(_) if new.metadata()?.mode() & 0o7777 == mode => Ok(()),
        result => result,
    }
}

fn over(rope: &Rope, path: &Path, encoding: Encoding, ending: Ending) -> Result<Stamp, Trouble> {
    let file = OpenOptions::new().write(true).open(path)?;
    // First it grows, so that a full disk is noticed while the old text is still there.
    let old = file.metadata()?.len();
    let mut count = Count(0);
    write(rope, encoding, ending, &mut count)?;
    if count.0 > old {
        match rustix::fs::fallocate(
            &file,
            rustix::fs::FallocateFlags::empty(),
            old,
            count.0 - old,
        ) {
            Ok(()) | Err(Errno::OPNOTSUPP | Errno::NOSYS | Errno::INVAL) => {}
            Err(error) => {
                let _ = file.set_len(old);
                return Err(error.into());
            }
        }
    }
    step()?;
    let mut to = BufWriter::with_capacity(1 << 20, &file);
    write(rope, encoding, ending, &mut to)?;
    to.flush()?;
    drop(to);
    file.set_len(count.0)?;
    file.sync_all()?;
    Ok(Stamp::of(&file.metadata()?))
}

/// Only counts.
struct Count(u64);

impl Write for Count {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 += bytes.len() as u64;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Whether this is code or configuration, where letters should stand under each other.
pub fn is_code(path: &Path) -> bool {
    let name = path.file_name().and_then(OsStr::to_str).unwrap_or_default();
    let ending = path.extension().and_then(OsStr::to_str);
    let Some(ending) = ending.map(str::to_ascii_lowercase) else {
        // "hosts" and "Makefile", but not a note without an ending in someone's home.
        return path.starts_with("/etc") || path.starts_with("/usr") || {
            let known = [
                "Makefile",
                "Containerfile",
                "Dockerfile",
                "Justfile",
                "PKGBUILD",
            ];
            known.contains(&name) || name.starts_with('.')
        };
    };
    !matches!(
        ending.as_str(),
        "txt" | "text" | "md" | "markdown" | "rtf" | "srt" | "tex"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("text-{}-{name}", std::process::id()));
            fs::create_dir_all(&folder).unwrap();
            // SAFETY: every test sets the same.
            unsafe { std::env::set_var("XDG_STATE_HOME", std::env::temp_dir().join("text-state")) };
            Self(folder)
        }

        fn file(&self, name: &str, content: impl AsRef<[u8]>) -> PathBuf {
            let path = self.0.join(name);
            fs::write(&path, content).unwrap();
            path
        }

        fn count(&self) -> usize {
            fs::read_dir(&self.0).unwrap().count()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const CZECH: &str = "Příliš žluťoučký kůň úpěl ďábelské ódy.\nTěšíme se!\n";

    fn bytes(text: &str, encoding: Encoding, ending: Ending) -> Vec<u8> {
        let mut bytes = Vec::new();
        write(&Rope::from_str(text), encoding, ending, &mut bytes).unwrap();
        bytes
    }

    #[test]
    fn every_encoding_comes_back_as_it_was() {
        let folder = Folder::new("encodings");
        for encoding in Encoding::ALL {
            let text = match encoding {
                Encoding::Windows1251 => "Съешь ещё этих мягких булок",
                Encoding::Windows1252 => "Où est la forêt? Señor, año, à gauche",
                Encoding::Utf8 | Encoding::Utf16Le => "Žlutý 日本語 🙂\nx",
                _ => CZECH,
            };
            for ending in [Ending::Lf, Ending::CrLf] {
                let text = format!("{text}\nend");
                let was = bytes(&text, encoding, ending);
                let path = folder.file("one", &was);
                let opened = open(&path, None).unwrap();
                // Without a letter that only one of them has, there is no telling them apart.
                if encoding != Encoding::Iso8859_2 {
                    assert_eq!((opened.encoding, opened.ending), (encoding, ending));
                    assert_eq!(opened.rope.to_string(), text);
                }
                save(&opened.rope, &path, opened.encoding, opened.ending, || {}).unwrap();
                assert_eq!(fs::read(&path).unwrap(), was, "{encoding:?}");
            }
        }
    }

    #[test]
    fn any_byte_survives_an_old_encoding() {
        let all: Vec<u8> = (0..=255).collect();
        for encoding in Encoding::ALL
            .into_iter()
            .filter(|encoding| encoding.is_old())
        {
            let text = decode_as(&all, encoding).unwrap();
            assert_eq!(bytes(&text, encoding, Ending::Lf), all);
        }
        let was = Rope::from_str("p\u{f8}\u{ed}li\u{9a}");
        let is = read_as(&was, Encoding::Windows1252, Encoding::Windows1250);
        assert!(matches!(is, Err(Trouble::NoLetter('\u{9a}', _))));
        let is = read_as(
            &Rope::from_str("pøíliš"),
            Encoding::Windows1252,
            Encoding::Windows1250,
        );
        assert_eq!(is.unwrap().to_string(), "příliš");
    }

    #[test]
    fn guesses_by_the_letters() {
        let of = |text: &str, encoding| bytes(text, encoding, Ending::Lf);
        let czech = of(CZECH, Encoding::Windows1250);
        assert_eq!(guess(&czech, "en"), Encoding::Windows1250);
        assert_eq!(
            guess(&of(CZECH, Encoding::Iso8859_2), "cs"),
            Encoding::Iso8859_2
        );
        let german = of("Grüße aus München, schöne Straße", Encoding::Windows1252);
        assert_eq!(guess(&german, "de"), Encoding::Windows1252);
        let french = of("À côté de la fenêtre, voilà", Encoding::Windows1252);
        assert_eq!(guess(&french, "en"), Encoding::Windows1252);
        let russian = of("Съешь ещё этих", Encoding::Windows1251);
        assert_eq!(guess(&russian, "en"), Encoding::Windows1251);
    }

    #[test]
    fn mixed_line_ends_stay() {
        let folder = Folder::new("mixed");
        let path = folder.file("one", "a\r\nb\nc\r\n");
        let opened = open(&path, None).unwrap();
        assert_eq!(opened.ending, Ending::Lf);
        save(&opened.rope, &path, opened.encoding, opened.ending, || {}).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"a\r\nb\nc\r\n");
    }

    #[test]
    fn what_is_no_text_stays_closed() {
        let folder = Folder::new("no-text");
        let png = [b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".as_slice(), &[0, 7, 200, 3]].concat();
        let path = folder.file("photo", png);
        assert!(matches!(open(&path, None), Err(Trouble::NotText)));
        assert!(matches!(
            open(&folder.0, None),
            Err(Trouble::Fault(Fault::NotAFile))
        ));
        let none = folder.0.join("none");
        assert!(matches!(
            open(&none, None),
            Err(Trouble::Fault(Fault::Gone))
        ));
        let empty = folder.file("empty", "");
        assert_eq!(open(&empty, None).unwrap().rope.len_bytes(), 0);
        let not = folder.file("latin", b"caf\xe9");
        assert!(matches!(
            open(&not, Some(Encoding::Utf8)),
            Err(Trouble::NotText)
        ));
    }

    #[test]
    fn a_letter_that_does_not_fit_changes_nothing() {
        let folder = Folder::new("letter");
        let path = folder.file("one", "old");
        let new = Rope::from_str("5 € 🙂");
        let result = save(&new, &path, Encoding::Windows1250, Ending::Lf, || {});
        assert!(matches!(result, Err(Trouble::NoLetter('🙂', _))));
        assert_eq!(fs::read(&path).unwrap(), b"old");
    }

    #[test]
    fn whenever_the_power_goes_there_is_a_whole_file() {
        let folder = Folder::new("power");
        let new = Rope::from_str(&"new text\n".repeat(400_000));
        let mut done = false;
        for steps in 0..20 {
            let path = folder.file("one", "old");
            LEFT.set(steps);
            // It mustn't try the other way, which can't promise it.
            let result = swap(&new, &path, Encoding::Utf8, Ending::Lf);
            LEFT.set(usize::MAX);
            let there = fs::read(&path).unwrap();
            assert!(there == b"old" || new == String::from_utf8(there).unwrap());
            assert_eq!(folder.count(), 1, "nothing is left over");
            if result.is_ok() {
                done = true;
                break;
            }
        }
        assert!(done);
    }

    #[test]
    fn what_is_written_over_is_kept_first() {
        let folder = Folder::new("first");
        let new = Rope::from_str("new");
        let path = folder.file("one", "old");
        let save = |first: &dyn Fn()| save(&new, &path, Encoding::Utf8, Ending::Lf, first);
        save(&|| panic!("it is swapped")).unwrap();
        fs::write(&path, "old").unwrap();
        let first = std::cell::Cell::new(false);
        let look = || {
            assert_eq!(fs::read_to_string(&path).unwrap(), "old");
            first.set(true);
        };
        // Swapping fails, and so does the other way.
        LEFT.set(0);
        let result = save(&look);
        LEFT.set(usize::MAX);
        assert!(result.is_err() && first.replace(false));
        fs::hard_link(&path, folder.0.join("second")).unwrap();
        save(&look).unwrap();
        assert!(first.get());
        assert_eq!(fs::read_to_string(&path).unwrap(), "new");
    }

    #[test]
    fn links_rights_notes_and_second_names_stay() {
        let folder = Folder::new("rights");
        let path = folder.file("real", "old");
        fs::set_permissions(&path, Permissions::from_mode(0o750)).unwrap();
        let noted = rustix::fs::setxattr(&path, "user.from", b"web", XattrFlags::empty()).is_ok();
        let link = folder.0.join("link");
        std::os::unix::fs::symlink("real", &link).unwrap();
        let new = Rope::from_str("new");
        let number = fs::metadata(&path).unwrap().ino();
        let stamp = save(&new, &link, Encoding::Utf8, Ending::Lf, || {}).unwrap();
        assert_eq!(Stamp::at(&path), Some(stamp));
        let meta = fs::metadata(&path).unwrap();
        assert_ne!(meta.ino(), number, "it was swapped");
        assert_eq!(meta.permissions().mode() & 0o777, 0o750);
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        if noted {
            let mut value = [0; 8];
            let length = rustix::fs::getxattr(&path, "user.from", &mut value).unwrap();
            assert_eq!(&value[..length], b"web");
        }
        let second = folder.0.join("second");
        fs::hard_link(&path, &second).unwrap();
        for text in ["much longer than before", "short"] {
            save(
                &Rope::from_str(text),
                &path,
                Encoding::Utf8,
                Ending::Lf,
                || {},
            )
            .unwrap();
            assert_eq!(fs::read_to_string(&second).unwrap(), text);
        }
    }

    #[test]
    fn a_new_file_and_one_behind_a_link() {
        let folder = Folder::new("new");
        let text = Rope::from_str("hello");
        let path = folder.0.join("new.txt");
        save(&text, &path, Encoding::Utf8, Ending::Lf, || {}).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_ne!(mode, 0o600, "as any other program makes it");
        let link = folder.0.join("link");
        std::os::unix::fs::symlink("later", &link).unwrap();
        save(&text, &link, Encoding::Utf8, Ending::Lf, || {}).unwrap();
        assert_eq!(fs::read_to_string(folder.0.join("later")).unwrap(), "hello");
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
    }

    #[test]
    fn knows_code_by_its_name() {
        for code in ["a.rs", "/etc/hosts", "x.JSON", ".bashrc", "Makefile"] {
            assert!(is_code(Path::new(code)), "{code}");
        }
        for text in ["Norway", "a.txt", "README.md"] {
            assert!(!is_code(Path::new(text)), "{text}");
        }
    }
}
