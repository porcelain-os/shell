//! Has the system ask for the password. It opens the password window, which only the system's own
//! check hears the password from.

use std::collections::HashMap;
use std::fs;
use std::os::unix::net::UnixStream;
use std::time::Duration;

use crate::note::note;
use dbus::Message;
use dbus::arg::{RefArg, Variant};
use dbus::channel::Channel;
use porcelain_files_helper::Refusal;

const ACTION: &str = "org.porcelain.files.allow";
const POLKIT: &str = "org.freedesktop.PolicyKit1";
const AUTHORITY: &str = "/org/freedesktop/PolicyKit1/Authority";
const INTERFACE: &str = "org.freedesktop.PolicyKit1.Authority";
/// How soon we see that Files is gone.
const LOOK: Duration = Duration::from_millis(200); // not a design value

pub fn password(line: &UnixStream, process: i32, user: u32) -> Result<(), Refusal> {
    let broken = |error: &dyn std::fmt::Display| {
        note!(3, "the password can't be asked for: {error}");
        Refusal::Broken
    };
    let start = started(process).ok_or(Refusal::Dismissed)?;
    let mut bus =
        Channel::get_private(dbus::channel::BusType::System).map_err(|error| broken(&error))?;
    bus.set_watch_enabled(true);
    let mut subject: HashMap<&str, Variant<Box<dyn RefArg>>> = HashMap::new();
    subject.insert("pid", Variant(Box::new(process as u32)));
    subject.insert("start-time", Variant(Box::new(start)));
    subject.insert("uid", Variant(Box::new(user as i32)));
    let ours = format!("files-{}", std::process::id());
    let ask = Message::new_method_call(POLKIT, AUTHORITY, INTERFACE, "CheckAuthorization")
        .map_err(|error| broken(&error))?
        .append3(
            ("unix-process", subject),
            ACTION,
            HashMap::<&str, &str>::new(),
        )
        // It may ask someone.
        .append2(1u32, &ours);
    let waits = bus.send(ask).map_err(|()| broken(&"the bus is gone"))?;
    loop {
        bus.read_write(Some(LOOK))
            .map_err(|()| broken(&"the bus is gone"))?;
        while let Some(mut said) = bus.pop_message() {
            if said.get_reply_serial() != Some(waits) {
                continue;
            }
            said.as_result().map_err(|error| broken(&error))?;
            let (yes, could, details): (bool, bool, HashMap<String, String>) = said
                .read1::<(bool, bool, HashMap<String, String>)>()
                .map_err(|error| broken(&error))?;
            return match (yes, could) {
                (true, _) => Ok(()),
                _ if details.contains_key("polkit.dismissed") => Err(Refusal::Dismissed),
                (_, true) => Err(Refusal::NoWindow),
                _ => Err(Refusal::NotAllowed),
            };
        }
        if hung_up(line) {
            if let Ok(stop) =
                Message::new_method_call(POLKIT, AUTHORITY, INTERFACE, "CancelCheckAuthorization")
            {
                let _ = bus.send(stop.append1(&ours));
                bus.flush();
            }
            return Err(Refusal::Dismissed);
        }
    }
}

/// When a program started, so that another one with the same number isn't taken for it.
fn started(process: i32) -> Option<u64> {
    let stat = fs::read_to_string(format!("/proc/{process}/stat")).ok()?;
    // Its name can have anything in it, also brackets.
    let after = &stat[stat.rfind(')')? + 1..];
    after.split_whitespace().nth(19)?.parse().ok()
}

fn hung_up(line: &UnixStream) -> bool {
    use rustix::event::{PollFd, PollFlags, poll};
    let mut look = [PollFd::new(line, PollFlags::RDHUP)];
    let now = rustix::time::Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    poll(&mut look, Some(&now)).is_ok_and(|_| {
        look[0]
            .revents()
            .intersects(PollFlags::RDHUP | PollFlags::HUP | PollFlags::ERR)
    })
}
