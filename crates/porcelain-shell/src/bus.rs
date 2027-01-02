//! A name of ours on the session bus, for what apps ask of the desktop. Its socket is watched by the
//! main loop.

use std::os::fd::{AsFd, BorrowedFd};
use std::rc::Rc;
use std::time::Duration;

use anyhow::Context as _;
use calloop::generic::Generic;
use calloop::{Interest, LoopHandle, Mode, PostAction};
use dbus::Message;
use dbus::channel::{BusType, Channel};

use crate::shell::Shell;

/// How long the bus may take to answer at the start.
const CALL_TIMEOUT: Duration = Duration::from_secs(5); // not a design value

/// The connection to the bus, to answer on.
#[derive(Clone)]
pub struct Bus(Rc<Channel>);

/// Its socket, for the main loop.
struct Socket(Bus);

impl AsFd for Socket {
    fn as_fd(&self) -> BorrowedFd<'_> {
        // SAFETY: the channel keeps its socket open as long as it lives.
        unsafe { BorrowedFd::borrow_raw(self.0.0.watch().fd) }
    }
}

impl Bus {
    /// Takes `name`, if no other program has it. `heard` gets all that is sent to it.
    pub fn listen(
        handle: &LoopHandle<'static, Shell>,
        name: &str,
        heard: fn(&mut Shell, &Self, Message),
    ) -> anyhow::Result<Self> {
        let mut channel = Channel::get_private(BusType::Session).context("no session bus")?;
        channel.set_watch_enabled(true);
        /// Fail rather than wait for another program to give the name up.
        const DO_NOT_QUEUE: u32 = 4;
        const OWNER: u32 = 1;
        let request = ask_bus("RequestName").append2(name, DO_NOT_QUEUE);
        let answer = channel.send_with_reply_and_block(request, CALL_TIMEOUT)?;
        anyhow::ensure!(
            answer.get1::<u32>() == Some(OWNER),
            "another program is {name}"
        );
        let bus = Self(Rc::new(channel));
        let name = name.to_owned();
        let socket = Generic::new(Socket(bus.clone()), Interest::READ, Mode::Level);
        handle
            .insert_source(socket, move |_, socket, shell: &mut Shell| {
                let bus = socket.0.clone();
                if bus.0.read_write(Some(Duration::ZERO)).is_err() {
                    log::warn!("the session bus is gone, and {name} with it");
                    return Ok(PostAction::Remove);
                }
                bus.hear(shell, heard);
                Ok(PostAction::Continue)
            })
            .map_err(|err| anyhow::anyhow!("{}", err.error))?;
        // Whoever was faster than the watch.
        let early = bus.clone();
        handle.insert_idle(move |shell| early.hear(shell, heard));
        Ok(bus)
    }

    fn hear(&self, shell: &mut Shell, heard: fn(&mut Shell, &Self, Message)) {
        while let Some(message) = self.0.pop_message() {
            heard(shell, self, message);
        }
    }

    /// The number that an answer to it will carry.
    pub fn send(&self, message: Message) -> Option<u32> {
        let sent = self.0.send(message).ok();
        if sent.is_none() {
            log::warn!("can't talk to an app on the session bus");
        }
        self.0.flush();
        sent
    }

    /// Answers a call, if its sender wants to know.
    pub fn answer(&self, call: &Message, answer: Message) {
        if !call.get_no_reply() {
            self.send(answer);
        }
    }
}

/// A question to the bus itself.
pub fn ask_bus(method: &str) -> Message {
    let bus = "org.freedesktop.DBus";
    Message::call_with_args(bus, "/org/freedesktop/DBus", bus, method, ())
}
