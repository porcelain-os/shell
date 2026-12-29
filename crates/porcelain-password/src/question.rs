//! What the listener tells the window, over the socket it starts it with.

use std::fs::OpenOptions;
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt as _;
use std::os::unix::net::UnixStream;
use std::path::Path;

use porcelain_theme::Accent;
use serde::{Deserialize, Serialize};

use crate::people::me;
use crate::words::Words;

/// One question of polkit's.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Question {
    pub words: Words,
    /// Which question it is, for polkit's helper.
    pub cookie: String,
    /// Who may say yes, by their number.
    pub people: Vec<u32>,
    pub look: Look,
}

/// How the desktop looks right now. The window doesn't read the person's files itself, so none of
/// them can change what it shows.
#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    pub dark_mode: bool,
    pub reduce_transparency: bool,
    pub reduce_motion: bool,
    #[serde(with = "porcelain_theme::accent_text")]
    pub accent: Option<Accent>,
}

impl Look {
    /// From the settings file; as it comes if that can't be read.
    pub fn load() -> Self {
        #[derive(Default, Deserialize)]
        struct Settings {
            #[serde(default)]
            appearance: Look,
        }
        // Where the account says it is, whatever the environment says.
        me().and_then(|me| read(&me.home.join(".config/porcelain/settings.json")).ok())
            .and_then(|text| serde_json::from_slice::<Settings>(&text).ok())
            .unwrap_or_default()
            .appearance
    }
}

/// Larger than any settings.
const SETTINGS_MOST: u64 = 1024 * 1024;

/// Reads a file of the person's. Any of their programs could have put something else there, that
/// never answers or never ends.
fn read(path: &Path) -> io::Result<Vec<u8>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut text = Vec::new();
    // It can grow while it's read.
    file.take(SETTINGS_MOST + 1).read_to_end(&mut text)?;
    if text.len() as u64 > SETTINGS_MOST {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    Ok(text)
}

/// How a question ended. polkit already knows the answer from its helper.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// The password was right.
    Given,
    Cancelled,
    /// The window stopped without a word.
    Lost,
}

/// Longer than any question, and much less than a socket has room for. The window reads no more.
const MOST: u32 = 32 * 1024;

impl Question {
    /// Never waits, so it can be sent before anyone reads it.
    pub fn send(&self, to: &mut UnixStream) -> io::Result<()> {
        let text = serde_json::to_vec(self)?;
        if text.len() > MOST as usize {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the question is too long",
            ));
        }
        let mut message = (text.len() as u32).to_ne_bytes().to_vec();
        message.extend(text);
        to.set_nonblocking(true)?;
        to.write_all(&message)?;
        to.set_nonblocking(false)
    }

    pub fn receive(from: &mut UnixStream) -> io::Result<Self> {
        let mut length = [0; 4];
        from.read_exact(&mut length)?;
        let length = u32::from_ne_bytes(length);
        if length > MOST {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut text = vec![0; length as usize];
        from.read_exact(&mut text)?;
        Ok(serde_json::from_slice(&text)?)
    }
}

impl End {
    pub fn send(self, to: &mut UnixStream) -> io::Result<()> {
        to.write_all(match self {
            Self::Given => b"+",
            Self::Cancelled => b"-",
            Self::Lost => b"",
        })
    }

    /// Waits for it.
    pub fn receive(from: &mut UnixStream) -> Self {
        let mut answer = [0];
        match from.read(&mut answer) {
            Ok(1) if &answer == b"+" => Self::Given,
            Ok(1) if &answer == b"-" => Self::Cancelled,
            _ => Self::Lost,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrives_as_it_was_sent() {
        let (mut here, mut there) = UnixStream::pair().unwrap();
        let question = Question {
            words: Words {
                title: "Change “it”?\nReally".into(),
                ..Words::default()
            },
            cookie: "1-2-3".into(),
            people: vec![1000, 1001],
            look: Look {
                dark_mode: true,
                accent: Accent::parse("#2E7D32"),
                ..Look::default()
            },
        };
        question.send(&mut here).unwrap();
        assert!(Question::receive(&mut there).unwrap() == question);
        End::Cancelled.send(&mut there).unwrap();
        assert_eq!(End::receive(&mut here), End::Cancelled);
        drop(there);
        assert_eq!(End::receive(&mut here), End::Lost);
    }

    #[test]
    fn the_longest_question_fits_and_a_longer_one_isnt_sent() {
        let (mut here, mut there) = UnixStream::pair().unwrap();
        let long = |letters| Question {
            cookie: "x".repeat(letters),
            ..Question::default()
        };
        let empty = serde_json::to_vec(&long(0)).unwrap().len();
        let most = MOST as usize - empty;
        // Nobody reads yet.
        long(most).send(&mut here).unwrap();
        assert!(Question::receive(&mut there).unwrap() == long(most));
        assert!(long(most + 1).send(&mut here).is_err());
        there.set_nonblocking(true).unwrap();
        let nothing = there.read(&mut [0]).unwrap_err();
        assert_eq!(nothing.kind(), io::ErrorKind::WouldBlock);
        // Where there is no room at all it fails, and doesn't wait.
        let full = (0..1000).find_map(|_| long(most).send(&mut here).err());
        assert_eq!(full.unwrap().kind(), io::ErrorKind::WouldBlock);
    }

    #[test]
    fn only_a_normal_file_is_read() {
        let folder = std::env::temp_dir().join(format!("porcelain-look-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("settings.json");
        std::fs::write(&file, "{}").unwrap();
        assert_eq!(read(&file).unwrap(), b"{}");
        std::fs::write(&file, vec![b' '; SETTINGS_MOST as usize]).unwrap();
        assert!(read(&file).is_ok());
        std::fs::write(&file, vec![b' '; SETTINGS_MOST as usize + 1]).unwrap();
        assert!(read(&file).is_err());
        let pipe = folder.join("pipe");
        let name = std::ffi::CString::new(pipe.to_str().unwrap()).unwrap();
        // SAFETY: a name that ends with a zero.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        // A link to something else is no better.
        std::fs::remove_file(&file).unwrap();
        for other in [&*pipe, Path::new("/dev/zero"), &*folder] {
            std::os::unix::fs::symlink(other, &file).unwrap();
            assert!(read(&file).is_err(), "{}", other.display());
            std::fs::remove_file(&file).unwrap();
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn nonsense_is_refused() {
        let (mut here, mut there) = UnixStream::pair().unwrap();
        here.write_all(&u32::MAX.to_ne_bytes()).unwrap();
        assert!(Question::receive(&mut there).is_err());
    }
}
