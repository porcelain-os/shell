//! polkit's own helper, which checks the password. It alone may tell polkit that it was right.
//!
//! It talks in lines: first come the person and the question, then it asks for what the system
//! wants to know (PAM), usually only the password.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, Stdio};

use crate::secret::Secret;

/// Where it listens, as a service of the system that is shut in.
const SOCKET: &str = "/run/polkit/agent-helper.socket";
/// The same as a program that starts with more rights, where the service is turned off.
const PROGRAM: &str = "/usr/lib/polkit-1/polkit-agent-helper-1";

#[derive(Debug, PartialEq, Eq)]
pub enum Said {
    /// It wants a word that nobody may see, or one that can be seen, with its own name for it.
    Hidden(String),
    Seen(String),
    /// It says something: that an account is locked, or to touch the fingerprint reader.
    Info(String),
    Right,
    Wrong,
}

impl Said {
    fn read(line: &str) -> Option<Self> {
        let line = line.trim_end_matches('\n');
        let (kind, rest) = line.split_once(' ').unwrap_or((line, ""));
        let text = unescape(rest).trim().to_owned();
        Some(match kind {
            "PAM_PROMPT_ECHO_OFF" => Self::Hidden(text),
            "PAM_PROMPT_ECHO_ON" => Self::Seen(text),
            "PAM_ERROR_MSG" | "PAM_TEXT_INFO" => Self::Info(text),
            "SUCCESS" => Self::Right,
            "FAILURE" => Self::Wrong,
            _ => return None,
        })
    }
}

/// It writes `\n`, `\"`, and bytes that aren't ASCII as `\303`.
fn unescape(text: &str) -> String {
    let mut out = Vec::with_capacity(text.len());
    let mut bytes = text.bytes().peekable();
    while let Some(byte) = bytes.next() {
        if byte != b'\\' {
            out.push(byte);
            continue;
        }
        match bytes.next() {
            Some(b'n') => out.push(b'\n'),
            Some(b't') => out.push(b'\t'),
            Some(digit @ b'0'..=b'7') => {
                let mut value = u32::from(digit - b'0');
                for _ in 0..2 {
                    let Some(digit @ b'0'..=b'7') = bytes.peek().copied() else {
                        break;
                    };
                    value = value * 8 + u32::from(digit - b'0');
                    bytes.next();
                }
                out.push(value as u8);
            }
            Some(other) => out.push(other),
            None => {}
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// One try: a helper that waits for the password.
pub struct Helper {
    reader: BufReader<Box<dyn Read + Send>>,
    writer: Box<dyn Write + Send>,
    child: Option<Child>,
}

impl Helper {
    pub fn start(name: &str, cookie: &str) -> io::Result<Self> {
        let mut helper = match UnixStream::connect(SOCKET) {
            Ok(stream) => {
                let reader = BufReader::new(Box::new(stream.try_clone()?) as Box<dyn Read + Send>);
                let mut helper = Self {
                    reader,
                    writer: Box::new(stream),
                    child: None,
                };
                helper.line(name.as_bytes())?;
                helper
            }
            Err(_) => {
                let mut child = Command::new(PROGRAM)
                    .arg(name)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .spawn()?;
                let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
                    return Err(io::ErrorKind::BrokenPipe.into());
                };
                Self {
                    reader: BufReader::new(Box::new(stdout)),
                    writer: Box::new(stdin),
                    child: Some(child),
                }
            }
        };
        helper.line(cookie.as_bytes())?;
        Ok(helper)
    }

    fn line(&mut self, words: &[u8]) -> io::Result<()> {
        self.writer.write_all(words)?;
        self.writer.write_all(b"\n")?;
        self.writer.flush()
    }

    /// Gives what it asked for. Straight from where it's kept, so there is no other copy.
    pub fn give(&mut self, secret: &Secret) -> io::Result<()> {
        self.line(secret.bytes())
    }

    /// Waits for what it says next. If it ends without a word, that is a no.
    pub fn listen(&mut self) -> io::Result<Said> {
        loop {
            let mut line = Vec::new();
            if self.reader.read_until(b'\n', &mut line)? == 0 {
                return Ok(Said::Wrong);
            }
            if let Some(said) = Said::read(&String::from_utf8_lossy(&line)) {
                return Ok(said);
            }
        }
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        // It ends when nobody listens any more; this only takes its leftovers away.
        self.writer = Box::new(io::sink());
        if let Some(mut child) = self.child.take() {
            let _ = child.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn understands_the_helper() {
        let read = |line| Said::read(line).unwrap();
        assert_eq!(
            read("PAM_PROMPT_ECHO_OFF Password: \n"),
            Said::Hidden("Password:".into())
        );
        assert_eq!(read("SUCCESS\n"), Said::Right);
        assert_eq!(read("FAILURE\n"), Said::Wrong);
        assert_eq!(
            read("PAM_ERROR_MSG \\303\\234ber \\\"3\\\" minutes\\nwait\n"),
            Said::Info("Über \"3\" minutes\nwait".into())
        );
        assert_eq!(Said::read("something else\n"), None);
    }
}
