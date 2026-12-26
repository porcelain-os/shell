//! What every click and key in the window does.

use std::cell::RefCell;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::os::fd::AsFd as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::Duration;

use anyhow::Context as _;
use porcelain_files_engine::{self as engine, Entry, Fault, Kind};
use porcelain_ui::config;
use rustix::event::{PollFd, PollFlags, poll};
use rustix::fs::{Access, access};
use slint::{
    CloseRequestResponse, ComponentHandle, Model as _, ModelRc, RenderingState, SharedString,
    Timer, VecModel, Weak,
};

use super::kept::Kept;
use super::kinds::{Sorter, stem};
use super::{Answer, Question, Raw, What, parent};
use crate::looks::Looks;
use crate::model::Rows;
use crate::pane::{Pane, Place};
use crate::places::{self, Spot};
use crate::window::Likes;
use crate::{sudo, ui, words};

/// niri has a rule for it, and the dock leaves it out: it belongs to the program that asked.
const APP_ID: &str = "porcelain-file-window";
/// A folder nearly always comes sooner; then the window never shows an empty one first.
const SOON: Duration = Duration::from_millis(60); // not a design value
/// Letters typed within this time belong to one name.
const TYPING: Duration = Duration::from_millis(900); // not a design value

type Then = Box<dyn FnOnce(&Rc<App>, i32, SharedString)>;

struct Open {
    pane: Pane,
    rows: Rc<Rows>,
}

/// What can be done in a folder.
#[derive(Clone, Copy, Default)]
struct Room {
    read_only: bool,
    /// Its disk doesn't take all letters in names.
    fewer_names: bool,
}

impl Room {
    fn of(folder: &Path) -> Self {
        let may = Access::WRITE_OK | Access::EXEC_OK;
        Self {
            read_only: access(folder, may).is_err(),
            fewer_names: engine::holds_fewer_names(folder),
        }
    }

    fn takes(self, name: &str) -> bool {
        let fits = engine::check_name(name.as_ref()).is_ok() && !name.trim().is_empty();
        let odd = |letter: char| letter.is_control() || r#""*:<>?\|"#.contains(letter);
        fits && !(self.fewer_names && (name.contains(odd) || name.ends_with([' ', '.'])))
    }
}

/// What other threads found out.
enum Told {
    Room(PathBuf, Room),
    /// Which of these names are taken there, and whether by a folder.
    Taken(PathBuf, Vec<OsString>, io::Result<Vec<(OsString, bool)>>),
    Made(String, Result<PathBuf, Fault>),
}

struct State {
    likes: Likes,
    question: Question,
    spots: Vec<Spot>,
    open: Option<Open>,
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
    room: Room,
    asking: Option<(i32, Then)>,
    /// It looks whether something is there already.
    looks_up: bool,
    /// Chosen as soon as it is there.
    wanted: Option<OsString>,
    typed: String,
    answer: Option<Answer>,
}

pub struct App {
    window: Weak<ui::PickWindow>,
    me: std::rc::Weak<App>,
    state: RefCell<State>,
    looks: Rc<Looks>,
    sorter: Rc<Sorter>,
    extras: Rc<VecModel<ui::Extra>>,
    tell: Sender<Told>,
    told: Receiver<Told>,
    typing: Timer,
}

/// An open window.
pub struct Pick {
    pub window: ui::PickWindow,
    app: Rc<App>,
}

impl Pick {
    /// What the person decided. None if they didn't yet, or thought better of it.
    pub fn answer(&self) -> Option<Answer> {
        self.app.state.borrow().answer.clone()
    }

    /// For tests: whether it still waits for a folder, or for something it asked for.
    pub fn waits(&self) -> bool {
        let state = self.app.state.borrow();
        let open = state.open.as_ref();
        state.looks_up || open.is_some_and(|open| open.rows.shown().reading)
    }
}

pub fn run(question: Question) -> anyhow::Result<Option<Answer>> {
    let parent = question.parent.clone();
    let pick = open(question)?;
    slint::set_xdg_app_id(APP_ID)?;
    watch(&pick.window)?;
    let belongs = Rc::new(RefCell::new(None));
    let theirs = belongs.clone();
    let weak = pick.window.as_weak();
    let mut shown = false;
    pick.window
        .window()
        .set_rendering_notifier(move |state, _| match state {
            RenderingState::RenderingSetup if !parent.is_empty() => {
                let Some(window) = weak.upgrade() else { return };
                match parent::belong(window.window(), &parent) {
                    Ok(parent) => *theirs.borrow_mut() = Some(parent),
                    Err(err) => log::warn!("it opens on its own: {err:#}"),
                }
            }
            RenderingState::AfterRendering if !shown => {
                shown = true;
                super::is_shown();
            }
            _ => {}
        })
        .map_err(|err| anyhow::anyhow!("can't see when it is shown: {err:?}"))?;
    pick.window.run().context("the window stopped")?;
    drop(belongs.take());
    Ok(pick.answer())
}

/// The window, not shown yet.
pub fn open(question: Question) -> anyhow::Result<Pick> {
    // Whatever Files does: this only shows what the person may see by themselves.
    sudo::leave_out();
    let window = ui::PickWindow::new().context("can't open a window")?;
    connect_kit(&window);
    show_settings(&window);
    let (likes, kept) = (Likes::load(), Kept::load());
    let view = kept.view(likes.view);
    let folder = start(&question, &kept);
    let (tell, told) = channel();
    let app = Rc::new_cyclic(|me| App {
        window: window.as_weak(),
        me: me.clone(),
        state: RefCell::new(State {
            likes,
            spots: Vec::new(),
            open: None,
            back: Vec::new(),
            forward: Vec::new(),
            room: Room::default(),
            asking: None,
            looks_up: false,
            wanted: None,
            typed: String::new(),
            answer: None,
            question,
        }),
        looks: Rc::new(Looks::new(teller(window.as_weak()))),
        sorter: Rc::new(Sorter::new(teller(window.as_weak()))),
        extras: Rc::default(),
        tell,
        told,
        typing: Timer::default(),
    });
    app.looks.endings.set(likes.endings);
    app.looks.picture.set(likes.picture.into());
    app.looks.on.set(view == 0);
    window.set_view(view);
    window.set_compact(likes.compact);
    window.set_picture(likes.picture as f32);
    window.set_sort_by(likes.sort_by);
    window.set_down(likes.down);
    window.set_extras(app.extras.clone().into());
    connect(&window, &app);
    app.show_question();
    app.show_places();
    app.open_at(folder, None);
    app.hold();
    Ok(Pick { window, app })
}

/// Where the program wants it, or where it was last.
fn start(question: &Question, kept: &Kept) -> PathBuf {
    let home = places::home();
    let named = question.folder.as_ref().map(|raw| raw.0.clone());
    let last = kept.folder(&question.app).map(Path::to_path_buf);
    let documents = places::all(&[]).into_iter().find_map(|spot| {
        let is_it = spot.name == "Documents";
        spot.place.folder().filter(|_| is_it).map(Path::to_path_buf)
    });
    let mut all = [named, last, documents].into_iter().flatten();
    all.find(|folder| folder.is_dir()).unwrap_or(home)
}

/// What the design kit draws by itself: icons, glows, edges, menus' glass.
fn connect_kit(window: &ui::PickWindow) {
    use ui::{Art, Theme};
    porcelain_kit::connect!(window);
}

/// Calls `news` in the window, from any thread.
fn teller(weak: Weak<ui::PickWindow>) -> impl Fn() + Send + Clone + 'static {
    move || {
        let _ = weak.upgrade_in_event_loop(|window| window.invoke_news());
    }
}

fn show_settings(window: &ui::PickWindow) {
    // A broken file is probably halfway through an edit; the next save brings a new try.
    let Some(appearance) = config::appearance() else {
        return;
    };
    let theme = window.global::<ui::Theme>();
    theme.set_reduce_motion(appearance.reduce_motion);
    theme.set_dark(appearance.dark_mode);
    theme.set_solid(appearance.reduce_transparency);
}

/// Follows the settings, and which disks are in. The thread sleeps until the system says that
/// something changed; nothing polls.
fn watch(window: &ui::PickWindow) -> anyhow::Result<()> {
    let settings = config::Watcher::new().context("can't watch the settings folder")?;
    let disks = fs::File::open("/proc/self/mountinfo").context("can't watch the disks")?;
    let weak = window.as_weak();
    thread::Builder::new()
        .name("pick-watch".into())
        .spawn(move || {
            loop {
                let mut changed = [
                    PollFd::from_borrowed_fd(settings.as_fd(), PollFlags::IN),
                    PollFd::from_borrowed_fd(disks.as_fd(), PollFlags::PRI),
                ];
                match poll(&mut changed, None) {
                    Ok(_) => {}
                    Err(rustix::io::Errno::INTR) => continue,
                    Err(err) => return log::warn!("can't wait for changes: {err}"),
                }
                settings.drain();
                let told = weak.upgrade_in_event_loop(|window| {
                    window.invoke_settings_changed();
                    window.invoke_disks_changed();
                });
                if told.is_err() {
                    return;
                }
            }
        })?;
    Ok(())
}

fn connect(window: &ui::PickWindow, app: &Rc<App>) {
    /// Wraps what a callback does.
    macro_rules! on {
        ($callback:ident, |$app:ident $(, $arg:ident)*| $body:expr) => {{
            let weak = Rc::downgrade(app);
            window.$callback(move |$($arg),*| {
                let Some($app) = weak.upgrade() else { return Default::default() };
                $body
            });
        }};
    }
    on!(on_went, |app, i| {
        let place = app.state.borrow().spots.get(i as usize).cloned();
        if let Some(Place::Folder(path)) = place.map(|spot| spot.place) {
            app.go(path);
        }
    });
    on!(on_stepped, |app, i| {
        let way = places::way(&app.state.borrow().spots, &Place::Folder(app.here()));
        if let Some((_, Place::Folder(path))) = way.into_iter().nth(i as usize) {
            app.go(path);
        }
    });
    on!(on_viewed, |app, view| app.view(view));
    on!(on_sorted, |app, by, down| app.sort(by, down));
    on!(on_path_typed, |app, text| app.go_to(&text));
    on!(on_clicked, |app, i, more, range| app
        .clicked(i as usize, more, range));
    on!(on_opened, |app, i| app.opened(i as usize));
    on!(on_boxed, |app, across, from_x, to_x, from_y, to_y, more| {
        app.boxed(across, (from_x, to_x), (from_y, to_y), more)
    });
    on!(on_nothing, |app| {
        app.rows().choose([]);
        app.show_state();
    });
    on!(on_everything, |app| if app.takes_several() {
        app.rows().choose_all();
        app.tidy();
    });
    on!(on_typed, |app, text| app.typed(&text));
    on!(on_act, |app, what| app.act(&what));
    on!(on_named, |app, _name| app.show_state());
    on!(on_kind_picked, |app, i| {
        app.state.borrow_mut().question.kind = i as usize;
        app.fade();
    });
    on!(on_extra_picked, |app, i, choice| app
        .extra(i as usize, |extra| extra.current = choice));
    on!(on_extra_turned, |app, i, on| app
        .extra(i as usize, |extra| extra.on = on));
    on!(on_accepted, |app| app.accept());
    on!(on_cancelled, |app| app.end());
    on!(on_news, |app| app.news());
    on!(on_settings_changed, |app| show_settings(&app.window()));
    on!(on_disks_changed, |app| {
        app.show_places();
        app.show_where();
    });
    let weak = Rc::downgrade(app);
    let dialogs = window.global::<ui::Dialogs>();
    dialogs.on_answered(move |ticket, button, words| {
        let Some(app) = weak.upgrade() else { return };
        let asking = app.state.borrow_mut().asking.take();
        if let Some((_, then)) = asking.filter(|(mine, _)| *mine == ticket) {
            // The question closes first, so that a next one gets the keyboard.
            Timer::single_shot(Duration::ZERO, move || then(&app, button, words));
        }
    });
    window
        .window()
        .on_close_requested(|| CloseRequestResponse::HideWindow);
}

impl App {
    fn window(&self) -> ui::PickWindow {
        self.window.upgrade().expect("the window is there")
    }

    fn rows(&self) -> Rc<Rows> {
        let state = self.state.borrow();
        state.open.as_ref().expect("a folder is open").rows.clone()
    }

    fn here(&self) -> PathBuf {
        let state = self.state.borrow();
        let open = state.open.as_ref();
        let folder = open.and_then(|open| open.pane.place.folder());
        folder.unwrap_or(Path::new("/")).to_path_buf()
    }

    fn what(&self) -> What {
        self.state.borrow().question.what.clone()
    }

    fn wants_folders(&self) -> bool {
        matches!(self.what(), What::Folders { .. })
    }

    fn takes_several(&self) -> bool {
        let (What::Files { several } | What::Folders { several }) = self.what() else {
            return false;
        };
        several
    }

    fn saves(&self) -> bool {
        matches!(self.what(), What::Save { .. } | What::SaveAll { .. })
    }

    // ---- What is shown

    fn show_question(&self) {
        let window = self.window();
        let state = self.state.borrow();
        let question = &state.question;
        let (saves, usual) = match question.what {
            What::Save { .. } | What::SaveAll { .. } => (true, "Save"),
            _ => (false, "Open"),
        };
        let or = |text: &str| SharedString::from(if text.is_empty() { usual } else { text });
        window.set_name(or(&question.title));
        window.set_yes(or(&question.yes));
        window.set_saves(saves);
        if let What::Save { name } = &question.what {
            window.set_names(true);
            window.set_file_name(name.as_str().into());
        }
        // With only one there is nothing to choose.
        if question.types.len() > 1 {
            let names = question.types.iter().map(|one| one.name.as_str().into());
            let names: Vec<SharedString> = names.collect();
            window.set_kinds(ModelRc::new(VecModel::from(names)));
            window.set_kind(question.kind as i32);
        }
        let extras = question.extras.iter().map(|extra| {
            let names = extra.choices.iter().map(|(_, name)| name.as_str().into());
            let names: Vec<SharedString> = names.collect();
            let now = extra.choices.iter().position(|(id, _)| *id == extra.now);
            ui::Extra {
                name: extra.name.as_str().into(),
                choices: ModelRc::new(VecModel::from(names)),
                current: now.unwrap_or(0) as i32,
                on: extra.now == "true",
            }
        });
        self.extras.set_vec(extras.collect::<Vec<_>>());
    }

    fn extra(&self, at: usize, change: impl FnOnce(&mut ui::Extra)) {
        if let Some(mut extra) = self.extras.row_data(at) {
            change(&mut extra);
            self.extras.set_row_data(at, extra);
        }
    }

    fn show_places(&self) {
        let mut rows = Vec::new();
        // The heading over the disks takes a row, too: the rows and spots have the same places.
        let mut spots: Vec<Spot> = Vec::new();
        for spot in places::all(&[]) {
            if spot.place == Place::Trash {
                continue;
            }
            if spot.is_disk && !spots.iter().any(|spot| spot.is_disk) {
                rows.push(ui::Choice {
                    text: "Disks".into(),
                    heading: true,
                    ..Default::default()
                });
                // Never picked, and never around anything.
                spots.push(Spot {
                    icon: "",
                    name: String::new(),
                    place: Place::Folder(PathBuf::new()),
                    is_disk: false,
                    stick: None,
                    device: None,
                });
            }
            rows.push(ui::Choice {
                icon: spot.icon.into(),
                text: spot.name.as_str().into(),
                ..Default::default()
            });
            spots.push(spot);
        }
        self.state.borrow_mut().spots = spots;
        self.window().set_places(ModelRc::new(VecModel::from(rows)));
    }

    /// The way there, and the place on the left.
    fn show_where(&self) {
        let here = Place::Folder(self.here());
        let window = self.window();
        let state = self.state.borrow();
        let way = places::way(&state.spots, &here);
        let names: Vec<SharedString> = way.iter().map(|(name, _)| name.into()).collect();
        window.set_path(ModelRc::new(VecModel::from(names)));
        window.set_place(places::around(&state.spots, &here).map_or(-1, |i| i as i32));
        let folder = here.folder().unwrap_or(Path::new(""));
        window.set_folder(folder.to_string_lossy().as_ref().into());
        window.set_can_back(!state.back.is_empty());
        window.set_can_forward(!state.forward.is_empty());
    }

    /// How many are chosen, whether it can go on, and what to show instead of files.
    fn show_state(&self) {
        let window = self.window();
        let rows = self.rows();
        let chosen = rows.chosen_count();
        window.set_chosen(chosen as i32);
        let shown = rows.shown();
        let (icon, title) = match (&shown.ended, shown.len()) {
            (Some(fault), _) => ("alert-circle", fault.to_string()),
            (None, 0) if !shown.reading => ("folder", "Empty".into()),
            _ => ("", String::new()),
        };
        window.set_state_icon(icon.into());
        window.set_state_title(title.into());
        let is_there = shown.ended.is_none();
        drop(shown);
        let state = self.state.borrow();
        let read_only = state.room.read_only && is_there;
        let name = window.get_file_name();
        let good_name = state.room.takes(&name);
        let count = |count: usize, what: &str| match count {
            0 | 1 => String::new(),
            _ => format!("{count} {what}"),
        };
        let (ready, note) = match &state.question.what {
            What::Files { .. } => (chosen > 0, count(chosen, "files")),
            What::Folders { .. } => (is_there, count(chosen, "folders")),
            _ if read_only => (false, "Read only".into()),
            What::Save { .. } if name.is_empty() || good_name => {
                (is_there && !name.is_empty(), String::new())
            }
            What::Save { .. } => (false, Fault::BadName.to_string()),
            What::SaveAll { names } => {
                let one = names.first().filter(|_| names.len() == 1);
                let one = one.map(|raw| raw.0.to_string_lossy().into_owned());
                (is_there, one.unwrap_or_else(|| count(names.len(), "files")))
            }
        };
        window.set_wrong_name(!name.is_empty() && !good_name);
        window.set_ready(ready && !state.looks_up);
        window.set_note(note.into());
        let makes = !matches!(state.question.what, What::Files { .. });
        window.set_makes_folders(makes && is_there && !read_only);
    }

    /// Which of the files here can't be chosen: other kinds, and what isn't a file at all.
    fn fade(&self) {
        let (folders, here) = (self.wants_folders(), self.here());
        let sorter = self.sorter.clone();
        let only = {
            let question = &self.state.borrow().question;
            question.types.get(question.kind).cloned()
        };
        self.rows()
            .fade(Some(Rc::new(move |entry: &Entry| match entry.kind {
                Kind::Folder | Kind::FolderLink => false,
                Kind::BrokenLink | Kind::Other => true,
                Kind::File | Kind::FileLink => {
                    let meant = |only| sorter.is_meant(only, &here, entry);
                    folders || !only.as_ref().is_none_or(meant)
                }
            })));
        self.show_state();
    }

    /// Of several, only what was asked for stays chosen.
    fn tidy(&self) {
        let rows = self.rows();
        rows.keep(|entry| !rows.is_off(entry));
        if rows.chosen_count() > 1 && !self.wants_folders() {
            rows.keep(|entry| !entry.kind.is_folder());
        }
        self.show_state();
    }

    // ---- Going somewhere

    fn go(&self, to: PathBuf) {
        self.go_quietly(to);
        self.window().invoke_hold();
    }

    /// Without giving the keyboard to the files.
    fn go_quietly(&self, to: PathBuf) {
        let here = self.here();
        if here == to {
            return;
        }
        {
            let mut state = self.state.borrow_mut();
            state.back.push(here.clone());
            state.forward.clear();
        }
        self.open_from(to, &here);
    }

    /// Coming back, the folder one comes from is where one is.
    fn open_from(&self, to: PathBuf, from: &Path) {
        let inner = from.strip_prefix(&to).ok();
        let inner = inner.and_then(|inner| inner.components().next());
        self.open_at(to, inner.map(|inner| inner.as_os_str().to_owned()));
    }

    fn open_at(&self, folder: PathBuf, chosen: Option<OsString>) {
        let window = self.window();
        let place = Place::Folder(folder.clone());
        let likes = self.state.borrow().likes;
        let pane = Pane::open(place.clone(), likes.order(), likes.hidden, self.teller());
        let rows = Rc::new(Rows::new(place, self.looks.clone(), self.teller()));
        pane.wait(SOON);
        if let Some(shown) = pane.take() {
            rows.show(shown);
        }
        let start = chosen.as_deref();
        let start = start.and_then(|name| rows.shown().find(name));
        // A chosen folder would be the answer, where folders are asked for.
        let chooses = start.is_some() && !self.wants_folders();
        rows.choose(chosen.clone().filter(|_| chooses));
        let start = start.map_or(-1, |start| start as i32);
        window.set_start(start);
        window.set_current(start);
        window.set_files(ModelRc::from(rows.clone()));
        {
            let mut state = self.state.borrow_mut();
            // In a big folder it can come later.
            state.wanted = chosen.filter(|_| start < 0);
            state.open = Some(Open { pane, rows });
        }
        let (tell, wake) = (self.tell.clone(), self.teller());
        thread::spawn(move || {
            let room = Room::of(&folder);
            let _ = tell.send(Told::Room(folder, room));
            wake();
        });
        self.show_where();
        self.fade();
    }

    /// Gives the keyboard to where the person most likely goes on.
    fn hold(&self) {
        let window = self.window();
        if window.get_names() {
            window.invoke_choose_name(stem(&window.get_file_name()) as i32);
        } else {
            window.invoke_hold();
        }
    }

    /// A path that someone typed. Says whether there is such a place.
    fn go_to(&self, text: &str) -> bool {
        let text = text.trim();
        if text.is_empty() {
            return false;
        }
        let path = match text.strip_prefix('~') {
            Some("") => places::home(),
            Some(rest) if rest.starts_with('/') => places::home().join(&rest[1..]),
            _ => self.here().join(text),
        };
        if let Ok(folder) = fs::canonicalize(&path)
            && folder.is_dir()
        {
            self.go(folder);
            return true;
        }
        let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
            return false;
        };
        let Ok(folder) = fs::canonicalize(folder) else {
            return false;
        };
        let is_there = path.exists();
        // To save something it doesn't have to be there yet.
        if !folder.is_dir() || !(is_there || self.window().get_names()) {
            return false;
        }
        let name = name.to_owned();
        if self.window().get_names() {
            self.set_name(&name.to_string_lossy());
        }
        let here = self.here();
        if here != folder {
            let mut state = self.state.borrow_mut();
            state.back.push(here);
            state.forward.clear();
        }
        self.open_at(folder, is_there.then_some(name));
        true
    }

    fn act(self: &Rc<Self>, what: &str) {
        match what {
            "up" => {
                if let Some(up) = self.here().parent() {
                    self.go(up.to_path_buf());
                }
            }
            "back" | "forward" => {
                let here = self.here();
                let to = {
                    let mut state = self.state.borrow_mut();
                    let state = &mut *state;
                    let (from, other) = match what {
                        "back" => (&mut state.back, &mut state.forward),
                        _ => (&mut state.forward, &mut state.back),
                    };
                    let to = from.pop();
                    if to.is_some() {
                        other.push(here.clone());
                    }
                    to
                };
                if let Some(to) = to {
                    self.open_from(to, &here);
                    self.window().invoke_hold();
                }
            }
            "open" => {
                if let Ok(row) = usize::try_from(self.window().get_current()) {
                    self.opened(row);
                }
            }
            "again" => {
                if let Some(open) = &mut self.state.borrow_mut().open {
                    open.pane.again();
                }
            }
            // Only for this window. Files is where it's set.
            "hidden" => {
                let mut state = self.state.borrow_mut();
                state.likes.hidden = !state.likes.hidden;
                let on = state.likes.hidden;
                if let Some(open) = &state.open {
                    open.pane.show_hidden(on);
                }
            }
            "new-folder" if self.window().get_makes_folders() => {
                self.ask_folder(String::new(), "");
            }
            _ => {}
        }
    }

    fn view(&self, view: i32) {
        let window = self.window();
        if window.get_view() == view {
            return;
        }
        window.set_view(view);
        self.looks.on.set(view == 0);
        self.rows().look_again();
        Kept::keep_view(view);
        window.invoke_hold();
    }

    fn sort(&self, by: i32, down: bool) {
        let mut state = self.state.borrow_mut();
        (state.likes.sort_by, state.likes.down) = (by, down);
        let order = state.likes.order();
        if let Some(open) = &state.open {
            open.pane.sort(order);
        }
    }

    // ---- Choosing

    fn clicked(&self, row: usize, more: bool, range: bool) {
        let rows = self.rows();
        if row >= rows.row_count() {
            return;
        }
        let (off, name) = {
            let shown = rows.shown();
            let entry = shown.entry(row);
            let name = (!entry.kind.is_folder()).then(|| entry.name.to_string_lossy().into_owned());
            (rows.is_off(entry), name)
        };
        self.state.borrow_mut().wanted = None;
        let several = self.takes_several();
        let (more, range) = (more && several, range && several);
        if !off || range {
            rows.click(row, more, range);
        } else if !more {
            rows.choose([]);
        }
        if let Some(name) = name.filter(|_| !off && self.window().get_names()) {
            self.set_name(&name);
        }
        self.tidy();
    }

    fn boxed(
        &self,
        across: i32,
        (from_x, to_x): (i32, i32),
        (from_y, to_y): (i32, i32),
        more: bool,
    ) {
        if !self.takes_several() {
            return;
        }
        let rows = self.rows();
        let count = rows.row_count() as i32;
        let lines = from_y..=to_y.min(count / across.max(1));
        let all = lines.flat_map(|y| (from_x..=to_x).map(move |x| (y * across + x) as usize));
        rows.boxed(all, more);
        self.tidy();
    }

    fn opened(&self, row: usize) {
        let rows = self.rows();
        if row >= rows.row_count() {
            return;
        }
        let (off, folder) = {
            let shown = rows.shown();
            let entry = shown.entry(row);
            (rows.is_off(entry), entry.kind.is_folder())
        };
        if off {
            return;
        }
        if folder {
            if let Some(path) = rows.path(row) {
                self.go(path);
            }
            return;
        }
        if !rows.is_chosen(row) || self.saves() {
            self.clicked(row, false, false);
        }
        self.accept();
    }

    /// Goes to the file whose name starts like this.
    fn typed(self: &Rc<Self>, text: &str) {
        if text.chars().any(char::is_control) {
            return;
        }
        let text = {
            let mut state = self.state.borrow_mut();
            state.typed.push_str(text);
            state.typed.clone()
        };
        let weak = Rc::downgrade(self);
        self.typing
            .start(slint::TimerMode::SingleShot, TYPING, move || {
                if let Some(app) = weak.upgrade() {
                    app.state.borrow_mut().typed.clear();
                }
            });
        if let Some(row) = self.rows().starting_with(&text) {
            let window = self.window();
            window.set_current(row as i32);
            window.invoke_enter();
        }
    }

    fn set_name(&self, name: &str) {
        self.window().set_file_name(name.into());
        self.show_state();
    }

    // ---- The end

    fn accept(&self) {
        let window = self.window();
        if !window.get_ready() || self.state.borrow().asking.is_some() {
            return;
        }
        let rows = self.rows();
        let names = match self.what() {
            What::Files { .. } => {
                if let &[row] = &rows.chosen_rows()[..]
                    && rows.shown().entry(row).kind.is_folder()
                {
                    if let Some(path) = rows.path(row) {
                        self.go(path);
                    }
                    return;
                }
                return self.answer(rows.chosen_paths());
            }
            What::Folders { .. } => {
                let chosen = rows.chosen_paths();
                return self.answer(match chosen.is_empty() {
                    true => vec![self.here()],
                    false => chosen,
                });
            }
            What::Save { .. } => vec![OsString::from(window.get_file_name().as_str())],
            What::SaveAll { names } => names.into_iter().map(|raw| raw.0.into()).collect(),
        };
        // The program writes over what is there without asking. So we ask, every time.
        self.state.borrow_mut().looks_up = true;
        self.show_state();
        let (here, tell, wake) = (self.here(), self.tell.clone(), self.teller());
        thread::spawn(move || {
            let taken = taken(&here, &names);
            let room = Room::of(&here);
            let _ = tell.send(Told::Room(here.clone(), room));
            let _ = tell.send(Told::Taken(here, names, taken));
            wake();
        });
    }

    fn save_or_ask(
        self: &Rc<Self>,
        folder: PathBuf,
        names: Vec<OsString>,
        taken: io::Result<Vec<(OsString, bool)>>,
    ) {
        self.state.borrow_mut().looks_up = false;
        self.show_state();
        let window = self.window();
        // They went on meanwhile, or it turned out that nothing can be saved there. Nobody looked
        // whether a name that changed since then is taken.
        let renamed = matches!(self.what(), What::Save { .. })
            && names != [OsString::from(window.get_file_name().as_str())];
        if self.here() != folder || renamed || !window.get_ready() {
            return;
        }
        let taken = match taken {
            Ok(taken) => taken,
            Err(error) => {
                return self.tell("It can't be saved here", &Fault::from(error).to_string());
            }
        };
        let all = |names: &[OsString]| names.iter().map(|name| folder.join(name)).collect();
        let Some((first, _)) = taken.first() else {
            return self.answer(all(&names));
        };
        let title = match taken.len() {
            1 => format!("“{}” is already there", first.to_string_lossy()),
            count => format!("{count} files are already there"),
        };
        // A folder is never replaced by a file.
        let is_folder = taken.iter().any(|(_, is_folder)| *is_folder);
        let keeps = names.len() > 1 || matches!(self.what(), What::SaveAll { .. });
        if is_folder && !keeps {
            return self.tell(&title, "It's a folder.");
        }
        let kind = if is_folder { Kind::Folder } else { Kind::File };
        let mut buttons = vec![button("Cancel", false, false)];
        if keeps {
            buttons.push(button("Keep both", is_folder, false));
        }
        if !is_folder {
            buttons.push(button("Replace", false, true));
        }
        let replaces = buttons.len() as i32 - 1;
        let question = ui::Question {
            icon: words::kind(first, kind).0.into(),
            title: title.into(),
            text: "".into(),
            hint: "".into(),
            buttons: ModelRc::new(VecModel::from(buttons)),
        };
        let (kept, whole) = (apart(&folder, &names, &taken), all(&names));
        self.ask(question, "", move |app, button, _| match button {
            0 | -1 => {}
            _ if button == replaces && !is_folder => app.answer(whole),
            _ => app.answer(kept),
        });
    }

    fn answer(&self, files: Vec<PathBuf>) {
        let here = self.here();
        {
            let mut state = self.state.borrow_mut();
            Kept::keep_folder(&state.question.app, &here);
            let extras = state.question.extras.iter().zip(self.extras.iter());
            let extras = extras.map(|(asked, now)| {
                let choice = asked.choices.get(now.current as usize);
                let value = match choice {
                    Some((id, _)) => id.clone(),
                    None => now.on.to_string(),
                };
                (asked.id.clone(), value)
            });
            state.answer = Some(Answer {
                extras: extras.collect(),
                files: files.into_iter().map(Raw).collect(),
                kind: state.question.kind,
            });
        }
        self.end();
    }

    fn end(&self) {
        let _ = self.window().hide();
    }

    // ---- Questions

    fn ask(
        &self,
        question: ui::Question,
        words: &str,
        then: impl FnOnce(&Rc<App>, i32, SharedString) + 'static,
    ) {
        let window = self.window();
        let dialogs = window.global::<ui::Dialogs>();
        let ticket = dialogs.invoke_ask(question, words.into());
        self.state.borrow_mut().asking = Some((ticket, Box::new(then)));
    }

    fn tell(&self, title: &str, text: &str) {
        let question = ui::Question {
            title: title.into(),
            text: text.into(),
            buttons: ModelRc::new(VecModel::from(vec![button("OK", true, false)])),
            ..Default::default()
        };
        self.ask(question, "", |_, _, _| {});
    }

    fn ask_folder(&self, name: String, trouble: &str) {
        let question = ui::Question {
            title: "New folder".into(),
            text: trouble.into(),
            hint: "Name".into(),
            buttons: ModelRc::new(VecModel::from(vec![
                button("Cancel", false, false),
                button("Create", true, false),
            ])),
            ..Default::default()
        };
        self.ask(question, &name, |app, button, words| {
            if button != 1 {
                return;
            }
            let (here, tell, wake) = (app.here(), app.tell.clone(), app.teller());
            thread::spawn(move || {
                let made = engine::new_folder(&here, words.as_str().as_ref());
                let made = made.map(|(path, _)| path);
                let _ = tell.send(Told::Made(words.into(), made));
                wake();
            });
        });
    }

    // ---- News

    fn teller(&self) -> impl Fn() + Send + Clone + 'static {
        teller(self.window.clone())
    }

    fn hear(&self, told: Told) {
        match told {
            Told::Room(folder, room) => {
                if folder == self.here() {
                    self.state.borrow_mut().room = room;
                }
            }
            Told::Taken(folder, names, taken) => {
                if let Some(app) = self.me.upgrade() {
                    app.save_or_ask(folder, names, taken);
                }
            }
            // It was made to be used.
            Told::Made(_, Ok(folder)) => {
                self.go_quietly(folder);
                self.hold();
            }
            Told::Made(name, Err(fault)) => self.ask_folder(name, &fault.to_string()),
        }
    }

    fn news(&self) {
        while let Ok(told) = self.told.try_recv() {
            self.hear(told);
        }
        let rows = self.rows();
        let shown = {
            let state = self.state.borrow();
            state.open.as_ref().and_then(|open| open.pane.take())
        };
        let window = self.window();
        self.looks.scale.set(window.window().scale_factor());
        let came = self.looks.take();
        if !came.is_empty() {
            rows.pictures_came(&came);
        }
        rows.take_counts();
        if self.sorter.take() {
            rows.look_again();
        }
        let mut gone = false;
        if let Some(shown) = shown {
            gone = matches!(shown.ended.as_deref(), Some(Fault::Gone));
            // The one with the keyboard stays the same, wherever it is now.
            let current = usize::try_from(window.get_current()).ok();
            let key = current.filter(|&at| at < rows.row_count());
            let key = key.map(|at| rows.shown().key(at).to_owned());
            let at = key.and_then(|key| shown.find(&key));
            window.set_current(at.map_or(-1, |at| at as i32));
            rows.show(shown);
            self.choose_wanted(&rows);
        }
        if gone {
            // The closest folder that is still there.
            let here = self.here();
            let left = here.ancestors().skip(1).find(|path| path.is_dir());
            let left = left.unwrap_or(Path::new("/"));
            // Not to where a stick was: there is nothing.
            let left = match left.starts_with("/run/media") {
                true => places::home(),
                false => left.to_path_buf(),
            };
            return self.open_at(left, None);
        }
        self.tidy();
    }

    fn choose_wanted(&self, rows: &Rows) {
        let wanted = self.state.borrow().wanted.clone();
        let Some(name) = wanted else { return };
        let Some(row) = rows.shown().find(&name) else {
            return;
        };
        self.state.borrow_mut().wanted = None;
        if !self.wants_folders() {
            rows.choose([name]);
        }
        self.window().set_current(row as i32);
    }
}

fn button(text: &str, main: bool, red: bool) -> ui::DialogButton {
    ui::DialogButton {
        text: text.into(),
        main,
        red,
        off: false,
    }
}

/// Which of these names are taken, and whether by a folder.
fn taken(folder: &Path, names: &[OsString]) -> io::Result<Vec<(OsString, bool)>> {
    // It may be gone itself.
    fs::metadata(folder)?;
    let mut taken = Vec::new();
    for name in names {
        let path = folder.join(name);
        match fs::symlink_metadata(&path) {
            Ok(_) => taken.push((name.clone(), path.is_dir())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(taken)
}

/// Other names for those that are taken, so that all can be there.
fn apart(folder: &Path, names: &[OsString], taken: &[(OsString, bool)]) -> Vec<PathBuf> {
    let mut used: Vec<OsString> = names.to_vec();
    let place = |name: &OsString| {
        if !taken.iter().any(|(one, _)| one == name) {
            return folder.join(name);
        }
        let is_free = |other: &OsStr| {
            fs::symlink_metadata(folder.join(other)).is_err()
                && !used.iter().any(|one| one == other)
        };
        let mut others = engine::numbered(name, false);
        let other = others.find(|other| is_free(other));
        let other = other.expect("the numbers don't end");
        used.push(other.clone());
        folder.join(other)
    };
    names.iter().map(place).collect()
}
