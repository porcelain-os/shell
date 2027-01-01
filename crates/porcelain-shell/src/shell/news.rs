//! Notifications, from the app that sends one to the click on it.

use std::path::PathBuf;
use std::time::SystemTime;

use porcelain_ui::apps::{self, Picture};
use porcelain_ui::niri;
use porcelain_ui::paint::Icon;

use crate::bar::menu::MenuKind;
use crate::bar::system::Battery;
use crate::notices::card::Part;
use crate::notices::cards::Click;
use crate::notices::{DEFAULT, Face, Gone, Incoming, own};
use crate::shell::Shell;

impl Shell {
    /// Takes in a notification and shows it. Returns its id.
    pub fn notify(&mut self, incoming: Incoming) -> u32 {
        let app = self
            .dock
            .find_app(incoming.desktop_entry.as_deref(), &incoming.app_name);
        let face = match app {
            Some(app) => Face::App(apps::picture(app.icon.as_deref())),
            None => face(incoming.icon.as_deref()),
        };
        let app = app.map(|app| app.id.clone());
        self.take_in(incoming, app, face)
    }

    fn take_in(&mut self, incoming: Incoming, app: Option<String>, face: Face) -> u32 {
        let (notice, gone) = self.notices.add(incoming, app, face, SystemTime::now());
        for old in gone {
            self.cards.close(&self.maker, old.id);
            self.say_closed(old.sender.as_deref(), old.id, Gone::Expired);
        }
        let id = notice.id;
        let menu = self.bar.open_kind();
        if menu == Some(MenuKind::Notifications) {
            self.notices.seen();
        }
        // A menu opens in the cards' place, and a window that fills the screen isn't disturbed.
        let full_screen = self.niri.full_screen();
        if notice.urgent || (menu.is_none() && !full_screen) {
            if let Some(oldest) = self.cards.show(&self.maker, notice, full_screen) {
                self.card_gone(oldest);
            }
        } else {
            self.card_gone(id);
        }
        self.update_bell();
        id
    }

    /// A card is gone: what isn't worth keeping is gone with it.
    fn card_gone(&mut self, id: u32) {
        if self.notices.get(id).is_some_and(|n| n.fleeting) {
            self.forget_notice(id, Gone::Expired);
        }
    }

    fn forget_notice(&mut self, id: u32, why: Gone) {
        self.cards.close(&self.maker, id);
        if let Some(notice) = self.notices.remove(id) {
            self.say_closed(notice.sender.as_deref(), id, why);
        }
        self.update_bell();
    }

    fn say_closed(&self, sender: Option<&str>, id: u32, why: Gone) {
        if let (Some(bus), Some(sender)) = (&self.bus, sender) {
            bus.closed(sender, id, why);
        }
    }

    fn update_bell(&mut self) {
        self.bar
            .set_notices(self.notices.listed(), self.notices.unseen());
    }

    /// The card was there for its time.
    pub fn notice_expired(&mut self, id: u32) {
        self.cards.close(&self.maker, id);
        self.card_gone(id);
    }

    /// The app that sent it takes it back.
    pub fn take_back_notice(&mut self, id: u32) {
        self.forget_notice(id, Gone::Closed);
    }

    pub fn notice_dismissed(&mut self, id: u32) {
        self.forget_notice(id, Gone::Dismissed);
    }

    pub fn clear_notices(&mut self) {
        for notice in self.notices.listed() {
            self.forget_notice(notice.id, Gone::Dismissed);
        }
    }

    pub fn card_clicked(&mut self, Click { id, part }: Click) {
        match part {
            Part::Close => self.notice_dismissed(id),
            Part::Card => self.notice_opened(id, DEFAULT),
            Part::Button(i) => {
                let button = self.notices.get(id).and_then(|n| n.buttons.get(i));
                if let Some((action, _)) = button.cloned() {
                    self.notice_opened(id, &action);
                }
            }
        }
    }

    /// Does what the notification offers, and brings its app to the front.
    pub fn notice_opened(&mut self, id: u32, action: &str) {
        let Some(notice) = self.notices.get(id).cloned() else {
            return;
        };
        if let (Some(bus), Some(sender)) = (&self.bus, &notice.sender)
            && (action != DEFAULT || notice.opens)
        {
            bus.invoked(sender, id, action);
        }
        let app = notice.app.as_deref().and_then(|app| self.dock.app(app));
        if action == DEFAULT
            && let Some(app) = app
        {
            let theirs = |w: &&niri::Window| w.app_id.as_deref().is_some_and(|id| app.owns(id));
            match self.niri.windows.iter().find(theirs) {
                Some(window) => niri::focus_window(window.id),
                // The app itself knows what to open.
                None if notice.opens || app.exec.is_empty() => {}
                None => niri::spawn_command(app.exec.clone()),
            }
        }
        if notice.resident {
            self.cards.close(&self.maker, id);
        } else {
            self.forget_notice(id, Gone::Dismissed);
        }
    }

    /// A menu of the top bar opened, where the cards are.
    pub fn menu_opened(&mut self) {
        for id in self.cards.make_way(&self.maker) {
            self.card_gone(id);
        }
        if self.bar.open_kind() == Some(MenuKind::Notifications) {
            self.notices.seen();
            self.update_bell();
        }
    }

    /// The battery is getting empty, or it's charging again.
    pub fn battery_changed(&mut self, battery: Option<Battery>) {
        let before = self.bar.model.battery;
        match own::battery(before, battery) {
            own::Change::Nothing => {}
            own::Change::Low(incoming) => {
                let incoming = Incoming {
                    replaces: self.battery_notice.unwrap_or_default(),
                    ..incoming
                };
                let id = self.take_in(incoming, None, Face::Sign(Icon::Battery));
                self.battery_notice = Some(id);
            }
            own::Change::Better => {
                if let Some(id) = self.battery_notice.take() {
                    self.forget_notice(id, Gone::Closed);
                }
            }
        }
    }
}

/// The picture of an app that isn't installed here: a file or an icon's name.
fn face(icon: Option<&str>) -> Face {
    let file = icon.and_then(|icon| match icon.strip_prefix("file://") {
        Some(path) => Some(PathBuf::from(unescaped(path))),
        None if icon.starts_with('/') => Some(PathBuf::from(icon)),
        None => apps::find_icon(icon),
    });
    match file.filter(|file| file.is_file()) {
        Some(file) => Face::App(Picture::Image(file)),
        None => Face::Sign(Icon::Bell),
    }
}

/// A file's address with its %20 and such turned back.
fn unescaped(path: &str) -> String {
    let mut bytes = Vec::with_capacity(path.len());
    let mut rest = path.as_bytes();
    while let [first, after @ ..] = rest {
        let escaped = after
            .first_chunk::<2>()
            .filter(|_| *first == b'%')
            .and_then(|hex| std::str::from_utf8(hex).ok())
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        bytes.push(escaped.unwrap_or(*first));
        rest = if escaped.is_some() {
            &after[2..]
        } else {
            after
        };
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_of_files() {
        assert_eq!(unescaped("/a%20b/%C4%8D.png"), "/a b/č.png");
        assert_eq!(unescaped("/100%"), "/100%");
        assert_eq!(unescaped("/%zz"), "/%zz");
    }

    #[test]
    fn an_unknown_picture_is_a_bell() {
        for icon in [
            None,
            Some("/nowhere.png"),
            Some("file:///nowhere"),
            Some("no-such-icon"),
        ] {
            assert_eq!(face(icon), Face::Sign(Icon::Bell));
        }
    }
}
