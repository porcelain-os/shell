//! Checks what was typed, away from the window: the system takes its time after a wrong password.

use std::io;
use std::sync::mpsc::{self, Receiver};

use calloop::channel::Sender;
use porcelain_password::helper::{Helper, Said};
use porcelain_password::secret::Secret;

/// One try. Dropped, it's given up.
pub struct Check {
    /// Which try it is: what an earlier one says doesn't count any more.
    pub number: u32,
    give: mpsc::Sender<Secret>,
    /// The helper waits for a word.
    pub waits: bool,
    /// It was given one.
    pub given: bool,
    /// It said something after that.
    pub told: bool,
}

impl Check {
    pub fn start(number: u32, login: &str, cookie: &str, says: Sender<(u32, Said)>) -> Self {
        let (give, given) = mpsc::channel();
        let (login, cookie) = (login.to_owned(), cookie.to_owned());
        std::thread::spawn(move || {
            let end = talk(&login, &cookie, &given, |said| {
                says.send((number, said)).is_ok()
            });
            if let Err(err) = end {
                eprintln!("polkit's helper doesn't answer: {err}");
                let _ = says.send((number, Said::Wrong));
            }
        });
        Self {
            number,
            give,
            waits: false,
            given: false,
            told: false,
        }
    }

    pub fn give(&mut self, secret: Secret) {
        self.waits = false;
        self.given = true;
        // If nobody takes it, it's wiped with the message.
        let _ = self.give.send(secret);
    }
}

fn talk(
    login: &str,
    cookie: &str,
    given: &Receiver<Secret>,
    say: impl Fn(Said) -> bool,
) -> io::Result<()> {
    let mut helper = Helper::start(login, cookie)?;
    loop {
        let said = helper.listen()?;
        let (asks, over) = match said {
            Said::Hidden(_) | Said::Seen(_) => (true, false),
            Said::Info(_) => (false, false),
            Said::Right | Said::Wrong => (false, true),
        };
        if !say(said) || over {
            return Ok(());
        }
        if asks {
            let Ok(secret) = given.recv() else {
                return Ok(());
            };
            helper.give(&secret)?;
        }
    }
}
