//! What the listener tells the window, over the socket it starts it with.

use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;

use serde::{Deserialize, Serialize};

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
    #[serde(rename = "dark_mode")]
    pub dark: bool,
    #[serde(rename = "reduce_transparency")]
    pub solid: bool,
    #[serde(rename = "reduce_motion")]
    pub calm: bool,
}

impl Look {
    /// From the settings file; as it comes if that can't be read.
    pub fn load() -> Self {
        #[derive(Default, Deserialize)]
        struct Settings {
            #[serde(default)]
            appearance: Look,
        }
        let folder = std::env::var_os("XDG_CONFIG_HOME")
            .map(std::path::PathBuf::from)
            .filter(|folder| folder.is_absolute())
            .or_else(|| Some(std::env::home_dir()?.join(".config")));
        folder
            .and_then(|folder| std::fs::read(folder.join("porcelain/settings.json")).ok())
            .and_then(|text| serde_json::from_slice::<Settings>(&text).ok())
            .unwrap_or_default()
            .appearance
    }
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

/// Longer than any question. The window reads no more than this.
const MOST: u32 = 256 * 1024;

impl Question {
    pub fn send(&self, to: &mut UnixStream) -> io::Result<()> {
        let text = serde_json::to_vec(self)?;
        to.write_all(&(text.len() as u32).to_ne_bytes())?;
        to.write_all(&text)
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
                dark: true,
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
    fn nonsense_is_refused() {
        let (mut here, mut there) = UnixStream::pair().unwrap();
        here.write_all(&u32::MAX.to_ne_bytes()).unwrap();
        assert!(Question::receive(&mut there).is_err());
    }
}
