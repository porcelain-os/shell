//! Does one thing as root for the Files of one person, and ends. The system starts it when Files
//! connects to its socket, see `data/systemd/porcelain-files-helper@.service`.
//!
//! Who may: an administrator who gave their password once. What: the actions in `Order`, on real
//! places, on the very files that Files showed. It follows no links at all, which Linux itself sees
//! to, so nobody can lead it somewhere else while it works.
//!
//! It isn't there to stop the person's own programs. After the password, any of them can ask, too.

mod ask;
mod labels;
mod lock;
mod note;
mod person;
mod places;
mod work;

use std::io::{BufRead as _, BufReader, ErrorKind};
use std::os::fd::FromRawFd as _;
use std::os::unix::net::UnixStream;
use std::process::ExitCode;
use std::sync::mpsc::sync_channel;
use std::thread;
use std::time::Duration;

use porcelain_files_helper::{Ask, LONGEST, Refusal, SHORT, Say, State, Tell, read_up_to, write};

use note::note;
use person::Person;

/// Where systemd puts the connection.
const LINE: i32 = 3;
/// Files says at once what it wants.
const WAITS: Duration = Duration::from_secs(10); // not a design value

fn main() -> ExitCode {
    if !rustix::process::getuid().is_root() || std::env::var_os("LISTEN_FDS").is_none() {
        eprintln!("Files starts this by itself, through the system");
        return ExitCode::FAILURE;
    }
    // SAFETY: systemd gave us this one, and nothing else here knows it.
    let line = unsafe { UnixStream::from_raw_fd(LINE) };
    match serve(line) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            note!(3, "{error}");
            ExitCode::FAILURE
        }
    }
}

type Broken = Box<dyn std::error::Error>;

fn serve(mut line: UnixStream) -> Result<(), Broken> {
    // By the system, not by what anyone says.
    let who = rustix::net::sockopt::socket_peercred(&line)?;
    let mut said = BufReader::new(line.try_clone()?);
    let person = match Person::find(who.uid.as_raw()) {
        Ok(person) => person,
        Err(why) => {
            note!(4, "user {}: {why}", who.uid.as_raw());
            return Ok(write(&mut line, &Say::Refused(Refusal::Broken))?);
        }
    };
    // Whoever may nothing only gets to say little. And nobody keeps this waiting.
    let may = person.administrator && person.is_allowed();
    line.set_read_timeout(Some(WAITS))?;
    let ask = match read_up_to::<Ask>(&mut said, if may { LONGEST } else { SHORT }) {
        Ok(Some(ask)) => ask,
        Ok(None) => return Ok(()),
        Err(error) if error.kind() == ErrorKind::FileTooLarge => {
            note!(4, "{person}: {error}");
            // Heard to the end without keeping it, or Files wouldn't hear the answer.
            let _ = said.skip_until(b'\n');
            let why = match (may, person.administrator) {
                (true, _) => Refusal::TooMuch,
                (_, true) => Refusal::NotAllowed,
                _ => Refusal::NotAnAdministrator,
            };
            return Ok(write(&mut line, &Say::Refused(why))?);
        }
        Err(error) => return Err(error.into()),
    };
    line.set_read_timeout(None)?;
    let state = || State {
        allowed: person.administrator && person.is_allowed(),
        administrator: person.administrator,
    };
    let answer = match ask {
        Ask::State => Say::State(state()),
        Ask::TakeBack => match person.take_back() {
            Ok(()) => {
                note!(5, "{person}: sudo mode taken back");
                Say::State(state())
            }
            Err(error) => {
                note!(3, "{person}: can't take back: {error}");
                Say::Refused(Refusal::Broken)
            }
        },
        Ask::Allow if !person.administrator => Say::Refused(Refusal::NotAnAdministrator),
        Ask::Allow if person.is_allowed() => Say::State(state()),
        Ask::Allow => {
            match ask::password(&line, who.pid.as_raw_nonzero().get(), who.uid.as_raw()) {
                Ok(()) => match person.allow() {
                    Ok(()) => {
                        note!(5, "{person}: sudo mode allowed");
                        Say::State(state())
                    }
                    Err(error) => {
                        note!(3, "{person}: can't note it down: {error}");
                        Say::Refused(Refusal::Broken)
                    }
                },
                Err(why) => {
                    note!(5, "{person}: sudo mode not allowed: {why:?}");
                    Say::Refused(why)
                }
            }
        }
        Ask::Do(_) if !person.administrator => Say::Refused(Refusal::NotAnAdministrator),
        Ask::Do(_) if !person.is_allowed() => Say::Refused(Refusal::NotAllowed),
        Ask::Do(order) => {
            // Everything that needs other rights comes first.
            person.prepare();
            if let Err(error) = lock::lock() {
                note!(3, "links can't be turned off: {error}");
                return Ok(write(&mut line, &Say::Refused(Refusal::Broken))?);
            }
            // One question at a time, so one answer. More of them would only fill the memory.
            let (answer, answers) = sync_channel(1);
            let control = porcelain_files_engine::Control::new();
            let stops = control.clone();
            thread::spawn(move || {
                while let Ok(Some(tell)) = read_up_to::<Tell>(&mut said, SHORT) {
                    match tell {
                        Tell::Clash(on) => drop(answer.try_send(on)),
                        Tell::Pause(on) => stops.pause(on),
                        Tell::Stop => stops.stop(),
                    }
                }
                // Files is gone.
                stops.stop();
            });
            work::run(order, &person, &control, line.try_clone()?, answers)
        }
    };
    // Files may be gone by now.
    let _ = write(&mut line, &answer);
    Ok(())
}
