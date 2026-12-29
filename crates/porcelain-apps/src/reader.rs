//! Looks into a package: what it is called, which apps are in it, and their picture. Runs in a
//! locked room, as the file comes from the internet. What it finds is said as soon as it's found.

mod deb;
mod rpm;

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};

use anyhow::{Context as _, bail};
use serde::{Deserialize, Serialize};

use crate::entry;

/// What it may use: a packed file can need 128 MB for unpacking alone.
const MEMORY: u64 = 1 << 30;
/// No description of an app, and no picture, is larger.
const LARGEST_ENTRY: u64 = 64 << 10;
pub const LARGEST_PICTURE: u64 = 2 << 20;
/// All pictures together, until it's known which one is wanted.
const MOST_PICTURES: usize = 48 << 20;
const MOST_APPS: usize = 32;

/// Who made the package's format.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Debian,
    Fedora,
}

/// What stands in the package's head.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct About {
    pub kind: Kind,
    pub package: String,
    pub version: String,
    /// "amd64", "x86_64", "all", "noarch"...
    pub machine: String,
    /// It brings a driver, which has to be built into the system.
    pub driver: bool,
}

/// One of the apps in it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct App {
    pub id: String,
    pub name: String,
    pub icon: String,
}

/// What it says, a line each. The picture's bytes come right after its line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Said {
    About(About),
    Apps(Vec<App>),
    Picture { ending: String, bytes: u64 },
    End,
}

/// The whole program: the file is its output, and the line to who asks its input. That says first
/// where the picture is, if it knows.
pub fn run() -> anyhow::Result<()> {
    use std::fs::File;
    use std::mem::ManuallyDrop;
    use std::os::fd::AsFd as _;
    // As files: what is sent over a line of its own kind has other calls, which are locked. Never
    // closed, as a program built for tests asks for more then than it may in there.
    let line = ManuallyDrop::new(File::from(io::stdin().as_fd().try_clone_to_owned()?));
    let file = ManuallyDrop::new(File::from(io::stdout().as_fd().try_clone_to_owned()?));
    let (line, file): (&File, &File) = (&line, &file);
    porcelain_room::lock(MEMORY, porcelain_room::May::Nothing)?;
    let mut hint = String::new();
    BufReader::new(line.take(4096)).read_line(&mut hint)?;
    look(file, hint.trim(), &mut &*line)
}

pub fn look(mut file: impl Read + Seek, hint: &str, to: &mut dyn Write) -> anyhow::Result<()> {
    let mut start = [0; 8];
    file.read_exact(&mut start).context("it is empty")?;
    let length = file.seek(SeekFrom::End(0))?;
    file.seek(SeekFrom::Start(0))?;
    if start == *deb::START {
        deb::is_whole(&mut file, length)?;
        file.seek(SeekFrom::Start(0))?;
    }
    let mut finds = Finds {
        to,
        hint: hint.trim_start_matches('/'),
        apps: Vec::new(),
        pictures: HashMap::new(),
        links: HashMap::new(),
        held: 0,
        done: false,
    };
    let file = BufReader::with_capacity(1 << 16, file);
    match &start {
        deb::START => deb::look(file, &mut finds)?,
        [0xed, 0xab, 0xee, 0xdb, ..] => rpm::look(file, length, &mut finds)?,
        _ => bail!("it is no package"),
    }
    finds.end()
}

/// What was found so far.
struct Finds<'a> {
    to: &'a mut dyn Write,
    hint: &'a str,
    apps: Vec<App>,
    pictures: HashMap<String, Vec<u8>>,
    links: HashMap<String, String>,
    held: usize,
    /// There is nothing more to look for.
    done: bool,
}

impl Finds<'_> {
    fn say(&mut self, said: &Said) -> anyhow::Result<()> {
        let mut text = serde_json::to_vec(said)?;
        text.push(b'\n');
        self.to.write_all(&text)?;
        Ok(())
    }

    fn about(&mut self, about: About) -> anyhow::Result<()> {
        self.say(&Said::About(about))
    }

    fn link(&mut self, path: &str, target: &str) {
        let path = clean(path);
        if is_picture(&path) && self.links.len() < 4096 {
            let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
            let target = match target.strip_prefix('/') {
                Some(whole) => clean(whole),
                None => clean(&format!("{folder}/{target}")),
            };
            self.links.insert(path, target);
        }
    }

    /// A file in the package, with as much to read as it's long.
    fn file(&mut self, path: &str, size: u64, content: &mut dyn Read) -> anyhow::Result<()> {
        let path = clean(path);
        // Some packages have it elsewhere, and put it into its place while they are installed.
        let id = path.strip_suffix(".desktop");
        let id = id.filter(|_| !path.contains("autostart/"));
        let id = id.map(|id| id.rsplit('/').next().unwrap_or(id));
        if let Some(id) = id {
            let is_known = self.apps.iter().any(|app| app.id == id);
            if size > LARGEST_ENTRY || is_known || self.apps.len() == MOST_APPS {
                return Ok(());
            }
            let mut text = Vec::new();
            content.read_to_end(&mut text)?;
            let text = String::from_utf8_lossy(&text);
            if let Some(entry) = entry::Entry::read(&text).filter(entry::Entry::is_shown) {
                self.apps.push(App {
                    id: id.to_owned(),
                    name: entry.get("Name").unwrap_or(id).to_owned(),
                    icon: entry.get("Icon").unwrap_or_default().to_owned(),
                });
                self.say(&Said::Apps(self.apps.clone()))?;
            }
        } else if is_picture(&path)
            && size <= LARGEST_PICTURE
            && (self.held + size as usize <= MOST_PICTURES || path == self.hint)
        {
            let mut bytes = Vec::with_capacity(size as usize);
            content.read_to_end(&mut bytes)?;
            self.held += bytes.len();
            self.pictures.insert(path, bytes);
        } else {
            return Ok(());
        }
        // A good one ends the search: the rest of the file can be hundreds of megabytes.
        if let Some((place, worth)) = self.best()
            && worth >= GOOD
        {
            self.show(&place)?;
            self.done = true;
        }
        Ok(())
    }

    /// The best picture so far, and how good it is.
    fn best(&self) -> Option<(String, u32)> {
        if self.pictures.contains_key(self.hint) {
            return Some((self.hint.to_owned(), GOOD));
        }
        let icon = self.apps.first()?.icon.trim_start_matches('/');
        let all = self.pictures.keys().map(|path| (path, path));
        let linked = self.links.iter().map(|(path, target)| (path, target));
        let all = all.chain(linked).filter_map(|(path, place)| {
            self.pictures.contains_key(place).then_some(())?;
            Some((place.clone(), worth(path, icon)?))
        });
        all.max_by(|(a, x), (b, y)| x.cmp(y).then_with(|| b.cmp(a)))
    }

    fn show(&mut self, place: &str) -> anyhow::Result<()> {
        let Some(bytes) = self.pictures.remove(place) else {
            return Ok(());
        };
        let ending = place.rsplit('.').next().unwrap_or_default().to_owned();
        self.say(&Said::Picture {
            ending,
            bytes: bytes.len() as u64,
        })?;
        self.to.write_all(&bytes)?;
        Ok(())
    }

    fn end(mut self) -> anyhow::Result<()> {
        if !self.done
            && let Some((place, _)) = self.best()
        {
            self.show(&place)?;
        }
        self.say(&Said::End)
    }
}

const GOOD: u32 = 128;

/// How good a picture at this path is for the app whose icon has this name: about its size. None
/// if it is something else.
pub fn worth(path: &str, icon: &str) -> Option<u32> {
    if icon.is_empty() {
        return None;
    }
    if path == icon {
        return Some(GOOD);
    }
    let (folder, file) = path.rsplit_once('/')?;
    let (name, ending) = file.rsplit_once('.')?;
    if name != icon && file != icon {
        return None;
    }
    if folder == "usr/share/pixmaps" {
        // They come in any size, and are often the only one.
        return Some(if ending == "svg" { GOOD } else { 100 });
    }
    let Some(size) = folder.strip_prefix("usr/share/icons/hicolor/") else {
        // Next to the program, like /opt/discord/discord.png.
        return Some(90);
    };
    let size = size.strip_suffix("/apps")?;
    if size == "scalable" {
        return Some(GOOD);
    }
    let size: u32 = size.split('x').next()?.parse().ok()?;
    // Larger ones only cost time.
    Some(if size > 512 { 120 } else { size.min(GOOD) })
}

fn is_picture(path: &str) -> bool {
    path.ends_with(".png") || path.ends_with(".svg")
}

/// Without "./" and "..", from the root.
fn clean(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => drop(parts.pop()),
            part => parts.push(part),
        }
    }
    parts.join("/")
}

/// Unpacks what follows, whichever way it's packed.
fn unpacked<'a>(packed: impl Read + 'a, how: &str) -> anyhow::Result<Box<dyn Read + 'a>> {
    Ok(match how {
        "gz" | "gzip" => Box::new(flate2::read::MultiGzDecoder::new(packed)),
        "xz" => Box::new(lzma_rust2::XzReader::new(packed, true)),
        "zst" | "zstd" => Box::new(Frames::new(packed)?),
        "" | "none" => Box::new(packed),
        other => bail!("packed with {other}"),
    })
}

/// Zstandard's files can have several parts, one after the other.
struct Frames<R: Read> {
    now: Option<ruzstd::decoding::StreamingDecoder<BufReader<R>, ruzstd::decoding::FrameDecoder>>,
}

impl<R: Read> Frames<R> {
    fn new(packed: R) -> anyhow::Result<Self> {
        let packed = BufReader::with_capacity(1 << 16, packed);
        let first = ruzstd::decoding::StreamingDecoder::new(packed);
        Ok(Self {
            now: Some(first.map_err(io::Error::other)?),
        })
    }
}

impl<R: Read> Read for Frames<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while let Some(now) = &mut self.now {
            let n = now.read(buf)?;
            if n > 0 || buf.is_empty() {
                return Ok(n);
            }
            let Some(now) = self.now.take() else { break };
            let mut rest = now.into_inner();
            if rest.fill_buf()?.is_empty() {
                break;
            }
            let next = ruzstd::decoding::StreamingDecoder::new(rest);
            self.now = Some(next.map_err(io::Error::other)?);
        }
        Ok(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_right_picture() {
        let icon = |path| worth(path, "discord");
        assert_eq!(
            icon("usr/share/icons/hicolor/48x48/apps/discord.png"),
            Some(48)
        );
        assert_eq!(
            icon("usr/share/icons/hicolor/scalable/apps/discord.svg"),
            Some(GOOD)
        );
        assert_eq!(icon("usr/share/pixmaps/discord.png"), Some(100));
        assert_eq!(icon("usr/share/icons/hicolor/48x48/apps/other.png"), None);
        assert_eq!(
            icon("usr/share/icons/hicolor/48x48/mimetypes/discord.png"),
            None
        );
        assert_eq!(icon("opt/discord/discord.png"), Some(90));
        assert_eq!(worth("opt/x/y.png", "opt/x/y.png"), Some(GOOD));
        assert_eq!(worth("opt/x/y.png", ""), None);
    }

    #[test]
    fn paths_stay_inside() {
        assert_eq!(clean("./usr/share/../lib//x"), "usr/lib/x");
        assert_eq!(clean("../../etc/passwd"), "etc/passwd");
    }
}
