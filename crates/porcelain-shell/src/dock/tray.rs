//! What apps that run on without a window offer: Mute, Disconnect and the like. They hand it in as a
//! `StatusNotifierItem` with a `com.canonical.dbusmenu` menu, made for a row of small icons at the
//! edge of the screen. Here it's in the dock, in the menu of the app itself.

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use calloop::LoopHandle;
use dbus::Message;
use dbus::arg::{ArgType, Iter, PropMap, RefArg, Variant, prop_cast};
use dbus::message::MessageType;
use porcelain_apps::{look, running};
use porcelain_ui::paint::Icon;

use crate::bus::{self, Bus};
use crate::shell::Shell;

const NAME: &str = "org.kde.StatusNotifierWatcher";
const PATH: &str = "/StatusNotifierWatcher";
const ITEM: &str = "org.kde.StatusNotifierItem";
const MENU: &str = "com.canonical.dbusmenu";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

/// More than any app needs. What is beyond isn't shown.
const MOST_ITEMS: usize = 32;
const MOST_ENTRIES: usize = 12;

const DESCRIPTION: &str = r#"<!DOCTYPE node PUBLIC "-//freedesktop//DTD D-BUS Object Introspection 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd">
<node><interface name="org.kde.StatusNotifierWatcher">
<method name="RegisterStatusNotifierItem"><arg type="s" direction="in"/></method>
<method name="RegisterStatusNotifierHost"><arg type="s" direction="in"/></method>
<property name="RegisteredStatusNotifierItems" type="as" access="read"/>
<property name="IsStatusNotifierHostRegistered" type="b" access="read"/>
<property name="ProtocolVersion" type="i" access="read"/>
<signal name="StatusNotifierItemRegistered"><arg type="s"/></signal>
<signal name="StatusNotifierItemUnregistered"><arg type="s"/></signal>
<signal name="StatusNotifierHostRegistered"/>
</interface></node>"#;

/// Something an app offers. `None` in a list of them is a line between two groups.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub label: String,
    pub icon: Option<Icon>,
    pub check: bool,
    pub off: bool,
    /// Its number in the app's menu.
    number: i32,
}

pub type Entries = Vec<Option<Entry>>;

/// Where a click on an entry goes.
#[derive(Debug, Clone, PartialEq)]
pub struct Click {
    owner: String,
    menu: String,
    number: i32,
}

/// An app's own things, in one of its menus.
#[derive(Debug)]
struct Item {
    /// The app's connection, and where on it the item is.
    owner: String,
    path: String,
    /// Which app: see `App::installed`. None until that is known.
    app: Option<String>,
    menu: Option<String>,
    entries: Entries,
    /// Its entries are being read, and have changed again since.
    reading: bool,
    changed: bool,
}

/// What an answer will be about.
enum Ask {
    Program { owner: String, path: String },
    Menu { owner: String, path: String },
    Entries { owner: String, menu: String },
}

#[derive(Default)]
pub struct Tray {
    bus: Option<Bus>,
    items: Vec<Item>,
    asks: HashMap<u32, Ask>,
}

impl Tray {
    pub fn listen(&mut self, handle: &LoopHandle<'static, Shell>) -> anyhow::Result<()> {
        self.bus = Some(Bus::listen(handle, NAME, |shell, bus, message| {
            shell.dock.tray.hear(bus, &message);
        })?);
        Ok(())
    }

    /// What this app offers right now.
    pub fn of(&self, app: &str) -> Vec<Option<(Entry, Click)>> {
        let mut all: Vec<Option<(Entry, Click)>> = Vec::new();
        for item in &self.items {
            let Some(menu) = item
                .menu
                .as_ref()
                .filter(|_| item.app.as_deref() == Some(app))
            else {
                continue;
            };
            if !all.is_empty() && !item.entries.is_empty() {
                all.push(None);
            }
            all.extend(item.entries.iter().map(|entry| {
                let entry = entry.as_ref()?;
                let click = Click {
                    owner: item.owner.clone(),
                    menu: menu.clone(),
                    number: entry.number,
                };
                Some((entry.clone(), click))
            }));
        }
        all
    }

    /// Tells an app that its menu is looked at. Some only then put it in order, for the next time.
    pub fn shown(&self, app: &str) {
        let Some(bus) = &self.bus else { return };
        let its = self
            .items
            .iter()
            .filter(|item| item.app.as_deref() == Some(app));
        for (item, menu) in its.filter_map(|item| Some((item, item.menu.as_ref()?))) {
            if let Some(call) = call(&item.owner, menu, MENU, "AboutToShow") {
                bus.send(call.append1(0i32));
            }
        }
    }

    pub fn click(&self, click: &Click) {
        let Some(bus) = &self.bus else { return };
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let now = now.map_or(0, |since| since.as_secs() as u32);
        if let Some(call) = call(&click.owner, &click.menu, MENU, "Event") {
            bus.send(
                call.append2(click.number, "clicked")
                    .append2(Variant(0i32), now),
            );
        }
    }

    fn ask(&mut self, bus: &Bus, question: Option<Message>, about: Ask) {
        if let Some(number) = question.and_then(|question| bus.send(question)) {
            self.asks.insert(number, about);
        }
    }

    fn hear(&mut self, bus: &Bus, message: &Message) {
        match message.msg_type() {
            MessageType::MethodCall => self.asked(bus, message),
            MessageType::MethodReturn => {
                let about = message.get_reply_serial();
                if let Some(about) = about.and_then(|number| self.asks.remove(&number)) {
                    self.learn(bus, message, about);
                }
            }
            MessageType::Error => {
                let about = message.get_reply_serial();
                match about.and_then(|number| self.asks.remove(&number)) {
                    // Without a menu it's only a picture, which has no place here.
                    Some(Ask::Menu { owner, .. } | Ask::Program { owner, .. }) => {
                        log::debug!("an item of {owner} that offers nothing");
                    }
                    Some(Ask::Entries { owner, menu }) => {
                        if let Some(item) = self.with_menu(&owner, &menu) {
                            item.reading = false;
                        }
                    }
                    None => {}
                }
            }
            MessageType::Signal => self.told(bus, message),
        }
    }

    fn asked(&mut self, bus: &Bus, message: &Message) {
        let member = message.member();
        let answer = match (message.interface().as_deref(), member.as_deref()) {
            (Some(NAME) | None, Some("RegisterStatusNotifierItem")) => {
                let answer = message.method_return();
                let owner = message.sender().map(|sender| sender.to_string());
                if let (Some(owner), Some(said)) = (owner, message.get1::<&str>()) {
                    self.add(bus, owner, said);
                }
                answer
            }
            (Some(NAME) | None, Some("RegisterStatusNotifierHost")) => message.method_return(),
            (Some(PROPERTIES), Some("Get")) => {
                let (_, name): (Option<&str>, Option<&str>) = message.get2();
                match name {
                    Some("RegisteredStatusNotifierItems") => {
                        message.return_with_args((Variant(self.names()),))
                    }
                    Some("IsStatusNotifierHostRegistered") => {
                        message.return_with_args((Variant(true),))
                    }
                    Some("ProtocolVersion") => message.return_with_args((Variant(0i32),)),
                    _ => message.error(
                        &"org.freedesktop.DBus.Error.UnknownProperty".into(),
                        c"there is no such thing",
                    ),
                }
            }
            (Some(PROPERTIES), Some("GetAll")) => {
                let mut all = PropMap::new();
                let mut set = |name: &str, value: Box<dyn RefArg>| {
                    all.insert(name.to_owned(), Variant(value));
                };
                set("RegisteredStatusNotifierItems", Box::new(self.names()));
                set("IsStatusNotifierHostRegistered", Box::new(true));
                set("ProtocolVersion", Box::new(0i32));
                message.return_with_args((all,))
            }
            (Some("org.freedesktop.DBus.Introspectable"), Some("Introspect")) => {
                message.return_with_args((DESCRIPTION,))
            }
            _ => match dbus::channel::default_reply(message) {
                Some(answer) => answer,
                None => return,
            },
        };
        bus.answer(message, answer);
    }

    fn names(&self) -> Vec<String> {
        let names = self
            .items
            .iter()
            .map(|item| format!("{}{}", item.owner, item.path));
        names.collect()
    }

    /// It says either where on its own connection the item is, or that connection's name.
    fn add(&mut self, bus: &Bus, owner: String, said: &str) {
        let path = if said.starts_with('/') {
            said
        } else {
            "/StatusNotifierItem"
        };
        let is_known = |item: &Item| item.owner == owner && item.path == path;
        if self.items.iter().any(is_known) || self.items.len() >= MOST_ITEMS {
            return;
        }
        if !self.items.iter().any(|item| item.owner == owner) {
            self.follow(bus, &owner, "AddMatch");
        }
        self.items.push(Item {
            owner: owner.clone(),
            path: path.to_owned(),
            app: None,
            menu: None,
            entries: Vec::new(),
            reading: false,
            changed: false,
        });
        self.announce(bus, "StatusNotifierItemRegistered", &owner, path);
        let question = bus::ask_bus("GetConnectionUnixProcessID").append1(&owner);
        let path = path.to_owned();
        self.ask(bus, Some(question), Ask::Program { owner, path });
    }

    /// Hears when this connection's menus change, and when it ends. Or no more.
    fn follow(&self, bus: &Bus, owner: &str, how: &str) {
        for rule in [
            format!("type='signal',sender='{owner}',interface='{MENU}'"),
            format!(
                "type='signal',sender='org.freedesktop.DBus',member='NameOwnerChanged',arg0='{owner}'"
            ),
        ] {
            let mut question = bus::ask_bus(how).append1(rule);
            question.set_no_reply(true);
            bus.send(question);
        }
    }

    fn announce(&self, bus: &Bus, signal: &str, owner: &str, path: &str) {
        if let Ok(signal) = Message::new_signal(PATH, NAME, signal) {
            bus.send(signal.append1(format!("{owner}{path}")));
        }
    }

    fn told(&mut self, bus: &Bus, message: &Message) {
        let sender = message.sender().map(|sender| sender.to_string());
        match message.member().as_deref() {
            Some("NameOwnerChanged") if sender.as_deref() == Some("org.freedesktop.DBus") => {
                let (Some(name), _, Some("")): (Option<&str>, Option<&str>, Option<&str>) =
                    message.get3()
                else {
                    return;
                };
                let (gone, stay) = std::mem::take(&mut self.items)
                    .into_iter()
                    .partition(|item| item.owner == name);
                self.items = stay;
                let gone: Vec<Item> = gone;
                if !gone.is_empty() {
                    self.follow(bus, name, "RemoveMatch");
                }
                for item in gone {
                    let signal = "StatusNotifierItemUnregistered";
                    self.announce(bus, signal, &item.owner, &item.path);
                }
            }
            Some("LayoutUpdated" | "ItemsPropertiesUpdated") => {
                let menu = message.path().map(|path| path.to_string());
                if let (Some(owner), Some(menu)) = (sender, menu) {
                    self.read(bus, &owner, &menu);
                }
            }
            _ => {}
        }
    }

    fn with_menu(&mut self, owner: &str, menu: &str) -> Option<&mut Item> {
        let mut items = self.items.iter_mut();
        items.find(|item| item.owner == owner && item.menu.as_deref() == Some(menu))
    }

    /// Reads an app's entries. While that goes on, more changes only mean once more afterwards.
    fn read(&mut self, bus: &Bus, owner: &str, menu: &str) {
        let Some(item) = self.with_menu(owner, menu) else {
            return;
        };
        if item.reading {
            item.changed = true;
            return;
        }
        (item.reading, item.changed) = (true, false);
        // What is in the menu itself, and nothing of the ones inside.
        let question = call(owner, menu, MENU, "GetLayout");
        let question = question.map(|call| call.append3(0i32, 1i32, Vec::<&str>::new()));
        let (owner, menu) = (owner.to_owned(), menu.to_owned());
        self.ask(bus, question, Ask::Entries { owner, menu });
    }

    fn learn(&mut self, bus: &Bus, answer: &Message, about: Ask) {
        match about {
            Ask::Program { owner, path } => {
                // Only apps that people installed have a place in the dock without a window.
                let app = answer.get1::<u32>().and_then(running::of);
                let Some(app) = app.map(|app| app.to_string()) else {
                    return;
                };
                let is_it = |item: &&mut Item| item.owner == owner && item.path == path;
                let Some(item) = self.items.iter_mut().find(is_it) else {
                    return;
                };
                item.app = Some(app);
                let question = call(&owner, &path, PROPERTIES, "Get");
                let question = question.map(|call| call.append2(ITEM, "Menu"));
                self.ask(bus, question, Ask::Menu { owner, path });
            }
            Ask::Menu { owner, path } => {
                let menu = answer.get1::<Variant<dbus::Path>>();
                let menu = menu.map(|menu| menu.0.to_string());
                let Some(menu) = menu.filter(|menu| menu != "/NO_DBUSMENU") else {
                    return;
                };
                let is_it = |item: &&mut Item| item.owner == owner && item.path == path;
                if let Some(item) = self.items.iter_mut().find(is_it) {
                    item.menu = Some(menu.clone());
                    self.read(bus, &owner, &menu);
                }
            }
            Ask::Entries { owner, menu } => {
                let Some(item) = self.with_menu(&owner, &menu) else {
                    return;
                };
                item.reading = false;
                let app = item.app.as_deref().unwrap_or_default();
                if let Some(entries) = entries(answer, app) {
                    item.entries = entries;
                }
                if item.changed {
                    self.read(bus, &owner, &menu);
                }
            }
        }
    }
}

fn call(owner: &str, path: &str, interface: &str, method: &str) -> Option<Message> {
    Message::new_method_call(owner, path, interface, method).ok()
}

/// The entries in an answer to GetLayout: `(u(ia{sv}av))`.
fn entries(answer: &Message, app: &str) -> Option<Entries> {
    let mut words = answer.iter_init();
    words.next();
    let mut root = words.recurse(ArgType::Struct)?;
    root.next();
    root.next();
    let mut children = root.recurse(ArgType::Array)?;
    let mut all = Vec::new();
    while let Some(mut child) = children.recurse(ArgType::Variant) {
        all.push(entry(&mut child, app));
        children.next();
    }
    Some(tidy(all))
}

/// What one of the app's entries is here.
enum Read {
    Entry(Entry),
    Line,
    Nothing,
}

fn entry(child: &mut Iter, app: &str) -> Read {
    let Some(mut child) = child.recurse(ArgType::Struct) else {
        return Read::Nothing;
    };
    let (Ok(number), Ok(about)) = (child.read::<i32>(), child.read::<PropMap>()) else {
        return Read::Nothing;
    };
    let word = |name: &str| prop_cast::<String>(&about, name).map_or("", String::as_str);
    let yes = |name: &str| prop_cast::<bool>(&about, name).copied().unwrap_or(true);
    if !yes("visible") {
        return Read::Nothing;
    }
    if word("type") == "separator" {
        return Read::Line;
    }
    let label = plain(word("label"));
    // A menu in the menu is too much for the dock. Open and Quit are there already.
    // And the app's name as a headline: the menu is over its icon.
    let headline = !yes("enabled") && names(&label, app);
    let is_there = quits(&label) || opens(&label, app) || headline;
    if label.is_empty() || word("children-display") == "submenu" || is_there {
        return Read::Nothing;
    }
    let is_on = prop_cast::<i32>(&about, "toggle-state") == Some(&1);
    Read::Entry(Entry {
        icon: icon(&label),
        check: is_on && !word("toggle-type").is_empty(),
        off: !yes("enabled"),
        label,
        number,
    })
}

/// "_Mute" as "Mute": the line says which letter chooses it, and two are a real one.
fn plain(label: &str) -> String {
    let mut plain = String::new();
    let mut letters = label.chars();
    while let Some(letter) = letters.next() {
        match letter {
            '_' => plain.extend(letters.next()),
            _ => plain.push(letter),
        }
    }
    look::tidy(plain.trim())
}

fn quits(label: &str) -> bool {
    let first = label.split_whitespace().next().unwrap_or_default();
    matches!(first.to_lowercase().as_str(), "quit" | "exit")
}

/// "Open", "Show window" or "Open Signal", but not "Open settings".
fn opens(label: &str, app: &str) -> bool {
    let (first, rest) = label.split_once(' ').unwrap_or((label, ""));
    matches!(bare(first).as_str(), "open" | "show" | "restore")
        && (bare(rest) == "window" || names(rest, app))
}

/// Whether these words say nothing but the app's name: "Proton VPN" for fedora/proton-vpn-gtk-app.
fn names(words: &str, app: &str) -> bool {
    let package = app.split_once('/').map_or(app, |(_, package)| package);
    bare(package).contains(&bare(words))
}

fn bare(text: &str) -> String {
    let letters = text.chars().filter(|letter| letter.is_alphanumeric());
    letters.flat_map(char::to_lowercase).collect()
}

/// The few that have a picture that everybody knows.
fn icon(label: &str) -> Option<Icon> {
    match label.to_lowercase().as_str() {
        "mute" | "unmute" => Some(Icon::MicOff),
        "deafen" | "undeafen" => Some(Icon::Headphones),
        _ => None,
    }
}

/// Without lines at the ends or next to each other, and not too many.
fn tidy(all: Vec<Read>) -> Entries {
    let mut entries = Entries::new();
    let mut line = false;
    let mut count = 0;
    for read in all {
        match read {
            Read::Nothing => {}
            Read::Line => line = count > 0,
            Read::Entry(_) if count == MOST_ENTRIES => break,
            Read::Entry(entry) => {
                if std::mem::take(&mut line) {
                    entries.push(None);
                }
                entries.push(Some(entry));
                count += 1;
            }
        }
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    type Child = Variant<(i32, PropMap, Vec<Variant<i32>>)>;

    fn child(number: i32, about: &[(&str, Box<dyn RefArg>)]) -> Child {
        let about = about
            .iter()
            .map(|(name, value)| (name.to_string(), Variant(value.box_clone())));
        Variant((number, about.collect(), Vec::new()))
    }

    fn word(text: &str) -> Box<dyn RefArg> {
        Box::new(text.to_owned())
    }

    fn layout(children: Vec<Child>) -> Message {
        let message = Message::new_signal("/x", "x.y", "Layout").unwrap();
        message.append2(4u32, (0i32, PropMap::new(), children))
    }

    #[test]
    fn what_discord_offers() {
        let line = || child(9, &[("type", word("separator"))]);
        let answer = layout(vec![
            child(
                1,
                &[("label", word("Discord")), ("enabled", Box::new(false))],
            ),
            line(),
            child(
                2,
                &[
                    ("label", word("_Mute")),
                    ("toggle-type", word("checkmark")),
                    ("toggle-state", Box::new(1i32)),
                ],
            ),
            child(
                3,
                &[
                    ("label", word("Deafen")),
                    ("toggle-type", word("checkmark")),
                    ("toggle-state", Box::new(0i32)),
                ],
            ),
            line(),
            line(),
            child(8, &[("label", word("Open Discord"))]),
            child(4, &[("label", word("Check for Updates..."))]),
            child(
                5,
                &[("label", word("Secret")), ("visible", Box::new(false))],
            ),
            child(
                6,
                &[
                    ("label", word("More")),
                    ("children-display", word("submenu")),
                ],
            ),
            child(
                10,
                &[("label", word("In a call")), ("enabled", Box::new(false))],
            ),
            line(),
            child(7, &[("label", word("Quit Discord"))]),
        ]);
        let entries = entries(&answer, "debian/discord").unwrap();
        let said: Vec<_> = entries
            .iter()
            .map(|entry| match entry {
                Some(entry) => (entry.label.as_str(), entry.number, entry.check),
                None => ("-", 0, false),
            })
            .collect();
        assert_eq!(
            said,
            [
                ("Mute", 2, true),
                ("Deafen", 3, false),
                ("-", 0, false),
                ("Check for Updates...", 4, false),
                ("In a call", 10, false)
            ]
        );
        assert_eq!(entries[0].as_ref().unwrap().icon, Some(Icon::MicOff));
        assert_eq!(entries[3].as_ref().unwrap().icon, None);
    }

    #[test]
    fn a_broken_menu_is_none() {
        let message = Message::new_signal("/x", "x.y", "Layout").unwrap();
        assert!(entries(&message.append1("no"), "").is_none());
        let many = (1..40).map(|n| child(n, &[("label", word("More"))]));
        let entries = entries(&layout(many.collect()), "").unwrap();
        assert_eq!(entries.len(), MOST_ENTRIES);
    }

    #[test]
    fn what_only_opens_it() {
        for label in ["Open", "Show window", "Show Proton VPN"] {
            assert!(opens(label, "fedora/proton-vpn-gtk-app"), "{label}");
        }
        for label in ["Open settings", "Show/Hide", "Opening hours", "Mute"] {
            assert!(!opens(label, "debian/discord"), "{label}");
        }
    }

    #[test]
    fn letters_to_choose_with_go() {
        assert_eq!(plain("Save _as"), "Save as");
        assert_eq!(plain("snake__case_"), "snake_case");
    }
}
