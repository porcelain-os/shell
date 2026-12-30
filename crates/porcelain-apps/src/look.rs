//! Asks the reader in its room what a file is. Nothing it says is believed as it is: a harmful file
//! may have taken it over.

use std::fs::File;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::Child;

use anyhow::{Context as _, bail, ensure};

use crate::reader::{About, App, LARGEST_PICTURE, Said};

/// A line of it: at most 32 apps with their names.
const LONGEST_LINE: u64 = 1 << 20;
const LONGEST_NAME: usize = 80;

/// What a package is, as far as it's known by now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Heard {
    About(About),
    Apps(Vec<App>),
    /// Its ending, "png" or "svg", and what is in it.
    Picture(String, Vec<u8>),
}

struct Room(Child);

impl Drop for Room {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Tells what is found as soon as it is. `picture` is where the app's picture is, if that's known.
/// It is over when `heard` says false, too.
pub fn look(
    path: &Path,
    picture: &str,
    mut heard: impl FnMut(Heard) -> bool,
) -> anyhow::Result<()> {
    let file = File::open(path).context("can't open it")?;
    let (mut ours, theirs) = UnixStream::pair()?;
    let program = porcelain_room::program("porcelain-package-reader");
    let mut room = porcelain_room::command(&program, theirs.into(), file.into(), |_| {});
    let _room = Room(room.spawn().context("no room to look at it in")?);
    // Its end of the line has to close when it ends.
    drop(room);
    writeln!(ours, "{}", picture.replace('\n', ""))?;
    let mut from = BufReader::new(ours);
    loop {
        let mut line = String::new();
        (&mut from).take(LONGEST_LINE).read_line(&mut line)?;
        ensure!(line.ends_with('\n'), "it can't be read");
        let news = match serde_json::from_str(&line)? {
            Said::About(about) => {
                ensure!(is_name(&about.package), "an odd name");
                Heard::About(About {
                    version: tidy(&about.version),
                    machine: tidy(&about.machine),
                    ..about
                })
            }
            Said::Apps(apps) => {
                let apps = apps.into_iter().filter(|app| is_name(&app.id));
                let tidied = apps.map(|app| App {
                    name: tidy(&app.name),
                    ..app
                });
                Heard::Apps(tidied.collect())
            }
            Said::Picture { ending, bytes } => {
                ensure!(bytes <= LARGEST_PICTURE, "too much");
                ensure!(matches!(ending.as_str(), "png" | "svg"), "no picture");
                let mut picture = vec![0; bytes as usize];
                from.read_exact(&mut picture)?;
                Heard::Picture(ending, picture)
            }
            Said::End => return Ok(()),
        };
        if !heard(news) {
            bail!("stopped");
        }
    }
}

/// Whether this can be the name of a package or an app, and of a file, a service and a word in a
/// command without surprises.
pub fn is_name(name: &str) -> bool {
    let fits = |byte: u8| byte.is_ascii_alphanumeric() || b"+._-".contains(&byte);
    (1..=LONGEST_NAME).contains(&name.len())
        && name.bytes().all(fits)
        && name.as_bytes()[0].is_ascii_alphanumeric()
}

/// A name that can be shown: one line, not too long, and no signs that turn the writing around.
pub fn tidy(name: &str) -> String {
    let odd = |letter: &char| {
        !letter.is_control()
            && !matches!(letter, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
    };
    name.chars().filter(odd).take(LONGEST_NAME).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_plain() {
        for good in ["discord", "org.gnome.Boxes", "g++-13", "7zip"] {
            assert!(is_name(good), "{good}");
        }
        for bad in ["", "-y", "../x", "a b", "a/b", ".x", "é", &"x".repeat(81)] {
            assert!(!is_name(bad), "{bad}");
        }
        assert_eq!(tidy("Dis\u{202e}cord\n"), "Discord");
    }
}
