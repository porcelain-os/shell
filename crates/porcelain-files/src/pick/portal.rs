//! Hears from the system's portal that a program wants to open or save files, and starts a window
//! for it, which is a program of its own: if one breaks, the others go on. It is started for the
//! first question and ends some time after the last one.
//!
//! If our window doesn't come up at all, GTK's is asked the same, so that nobody is left without.

use std::collections::HashMap;
use std::ffi::CStr;
use std::io::{ErrorKind, Read as _, Write as _};
use std::os::fd::{AsFd as _, BorrowedFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Context as _;
use dbus::arg::{PropMap, RefArg, Variant};
use dbus::channel::{BusType, Channel};
use dbus::strings::{BusName, ErrorName};
use dbus::{Message, MessageType};
use porcelain_files_engine::check_name;
use rustix::event::{EventfdFlags, PollFd, PollFlags, eventfd, poll};
use rustix::time::Timespec;

use super::{Answer, Extra, Question, Raw, Rule, SHOWN, Type, What, uri};

const NAME: &str = "org.freedesktop.impl.portal.desktop.porcelain";
const OBJECT: &str = "/org/freedesktop/portal/desktop";
const CHOOSER: &str = "org.freedesktop.impl.portal.FileChooser";
const REQUEST: &str = "org.freedesktop.impl.portal.Request";
const GTK: &str = "org.freedesktop.impl.portal.desktop.gtk";
const UNKNOWN: &CStr = c"org.freedesktop.DBus.Error.UnknownMethod";

/// It stays this long after the last question. The next one is often close.
const REST: Duration = Duration::from_secs(30); // not a design value
/// A window that isn't on the screen by then never will be.
const LONGEST_START: Duration = Duration::from_secs(20); // not a design value
/// The bus itself answers at once.
const BUS: Duration = Duration::from_secs(5); // not a design value

// The answers that the portal knows.
const DONE: u32 = 0;
const CANCELLED: u32 = 1;
const BROKEN: u32 = 2;

/// How a window ended.
enum End {
    Answered(Option<Answer>),
    /// It was never on the screen.
    NeverShown,
    Broke,
}

/// A question that has no answer yet.
struct Waiting {
    asked: Message,
    question: Question,
    /// Stops our window. None while GTK is asked.
    stop: Option<OwnedFd>,
}

struct Portal {
    bus: Channel,
    /// By the names that the portal gives them.
    waiting: HashMap<String, Waiting>,
    /// Those that GTK was asked, by the number of the message.
    passed: HashMap<u32, String>,
    ended: Receiver<(String, End)>,
    end: Sender<(String, End)>,
    /// Wakes up when a window has ended.
    bell: OwnedFd,
}

pub fn run() -> anyhow::Result<()> {
    let mut bus = Channel::get_private(BusType::Session).context("no session bus")?;
    bus.set_watch_enabled(true);
    let (end, ended) = channel();
    let mut portal = Portal {
        bus,
        waiting: HashMap::new(),
        passed: HashMap::new(),
        ended,
        end,
        bell: eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK)?,
    };
    portal.take_name()?;
    portal.serve()
}

impl Portal {
    /// Asks the bus something about our name.
    fn ask_bus(&self, method: &str, flags: Option<u32>) -> anyhow::Result<u32> {
        let bus = "org.freedesktop.DBus";
        let ask = Message::new_method_call(bus, "/org/freedesktop/DBus", bus, method);
        let ask = ask.map_err(anyhow::Error::msg)?.append1(NAME);
        let ask = match flags {
            Some(flags) => ask.append1(flags),
            None => ask,
        };
        Ok(self.bus.send_with_reply_and_block(ask, BUS)?.read1()?)
    }

    fn take_name(&self) -> anyhow::Result<()> {
        // Not to wait in line for it.
        let got = self.ask_bus("RequestName", Some(4))?;
        anyhow::ensure!(matches!(got, 1 | 4), "another program is {NAME}");
        Ok(())
    }

    fn serve(&mut self) -> anyhow::Result<()> {
        let mut last = Instant::now();
        loop {
            self.hear()?;
            if !self.waiting.is_empty() {
                last = Instant::now();
            } else if last.elapsed() >= REST {
                self.ask_bus("ReleaseName", None)?;
                // What came until then still gets its answer.
                self.hear()?;
                if self.waiting.is_empty() {
                    return Ok(());
                }
                self.take_name()?;
            }
            self.bus.flush();
            let rest = REST.saturating_sub(last.elapsed());
            let rest = self.waiting.is_empty().then_some(rest);
            let rest = rest.map(|rest| Timespec::try_from(rest).expect("it isn't that long"));
            // SAFETY: the connection is there for as long as this program.
            let bus = unsafe { BorrowedFd::borrow_raw(self.bus.watch().fd) };
            let mut both = [
                PollFd::from_borrowed_fd(bus, PollFlags::IN),
                PollFd::from_borrowed_fd(self.bell.as_fd(), PollFlags::IN),
            ];
            match poll(&mut both, rest.as_ref()) {
                Ok(_) | Err(rustix::io::Errno::INTR) => {}
                Err(err) => return Err(err.into()),
            }
            let _ = rustix::io::read(&self.bell, &mut [0; 8]);
        }
    }

    /// Everything that is there by now.
    fn hear(&mut self) -> anyhow::Result<()> {
        self.bus
            .read_write(Some(Duration::ZERO))
            .map_err(|()| anyhow::anyhow!("the session has ended"))?;
        while let Some(message) = self.bus.pop_message() {
            self.told(message);
        }
        while let Ok((handle, end)) = self.ended.try_recv() {
            self.ended(&handle, end);
        }
        Ok(())
    }

    fn send(&self, message: Message) -> Option<u32> {
        let sent = self.bus.send(message);
        if sent.is_err() {
            log::warn!("the bus is full");
        }
        sent.ok()
    }

    fn told(&mut self, message: Message) {
        match message.msg_type() {
            MessageType::MethodCall => self.called(message),
            MessageType::MethodReturn | MessageType::Error => {
                let number = message.get_reply_serial();
                if let Some(handle) = number.and_then(|number| self.passed.remove(&number)) {
                    self.gtk_answered(&handle, &message);
                }
            }
            MessageType::Signal => {}
        }
    }

    fn called(&mut self, message: Message) {
        let (path, member) = (message.path(), message.member());
        let path = path.as_deref().unwrap_or_default().to_owned();
        let member = member.as_deref().unwrap_or_default().to_owned();
        let interface = message.interface();
        let interface = interface.as_deref().unwrap_or_default().to_owned();
        match (interface.as_str(), member.as_str()) {
            (CHOOSER, "OpenFile" | "SaveFile" | "SaveFiles") if path == OBJECT => {
                match read(&message, &member) {
                    Ok((handle, question)) => self.start(handle, message, question),
                    Err(err) => {
                        log::warn!("can't read what is asked: {err:#}");
                        self.reply(&message, BROKEN, PropMap::new());
                    }
                }
            }
            (REQUEST, "Close") => {
                let ours = self.waiting.get(&path);
                // Only who asked may take it back.
                if ours.is_some_and(|ours| ours.asked.sender() == message.sender()) {
                    self.close(&path);
                }
                self.send(message.method_return());
            }
            _ => {
                let name = ErrorName::from(UNKNOWN);
                self.send(message.error(&name, c"There is no such method here"));
            }
        }
    }

    fn start(&mut self, handle: String, asked: Message, question: Question) {
        let started = window(&question).and_then(|child| {
            // It ends when nobody reads from it anymore, and is told to with this.
            let stop = rustix::process::pidfd_open(
                rustix::process::Pid::from_child(&child),
                rustix::process::PidfdFlags::empty(),
            )?;
            Ok((child, stop))
        });
        let stop = match started {
            Ok((child, stop)) => {
                let (tell, name) = (self.end.clone(), handle.clone());
                let bell = self.bell.try_clone();
                thread::spawn(move || {
                    let _ = tell.send((name, wait_for(child)));
                    if let Ok(bell) = bell {
                        let _ = rustix::io::write(&bell, &1u64.to_ne_bytes());
                    }
                });
                Some(stop)
            }
            Err(err) => {
                log::warn!("our window doesn't start: {err:#}");
                let _ = self.end.send((handle.clone(), End::NeverShown));
                let _ = rustix::io::write(&self.bell, &1u64.to_ne_bytes());
                None
            }
        };
        self.waiting.insert(
            handle,
            Waiting {
                asked,
                question,
                stop,
            },
        );
    }

    fn ended(&mut self, handle: &str, end: End) {
        // Nothing waits for it anymore if it was closed.
        let Some(waiting) = self.waiting.get_mut(handle) else {
            return;
        };
        let answer = match end {
            End::NeverShown => {
                log::warn!("our window didn't come up; GTK's is asked");
                waiting.stop = None;
                let asked = waiting.asked.duplicate();
                let passed = asked.ok().and_then(|mut asked| {
                    asked.set_destination(Some(BusName::from(GTK)));
                    self.send(asked)
                });
                if let Some(number) = passed {
                    self.passed.insert(number, handle.to_owned());
                    return;
                }
                None
            }
            End::Broke => None,
            End::Answered(answer) => Some(answer),
        };
        let waiting = self.waiting.remove(handle).expect("it was there");
        match answer {
            None => self.reply(&waiting.asked, BROKEN, PropMap::new()),
            Some(None) => self.reply(&waiting.asked, CANCELLED, PropMap::new()),
            Some(Some(answer)) => {
                let results = results(&waiting.question, answer);
                self.reply(&waiting.asked, DONE, results);
            }
        }
    }

    fn gtk_answered(&mut self, handle: &str, answer: &Message) {
        let Some(waiting) = self.waiting.remove(handle) else {
            return;
        };
        match answer.read2::<u32, PropMap>() {
            Ok((code, results)) => self.reply(&waiting.asked, code, results),
            Err(err) => {
                log::warn!("GTK's window didn't open either: {err}");
                self.reply(&waiting.asked, BROKEN, PropMap::new());
            }
        }
    }

    /// The program thought better of it, or is gone.
    fn close(&mut self, handle: &str) {
        let Some(waiting) = self.waiting.remove(handle) else {
            return;
        };
        if let Some(stop) = &waiting.stop {
            let end = rustix::process::Signal::TERM;
            let _ = rustix::process::pidfd_send_signal(stop, end);
        } else {
            self.passed.retain(|_, passed| passed != handle);
            let close = Message::new_method_call(GTK, handle, REQUEST, "Close");
            close.ok().and_then(|close| self.send(close));
        }
        self.reply(&waiting.asked, BROKEN, PropMap::new());
    }

    fn reply(&self, asked: &Message, code: u32, results: PropMap) {
        self.send(asked.method_return().append2(code, results));
    }
}

/// Starts our window and tells it what is asked.
fn window(question: &Question) -> anyhow::Result<Child> {
    let mut start = Command::new(std::env::current_exe()?);
    start.arg("--pick");
    let mut child = start.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
    let mut to = child.stdin.take().context("no way to tell it")?;
    match to.write_all(&serde_json::to_vec(question)?) {
        // It has ended already, which is noticed next.
        Err(err) if err.kind() != ErrorKind::BrokenPipe => Err(err.into()),
        _ => Ok(child),
    }
}

/// Until the window is gone.
fn wait_for(mut child: Child) -> End {
    let mut out = child.stdout.take().expect("it was made with one");
    if !is_shown(&mut out) {
        let _ = child.kill();
        let _ = child.wait();
        return End::NeverShown;
    }
    let mut text = Vec::new();
    let read = out.read_to_end(&mut text);
    let well = child.wait().is_ok_and(|status| status.success());
    let answer = serde_json::from_slice(&text);
    match (read, answer) {
        (Ok(_), Ok(answer)) if well => End::Answered(answer),
        _ => End::Broke,
    }
}

fn is_shown(out: &mut ChildStdout) -> bool {
    let end = Instant::now() + LONGEST_START;
    loop {
        let rest = end.saturating_duration_since(Instant::now());
        let rest = Timespec::try_from(rest).expect("it isn't that long");
        let mut waits = [PollFd::new(out, PollFlags::IN)];
        match poll(&mut waits, Some(&rest)) {
            Err(rustix::io::Errno::INTR) => continue,
            Ok(1) => {}
            _ => return false,
        }
        let mut first = [0];
        return out.read_exact(&mut first).is_ok() && first == [SHOWN];
    }
}

// ---- From the portal's words to ours, and back

fn read(message: &Message, method: &str) -> anyhow::Result<(String, Question)> {
    let (handle, app, parent, title, options) =
        message.read5::<dbus::Path, String, String, String, PropMap>()?;
    let question = question(method, app, parent, title, &options);
    check(&question)?;
    Ok((handle.to_string(), question))
}

/// Only names: with a way in them, files would land outside the folder that the person picks.
fn check(question: &Question) -> anyhow::Result<()> {
    if let What::SaveAll { names } = &question.what {
        for name in names {
            check_name(name.0.as_os_str())?;
        }
    }
    Ok(())
}

pub fn question(
    method: &str,
    app: String,
    parent: String,
    title: String,
    options: &PropMap,
) -> Question {
    let get = |name: &str| options.get(name).map(|value| &*value.0);
    let is = |name: &str| get(name).and_then(RefArg::as_i64) == Some(1);
    let text = |name: &str| get(name).and_then(RefArg::as_str).map(str::to_owned);
    let path = |name: &str| get(name).and_then(path).filter(|path| path.is_absolute());
    let several = is("multiple");
    let file = path("current_file");
    let what = match method {
        "OpenFile" if is("directory") => What::Folders { several },
        "OpenFile" => What::Files { several },
        "SaveFile" => {
            let named = file.as_deref().and_then(Path::file_name);
            let named = named.map(|name| name.to_string_lossy().into_owned());
            What::Save {
                name: named.or(text("current_name")).unwrap_or_default(),
            }
        }
        _ => What::SaveAll {
            names: list(get("files")).filter_map(path_in).collect(),
        },
    };
    let folder = file.and_then(|file| file.parent().map(Path::to_path_buf));
    let mut types: Vec<Type> = list(get("filters")).filter_map(kind).collect();
    let now = get("current_filter").and_then(kind);
    // The program can want one without offering others.
    if let Some(now) = now.as_ref().filter(|_| types.is_empty()) {
        types.push(now.clone());
    }
    let now = now.and_then(|now| types.iter().position(|one| *one == now));
    Question {
        what,
        title,
        yes: text("accept_label")
            .map(|text| plain(&text))
            .unwrap_or_default(),
        app,
        parent,
        folder: folder.or(path("current_folder")).map(Raw),
        types,
        kind: now.unwrap_or(0),
        extras: list(get("choices")).filter_map(extra).collect(),
    }
}

fn list<'a>(all: Option<&'a (dyn RefArg + 'static)>) -> impl Iterator<Item = &'a dyn RefArg> {
    all.and_then(RefArg::as_iter).into_iter().flatten()
}

/// A path as the portal writes it: bytes, with a zero at the end.
fn path(value: &(dyn RefArg + 'static)) -> Option<PathBuf> {
    path_in(value).map(|raw| raw.0)
}

fn path_in(value: &dyn RefArg) -> Option<Raw> {
    let bytes = value.as_iter()?.map(|byte| byte.as_u64());
    let bytes = bytes.map(|byte| byte.and_then(|byte| u8::try_from(byte).ok()));
    let mut bytes: Vec<u8> = bytes.collect::<Option<_>>()?;
    let end = bytes.iter().position(|&byte| byte == 0);
    bytes.truncate(end.unwrap_or(bytes.len()));
    (!bytes.is_empty()).then(|| Raw::from(bytes))
}

/// (name, [(0, "*.png"), (1, "image/png")])
fn kind(value: &dyn RefArg) -> Option<Type> {
    let mut parts = value.as_iter()?;
    let name = parts.next()?.as_str()?.to_owned();
    let rules = parts.next()?.as_iter()?.filter_map(|rule| {
        let mut parts = rule.as_iter()?;
        let how = parts.next()?.as_u64()?;
        let what = parts.next()?.as_str()?.to_owned();
        match how {
            0 => Some(Rule::Name(what)),
            1 => Some(Rule::Kind(what)),
            _ => None,
        }
    });
    let rules = rules.collect();
    Some(Type { name, rules })
}

/// (id, name, [(id, name)], the one that is chosen)
fn extra(value: &dyn RefArg) -> Option<Extra> {
    let mut parts = value.as_iter()?;
    let id = parts.next()?.as_str()?.to_owned();
    let name = parts.next()?.as_str()?.to_owned();
    let choices = parts.next()?.as_iter()?.filter_map(|choice| {
        let mut parts = choice.as_iter()?;
        let id = parts.next()?.as_str()?.to_owned();
        Some((id, parts.next()?.as_str()?.to_owned()))
    });
    let choices: Vec<_> = choices.collect();
    let now = parts.next()?.as_str()?.to_owned();
    Some(Extra {
        id,
        name: plain(&name),
        choices,
        now,
    })
}

/// "_Open" has a line under the O in other toolkits.
fn plain(text: &str) -> String {
    text.replace("__", "\0").replace('_', "").replace('\0', "_")
}

pub fn results(question: &Question, answer: Answer) -> PropMap {
    let mut results = PropMap::new();
    let mut add = |name: &str, value: Box<dyn RefArg>| {
        results.insert(name.into(), Variant(value));
    };
    let uris: Vec<String> = answer.paths().into_iter().map(uri).collect();
    add("uris", Box::new(uris));
    if !question.extras.is_empty() {
        add("choices", Box::new(answer.extras));
    }
    if let Some(kind) = question.types.get(answer.kind) {
        let rules = kind.rules.iter().map(|rule| match rule {
            Rule::Name(name) => (0u32, name.clone()),
            Rule::Kind(kind) => (1, kind.clone()),
        });
        let rules: Vec<_> = rules.collect();
        add("current_filter", Box::new((kind.name.clone(), rules)));
    }
    if matches!(question.what, What::Files { .. }) {
        // For programs in a sandbox: they may write to what was chosen.
        add("writable", Box::new(true));
    }
    results
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(method: &str, options: Vec<(&str, Box<dyn RefArg>)>) -> Question {
        let options = options.into_iter();
        let options = options.map(|(name, value)| (name.to_owned(), Variant(value)));
        let nothing = String::new;
        question(method, nothing(), nothing(), nothing(), &options.collect())
    }

    fn bytes(path: &str) -> Box<dyn RefArg> {
        Box::new([path.as_bytes(), b"\0"].concat())
    }

    #[test]
    fn a_file_that_is_saved_again_keeps_its_place_and_name() {
        let question = asked(
            "SaveFile",
            vec![
                ("current_file", bytes("/home/anna/Letters/Bob.txt")),
                ("current_folder", bytes("/tmp")),
                ("current_name", Box::new("Other.txt".to_owned())),
            ],
        );
        let name = "Bob.txt".to_owned();
        assert_eq!(question.what, What::Save { name });
        assert_eq!(question.folder, Some(Raw("/home/anna/Letters".into())));
    }

    #[test]
    fn a_type_can_come_without_a_choice_of_types() {
        let rules = vec![(0u32, "*.png".to_owned()), (7, "what".to_owned())];
        let only: Box<dyn RefArg> = Box::new(("Pictures".to_owned(), rules));
        let question = asked("OpenFile", vec![("current_filter", only)]);
        let rules = vec![Rule::Name("*.png".into())];
        let name = "Pictures".to_owned();
        assert_eq!(question.types, [Type { name, rules }]);
        assert_eq!(question.what, What::Files { several: false });
    }

    #[test]
    fn what_makes_no_sense_is_left_out() {
        let question = asked(
            "OpenFile",
            vec![
                ("current_folder", bytes("not/from/the/root")),
                ("filters", Box::new("none".to_owned())),
                ("choices", Box::new(3u32)),
                ("multiple", Box::new("yes".to_owned())),
            ],
        );
        assert_eq!(question.folder, None);
        assert!(question.types.is_empty() && question.extras.is_empty());
        assert_eq!(question.what, What::Files { several: false });
    }

    #[test]
    fn files_only_land_in_the_folder_that_is_picked() {
        let several = |name: &str| {
            let names = vec![b"a.png\0".to_vec(), [name.as_bytes(), b"\0"].concat()];
            check(&asked("SaveFiles", vec![("files", Box::new(names))]))
        };
        assert!(several("b c.png").is_ok());
        for name in ["../b.png", "/tmp/b.png", "..", "b/c.png"] {
            assert!(several(name).is_err(), "{name}");
        }
    }

    #[test]
    fn lines_under_letters_are_gone() {
        assert_eq!(plain("_Open"), "Open");
        assert_eq!(plain("Save my__file"), "Save my_file");
    }
}
