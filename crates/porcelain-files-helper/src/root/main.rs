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
mod person;
mod places;
mod work;

use std::io::BufReader;
use std::os::fd::FromRawFd as _;
use std::os::unix::net::UnixStream;
use std::process::ExitCode;
use std::sync::mpsc::channel;
use std::thread;

use porcelain_files_helper::{Ask, Refusal, Say, State, Tell, read, write};

use person::Person;

/// Where systemd puts the connection.
const LINE: i32 = 3;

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
            eprintln!("<3>{error}");
            ExitCode::FAILURE
        }
    }
}

type Broken = Box<dyn std::error::Error>;

fn serve(mut line: UnixStream) -> Result<(), Broken> {
    // By the system, not by what anyone says.
    let who = rustix::net::sockopt::socket_peercred(&line)?;
    let mut said = BufReader::new(line.try_clone()?);
    let Some(ask) = read::<Ask>(&mut said)? else {
        return Ok(());
    };
    let person = match Person::find(who.uid.as_raw()) {
        Ok(person) => person,
        Err(why) => {
            eprintln!("<4>user {}: {why}", who.uid.as_raw());
            return Ok(write(&mut line, &Say::Refused(Refusal::Broken))?);
        }
    };
    let state = || State {
        allowed: person.administrator && person.is_allowed(),
        administrator: person.administrator,
    };
    let answer = match ask {
        Ask::State => Say::State(state()),
        Ask::TakeBack => match person.take_back() {
            Ok(()) => {
                eprintln!("<5>{person}: sudo mode taken back");
                Say::State(state())
            }
            Err(error) => {
                eprintln!("<3>{person}: can't take back: {error}");
                Say::Refused(Refusal::Broken)
            }
        },
        Ask::Allow if !person.administrator => Say::Refused(Refusal::NotAnAdministrator),
        Ask::Allow if person.is_allowed() => Say::State(state()),
        Ask::Allow => {
            match ask::password(&line, who.pid.as_raw_nonzero().get(), who.uid.as_raw()) {
                Ok(()) => match person.allow() {
                    Ok(()) => {
                        eprintln!("<5>{person}: sudo mode allowed");
                        Say::State(state())
                    }
                    Err(error) => {
                        eprintln!("<3>{person}: can't note it down: {error}");
                        Say::Refused(Refusal::Broken)
                    }
                },
                Err(why) => {
                    eprintln!("<5>{person}: sudo mode not allowed: {why:?}");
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
                eprintln!("<3>links can't be turned off: {error}");
                return Ok(write(&mut line, &Say::Refused(Refusal::Broken))?);
            }
            let (answer, answers) = channel();
            let control = porcelain_files_engine::Control::new();
            let stops = control.clone();
            thread::spawn(move || {
                while let Ok(Some(tell)) = read::<Tell>(&mut said) {
                    match tell {
                        Tell::Clash(on) => drop(answer.send(on)),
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
