//! What is said while something is done, a line each, for the window that shows it.

use std::io::{self, Write as _};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Step {
    /// How far all of it is, from 0 to 1.
    At(f32),
    /// Bytes of what is downloaded right now.
    Got {
        now: u64,
        all: u64,
    },
    Done,
    Failed(Why),
}

/// Why it didn't work, in as far as a person can do something about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Why {
    NoInternet,
    NoSpace,
    /// It needs something that isn't there.
    Unfit,
    /// It's made for other computers.
    Machine,
    Broken,
    Cancelled,
    Other,
}

impl std::fmt::Display for Why {
    fn fmt(&self, to: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(to, "{self:?}")
    }
}

impl std::error::Error for Why {}

impl Why {
    /// What went wrong, from an error on its way up.
    pub fn of(err: &anyhow::Error) -> Self {
        if let Some(why) = err.downcast_ref::<Self>() {
            return *why;
        }
        let is_full = err.chain().any(|cause| {
            let cause = cause.downcast_ref::<io::Error>().map(io::Error::kind);
            matches!(
                cause,
                Some(io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded)
            )
        });
        if is_full { Self::NoSpace } else { Self::Other }
    }

    /// From what a program wrote before it gave up.
    pub fn from_words(said: &str) -> Self {
        let has = |words: &[&str]| words.iter().any(|word| said.contains(word));
        if has(&[
            "No space left",
            "no space left",
            "not enough free space",
            "Disk quota exceeded",
        ]) {
            Self::NoSpace
        } else if has(&[
            "Temporary failure resolving",
            "failure in name resolution",
            "pinging container registry",
            "dial tcp",
            "Could not resolve",
            "Couldn't resolve",
            "Could not connect",
            "Unable to connect",
            "Connection failed",
            "Connection timed out",
            "Curl error (",
            "Couldn't connect",
            "Network is unreachable",
            "no such host",
            "network is unreachable",
            "connection refused",
            "i/o timeout",
            "Timeout was reached",
            "Failed to download metadata",
        ]) {
            Self::NoInternet
        } else if has(&[
            "unmet dependencies",
            "held broken packages",
            "nothing provides",
            "Failed to resolve the transaction",
            "Unable to satisfy dependencies",
        ]) {
            Self::Unfit
        } else if has(&[
            "unexpected end of file",
            "corrupted",
            "could not be parsed",
            "lzma error",
            "decompress",
            "Failed to open local package",
            "cpio: ",
            "digest",
        ]) {
            Self::Broken
        } else {
            Self::Other
        }
    }
}

/// Says how far it is. A part of the work counts from 0 to 1 as well, and is only a piece of all.
pub struct Teller {
    say: Box<dyn FnMut(Step)>,
    from: f32,
    to: f32,
    last: f32,
    got: Option<(u64, u64)>,
}

impl Teller {
    pub fn new(say: impl FnMut(Step) + 'static) -> Self {
        Self {
            say: Box::new(say),
            from: 0.,
            to: 1.,
            last: -1.,
            got: None,
        }
    }

    /// As lines, for another program. One that nobody hears anymore ends.
    pub fn lines() -> Self {
        Self::new(|step| {
            let Ok(text) = serde_json::to_string(&step) else {
                return;
            };
            if writeln!(io::stdout(), "{text}").is_err() {
                std::process::exit(1);
            }
        })
    }

    /// From here on, `at` counts from there to there.
    pub fn part(&mut self, from: f32, to: f32) {
        (self.from, self.to) = (from, to);
        self.at(0.);
    }

    pub fn at(&mut self, share: f32) {
        let now = self.from + share.clamp(0., 1.) * (self.to - self.from);
        // Never back, and not for less than anybody sees.
        if now >= self.last + 0.002 {
            self.last = now;
            (self.say)(Step::At(now));
        }
    }

    pub fn say(&mut self, step: Step) {
        (self.say)(step);
    }

    pub fn got(&mut self, now: u64, all: u64) {
        // Two hundred steps are smooth enough.
        if self.got != Some((now * 200 / all.max(1), all)) {
            self.got = Some((now * 200 / all.max(1), all));
            (self.say)(Step::Got { now, all });
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;

    #[test]
    fn it_never_goes_back() {
        let said = Rc::new(RefCell::new(Vec::new()));
        let to = said.clone();
        let mut teller = Teller::new(move |step| to.borrow_mut().push(step));
        teller.part(0., 0.5);
        teller.at(1.);
        teller.at(0.2);
        teller.part(0.5, 1.);
        teller.at(0.5);
        let at = [0., 0.5, 0.75].map(Step::At).to_vec();
        assert_eq!(*said.borrow(), at);
    }

    #[test]
    fn knows_why() {
        let why = |text| Why::from_words(text);
        assert_eq!(
            why("E: Temporary failure resolving 'deb.debian.org'"),
            Why::NoInternet
        );
        assert_eq!(why("write: No space left on device"), Why::NoSpace);
        assert_eq!(
            why(
                "x : Depends: libx but it is not installable\nE: Unable to correct problems, you have held broken packages."
            ),
            Why::Unfit
        );
        let err = anyhow::Error::new(Why::Machine)
            .context("more")
            .context("and more");
        assert_eq!(Why::of(&err), Why::Machine);
    }
}
