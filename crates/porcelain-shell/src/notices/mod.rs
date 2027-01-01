//! Notifications: a card at the top right for a moment, then a row in the list behind the bell.
//!
//! Apps send them over D-Bus (`bus`), and the shell has a few of its own. `Notices` keeps them,
//! `Cards` shows the new ones. Nothing runs while there are none.

pub mod bus;
pub mod card;
pub mod cards;
pub mod own;

use std::rc::Rc;
use std::time::SystemTime;

pub use cards::Cards;
use porcelain_ui::apps::Picture;
use porcelain_ui::paint::Icon;
use porcelain_ui::theme::token;

/// What an app asks to show.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Incoming {
    /// The app's connection, which hears about clicks. `None` for the shell's own.
    pub sender: Option<String>,
    /// Takes the place of this one, if it's the same app's.
    pub replaces: u32,
    /// The app as it calls itself, and its desktop entry if it says so.
    pub app_name: String,
    pub desktop_entry: Option<String>,
    /// A picture: a file, or an icon's name.
    pub icon: Option<String>,
    pub title: String,
    pub text: String,
    /// What can be done with it: an id for the app, and the words on the button. The one called
    /// "default" is a click on the notification itself.
    pub actions: Vec<(String, String)>,
    pub urgent: bool,
    /// It isn't worth keeping in the list.
    pub fleeting: bool,
    /// It stays until somebody does something about it.
    pub stays: bool,
    /// It's still there after one of its actions.
    pub resident: bool,
}

/// What a notification shows next to its words.
#[derive(Debug, Clone, PartialEq)]
pub enum Face {
    /// An app's icon, on its tile.
    App(Picture),
    /// The system's own.
    Sign(Icon),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    pub id: u32,
    pub sender: Option<String>,
    pub app_name: String,
    /// The app it's from, if it's installed: its desktop entry's id.
    pub app: Option<String>,
    pub face: Face,
    pub title: String,
    pub text: String,
    /// The app wants to hear about a click on it.
    pub opens: bool,
    /// The buttons: ids and words.
    pub buttons: Vec<(String, String)>,
    pub urgent: bool,
    pub fleeting: bool,
    pub stays: bool,
    pub resident: bool,
    pub at: SystemTime,
}

impl Notice {
    /// Whether a click on it does something.
    pub fn can_open(&self) -> bool {
        self.opens || self.app.is_some()
    }
}

/// The action of a click on the notification itself.
pub const DEFAULT: &str = "default";

/// Why a notification is gone, in the words of the standard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gone {
    Expired = 1,
    Dismissed = 2,
    /// The app took it back.
    Closed = 3,
}

/// A card has room for two buttons next to each other.
const MOST_BUTTONS: usize = 2; // not a design value

/// The notifications there are, the newest first.
#[derive(Debug, Default)]
pub struct Notices {
    list: Vec<Rc<Notice>>,
    last_id: u32,
    unseen: bool,
}

impl Notices {
    /// Takes a new one in. Also returns those that had to go for it.
    pub fn add(
        &mut self,
        incoming: Incoming,
        app: Option<String>,
        face: Face,
        at: SystemTime,
    ) -> (Rc<Notice>, Vec<Rc<Notice>>) {
        let replaced = self.list.iter().position(|n| {
            n.id == incoming.replaces
                && (n.sender == incoming.sender || n.app_name == incoming.app_name)
        });
        let id = match replaced {
            Some(at) => self.list.remove(at).id,
            None => self.new_id(),
        };
        let words = |text: &str| lines(text);
        let (mut title, mut text) = (words(&incoming.title), words(&incoming.text));
        if title.is_empty() {
            title = std::mem::take(&mut text);
        }
        if title.is_empty() {
            title = words(&incoming.app_name);
        }
        let opens = incoming.actions.iter().any(|(id, _)| id == DEFAULT);
        let buttons = incoming
            .actions
            .into_iter()
            .filter(|(id, words)| id != DEFAULT && !words.trim().is_empty())
            .take(MOST_BUTTONS)
            .collect();
        let notice = Rc::new(Notice {
            id,
            sender: incoming.sender,
            app_name: incoming.app_name,
            app,
            face,
            // The title is one line.
            title: title.replace(LINE, " "),
            text,
            opens,
            buttons,
            urgent: incoming.urgent,
            fleeting: incoming.fleeting,
            stays: incoming.stays || incoming.urgent,
            resident: incoming.resident,
            at,
        });
        self.list.insert(0, notice.clone());
        self.unseen |= !notice.fleeting;
        // Those that don't stay in the list don't count.
        let mut kept = 0;
        let mut gone = Vec::new();
        self.list.retain(|n| {
            kept += usize::from(!n.fleeting);
            let keep = n.fleeting || kept <= token::notice::LIST_MOST;
            if !keep {
                gone.push(n.clone());
            }
            keep
        });
        (notice, gone)
    }

    /// Ids are never 0, and never of one that's still there.
    fn new_id(&mut self) -> u32 {
        loop {
            self.last_id = self.last_id.wrapping_add(1).max(1);
            if self.list.iter().all(|n| n.id != self.last_id) {
                return self.last_id;
            }
        }
    }

    pub fn get(&self, id: u32) -> Option<&Rc<Notice>> {
        self.list.iter().find(|n| n.id == id)
    }

    pub fn remove(&mut self, id: u32) -> Option<Rc<Notice>> {
        let at = self.list.iter().position(|n| n.id == id)?;
        let notice = self.list.remove(at);
        self.unseen &= self.list.iter().any(|n| !n.fleeting);
        Some(notice)
    }

    /// Those in the list behind the bell.
    pub fn listed(&self) -> Vec<Rc<Notice>> {
        self.list.iter().filter(|n| !n.fleeting).cloned().collect()
    }

    /// Whether the list has something that nobody looked at yet.
    pub fn unseen(&self) -> bool {
        self.unseen
    }

    pub fn seen(&mut self) {
        self.unseen = false;
    }
}

/// A line's end inside a text that is laid out as one piece.
const LINE: char = '\u{2028}';

/// No app fills the screen's memory with one text; only the first lines show anyway.
const LONGEST: usize = 1000; // not a design value

/// A text as it's shown: without empty lines and control characters, and not endless.
fn lines(text: &str) -> String {
    let text: String = text.chars().take(LONGEST).collect();
    let lines = text.split(['\n', '\r', LINE, '\u{2029}']).map(|line| {
        let line: String = line
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        line.trim().to_owned()
    });
    let lines: Vec<String> = lines.filter(|line| !line.is_empty()).collect();
    lines.join(&LINE.to_string())
}

/// How long ago it came, for the list: "now", "5 min", "3 h", "2 d".
pub fn age(at: SystemTime, now: SystemTime) -> String {
    let minutes = now.duration_since(at).unwrap_or_default().as_secs() / 60;
    match minutes {
        0 => "now".into(),
        1..60 => format!("{minutes} min"),
        60..1440 => format!("{} h", minutes / 60),
        _ => format!("{} d", minutes / 1440),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn from(sender: &str, title: &str) -> Incoming {
        Incoming {
            sender: Some(sender.into()),
            app_name: sender.into(),
            title: title.into(),
            ..Default::default()
        }
    }

    fn add(notices: &mut Notices, incoming: Incoming) -> (Rc<Notice>, Vec<Rc<Notice>>) {
        notices.add(
            incoming,
            None,
            Face::Sign(Icon::Bell),
            SystemTime::UNIX_EPOCH,
        )
    }

    #[test]
    fn the_newest_is_first_and_old_ones_go() {
        let mut notices = Notices::default();
        for i in 0..token::notice::LIST_MOST {
            let (notice, gone) = add(&mut notices, from(":1.1", &format!("{i}")));
            assert_eq!(notice.id, i as u32 + 1);
            assert!(gone.is_empty());
        }
        let fleeting = Incoming {
            fleeting: true,
            ..from(":1.1", "volume")
        };
        assert!(add(&mut notices, fleeting).1.is_empty());
        let (_, gone) = add(&mut notices, from(":1.1", "new"));
        assert_eq!(gone[0].title, "0");
        let listed = notices.listed();
        assert_eq!(listed.len(), token::notice::LIST_MOST);
        assert_eq!(listed[0].title, "new");
        assert!(listed.iter().all(|n| n.title != "volume"));
    }

    #[test]
    fn only_the_same_app_replaces_its_own() {
        let mut notices = Notices::default();
        let id = add(&mut notices, from(":1.1", "a")).0.id;
        let again = |sender| Incoming {
            replaces: id,
            ..from(sender, "b")
        };
        assert_ne!(add(&mut notices, again(":1.2")).0.id, id);
        assert_eq!(add(&mut notices, again(":1.1")).0.id, id);
        assert_eq!(notices.listed().len(), 2);
        assert_eq!(notices.get(id).unwrap().title, "b");
    }

    #[test]
    fn the_bell_knows_what_nobody_saw() {
        let mut notices = Notices::default();
        let fleeting = Incoming {
            fleeting: true,
            ..from(":1.1", "a")
        };
        add(&mut notices, fleeting);
        assert!(!notices.unseen());
        let id = add(&mut notices, from(":1.1", "b")).0.id;
        assert!(notices.unseen());
        notices.remove(id);
        assert!(!notices.unseen());
        add(&mut notices, from(":1.1", "c"));
        notices.seen();
        assert!(!notices.unseen());
    }

    #[test]
    fn words() {
        assert_eq!(lines("  a\tb \r\n\n c\u{7}\n"), "a b\u{2028}c");
        assert_eq!(lines(&"x".repeat(5000)).len(), LONGEST);
        let mut notices = Notices::default();
        let notice = add(&mut notices, from(":1.1", "two\nlines")).0;
        assert_eq!(notice.title, "two lines");
        // Without a title, the text is it.
        let only_text = Incoming {
            text: "hello".into(),
            ..from(":1.1", "")
        };
        let notice = add(&mut notices, only_text).0;
        assert_eq!((notice.title.as_str(), notice.text.as_str()), ("hello", ""));
    }

    #[test]
    fn actions() {
        let mut notices = Notices::default();
        let actions = [
            ("default", "Open"),
            ("a", "Reply"),
            ("empty", " "),
            ("b", "Mute"),
            ("c", "More"),
        ];
        let incoming = Incoming {
            actions: actions.map(|(a, b)| (a.into(), b.into())).into(),
            ..from(":1.1", "a")
        };
        let notice = add(&mut notices, incoming).0;
        assert!(notice.opens && notice.can_open());
        let ids: Vec<&str> = notice.buttons.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(ids, ["a", "b"]);
    }

    #[test]
    fn ages() {
        let at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        let after = |minutes: u64| age(at, at + Duration::from_secs(minutes * 60));
        assert_eq!(after(0), "now");
        assert_eq!(after(59), "59 min");
        assert_eq!(after(60), "1 h");
        assert_eq!(after(60 * 49), "2 d");
        // The clock was set back.
        assert_eq!(age(at, SystemTime::UNIX_EPOCH), "now");
    }
}
