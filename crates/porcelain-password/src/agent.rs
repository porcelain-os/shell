//! The session's side of polkit: takes its questions, one after the other.

use std::collections::{HashMap, VecDeque};
use std::io;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use anyhow::{Context as _, bail};
use dbus::arg::{PropMap, RefArg, Variant};
use dbus::channel::{BusType, Channel};
use dbus::message::MessageType;
use dbus::{Message, strings};

use crate::question::{End, Look, Question};
use crate::words::words;

const POLKIT: &str = "org.freedesktop.PolicyKit1";
const AUTHORITY_PATH: &str = "/org/freedesktop/PolicyKit1/Authority";
const AUTHORITY: &str = "org.freedesktop.PolicyKit1.Authority";
const AGENT: &str = "org.freedesktop.PolicyKit1.AuthenticationAgent";
/// Where polkit finds us.
const PATH: &str = "/org/porcelain/Password";
const BUS: &str = "org.freedesktop.DBus";
const BUS_PATH: &str = "/org/freedesktop/DBus";
/// How long polkit and the bus get to answer.
const PATIENCE: Duration = Duration::from_secs(25); // not a design value

struct Asked {
    /// Answered when the question is over.
    call: Message,
    question: Question,
}

struct Open {
    asked: Asked,
    window: Child,
    socket: UnixStream,
}

pub struct Agent {
    bus: Channel,
    /// polkit's own name on the bus. Nobody else may ask.
    polkit: String,
    waiting: VecDeque<Asked>,
    open: Option<Open>,
}

impl Agent {
    pub fn new() -> anyhow::Result<Self> {
        let mut bus =
            Channel::get_private(BusType::System).context("can't reach the system bus")?;
        bus.set_watch_enabled(true);
        let mut agent = Self {
            bus,
            polkit: String::new(),
            waiting: VecDeque::new(),
            open: None,
        };
        // polkit forgets us when it starts again.
        let rule = format!(
            "type='signal',sender='{BUS}',interface='{BUS}',member='NameOwnerChanged',arg0='{POLKIT}'"
        );
        agent.call(message(BUS, BUS_PATH, BUS, "AddMatch")?.append1(rule))?;
        agent.register()?;
        Ok(agent)
    }

    fn call(&self, message: Message) -> anyhow::Result<Message> {
        Ok(self.bus.send_with_reply_and_block(message, PATIENCE)?)
    }

    fn register(&mut self) -> anyhow::Result<()> {
        let mut session = PropMap::new();
        session.insert("session-id".into(), Variant(Box::new(self.session()?)));
        let language = std::env::var("LANG").unwrap_or_else(|_| "C".into());
        // Starts polkit, if it isn't there.
        self.call(
            message(
                POLKIT,
                AUTHORITY_PATH,
                AUTHORITY,
                "RegisterAuthenticationAgent",
            )?
            .append3(("unix-session", session), language, PATH),
        )
        .context("polkit doesn't take us")?;
        let owner = message(BUS, BUS_PATH, BUS, "GetNameOwner")?.append1(POLKIT);
        self.polkit = self.call(owner)?.read1()?;
        Ok(())
    }

    /// The person's session on the screen. This program isn't inside it, as a service.
    fn session(&self) -> anyhow::Result<String> {
        let get = message(
            "org.freedesktop.login1",
            "/org/freedesktop/login1/user/self",
            "org.freedesktop.DBus.Properties",
            "Get",
        )?
        .append2("org.freedesktop.login1.User", "Display");
        let reply = self.call(get).context("no session")?;
        let Variant(display): Variant<(String, strings::Path)> = reply.read1()?;
        if display.0.is_empty() {
            bail!("nobody is at the screen");
        }
        Ok(display.0)
    }

    /// Takes questions until the bus is gone.
    pub fn run(mut self) -> anyhow::Result<()> {
        loop {
            self.wait()?;
            if self.bus.read_write(Some(Duration::ZERO)).is_err() {
                bail!("the system bus is gone");
            }
            while let Some(message) = self.bus.pop_message() {
                self.handle(message)?;
            }
            if self.open.as_ref().is_some_and(|open| ended(&open.socket)) {
                self.finish();
            }
            while self.open.is_none()
                && let Some(asked) = self.waiting.pop_front()
            {
                self.open(asked);
            }
            self.bus.flush();
        }
    }

    /// Sleeps until polkit or the window has something to say.
    fn wait(&self) -> io::Result<()> {
        let watch = self.bus.watch();
        let mut events = libc::POLLIN;
        if watch.write {
            events |= libc::POLLOUT;
        }
        let entry = |fd, events| libc::pollfd {
            fd,
            events,
            revents: 0,
        };
        let window = self.open.as_ref().map_or(-1, |o| o.socket.as_raw_fd());
        let mut list = [entry(watch.fd, events), entry(window, libc::POLLIN)];
        // SAFETY: the list is as long as we say.
        let result = unsafe { libc::poll(list.as_mut_ptr(), list.len() as libc::nfds_t, -1) };
        if result < 0 {
            let err = io::Error::last_os_error();
            if err.kind() != io::ErrorKind::Interrupted {
                return Err(err);
            }
        }
        Ok(())
    }

    fn handle(&mut self, message: Message) -> anyhow::Result<()> {
        if message.msg_type() == MessageType::Signal {
            if message.member().as_deref() == Some("NameOwnerChanged")
                && let (Some(name), _, Some(new)) = message.get3::<String, String, String>()
                && name == POLKIT
                && new != self.polkit
            {
                // Its questions went with it.
                self.waiting.clear();
                self.close();
                // Nobody has the name for a moment while it starts again.
                if !new.is_empty() {
                    self.register()?;
                }
            }
            return Ok(());
        }
        if message.msg_type() != MessageType::MethodCall {
            return Ok(());
        }
        if message.sender().as_deref() != Some(&*self.polkit)
            || message.interface().as_deref() != Some(AGENT)
        {
            self.refuse(&message, "org.freedesktop.DBus.Error.AccessDenied");
            return Ok(());
        }
        match message.member().as_deref() {
            Some("BeginAuthentication") => match read(&message) {
                Some(question) => self.waiting.push_back(Asked {
                    call: message,
                    question,
                }),
                None => self.refuse(&message, "org.freedesktop.DBus.Error.InvalidArgs"),
            },
            Some("CancelAuthentication") => {
                let cookie: Option<String> = message.get1();
                self.send(message.method_return());
                self.cancel(cookie.as_deref().unwrap_or(""));
            }
            _ => self.refuse(&message, "org.freedesktop.DBus.Error.UnknownMethod"),
        }
        Ok(())
    }

    fn send(&self, message: Message) {
        if self.bus.send(message).is_err() {
            eprintln!("polkit doesn't get our answer: no memory");
        }
    }

    fn refuse(&self, call: &Message, why: &str) {
        self.send(call.error(&why.into(), c"no"));
    }

    /// Whoever asked is gone, or doesn't need it any more.
    fn cancel(&mut self, cookie: &str) {
        let given_up = |asked: &Asked| asked.question.cookie == cookie;
        if let Some(at) = self.waiting.iter().position(given_up)
            && let Some(asked) = self.waiting.remove(at)
        {
            self.answer(&asked, End::Cancelled);
        }
        if self.open.as_ref().is_some_and(|open| given_up(&open.asked))
            && let Some(asked) = self.close()
        {
            self.answer(&asked, End::Cancelled);
        }
    }

    fn open(&mut self, mut asked: Asked) {
        asked.question.look = Look::load();
        match start(&asked.question) {
            Ok((window, socket)) => {
                self.open = Some(Open {
                    asked,
                    window,
                    socket,
                });
            }
            Err(err) => {
                eprintln!("can't open the window: {err:#}");
                self.answer(&asked, End::Lost);
            }
        }
    }

    /// The window said how it ended, or stopped.
    fn finish(&mut self) {
        let Some(open) = &mut self.open else {
            return;
        };
        let end = End::receive(&mut open.socket);
        // Whoever asked goes on at once, while the window fades out.
        if let Some(open) = &self.open {
            self.answer(&open.asked, end);
            self.bus.flush();
        }
        self.close();
    }

    /// Takes the window away. It goes by itself when nobody listens to it any more.
    fn close(&mut self) -> Option<Asked> {
        let Open {
            asked,
            mut window,
            socket,
        } = self.open.take()?;
        drop(socket);
        match window.wait() {
            Ok(status) if !status.success() => eprintln!("the window stopped: {status}"),
            Ok(_) => {}
            Err(err) => eprintln!("can't wait for the window: {err}"),
        }
        Some(asked)
    }

    fn answer(&self, asked: &Asked, end: End) {
        match end {
            End::Given => self.send(asked.call.method_return()),
            End::Cancelled => {
                self.refuse(&asked.call, "org.freedesktop.PolicyKit1.Error.Cancelled")
            }
            End::Lost => self.refuse(&asked.call, "org.freedesktop.PolicyKit1.Error.Failed"),
        }
    }
}

fn message(to: &str, path: &str, interface: &str, member: &str) -> anyhow::Result<Message> {
    Message::new_method_call(to, path, interface, member).map_err(anyhow::Error::msg)
}

/// Whether there is something to read, or the other end is gone.
fn ended(socket: &UnixStream) -> bool {
    let mut list = [libc::pollfd {
        fd: socket.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    }];
    // SAFETY: a list of one.
    unsafe { libc::poll(list.as_mut_ptr(), 1, 0) > 0 }
}

fn read(message: &Message) -> Option<Question> {
    let mut parts = message.iter_init();
    let action: &str = parts.read().ok()?;
    let text: &str = parts.read().ok()?;
    let _icon: &str = parts.read().ok()?;
    let details: HashMap<String, String> = parts.read().ok()?;
    let cookie = parts.read().ok()?;
    let people: Vec<(String, PropMap)> = parts.read().ok()?;
    Some(Question {
        words: words(action, text, &details),
        cookie,
        look: Look::default(),
        people: people
            .iter()
            .filter(|(kind, _)| kind == "unix-user")
            .filter_map(|(_, details)| details.get("uid")?.0.as_u64()?.try_into().ok())
            .collect(),
    })
}

/// What the window needs to know of where it runs. Not where the person's home is, for one: fonts
/// from there could make it show other words.
const PASSED_ON: [&str; 5] = [
    "WAYLAND_DISPLAY",
    "XDG_RUNTIME_DIR",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
];

fn start(question: &Question) -> anyhow::Result<(Child, UnixStream)> {
    let (mut here, there) = UnixStream::pair()?;
    let window = Command::new(window()?)
        .env_clear()
        .envs(
            PASSED_ON
                .iter()
                .filter_map(|n| Some((n, std::env::var_os(n)?))),
        )
        .stdin(Stdio::from(OwnedFd::from(there)))
        .stdout(Stdio::null())
        .spawn()?;
    question.send(&mut here)?;
    Ok((window, here))
}

/// It's installed next to this program.
fn window() -> io::Result<PathBuf> {
    Ok(std::env::current_exe()?.with_file_name("porcelain-password-window"))
}
