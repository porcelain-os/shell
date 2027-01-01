//! The notifications of apps: `org.freedesktop.Notifications` on the session bus, as the Desktop
//! Notifications Specification describes it. Its socket is watched by the main loop.

use std::os::fd::{AsFd, BorrowedFd};
use std::rc::Rc;
use std::time::Duration;

use anyhow::Context as _;
use calloop::generic::Generic;
use calloop::{Interest, LoopHandle, Mode, PostAction};
use dbus::Message;
use dbus::arg::{PropMap, RefArg, prop_cast};
use dbus::channel::{BusType, Channel};
use dbus::message::MessageType;

use crate::notices::{Gone, Incoming};
use crate::shell::Shell;

const NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";

/// What the server can do. Words only, no markup: apps then send plain text.
const ABILITIES: &[&str] = &["actions", "body", "icon-static", "persistence"];

/// How long the bus may take to answer at the start.
const CALL_TIMEOUT: Duration = Duration::from_secs(5); // not a design value

const URGENT: u8 = 2;

const DESCRIPTION: &str = r#"<!DOCTYPE node PUBLIC "-//freedesktop//DTD D-BUS Object Introspection 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd">
<node><interface name="org.freedesktop.Notifications">
<method name="Notify"><arg type="s" direction="in"/><arg type="u" direction="in"/><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="as" direction="in"/><arg type="a{sv}" direction="in"/><arg type="i" direction="in"/><arg type="u" direction="out"/></method>
<method name="CloseNotification"><arg type="u" direction="in"/></method>
<method name="GetCapabilities"><arg type="as" direction="out"/></method>
<method name="GetServerInformation"><arg type="s" direction="out"/><arg type="s" direction="out"/><arg type="s" direction="out"/><arg type="s" direction="out"/></method>
<signal name="NotificationClosed"><arg type="u"/><arg type="u"/></signal>
<signal name="ActionInvoked"><arg type="u"/><arg type="s"/></signal>
</interface></node>"#;

/// What an app asks for.
#[derive(Debug, PartialEq)]
pub enum Request {
    Notify(Box<Incoming>),
    Close(u32),
}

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
    /// Becomes the one that shows notifications.
    pub fn listen(handle: &LoopHandle<'static, Shell>) -> anyhow::Result<Self> {
        let mut channel = Channel::get_private(BusType::Session).context("no session bus")?;
        channel.set_watch_enabled(true);
        /// Fail rather than wait for another program to give the name up.
        const DO_NOT_QUEUE: u32 = 4;
        const OWNER: u32 = 1;
        let request = Message::call_with_args(
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "RequestName",
            (NAME, DO_NOT_QUEUE),
        );
        let answer = channel.send_with_reply_and_block(request, CALL_TIMEOUT)?;
        anyhow::ensure!(
            answer.get1::<u32>() == Some(OWNER),
            "another program shows notifications"
        );
        let bus = Self(Rc::new(channel));
        let socket = Generic::new(Socket(bus.clone()), Interest::READ, Mode::Level);
        handle
            .insert_source(socket, |_, socket, shell: &mut Shell| {
                let bus = socket.0.clone();
                if bus.0.read_write(Some(Duration::ZERO)).is_err() {
                    log::warn!("the session bus is gone: no more notifications from apps");
                    return Ok(PostAction::Remove);
                }
                bus.answer(shell);
                Ok(PostAction::Continue)
            })
            .map_err(|err| anyhow::anyhow!("{}", err.error))?;
        // Whoever was faster than the watch.
        let early = bus.clone();
        handle.insert_idle(move |shell| early.answer(shell));
        Ok(bus)
    }

    fn answer(&self, shell: &mut Shell) {
        while let Some(message) = self.0.pop_message() {
            if message.msg_type() != MessageType::MethodCall {
                continue;
            }
            let answer = match read(&message) {
                Ok(Some(Request::Notify(incoming))) => {
                    message.return_with_args((shell.notify(*incoming),))
                }
                Ok(Some(Request::Close(id))) => {
                    shell.take_back_notice(id);
                    message.method_return()
                }
                Ok(None) => {
                    match facts(&message).or_else(|| dbus::channel::default_reply(&message)) {
                        Some(answer) => answer,
                        None => continue,
                    }
                }
                Err(err) => message.error(
                    &"org.freedesktop.DBus.Error.InvalidArgs".into(),
                    &std::ffi::CString::new(err.to_string()).unwrap_or_default(),
                ),
            };
            if !message.get_no_reply() {
                self.send(answer);
            }
        }
    }

    fn send(&self, message: Message) {
        if self.0.send(message).is_err() {
            log::warn!("can't answer an app on the session bus");
        }
        self.0.flush();
    }

    /// Tells the app that sent it, and nobody else.
    fn tell<A: dbus::arg::AppendAll>(&self, sender: &str, signal: &str, args: A) {
        let Ok(mut message) = Message::new_signal(PATH, NAME, signal) else {
            return;
        };
        let Ok(to) = dbus::strings::BusName::new(sender) else {
            return;
        };
        message.set_destination(Some(to));
        message.append_all(args);
        self.send(message);
    }

    pub fn closed(&self, sender: &str, id: u32, why: Gone) {
        self.tell(sender, "NotificationClosed", (id, why as u32));
    }

    pub fn invoked(&self, sender: &str, id: u32, action: &str) {
        self.tell(sender, "ActionInvoked", (id, action));
    }
}

/// Reads a call that changes what is shown; `None` for any other.
fn read(message: &Message) -> anyhow::Result<Option<Request>> {
    if message.interface().is_some_and(|i| &*i != NAME) {
        return Ok(None);
    }
    Ok(match message.member().as_deref() {
        Some("Notify") => {
            let mut args = message.iter_init();
            let app_name: String = args.read()?;
            let replaces: u32 = args.read()?;
            let app_icon: String = args.read()?;
            let title: String = args.read()?;
            let text: String = args.read()?;
            let actions: Vec<String> = args.read()?;
            let hints: PropMap = args.read()?;
            let timeout: i32 = args.read()?;
            let word = |name: &str| prop_cast::<String>(&hints, name).filter(|w| !w.is_empty());
            let yes = |name: &str| {
                let hint = hints.get(name).map(|hint| &hint.0);
                hint.and_then(|hint| hint.as_i64()).is_some_and(|n| n != 0)
            };
            let urgency = hints.get("urgency").and_then(|hint| hint.0.as_u64());
            Some(Request::Notify(Box::new(Incoming {
                sender: message.sender().map(|sender| sender.to_string()),
                replaces,
                app_name,
                desktop_entry: word("desktop-entry").cloned(),
                icon: word("image-path")
                    .or_else(|| word("image_path"))
                    .cloned()
                    .or(Some(app_icon))
                    .filter(|icon| !icon.is_empty()),
                title,
                text,
                actions: actions
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|[id, words]| (id.clone(), words.clone()))
                    .collect(),
                urgent: urgency == Some(URGENT.into()),
                fleeting: yes("transient"),
                // Other times are the design's to choose.
                stays: timeout == 0,
                resident: yes("resident"),
            })))
        }
        Some("CloseNotification") => Some(Request::Close(message.read1()?)),
        _ => None,
    })
}

/// Answers a call that only asks.
fn facts(message: &Message) -> Option<Message> {
    match (message.interface().as_deref(), message.member().as_deref()) {
        (Some(NAME) | None, Some("GetCapabilities")) => {
            Some(message.return_with_args((ABILITIES.to_vec(),)))
        }
        (Some(NAME) | None, Some("GetServerInformation")) => Some(message.return_with_args((
            "porcelain-shell",
            "Porcelain OS",
            env!("CARGO_PKG_VERSION"),
            "1.2",
        ))),
        (Some("org.freedesktop.DBus.Introspectable"), Some("Introspect")) => {
            Some(message.return_with_args((DESCRIPTION,)))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use dbus::arg::Variant;

    use super::*;

    fn call(hints: &[(&str, Box<dyn RefArg>)], timeout: i32) -> Message {
        let hints: PropMap = hints
            .iter()
            .map(|(name, hint)| (name.to_string(), Variant(hint.box_clone())))
            .collect();
        let message = Message::new_method_call(NAME, PATH, NAME, "Notify").unwrap();
        let message = message.append3("Discord", 7u32, "discord");
        let message = message.append3(
            "Ada",
            "Hello <b>",
            vec!["default", "Open", "r", "Reply", "odd"],
        );
        message.append2(hints, timeout)
    }

    fn incoming(message: &Message) -> Incoming {
        match read(message).unwrap() {
            Some(Request::Notify(incoming)) => *incoming,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_notification() {
        let hints: [(&str, Box<dyn RefArg>); 4] = [
            ("urgency", Box::new(2u8)),
            ("transient", Box::new(true)),
            ("desktop-entry", Box::new("discord".to_string())),
            ("x-unknown", Box::new(1.5f64)),
        ];
        let read = incoming(&call(&hints, 0));
        assert_eq!(read.app_name, "Discord");
        assert_eq!(read.replaces, 7);
        assert_eq!(read.desktop_entry.as_deref(), Some("discord"));
        assert_eq!(read.icon.as_deref(), Some("discord"));
        assert_eq!(
            (read.title.as_str(), read.text.as_str()),
            ("Ada", "Hello <b>")
        );
        assert_eq!(
            read.actions,
            [
                ("default".into(), "Open".into()),
                ("r".into(), "Reply".into())
            ]
        );
        assert!(read.urgent && read.fleeting && read.stays && !read.resident);
    }

    #[test]
    fn hints_of_the_wrong_kind_are_nothing() {
        let hints: [(&str, Box<dyn RefArg>); 3] = [
            ("urgency", Box::new("very".to_string())),
            // Some send numbers for yes.
            ("transient", Box::new(1i32)),
            ("desktop-entry", Box::new(5u32)),
        ];
        let read = incoming(&call(&hints, -1));
        assert!(!read.urgent && read.fleeting && !read.stays);
        assert_eq!(read.desktop_entry, None);
    }

    #[test]
    fn a_broken_call_is_an_error() {
        let message = Message::new_method_call(NAME, PATH, NAME, "Notify").unwrap();
        assert!(read(&message.append1("Discord")).is_err());
        let other = Message::new_method_call(NAME, PATH, NAME, "Dance").unwrap();
        assert_eq!(read(&other).unwrap(), None);
        assert!(facts(&other).is_none());
    }
}
