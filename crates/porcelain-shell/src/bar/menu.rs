//! The menus that open from the bar's status icons: network, sound, battery and notifications.
//!
//! The look follows the mockup the user approved: glass with 12 px corners, 36 px rows on the
//! 6 px grid, Red Hat Display, 1 px Feather icons, and hover as a soft glow (no highlight
//! shapes). The volume is a thin slider with a glass knob, the same as in the control center.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

use crate::bar::popup::PopupView;
use crate::bar::slider::{self, Slider};
use crate::bar::sound::Sound;
use crate::bar::system::{Battery, NetworkDetails};
use crate::bar::view::{Model, sound_icon};
use crate::dock::tile::{self, Fits};
use crate::notices::{self, Face, Notice, card};
use porcelain_ui::canvas::{Canvas, Hit, Hover, Piece, Placed, Size};
use porcelain_ui::motion::{GLIDE, LINEAR, REDUCED_MS, SETTLE, Tween};
use porcelain_ui::paint::{self, Icon, TextStyle, px};
use porcelain_ui::render::{Gpu, Rect, Target};
use porcelain_ui::theme::token::{button, control, notice, space};
use porcelain_ui::theme::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MenuKind {
    Network,
    Sound,
    Battery,
    Notifications,
    /// The control center, which has its own view (`control`).
    Control,
    /// A list to choose from: the menus of the dock.
    Choices,
}

/// One of a list to choose from.
#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    pub icon: Option<Icon>,
    pub label: String,
    /// It is on.
    pub check: bool,
    /// It can be seen, but not chosen.
    pub off: bool,
}

/// What a menu asks the bar to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    SetWifi(bool),
    Join {
        ssid: String,
        password: Option<String>,
    },
    SetVolume(f64),
    ToggleMute,
    SetOutput(String),
    SetBrightness(f64),
    SetDarkMode(bool),
    SetNightLight(bool),
    OpenSettings,
    /// A notification was clicked, or its cross; or all of them go.
    OpenNotice(u32),
    DismissNotice(u32),
    ClearNotices,
    /// The one at this place of [`MenuView::choices`].
    Choose(usize),
    Close,
}

/// What clicking a row does.
#[derive(Debug, Clone, PartialEq)]
enum RowAction {
    /// The Wi-Fi switch, with its current state.
    ToggleWifi(bool),
    Network {
        ssid: String,
        secured: bool,
        known: bool,
        connected: bool,
    },
    Output(String),
    Choose(usize),
    /// A notification, and whether a click on it does something.
    Notice {
        id: u32,
        opens: bool,
    },
    ClearNotices,
}

#[derive(Debug, Clone, PartialEq)]
enum HeadRight {
    Nothing,
    Switch(bool),
    Text(String),
    /// Words that do the row's action, and nothing else on the row does.
    Button(String),
}

#[derive(Debug, Clone, PartialEq)]
enum Row {
    Head {
        title: String,
        right: HeadRight,
        action: Option<RowAction>,
    },
    Item {
        icon: Option<Icon>,
        label: String,
        sub: Option<String>,
        check: bool,
        trailing: Option<Icon>,
        action: Option<RowAction>,
        /// It can't be chosen now.
        off: bool,
    },
    /// A notification: how high its words are, and how long ago it came.
    Notice {
        notice: Rc<Notice>,
        words: f64,
        age: String,
        action: RowAction,
    },
    Label(String),
    Separator,
    Slider(Sound),
    Password {
        len: usize,
    },
    Info(String),
    Empty(String),
}

impl Row {
    fn height(&self) -> f64 {
        match self {
            Row::Head { .. } | Row::Item { .. } | Row::Slider(_) => ROW_HEIGHT,
            Row::Notice { notice, words, .. } => {
                2. * space::SNUG + words.max(card::face_height(&notice.face))
            }
            Row::Label(_) => LABEL_ROW_HEIGHT,
            Row::Separator => SEPARATOR_HEIGHT,
            Row::Password { .. } => FIELD_ROW_HEIGHT,
            Row::Info(_) => ROW_HEIGHT - 6.,
            Row::Empty(_) => EMPTY_ROW_HEIGHT,
        }
    }

    /// Names the row across model changes, to fade in rows that are new.
    fn key(&self) -> String {
        match self {
            Row::Head { title, .. } => format!("head {title}"),
            Row::Item { label, .. } => format!("item {label}"),
            Row::Notice { notice, .. } => format!("notice {}", notice.id),
            Row::Label(label) => format!("label {label}"),
            Row::Separator => "separator".into(),
            Row::Slider(_) => "slider".into(),
            Row::Password { .. } => "password".into(),
            Row::Info(info) => format!("info {info}"),
            Row::Empty(message) => format!("empty {message}"),
        }
    }

    fn action(&self) -> Option<&RowAction> {
        match self {
            Row::Head { action, .. } | Row::Item { action, .. } => action.as_ref(),
            Row::Notice { action, .. } => Some(action),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum MenuHit {
    Row(usize),
    /// The cross of the notification in this row.
    Dismiss(usize),
    /// The speaker next to the volume slider.
    Mute,
    Slider,
}

/// A password being typed for a Wi-Fi network.
#[derive(Debug, Clone, PartialEq)]
struct Password {
    ssid: String,
    text: String,
    /// What to say under the network's name ("Wrong password").
    note: Option<&'static str>,
}

/// WPA passwords are 8 to 63 characters.
const PASSWORD_MIN: usize = 8;
const PASSWORD_MAX: usize = 63;

/// The Wi-Fi switch in motion.
struct SwitchMotion {
    /// The knob, 0 off to 1 on (passes 1 a little as it settles).
    position: Tween,
    /// The track's color, 0 off to 1 on.
    color: Tween,
    /// The knob's stretch while pressed, 0 to 1.
    stretch: Tween,
    /// Clicked to this state; shown until NetworkManager agrees (or gives up).
    pending: Option<(bool, Instant)>,
}

/// How long a clicked switch waits for NetworkManager before showing its real state.
const SWITCH_PENDING: Duration = Duration::from_secs(5); // not a design value: a timeout

/// One frame's animated values, for the layout.
#[derive(Debug, Clone, Default)]
struct Motion {
    switch_position: f64,
    switch_color: f64,
    switch_stretch: f64,
    /// The volume as the slider shows it (easing, or following a drag).
    volume: f64,
    /// Each row's opacity, by index.
    row_alpha: Vec<f32>,
    reduce: bool,
}

/// One open menu: its rows, hover state, slider drag and password field.
pub struct MenuView {
    kind: MenuKind,
    /// `None` is a line between two groups.
    choices: Vec<Option<Choice>>,
    width: f64,
    canvas: Canvas,
    hover: Hover<MenuHit>,
    hits: Vec<Hit<MenuHit>>,
    rows: Vec<Row>,
    password: Option<Password>,
    joining: Option<String>,
    failed: Option<String>,
    switch: Option<SwitchMotion>,
    volume: Slider,
    /// Rows shown so far (none fade in on the first frame), and rows fading in.
    seen_rows: Option<HashSet<String>>,
    row_fades: HashMap<String, Tween>,
    /// The menu's height in logical pixels, easing when rows come and go.
    height: Option<Tween>,
    /// How high the notifications' words are, by id and when they came.
    words: RefCell<HashMap<(u32, SystemTime), f64>>,
    /// How other apps' icons sit on their tiles.
    fits: Fits,
    reduce_motion: bool,
}

impl MenuView {
    pub fn new(kind: MenuKind) -> Self {
        Self {
            kind,
            choices: Vec::new(),
            width: if kind == MenuKind::Notifications {
                // As wide as the cards, which it opens in the place of.
                notice::WIDTH
            } else {
                MENU_WIDTH
            },
            canvas: Canvas::default(),
            hover: Hover::default(),
            hits: Vec::new(),
            rows: Vec::new(),
            password: None,
            joining: None,
            failed: None,
            switch: None,
            volume: Slider::default(),
            seen_rows: None,
            row_fades: HashMap::new(),
            height: None,
            words: RefCell::default(),
            fits: Fits::default(),
            reduce_motion: false,
        }
    }

    /// A menu of the dock. `None` is a line between two groups.
    pub fn choices(choices: Vec<Option<Choice>>) -> Self {
        Self {
            choices,
            width: DOCK_MENU_WIDTH,
            ..Self::new(MenuKind::Choices)
        }
    }

    /// Updates the animated values for this frame from the model.
    fn motion(&mut self, model: &Model, now: Instant) -> Motion {
        let reduce = model.appearance.reduce_motion;
        self.reduce_motion = reduce;
        let mut motion = Motion {
            reduce,
            ..Motion::default()
        };

        // The switch shows a click at once, then what NetworkManager says.
        let model_on = self.rows.iter().find_map(|r| match r {
            Row::Head {
                right: HeadRight::Switch(on),
                ..
            } => Some(*on),
            _ => None,
        });
        if let Some(model_on) = model_on {
            let switch = self.switch.get_or_insert_with(|| {
                let v = if model_on { 1. } else { 0. };
                SwitchMotion {
                    position: Tween::at(v),
                    color: Tween::at(v),
                    stretch: Tween::at(0.),
                    pending: None,
                }
            });
            if let Some((pending, since)) = switch.pending
                && (pending == model_on || now.duration_since(since) > SWITCH_PENDING)
            {
                switch.pending = None;
            }
            let on = switch.pending.map_or(model_on, |(p, _)| p);
            let v = if on { 1. } else { 0. };
            if switch.position.target() != v {
                if reduce {
                    switch.position.set(v, REDUCED_MS, LINEAR, now);
                    switch.color.set(v, REDUCED_MS, LINEAR, now);
                } else {
                    switch.position.set(v, SWITCH_MS, SETTLE, now);
                    switch.color.set(v, SWITCH_MS, GLIDE, now);
                    switch.stretch.set(0., SWITCH_MS, SETTLE, now);
                }
            }
            motion.switch_position = switch.position.value(now);
            motion.switch_color = switch.color.value(now).clamp(0., 1.);
            motion.switch_stretch = switch.stretch.value(now).clamp(0., 1.);
        }

        if let Some(sound) = self.rows.iter().find_map(|r| match r {
            Row::Slider(sound) => Some(*sound),
            _ => None,
        }) {
            motion.volume = self.volume.shown(sound.volume, reduce, now);
        }

        // Rows that weren't there before fade in.
        let keys: Vec<String> = self.rows.iter().map(Row::key).collect();
        match &mut self.seen_rows {
            None => self.seen_rows = Some(keys.iter().cloned().collect()),
            Some(seen) => {
                for key in &keys {
                    if seen.insert(key.clone()) {
                        let mut fade = Tween::at(0.);
                        fade.set(1., ROW_FADE_MS, GLIDE, now);
                        self.row_fades.insert(key.clone(), fade);
                    }
                }
                // A row that left fades in again if it comes back.
                seen.retain(|k| keys.contains(k));
            }
        }
        self.row_fades.retain(|_, f| !f.done(now));
        motion.row_alpha = keys
            .iter()
            .map(|k| self.row_fades.get(k).map_or(1., |f| f.value(now) as f32))
            .collect();
        motion
    }

    fn moving(&self, now: Instant) -> bool {
        self.switch
            .as_ref()
            .is_some_and(|s| !(s.position.done(now) && s.color.done(now) && s.stretch.done(now)))
            || self.volume.moving(now)
            || !self.row_fades.is_empty()
            || self.height.as_ref().is_some_and(|h| !h.done(now))
    }

    fn rows(&self, model: &Model) -> Vec<Row> {
        match self.kind {
            MenuKind::Network => self.network_rows(model.network_details.as_ref()),
            MenuKind::Sound => self.sound_rows(model),
            MenuKind::Battery => battery_rows(model.battery),
            MenuKind::Control => Vec::new(),
            MenuKind::Choices => {
                let rows = self.choices.iter().enumerate();
                rows.map(|(i, choice)| match choice {
                    None => Row::Separator,
                    Some(choice) => Row::Item {
                        icon: choice.icon,
                        label: choice.label.clone(),
                        sub: None,
                        check: choice.check,
                        trailing: None,
                        action: (!choice.off).then_some(RowAction::Choose(i)),
                        off: choice.off,
                    },
                })
                .collect()
            }
            MenuKind::Notifications => self.notice_rows(&model.notices, SystemTime::now()),
        }
    }

    fn notice_rows(&self, notices: &[Rc<Notice>], now: SystemTime) -> Vec<Row> {
        if notices.is_empty() {
            return vec![
                head("Notifications", HeadRight::Nothing, None),
                Row::Empty("No notifications".into()),
            ];
        }
        let mut rows = vec![head(
            "Notifications",
            HeadRight::Button("Clear".into()),
            Some(RowAction::ClearNotices),
        )];
        let mut words = self.words.borrow_mut();
        rows.extend(notices.iter().map(|notice| {
            let measured = words.entry((notice.id, notice.at)).or_insert_with(|| {
                let width = self.width - NOTICE_WORDS_LEFT - MENU_INSET;
                card::words_height(notice, width, notice::LIST_LINES, 1.).ceil()
            });
            Row::Notice {
                notice: notice.clone(),
                words: *measured,
                age: notices::age(notice.at, now),
                action: RowAction::Notice {
                    id: notice.id,
                    opens: notice.can_open(),
                },
            }
        }));
        rows
    }

    fn network_rows(&self, details: Option<&NetworkDetails>) -> Vec<Row> {
        let Some(details) = details else {
            return vec![Row::Empty("Loading…".into())];
        };
        let mut rows = Vec::new();
        if details.wifi_device {
            rows.push(head(
                "Wi-Fi",
                HeadRight::Switch(details.wifi_enabled),
                Some(RowAction::ToggleWifi(details.wifi_enabled)),
            ));
            if details.wifi_enabled {
                rows.push(Row::Separator);
                let networks = &details.networks[..details.networks.len().min(MAX_NETWORKS)];
                if networks.is_empty() {
                    rows.push(Row::Info("Looking for networks…".into()));
                }
                let any_connected = networks.iter().any(|n| n.connected);
                for (i, network) in networks.iter().enumerate() {
                    if !network.connected && (i == 0 || networks[i - 1].connected) {
                        let label = if any_connected {
                            "Other networks"
                        } else {
                            "Networks"
                        };
                        rows.push(Row::Label(label.into()));
                    }
                    let typing = self.password.as_ref().filter(|p| p.ssid == network.ssid);
                    let sub = if self.joining.as_deref() == Some(network.ssid.as_str()) {
                        Some("Joining…".into())
                    } else if let Some(note) = typing.and_then(|p| p.note) {
                        Some(note.into())
                    } else if self.failed.as_deref() == Some(network.ssid.as_str()) {
                        Some("Couldn't join".into())
                    } else {
                        None
                    };
                    rows.push(Row::Item {
                        icon: Some(Icon::Wifi),
                        label: network.ssid.clone(),
                        sub,
                        check: network.connected,
                        trailing: (network.secured && !network.connected).then_some(Icon::Lock),
                        action: Some(RowAction::Network {
                            ssid: network.ssid.clone(),
                            secured: network.secured,
                            known: network.known,
                            connected: network.connected,
                        }),
                        off: false,
                    });
                    if let Some(password) = typing {
                        rows.push(Row::Password {
                            len: password.text.chars().count(),
                        });
                    }
                }
            }
        }
        if details.ethernet_device {
            if !rows.is_empty() {
                rows.push(Row::Separator);
            }
            let state = if details.ethernet_connected {
                "Connected"
            } else {
                "Not connected"
            };
            rows.push(Row::Item {
                icon: Some(Icon::Ethernet),
                label: "Ethernet".into(),
                sub: Some(state.into()),
                check: false,
                trailing: None,
                action: None,
                off: false,
            });
        }
        if rows.is_empty() {
            rows.push(Row::Empty("No network hardware".into()));
        }
        rows
    }

    fn sound_rows(&self, model: &Model) -> Vec<Row> {
        let mut rows = vec![head("Sound", HeadRight::Nothing, None)];
        match model.sound {
            Some(sound) => rows.push(Row::Slider(sound)),
            None => rows.push(Row::Empty("No sound output".into())),
        }
        if !model.outputs.is_empty() {
            rows.push(Row::Separator);
            rows.push(Row::Label("Output".into()));
            for output in &model.outputs {
                let icon = if output.label.to_lowercase().contains("headphone") {
                    Icon::Headphones
                } else {
                    Icon::Speaker
                };
                rows.push(Row::Item {
                    icon: Some(icon),
                    label: output.label.clone(),
                    sub: None,
                    check: output.active,
                    trailing: None,
                    action: Some(RowAction::Output(output.name.clone())),
                    off: false,
                });
            }
        }
        rows
    }

    /// The pointer left while pressed, or the press was cancelled: the knob unstretches.
    fn unstretch(&mut self) {
        if let Some(switch) = &mut self.switch
            && switch.stretch.target() != 0.
        {
            switch.stretch.set(0., SWITCH_MS, GLIDE, Instant::now());
        }
    }
}

impl PopupView for MenuView {
    fn kind(&self) -> MenuKind {
        self.kind
    }

    /// The height to draw now, in logical pixels: eases toward `size()` when rows come and go.
    fn height(&mut self, target: u32, reduce_motion: bool, now: Instant) -> f64 {
        let target = f64::from(target);
        let height = self.height.get_or_insert_with(|| Tween::at(target));
        if height.target() != target {
            if reduce_motion {
                height.jump(target);
            } else {
                height.set(target, MENU_RESIZE_MS, GLIDE, now);
            }
        }
        height.value(now)
    }

    /// The menu's size in logical pixels for this model.
    fn size(&self, model: &Model) -> (u32, u32) {
        let rows = self.rows(model);
        let height = 2. * MENU_PADDING + rows.iter().map(Row::height).sum::<f64>();
        (self.width as u32, height.round() as u32)
    }

    /// Draws and presents a frame.
    fn render(
        &mut self,
        gpu: &Gpu,
        target: &Target,
        model: &Model,
        scale: f64,
        before_present: &mut dyn FnMut(bool),
    ) -> anyhow::Result<()> {
        self.canvas.begin(gpu, target, scale)?;
        let now = Instant::now();
        self.hover.prune(now);
        self.rows = self.rows(model);
        let motion = self.motion(model, now);
        let animating = self.hover.animating(now) || self.moving(now);
        let hover = &self.hover;
        let canvas = &mut self.canvas;
        let laid = layout(
            &self.rows,
            &motion,
            (&model.look, &self.fits),
            scale,
            (self.width, target.height),
            |piece| canvas.size_of(gpu, piece),
            |hit| hover.strength(hit, now),
        );
        self.hits = laid.hits;
        self.volume.place = laid.slider;
        self.canvas.present(
            gpu,
            target,
            [0.; 4],
            &laid.placed,
            None,
            animating,
            before_present,
        )
    }

    fn invalidate(&mut self) {
        self.canvas.invalidate();
    }

    fn release_textures(&mut self, gpu: &Gpu) {
        self.canvas.release_textures(gpu);
    }

    /// The pointer moved, in physical pixels. Returns whether to redraw, and what to do.
    fn pointer_at(&mut self, x: f64, y: f64) -> (bool, Option<Action>) {
        if let Some(value) = self.volume.drag(x) {
            return (true, Some(Action::SetVolume(value)));
        }
        let hit = Hit::find(&self.hits, x, y).filter(|h| match h {
            MenuHit::Row(i) => self.rows.get(*i).is_some_and(|r| r.action().is_some()),
            MenuHit::Mute | MenuHit::Dismiss(_) => true,
            MenuHit::Slider => false,
        });
        (self.hover.set(hit), None)
    }

    fn pointer_left(&mut self) -> bool {
        self.unstretch();
        self.hover.left()
    }

    /// The primary button went down.
    fn press(&mut self, x: f64, y: f64) -> (bool, Option<Action>) {
        if Hit::find(&self.hits, x, y) == Some(MenuHit::Slider) {
            let value = self.volume.press(x, self.reduce_motion);
            return (true, value.map(Action::SetVolume));
        }
        let pressed = self.hover.press();
        if let Some(MenuHit::Row(i)) = pressed
            && matches!(
                self.rows.get(i),
                Some(Row::Head {
                    right: HeadRight::Switch(_),
                    ..
                })
            )
            && !self.reduce_motion
            && let Some(switch) = &mut self.switch
        {
            // Apple's switch: the knob stretches while pressed.
            switch
                .stretch
                .set(1., HOVER_FADE_IN_MS, GLIDE, Instant::now());
        }
        (pressed.is_some(), None)
    }

    /// The primary button came up.
    fn release(&mut self) -> (bool, Option<Action>) {
        if self.volume.release() {
            return (true, None);
        }
        let (redraw, clicked) = self.hover.release();
        if clicked == Some(MenuHit::Mute) {
            return (redraw, Some(Action::ToggleMute));
        }
        if let Some(MenuHit::Dismiss(i)) = clicked {
            let action = self.rows.get(i).and_then(Row::action);
            let dismissed = match action {
                Some(RowAction::Notice { id, .. }) => Some(Action::DismissNotice(*id)),
                _ => None,
            };
            return (redraw, dismissed);
        }
        let Some(MenuHit::Row(i)) = clicked else {
            self.unstretch();
            return (redraw, None);
        };
        let Some(action) = self.rows.get(i).and_then(Row::action).cloned() else {
            return (redraw, None);
        };
        match action {
            RowAction::ToggleWifi(on) => {
                // Slides at once; NetworkManager catches up.
                if let Some(switch) = &mut self.switch {
                    switch.pending = Some((!on, Instant::now()));
                }
                (true, Some(Action::SetWifi(!on)))
            }
            RowAction::Output(name) => (true, Some(Action::SetOutput(name))),
            RowAction::Choose(i) => (redraw, Some(Action::Choose(i))),
            RowAction::Notice { id, opens } => (redraw, opens.then_some(Action::OpenNotice(id))),
            RowAction::ClearNotices => (redraw, Some(Action::ClearNotices)),
            RowAction::Network {
                ssid,
                secured,
                known,
                connected,
            } => {
                if connected {
                    return (redraw, None);
                }
                self.failed = None;
                if secured && !known {
                    if self.password.as_ref().is_some_and(|p| p.ssid == ssid) {
                        self.password = None;
                    } else {
                        self.password = Some(Password {
                            ssid,
                            text: String::new(),
                            note: None,
                        });
                    }
                    return (true, None);
                }
                self.password = None;
                self.joining = Some(ssid.clone());
                (
                    true,
                    Some(Action::Join {
                        ssid,
                        password: None,
                    }),
                )
            }
        }
    }

    /// A key was pressed (the menu has keyboard focus while open).
    fn key(&mut self, key: Key) -> (bool, Option<Action>) {
        match (key, self.password.as_mut()) {
            (Key::Escape, Some(_)) => {
                self.password = None;
                (true, None)
            }
            (Key::Escape, None) => (false, Some(Action::Close)),
            (Key::Backspace, Some(p)) => (p.text.pop().is_some(), None),
            (Key::Enter, Some(p)) => {
                if p.text.chars().count() < PASSWORD_MIN {
                    p.note = Some("At least 8 characters");
                    return (true, None);
                }
                let password = self.password.take().expect("matched above");
                self.joining = Some(password.ssid.clone());
                (
                    true,
                    Some(Action::Join {
                        ssid: password.ssid,
                        password: Some(password.text),
                    }),
                )
            }
            (Key::Text(text), Some(p)) => {
                let mut changed = false;
                for c in text.chars().filter(|c| !c.is_control()) {
                    if p.text.chars().count() < PASSWORD_MAX {
                        p.text.push(c);
                        changed = true;
                    }
                }
                (changed, None)
            }
            _ => (false, None),
        }
    }

    /// Joining a network failed. A secured network asks for its password again.
    fn join_failed(&mut self, ssid: String, model: &Model) {
        if self.joining.as_deref() == Some(ssid.as_str()) {
            self.joining = None;
        }
        let secured = model
            .network_details
            .as_ref()
            .and_then(|d| d.networks.iter().find(|n| n.ssid == ssid))
            .is_some_and(|n| n.secured);
        if secured {
            self.password = Some(Password {
                ssid,
                text: String::new(),
                note: Some("Wrong password"),
            });
        } else {
            self.failed = Some(ssid);
        }
    }

    /// The model changed: a network being joined may be connected now.
    fn model_changed(&mut self, model: &Model) {
        if let (Some(ssid), Some(details)) = (&self.joining, &model.network_details)
            && details
                .networks
                .iter()
                .any(|n| n.connected && &n.ssid == ssid)
        {
            self.joining = None;
        }
    }
}

/// Keys the menus handle.
#[derive(Debug, Clone, PartialEq)]
pub enum Key {
    Escape,
    Enter,
    Backspace,
    Text(String),
}

/// Where a notification's words start in the list.
const NOTICE_WORDS_LEFT: f64 = MENU_INSET + card::FACE_WIDTH + space::MEDIUM;

fn head(title: &str, right: HeadRight, action: Option<RowAction>) -> Row {
    Row::Head {
        title: title.into(),
        right,
        action,
    }
}

fn battery_rows(battery: Option<Battery>) -> Vec<Row> {
    let Some(battery) = battery else {
        return vec![
            head("Battery", HeadRight::Nothing, None),
            Row::Empty("No battery".into()),
        ];
    };
    vec![
        head(
            "Battery",
            HeadRight::Text(format!("{:.0}%", battery.percent)),
            None,
        ),
        Row::Info(time_left(battery)),
    ]
}

/// "2 h 10 min", "40 min".
pub fn duration(seconds: i64) -> String {
    let minutes = (seconds + 30) / 60;
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// "About 2 h 10 min left", "Charging, full in 40 min", "Fully charged"...
pub fn time_left(battery: Battery) -> String {
    if battery.full {
        "Fully charged".into()
    } else if battery.charging {
        match battery.seconds_left {
            Some(s) => format!("Charging, full in {}", duration(s)),
            None => "Charging".into(),
        }
    } else {
        match battery.seconds_left {
            Some(s) => format!("About {} left", duration(s)),
            None => "Estimating time left…".into(),
        }
    }
}

/// A menu's pieces for `--preview`, laid out at `scale`, and its size in physical pixels.
#[cfg(feature = "preview")]
pub fn preview(
    kind: MenuKind,
    model: &Model,
    scale: f64,
    size_of: impl FnMut(&Piece) -> Size,
    hovered_row: Option<usize>,
) -> (Vec<Placed>, (i32, i32)) {
    let mut view = MenuView::new(kind);
    view.rows = view.rows(model);
    let motion = view.motion(model, Instant::now());
    let (_, h) = view.size(model);
    let height = px(f64::from(h), scale);
    let laid = layout(
        &view.rows,
        &motion,
        (&model.look, &view.fits),
        scale,
        (view.width, height),
        size_of,
        |hit| {
            if Some(hit) == hovered_row.map(MenuHit::Row) {
                1.
            } else {
                0.
            }
        },
    );
    (laid.placed, (px(view.width, scale), height))
}

/// A menu laid out, in physical pixels.
struct MenuLayout {
    placed: Vec<Placed>,
    hits: Vec<Hit<MenuHit>>,
    slider: Option<slider::Place>,
}

fn layout(
    rows: &[Row],
    motion: &Motion,
    (look, fits): (&Look, &Fits),
    scale: f64,
    // Its width in logical pixels, and its height in physical ones.
    (menu_width, height): (f64, i32),
    mut size_of: impl FnMut(&Piece) -> Size,
    glow: impl Fn(MenuHit) -> f32,
) -> MenuLayout {
    let palette = &look.palette;
    let glass = if menu_width == DOCK_MENU_WIDTH {
        look.window
    } else {
        look.background
    };
    let p = |v: f64| px(v, scale);
    let mut placed = Vec::new();
    let mut hits = Vec::new();
    let mut slider = None;
    let width = p(menu_width);
    let (x0, x1) = (p(MENU_INSET), p(menu_width - MENU_INSET));
    let margin = paint::glow_margin(scale);

    placed.push(Placed {
        piece: Piece::Shape {
            width: menu_width,
            height: f64::from(height) / scale,
            radius: MENU_RADIUS,
            color: glass,
            shadow: false,
        },
        x: 0,
        y: 0,
        alpha: 1.,
    });

    let put =
        |placed: &mut Vec<Placed>, piece: Piece, x: i32, y: i32, strength: f32, alpha: f32| {
            if strength > 0. {
                placed.push(Placed {
                    piece: piece.glow(palette.glow),
                    x: x - margin,
                    y: y - margin,
                    alpha: strength * alpha,
                });
            }
            placed.push(Placed { piece, x, y, alpha });
        };
    // Vertically centers text (on its digits, like the bar) in a band.
    let text_y = |s: Size, top: i32, h: i32| s.centered(top, h);
    let text = |text: &str, size: f64, color: Color, medium: bool, max: Option<f64>| Piece::Text {
        text: text.into(),
        size,
        color,
        style: TextStyle {
            medium,
            max_width: max,
            ..TextStyle::default()
        },
    };
    let icon = |icon: Icon, color: Color| Piece::Icon {
        icon,
        color,
        fill: None,
    };
    let icon_px = p(ICON_SIZE);

    let mut y = MENU_PADDING;
    for (i, row) in rows.iter().enumerate() {
        let top = p(y);
        let h = p(y + row.height()) - top;
        let strength = glow(MenuHit::Row(i));
        // Every piece of a row takes the row's opacity (a new row fades in).
        let row_alpha = motion.row_alpha.get(i).copied().unwrap_or(1.);
        let first = placed.len();
        let only_button = matches!(
            row,
            Row::Head {
                right: HeadRight::Button(_),
                ..
            }
        );
        if let Row::Notice { .. } = row {
            // Before the row: the cross is on it.
            let side = p(button::ICON) + 2 * p(space::SNUG);
            hits.push(Hit {
                target: MenuHit::Dismiss(i),
                rect: Rect {
                    x: x1 + p(space::SNUG) - side,
                    y: top,
                    w: side,
                    h: side,
                },
            });
        }
        if row.action().is_some() && !only_button {
            hits.push(Hit {
                target: MenuHit::Row(i),
                rect: Rect {
                    x: p(6.),
                    y: top,
                    w: width - 2 * p(6.),
                    h,
                },
            });
        }
        match row {
            Row::Head { title, right, .. } => {
                let piece = text(title, MENU_FONT_SIZE, palette.text, true, None);
                let s = size_of(&piece);
                let strength_here = if only_button { 0. } else { strength };
                put(&mut placed, piece, x0, text_y(s, top, h), strength_here, 1.);
                match right {
                    HeadRight::Button(words) => {
                        let piece =
                            text(words, LABEL_FONT_SIZE, palette.secondary_text, false, None);
                        let s = size_of(&piece);
                        let x = x1 - s.width;
                        put(&mut placed, piece, x, text_y(s, top, h), strength, 1.);
                        hits.push(Hit {
                            target: MenuHit::Row(i),
                            rect: Rect {
                                x: x - p(space::MEDIUM),
                                y: top,
                                w: s.width + 2 * p(space::MEDIUM),
                                h,
                            },
                        });
                    }
                    HeadRight::Nothing => {}
                    HeadRight::Switch(_) => {
                        // The track fades from off to on; the knob slides (with a small
                        // settle), stretching while pressed. Its far edge stays put as it
                        // stretches, so an on switch's knob grows to the left.
                        let shape = |width: f64, height: f64, color: Color| Piece::Shape {
                            width,
                            height,
                            radius: height / 2.,
                            color,
                            shadow: false,
                        };
                        let on = motion.switch_color as f32;
                        let tx = x1 - p(SWITCH_WIDTH);
                        let ty = top + (h - p(SWITCH_HEIGHT)) / 2;
                        let track = shape(SWITCH_WIDTH, SWITCH_HEIGHT, palette.track);
                        put(&mut placed, track, tx, ty, strength, 1.);
                        if on > 0. {
                            let lit = shape(SWITCH_WIDTH, SWITCH_HEIGHT, palette.accent);
                            put(&mut placed, lit, tx, ty, 0., on);
                        }
                        let base = SWITCH_HEIGHT - 2. * SWITCH_KNOB_INSET;
                        let knob_w = base + SWITCH_STRETCH * motion.switch_stretch;
                        let travel = SWITCH_WIDTH - 2. * SWITCH_KNOB_INSET - knob_w;
                        let ky = ty + p(SWITCH_KNOB_INSET);
                        let knob_x = |position: f64| {
                            tx + p(SWITCH_KNOB_INSET) + (p(travel) as f64 * position).round() as i32
                        };
                        let mut knob = |x: i32, alpha: f32| {
                            put(
                                &mut placed,
                                shape(knob_w, base, palette.knob),
                                x,
                                ky,
                                0.,
                                alpha,
                            );
                            // The on knob has its own color (dark in dark mode).
                            if on > 0. && palette.knob_on != palette.knob {
                                let lit = shape(knob_w, base, palette.knob_on);
                                put(&mut placed, lit, x, ky, 0., alpha * on);
                            }
                        };
                        if motion.reduce {
                            // Reduce motion: the knob fades from one end to the other.
                            let v = motion.switch_position.clamp(0., 1.) as f32;
                            if v < 1. {
                                knob(knob_x(0.), 1. - v);
                            }
                            if v > 0. {
                                knob(knob_x(1.), v);
                            }
                        } else {
                            knob(knob_x(motion.switch_position), 1.);
                        }
                    }
                    HeadRight::Text(value) => {
                        let piece =
                            text(value, LABEL_FONT_SIZE, palette.secondary_text, false, None);
                        let s = size_of(&piece);
                        put(&mut placed, piece, x1 - s.width, text_y(s, top, h), 0., 1.);
                    }
                }
            }
            Row::Item {
                icon: row_icon,
                label,
                sub,
                check,
                trailing,
                off,
                ..
            } => {
                let iy = top + (h - icon_px) / 2;
                let words = if *off {
                    palette.text.fade(OFF_STRENGTH)
                } else {
                    palette.text
                };
                if let Some(row_icon) = row_icon {
                    put(&mut placed, icon(*row_icon, words), x0, iy, strength, 1.);
                }
                let mut right = x1;
                let end_icon = if *check { Some(Icon::Check) } else { *trailing };
                if let Some(end) = end_icon {
                    right -= icon_px;
                    put(&mut placed, icon(end, palette.text), right, iy, 0., 1.);
                    right -= p(ROW_ICON_GAP);
                }
                if let Some(sub) = sub {
                    let piece = text(sub, LABEL_FONT_SIZE, palette.secondary_text, false, None);
                    let s = size_of(&piece);
                    right -= s.width;
                    put(&mut placed, piece, right, text_y(s, top, h), 0., 1.);
                    right -= p(ROW_ICON_GAP);
                }
                let lx = x0 + icon_px + p(ROW_ICON_GAP);
                let max = f64::from((right - lx).max(1)) / scale;
                let piece = text(label, MENU_FONT_SIZE, words, false, Some(max));
                let s = size_of(&piece);
                put(&mut placed, piece, lx, text_y(s, top, h), strength, 1.);
            }
            Row::Notice {
                notice,
                words,
                age,
                action,
            } => {
                let opens = matches!(action, RowAction::Notice { opens: true, .. });
                let cross = glow(MenuHit::Dismiss(i));
                // A press dims a glow, but not the cross.
                let near = (strength.max(cross) / PRESSED_GLOW).min(1.);
                let lit = if opens { strength } else { 0. };
                let face_side = card::face_height(&notice.face);
                let top = top + p(space::SNUG);
                let words_top = top + p((face_side - words).max(0.) / 2.);
                let band = p(control::TEXT_HEIGHT);
                match &notice.face {
                    Face::App(picture) => {
                        let place = tile::Place {
                            x: x0,
                            y: top,
                            glow: lit,
                            alpha: 1.,
                        };
                        tile::put(
                            &mut placed,
                            picture,
                            APP_TILE_SMALL,
                            look,
                            fits,
                            scale,
                            place,
                        );
                    }
                    Face::Sign(sign) => {
                        let y = words_top + (band - icon_px) / 2;
                        let x = x0 + (p(card::FACE_WIDTH) - icon_px) / 2;
                        put(&mut placed, icon(*sign, palette.text), x, y, lit, 1.);
                    }
                }
                let piece = text(age, LABEL_FONT_SIZE, palette.secondary_text, false, None);
                let s = size_of(&piece);
                let y = text_y(s, words_top, band);
                let age_x = x1 - s.width;
                if near < 1. {
                    put(&mut placed, piece, age_x, y, 0., 1. - near);
                }
                if near > 0. {
                    let side = p(button::ICON);
                    let piece = Piece::Glyph {
                        icon: Icon::X,
                        size: button::ICON,
                        color: palette.text,
                    };
                    let y = words_top + (band - side) / 2;
                    put(&mut placed, piece, x1 - side, y, cross, near);
                }
                let left = p(NOTICE_WORDS_LEFT);
                let room = |end: i32| f64::from((end - left).max(1)) / scale;
                let piece = card::title(notice, room(age_x - p(ROW_ICON_GAP)), palette.text);
                let s = size_of(&piece);
                let y = text_y(s, words_top, band);
                put(&mut placed, piece, left, y, lit, 1.);
                let color = palette.secondary_text;
                if let Some(piece) = card::text(notice, room(x1), notice::LIST_LINES, color) {
                    let y = words_top + band + p(space::TIGHT);
                    put(&mut placed, piece, left, y, 0., 1.);
                }
            }
            Row::Label(label) => {
                let piece = text(label, LABEL_FONT_SIZE, palette.secondary_text, false, None);
                let s = size_of(&piece);
                // Sits low in its row, close to the rows it names.
                put(
                    &mut placed,
                    piece,
                    x0,
                    text_y(s, top + p(4.), h - p(4.)),
                    0.,
                    1.,
                );
            }
            Row::Separator => {
                placed.push(Placed {
                    piece: Piece::Shape {
                        width: menu_width - 2. * SEPARATOR_INSET,
                        height: 1.,
                        radius: 0.,
                        color: palette.line,
                        shadow: false,
                    },
                    x: p(SEPARATOR_INSET),
                    y: top + p(6.),
                    alpha: 1.,
                });
            }
            Row::Slider(sound) => {
                let place = slider::draw(
                    &mut placed,
                    &mut size_of,
                    palette,
                    scale,
                    (x0, x1),
                    (top, h),
                    sound_icon(Some(*sound)),
                    motion.volume,
                    glow(MenuHit::Mute),
                );
                hits.push(Hit {
                    target: MenuHit::Mute,
                    rect: place.icon,
                });
                hits.push(Hit {
                    target: MenuHit::Slider,
                    rect: place.line,
                });
                slider = Some(place);
            }
            Row::Password { len } => {
                let (fw, fh) = (x1 - x0, p(FIELD_HEIGHT));
                let fy = top + (h - fh) / 2;
                placed.push(Placed {
                    piece: Piece::Shape {
                        width: f64::from(fw) / scale,
                        height: FIELD_HEIGHT,
                        radius: FIELD_RADIUS,
                        color: palette.track,
                        shadow: false,
                    },
                    x: x0,
                    y: fy,
                    alpha: 1.,
                });
                let tx = x0 + p(12.);
                let caret_x = if *len == 0 {
                    let piece = text(
                        "Password",
                        MENU_FONT_SIZE,
                        palette.secondary_text,
                        false,
                        None,
                    );
                    let s = size_of(&piece);
                    put(&mut placed, piece, tx, text_y(s, fy, fh), 0., 1.);
                    tx
                } else {
                    // Only as many dots as fit; the newest stay visible.
                    let dots = "•".repeat((*len).min(28));
                    let piece = text(&dots, MENU_FONT_SIZE, palette.text, false, None);
                    let s = size_of(&piece);
                    put(&mut placed, piece, tx, text_y(s, fy, fh), 0., 1.);
                    tx + s.width + p(1.)
                };
                placed.push(Placed {
                    piece: Piece::Shape {
                        width: 1.,
                        height: 16.,
                        radius: 0.,
                        color: palette.text,
                        shadow: false,
                    },
                    x: caret_x,
                    y: fy + (fh - p(16.)) / 2,
                    alpha: 1.,
                });
            }
            Row::Info(info) => {
                let piece = text(info, MENU_FONT_SIZE, palette.secondary_text, false, None);
                let s = size_of(&piece);
                put(&mut placed, piece, x0, text_y(s, top, h), 0., 1.);
            }
            Row::Empty(message) => {
                let piece = text(message, MENU_FONT_SIZE, palette.secondary_text, false, None);
                let s = size_of(&piece);
                put(
                    &mut placed,
                    piece,
                    (width - s.width) / 2,
                    text_y(s, top, h),
                    0.,
                    1.,
                );
            }
        }
        if row_alpha < 1. {
            for p in &mut placed[first..] {
                p.alpha *= row_alpha;
            }
        }
        y += row.height();
    }

    MenuLayout {
        placed,
        hits,
        slider,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bar::sound::Output;
    use crate::bar::system::WifiNetwork;

    fn measure(scale: f64) -> impl FnMut(&Piece) -> Size {
        move |piece| {
            let painted = piece.paint(scale).unwrap();
            Size {
                width: painted.image.width(),
                height: painted.image.height(),
                digits: painted.digits,
            }
        }
    }

    fn details() -> NetworkDetails {
        let net = |ssid: &str, secured, connected, known| WifiNetwork {
            ssid: ssid.into(),
            strength: 50,
            secured,
            connected,
            known,
        };
        NetworkDetails {
            wifi_device: true,
            wifi_enabled: true,
            networks: vec![
                net("Home", true, true, true),
                net("Office", true, false, false),
                net("Café guest", false, false, false),
            ],
            ethernet_device: true,
            ethernet_connected: false,
        }
    }

    fn model() -> Model {
        Model {
            network_details: Some(details()),
            sound: Some(Sound {
                volume: 0.62,
                muted: false,
            }),
            outputs: vec![
                Output {
                    name: "speakers".into(),
                    label: "Speakers".into(),
                    active: true,
                },
                Output {
                    name: "phones".into(),
                    label: "Headphones".into(),
                    active: false,
                },
            ],
            ..Model::default()
        }
    }

    fn laid(view: &mut MenuView, model: &Model) -> MenuLayout {
        view.rows = view.rows(model);
        let motion = view.motion(model, Instant::now());
        let (_, h) = view.size(model);
        let laid = layout(
            &view.rows,
            &motion,
            (&model.look, &view.fits),
            1.,
            (view.width, h as i32),
            measure(1.),
            |_| 0.,
        );
        view.hits = laid.hits.clone();
        view.volume.place = laid.slider;
        laid
    }

    fn center(view: &MenuView, row: usize) -> (f64, f64) {
        let hit = view
            .hits
            .iter()
            .find(|h| h.target == MenuHit::Row(row))
            .unwrap();
        (
            f64::from(hit.rect.x + hit.rect.w / 2),
            f64::from(hit.rect.y + hit.rect.h / 2),
        )
    }

    fn click(view: &mut MenuView, model: &Model, row: usize) -> (bool, Option<Action>) {
        let (x, y) = center(view, row);
        view.pointer_at(x, y);
        view.press(x, y);
        let _ = model;
        view.release()
    }

    fn notice(id: u32, text: &str, opens: bool) -> Rc<Notice> {
        Rc::new(Notice {
            id,
            sender: None,
            app_name: String::new(),
            app: None,
            face: Face::Sign(Icon::Bell),
            title: format!("Notice {id}"),
            text: text.into(),
            opens,
            buttons: Vec::new(),
            urgent: false,
            fleeting: false,
            stays: false,
            resident: false,
            at: SystemTime::UNIX_EPOCH,
        })
    }

    #[test]
    fn notifications_open_and_go() {
        let model = Model {
            notices: vec![notice(7, "", true), notice(8, "No click here", false)],
            ..model()
        };
        let mut view = MenuView::new(MenuKind::Notifications);
        view.rows = view.rows(&model);
        // Words below the title make a row higher.
        assert!(view.rows[2].height() > view.rows[1].height());
        let (w, h) = view.size(&model);
        let motion = Motion::default();
        let laid = layout(
            &view.rows,
            &motion,
            (&model.look, &view.fits),
            1.,
            (view.width, h as i32),
            measure(1.),
            |_| 0.,
        );
        view.hits = laid.hits;
        let right = f64::from(w) - MENU_INSET - 2.;
        let first = MENU_PADDING + ROW_HEIGHT + 14.;
        let second = first + view.rows[1].height();
        let mut click = |x: f64, y: f64| {
            view.pointer_at(x, y);
            view.press(x, y);
            view.release().1
        };
        assert_eq!(click(60., first), Some(Action::OpenNotice(7)));
        assert_eq!(click(right, first), Some(Action::DismissNotice(7)));
        assert_eq!(click(60., second), None);
        assert_eq!(click(right, second), Some(Action::DismissNotice(8)));
        assert_eq!(click(right, 20.), Some(Action::ClearNotices));
        // Only the word itself clears the list.
        assert_eq!(click(60., 20.), None);
    }

    #[test]
    fn network_menu_matches_the_mockup() {
        let view = MenuView::new(MenuKind::Network);
        let rows = view.rows(&model());
        let kinds: Vec<&str> = rows
            .iter()
            .map(|r| match r {
                Row::Head { .. } => "head",
                Row::Item { .. } => "item",
                Row::Label(_) => "label",
                Row::Separator => "sep",
                Row::Slider(_) => "slider",
                Row::Password { .. } => "password",
                Row::Info(_) => "info",
                Row::Empty(_) => "empty",
                Row::Notice { .. } => "notice",
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "head", "sep", "item", "label", "item", "item", "sep", "item"
            ]
        );
        // 6 + 36 + 13 + 36 + 24 + 36 + 36 + 13 + 36 + 6
        assert_eq!(view.size(&model()), (288, 242));
    }

    #[test]
    fn wired_only_pc_shows_just_ethernet() {
        let mut m = model();
        m.network_details = Some(NetworkDetails {
            ethernet_device: true,
            ethernet_connected: true,
            ..NetworkDetails::default()
        });
        let rows = MenuView::new(MenuKind::Network).rows(&m);
        assert_eq!(rows.len(), 1);
        assert!(matches!(&rows[0], Row::Item { label, .. } if label == "Ethernet"));
    }

    #[test]
    fn a_new_secured_network_asks_for_its_password() {
        let m = model();
        let mut view = MenuView::new(MenuKind::Network);
        laid(&mut view, &m);
        // Row 4 is "Office" (secured, not known).
        assert_eq!(click(&mut view, &m, 4), (true, None));
        assert!(matches!(view.rows(&m)[5], Row::Password { len: 0 }));

        assert_eq!(view.key(Key::Text("short".into())), (true, None));
        let (_, action) = view.key(Key::Enter);
        assert_eq!(action, None, "too short for WPA");
        view.key(Key::Text("enough".into()));
        let (_, action) = view.key(Key::Enter);
        assert_eq!(
            action,
            Some(Action::Join {
                ssid: "Office".into(),
                password: Some("shortenough".into())
            })
        );
        assert!(matches!(&view.rows(&m)[4], Row::Item { sub: Some(s), .. } if s == "Joining…"));

        view.join_failed("Office".into(), &m);
        assert!(
            matches!(&view.rows(&m)[4], Row::Item { sub: Some(s), .. } if s == "Wrong password")
        );
    }

    #[test]
    fn an_open_network_joins_at_once() {
        let m = model();
        let mut view = MenuView::new(MenuKind::Network);
        laid(&mut view, &m);
        let (_, action) = click(&mut view, &m, 5);
        assert_eq!(
            action,
            Some(Action::Join {
                ssid: "Café guest".into(),
                password: None
            })
        );
    }

    #[test]
    fn the_switch_turns_wifi_off() {
        let m = model();
        let mut view = MenuView::new(MenuKind::Network);
        laid(&mut view, &m);
        assert_eq!(click(&mut view, &m, 0).1, Some(Action::SetWifi(false)));
    }

    #[test]
    fn the_switch_slides_at_once_and_waits_for_network_manager() {
        let m = model();
        let mut view = MenuView::new(MenuKind::Network);
        laid(&mut view, &m);
        let start = Instant::now();
        assert_eq!(view.motion(&m, start).switch_position, 1.);
        let (x, y) = center(&view, 0);
        view.pointer_at(x, y);
        view.press(x, y);
        // Pressed: the knob stretches.
        let pressed = view.motion(&m, start + Duration::from_millis(150));
        assert!(pressed.switch_stretch > 0.9);
        view.release();
        // The model still says on: the click shows anyway, sliding off from the next frame.
        let now = Instant::now();
        view.motion(&m, now);
        let mid = view.motion(&m, now + Duration::from_millis(60));
        assert!(mid.switch_position > 0. && mid.switch_position < 1.);
        assert!(view.moving(now + Duration::from_millis(60)));
        let end = view.motion(&m, now + Duration::from_millis(SWITCH_MS));
        assert!(end.switch_position.abs() < 1e-6);
        assert!(end.switch_stretch < 1e-6);
        // NetworkManager never agrees: after a while the switch shows the truth again.
        let later = now + SWITCH_PENDING + Duration::from_secs(1);
        view.motion(&m, later);
        let back = view.motion(&m, later + Duration::from_millis(SWITCH_MS));
        assert!((back.switch_position - 1.).abs() < 1e-6);
    }

    #[test]
    fn reduce_motion_fades_the_switch() {
        let mut m = model();
        m.appearance.reduce_motion = true;
        let mut view = MenuView::new(MenuKind::Network);
        laid(&mut view, &m);
        click(&mut view, &m, 0);
        let now = Instant::now();
        view.motion(&m, now);
        let motion = view.motion(&m, now + Duration::from_millis(60));
        assert!(motion.reduce);
        // Linear 120 ms, no stretch.
        assert!((motion.switch_position - 0.5).abs() < 0.1);
        assert_eq!(motion.switch_stretch, 0.);
        let knobs = layout(&view.rows, &motion, (&m.look, &view.fits), 1., (MENU_WIDTH, 300), measure(1.), |_| 0.)
            .placed
            .iter()
            .filter(|p| matches!(p.piece, Piece::Shape { width, height, .. } if width == 14. && height == 14.))
            .count();
        assert_eq!(knobs, 2, "one fading out, one fading in");
    }

    #[test]
    fn new_networks_fade_in() {
        let mut m = model();
        let mut view = MenuView::new(MenuKind::Network);
        laid(&mut view, &m);
        let now = Instant::now();
        assert!(view.motion(&m, now).row_alpha.iter().all(|a| *a == 1.));
        m.network_details
            .as_mut()
            .unwrap()
            .networks
            .push(WifiNetwork {
                ssid: "Library".into(),
                strength: 30,
                secured: false,
                connected: false,
                known: false,
            });
        view.rows = view.rows(&m);
        let now = Instant::now();
        let motion = view.motion(&m, now);
        let i = view
            .rows
            .iter()
            .position(|r| r.key() == "item Library")
            .unwrap();
        assert!(motion.row_alpha[i] < 0.1);
        assert!(
            motion
                .row_alpha
                .iter()
                .enumerate()
                .all(|(j, a)| j == i || *a == 1.)
        );
        let later = view.motion(&m, now + Duration::from_millis(ROW_FADE_MS));
        assert!(later.row_alpha.iter().all(|a| *a == 1.));
    }

    #[test]
    fn dragging_the_slider_sets_the_volume() {
        let m = model();
        let mut view = MenuView::new(MenuKind::Sound);
        let laid = laid(&mut view, &m);
        let place = laid.slider.unwrap();
        let r = place.line;
        let y = f64::from(r.y + r.h / 2);
        // At the far right: 100%.
        let (_, action) = view.press(f64::from(r.x + r.w - 1), y);
        assert_eq!(action, Some(Action::SetVolume(1.)));
        let (_, action) = view.pointer_at(f64::from(r.x + r.w / 2), y);
        assert!(matches!(action, Some(Action::SetVolume(v)) if (v - 0.5).abs() < 0.01));
        assert_eq!(view.release(), (true, None));
        // The speaker at the start mutes.
        let x = f64::from(place.icon.x + place.icon.w / 2);
        view.pointer_at(x, y);
        view.press(x, y);
        assert_eq!(view.release().1, Some(Action::ToggleMute));
    }

    #[test]
    fn slider_knob_stays_on_the_line() {
        for volume in [0., 0.5, 1.] {
            let mut m = model();
            m.sound = Some(Sound {
                volume,
                muted: false,
            });
            let mut view = MenuView::new(MenuKind::Sound);
            let laid = laid(&mut view, &m);
            let r = laid.slider.unwrap().line;
            let knob = laid
                .placed
                .iter()
                .find(|p| matches!(p.piece, Piece::Shape { shadow: true, .. }))
                .unwrap();
            let shadow = paint::shadow_margin(1.);
            assert!(knob.x + shadow >= r.x, "{volume}");
            assert!(knob.x + shadow + KNOB_WIDTH as i32 <= r.x + r.w, "{volume}");
        }
    }

    #[test]
    fn outputs_switch() {
        let m = model();
        let mut view = MenuView::new(MenuKind::Sound);
        laid(&mut view, &m);
        // Rows: head, slider, sep, label, Speakers, Headphones.
        assert_eq!(
            click(&mut view, &m, 5).1,
            Some(Action::SetOutput("phones".into()))
        );
    }

    #[test]
    fn battery_times_read_naturally() {
        let b = |charging, full, seconds_left| Battery {
            percent: 42.,
            charging,
            full,
            seconds_left,
        };
        assert_eq!(
            time_left(b(false, false, Some(7800))),
            "About 2 h 10 min left"
        );
        assert_eq!(
            time_left(b(true, false, Some(2400))),
            "Charging, full in 40 min"
        );
        assert_eq!(time_left(b(false, true, None)), "Fully charged");
        assert_eq!(time_left(b(false, false, None)), "Estimating time left…");
    }

    #[test]
    fn escape_closes() {
        let mut view = MenuView::new(MenuKind::Notifications);
        assert_eq!(view.key(Key::Escape), (false, Some(Action::Close)));
    }
}
