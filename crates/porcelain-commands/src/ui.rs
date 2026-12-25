//! How the commands talk: short lines, in the Terminal's own colors.

use std::env;
use std::fmt::Display;
use std::fs::File;
use std::io::{self, BufRead as _, BufReader, IsTerminal as _, Write as _};
use std::process::ExitCode;

use crate::help::Help;

/// How wide a progress bar is, in characters.
const BAR: usize = 30; // not a design value

/// Whether someone sees styles: not in a pipe or a file.
pub fn styled() -> bool {
    io::stdout().is_terminal()
        && env::var_os("NO_COLOR").is_none_or(|value| value.is_empty())
        && env::var_os("TERM").is_none_or(|term| term != "dumb")
}

pub fn bold(text: impl Display) -> String {
    style("1", text)
}

/// For what matters less, as Porcelain's secondary text.
pub fn dim(text: impl Display) -> String {
    style("2", text)
}

fn style(code: &str, text: impl Display) -> String {
    if styled() {
        format!("\x1b[{code}m{text}\x1b[m")
    } else {
        text.to_string()
    }
}

/// Asks before something that can't be taken back. Only a typed yes counts; without a Terminal
/// to ask in, the answer is no.
pub fn ask(question: &str) -> anyhow::Result<bool> {
    let Ok(mut terminal) = File::options().read(true).write(true).open("/dev/tty") else {
        return Ok(false);
    };
    write!(terminal, "{question} [y/N] ")?;
    let mut answer = String::new();
    BufReader::new(terminal).read_line(&mut answer)?;
    Ok(is_yes(&answer))
}

fn is_yes(answer: &str) -> bool {
    matches!(answer.trim().to_lowercase().as_str(), "y" | "yes")
}

/// For `-h` and `--help`.
pub fn usage(args: &[String], help: &Help) -> Option<ExitCode> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        print!("{}", help.page());
        return Some(ExitCode::SUCCESS);
    }
    None
}

/// For arguments that make no sense.
pub fn wrong(help: &Help) -> anyhow::Result<ExitCode> {
    eprintln!("usage: {}", help.usage);
    Ok(ExitCode::from(64))
}

/// A line that is written over as it changes. Without a Terminal only its last text shows.
pub struct Line {
    live: bool,
    last: String,
}

impl Line {
    pub fn new() -> Self {
        Self {
            live: styled(),
            last: String::new(),
        }
    }

    pub fn show(&mut self, text: String) {
        if self.live && text != self.last {
            print!("\r\x1b[K{text}");
            let _ = io::stdout().flush();
        }
        self.last = text;
    }

    /// Leaves the text there.
    pub fn done(&mut self) {
        if self.last.is_empty() {
            return;
        }
        if self.live {
            println!();
        } else {
            println!("{}", self.last);
        }
        self.last.clear();
    }

    /// Takes the text away.
    pub fn clear(&mut self) {
        if self.live && !self.last.is_empty() {
            print!("\r\x1b[K");
            let _ = io::stdout().flush();
        }
        self.last.clear();
    }
}

pub fn bar(share: f64) -> String {
    let full = (share.clamp(0., 1.) * BAR as f64).round() as usize;
    format!("{}{}", bold("━".repeat(full)), dim("━".repeat(BAR - full)))
}

/// In the units people know from downloads and disks.
pub fn bytes(bytes: u64) -> String {
    let mut size = bytes as f64;
    let mut unit = 0;
    let units = ["B", "KB", "MB", "GB", "TB"];
    while size >= 999.5 && unit + 1 < units.len() {
        size /= 1000.;
        unit += 1;
    }
    if unit > 1 && size < 9.95 {
        format!("{size:.1} {}", units[unit])
    } else {
        format!("{size:.0} {}", units[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_yes_is_a_yes() {
        assert!(is_yes("y\n") && is_yes("Yes\n"));
        assert!(!is_yes("\n") && !is_yes("") && !is_yes("yellow\n"));
    }

    #[test]
    fn sizes_read_plainly() {
        assert_eq!(bytes(0), "0 B");
        assert_eq!(bytes(12_400), "12 KB");
        assert_eq!(bytes(999_600), "1.0 MB");
        assert_eq!(bytes(214_000_000), "214 MB");
        assert_eq!(bytes(1_370_000_000), "1.4 GB");
    }
}
