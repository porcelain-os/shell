//! The Viewer: pictures, one at a time, and those beside them in the same folder.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::os::fd::AsFd as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use anyhow::Context as _;
use porcelain_files_engine::{self as engine, By, Entry, Follow, News, Order, Trashed};
use porcelain_kit::glass::{self, Over};
use porcelain_ui::config;
use rustix::event::{PollFd, PollFlags, poll};
use slint::platform::Key;
use slint::{
    CloseRequestResponse, ComponentHandle as _, LogicalSize, ModelRc, SharedString, Timer,
    TimerMode, VecModel, Weak,
};

use crate::openers::{self, Openers};
use crate::pinch;
use crate::properties::Of;
use crate::sticks::{self, Keeper};
use crate::ui;
use crate::{film, paper};
pub use copied::serve as hand_over;
use levels::Levels;
pub use loader::{Frame, Frames, Pixels, Source, Trouble};
pub use view::Rect;
use view::View;

mod copied;
mod levels;
mod loader;
mod turn;
mod view;

/// The app id, which the dock and niri's rules know the window by.
const APP_ID: &str = "porcelain-viewer";
/// The app's own entry, which isn't offered to open its pictures with something else.
const ENTRY: &str = "porcelain-viewer.desktop";
/// The kinds that go through a folder with the arrows, by the ending of their names. Others are
/// tried when they are opened by name.
const ENDINGS: [&str; 33] = [
    "jpg",
    "jpeg",
    "jpe",
    "jfif",
    "png",
    "apng",
    "gif",
    "webp",
    "bmp",
    "dib",
    "tif",
    "tiff",
    "ico",
    "tga",
    "dds",
    "qoi",
    "exr",
    "hdr",
    "pbm",
    "pgm",
    "ppm",
    "pnm",
    "pam",
    "xbm",
    "xpm",
    "jp2",
    "j2k",
    "jxl",
    "avif",
    "avifs",
    "svg",
    "svgz",
    "jpg_large",
];
/// The window opens in the shape of the picture, and no larger than this.
const LARGEST: (f32, f32) = (1080., 720.); // not a design value
const SMALLEST: (f32, f32) = (480., 330.); // not a design value
/// For so long the window waits for the picture, so that it opens in its shape.
const SHAPE: Duration = Duration::from_millis(700); // not a design value
/// What takes longer shows that it is being read.
const SLOW: Duration = Duration::from_millis(300); // not a design value
/// Only what is larger is let go of when it isn't needed: reading it again takes a while.
const KEPT: usize = 70 << 20;
/// One notch of a mouse wheel.
const NOTCH: f32 = 60.; // not a design value
/// So far a swipe goes to the next picture.
const SWIPE: f32 = 120.; // not a design value
/// Swipes that are further apart than this don't belong together.
const REST: Duration = Duration::from_millis(250); // not a design value

/// When a file was changed, and how large it is.
type Stamp = Option<(SystemTime, u64)>;

fn stamp(path: &Path) -> Stamp {
    let about = fs::metadata(path).ok()?;
    Some((about.modified().ok()?, about.len()))
}

enum Told {
    Read(PathBuf, Stamp, Result<(Levels, bool), Trouble>),
    /// The next frame of what moves.
    Frame(u64, Levels),
    Folder(News),
    Trashed(PathBuf, Result<Trashed, String>),
    Back(Result<PathBuf, String>),
    /// It was turned, for good or only here.
    Turned(PathBuf, u32, bool),
    Openers(PathBuf, Openers),
}

/// A picture in memory.
struct Shown {
    levels: Levels,
    moving: bool,
    stamp: Stamp,
}

impl Shown {
    /// What isn't needed to show it like this.
    fn let_go(&mut self, view: &View) {
        if !self.moving && self.levels.bytes() > KEPT {
            self.levels.shrink(view.scale());
        }
    }
}

/// Plays what moves, until it is dropped.
struct Film {
    id: u64,
    /// Says that the last frame was shown.
    seen: Sender<()>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    Copy,
    OpenWith(usize),
    ShowInFiles,
    Properties,
    Trash,
}

struct State {
    /// The pictures to go through, and which one it is.
    list: Vec<PathBuf>,
    at: usize,
    /// The folder they are in, if they are all of a folder, and what else is known of it.
    folder: Option<PathBuf>,
    entries: HashMap<OsString, Entry>,
    seen: HashMap<PathBuf, Result<Shown, Trouble>>,
    reading: Vec<PathBuf>,
    /// Being turned right now: what is read meanwhile may be either.
    turning: HashMap<PathBuf, usize>,
    /// These can't be turned for good.
    turned: HashMap<PathBuf, u32>,
    view: View,
    /// What the window shows, and its level's width.
    shown: Option<PathBuf>,
    level: Option<u32>,
    film: Option<Film>,
    films: u64,
    trashed: Vec<Trashed>,
    /// The message with "Undo".
    undo: i32,
    menu: (i32, Vec<Vec<Act>>),
    openers: Option<(PathBuf, Openers)>,
    whole: bool,
    swipe: (f32, Option<Instant>),
}

pub struct App {
    window: Weak<ui::ViewerWindow>,
    me: std::rc::Weak<App>,
    state: RefCell<State>,
    source: Arc<dyn Source>,
    keeper: Arc<dyn Keeper>,
    tell: Sender<Told>,
    told: Receiver<Told>,
    slow: Timer,
    /// Turns photos, one after the other.
    turner: RefCell<Option<(Sender<PathBuf>, thread::JoinHandle<()>)>>,
    follow: RefCell<Option<Follow>>,
}

/// An open window.
pub struct Viewer {
    pub window: ui::ViewerWindow,
    pub app: Rc<App>,
}

pub fn run(files: Vec<PathBuf>) -> anyhow::Result<()> {
    let files: Vec<_> = files.iter().map(|path| whole(path)).collect();
    anyhow::ensure!(!files.is_empty(), "which file?");
    // Each document and each video has its own window, and so do the pictures.
    let (alone, files): (Vec<_>, Vec<_>) = files
        .into_iter()
        .partition(|path| film::is_film(path) || paper::is_paper(path));
    let mut alone = alone.into_iter();
    let mine = if files.is_empty() { alone.next() } else { None };
    for other in alone {
        let program = std::env::current_exe()?;
        if let Err(err) = Command::new(program).arg("--view").arg(&other).spawn() {
            log::warn!("can't open {}: {err}", other.display());
        }
    }
    if let Some(mine) = mine {
        return match film::is_film(&mine) {
            true => film::run(mine),
            false => paper::run(mine),
        };
    }
    let viewer = open(files, Arc::new(loader::Glycin), Arc::new(sticks::System))?;
    slint::set_xdg_app_id(APP_ID)?;
    follow_settings(&viewer.window)?;
    let _pinches = pinch::when_open(&viewer.window, |window, by| window.invoke_pinch(by));
    let end = viewer.window.run().context("the window stopped");
    viewer.app.end();
    end
}

/// From the root, so that it means the same everywhere. A link stays one: it has its own name.
fn whole(path: &Path) -> PathBuf {
    let folder = path.parent().filter(|folder| *folder != Path::new(""));
    let folder = fs::canonicalize(folder.unwrap_or(Path::new(".")));
    match (folder, path.file_name()) {
        (Ok(folder), Some(name)) => folder.join(name),
        _ => fs::canonicalize(path).unwrap_or_else(|_| path.into()),
    }
}

/// The window, not shown yet.
pub fn open(
    files: Vec<PathBuf>,
    source: Arc<dyn Source>,
    keeper: Arc<dyn Keeper>,
) -> anyhow::Result<Viewer> {
    let (tell, told) = channel();
    // Before the window, which takes a moment, too.
    let first = files.first().cloned();
    let ready = Arc::new(OnceLock::<Weak<ui::ViewerWindow>>::new());
    if let Some(first) = first.clone() {
        let (source, tell, ready) = (source.clone(), tell.clone(), ready.clone());
        thread::spawn(move || {
            let (stamp, what) = read(&*source, &first, None);
            let _ = tell.send(Told::Read(first, stamp, what));
            // Without a window yet, it finds this by itself.
            if let Some(window) = ready.get() {
                let _ = window.upgrade_in_event_loop(|window| window.invoke_news());
            }
        });
    }
    let window = ui::ViewerWindow::new().context("can't open a window")?;
    let _ = ready.set(window.as_weak());
    connect_kit(&window);
    show_settings(&window);
    let folder = match &files[..] {
        [one] => one.parent().map(Path::to_path_buf),
        _ => None,
    };
    let app = Rc::new_cyclic(|me| App {
        window: window.as_weak(),
        me: me.clone(),
        state: RefCell::new(State {
            list: files,
            at: 0,
            folder: folder.clone(),
            entries: HashMap::new(),
            seen: HashMap::new(),
            reading: first.into_iter().collect(),
            turning: HashMap::new(),
            turned: HashMap::new(),
            view: View::default(),
            shown: None,
            level: None,
            film: None,
            films: 0,
            trashed: Vec::new(),
            undo: -1,
            menu: (-1, Vec::new()),
            openers: None,
            whole: false,
            swipe: (0., None),
        }),
        source,
        keeper,
        tell,
        told,
        slow: Timer::default(),
        turner: RefCell::default(),
        follow: RefCell::default(),
    });
    connect(&window, &app);
    let told = app.told.recv_timeout(SHAPE);
    if let Ok(told) = told {
        app.shape(&told);
        app.take(told);
    }
    app.go(0);
    if let Some(folder) = folder {
        let (say, tell) = (app.tell.clone(), app.teller());
        *app.follow.borrow_mut() = Some(engine::follow(&folder, move |news| {
            let _ = say.send(Told::Folder(news));
            tell();
        }));
    }
    window.invoke_take_focus();
    Ok(Viewer { window, app })
}

fn connect_kit(window: &ui::ViewerWindow) {
    use ui::{Art, Theme};
    porcelain_kit::connect!(window);
}

fn show_settings(window: &ui::ViewerWindow) {
    // A broken file is probably halfway through an edit; the next save brings a new try.
    let Some(appearance) = config::appearance() else {
        return;
    };
    let theme = window.global::<ui::Theme>();
    theme.set_reduce_motion(appearance.reduce_motion);
    theme.set_dark(appearance.dark_mode);
    theme.set_solid(appearance.reduce_transparency);
}

/// The thread sleeps until the system says that something changed; nothing polls.
fn follow_settings(window: &ui::ViewerWindow) -> anyhow::Result<()> {
    let settings = config::Watcher::new().context("can't watch the settings folder")?;
    let weak = window.as_weak();
    let name = thread::Builder::new().name("viewer-settings".into());
    name.spawn(move || {
        loop {
            let mut wait = [PollFd::from_borrowed_fd(settings.as_fd(), PollFlags::IN)];
            match poll(&mut wait, None) {
                Err(rustix::io::Errno::INTR) => continue,
                Err(err) => return log::warn!("can't wait for changes: {err}"),
                Ok(_) => settings.drain(),
            }
            let told = weak.upgrade_in_event_loop(|window| window.invoke_settings_changed());
            if told.is_err() {
                return;
            }
        }
    })?;
    Ok(())
}

fn connect(window: &ui::ViewerWindow, app: &Rc<App>) {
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
    on!(on_resized, |app| app.resized());
    on!(on_key, |app, text, control, shift, alt| app
        .key(&text, control, shift, alt));
    on!(on_act, |app, what| match &*what {
        "previous" => app.step(-1),
        "next" => app.step(1),
        "smaller" => app.zoom_step(false),
        "larger" => app.zoom_step(true),
        "rotate" => app.rotate(1),
        "trash" => app.trash(),
        _ => app.full_screen(None),
    });
    on!(on_moved, |app, x, y| app.drag(x, y));
    on!(on_scrolled, |app, x, y, sideways, down, control| app
        .scrolled((x, y), sideways, down, control));
    on!(on_pinched, |app, x, y, by| {
        let at = app.on_screen((x, y));
        app.change(false, |view| view.zoom(view.scale() * by, at));
    });
    on!(on_toggled, |app, x, y| app.toggle((x, y)));
    on!(on_menu_asked, |app, x, y| app.show_menu(x, y));
    on!(on_menu_picked, |app, ticket, index, inside| {
        let act = {
            let state = app.state.borrow();
            let acts = state.menu.1.get(index as usize);
            let act = acts.and_then(|acts| acts.get(inside.max(0) as usize));
            act.copied().filter(|_| state.menu.0 == ticket)
        };
        if let Some(act) = act {
            app.act(act);
        }
    });
    on!(on_news, |app| app.news());
    on!(on_settings_changed, |app| {
        show_settings(&app.window());
        app.draw(false);
    });
    let weak = Rc::downgrade(app);
    window.global::<ui::Toasts>().on_acted(move |ticket| {
        let Some(app) = weak.upgrade() else { return };
        let undo = app.state.borrow().undo;
        if undo == ticket {
            app.undo();
        }
    });
    window
        .window()
        .on_close_requested(|| CloseRequestResponse::HideWindow);
}

/// Reads a picture. `room` is what it only has to fill, if not all of it is needed.
fn read(
    source: &dyn Source,
    path: &Path,
    room: Option<(f32, f32)>,
) -> (Stamp, Result<(Levels, bool), Trouble>) {
    let before = stamp(path);
    let what = source.open(path).and_then(|mut frames| {
        let frame = frames.next()?;
        let mut levels = Levels::new(frame.pixels);
        if let Some(room) = room {
            let mut view = View::default();
            view.resize(room);
            view.show(levels.size);
            // Turned, it could be larger.
            let (wide, high) = levels.size;
            let scale = view.scale();
            view.show((high, wide));
            levels.shrink(scale.max(view.scale()));
        }
        Ok((levels, frame.lasts.is_some()))
    });
    (before, what)
}

/// Plays it until nobody listens, or it can't go on.
fn play(source: &dyn Source, path: &Path, seen: &Receiver<()>, tell: impl Fn(Levels)) {
    let Ok(mut frames) = source.open(path) else {
        return;
    };
    while let Ok(frame) = frames.next() {
        // A picture that doesn't move says nothing: not a design value.
        let end = Instant::now() + frame.lasts.unwrap_or(Duration::from_secs(1));
        tell(Levels::new(frame.pixels));
        // Not faster than the window shows them, and nothing at all once it stopped.
        if seen.recv().is_err() {
            return;
        }
        let left = end.saturating_duration_since(Instant::now());
        if seen.recv_timeout(left) == Err(RecvTimeoutError::Disconnected) {
            return;
        }
    }
}

fn is_picture(name: &Path) -> bool {
    let ending = name.extension().and_then(|ending| ending.to_str());
    ending.is_some_and(|ending| ENDINGS.iter().any(|one| ending.eq_ignore_ascii_case(one)))
}

fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

impl App {
    fn window(&self) -> ui::ViewerWindow {
        self.window
            .upgrade()
            .expect("callbacks end with the window")
    }

    /// For other threads, after they said something.
    fn teller(&self) -> impl Fn() + Send + 'static {
        let weak = self.window.clone();
        move || {
            let _ = weak.upgrade_in_event_loop(|window| window.invoke_news());
        }
    }

    /// Does something elsewhere, and says how it went.
    fn away(&self, name: &str, work: impl FnOnce() -> Told + Send + 'static) {
        let (say, tell) = (self.tell.clone(), self.teller());
        let run = move || {
            let _ = say.send(work());
            tell();
        };
        let started = thread::Builder::new()
            .name(format!("viewer-{name}"))
            .spawn(run);
        if let Err(err) = started {
            log::warn!("no thread: {err}");
        }
    }

    fn say(&self, text: String, action: &str) -> i32 {
        let window = self.window();
        let toasts = window.global::<ui::Toasts>();
        toasts.invoke_say(text.into(), action.into())
    }

    fn here(&self) -> Option<PathBuf> {
        let state = self.state.borrow();
        state.list.get(state.at).cloned()
    }

    /// Nothing is left half done.
    pub fn end(&self) {
        self.state.borrow_mut().film = None;
        self.follow.borrow_mut().take();
        if let Some((send, turner)) = self.turner.borrow_mut().take() {
            drop(send);
            let _ = turner.join();
        }
    }

    fn news(self: &Rc<Self>) {
        while let Ok(told) = self.told.try_recv() {
            self.take(told);
        }
    }

    fn take(self: &Rc<Self>, told: Told) {
        match told {
            Told::Read(path, stamp, what) => self.was_read(path, stamp, what),
            Told::Frame(id, levels) => self.frame(id, levels),
            Told::Folder(news) => self.folder(news),
            Told::Trashed(path, Ok(trashed)) => {
                log::debug!("{} is in the trash", path.display());
                let ticket = self.say("Moved to Trash".into(), "Undo");
                let mut state = self.state.borrow_mut();
                state.trashed.push(trashed);
                state.undo = ticket;
            }
            Told::Trashed(path, Err(why)) => {
                self.say(format!("“{}” stays here. {why}.", name(&path)), "");
                self.come_back(path);
            }
            Told::Back(Ok(path)) => self.come_back(path),
            Told::Back(Err(why)) => {
                self.say(format!("It stays in the Trash. {why}."), "");
            }
            Told::Turned(path, quarters, for_good) => self.was_turned(path, quarters, for_good),
            Told::Openers(path, openers) => self.state.borrow_mut().openers = Some((path, openers)),
        }
    }

    // ---- Which picture

    /// The window's size, for the first picture.
    fn shape(&self, told: &Told) {
        let Told::Read(_, _, Ok((levels, _))) = told else {
            return;
        };
        let window = self.window();
        let scale = window.window().scale_factor();
        let (wide, high) = (levels.size.0 as f32 / scale, levels.size.1 as f32 / scale);
        let by = (LARGEST.0 / wide).min(LARGEST.1 / high).min(1.);
        window.window().set_size(LogicalSize::new(
            (wide * by).round().max(SMALLEST.0),
            (high * by).round().max(SMALLEST.1),
        ));
    }

    fn step(self: &Rc<Self>, by: isize) {
        let (at, last) = {
            let state = self.state.borrow();
            (state.at, state.list.len().saturating_sub(1))
        };
        let to = at.saturating_add_signed(by).min(last);
        if to != at {
            self.go(to);
        }
    }

    fn go(self: &Rc<Self>, to: usize) {
        {
            let mut state = self.state.borrow_mut();
            let state = &mut *state;
            state.at = to;
            let near = state.list.get(to.saturating_sub(1)..);
            let near = &near.unwrap_or_default();
            let near = &near[..near.len().min(if to == 0 { 2 } else { 3 })];
            state.seen.retain(|path, _| near.contains(path));
            // The large one of the picture that was zoomed in.
            if let Some(Ok(shown)) = state
                .shown
                .as_ref()
                .and_then(|path| state.seen.get_mut(path))
                && state.shown != state.list.get(to).cloned()
            {
                state.view.fit();
                shown.let_go(&state.view);
            }
        }
        self.show();
    }

    /// Shows the picture where it is, or that it is being read.
    fn show(self: &Rc<Self>) {
        let window = self.window();
        let here = self.here();
        self.tell_place();
        let Some(here) = here else {
            self.slow.stop();
            self.blank();
            window.set_name("Viewer".into());
            window.set_opening(false);
            window.set_state_icon("image".into());
            window.set_state_title("No pictures here".into());
            return;
        };
        window.set_name(name(&here).into());
        let trouble = match self.state.borrow().seen.get(&here) {
            None => None,
            Some(Ok(_)) => Some(None),
            Some(Err(trouble)) => Some(Some(*trouble)),
        };
        match trouble {
            None => {
                // The last one stays for a moment, so that nothing flickers.
                if self.state.borrow().shown.is_none() {
                    // What was said is about another one.
                    window.set_state_title("".into());
                }
                let weak = self.me.clone();
                self.slow.start(TimerMode::SingleShot, SLOW, move || {
                    let Some(app) = weak.upgrade() else { return };
                    let here = app.here();
                    if here.is_some_and(|here| !app.state.borrow().seen.contains_key(&here)) {
                        app.blank();
                        let window = app.window();
                        window.set_state_title("".into());
                        window.set_opening(true);
                    }
                });
            }
            Some(trouble) => {
                self.slow.stop();
                window.set_opening(false);
                let title = match trouble {
                    None => String::new(),
                    Some(Trouble::TooLarge) => "This picture is too large".into(),
                    Some(Trouble::Unreadable) => unreadable(&here),
                };
                window.set_state_icon("image".into());
                window.set_state_title(title.into());
                if trouble.is_some() {
                    self.blank();
                } else {
                    self.present(&here);
                }
            }
        }
        self.fill();
    }

    fn blank(&self) {
        {
            let mut state = self.state.borrow_mut();
            (state.shown, state.level, state.film) = (None, None, None);
        }
        let window = self.window();
        window.set_has_picture(false);
        window.set_picture(slint::Image::default());
        window.set_zoom("".into());
        window.set_can_move(false);
        self.glass();
    }

    fn present(self: &Rc<Self>, here: &Path) {
        {
            let mut state = self.state.borrow_mut();
            let state = &mut *state;
            let Some(Ok(shown)) = state.seen.get_mut(here) else {
                return;
            };
            if state.shown.as_deref() == Some(here) {
                state.view.is_now(shown.levels.size);
            } else {
                state.view.show(shown.levels.size);
                state.shown = Some(here.into());
                state.film = None;
            }
            state.level = None;
            if state.view.is_fitted() {
                shown.let_go(&state.view);
            }
            if shown.moving && state.film.is_none() {
                state.films += 1;
                let id = state.films;
                let (seen, wait) = channel();
                let (say, tell) = (self.tell.clone(), self.teller());
                let (source, path) = (self.source.clone(), here.to_path_buf());
                let run = move || {
                    play(&*source, &path, &wait, |levels| {
                        let _ = say.send(Told::Frame(id, levels));
                        tell();
                    });
                };
                let started = thread::Builder::new().name("viewer-film".into()).spawn(run);
                state.film = started.is_ok().then_some(Film { id, seen });
            }
        }
        self.draw(false);
        self.look_for_openers(here);
    }

    fn frame(&self, id: u64, levels: Levels) {
        {
            let mut state = self.state.borrow_mut();
            let state = &mut *state;
            let Some(film) = state.film.as_ref().filter(|film| film.id == id) else {
                return;
            };
            let _ = film.seen.send(());
            let Some(here) = &state.shown else { return };
            let turns = state.turned.get(here).copied().unwrap_or(0);
            if let Some(Ok(shown)) = state.seen.get_mut(here) {
                shown.levels = if turns == 0 {
                    levels
                } else {
                    levels.turned(turns)
                };
            }
            state.level = None;
        }
        self.draw(false);
    }

    /// What the buttons need to know.
    fn tell_place(&self) {
        let window = self.window();
        let state = self.state.borrow();
        window.set_several(state.list.len() > 1);
        window.set_first(state.at == 0);
        window.set_last(state.at + 1 >= state.list.len());
        window.set_can_trash(!state.list.is_empty());
    }

    // ---- Reading

    /// Reads what is needed next: this one, and those beside it.
    fn fill(&self) {
        let mut state = self.state.borrow_mut();
        let state = &mut *state;
        let Some(here) = state.list.get(state.at) else {
            return;
        };
        let lacks = match state.seen.get(here) {
            Some(Ok(shown)) => !shown.moving && shown.levels.lacks(state.view.scale()),
            Some(Err(_)) => false,
            None => true,
        };
        let mut wanted = Vec::new();
        if lacks {
            wanted.push((here.clone(), None));
        } else if state.seen.contains_key(here) {
            // The next one first: most people go on.
            let beside = [state.at.checked_add(1), state.at.checked_sub(1)];
            for path in beside
                .into_iter()
                .flatten()
                .filter_map(|at| state.list.get(at))
            {
                if !state.seen.contains_key(path) {
                    wanted.push((path.clone(), Some(state.view.room())));
                }
            }
        }
        for (path, room) in wanted {
            // A few at once at most, if someone goes through them quickly.
            if state.reading.contains(&path)
                || state.turning.contains_key(&path)
                || (room.is_some() && state.reading.len() >= 2)
            {
                continue;
            }
            state.reading.push(path.clone());
            let source = self.source.clone();
            self.away("read", move || {
                let (stamp, what) = read(&*source, &path, room);
                Told::Read(path, stamp, what)
            });
        }
    }

    fn was_read(
        self: &Rc<Self>,
        path: PathBuf,
        stamp: Stamp,
        what: Result<(Levels, bool), Trouble>,
    ) {
        let here = self.here();
        {
            let mut state = self.state.borrow_mut();
            let state = &mut *state;
            state.reading.retain(|one| *one != path);
            let at = state.list.iter().position(|one| *one == path);
            let near = at.is_some_and(|at| at.abs_diff(state.at) <= 1);
            // It could be either way round. It's read again after that.
            if near && !state.turning.contains_key(&path) {
                let turns = state.turned.get(&path).copied().unwrap_or(0);
                let what = what.map(|(levels, moving)| Shown {
                    levels: if turns == 0 {
                        levels
                    } else {
                        levels.turned(turns)
                    },
                    moving,
                    stamp,
                });
                state.seen.insert(path.clone(), what);
            }
        }
        if here.as_ref() == Some(&path) {
            self.show();
        } else {
            self.fill();
        }
    }

    // ---- The folder

    fn folder(self: &Rc<Self>, news: News) {
        let before = self.here();
        let mut changed = None;
        {
            let mut state = self.state.borrow_mut();
            let state = &mut *state;
            let whole = match news {
                News::More(entries) => {
                    let entries = entries.into_iter();
                    state
                        .entries
                        .extend(entries.map(|one| (one.name.clone().into(), one)));
                    // In their order only once all are there.
                    return;
                }
                News::Read { .. } => true,
                News::All(entries) => {
                    let entries = entries.into_iter();
                    state.entries = entries.map(|one| (one.name.clone().into(), one)).collect();
                    true
                }
                News::Changed { now, gone } => {
                    let mut whole = false;
                    for name in gone {
                        whole |= state.entries.remove(&name).is_some();
                    }
                    for one in now {
                        let name: OsString = one.name.clone().into();
                        let path = state.folder.as_ref().map(|folder| folder.join(&name));
                        whole |= state.entries.insert(name, one).is_none();
                        // Another program saved it, or it has just been written to its end.
                        if let Some(path) = path
                            && !state.turning.contains_key(&path)
                            && let Some(seen) = state.seen.get(&path)
                            && seen.as_ref().map_or(None, |shown| shown.stamp) != stamp(&path)
                        {
                            changed = Some(path);
                        }
                    }
                    whole
                }
                News::Ended(fault) => {
                    log::info!("the folder isn't followed anymore: {fault}");
                    return;
                }
            };
            if whole {
                state.sort(before.as_deref());
            }
            if let Some(path) = &changed
                && before.as_ref() != Some(path)
            {
                state.seen.remove(path);
            }
        }
        let now = self.here();
        if now != before {
            let at = self.state.borrow().at;
            self.go(at);
        } else {
            self.tell_place();
            if let Some(path) = changed.filter(|path| now.as_ref() == Some(path)) {
                self.read_again(path);
            }
            self.fill();
        }
    }

    /// The old picture stays until the new one is there.
    fn read_again(&self, path: PathBuf) {
        let mut state = self.state.borrow_mut();
        if state.reading.contains(&path) {
            return;
        }
        state.reading.push(path.clone());
        state.film = None;
        state.shown = None;
        drop(state);
        let source = self.source.clone();
        self.away("read", move || {
            let (stamp, what) = read(&*source, &path, None);
            Told::Read(path, stamp, what)
        });
    }

    /// It is in its folder again.
    fn come_back(self: &Rc<Self>, path: PathBuf) {
        let at = {
            let mut state = self.state.borrow_mut();
            let state = &mut *state;
            if let Some(at) = state.list.iter().position(|one| *one == path) {
                at
            } else if state.folder.is_some()
                && let Some(entry) = state.entry(&path)
            {
                state.entries.insert(entry.name.clone().into(), entry);
                state.sort(Some(&path));
                state.at
            } else {
                let at = state.at.min(state.list.len());
                state.list.insert(at, path);
                at
            }
        };
        self.go(at);
    }

    // ---- Where it is

    fn resized(&self) {
        let window = self.window();
        let size = window.window().size();
        let mut state = self.state.borrow_mut();
        state.view.resize((size.width as f32, size.height as f32));
        drop(state);
        self.draw(false);
        self.fill();
    }

    /// In pixels of the screen.
    fn on_screen(&self, (x, y): (f32, f32)) -> (f32, f32) {
        let scale = self.window().window().scale_factor();
        (x * scale, y * scale)
    }

    fn change(&self, glides: bool, change: impl FnOnce(&mut View)) {
        {
            let mut state = self.state.borrow_mut();
            if state.shown.is_none() {
                return;
            }
            change(&mut state.view);
        }
        self.draw(glides);
        self.fill();
    }

    fn zoom_step(&self, larger: bool) {
        self.change(true, |view| view.step(larger, view.middle()));
    }

    fn toggle(&self, at: (f32, f32)) {
        let at = self.on_screen(at);
        self.change(true, |view| match view.is_fitted() {
            true => view.zoom(1., at),
            false => view.fit(),
        });
    }

    fn drag(&self, x: f32, y: f32) {
        let (x, y) = self.on_screen((x, y));
        self.change(false, |view| view.drag(x, y));
    }

    fn scrolled(self: &Rc<Self>, at: (f32, f32), sideways: f32, down: f32, control: bool) {
        if control {
            let at = self.on_screen(at);
            let by = view::STEP.powf(down / NOTCH);
            return self.change(false, |view| view.zoom(view.scale() * by, at));
        }
        if self.state.borrow().view.moves() {
            return self.drag(sideways, down);
        }
        // One swipe goes to one picture.
        let go = {
            let mut state = self.state.borrow_mut();
            let now = Instant::now();
            let (far, last) = &mut state.swipe;
            if last.is_none_or(|last| now - last > REST) {
                *far = 0.;
            }
            *last = Some(now);
            let before = *far;
            if sideways.abs() > down.abs() {
                *far += sideways;
            }
            (before.abs() < SWIPE && far.abs() >= SWIPE).then_some(if *far > 0. { -1 } else { 1 })
        };
        if let Some(go) = go {
            self.step(go);
        }
    }

    /// On or off, or the other one of the two.
    fn full_screen(&self, on: Option<bool>) {
        let on = {
            let mut state = self.state.borrow_mut();
            state.whole = on.unwrap_or(!state.whole);
            state.whole
        };
        let window = self.window();
        window.set_whole(on);
        window.window().set_fullscreen(on);
        self.draw(false);
    }

    /// Brings the window up to date. It asks for a sharper picture itself if there is one.
    fn draw(&self, glides: bool) {
        let window = self.window();
        let mut state = self.state.borrow_mut();
        let state = &mut *state;
        let Some(Ok(shown)) = state.shown.as_ref().and_then(|path| state.seen.get(path)) else {
            return;
        };
        let to = |on_screen: f32| on_screen / window.window().scale_factor();
        let (place, scale) = (state.view.place(), state.view.scale());
        window.set_glides(glides);
        window.set_picture_x(to(place.x));
        window.set_picture_y(to(place.y));
        window.set_picture_width(to(place.width));
        window.set_picture_height(to(place.height));
        window.set_squares(scale > 2.);
        window.set_can_move(state.view.moves());
        window.set_zoom(format!("{:.0}%", scale * 100.).into());
        let level = shown.levels.get(scale);
        if state.level != Some(level.width()) {
            state.level = Some(level.width());
            window.set_picture(levels::image(level));
            window.set_has_picture(true);
        }
        self.glass_over(&window, state);
    }

    fn glass(&self) {
        self.glass_over(&self.window(), &self.state.borrow());
    }

    /// The glass of the buttons, over what is behind them now.
    fn glass_over(&self, window: &ui::ViewerWindow, state: &State) {
        let theme = window.global::<ui::Theme>();
        let scale = window.window().scale_factor();
        let glass = [
            window.get_pill_x(),
            window.get_pill_y(),
            window.get_pill_width(),
            window.get_pill_height(),
        ];
        let around = match state.whole {
            true => slint::Color::from_rgb_u8(0, 0, 0),
            false => theme.get_solid_color(),
        };
        let shown = state.shown.as_ref().and_then(|path| state.seen.get(path));
        let nothing = Pixels::new(1, 1);
        let (picture, place) = match shown {
            Some(Ok(shown)) => {
                let by = glass::over_picture_step(scale);
                let place = state.view.place();
                let picture = shown.levels.get(state.view.scale() / by);
                (picture, [place.x, place.y, place.width, place.height])
            }
            _ => (&nothing, [0., 0., 1., 1.]),
        };
        window.set_look(glass::over_picture(
            picture,
            Over {
                picture: place,
                glass: glass.map(|v| v * scale),
                around,
                dark: theme.get_dark(),
                scale,
            },
        ));
    }

    // ---- What can be done with it

    /// Whether there is something for this key here.
    fn key(self: &Rc<Self>, text: &str, control: bool, shift: bool, alt: bool) -> bool {
        let is = |key: Key| text == SharedString::from(key).as_str();
        if alt {
            if is(Key::Return) {
                self.act(Act::Properties);
            }
            return is(Key::Return);
        }
        if control {
            match text {
                "z" => self.undo(),
                "c" => self.act(Act::Copy),
                "+" | "=" => self.zoom_step(true),
                "-" => self.zoom_step(false),
                "0" => self.change(true, View::fit),
                "w" | "q" => {
                    let _ = self.window().hide();
                }
                _ => return false,
            }
            return true;
        }
        let moves = self.state.borrow().view.moves();
        let far = {
            let size = self.window().window().size();
            (size.width as f32 / 8., size.height as f32 / 8.)
        };
        let drag = |x: f32, y: f32| self.change(true, |view| view.drag(x * far.0, y * far.1));
        match text {
            _ if is(Key::LeftArrow) && moves => drag(1., 0.),
            _ if is(Key::RightArrow) && moves => drag(-1., 0.),
            _ if is(Key::UpArrow) && moves => drag(0., 1.),
            _ if is(Key::DownArrow) && moves => drag(0., -1.),
            _ if is(Key::LeftArrow) || is(Key::PageUp) => self.step(-1),
            _ if is(Key::RightArrow) || is(Key::PageDown) => self.step(1),
            _ if is(Key::Home) => self.step(isize::MIN),
            _ if is(Key::End) => self.step(isize::MAX),
            _ if is(Key::Delete) => self.trash(),
            _ if is(Key::F11) => self.full_screen(None),
            _ if is(Key::Escape) => {
                if self.state.borrow().whole {
                    self.full_screen(Some(false));
                } else {
                    let _ = self.window().hide();
                }
            }
            "+" | "=" => self.zoom_step(true),
            "-" => self.zoom_step(false),
            "0" => self.change(true, View::fit),
            "1" => self.change(true, |view| view.zoom(1., view.middle())),
            "r" if !shift => self.rotate(1),
            "R" | "r" => self.rotate(3),
            "f" | "F" => self.full_screen(None),
            _ => return false,
        }
        true
    }

    fn rotate(self: &Rc<Self>, quarters: u32) {
        let Some(here) = self.here() else { return };
        {
            let mut state = self.state.borrow_mut();
            let state = &mut *state;
            let Some(Ok(shown)) = state.seen.get_mut(&here) else {
                return;
            };
            // The large one comes again if it is needed.
            if !shown.moving {
                shown.levels.shrink(state.view.scale());
            }
            shown.levels = shown.levels.turned(quarters);
            state.view.show(shown.levels.size);
            state.level = None;
            *state.turning.entry(here.clone()).or_default() += quarters as usize;
        }
        self.draw(false);
        let mut turner = self.turner.borrow_mut();
        let (send, _) = turner.get_or_insert_with(|| {
            let (send, wanted) = channel::<PathBuf>();
            let (say, tell) = (self.tell.clone(), self.teller());
            let run = move || {
                while let Ok(path) = wanted.recv() {
                    // One quarter each, in the order they came.
                    let for_good = turn::turn(&path, 1);
                    let _ = say.send(Told::Turned(path, 1, for_good));
                    tell();
                }
            };
            (send, thread::spawn(run))
        });
        for _ in 0..quarters {
            let _ = send.send(here.clone());
        }
    }

    fn was_turned(self: &Rc<Self>, path: PathBuf, quarters: u32, for_good: bool) {
        {
            let mut state = self.state.borrow_mut();
            let state = &mut *state;
            if !for_good {
                let turned = state.turned.entry(path.clone()).or_default();
                *turned = (*turned + quarters) % 4;
            }
            let left = state.turning.get_mut(&path);
            let Some(left) = left else { return };
            *left = left.saturating_sub(quarters as usize);
            if *left > 0 {
                return;
            }
            state.turning.remove(&path);
            if let Some(Ok(shown)) = state.seen.get_mut(&path) {
                shown.stamp = stamp(&path);
            }
        }
        self.fill();
    }

    /// At once: the next one comes, and a message brings it back.
    fn trash(self: &Rc<Self>) {
        let Some(here) = self.here() else { return };
        // Not while it is being changed.
        if self.state.borrow().turning.contains_key(&here) {
            return;
        }
        let at = {
            let mut state = self.state.borrow_mut();
            let at = state.at;
            state.list.remove(at);
            if let Some(name) = here.file_name() {
                state.entries.remove(name);
            }
            state.seen.remove(&here);
            at.min(state.list.len().saturating_sub(1))
        };
        self.go(at);
        self.away("trash", move || {
            let trashed = engine::trash(&here).map_err(|fault| fault.to_string());
            Told::Trashed(here, trashed)
        });
    }

    fn undo(&self) {
        let Some(last) = self.state.borrow_mut().trashed.pop() else {
            return;
        };
        self.window().global::<ui::Toasts>().set_open(false);
        self.away("undo", move || {
            Told::Back(engine::restore(&last).map_err(|fault| fault.to_string()))
        });
    }

    /// Asked for ahead, so that the menu opens at once.
    fn look_for_openers(&self, path: &Path) {
        let ending = |path: &Path| path.extension().map(|ending| ending.to_ascii_lowercase());
        let known = self
            .state
            .borrow()
            .openers
            .as_ref()
            .map(|(known, _)| ending(known));
        if known == Some(ending(path)) {
            return;
        }
        let path = path.to_path_buf();
        self.away("openers", move || {
            let mut openers = openers::find(&path);
            openers.apps.retain(|app| app.id != ENTRY);
            Told::Openers(path, openers)
        });
    }

    fn show_menu(&self, x: f32, y: f32) {
        if self.here().is_none() {
            return;
        }
        let item = |icon: &str, text: &str, key: &str| ui::MenuItem {
            icon: icon.into(),
            text: text.into(),
            key: key.into(),
            ..Default::default()
        };
        let mut state = self.state.borrow_mut();
        let mut all = vec![(vec![Act::Copy], item("copy", "Copy", "Ctrl C"))];
        let apps = state.openers.as_ref().map(|(_, openers)| &openers.apps[..]);
        let apps = apps.unwrap_or_default();
        if !apps.is_empty() {
            let items = apps.iter().map(|app| ui::SubItem {
                text: app.name.as_str().into(),
                ..Default::default()
            });
            let item = ui::MenuItem {
                items: ModelRc::new(VecModel::from(items.collect::<Vec<_>>())),
                ..item("external-link", "Open with", "")
            };
            all.push(((0..apps.len()).map(Act::OpenWith).collect(), item));
        }
        all.push((vec![Act::ShowInFiles], item("folder", "Show in Files", "")));
        all.push((
            vec![Act::Properties],
            item("info", "Properties", "Alt Enter"),
        ));
        all.push((vec![Act::Trash], item("trash-2", "Move to Trash", "Delete")));
        let (acts, items): (Vec<_>, Vec<_>) = all.into_iter().unzip();
        state.menu.1 = acts;
        drop(state);
        let items = ModelRc::new(VecModel::from(items));
        let ticket = self.window().invoke_show_menu(items, x, y);
        self.state.borrow_mut().menu.0 = ticket;
    }

    fn act(self: &Rc<Self>, act: Act) {
        let Some(here) = self.here() else { return };
        match act {
            Act::Trash => self.trash(),
            Act::Properties => self.keeper.show_properties(Of::Things(vec![here])),
            Act::Copy => copied::copy(&here),
            // With it chosen there.
            Act::ShowInFiles => self.keeper.show_folder(Some(&here)),
            Act::OpenWith(i) => {
                let state = self.state.borrow();
                let apps = state.openers.as_ref().map(|(_, openers)| &openers.apps);
                let Some(app) = apps.and_then(|apps| apps.get(i)).cloned() else {
                    return;
                };
                thread::spawn(move || {
                    if !openers::start(&app.id, &[here]) {
                        log::warn!("{} didn't start", app.id);
                    }
                });
            }
        }
    }
}

impl State {
    /// Puts the folder's pictures in their order. What was shown stays, or the one that took its
    /// place does.
    fn sort(&mut self, here: Option<&Path>) {
        let Some(folder) = &self.folder else { return };
        let hidden = here
            .and_then(Path::file_name)
            .is_some_and(|name| self.entries.get(name).is_some_and(|entry| entry.hidden));
        let wanted = |entry: &&Entry| {
            let name = Path::new(&*entry.name);
            let shown = here.is_some_and(|here| here.file_name() == Some(name.as_os_str()));
            !entry.kind.is_folder() && (shown || is_picture(name) && (hidden || !entry.hidden))
        };
        let entries: Vec<Entry> = self.entries.values().filter(wanted).cloned().collect();
        let order = Order {
            by: By::Name,
            down: false,
            folders_first: false,
        };
        let sorted = engine::sort(&entries, order).into_iter();
        let list: Vec<_> = sorted
            .map(|i| folder.join(&*entries[i as usize].name))
            .collect();
        let at = list.iter().position(|path| Some(&**path) == here);
        self.at = at.unwrap_or_else(|| self.at.min(list.len().saturating_sub(1)));
        self.list = list;
    }

    fn entry(&self, path: &Path) -> Option<Entry> {
        let about = fs::symlink_metadata(path).ok()?;
        let modified = about
            .modified()
            .ok()?
            .duration_since(SystemTime::UNIX_EPOCH)
            .ok()?;
        Some(Entry {
            name: path.file_name()?.into(),
            kind: engine::Kind::File,
            size: about.len(),
            modified: modified.as_secs() as i64,
            hidden: false,
        })
    }
}

fn unreadable(path: &Path) -> String {
    let ending = path
        .extension()
        .map(|ending| ending.to_string_lossy().to_uppercase());
    match ending {
        Some(ending) if ending == "HEIC" || ending == "HEIF" => "HEIC can't be shown".into(),
        _ if !path.exists() => "It isn't there anymore".into(),
        _ => "This picture can't be read".into(),
    }
}
