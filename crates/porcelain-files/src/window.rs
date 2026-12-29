//! The Files window: what every click and key does.

use std::cell::{Cell, RefCell};
use std::collections::{HashSet, VecDeque};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::ErrorKind;
use std::os::fd::AsFd as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

use anyhow::Context as _;
use porcelain_disks::{Disks, State as StickState, Trouble, Volume};
use porcelain_files_engine::{
    self as engine, Clash, Control, Count, Done, Fault, History, OnClash, Order, Report, Step,
    Talk, Trashed,
};
use porcelain_files_helper::{self as helper, Refusal, Trouble as Refused, mode};
use porcelain_theme::{desk, file, notice, space};
use porcelain_ui::apps::{self, Picture};
use porcelain_ui::config;
use rustix::event::{PollFd, PollFlags, poll};
use serde::{Deserialize, Serialize};
use slint::platform::{PointerEventButton, WindowEvent};
use slint::{
    CloseRequestResponse, ComponentHandle, LogicalPosition, Model as _, ModelRc, SharedString,
    Timer, VecModel, Weak,
};
use wayland_client::Connection;

use crate::desk::cells::{Cells, Grid};
use crate::drags::{self, Carry, Drags, Over};
use crate::film::fetch::{self, Flathub, Shop};
use crate::film::getter::{Asks, Getter};
use crate::film::{self, is_film};
use crate::held::{self, Held};
use crate::looks::{Finder, Looks};
use crate::model::Rows;
use crate::openers::{self, Openers};
use crate::pane::{self, Pane, Place, Shown};
use crate::pick::parent;
use crate::places::{self, Spot};
use crate::properties::Of;
use crate::sticks::{self, Keeper};
use crate::sudo::{self, Way};
use crate::work::{self, Deed, Talker, Told, Work};
use crate::{ui, words};

/// The app id, which the dock and niri's rules know the window by.
const APP_ID: &str = "porcelain-files";
/// A folder nearly always comes sooner; then the window never shows an empty one first.
const SOON: Duration = Duration::from_millis(60); // not a design value
/// Work that is done sooner isn't shown.
const LONG: Duration = Duration::from_millis(400); // not a design value
/// Letters typed within this time belong to one name.
const TYPING: Duration = Duration::from_millis(900); // not a design value

/// By then the system knows that a stick was pulled out. Its errors come sooner.
const PULLED: Duration = Duration::from_secs(1); // not a design value

const COLUMNS: i32 = 2;

/// How the user likes it, for the next window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Likes {
    /// 0 icons, 1 list, 2 columns.
    pub(crate) view: i32,
    /// 0 the name, or one of the list's columns, counted from 1.
    pub(crate) sort_by: i32,
    pub(crate) down: bool,
    pub(crate) hidden: bool,
    preview: bool,
    /// Names show their endings, like ".jpg".
    pub(crate) endings: bool,
    pub(crate) folders_first: bool,
    pub(crate) compact: bool,
    /// How large the icons are.
    pub(crate) picture: i32,
    /// Turning on sudo mode asks first.
    asks_sudo: bool,
    /// How large the icons are on the desktop: 0, 1 or 2.
    desk_size: i32,
    /// Those of the desktop, which has its own.
    #[serde(skip)]
    desk: bool,
}

impl Default for Likes {
    fn default() -> Self {
        Self {
            view: 0,
            sort_by: 0,
            down: false,
            hidden: false,
            preview: true,
            endings: true,
            folders_first: true,
            compact: false,
            picture: file::PICTURE as i32,
            asks_sudo: true,
            desk_size: 1,
            desk: false,
        }
    }
}

impl Likes {
    pub(crate) fn path() -> PathBuf {
        Self::file("files.json")
    }

    fn file(name: &str) -> PathBuf {
        let state = std::env::var_os("XDG_STATE_HOME").map(PathBuf::from);
        let state = state.filter(|path| path.is_absolute());
        state
            .unwrap_or_else(|| places::home().join(".local/state"))
            .join("porcelain")
            .join(name)
    }

    pub(crate) fn load() -> Self {
        let text = fs::read_to_string(Self::path()).unwrap_or_default();
        let likes: Self = serde_json::from_str(&text).unwrap_or_default();
        Self {
            view: likes.view.clamp(0, COLUMNS),
            sort_by: likes.sort_by.clamp(0, 3),
            picture: likes
                .picture
                .clamp(file::ICON_SMALLEST as i32, file::ICON_LARGEST as i32),
            ..likes
        }
    }

    /// The desktop is always icons of one size. It has an order of its own, and shows names as
    /// Files does.
    fn of_desktop() -> Self {
        let text = fs::read_to_string(Self::file("desktop.json")).unwrap_or_default();
        let likes: Self = serde_json::from_str(&text).unwrap_or_default();
        Self {
            sort_by: likes.sort_by.clamp(0, 3),
            down: likes.down,
            desk_size: likes.desk_size.clamp(0, 2),
            preview: false,
            endings: Self::load().endings,
            desk: true,
            ..Self::default()
        }
    }

    fn save(&self) {
        let path = match self.desk {
            true => Self::file("desktop.json"),
            false => Self::path(),
        };
        let write = || -> anyhow::Result<()> {
            fs::create_dir_all(path.parent().context("a folder")?)?;
            let new = path.with_extension("json.new");
            fs::write(&new, serde_json::to_string(self)?)?;
            Ok(fs::rename(&new, &path)?)
        };
        if let Err(err) = write() {
            log::warn!("can't write the settings of the view: {err:#}");
        }
    }

    /// How large the pictures are.
    fn picture(&self) -> f64 {
        let picture = f64::from(self.picture);
        match self.desk {
            true => picture * DESK_ICONS[self.desk_size as usize] / desk::ICON,
            false => picture,
        }
    }

    pub(crate) fn order(&self) -> Order {
        Order {
            by: pane::by(self.sort_by),
            down: self.down,
            folders_first: self.folders_first,
        }
    }
}

/// The icons of the desktop, and the file that says where everything is on it.
const DESK_ICONS: [f64; 3] = [desk::ICON_SMALL, desk::ICON, desk::ICON_LARGE];
const PLACES: &str = "desktop-places.json";

struct Open {
    pane: Pane,
    rows: Rc<Rows>,
}

impl Open {
    fn folder(&self) -> Option<&Path> {
        self.pane.place.folder()
    }
}

/// What an entry in the menu does, or a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    Open,
    Cut,
    Copy,
    Paste,
    Rename,
    Trash,
    NewFolder,
    NewWindow,
    Properties,
    Hidden,
    Undo,
    Redo,
    Up,
    Back,
    Forward,
    Again,
    PutBack,
    Delete,
    EmptyTrash,
    Everything,
    Close,
    // For the stick that the menu is about.
    OpenStick,
    Eject,
    Format,
    Disks,
    DiskProperties,
    // For the desktop.
    SortBy,
    IconSize,
    Wallpaper,
    Terminal,
}

impl Act {
    fn from_key(what: &str) -> Option<Self> {
        Some(match what {
            "copy" => Act::Copy,
            "cut" => Act::Cut,
            "paste" => Act::Paste,
            "rename" => Act::Rename,
            "trash" => Act::Trash,
            "new-folder" => Act::NewFolder,
            "new-window" => Act::NewWindow,
            "properties" => Act::Properties,
            "hidden" => Act::Hidden,
            "open" => Act::Open,
            "delete" => Act::Delete,
            "undo" => Act::Undo,
            "redo" => Act::Redo,
            "up" => Act::Up,
            "back" => Act::Back,
            "forward" => Act::Forward,
            "again" => Act::Again,
            "everything" => Act::Everything,
            "close" => Act::Close,
            _ => return None,
        })
    }
}

type Then = Box<dyn FnOnce(&Rc<App>, i32, SharedString)>;

/// A question that waits for its turn. There is room for one at a time.
struct Ask {
    question: ui::Question,
    words: String,
    then: Then,
}

/// What the preview is about.
struct Known {
    paths: Vec<PathBuf>,
    /// If one of these changes, it isn't the same anymore.
    entries: Vec<(i64, u64)>,
    facts: Vec<(&'static str, Option<String>)>,
    finder: Option<Finder>,
}

struct State {
    likes: Likes,
    spots: Vec<Spot>,
    /// All that are in.
    sticks: Vec<Volume>,
    keeper: Arc<dyn Keeper>,
    /// Those that are being opened or let go.
    waiting: Vec<Volume>,
    /// One, or in columns one after the other.
    open: Vec<Open>,
    back: Vec<Place>,
    forward: Vec<Place>,
    /// Which column the dragged files are from, and which one the mouse has.
    dragged: usize,
    grabbed: usize,
    /// Files that the system carries over this window, and whether they can be moved.
    guests: Option<(Vec<PathBuf>, bool)>,
    /// For the desktop: its cells, where everything is in them, and how many there are.
    cells: Cells,
    at: Vec<usize>,
    grid: Option<Grid>,
    works: Vec<Work>,
    /// For tests: new work waits before its first step.
    holds: bool,
    next: u64,
    asks: VecDeque<Ask>,
    asking: Option<(i32, Then)>,
    /// The file that waits for an app to be picked, and those there are.
    opening: Option<(PathBuf, Openers)>,
    /// These are chosen as soon as they are there.
    wanted: Option<(PathBuf, Vec<OsString>)>,
    menu: (i32, Vec<Option<Act>>),
    /// What was clicked on the left, if the menu is about that.
    menu_spot: Option<Spot>,
    preview: Option<Known>,
    typed: String,
    closing: bool,
    /// Someone is asked for the password.
    asks_password: Option<Control>,
}

/// The window that asks for the decoder.
#[derive(Clone)]
struct Asking {
    window: Weak<ui::FilesWindow>,
    tell: Sender<Told>,
}

impl Asks for Asking {
    fn show(&self, step: ui::GetterStep, text: String, part: f32) {
        if let Some(window) = self.window.upgrade() {
            window.set_getter_step(step);
            window.set_getter_text(text.into());
            window.set_getter_part(part);
            window.invoke_show_getter();
        }
    }
    fn hide(&self) {
        if let Some(window) = self.window.upgrade() {
            window.invoke_hide_getter();
        }
    }
    fn tell(&self, run: u64, step: fetch::Step) {
        let _ = self.tell.send(Told::Getter(run, step));
        teller(self.window.clone())();
    }
}

pub struct App {
    window: Weak<ui::FilesWindow>,
    /// For what goes on after a callback, like a question.
    me: std::rc::Weak<App>,
    state: RefCell<State>,
    shelves: Rc<VecModel<ui::Shelf>>,
    looks: Rc<Looks>,
    works: Rc<VecModel<ui::Work>>,
    history: Arc<Mutex<History>>,
    /// One undoes after the other.
    undoing: Arc<Mutex<()>>,
    deleting: Deleting,
    /// The decoder for videos.
    getter: RefCell<Rc<Getter<Asking>>>,
    tell: Sender<Told>,
    told: Receiver<Told>,
    typing: Timer,
    /// The message with "Undo" in it, and whether something else was done since.
    toast: Cell<Option<i32>>,
    /// What the system says about files that are dragged between windows.
    over: Arc<Mutex<VecDeque<Over>>>,
    drags: RefCell<Option<Drags>>,
}

/// An open window.
pub struct Files {
    pub window: ui::FilesWindow,
    pub app: Rc<App>,
}

pub fn run(folder: Option<PathBuf>) -> anyhow::Result<()> {
    let here = mode::enter();
    let files = open(folder)?;
    slint::set_xdg_app_id(APP_ID)?;
    watch(&files.window)?;
    files
        .app
        .offer_sudo(here.as_ref().is_ok_and(|here| here.first));
    files.app.follow_sticks()?;
    // What a power cut left half copied, or half deleted.
    files.app.clean_up();
    let later = files.app.clone();
    parent::when_open(&files.window, move |_, connection| {
        later.follow_drags(connection);
    });
    files.window.run().context("the window stopped")?;
    // Before the window's connection.
    files.app.drags.take();
    // It needs no window for that, and nobody has to wait for it.
    files.app.deleting.wait();
    Ok(())
}

/// How many threads still delete something.
#[derive(Clone, Default)]
struct Deleting(Arc<(Mutex<usize>, Condvar)>);

impl Deleting {
    fn add(&self, more: bool) {
        let mut count = self.0.0.lock().unwrap();
        *count = if more { *count + 1 } else { *count - 1 };
        self.0.1.notify_all();
    }

    fn wait(&self) {
        let count = self.0.0.lock().unwrap();
        drop(self.0.1.wait_while(count, |count| *count > 0));
    }
}

impl Files {
    /// For the desktop: files can come from other windows, and go there.
    pub(crate) fn drags(&self, connection: Connection) {
        self.app.follow_drags(connection);
    }

    /// For tests: these sticks are in, and someone else takes care of them.
    pub fn sticks_are(&self, keeper: Arc<dyn Keeper>, sticks: Vec<Volume>) {
        self.app.state.borrow_mut().keeper = keeper;
        self.app.hear(Told::Sticks(sticks));
    }

    /// For tests: whether a folder that is open isn't read to its end yet.
    pub fn is_reading(&self) -> bool {
        let state = self.app.state.borrow();
        state.open.iter().any(|open| open.rows.shown().reading)
    }

    /// For tests: whether something is still going on.
    pub fn is_working(&self) -> bool {
        !self.app.state.borrow().works.is_empty()
    }

    /// For tests: looks whether it can offer sudo mode, as when it starts.
    pub fn offers_sudo(&self, first: bool) {
        self.app.offer_sudo(first);
    }

    /// For tests: what it does when it starts.
    pub fn cleans_up(&self) {
        self.app.clean_up();
    }

    /// For tests: waits as the program does when its window is closed.
    pub fn ends(&self) {
        self.app.deleting.wait();
    }

    /// For tests: what is started from now on waits until it is stopped.
    pub fn holds_work(&self) {
        self.app.state.borrow_mut().holds = true;
    }
}

/// The window, not shown yet.
pub fn open(folder: Option<PathBuf>) -> anyhow::Result<Files> {
    open_with(folder, Likes::load())
}

/// The same for the desktop: only what is in this folder.
pub fn open_desktop(folder: PathBuf) -> anyhow::Result<Files> {
    open_with(Some(folder), Likes::of_desktop())
}

fn open_with(folder: Option<PathBuf>, likes: Likes) -> anyhow::Result<Files> {
    let window = ui::FilesWindow::new().context("can't open a window")?;
    connect_kit(&window);
    show_settings(&window);
    let (tell, told) = channel();
    let app = Rc::new_cyclic(|me| App {
        me: me.clone(),
        window: window.as_weak(),
        state: RefCell::new(State {
            likes,
            spots: Vec::new(),
            sticks: Vec::new(),
            keeper: Arc::new(sticks::System),
            waiting: Vec::new(),
            open: Vec::new(),
            back: Vec::new(),
            forward: Vec::new(),
            dragged: 0,
            grabbed: 0,
            guests: None,
            cells: match likes.desk {
                true => Cells::load(&Likes::file(PLACES)),
                false => Cells::default(),
            },
            at: Vec::new(),
            grid: None,
            works: Vec::new(),
            holds: false,
            next: 0,
            asks: VecDeque::new(),
            asking: None,
            opening: None,
            wanted: None,
            menu: (0, Vec::new()),
            menu_spot: None,
            preview: None,
            typed: String::new(),
            closing: false,
            asks_password: None,
        }),
        shelves: Rc::default(),
        looks: Rc::new(Looks::new(teller(window.as_weak()))),
        works: Rc::default(),
        history: Arc::default(),
        undoing: Arc::default(),
        deleting: Deleting::default(),
        getter: RefCell::new(Getter::new(
            Arc::new(Flathub),
            Asking {
                window: window.as_weak(),
                tell: tell.clone(),
            },
        )),
        tell,
        told,
        typing: Timer::default(),
        toast: Cell::new(None),
        over: Arc::default(),
        drags: RefCell::default(),
    });
    window.set_shelves(app.shelves.clone().into());
    window.set_works(app.works.clone().into());
    connect(&window, &app);
    app.show_places();
    window.set_desk(likes.desk);
    if likes.desk {
        // Above the dock.
        let lift = window.global::<ui::Toasts>();
        lift.set_lift((desk::BOTTOM - notice::TOAST_BOTTOM + space::MEDIUM) as f32);
    }
    window.set_view(likes.view);
    window.set_preview(likes.preview);
    window.set_hidden(likes.hidden);
    window.set_endings(likes.endings);
    window.set_folders_first(likes.folders_first);
    window.set_compact(likes.compact);
    window.set_picture(part(likes.picture.into()));
    app.looks.endings.set(likes.endings);
    app.looks.picture.set(likes.picture());
    app.looks.on.set(likes.view == 0);
    let sudo = sudo::is_on();
    window.set_sudo(sudo);
    window.set_sudo_switch(sudo);
    window.set_desk_size(likes.desk_size);
    window.set_sort_by(likes.sort_by);
    window.set_down(likes.down);
    let folder = folder.and_then(|folder| fs::canonicalize(folder).ok());
    let folder = folder.map(|path| match path.is_dir() {
        true => (path, None),
        // A file: the folder it is in, with it chosen.
        false => (
            path.parent().unwrap_or(Path::new("/")).to_path_buf(),
            path.file_name().map(OsStr::to_owned),
        ),
    });
    let (folder, file) = folder.unwrap_or_else(|| (places::home(), None));
    let place = match folder == places::trash_files() {
        true => Place::Trash,
        false => Place::Folder(folder),
    };
    app.open_at(place, file);
    Ok(Files { window, app })
}

fn names(shown: &Shown) -> Vec<OsString> {
    let keys = (0..shown.len()).map(|row| shown.key(row).to_owned());
    keys.collect()
}

/// What the design kit draws by itself: icons, glows, edges, menus' glass.
fn connect_kit(window: &ui::FilesWindow) {
    use ui::{Art, Theme};
    porcelain_kit::connect!(window);
    let art = window.global::<Art>();
    art.on_app(|icon, size, scale| openers::picture(&icon, size, scale));
    art.on_app_is_icon(|icon| matches!(apps::picture(Some(icon.as_str())), Picture::Glyph(_)));
}

/// Calls `news` in the window, from any thread.
fn teller(weak: Weak<ui::FilesWindow>) -> impl Fn() + Send + Clone + 'static {
    move || {
        let _ = weak.upgrade_in_event_loop(|window| window.invoke_news());
    }
}

pub(crate) fn show_settings(window: &ui::FilesWindow) {
    // A broken file is probably halfway through an edit; the next save brings a new try.
    if let Some(appearance) = config::appearance() {
        crate::dress(window, appearance);
    }
}

/// Follows the settings, and which disks are in. The thread sleeps until the system says that
/// something changed; nothing polls.
pub(crate) fn watch(window: &ui::FilesWindow) -> anyhow::Result<()> {
    let settings = config::Watcher::new().context("can't watch the settings folder")?;
    let disks = fs::File::open("/proc/self/mountinfo").context("can't watch the disks")?;
    // Another window can turn it on or off.
    let sudo = mode::folder().and_then(|folder| config::Watcher::of(&folder).ok());
    // How names are shown is the same in every window, and on the desktop.
    let likes = window.get_desk().then(Likes::path);
    let likes = likes.and_then(|path| config::Watcher::of(path.parent()?).ok());
    let weak = window.as_weak();
    thread::Builder::new()
        .name("files-watch".into())
        .spawn(move || {
            loop {
                let mut changed = [
                    PollFd::from_borrowed_fd(settings.as_fd(), PollFlags::IN),
                    PollFd::from_borrowed_fd(disks.as_fd(), PollFlags::PRI),
                    match &sudo {
                        Some(sudo) => PollFd::from_borrowed_fd(sudo.as_fd(), PollFlags::IN),
                        None => PollFd::from_borrowed_fd(disks.as_fd(), PollFlags::PRI),
                    },
                    match &likes {
                        Some(likes) => PollFd::from_borrowed_fd(likes.as_fd(), PollFlags::IN),
                        None => PollFd::from_borrowed_fd(disks.as_fd(), PollFlags::PRI),
                    },
                ];
                match poll(&mut changed, None) {
                    Ok(_) => {}
                    Err(rustix::io::Errno::INTR) => continue,
                    Err(err) => return log::warn!("can't wait for changes: {err}"),
                }
                let [settings_changed, disks_changed, sudo_changed, likes_changed] =
                    changed.each_ref().map(|one| !one.revents().is_empty());
                settings.drain();
                sudo.iter().for_each(config::Watcher::drain);
                likes.iter().for_each(config::Watcher::drain);
                let told = weak.upgrade_in_event_loop(move |window| {
                    if settings_changed {
                        window.invoke_settings_changed();
                    }
                    if disks_changed {
                        window.invoke_disks_changed();
                    }
                    if sudo_changed {
                        window.invoke_sudo_changed();
                    }
                    if likes_changed {
                        window.invoke_likes_changed();
                    }
                });
                if told.is_err() {
                    return;
                }
            }
        })?;
    Ok(())
}

fn connect(window: &ui::FilesWindow, app: &Rc<App>) {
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
        let spot = app.state.borrow().spots.get(i as usize).cloned();
        match spot {
            // It is being let go: going there would keep it.
            Some(Spot {
                stick: Some(stick), ..
            }) if app.waits(&stick) => app.show_where(),
            Some(Spot {
                stick: Some(stick), ..
            }) if sticks::place(&stick).is_none() => app.open_stick(stick),
            Some(spot) => app.go(spot.place),
            None => {}
        }
    });
    on!(on_ejected, |app, i| {
        let spot = app.state.borrow().spots.get(i as usize).cloned();
        if let Some(stick) = spot.and_then(|spot| spot.stick) {
            app.eject(&stick);
        }
    });
    on!(on_stepped, |app, i| if let Some(place) = app.step(i) {
        app.go(place);
    });
    on!(on_viewed, |app, view| app.view(view));
    on!(on_preview_changed, |app, on| {
        app.window().set_preview(on);
        {
            let mut state = app.state.borrow_mut();
            state.likes.preview = on;
            state.likes.save();
            state.preview = None;
        }
        app.show_state();
    });
    on!(on_preview_acted, |app| {
        let trash = app.here() == Some(Place::Trash);
        let any = app
            .rows(app.active())
            .is_some_and(|rows| rows.chosen_count() > 0);
        app.act(match (trash, any) {
            (true, true) => Act::PutBack,
            (true, false) => Act::EmptyTrash,
            (false, true) => Act::Open,
            (false, false) => Act::NewFolder,
        });
    });
    on!(on_sorted, |app, column, down| {
        app.likes(|likes| (likes.sort_by, likes.down) = (column, down));
        app.sort();
    });
    on!(on_liked, |app, what, on| {
        match what.as_str() {
            "hidden" => app.show_hidden(on),
            "endings" => {
                app.likes(|likes| likes.endings = on);
                app.looks.endings.set(on);
                app.look_again();
                app.show_state();
            }
            "folders-first" => {
                app.likes(|likes| likes.folders_first = on);
                app.sort();
            }
            "compact" => app.likes(|likes| likes.compact = on),
            "sudo" => app.turn_sudo(on),
            other => log::warn!("nobody knows \"{other}\""),
        }
    });
    on!(on_sized, |app, part| app.size(
        file::ICON_SMALLEST + f64::from(part) * (file::ICON_LARGEST - file::ICON_SMALLEST)
    ));
    on!(on_sudo_changed, |app| app.sudo_changed());
    on!(on_sudo_answered, |app, yes, never| {
        if yes {
            app.likes(|likes| likes.asks_sudo = !never);
            sudo::turn(true);
        }
        app.sudo_changed();
    });
    on!(on_getter_go, |app| {
        let getter = app.getter.borrow().clone();
        getter.go();
    });
    on!(on_getter_cancelled, |app| app.getter.borrow().cancel());
    on!(on_opener_answered, |app, which, always| app
        .opener_answered(which, always));
    on!(on_path_typed, |app, text| app.go_to(&text));
    on!(on_clicked, |app, c, i, more, range| {
        app.clicked(c as usize, i as usize, more, range)
    });
    on!(on_opened, |app, c, i| app.opened(c as usize, i as usize));
    on!(on_boxed, |app,
                   c,
                   across,
                   from_x,
                   to_x,
                   from_y,
                   to_y,
                   more| {
        let Some(rows) = app.rows(c as usize) else {
            return;
        };
        let count = rows.row_count() as i32;
        let desk = app.is_desk();
        let last = if desk {
            to_y
        } else {
            to_y.min(count / across.max(1))
        };
        let boxed =
            (from_y..=last).flat_map(|y| (from_x..=to_x).map(move |x| (y * across + x) as usize));
        if desk {
            let state = app.state.borrow();
            let boxed: HashSet<_> = boxed.collect();
            let at = state.at.iter().enumerate();
            let boxed = at.filter(|(_, cell)| boxed.contains(cell)).map(|(i, _)| i);
            let boxed: Vec<_> = boxed.collect();
            drop(state);
            rows.boxed(boxed.into_iter(), more);
        } else {
            rows.boxed(boxed, more);
        }
        app.choice_changed(c as usize);
    });
    on!(on_nothing, |app, c| {
        if let Some(rows) = app.rows(c as usize) {
            rows.choose([]);
        }
        app.choice_changed(c as usize);
    });
    on!(on_everything, |app, c| app.everything(c as usize));
    on!(on_grabbed, |app, c, i| {
        let mut state = app.state.borrow_mut();
        (state.dragged, state.grabbed) = (c as usize, i as usize);
    });
    on!(on_carried, |app, label| app.carry(label.into()));
    on!(on_let_go, |app| if let Some(drags) = &*app.drags.borrow() {
        drags.let_go();
    });
    on!(on_drag_news, |app| app.drag_news());
    on!(on_grid_changed, |app, down, across| {
        let grid = Grid {
            down: down.max(1) as u32,
            across: across.max(1) as u32,
        };
        app.state.borrow_mut().grid = Some(grid);
        app.lay_out();
    });
    on!(on_beside, |app, i, right, down| app.beside(i, right, down));
    on!(on_arranges, |app| app.arranges());
    on!(on_landed, |app, cell| app.landed(cell.max(0) as usize));
    on!(on_takes, |app, c, folder| {
        let place = app.target(c as usize, folder);
        place.is_some_and(|place| app.takes(&place))
    });
    on!(on_dropped, |app, c, folder, copy| {
        if let Some(place) = app.target(c as usize, folder) {
            app.dropped(place, copy);
        }
    });
    on!(on_takes_place, |app, i| {
        let place = app
            .state
            .borrow()
            .spots
            .get(i as usize)
            .map(|s| s.place.clone());
        place.is_some_and(|place| app.takes(&place))
    });
    on!(on_dropped_place, |app, i, copy| {
        let place = app
            .state
            .borrow()
            .spots
            .get(i as usize)
            .map(|s| s.place.clone());
        if let Some(place) = place {
            app.dropped(place, copy);
        }
    });
    on!(on_takes_step, |app, i| {
        app.step(i).is_some_and(|place| app.takes(&place))
    });
    on!(
        on_dropped_step,
        |app, i, copy| if let Some(place) = app.step(i) {
            app.dropped(place, copy);
        }
    );
    on!(on_menu, |app, c, i, x, y| app.menu(c as usize, i, x, y));
    on!(on_place_menu, |app, i, x, y| app
        .place_menu(i as usize, x, y));
    on!(on_likes_changed, |app| app.likes_changed());
    on!(on_menu_picked, |app, ticket, i, inside| {
        let act = {
            let state = app.state.borrow();
            let mine = state.menu.0 == ticket;
            mine.then(|| state.menu.1.get(i as usize).copied().flatten())
        };
        match act.flatten() {
            Some(Act::SortBy) => app.sort_by(inside),
            Some(Act::IconSize) => app.desk_size(inside),
            Some(act) => app.act(act),
            None => {}
        }
    });
    on!(
        on_act,
        |app, what| if let Some(act) = Act::from_key(&what) {
            app.act(act);
        }
    );
    on!(on_typed, |app, text| app.typed(&text));
    on!(on_pause_changed, |app, i, paused| {
        if let Some(work) = app.shown_work(i as usize) {
            let mut state = app.state.borrow_mut();
            state.works[work].paused = paused;
            state.works[work].control.pause(paused);
        }
    });
    on!(
        on_stopped,
        |app, i| if let Some(work) = app.shown_work(i as usize) {
            app.state.borrow().works[work].control.stop();
        }
    );
    on!(on_news, |app| app.news());
    on!(on_disks_changed, |app| {
        app.disks_changed();
        app.clean_up();
    });
    let weak = window.as_weak();
    window.on_settings_changed(move || {
        if let Some(window) = weak.upgrade() {
            show_settings(&window);
        }
    });
    let weak = Rc::downgrade(app);
    let dialogs = window.global::<ui::Dialogs>();
    dialogs.on_answered(move |ticket, button, words| {
        if let Some(app) = weak.upgrade() {
            app.answered(ticket, button, words);
        }
    });
    let weak = Rc::downgrade(app);
    window.global::<ui::Toasts>().on_acted(move |ticket| {
        if let Some(app) = weak.upgrade()
            && app.toast.get() == Some(ticket)
        {
            app.act(Act::Undo);
        }
    });
    let weak = Rc::downgrade(app);
    window
        .window()
        .on_close_requested(move || match weak.upgrade() {
            Some(app) => app.close(),
            None => CloseRequestResponse::HideWindow,
        });
}

impl App {
    fn window(&self) -> ui::FilesWindow {
        self.window.unwrap()
    }

    /// Calls `news` in the window, from any thread.
    fn teller(&self) -> impl Fn() + Send + Clone + 'static {
        teller(self.window.clone())
    }

    fn rows(&self, column: usize) -> Option<Rc<Rows>> {
        let state = self.state.borrow();
        state.open.get(column).map(|open| open.rows.clone())
    }

    /// The column with the keyboard: what is chosen there is meant.
    fn active(&self) -> usize {
        let last = self.state.borrow().open.len().saturating_sub(1);
        match self.window().get_view() {
            COLUMNS => (self.window().get_active().max(0) as usize).min(last),
            _ => 0,
        }
    }

    fn likes(&self, change: impl FnOnce(&mut Likes)) {
        let mut state = self.state.borrow_mut();
        let last = state.likes;
        change(&mut state.likes);
        if state.likes != last {
            state.likes.save();
        }
    }

    fn sort(&self) {
        let state = self.state.borrow();
        for open in &state.open {
            open.pane.sort(state.likes.order());
        }
    }

    /// The desktop's order. The newest and the largest are what people look for.
    fn sort_by(&self, column: i32) {
        self.likes(|likes| (likes.sort_by, likes.down) = (column, column == 1 || column == 2));
        self.state.borrow_mut().cells.forget();
        self.lay_out();
        self.sort();
    }

    fn desk_size(&self, size: i32) {
        self.likes(|likes| likes.desk_size = size.clamp(0, 2));
        self.window().set_desk_size(size);
        self.looks.picture.set(self.state.borrow().likes.picture());
        self.look_again();
    }

    // ---- The cells of the desktop

    /// Says where everything is, as it is shown now.
    fn lay_out(&self) {
        if let Some(rows) = self.rows(0) {
            self.lay(&rows.shown());
        }
    }

    fn lay(&self, shown: &Shown) {
        let mut state = self.state.borrow_mut();
        let state = &mut *state;
        let Some(grid) = state.grid.filter(|_| state.likes.desk) else {
            return;
        };
        let names = names(shown);
        state.at = state.cells.lay(&names, grid, !shown.reading);
        if state.cells.news
            && let Err(err) = state.cells.save(&Likes::file(PLACES))
        {
            log::warn!("can't write where things are on the desktop: {err:#}");
        }
        let mut in_cell = vec![-1; state.at.iter().max().map_or(0, |last| last + 1)];
        for (i, &cell) in state.at.iter().enumerate() {
            in_cell[cell] = i as i32;
        }
        let at: Vec<_> = state.at.iter().map(|&cell| cell as i32).collect();
        let window = self.window();
        window.set_cells(ModelRc::new(VecModel::from(at)));
        window.set_in_cell(ModelRc::new(VecModel::from(in_cell)));
    }

    /// The closest one in a direction, for the arrow keys.
    fn beside(&self, from: i32, right: i32, down: i32) -> i32 {
        let state = self.state.borrow();
        let (Some(grid), Some(&start)) = (state.grid, state.at.get(from.max(0) as usize)) else {
            return 0;
        };
        if from < 0 {
            return 0;
        }
        let place = |cell: usize| {
            let (cell, down) = (cell as i32, grid.down as i32);
            (cell / down, cell % down)
        };
        let (column, row) = place(start);
        let ways = state.at.iter().enumerate().filter_map(|(i, &cell)| {
            let (other, line) = place(cell);
            let (x, y) = (other - column, line - row);
            let along = x * right + y * down;
            let aside = (x * down).abs() + (y * right).abs();
            // Rather straight on than a little closer.
            (along > 0).then_some((aside * 4 + along, i as i32)) // not a design value
        });
        ways.min().map_or(from, |(_, i)| i)
    }

    /// Whether what is dragged is on the desktop already, and only needs another cell.
    fn arranges(&self) -> bool {
        let here = self.here();
        let state = self.state.borrow();
        let here = here.as_ref().and_then(Place::folder);
        state.likes.desk
            && state
                .guests
                .as_ref()
                .is_none_or(|(paths, _)| paths.iter().all(|path| path.parent() == here))
    }

    /// What was dragged goes to this cell.
    fn landed(&self, cell: usize) {
        let arranges = self.arranges();
        let Some(rows) = self.rows(0) else { return };
        {
            let mut state = self.state.borrow_mut();
            let state = &mut *state;
            let Some(grid) = state.grid else { return };
            let names = names(&rows.shown());
            if arranges {
                let moved = rows.chosen_rows();
                if moved.contains(&state.grabbed) && state.at.len() == names.len() {
                    let grabbed = state.grabbed;
                    state
                        .cells
                        .put(&names, &state.at, &moved, grabbed, cell, grid);
                }
            } else if let Some((paths, _)) = &state.guests {
                let coming = paths.iter().filter_map(|path| path.file_name());
                let coming = coming.map(OsStr::to_owned).collect();
                state.cells.expect(&names, &state.at, coming, cell, grid);
            }
        }
        self.lay_out();
    }

    // ---- Dragging between windows

    fn follow_drags(&self, connection: Connection) {
        let over = self.over.clone();
        let window = self.window.clone();
        let drags = Drags::follow(connection, move |what| {
            over.lock().unwrap().push_back(what);
            let _ = window.upgrade_in_event_loop(|window| window.invoke_drag_news());
        });
        match drags {
            Ok(drags) => _ = self.drags.replace(Some(drags)),
            Err(err) => log::warn!("no dragging between windows: {err:#}"),
        }
    }

    /// The system may take over what is dragged in this window.
    fn carry(&self, label: String) {
        let drags = self.drags.borrow();
        let Some(drags) = &*drags else { return };
        let state = self.state.borrow();
        let Some(open) = state.open.get(state.dragged) else {
            return;
        };
        // Things in the trash are put back, not moved.
        if open.folder().is_none() {
            return;
        }
        let window = self.window();
        let (window, desk) = (window.window(), state.likes.desk);
        let scale = window.scale_factor();
        let size = window.size().to_logical(scale);
        let appearance = config::appearance().unwrap_or_default();
        drags.carry(Carry {
            paths: open.rows.chosen_paths(),
            label,
            look: appearance.palette(),
            inside: (!desk).then_some((size.width.into(), size.height.into())),
            scale: scale.into(),
        });
    }

    /// The system carries files over this window.
    fn drag_news(&self) {
        let news = std::mem::take(&mut *self.over.lock().unwrap());
        let window = self.window();
        let carried = window.global::<ui::Carried>();
        let end = || {
            carried.set_on(false);
            carried.set_by_system(false);
            self.state.borrow_mut().guests = None;
        };
        for (i, over) in news.iter().enumerate() {
            if *over == Over::Taken {
                // The window never hears that the button was let go.
                window
                    .window()
                    .dispatch_event(WindowEvent::PointerReleased {
                        position: LogicalPosition::new(-1., -1.),
                        button: PointerEventButton::Left,
                    });
                carried.set_on(false);
                continue;
            }
            let moves = match over {
                Over::Came { paths, moves } => {
                    self.state.borrow_mut().guests = Some((paths.clone(), *moves));
                    *moves
                }
                // Only the last place counts.
                Over::At(..) if matches!(news.get(i + 1), Some(Over::At(..))) => continue,
                _ => match &self.state.borrow().guests {
                    Some((_, moves)) => *moves,
                    None => continue,
                },
            };
            carried.set_by_system(true);
            carried.set_stopped(false);
            carried.set_on(true);
            let action = drags::pass(&window, over, moves);
            let drags = self.drags.borrow();
            let Some(drags) = &*drags else { continue };
            match over {
                Over::Taken | Over::Came { .. } => {}
                Over::At(..) => drags.would(action),
                Over::Dropped => {
                    end();
                    drags.did(action);
                }
                Over::Gone => end(),
            }
        }
    }

    fn is_desk(&self) -> bool {
        self.state.borrow().likes.desk
    }

    /// Another window changed how names are shown.
    fn likes_changed(&self) {
        let endings = Likes::load().endings;
        if self.looks.endings.replace(endings) != endings {
            self.state.borrow_mut().likes.endings = endings;
            self.look_again();
        }
    }

    fn show_hidden(&self, on: bool) {
        self.window().set_hidden(on);
        self.likes(|likes| likes.hidden = on);
        for open in &self.state.borrow().open {
            open.pane.show_hidden(on);
        }
    }

    /// How large the icons are.
    fn size(&self, picture: f64) {
        let picture = (picture / space::SMALL).round() * space::SMALL;
        let picture = picture.clamp(file::ICON_SMALLEST, file::ICON_LARGEST);
        self.window().set_picture(part(picture));
        self.likes(|likes| likes.picture = picture.round() as i32);
        self.looks.picture.set(picture);
        self.look_again();
    }

    fn look_again(&self) {
        let state = self.state.borrow();
        let all: Vec<_> = state.open.iter().map(|open| open.rows.clone()).collect();
        drop(state);
        all.iter().for_each(|rows| rows.look_again());
    }

    /// The folder that is open: new things go there.
    fn here(&self) -> Option<Place> {
        let state = self.state.borrow();
        state.open.last().map(|open| open.pane.place.clone())
    }

    // ---- Going around

    fn go(&self, place: Place) {
        let Some(here) = self.here() else { return };
        if self.is_desk() {
            let keeper = self.state.borrow().keeper.clone();
            return keeper.show_folder(place.folder());
        }
        if here == place {
            // Columns may show more than that place.
            if self.state.borrow().open.len() > 1 {
                self.open_at(place, None);
            }
            return self.window().invoke_hold();
        }
        // Coming out of a folder, that one is where you are. In columns it would be open.
        let columns = self.window().get_view() == COLUMNS;
        let from = match (&here, &place) {
            _ if columns => None,
            (Place::Folder(here), Place::Folder(to)) => here
                .strip_prefix(to)
                .ok()
                .and_then(|rest| Some(rest.components().next()?.as_os_str().to_owned())),
            _ => None,
        };
        self.remember(here);
        self.open_at(place, from);
    }

    /// Where someone typed to go; says whether there is such a place.
    fn go_to(&self, text: &str) -> bool {
        let text = text.trim();
        let path = match text.strip_prefix('~') {
            Some("") => places::home(),
            Some(rest) if rest.starts_with('/') => places::home().join(&rest[1..]),
            _ => {
                let here = self.here();
                let here = here.as_ref().and_then(Place::folder);
                here.unwrap_or(Path::new("/")).join(text)
            }
        };
        if text.is_empty() {
            return false;
        }
        let (path, is_folder) = match fs::canonicalize(&path) {
            Ok(path) => {
                let is_folder = path.is_dir();
                (path, is_folder)
            }
            // Someone who may look there says what it is.
            Err(error) if error.kind() == ErrorKind::PermissionDenied && sudo::is_on() => {
                let Ok(about) = sudo::about(&path) else {
                    return false;
                };
                (path, about.kind.is_folder())
            }
            Err(_) => return false,
        };
        match (is_folder, path.parent(), self.here()) {
            (true, ..) => self.go(Place::Folder(path)),
            // A file: the folder it is in, with it chosen.
            (false, Some(folder), Some(here)) => {
                let folder = Place::Folder(folder.to_path_buf());
                if here != folder {
                    self.remember(here);
                }
                self.open_at(folder, path.file_name().map(OsStr::to_owned));
            }
            _ => return false,
        }
        true
    }

    fn remember(&self, here: Place) {
        let mut state = self.state.borrow_mut();
        state.back.push(here);
        state.forward.clear();
    }

    /// Shows a place, with something in it chosen.
    fn open_at(&self, place: Place, chosen: Option<OsString>) {
        let window = self.window();
        let columns = window.get_view() == COLUMNS;
        // In columns also the folders on the way there.
        let mut way = vec![(place.clone(), chosen.clone())];
        if columns && place != Place::Trash {
            let steps = places::way(&self.state.borrow().spots, &place);
            let names = steps.iter().skip(1).map(|(_, step)| match step {
                Place::Folder(path) => path.file_name().map(OsStr::to_owned),
                Place::Trash => None,
            });
            let names: Vec<_> = names.chain([chosen.clone()]).collect();
            way = steps.into_iter().map(|(_, step)| step).zip(names).collect();
        }
        let open: Vec<Open> = way.iter().map(|(place, _)| self.open_pane(place)).collect();
        let mut starts = Vec::new();
        for (open, (_, chosen)) in open.iter().zip(way) {
            open.pane.wait(SOON);
            if let Some(shown) = open.pane.take() {
                self.lay(&shown);
                open.rows.show(shown);
            }
            let start = chosen
                .as_deref()
                .and_then(|name| open.rows.shown().find(name));
            open.rows.choose(chosen);
            starts.push(start.map_or(-1, |start| start as i32));
        }
        let start = *starts.last().unwrap_or(&-1);
        // In a big folder it can come later.
        let late = place.folder().zip(chosen).filter(|_| start < 0);
        self.state.borrow_mut().wanted =
            late.map(|(folder, name)| (folder.to_path_buf(), vec![name]));
        window.set_start(start);
        window.set_current(start);
        if columns {
            let shelves = open.iter().zip(starts).map(|(open, start)| ui::Shelf {
                files: ModelRc::from(open.rows.clone()),
                start,
            });
            self.shelves.set_vec(shelves.collect::<Vec<_>>());
            window.set_active(open.len() as i32 - 1);
        } else {
            self.shelves.set_vec(Vec::new());
        }
        if let Some(last) = open.last() {
            window.set_files(ModelRc::from(last.rows.clone()));
        }
        self.state.borrow_mut().open = open;
        self.show_where();
        self.show_state();
        window.invoke_hold();
    }

    fn open_pane(&self, place: &Place) -> Open {
        let likes = self.state.borrow().likes;
        Open {
            pane: Pane::open(place.clone(), likes.order(), likes.hidden, self.teller()),
            rows: Rc::new(Rows::new(place.clone(), self.looks.clone(), self.teller())),
        }
    }

    fn view(&self, view: i32) {
        let window = self.window();
        if window.get_view() == view || self.is_desk() {
            return;
        }
        let active = self.active();
        let chosen = self.rows(active).and_then(|rows| {
            let first = *rows.chosen_rows().first()?;
            let shown = rows.shown();
            Some(shown.key(first).to_owned())
        });
        // A folder that is chosen in one column is open in the next.
        let last = self.state.borrow().open.len().saturating_sub(1);
        let chosen = chosen.filter(|_| active == last);
        let here = self.here();
        window.set_view(view);
        self.looks.on.set(view == 0);
        {
            let mut state = self.state.borrow_mut();
            state.likes.view = view;
            state.likes.save();
        }
        if let Some(here) = here {
            self.open_at(here, chosen);
        }
    }

    fn step(&self, index: i32) -> Option<Place> {
        let here = self.here()?;
        let way = places::way(&self.state.borrow().spots, &here);
        way.into_iter().nth(index as usize).map(|(_, place)| place)
    }

    fn show_places(&self) {
        let spots = places::all(&self.state.borrow().sticks);
        let mut rows = Vec::new();
        // The heading over the disks takes a row, too: the rows and spots have the same places.
        let mut with_heading: Vec<Spot> = Vec::new();
        for spot in spots {
            if spot.is_disk && !with_heading.iter().any(|spot| spot.is_disk) {
                rows.push(ui::Choice {
                    text: "Disks".into(),
                    heading: true,
                    ..Default::default()
                });
                // Never picked, and never around anything.
                with_heading.push(Spot {
                    icon: "",
                    name: String::new(),
                    place: Place::Folder(PathBuf::new()),
                    is_disk: false,
                    stick: None,
                    device: None,
                });
            }
            let mut row = ui::Choice {
                icon: spot.icon.into(),
                text: spot.name.as_str().into(),
                ..Default::default()
            };
            if let Some(stick) = &spot.stick {
                row.action = "eject".into();
                row.action_name = "Eject".into();
                row.waits = self.waits(stick);
            }
            rows.push(row);
            with_heading.push(spot);
        }
        self.state.borrow_mut().spots = with_heading;
        self.window().set_places(ModelRc::new(VecModel::from(rows)));
    }

    fn disks_changed(&self) {
        self.show_places();
        self.show_where();
    }

    /// The title, the way there, and the place on the left.
    fn show_where(&self) {
        let Some(here) = self.here() else { return };
        let window = self.window();
        let state = self.state.borrow();
        let way = places::way(&state.spots, &here);
        window.set_name(way.last().map_or("Files", |(name, _)| name).into());
        let names: Vec<SharedString> = way.iter().map(|(name, _)| name.into()).collect();
        window.set_path(ModelRc::new(VecModel::from(names)));
        window.set_place(places::around(&state.spots, &here).map_or(-1, |i| i as i32));
        window.set_trash(here == Place::Trash);
        let folder = here.folder().unwrap_or(Path::new(""));
        window.set_folder(folder.to_string_lossy().as_ref().into());
        window.set_can_back(!state.back.is_empty());
        window.set_can_forward(!state.forward.is_empty());
    }

    // ---- Sticks

    /// Hears from UDisks2 what is in, for as long as the window is open.
    fn follow_sticks(&self) -> anyhow::Result<()> {
        let (say, tell) = (self.tell.clone(), self.teller());
        thread::Builder::new()
            .name("files-sticks".into())
            .spawn(move || {
                let mut last = None;
                let end = Disks::connect().map(|disks| {
                    disks.follow(|sticks, _| {
                        if last.as_ref() != Some(&sticks) {
                            last = Some(sticks.clone());
                            let _ = say.send(Told::Sticks(sticks));
                            tell();
                        }
                        true
                    })
                });
                // Those that are open are still shown, from what the system says is mounted.
                log::warn!("sticks can't be ejected: {}", end.unwrap_or_else(|end| end));
                let _ = say.send(Told::Sticks(Vec::new()));
                tell();
            })?;
        Ok(())
    }

    /// Something that takes a while. The rows of these sticks wait for it.
    fn while_waiting(
        &self,
        sticks: &[Volume],
        run: impl FnOnce(&dyn Keeper) -> Told + Send + 'static,
    ) {
        let keeper = {
            let mut state = self.state.borrow_mut();
            state.waiting.extend_from_slice(sticks);
            state.keeper.clone()
        };
        self.show_places();
        self.show_where();
        let (say, tell) = (self.tell.clone(), self.teller());
        thread::Builder::new()
            .name("files-stick".into())
            .spawn(move || {
                let _ = say.send(run(&*keeper));
                tell();
            })
            .expect("there is room for a thread");
    }

    fn waits(&self, stick: &Volume) -> bool {
        let state = self.state.borrow();
        state.waiting.iter().any(|one| one.object == stick.object)
    }

    fn waited(&self, sticks: &[Volume]) {
        let mut state = self.state.borrow_mut();
        let done = |one: &Volume| sticks.iter().any(|stick| stick.object == one.object);
        state.waiting.retain(|one| !done(one));
        drop(state);
        self.show_places();
        self.show_where();
    }

    /// It was clicked, but there is no folder to go to yet.
    fn open_stick(self: &Rc<Self>, stick: Volume) {
        let name = sticks::name(&stick);
        match stick.state {
            StickState::Locked => self.tell(
                format!("“{name}” is locked with a password"),
                "Files can't unlock it yet.".into(),
            ),
            StickState::Unknown => self.stick_trouble(&stick, &Trouble::Unknown),
            _ => {
                let asked = stick.clone();
                self.while_waiting(&[stick], move |keeper| {
                    let result = keeper.mount(&asked);
                    Told::Opened(asked, result)
                });
                return;
            }
        }
        // The row on the left is where you are, not what was clicked.
        self.show_where();
    }

    fn stick_trouble(self: &Rc<Self>, stick: &Volume, trouble: &Trouble) {
        if let Some((title, text)) = sticks::why_closed(&sticks::name(stick), trouble) {
            self.tell(title, text);
        }
    }

    fn stick_opened(&self, stick: &Volume, result: Result<PathBuf, Trouble>) {
        self.waited(std::slice::from_ref(stick));
        match result {
            Ok(path) => self.go(Place::Folder(path)),
            Err(trouble) => {
                log::warn!("can't open {}: {trouble}", stick.device);
                if let Some(app) = self.me.upgrade() {
                    app.stick_trouble(stick, &trouble);
                }
            }
        }
    }

    /// Lets go of a stick, with everything on it.
    fn eject(self: &Rc<Self>, stick: &Volume) {
        if self.waits(stick) {
            return;
        }
        let (all, busy) = {
            let state = self.state.borrow();
            let all = state.sticks.iter().filter(|one| one.is_with(stick));
            let all: Vec<Volume> = all.cloned().collect();
            let needed = |one: &Volume| {
                let place = sticks::place(one);
                place.is_some_and(|place| state.works.iter().any(|work| work.needs(place)))
            };
            let busy = all.iter().any(needed);
            (all, busy)
        };
        if busy {
            return self.tell(
                format!("Don't take out {} yet", sticks::names(&all)),
                "Files is still busy with it.".into(),
            );
        }
        let on_it = |place: &Place| match place {
            Place::Folder(path) => all
                .iter()
                .filter_map(sticks::place)
                .any(|stick| path.starts_with(stick)),
            Place::Trash => false,
        };
        // Nothing of it stays open here, and nothing leads back to it.
        if self.here().is_some_and(|here| on_it(&here)) {
            self.open_at(Place::Folder(places::home()), None);
        }
        {
            let mut state = self.state.borrow_mut();
            state.back.retain(|place| !on_it(place));
            state.forward.retain(|place| !on_it(place));
        }
        let stick = stick.clone();
        self.while_waiting(&all.clone(), move |keeper| {
            let result = keeper.eject(&stick);
            Told::Ejected(all, result)
        });
    }

    fn ejected(&self, all: &[Volume], result: Result<(), Trouble>) {
        self.waited(all);
        let names = sticks::names(all);
        match result {
            Ok(()) => {
                self.toast.set(None);
                let window = self.window();
                let toasts = window.global::<ui::Toasts>();
                toasts.invoke_say(format!("You can take out {names}").into(), "".into());
            }
            Err(trouble) => {
                log::warn!("can't eject: {trouble}");
                let why = sticks::why_kept(&names, &trouble);
                if let (Some((title, text)), Some(app)) = (why, self.me.upgrade()) {
                    app.tell(title, text);
                }
            }
        }
    }

    /// The sticks that this work couldn't write to, though they aren't write-protected. They need
    /// a repair, unless they are out by now.
    fn maybe_hurt(&self, work: &Work, report: &Report) -> Vec<Volume> {
        let faults = report.problems.iter().map(|problem| &problem.fault);
        let faults: Vec<_> = faults.chain(&report.ended).collect();
        let reads = faults.iter().any(|fault| matches!(fault, Fault::ReadOnly));
        let errors = faults.iter().any(|fault| matches!(fault, Fault::DiskGone));
        let state = self.state.borrow();
        let hurt = state.sticks.iter().filter(|stick| {
            let place = sticks::place(stick);
            place.is_some_and(|place| work.needs(place))
                && (errors || (reads && stick.needs_repair()))
        });
        hurt.cloned().collect()
    }

    fn has_stick(&self, stick: &Volume) -> bool {
        self.state.borrow().sticks.contains(stick)
    }

    // ---- Sudo mode

    /// Looks whether it can be offered, and turns it on if it always should be.
    fn offer_sudo(&self, first: bool) {
        let (say, tell) = (self.tell.clone(), self.teller());
        thread::spawn(move || {
            let state = sudo::offers();
            if first
                && !sudo::is_on()
                && state.is_some_and(|state| state.allowed)
                && sudo::is_always()
            {
                sudo::turn(true);
            }
            let _ = say.send(Told::Sudo(state.is_some()));
            tell();
        });
    }

    fn turn_sudo(&self, on: bool) {
        if !on {
            sudo::turn(false);
            return self.sudo_changed();
        }
        // Until someone said yes, it is off.
        self.sudo_changed();
        let mut state = self.state.borrow_mut();
        if state.asks_password.is_some() {
            return;
        }
        let control = Control::new();
        state.asks_password = Some(control.clone());
        drop(state);
        let (say, tell) = (self.tell.clone(), self.teller());
        thread::spawn(move || {
            let told = match helper::state() {
                Ok(state) if !state.allowed && state.administrator => {
                    Told::MaySudo(helper::allow(&control), true)
                }
                state => Told::MaySudo(state, false),
            };
            let _ = say.send(told);
            tell();
        });
    }

    fn may_sudo(self: &Rc<Self>, answer: Result<helper::State, Refused>, password: bool) {
        self.state.borrow_mut().asks_password = None;
        let why = match answer {
            Ok(state) if state.allowed => {
                if password {
                    self.likes(|likes| likes.asks_sudo = true);
                } else if self.state.borrow().likes.asks_sudo {
                    return self.window().invoke_ask_sudo();
                }
                sudo::turn(true);
                return self.sudo_changed();
            }
            Err(Refused::Refused(Refusal::Dismissed)) => return,
            Ok(_) | Err(Refused::Refused(Refusal::NotAnAdministrator)) => {
                self.window().set_offers_sudo(false);
                "Only an administrator can do that."
            }
            Err(Refused::Refused(Refusal::NoWindow)) => "Nothing can ask for the password.",
            Err(trouble) => {
                log::warn!("no sudo mode: {trouble:?}");
                "It didn't work."
            }
        };
        self.tell("Sudo mode is still off".into(), why.into());
    }

    /// It was turned on or off, here or in another window.
    fn sudo_changed(&self) {
        let (window, on) = (self.window(), sudo::is_on());
        window.set_sudo_switch(on);
        if window.get_sudo() == on {
            return;
        }
        window.set_sudo(on);
        for open in &mut self.state.borrow_mut().open {
            let closed = || {
                let shown = open.rows.shown();
                matches!(shown.ended.as_deref(), Some(Fault::NotAllowed))
            };
            if if on { closed() } else { open.pane.is_helped() } {
                open.pane.again();
            }
        }
    }

    /// Nobody follows the folders that only the helper can read.
    fn read_helped_again(&self) {
        for open in &mut self.state.borrow_mut().open {
            if open.pane.is_helped() {
                open.pane.again();
            }
        }
    }

    // ---- What is there

    /// Something came from another thread.
    fn news(&self) {
        while let Ok(told) = self.told.try_recv() {
            self.hear(told);
        }
        // Also when nothing was told: work that says nothing shows itself once it takes long.
        self.show_works();
        let open: Vec<(Rc<Rows>, Option<pane::Shown>)> = {
            let state = self.state.borrow();
            let all = state.open.iter();
            all.map(|open| (open.rows.clone(), open.pane.take()))
                .collect()
        };
        let scale = self.window().window().scale_factor();
        self.looks.scale.set(scale);
        let came = self.looks.take();
        for (rows, _) in &open {
            if !came.is_empty() {
                rows.pictures_came(&came);
            }
        }
        let mut gone = None;
        let active = self.active();
        for (column, (rows, shown)) in open.into_iter().enumerate() {
            rows.take_counts();
            let Some(shown) = shown else { continue };
            if shown.lost {
                self.read_trash_again();
            }
            if matches!(shown.ended.as_deref(), Some(Fault::Gone)) {
                gone = gone.or(Some(column));
            }
            // The one with the keyboard stays the same, wherever it is now.
            let window = self.window();
            if column == active && window.get_view() != COLUMNS {
                let current = window.get_current();
                let at = (current >= 0 && (current as usize) < rows.row_count())
                    .then(|| rows.shown().key(current as usize).to_owned());
                let at = at.and_then(|key| shown.find(&key));
                window.set_current(at.map_or(-1, |at| at as i32));
            }
            log::debug!("column {column}: {} files", shown.len());
            self.lay(&shown);
            rows.show(shown);
            self.choose_wanted(column);
        }
        if let Some(column) = gone {
            self.folder_gone(column);
        }
        self.show_state();
    }

    /// Goes to the closest folder that is still there.
    fn folder_gone(&self, column: usize) {
        let place = {
            let state = self.state.borrow();
            state.open.get(column).map(|open| open.pane.place.clone())
        };
        let Some(Place::Folder(path)) = place else {
            return;
        };
        // The folders before it are still there.
        if self.window().get_view() == COLUMNS && column > 0 {
            return self.show_next(column - 1, None);
        }
        // The desktop is always there, only empty.
        if self.is_desk() {
            if let Err(err) = fs::create_dir_all(&path) {
                log::warn!("no {}: {err}", path.display());
            }
            return self.open_at(Place::Folder(path), None);
        }
        let left = path.ancestors().skip(1).find(|path| path.is_dir());
        let left = left.unwrap_or(Path::new("/")).to_path_buf();
        // Not to where a stick was: there is nothing.
        let left = match left.starts_with("/run/media") {
            true => places::home(),
            false => left,
        };
        self.open_at(Place::Folder(left), None);
    }

    fn choose_wanted(&self, column: usize) {
        let mut state = self.state.borrow_mut();
        let Some((folder, names)) = &state.wanted else {
            return;
        };
        let Some(open) = state.open.get(column) else {
            return;
        };
        if open.folder() != Some(folder) {
            return;
        }
        let shown = open.rows.shown();
        let first = names.iter().filter_map(|name| shown.find(name)).min();
        // All of them came at once, or the last one is still to come.
        let all_there = names.iter().all(|name| shown.find(name).is_some());
        drop(shown);
        let Some(first) = first.filter(|_| all_there) else {
            return;
        };
        let one = names.len() == 1;
        let rows = open.rows.clone();
        rows.choose(names.clone());
        state.wanted = None;
        drop(state);
        let window = self.window();
        if window.get_view() == COLUMNS {
            window.set_active(column as i32);
        } else {
            window.set_current(first as i32);
            if one {
                window.invoke_enter();
            }
        }
    }

    /// How many there are, how many are chosen, and what to show instead of files.
    fn show_state(&self) {
        let window = self.window();
        let active = self.active();
        let state = self.state.borrow();
        let (Some(open), Some(last)) = (state.open.get(active), state.open.last()) else {
            return;
        };
        let (rows, last_rows) = (open.rows.clone(), last.rows.clone());
        let (is_last, here) = (active + 1 == state.open.len(), last.pane.place.clone());
        drop(state);
        let chosen = rows.chosen_rows();
        window.set_chosen(chosen.len() as i32);
        let shown = rows.shown();
        let count = if last_rows.row_count() == 0 && last_rows.shown().reading {
            String::new()
        } else if chosen.is_empty() || !is_last {
            words::items(last_rows.row_count() as u64)
        } else {
            let sizes = chosen.iter().map(|&row| shown.entry(row).size);
            let count = format!("{} of {} chosen", chosen.len(), shown.len());
            match sizes.sum() {
                0 => count,
                size => format!("{count}, {}", words::size(size)),
            }
        };
        window.set_count(count.into());
        drop(shown);
        let shown = last_rows.shown();
        let room = shown.free.map(|free| format!("{} free", words::size(free)));
        window.set_room(room.unwrap_or_default().into());
        let (icon, title) = match (&shown.ended, shown.len()) {
            (Some(fault), _) => ("alert-circle", fault.to_string()),
            (None, 0) if !shown.reading => match here {
                Place::Trash => ("trash-2", "Empty".into()),
                Place::Folder(_) => ("folder", "Empty".into()),
            },
            _ => ("", String::new()),
        };
        window.set_state_icon(icon.into());
        window.set_state_title(title.into());
        drop(shown);
        if window.get_preview() {
            self.show_preview(active, &chosen);
        }
    }

    /// What is known about the chosen ones, or about this folder.
    fn show_preview(&self, active: usize, chosen: &[usize]) {
        let window = self.window();
        let Some(rows) = self.rows(active) else {
            return;
        };
        let trash = self.here() == Some(Place::Trash);
        let shown = rows.shown();
        let entries: Vec<_> = chosen.iter().map(|&row| shown.entry(row)).collect();
        let paths: Vec<_> = chosen.iter().filter_map(|&row| rows.path(row)).collect();
        let paths = match (&paths[..], self.here()) {
            ([], Some(Place::Folder(here))) => vec![here],
            _ => paths,
        };
        let changes: Vec<_> = entries.iter().map(|e| (e.modified, e.size)).collect();
        let changed = |known: &Known| known.paths != paths || known.entries != changes;
        let new = self.state.borrow().preview.as_ref().is_none_or(changed);
        let folders = entries.iter().any(|entry| entry.kind.is_folder());
        let count = |row: usize| rows.count(shown.key(row)).map(|count| count.to_string());
        let day = if trash { "Deleted" } else { "Changed" };
        let mut picture = None;
        let (icon, name, kind, facts, action) = match &entries[..] {
            [] => {
                let here = if trash { "trash-2" } else { "folder" };
                let kind = if trash { "" } else { "Folder" };
                let known = !(shown.reading && shown.len() == 0);
                let items = known.then(|| shown.len().to_string());
                let action = if trash { "Empty Trash" } else { "New folder" };
                let name = window.get_name().to_string();
                (here, name, kind.to_owned(), vec![("Items", items)], action)
            }
            [one] => {
                let (icon, kind) = words::kind(&one.name, one.kind);
                let mut facts = Vec::new();
                if folders {
                    facts.push(("Items", count(chosen[0])));
                    facts.push(("Size", None));
                } else {
                    facts.push(("Size", Some(words::size(one.size))));
                }
                if icon == "image" {
                    let scale = window.window().scale_factor();
                    let side = |length: f64| (length * f64::from(scale)).ceil() as u32;
                    let high = side(file::PREVIEW_PICTURE_TALLEST);
                    picture = Some((side(2. * file::PREVIEW_WIDTH), high));
                    facts.push(("Taken", None));
                    facts.push(("Pixels", None));
                }
                facts.push((day, Some(words::day(one.modified))));
                let name = rows.name(one).to_string_lossy().into_owned();
                (icon, name, kind, facts, "Open")
            }
            many => {
                let mut kinds = many.iter().map(|one| words::kind(&one.name, one.kind).1);
                let first = kinds.next().unwrap_or_default();
                let kind = if kinds.all(|kind| kind == first) {
                    first
                } else {
                    String::new()
                };
                let size = many.iter().map(|one| one.size).sum();
                let size = (!folders).then(|| words::size(size));
                let name = format!("{} chosen", many.len());
                ("layers", name, kind, vec![("Size", size)], "Open")
            }
        };
        let action = if trash && !entries.is_empty() {
            "Put back"
        } else {
            action
        };
        window.set_known_icon(icon.into());
        window.set_known_name(name.into());
        window.set_known_kind(kind.into());
        window.set_known_action(action.into());
        let mut state = self.state.borrow_mut();
        if new {
            // The old picture belongs to something else.
            window.set_known_picture(slint::Image::default());
            let find = !entries.is_empty() && (folders || picture.is_some());
            let finder = find.then(|| Finder::start(paths.clone(), picture, self.teller()));
            state.preview = Some(Known {
                paths,
                entries: changes,
                facts,
                finder,
            });
        } else if let Some(known) = &mut state.preview {
            // What was found out already stays; only the number of items can be new.
            for (name, value) in facts {
                let mut old = known.facts.iter_mut().filter(|old| old.0 == name);
                if let (Some(old), true) = (old.next(), value.is_some()) {
                    old.1 = value;
                }
            }
        }
        let Some(known) = &mut state.preview else {
            return;
        };
        if let Some(found) = known.finder.as_ref().and_then(Finder::take) {
            known.finder = None;
            if picture.is_some() {
                let taken = found.taken.as_deref().and_then(words::camera_day);
                let pixels = found.pixels.map(|(w, h)| format!("{w} × {h}"));
                // Without an answer there is no such line.
                known.facts.retain_mut(|(name, value)| {
                    match *name {
                        "Taken" => value.clone_from(&taken),
                        "Pixels" => value.clone_from(&pixels),
                        _ => {}
                    }
                    value.is_some()
                });
                if let Some(pixels) = found.picture {
                    window.set_known_picture(slint::Image::from_rgba8_premultiplied(pixels));
                }
            } else {
                for (_, value) in known.facts.iter_mut().filter(|(name, _)| *name == "Size") {
                    *value = Some(words::size(found.size));
                }
            }
        }
        let facts = known.facts.iter().map(|(name, value)| ui::Fact {
            name: (*name).into(),
            value: value.as_deref().unwrap_or_default().into(),
            waits: value.is_none(),
        });
        let facts: Vec<_> = facts.collect();
        let old: Vec<_> = window.get_known().iter().collect();
        if old != facts {
            window.set_known(ModelRc::new(VecModel::from(facts)));
        }
    }

    // ---- Choosing and opening

    fn clicked(&self, column: usize, row: usize, more: bool, range: bool) {
        let Some(rows) = self.rows(column) else {
            return;
        };
        rows.click(row, more, range);
        self.state.borrow_mut().wanted = None;
        self.choice_changed(column);
    }

    /// In columns, the chosen folder opens in the next one.
    fn choice_changed(&self, column: usize) {
        let window = self.window();
        if window.get_view() == COLUMNS {
            window.set_active(column as i32);
            let next = self.rows(column).and_then(|rows| {
                let chosen = rows.chosen_rows();
                let &[row] = &chosen[..] else { return None };
                let folder = rows.shown().entry(row).kind.is_folder();
                let path = rows.path(row).filter(|_| folder)?;
                Some(Place::Folder(path))
            });
            self.show_next(column, next);
        }
        self.show_state();
    }

    fn show_next(&self, column: usize, next: Option<Place>) {
        let (here, trash) = {
            let state = self.state.borrow();
            let place = |at: usize| state.open.get(at).map(|open| open.pane.place.clone());
            if place(column + 1) == next && state.open.len() <= column + 2 {
                return;
            }
            (
                place(state.open.len() - 1),
                place(column) == Some(Place::Trash),
            )
        };
        // Nothing in the trash opens.
        let next = next.filter(|_| !trash);
        let open = next.map(|place| {
            let open = self.open_pane(&place);
            open.pane.wait(SOON);
            if let Some(shown) = open.pane.take() {
                self.lay(&shown);
                open.rows.show(shown);
            }
            open
        });
        while self.shelves.row_count() > column + 1 {
            self.shelves.remove(self.shelves.row_count() - 1);
        }
        let mut state = self.state.borrow_mut();
        state.open.truncate(column + 1);
        if let Some(open) = open {
            self.shelves.push(ui::Shelf {
                files: ModelRc::from(open.rows.clone()),
                start: -1,
            });
            state.open.push(open);
        }
        drop(state);
        if let (Some(here), Some(now)) = (here, self.here())
            && here != now
        {
            self.remember(here);
        }
        self.show_where();
    }

    fn opened(&self, column: usize, row: usize) {
        let Some(rows) = self.rows(column) else {
            return;
        };
        let trash = self.here() == Some(Place::Trash);
        if trash || row >= rows.row_count() {
            return;
        }
        let mut open = vec![row];
        if rows.is_chosen(row) {
            open = rows.chosen_rows();
        }
        if let &[row] = &open[..]
            && rows.shown().entry(row).kind.is_folder()
        {
            // In columns it is open already.
            if self.window().get_view() != COLUMNS
                && let Some(path) = rows.path(row)
            {
                self.go(Place::Folder(path));
            }
            return;
        }
        for row in open {
            let folder = rows.shown().entry(row).kind.is_folder();
            if let Some(path) = rows.path(row).filter(|_| !folder) {
                self.open_file(path);
            }
        }
    }

    /// With the app that is meant for it.
    fn open_file(&self, path: PathBuf) {
        // What starts here could use the helper, too. If it is always on, nobody thinks of it.
        let downloads = {
            let state = self.state.borrow();
            let spot = state.spots.iter().find(|spot| spot.icon == "download");
            spot.and_then(|spot| spot.place.folder().map(Path::to_path_buf))
        };
        let risky =
            sudo::is_on() && sudo::is_always() && sudo::is_risky(&path, downloads.as_deref());
        let (true, Some(app)) = (risky, self.me.upgrade()) else {
            return self.start_file(path);
        };
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let mut question = question(
            format!("Open “{name}”?"),
            "It's from the internet and could change the whole system.".into(),
            "",
            &["Cancel", "Open"],
        );
        question.icon = "alert-triangle".into();
        app.ask(Ask {
            question,
            words: String::new(),
            then: Box::new(move |app, button, _| {
                if button == 1 {
                    app.start_file(path);
                }
            }),
        });
    }

    fn start_file(&self, path: PathBuf) {
        let (say, tell) = (self.tell.clone(), self.teller());
        let shop = self.getter.borrow().shop.clone();
        thread::spawn(move || {
            let mut open = Command::new("gio");
            open.arg("open").arg(&path).stdin(Stdio::null());
            let mut open = || {
                let opened = open.stdout(Stdio::null()).stderr(Stdio::null()).status();
                opened.is_ok_and(|status| status.success())
            };
            let found = openers::find(&path);
            if film::opens(&found) && is_film(&path) && !shop.has_it() {
                let _ = say.send(Told::Needs(path));
                tell();
                return;
            }
            // With several and none of them set, the system would take any.
            if (found.apps.len() > 1 && !openers::is_set(&found.kind)) || !open() {
                let _ = say.send(Told::Unopened(path, found));
                tell();
            }
        });
    }

    /// A video, and no decoder yet: it opens as soon as that is here.
    fn get_decoder(&self, path: PathBuf) {
        let me = self.me.clone();
        let getter = self.getter.borrow().clone();
        getter.ask(move || {
            if let Some(app) = me.upgrade() {
                app.start_file(path);
            }
        });
    }

    /// Where the decoder comes from. In tests, from somewhere else.
    pub fn decoder_from(&self, shop: Arc<dyn Shop>) {
        let asking = self.getter.borrow().asks.clone();
        *self.getter.borrow_mut() = Getter::new(shop, asking);
    }

    /// `others`: these are all apps there are, not those that say they open it.
    fn ask_opener(&self, path: PathBuf, openers: Openers, others: bool) {
        let window = self.window();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let apps: Vec<SharedString> = openers.apps.iter().map(|app| (&*app.name).into()).collect();
        let icons: Vec<SharedString> = openers.apps.iter().map(|app| (&*app.icon).into()).collect();
        let kind = path.extension().filter(|_| !openers.kind.is_empty());
        let kind = kind.map(|ending| ending.to_string_lossy().to_uppercase());
        window.set_opening(ui::Opening {
            title: match apps.is_empty() {
                true => format!("No app here opens “{name}”"),
                false => format!("What should open “{name}”?"),
            }
            .into(),
            others: !others && !apps.is_empty(),
            icons: ModelRc::new(VecModel::from(icons)),
            apps: ModelRc::new(VecModel::from(apps)),
            always: match kind {
                Some(kind) => format!("Always for {kind}"),
                None => "Always for this kind".into(),
            }
            .into(),
        });
        self.state.borrow_mut().opening = Some((path, openers));
        window.invoke_ask_opener();
    }

    fn opener_answered(&self, which: i32, always: bool) {
        let Some((path, mut openers)) = self.state.borrow_mut().opening.take() else {
            return;
        };
        if which == -1 {
            openers.apps = openers::all();
            // The question closes first.
            let app = self.me.clone();
            slint::Timer::single_shot(Duration::ZERO, move || {
                if let Some(app) = app.upgrade() {
                    app.ask_opener(path, openers, true);
                }
            });
            return;
        }
        let picked = usize::try_from(which).ok();
        let Some(app) = picked.and_then(|which| openers.apps.get(which)).cloned() else {
            return;
        };
        let weak = self.window.clone();
        thread::spawn(move || {
            if always && !openers.kind.is_empty() {
                openers::always(&openers.kind, &app.id);
            }
            if !openers::start(&app.id, &[path]) {
                let _ = weak.upgrade_in_event_loop(move |window| {
                    let toasts = window.global::<ui::Toasts>();
                    toasts.invoke_say(format!("{} didn't start", app.name).into(), "".into());
                });
            }
        });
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
        let column = self.active();
        let Some(rows) = self.rows(column) else {
            return;
        };
        let Some(row) = rows.starting_with(&text) else {
            return;
        };
        let window = self.window();
        if window.get_view() == COLUMNS {
            self.clicked(column, row, false, false);
            window.invoke_go_on_from(row as i32);
        } else {
            window.set_current(row as i32);
            window.invoke_enter();
        }
    }

    // ---- Dragging

    /// Where something goes that is dropped there: into a folder in the list, or the list's own.
    fn target(&self, column: usize, folder: i32) -> Option<Place> {
        let state = self.state.borrow();
        let open = state.open.get(column)?;
        match folder {
            ..0 => Some(open.pane.place.clone()),
            _ if open.pane.place == Place::Trash => None,
            row => open.rows.path(row as usize).map(Place::Folder),
        }
    }

    fn takes(&self, to: &Place) -> bool {
        let state = self.state.borrow();
        if let Some((paths, moves)) = &state.guests {
            return match to {
                Place::Trash => *moves,
                Place::Folder(to) => {
                    !to.as_os_str().is_empty()
                        && !paths.iter().all(|path| path.parent() == Some(to))
                        && !paths.iter().any(|path| to.starts_with(path))
                }
            };
        }
        let Some(from) = state.open.get(state.dragged) else {
            return false;
        };
        // Things in the trash are put back, not moved.
        let Some(folder) = from.folder() else {
            return false;
        };
        match to {
            Place::Trash => true,
            Place::Folder(to) if to.as_os_str().is_empty() || to == folder => false,
            Place::Folder(to) => {
                let inside = to.strip_prefix(folder).ok();
                let into = inside.and_then(|rest| rest.components().next());
                let into = into.and_then(|first| from.rows.shown().find(first.as_os_str()));
                !into.is_some_and(|row| from.rows.is_chosen(row))
            }
        }
    }

    fn dropped(self: &Rc<Self>, to: Place, copy: bool) {
        let guests = self.state.borrow().guests.clone();
        let paths = match guests {
            Some((paths, _)) => paths,
            None => {
                let from = self.state.borrow().dragged;
                let Some(rows) = self.rows(from) else { return };
                rows.chosen_paths()
            }
        };
        match to {
            Place::Trash => self.trash(paths),
            Place::Folder(folder) => {
                // To another disk it is a copy, as nobody expects a stick's files to leave it.
                let disk = |path: &Path| fs::symlink_metadata(path).map(|meta| meta.dev()).ok();
                let other = paths.first().and_then(|path| disk(path)) != disk(&folder);
                self.put(paths, folder, copy || other);
            }
        }
    }

    // ---- The menu and the keys

    fn place_menu(&self, row: usize, x: f32, y: f32) {
        let spot = self.state.borrow().spots.get(row).cloned();
        let Some(spot) = spot else { return };
        if !spot.is_disk || spot.stick.as_ref().is_some_and(|stick| self.waits(stick)) {
            return;
        }
        let mut items = vec![item(Act::OpenStick, "Open", "external-link", "")];
        if spot.stick.is_some() {
            items.push(item(Act::Eject, "Eject", "eject", ""));
        }
        if spot.device.is_some() {
            items.push(line());
            // Only what was plugged in.
            if spot.stick.as_ref().is_some_and(|stick| !stick.read_only) {
                items.push(item(Act::Format, "Format", "refresh-cw", ""));
            }
            items.push(item(Act::Disks, "Show in Disks", "hard-drive", ""));
            items.push(line());
            items.push(item(Act::DiskProperties, "Properties", "info", ""));
        }
        self.show_menu(items, x, y);
        self.state.borrow_mut().menu_spot = Some(spot);
    }

    fn show_menu(&self, items: Vec<(Option<Act>, ui::MenuItem)>, x: f32, y: f32) {
        let (acts, items): (Vec<_>, Vec<_>) = items.into_iter().unzip();
        let items = ModelRc::new(VecModel::from(items));
        let ticket = self.window().invoke_show_menu(items, x, y);
        self.state.borrow_mut().menu = (ticket, acts);
    }

    /// What was picked for something on the left.
    fn act_on_place(self: &Rc<Self>, act: Act) {
        let Some(spot) = self.state.borrow_mut().menu_spot.take() else {
            return;
        };
        let device = spot.device;
        match (act, spot.stick) {
            (Act::OpenStick, Some(stick)) if self.waits(&stick) => {}
            (Act::OpenStick, Some(stick)) if sticks::place(&stick).is_none() => {
                self.open_stick(stick);
            }
            (Act::OpenStick, _) => self.go(spot.place),
            (Act::Eject, Some(stick)) => self.eject(&stick),
            (Act::Format | Act::Disks, _) => {
                let keeper = self.state.borrow().keeper.clone();
                keeper.show_disks(device.as_deref(), act == Act::Format);
            }
            (Act::DiskProperties, _) => {
                if let Some(device) = device {
                    let keeper = self.state.borrow().keeper.clone();
                    keeper.show_properties(Of::Disk(device));
                }
            }
            _ => {}
        }
    }

    fn menu(&self, column: usize, row: i32, x: f32, y: f32) {
        let trash = self.here() == Some(Place::Trash);
        let one = self
            .rows(column)
            .is_some_and(|rows| rows.chosen_count() == 1);
        let mut items = Vec::new();
        if trash && row >= 0 {
            items.push(item(Act::PutBack, "Put back", "rotate-ccw", ""));
            items.push(line());
            items.push(item(Act::Delete, "Delete for good", "trash-2", "Delete"));
        } else if trash {
            if self.rows(0).is_some_and(|rows| rows.row_count() > 0) {
                items.push(item(Act::EmptyTrash, "Empty Trash", "trash-2", ""));
            }
        } else if row >= 0 {
            items.push(item(Act::Open, "Open", "external-link", "Enter"));
            items.push(line());
            items.push(item(Act::Cut, "Cut", "scissors", "Ctrl X"));
            items.push(item(Act::Copy, "Copy", "copy", "Ctrl C"));
            if one {
                items.push(item(Act::Rename, "Rename", "edit-2", "F2"));
            }
            items.push(line());
            items.push(item(Act::Trash, "Move to Trash", "trash-2", "Delete"));
            items.push(line());
            items.push(item(Act::Properties, "Properties", "info", "Alt Enter"));
        } else if self.is_desk() {
            items.push(item(Act::NewFolder, "New folder", "folder-plus", ""));
            if held::get().is_some() {
                items.push(item(Act::Paste, "Paste", "clipboard", "Ctrl V"));
            }
            items.push(line());
            let mut order = item(Act::SortBy, "Sort by", "list", "");
            let (current, arranged, size) = {
                let state = self.state.borrow();
                let (likes, cells) = (&state.likes, &state.cells);
                (likes.sort_by, cells.is_arranged(), likes.desk_size)
            };
            let orders = ["Name", "Changed", "Size", "Kind"].into_iter().enumerate();
            let orders = orders.map(|(i, name)| ui::SubItem {
                text: name.into(),
                tick: i as i32 == current && !arranged,
                ..Default::default()
            });
            order.1.items = ModelRc::new(VecModel::from(orders.collect::<Vec<_>>()));
            items.push(order);
            let mut sizes = item(Act::IconSize, "Icon size", "grid", "");
            let names = ["Small", "Medium", "Large"].into_iter().enumerate();
            let names = names.map(|(i, name)| ui::SubItem {
                text: name.into(),
                tick: i as i32 == size,
                ..Default::default()
            });
            sizes.1.items = ModelRc::new(VecModel::from(names.collect::<Vec<_>>()));
            items.push(sizes);
            items.push(line());
            items.push(item(Act::Wallpaper, "Change wallpaper", "image", ""));
            items.push(item(Act::Terminal, "Open in Terminal", "terminal", ""));
        } else {
            items.push(item(
                Act::NewFolder,
                "New folder",
                "folder-plus",
                "Ctrl Shift N",
            ));
            if held::get().is_some() {
                items.push(item(Act::Paste, "Paste", "clipboard", "Ctrl V"));
            }
            items.push(line());
            let mut hidden = item(Act::Hidden, "Hidden files", "eye", "Ctrl H");
            hidden.1.tick = self.state.borrow().likes.hidden;
            items.push(hidden);
            items.push(line());
            items.push(item(Act::Properties, "Properties", "info", "Alt Enter"));
        }
        if items.is_empty() {
            return;
        }
        self.show_menu(items, x, y);
    }

    fn everything(&self, column: usize) {
        if let Some(rows) = self.rows(column) {
            rows.choose_all();
        }
        self.choice_changed(column);
    }

    fn act(self: &Rc<Self>, act: Act) {
        let column = self.active();
        let Some(rows) = self.rows(column) else {
            return;
        };
        let trash = self.here() == Some(Place::Trash);
        let chosen = rows.chosen_paths();
        log::debug!("{act:?}, {} chosen", chosen.len());
        match act {
            Act::OpenStick | Act::Eject | Act::Format | Act::Disks | Act::DiskProperties => {
                self.act_on_place(act);
            }
            Act::Open => {
                if let Some(&row) = rows.chosen_rows().first() {
                    self.opened(column, row);
                }
            }
            Act::Copy | Act::Cut if !trash && !chosen.is_empty() => {
                held::put(Held::new(chosen, act == Act::Cut));
            }
            Act::Paste => self.paste(),
            Act::Rename if !trash => {
                if let [path] = &chosen[..] {
                    let name = path.file_name().unwrap_or_default();
                    self.ask_name(path.clone(), name.to_string_lossy().into(), "");
                }
            }
            Act::Trash if trash => self.act(Act::Delete),
            Act::Trash if !chosen.is_empty() => self.trash(chosen),
            Act::NewFolder => self.ask_folder("New folder".into(), ""),
            Act::NewWindow => {
                let keeper = self.state.borrow().keeper.clone();
                keeper.show_folder(self.here().as_ref().and_then(Place::folder));
            }
            // Of the folder itself, if nothing in it is chosen.
            Act::Properties if !trash => {
                let here = self
                    .here()
                    .and_then(|here| here.folder().map(Path::to_path_buf));
                let of = if chosen.is_empty() {
                    here.into_iter().collect()
                } else {
                    chosen
                };
                if !of.is_empty() {
                    let keeper = self.state.borrow().keeper.clone();
                    keeper.show_properties(Of::Things(of));
                }
            }
            Act::Wallpaper => self.state.borrow().keeper.clone().show_wallpapers(),
            Act::Terminal => {
                if let Some(folder) = self.here().as_ref().and_then(Place::folder) {
                    self.state.borrow().keeper.clone().show_terminal(folder);
                }
            }
            // The desktop is one folder, and stays.
            Act::Hidden | Act::Up | Act::Back | Act::Forward | Act::Close if self.is_desk() => {}
            Act::Hidden => {
                let on = self.state.borrow().likes.hidden;
                self.show_hidden(!on);
            }
            Act::Undo | Act::Redo => self.undo(act == Act::Redo),
            Act::Up => {
                let Some(Place::Folder(here)) = self.here() else {
                    return;
                };
                let spots = &self.state.borrow().spots.clone();
                // Over a stick there is nothing of interest.
                let top = |spot: &Spot| spot.is_disk && spot.place.folder() == Some(&here);
                if let Some(up) = here.parent().filter(|_| !spots.iter().any(top)) {
                    self.go(Place::Folder(up.to_path_buf()));
                }
            }
            Act::Back | Act::Forward => self.travel(act == Act::Back),
            Act::Again => {
                for open in &mut self.state.borrow_mut().open {
                    open.pane.again();
                }
            }
            Act::PutBack => {
                let trashed = self.chosen_trashed();
                if !trashed.is_empty() {
                    self.put_back(trashed);
                }
            }
            Act::Delete if !trash => self.ask_delete_here(chosen),
            Act::Delete => {
                let trashed = self.chosen_trashed();
                if !trashed.is_empty() {
                    self.ask_delete(Arc::new(trashed), false);
                }
            }
            Act::EmptyTrash => {
                let all = rows.shown().trashed.clone();
                if !all.is_empty() {
                    self.ask_delete(all, true);
                }
            }
            Act::Everything => self.everything(column),
            // The same as the x of the window.
            Act::Close => {
                if let CloseRequestResponse::HideWindow = self.close() {
                    let _ = self.window().hide();
                }
            }
            Act::Copy
            | Act::Cut
            | Act::Rename
            | Act::Trash
            | Act::Properties
            | Act::SortBy
            | Act::IconSize => {}
        }
    }

    fn travel(&self, back: bool) {
        let Some(here) = self.here() else { return };
        let place = {
            let mut state = self.state.borrow_mut();
            let state = &mut *state;
            let (from, to) = match back {
                true => (&mut state.back, &mut state.forward),
                false => (&mut state.forward, &mut state.back),
            };
            // Folders that are gone by now are left out.
            let there = |place: &Place| {
                place
                    .folder()
                    .is_none_or(|folder| match fs::metadata(folder) {
                        Ok(meta) => meta.is_dir(),
                        Err(error) => error.kind() == ErrorKind::PermissionDenied,
                    })
            };
            let place = loop {
                match from.pop() {
                    Some(place) if place != here && there(&place) => break Some(place),
                    Some(_) => {}
                    None => break None,
                }
            };
            if place.is_some() {
                to.push(here.clone());
            }
            place
        };
        match place {
            Some(place) => {
                let columns = self.window().get_view() == COLUMNS;
                let from = match (&here, &place) {
                    _ if columns => None,
                    (Place::Folder(here), Place::Folder(to)) if here.parent() == Some(to) => {
                        here.file_name().map(OsStr::to_owned)
                    }
                    _ => None,
                };
                self.open_at(place, from);
            }
            None => self.show_where(),
        }
    }

    // ---- Questions

    fn ask(self: &Rc<Self>, ask: Ask) {
        self.state.borrow_mut().asks.push_back(ask);
        self.ask_next();
    }

    fn ask_next(&self) {
        let ask = {
            let mut state = self.state.borrow_mut();
            if state.asking.is_some() {
                return;
            }
            let Some(ask) = state.asks.pop_front() else {
                return;
            };
            ask
        };
        let dialogs = self
            .window()
            .global::<ui::Dialogs>()
            .invoke_ask(ask.question, ask.words.into());
        self.state.borrow_mut().asking = Some((dialogs, ask.then));
    }

    fn answered(self: &Rc<Self>, ticket: i32, button: i32, words: SharedString) {
        let asking = self.state.borrow_mut().asking.take();
        let Some((_, then)) = asking.filter(|(mine, _)| *mine == ticket) else {
            return;
        };
        // The question closes first, so that the next one gets the keyboard.
        let app = self.clone();
        Timer::single_shot(Duration::ZERO, move || {
            then(&app, button, words);
            app.ask_next();
        });
    }

    /// Tells something that can't be missed.
    fn tell(self: &Rc<Self>, title: String, text: String) {
        self.ask(Ask {
            question: question(title, text, "", &["OK"]),
            words: String::new(),
            then: Box::new(|_, _, _| {}),
        });
    }

    fn ask_name(self: &Rc<Self>, path: PathBuf, name: String, trouble: &str) {
        self.ask(Ask {
            question: question(
                "Rename".into(),
                trouble.into(),
                "Name",
                &["Cancel", "Rename"],
            ),
            words: name.clone(),
            then: Box::new(move |app, button, words| {
                if button != 1 || *words == *name {
                    return;
                }
                match sudo::rename(&path, words.as_str().as_ref()) {
                    Ok(done) => {
                        if app.is_desk() {
                            let old = path.file_name().unwrap_or_default();
                            let mut state = app.state.borrow_mut();
                            state.cells.renamed(old, words.as_str().as_ref());
                        }
                        app.read_helped_again();
                        app.did(done);
                        app.want(path.parent(), [words.as_str().into()]);
                    }
                    Err(fault) => app.ask_name(path, words.into(), &fault.to_string()),
                }
            }),
        });
    }

    fn ask_folder(self: &Rc<Self>, name: String, trouble: &str) {
        let Some(Place::Folder(folder)) = self.here() else {
            return;
        };
        self.ask(Ask {
            question: question(
                "New folder".into(),
                trouble.into(),
                "Name",
                &["Cancel", "Create"],
            ),
            words: name,
            then: Box::new(move |app, button, words| {
                if button != 1 {
                    return;
                }
                match sudo::new_folder(&folder, words.as_str().as_ref()) {
                    Ok((path, done)) => {
                        app.read_helped_again();
                        app.did(done);
                        app.want(Some(&folder), path.file_name().map(OsStr::to_owned));
                    }
                    Err(fault) => app.ask_folder(words.into(), &fault.to_string()),
                }
            }),
        });
    }

    fn ask_delete(self: &Rc<Self>, trashed: Arc<Vec<Trashed>>, all: bool) {
        let title = match &trashed[..] {
            _ if all => "Empty the Trash?".into(),
            [one] => delete_title(one.from.as_deref().unwrap_or(&one.item), 1),
            [first, ..] => delete_title(&first.item, trashed.len()),
            [] => return,
        };
        let paths = trashed.iter().map(|one| one.item.clone()).collect();
        self.ask_gone(title, paths, move |app| {
            let touches = work::folders(trashed.iter().map(|one| &*one.item));
            app.work(Deed::Delete, None, Some(touches), move |control, talk| {
                sudo::run(Way::Empty(trashed.to_vec()), control, talk)
            });
        });
    }

    /// Without the Trash.
    fn ask_delete_here(self: &Rc<Self>, paths: Vec<PathBuf>) {
        let Some(first) = paths.first() else { return };
        let title = delete_title(first, paths.len());
        self.ask_gone(title, paths.clone(), move |app| {
            let touches = work::folders(paths.iter().map(PathBuf::as_path));
            app.work(Deed::Delete, None, Some(touches), move |control, talk| {
                sudo::run(Way::Delete(paths), control, talk)
            });
        });
    }

    fn ask_gone(
        self: &Rc<Self>,
        title: String,
        paths: Vec<PathBuf>,
        delete: impl FnOnce(&Rc<App>) + 'static,
    ) {
        // Asking once is enough.
        if self.state.borrow().asking.is_some() {
            return;
        }
        let mut question = question(
            title,
            "This can't be undone.".into(),
            "",
            &["Cancel", "Delete"],
        );
        question.buttons = buttons(&["Cancel", "Delete"], true);
        let control = Control::new();
        let counts = control.clone();
        self.ask(Ask {
            question,
            words: String::new(),
            then: Box::new(move |app, button, _| {
                counts.stop();
                if button == 1 {
                    delete(app);
                }
            }),
        });
        // Other people's things may be in there, also where only root can look.
        let ticket = self
            .state
            .borrow()
            .asking
            .as_ref()
            .map(|(ticket, _)| *ticket);
        let (true, Some(ticket)) = (sudo::is_on(), ticket) else {
            return;
        };
        let (say, tell) = (self.tell.clone(), self.teller());
        thread::spawn(move || {
            if let Ok(count) = sudo::count(&paths, &control, |_| {}) {
                let _ = say.send(Told::Inside(ticket, count));
                tell();
            }
        });
    }

    fn show_inside(&self, ticket: i32, count: &Count) {
        let asks = matches!(&self.state.borrow().asking, Some((now, _)) if *now == ticket);
        if !asks || count.files + count.folders + count.closed == 0 {
            return;
        }
        let window = self.window();
        let dialogs = window.global::<ui::Dialogs>();
        let mut question = dialogs.get_question();
        question.text = format!("{} inside. {}", words::inside(count), question.text).into();
        dialogs.set_question(question);
    }

    fn ask_clash(self: &Rc<Self>, clash: &Clash, again: bool, reply: Sender<(OnClash, bool)>) {
        let name = clash.to.file_name().unwrap_or_default().to_string_lossy();
        let (last, does) = match clash.both_folders {
            true => ("Merge", OnClash::Merge),
            false => ("Replace", OnClash::Replace),
        };
        let words: Vec<String> = ["Skip", "Keep both", last]
            .iter()
            .map(|word| match again {
                true => format!("{word}, all"),
                false => (*word).into(),
            })
            .collect();
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        self.ask(Ask {
            question: question(
                format!("“{name}” is already there"),
                String::new(),
                "",
                &words,
            ),
            words: String::new(),
            then: Box::new(move |_, button, _| {
                let answer = match button {
                    0 => OnClash::Skip,
                    1 => OnClash::KeepBoth,
                    2 => does,
                    _ => OnClash::Stop,
                };
                let _ = reply.send((answer, again));
            }),
        });
    }

    // ---- Work

    /// Something was done that can be undone.
    fn did(&self, done: Done) {
        self.toast.set(None);
        self.history.lock().unwrap().add(done);
    }

    /// Chooses these when they show up.
    fn want(&self, folder: Option<&Path>, names: impl IntoIterator<Item = OsString>) {
        let names: Vec<_> = names.into_iter().collect();
        if let (Some(folder), false) = (folder, names.is_empty()) {
            self.state.borrow_mut().wanted = Some((folder.to_path_buf(), names));
            let columns = 0..self.state.borrow().open.len();
            columns.for_each(|column| self.choose_wanted(column));
        }
    }

    /// Starts something on a thread of its own.
    fn work(
        &self,
        deed: Deed,
        to: Option<String>,
        touches: Option<Vec<PathBuf>>,
        run: impl FnOnce(&Control, &mut dyn Talk) -> Report + Send + 'static,
    ) {
        let (id, control) = {
            let mut state = self.state.borrow_mut();
            state.next += 1;
            let work = Work::new(state.next, deed, to, touches);
            work.control.pause(state.holds);
            let made = (work.id, work.control.clone());
            state.works.push(work);
            made
        };
        let deleting = (deed == Deed::Delete).then(|| self.deleting.clone());
        if let Some(deleting) = &deleting {
            deleting.add(true);
        }
        let (say, tell) = (self.tell.clone(), self.teller());
        let send = move |told| {
            let _ = say.send(told);
            tell();
        };
        let mut talker = Talker {
            id,
            tell: send,
            always: [None; 2],
            asked: false,
        };
        thread::Builder::new()
            .name("files-work".into())
            .spawn(move || {
                let report = run(&control, &mut talker);
                (talker.tell)(Told::Ended(id, report));
                if let Some(deleting) = deleting {
                    deleting.add(false);
                }
            })
            .expect("there is room for a thread");
        // It shows itself even if it says nothing until then.
        let weak = self.window.clone();
        Timer::single_shot(LONG, move || {
            if let Some(window) = weak.upgrade() {
                window.invoke_news();
            }
        });
    }

    fn trash(&self, paths: Vec<PathBuf>) {
        let touches = work::folders(paths.iter().map(PathBuf::as_path));
        self.work(Deed::Trash, None, Some(touches), move |control, talk| {
            sudo::run(Way::Trash(paths), control, talk)
        });
    }

    /// Looks for what was cut off the last time, on all disks.
    fn clean_up(&self) {
        let (say, tell) = (self.tell.clone(), self.teller());
        thread::spawn(move || {
            engine::clean_up();
            let left = engine::leftovers();
            if !left.is_empty() {
                let _ = say.send(Told::Leftovers(left));
                tell();
            }
        });
    }

    fn chosen_trashed(&self) -> Vec<Trashed> {
        let Some(rows) = self.rows(0) else {
            return Vec::new();
        };
        let chosen = rows.chosen_rows();
        let shown = rows.shown();
        let trashed = chosen.into_iter().filter_map(|row| shown.trashed(row));
        trashed.cloned().collect()
    }

    fn put_back(&self, trashed: Vec<Trashed>) {
        let touches = trashed
            .iter()
            .flat_map(|one| [Some(&*one.item), one.from.as_deref()]);
        let touches = work::folders(touches.flatten());
        self.work(Deed::PutBack, None, Some(touches), move |control, talk| {
            sudo::run(Way::PutBack(trashed), control, talk)
        });
    }

    fn paste(&self) {
        let Some(Place::Folder(folder)) = self.here() else {
            return;
        };
        let Some(held) = held::get() else {
            return;
        };
        if held.cut {
            held::forget();
        }
        self.put(held.paths(), folder, !held.cut);
    }

    fn put(&self, paths: Vec<PathBuf>, folder: PathBuf, copy: bool) {
        // Cut and pasted where they are: nothing to do.
        if !copy && paths.iter().all(|path| path.parent() == Some(&folder)) {
            return;
        }
        let way = places::way(&self.state.borrow().spots, &Place::Folder(folder.clone()));
        let to = way.into_iter().next_back().map(|(name, _)| name);
        let deed = if copy { Deed::Copy } else { Deed::Move };
        let mut touches = paths.clone();
        touches.push(folder.clone());
        let way = match copy {
            true => Way::Copy(paths, folder),
            false => Way::Move(paths, folder),
        };
        self.work(deed, to, Some(touches), move |control, talk| {
            sudo::run(way, control, talk)
        });
    }

    fn undo(&self, redo: bool) {
        self.toast.set(None);
        let (history, undoing) = (self.history.clone(), self.undoing.clone());
        let deed = if redo { Deed::Redo } else { Deed::Undo };
        self.work(deed, None, None, move |control, talk| {
            let _turn = undoing.lock().unwrap();
            // Not held meanwhile: the window adds to it.
            let back = history.lock().unwrap().take(redo);
            let with = |keep: &mut dyn FnMut(&mut History)| keep(&mut history.lock().unwrap());
            back.map(|back| back.run_by(|done| sudo::undo(done, control, talk), with))
                .unwrap_or_default()
        });
    }

    fn hear(&self, told: Told) {
        match told {
            Told::Progress(id, now) => {
                let mut state = self.state.borrow_mut();
                let Some(work) = state.works.iter_mut().find(|work| work.id == id) else {
                    return;
                };
                let first = !work.told && work.deed == Deed::Delete;
                work.progress(now);
                drop(state);
                // By now it's out of the trash.
                if first {
                    self.read_trash_again();
                }
            }
            Told::Leftovers(left) => {
                let touches = Some(left.clone());
                self.work(Deed::Delete, None, touches, move |control, talk| {
                    engine::finish(&left, control, talk)
                });
            }
            Told::Unopened(path, openers) => self.ask_opener(path, openers, false),
            Told::Needs(path) => self.get_decoder(path),
            Told::Getter(run, step) => {
                let getter = self.getter.borrow().clone();
                getter.told(run, step);
            }
            Told::Clash(clash, again, reply) => {
                if let Some(app) = self.me.upgrade() {
                    app.ask_clash(&clash, again, reply);
                }
            }
            Told::Ended(id, report) => self.ended(id, report),
            Told::Sticks(sticks) => {
                self.state.borrow_mut().sticks = sticks;
                self.disks_changed();
            }
            Told::Opened(stick, result) => self.stick_opened(&stick, result),
            Told::Ejected(sticks, result) => self.ejected(&sticks, result),
            Told::Inside(ticket, count) => self.show_inside(ticket, &count),
            Told::Sudo(offers) => {
                self.window().set_offers_sudo(offers);
                self.sudo_changed();
            }
            Told::MaySudo(answer, password) => {
                if let Some(app) = self.me.upgrade() {
                    app.may_sudo(answer, password);
                }
            }
        }
    }

    fn ended(&self, id: u64, report: Report) {
        let work = {
            let mut state = self.state.borrow_mut();
            let at = state.works.iter().position(|work| work.id == id);
            at.map(|at| state.works.remove(at))
        };
        let Some(work) = work else { return };
        log::debug!(
            "{:?} ended after {:.0?}: {} done, {} problems, {:?}",
            work.deed,
            work.start.elapsed(),
            report.done.steps.len(),
            report.problems.len(),
            report.ended
        );
        let trouble = work::trouble(work.deed, &report);
        let hurt = self.maybe_hurt(&work, &report);
        let count = report.done.steps.len();
        match work.deed {
            Deed::Copy | Deed::Move => {
                let folder = report.placed.first().and_then(|path| path.parent());
                let names = report.placed.iter().filter_map(|path| path.file_name());
                self.want(folder, names.map(OsStr::to_owned));
                self.did(report.done);
            }
            Deed::Trash => {
                let text = match &report.done.steps[..] {
                    [Step::Trashed(one)] => {
                        let name = one.from.as_deref().and_then(Path::file_name);
                        let name = name.unwrap_or_default().to_string_lossy();
                        format!("“{name}” is in the Trash")
                    }
                    _ => format!("{} are in the Trash", words::items(count as u64)),
                };
                self.did(report.done);
                if count > 0 {
                    let window = self.window();
                    let toasts = window.global::<ui::Toasts>();
                    self.toast
                        .set(Some(toasts.invoke_say(text.into(), "Undo".into())));
                }
            }
            Deed::PutBack | Deed::Delete | Deed::Undo | Deed::Redo => {}
        }
        self.read_trash_again();
        self.read_helped_again();
        let state = self.state.borrow();
        if state.closing && state.works.iter().all(|work| work.deed == Deed::Delete) {
            let _ = self.window().hide();
            return;
        }
        drop(state);
        let (Some((title, text)), Some(app)) = (trouble, self.me.upgrade()) else {
            return;
        };
        if hurt.is_empty() {
            return app.tell(title, text);
        }
        Timer::single_shot(PULLED, move || {
            let is_hurt = |stick: &&Volume| stick.is_in() && app.has_stick(stick);
            let (title, text) = match hurt.iter().find(is_hurt) {
                Some(stick) => sticks::needs_repair(stick),
                None => (title, text),
            };
            app.tell(title, text);
        });
    }

    /// A trash on another disk isn't followed.
    fn read_trash_again(&self) {
        for open in &mut self.state.borrow_mut().open {
            if open.pane.place == Place::Trash {
                open.pane.again();
            }
        }
    }

    /// What takes a little longer shows at the bottom.
    fn show_works(&self) {
        let state = self.state.borrow();
        let long = state
            .works
            .iter()
            .filter(|work| work.start.elapsed() >= LONG);
        let rows: Vec<ui::Work> = long
            .map(|work| ui::Work {
                icon: work.deed.icon().into(),
                name: work.title().into(),
                under: work.under().into(),
                value: work.value(),
                paused: work.paused,
            })
            .collect();
        if rows.len() != self.works.row_count() {
            self.works.set_vec(rows);
            return;
        }
        for (i, row) in rows.into_iter().enumerate() {
            if self.works.row_data(i).as_ref() != Some(&row) {
                self.works.set_row_data(i, row);
            }
        }
    }

    /// Which work the row at the bottom is.
    fn shown_work(&self, row: usize) -> Option<usize> {
        let state = self.state.borrow();
        let long = state.works.iter().enumerate();
        let mut long = long.filter(|(_, work)| work.start.elapsed() >= LONG);
        long.nth(row).map(|(i, _)| i)
    }

    /// Closing the window would end a copy in the middle. Deleting goes on without it.
    fn close(self: &Rc<Self>) -> CloseRequestResponse {
        let deed = {
            let state = self.state.borrow();
            let deletes = |work: &&Work| work.deed == Deed::Delete;
            // Nobody could let it go on later.
            let all = state.works.iter().filter(deletes);
            all.for_each(|work| work.control.pause(false));
            match state.works.iter().find(|work| !deletes(work)) {
                Some(work) => work.title(),
                None => return CloseRequestResponse::HideWindow,
            }
        };
        self.ask(Ask {
            question: question("Stop and close?".into(), deed, "", &["Stop", "Go on"]),
            words: String::new(),
            then: Box::new(|app, button, _| {
                if button != 0 {
                    return;
                }
                let mut state = app.state.borrow_mut();
                state.closing = true;
                let others = |work: &&Work| work.deed != Deed::Delete;
                let stop = |work: &Work| work.control.stop();
                state.works.iter().filter(others).for_each(stop);
                let done = !state.works.iter().any(|work| others(&work));
                drop(state);
                if done {
                    let _ = app.window().hide();
                }
            }),
        });
        CloseRequestResponse::KeepWindowShown
    }
}

fn item(act: Act, text: &str, icon: &str, key: &str) -> (Option<Act>, ui::MenuItem) {
    let item = ui::MenuItem {
        text: text.into(),
        icon: icon.into(),
        key: key.into(),
        ..Default::default()
    };
    (Some(act), item)
}

fn line() -> (Option<Act>, ui::MenuItem) {
    let item = ui::MenuItem {
        line: true,
        ..Default::default()
    };
    (None, item)
}

/// Where an icon of this size is between the smallest, 0, and the largest, 1.
fn part(picture: f64) -> f32 {
    ((picture - file::ICON_SMALLEST) / (file::ICON_LARGEST - file::ICON_SMALLEST)) as f32
}

fn delete_title(first: &Path, count: usize) -> String {
    let name = first.file_name().unwrap_or_default().to_string_lossy();
    match count {
        1 => format!("Delete “{name}” for good?"),
        _ => format!("Delete {} for good?", words::items(count as u64)),
    }
}

/// The last button is the main one.
fn question(title: String, text: String, hint: &str, words: &[&str]) -> ui::Question {
    ui::Question {
        icon: "".into(),
        title: title.into(),
        text: text.into(),
        hint: hint.into(),
        buttons: buttons(words, false),
    }
}

fn buttons(words: &[&str], red: bool) -> ModelRc<ui::DialogButton> {
    let last = words.len() - 1;
    let buttons = words.iter().enumerate().map(|(i, word)| ui::DialogButton {
        text: (*word).into(),
        main: i == last && !red,
        red: i == last && red,
        off: false,
    });
    ModelRc::new(VecModel::from(buttons.collect::<Vec<_>>()))
}
