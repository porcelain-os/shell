//! The Viewer for documents: PDFs. What is read and drawn comes from another program, in a locked
//! room; see `porcelain_pdf`.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::Read as _;
use std::ops::Range;
use std::os::fd::AsFd as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use anyhow::Context as _;
use porcelain_files_engine::{self as engine, Follow, News};
use porcelain_kit::glass::{self, Over};
use porcelain_pdf::{Fault, Letters, Locked, Part, Start, Words};
use porcelain_theme::{file, menu_glass, radius, space};
use porcelain_ui::config;
use rustix::event::{PollFd, PollFlags, poll};
use slint::platform::{Clipboard, Key};
use slint::private_unstable_api::re_exports::WindowInner;
use slint::{
    CloseRequestResponse, ComponentHandle as _, Image, LogicalSize, Model as _, ModelRc,
    Rgba8Pixel, SharedString, Timer, TimerMode, VecModel, Weak,
};

use crate::openers::{self, Openers};
use crate::pinch;
use crate::properties::Of;
use crate::sticks::{self, Keeper};
use crate::ui;
use crate::viewer::{Pixels, Rect};
use find::Find;
use ink::Pen;
use painter::{Answer, Ask, Painter};
use view::{Spot, View};

mod find;
mod ink;
mod kept;
mod painter;
mod view;

const APP_ID: &str = "porcelain-viewer";
const ENTRY: &str = "porcelain-viewer.desktop";
/// The window's size without its title bar, for a page that is high and for one that is wide.
const HIGH: (f32, f32) = (760., 636.); // not a design value
const WIDE: (f32, f32) = (1000., 636.); // not a design value
/// For so long the window waits for the document, so that it opens in its shape.
const SHAPE: Duration = Duration::from_millis(700); // not a design value
/// What takes longer shows that it is being read.
const SLOW: Duration = Duration::from_millis(300); // not a design value
/// A page isn't drawn with more pixels than this. Only what is seen of it is, then.
const MOST: u64 = 10_000_000;
/// The list of pages: the most that a small page takes.
const SMALL: (f32, f32) = (108., 153.); // not a design value
/// So many small pages, and the words of so many pages, stay in memory.
const KEPT_SMALL: usize = 80;
const KEPT_WORDS: usize = 40;
/// One notch of a mouse wheel.
const NOTCH: f32 = 60.; // not a design value
/// Swipes that are further apart than this don't belong together.
const REST: Duration = Duration::from_millis(250); // not a design value
/// Clicks closer than this are one: a double or a triple click.
const AGAIN: Duration = Duration::from_millis(400); // not a design value
/// While words are chosen beyond the window, it scrolls this often.
const TICK: Duration = Duration::from_millis(16); // not a design value
/// From this close to a line, in points, the mouse chooses words.
const REACH: f32 = 14.; // not a design value
/// More than this isn't given to the middle mouse button.
const SHARED: usize = 1 << 20;

type Stamp = Option<(SystemTime, u64)>;

fn stamp(path: &Path) -> Stamp {
    let about = fs::metadata(path).ok()?;
    Some((about.modified().ok()?, about.len()))
}

/// By what it starts with, or at least by its name.
pub fn is_paper(path: &Path) -> bool {
    let ending = path
        .extension()
        .is_some_and(|end| end.eq_ignore_ascii_case("pdf"));
    let mut start = Vec::new();
    let is_file = fs::metadata(path).is_ok_and(|about| about.is_file());
    if !ending
        && is_file
        && let Ok(file) = fs::File::open(path)
    {
        let _ = file.take(1024).read_to_end(&mut start);
    }
    ending || start.windows(5).any(|bytes| bytes == b"%PDF-")
}

enum Told {
    /// From which opening of the file, as it can change.
    Paper(u64, Answer),
    Folder(News),
    Openers(Openers),
}

/// A picture with its pixels, which marks and glass are made of.
struct Drawn {
    pixels: Pixels,
    image: Image,
}

impl Drawn {
    fn new(pixels: Pixels) -> Self {
        let image = Image::from_rgba8_premultiplied(pixels.clone());
        Self { pixels, image }
    }
}

#[derive(Default)]
struct Page {
    /// All of it.
    base: Option<Drawn>,
    /// What is seen of it, sharp.
    part: Option<(Part, Drawn)>,
    failed: bool,
    /// From before the file changed.
    old: bool,
    marks: Option<(MarksOf, ModelRc<ui::PaperMark>)>,
}

/// What marks were made for: with anything else they are made again.
type MarksOf = (u64, u32, u32, Option<Part>);

/// A place in the text: the page, and the letter there.
type Place = (usize, usize);

#[derive(Clone)]
enum Held {
    /// Words are being chosen, from this on. What is chosen grows by letters, words or lines.
    Words(Place, Place, usize),
    /// The page is moved.
    Page(f32, f32),
}

struct Copying {
    from: Place,
    to: Place,
    texts: BTreeMap<usize, String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    Copy,
    ChooseAll,
    OpenWith(usize),
    ShowInFiles,
    Properties,
}

struct State {
    view: View,
    run: u64,
    painter: Option<Painter>,
    /// Where it was before the file changed, until somebody goes elsewhere: half written, it may
    /// not go that far.
    held_spot: Option<Spot>,
    /// Another version of the file, until it is open.
    next: Option<(u64, Painter)>,
    stamp: Stamp,
    password: String,
    busy: bool,
    open: bool,
    fault: Option<Fault>,
    pages: HashMap<usize, Page>,
    small: HashMap<usize, bool>,
    words: HashMap<usize, Words>,
    find: Find,
    /// What was found is shown as soon as its page is read.
    revealing: bool,
    chosen: Option<(Place, Place)>,
    /// Counts what was chosen and found.
    marks: u64,
    held: Option<Held>,
    mouse: (f32, f32),
    clicks: (usize, Option<Instant>, (f32, f32)),
    copying: Option<Copying>,
    list: bool,
    whole: bool,
    slots: Vec<Option<usize>>,
    swipe: (f32, Option<Instant>),
    menu: (i32, Vec<Vec<Act>>),
    openers: Option<Openers>,
}

pub struct App {
    window: Weak<ui::PaperWindow>,
    me: std::rc::Weak<App>,
    path: PathBuf,
    state: RefCell<State>,
    rows: Rc<VecModel<ui::PaperPage>>,
    small: Rc<VecModel<ui::PaperSmall>>,
    start: Arc<dyn Start>,
    keeper: Arc<dyn Keeper>,
    tell: Sender<Told>,
    told: Receiver<Told>,
    slow: Timer,
    beyond: Timer,
    follow: RefCell<Option<Follow>>,
}

/// An open window.
pub struct Paper {
    pub window: ui::PaperWindow,
    pub app: Rc<App>,
}

pub fn run(path: PathBuf) -> anyhow::Result<()> {
    let paper = open(path, Arc::new(Locked::default()), Arc::new(sticks::System))?;
    slint::set_xdg_app_id(APP_ID)?;
    follow_settings(&paper.window)?;
    let _pinches = pinch::when_open(&paper.window, |window, by| window.invoke_pinch(by));
    let end = paper.window.run().context("the window stopped");
    paper.app.end();
    end
}

type Ready = Arc<OnceLock<Weak<ui::PaperWindow>>>;

fn paint(
    start: &Arc<dyn Start>,
    path: &Path,
    password: String,
    run: u64,
    tell: &Sender<Told>,
    ready: &Ready,
) -> Painter {
    let (tell, ready) = (tell.clone(), ready.clone());
    Painter::new(start.clone(), path.into(), password, move |answer| {
        let _ = tell.send(Told::Paper(run, answer));
        // Without a window yet, it finds this by itself.
        if let Some(window) = ready.get() {
            let _ = window.upgrade_in_event_loop(|window| window.invoke_news());
        }
    })
}

/// The window, not shown yet.
pub fn open(
    path: PathBuf,
    start: Arc<dyn Start>,
    keeper: Arc<dyn Keeper>,
) -> anyhow::Result<Paper> {
    let (tell, told) = channel();
    let ready = Ready::default();
    // Before the window, which takes a moment, too.
    let stamp = stamp(&path);
    let painter = paint(&start, &path, String::new(), 0, &tell, &ready);
    let window = ui::PaperWindow::new().context("can't open a window")?;
    let _ = ready.set(window.as_weak());
    connect_kit(&window);
    show_settings(&window);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    window.set_name((*name).into());
    let app = Rc::new_cyclic(|me| App {
        window: window.as_weak(),
        me: me.clone(),
        path: path.clone(),
        state: RefCell::new(State {
            view: View::default(),
            run: 0,
            painter: Some(painter),
            held_spot: None,
            next: None,
            stamp,
            password: String::new(),
            busy: true,
            open: false,
            fault: None,
            pages: HashMap::new(),
            small: HashMap::new(),
            words: HashMap::new(),
            find: Find::default(),
            revealing: false,
            chosen: None,
            marks: 0,
            held: None,
            mouse: (0., 0.),
            clicks: (0, None, (0., 0.)),
            copying: None,
            list: false,
            whole: false,
            slots: Vec::new(),
            swipe: (0., None),
            menu: (-1, Vec::new()),
            openers: None,
        }),
        rows: Rc::default(),
        small: Rc::default(),
        start,
        keeper,
        tell,
        told,
        slow: Timer::default(),
        beyond: Timer::default(),
        follow: RefCell::default(),
    });
    window.set_pages(app.rows.clone().into());
    window.set_small_pages(app.small.clone().into());
    connect(&window, &app);
    window.window().set_size(LogicalSize::new(HIGH.0, HIGH.1));
    if let Ok(told) = app.told.recv_timeout(SHAPE) {
        if let Told::Paper(_, Answer::Opened(Ok(sizes))) = &told
            && let Some((wide, high)) = sizes.first()
            && wide > high
        {
            window.window().set_size(LogicalSize::new(WIDE.0, WIDE.1));
        }
        app.take(told);
    }
    app.wait();
    if let Some(folder) = path.parent() {
        let (say, tell) = (app.tell.clone(), app.teller());
        *app.follow.borrow_mut() = Some(engine::follow(folder, move |news| {
            let _ = say.send(Told::Folder(news));
            tell();
        }));
    }
    if window.get_locked() {
        window.invoke_password_focus();
    } else {
        window.invoke_take_focus();
    }
    Ok(Paper { window, app })
}

fn connect_kit(window: &ui::PaperWindow) {
    use ui::{Art, Theme};
    porcelain_kit::connect!(window);
}

fn show_settings(window: &ui::PaperWindow) {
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
fn follow_settings(window: &ui::PaperWindow) -> anyhow::Result<()> {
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

fn connect(window: &ui::PaperWindow, app: &Rc<App>) {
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
        "list" => app.toggle_list(),
        "previous" => app.step(-1),
        "next" => app.step(1),
        "smaller" => app.zoom_step(false),
        "larger" => app.zoom_step(true),
        "find" => app.open_find(),
        _ => app.full_screen(None),
    });
    on!(on_pointed, |app, x, y| app.pointed((x, y)));
    on!(on_pressed, |app, x, y, shift| app.pressed((x, y), shift));
    on!(on_moved, |app, x, y| app.moved((x, y)));
    on!(on_released, |app| app.released());
    on!(on_scrolled, |app, x, y, sideways, down, control| app
        .scrolled((x, y), sideways, down, control));
    on!(on_pinched, |app, x, y, by| {
        let at = app.on_screen((x, y));
        app.change(false, |view| view.zoom_to(view.zoom() * by, at));
    });
    on!(on_bar_moved, |app, at| app.bar_moved(at));
    on!(on_list_moved, |app| app.fill());
    on!(on_turned_to, |app, page| app.turn_to(page.max(0) as usize));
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
    on!(on_unlocked, |app, password| app.unlock(password.into()));
    on!(on_searched, |app, text| app.search(&text));
    on!(on_stepped, |app, way| app.find_step(way > 0));
    on!(on_find_closed, |app| app.close_find());
    on!(on_news, |app| app.news());
    on!(on_settings_changed, |app| {
        show_settings(&app.window());
        app.draw();
    });
    window
        .window()
        .on_close_requested(|| CloseRequestResponse::HideWindow);
}

impl App {
    fn window(&self) -> ui::PaperWindow {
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

    pub fn end(&self) {
        let mut state = self.state.borrow_mut();
        self.follow.borrow_mut().take();
        (state.painter, state.next) = (None, None);
        if state.open {
            kept::keep(&self.path, state.view.spot());
        }
    }

    fn news(self: &Rc<Self>) {
        while let Ok(told) = self.told.try_recv() {
            self.take(told);
        }
    }

    fn take(self: &Rc<Self>, told: Told) {
        match told {
            Told::Paper(run, answer) => {
                let (now, next) = {
                    let state = self.state.borrow();
                    let next = state.next.as_ref().map(|(run, _)| *run);
                    (state.run == run, next == Some(run))
                };
                match answer {
                    Answer::Opened(what) if now || next => self.opened(what, next),
                    // An older version of the file.
                    _ if !now => {}
                    Answer::Drawn(part, what) => self.drawn(part, what),
                    Answer::Small(part, what) => self.small_drawn(part, what),
                    Answer::Letters(page, what) => self.read(page, what.unwrap_or_default()),
                    Answer::Opened(_) => {}
                }
            }
            Told::Folder(news) => self.folder(news),
            Told::Openers(openers) => self.state.borrow_mut().openers = Some(openers),
        }
    }

    // ---- The document

    fn opened(self: &Rc<Self>, what: Result<Vec<(f32, f32)>, Fault>, next: bool) {
        let window = self.window();
        let sizes = match what {
            Ok(sizes) => sizes,
            Err(fault) => {
                let mut state = self.state.borrow_mut();
                // Half written, probably. What there was stays.
                if next && state.open {
                    state.next = None;
                    return;
                }
                state.busy = false;
                let again = state.fault == Some(Fault::Locked) && !state.password.is_empty();
                state.fault = Some(fault);
                drop(state);
                self.wait();
                window.set_wrong(fault == Fault::Locked && again);
                if fault == Fault::Locked {
                    window.invoke_password_focus();
                }
                return;
            }
        };
        let was_locked = window.get_locked();
        // Its place can only be found in a window with a size.
        self.resized();
        {
            let mut state = self.state.borrow_mut();
            let state = &mut *state;
            if next && let Some((run, painter)) = state.next.take() {
                (state.run, state.painter) = (run, Some(painter));
            }
            (state.busy, state.fault) = (false, None);
            let spot = state.held_spot.unwrap_or_else(|| match state.open {
                true => state.view.spot(),
                false => kept::spot(&self.path),
            });
            state.held_spot = Some(spot);
            state.open = true;
            state.pages.retain(|page, _| *page < sizes.len());
            for page in state.pages.values_mut() {
                (page.old, page.failed) = (true, false);
            }
            state.small.clear();
            state.words.clear();
            state.find.clear();
            (state.chosen, state.held, state.copying) = (None, None, None);
            state.marks += 1;
            let small = sizes.iter().map(|&(wide, high)| {
                let by = (SMALL.0 / wide).min(SMALL.1 / high);
                ui::PaperSmall {
                    width: (wide * by).round().max(1.),
                    height: (high * by).round().max(1.),
                    ..Default::default()
                }
            });
            self.small.set_vec(small.collect::<Vec<_>>());
            window.set_count(sizes.len() as i32);
            state.view.show(sizes);
            state.view.go(spot);
        }
        window.set_has_pages(true);
        self.wait();
        self.resized();
        self.show_find(false);
        if was_locked {
            window.invoke_take_focus();
        }
        self.look_for_openers();
    }

    /// Says what there is instead of pages.
    fn wait(&self) {
        let window = self.window();
        let (open, fault) = {
            let state = self.state.borrow();
            (state.open, state.fault)
        };
        self.slow.stop();
        window.set_opening(false);
        window.set_locked(fault == Some(Fault::Locked));
        let title = match fault {
            None | Some(Fault::Locked) => "",
            Some(_) if !self.path.exists() => "It isn't there anymore",
            Some(Fault::NoRoom) => "PDFs can't be opened right now",
            Some(_) => "This PDF can't be read",
        };
        window.set_state_icon("file-text".into());
        window.set_state_title(title.into());
        if !open && fault.is_none() {
            let weak = self.window.clone();
            self.slow.start(TimerMode::SingleShot, SLOW, move || {
                if let Some(window) = weak.upgrade() {
                    window.set_opening(true);
                }
            });
        }
    }

    fn unlock(&self, password: String) {
        let mut state = self.state.borrow_mut();
        if state.busy || state.open {
            return;
        }
        state.password.clone_from(&password);
        state.busy = true;
        if let Some(painter) = &state.painter {
            painter.ask(Ask::Open(password));
        }
    }

    fn folder(&self, news: News) {
        let entries = match news {
            News::More(entries) | News::All(entries) | News::Changed { now: entries, .. } => {
                entries
            }
            News::Read { .. } => return,
            News::Ended(fault) => return log::info!("the folder isn't followed anymore: {fault}"),
        };
        let name = self.path.file_name();
        if !entries.iter().any(|one| Some(&*one.name) == name) {
            return;
        }
        let now = stamp(&self.path);
        let mut state = self.state.borrow_mut();
        if now.is_none() || now == state.stamp {
            return;
        }
        state.stamp = now;
        let run = state.next.as_ref().map_or(state.run, |(run, _)| *run) + 1;
        let ready = Ready::default();
        let _ = ready.set(self.window.clone());
        let password = state.password.clone();
        let painter = paint(&self.start, &self.path, password, run, &self.tell, &ready);
        if !state.open {
            state.fault = None;
        }
        state.next = Some((run, painter));
    }

    // ---- Reading and drawing

    /// Asks for what is needed most, one thing at a time.
    fn fill(&self) {
        let window = self.window();
        let list = self.list_seen(&window);
        let mut state = self.state.borrow_mut();
        let state = &mut *state;
        if state.busy || !state.open {
            return;
        }
        let Some(painter) = &state.painter else {
            return;
        };
        if let Some(ask) = state.next_ask(list, window.window().scale_factor()) {
            painter.ask(ask);
            state.busy = true;
        }
    }

    /// Which pages the list at the side shows.
    fn list_seen(&self, window: &ui::PaperWindow) -> Range<usize> {
        let count = self.small.row_count();
        if !window.get_list_open() || window.get_whole() || count == 0 {
            return 0..0;
        }
        let (each, height) = (window.get_list_each(), self.height(window));
        let first = (-window.get_list_at() / each).floor().max(0.) as usize;
        let shown = (height / each).ceil() as usize + 1;
        first.min(count)..(first + shown).min(count)
    }

    fn height(&self, window: &ui::PaperWindow) -> f32 {
        let window = window.window();
        window.size().height as f32 / window.scale_factor()
    }

    fn drawn(&self, part: Part, what: Result<Pixels, Fault>) {
        let number = part.page as usize;
        let scale = self.window().window().scale_factor();
        {
            let mut state = self.state.borrow_mut();
            let state = &mut *state;
            state.busy = false;
            let zoom = state.view.zoom();
            let page = state.pages.entry(number).or_default();
            match what {
                Ok(mut pixels) => {
                    let place = part.whole.0 as f32 / (state.view.size(number).0 * zoom);
                    let radius = (radius::ROW / 2.) as f32 * scale * place;
                    ink::round(&mut pixels, (part.x, part.y), part.whole, radius);
                    if (part.width, part.height) == part.whole {
                        page.base = Some(Drawn::new(pixels));
                        (page.part, page.old) = (None, false);
                    } else {
                        page.part = Some((part, Drawn::new(pixels)));
                    }
                }
                Err(fault) => {
                    log::info!("page {} can't be drawn: {fault:?}", number + 1);
                    *page = Page {
                        failed: true,
                        ..Default::default()
                    };
                }
            }
        }
        self.draw();
        self.fill();
    }

    fn small_drawn(&self, part: Part, what: Result<Pixels, Fault>) {
        let page = part.page as usize;
        let mut state = self.state.borrow_mut();
        state.busy = false;
        state.small.insert(page, what.is_ok());
        if let Ok(mut pixels) = what
            && let Some(mut row) = self.small.row_data(page)
        {
            let radius = space::TIGHT as f32 * part.whole.0 as f32 / row.width;
            ink::round(&mut pixels, (0, 0), part.whole, radius);
            row.picture = Image::from_rgba8_premultiplied(pixels);
            row.has_picture = true;
            self.small.set_row_data(page, row);
        }
        if state.small.len() > KEPT_SMALL {
            // The one that is furthest away.
            let far = state
                .small
                .keys()
                .copied()
                .max_by_key(|one| one.abs_diff(page));
            if let Some(far) = far {
                state.small.remove(&far);
                if let Some(row) = self.small.row_data(far) {
                    let row = ui::PaperSmall {
                        has_picture: false,
                        picture: Image::default(),
                        ..row
                    };
                    self.small.set_row_data(far, row);
                }
            }
        }
        drop(state);
        self.fill();
    }

    fn read(&self, page: usize, letters: Letters) {
        let words = Words::new(&letters);
        let (pages, first) = {
            let mut state = self.state.borrow_mut();
            let state = &mut *state;
            state.busy = false;
            if !state.find.has_read(page) {
                state.find.add(page, words.index());
            }
            if let Some(copying) = &mut state.copying {
                copying.add(page, &words);
            }
            state.words.insert(page, words);
            if state.words.len() > KEPT_WORDS {
                let at = state.view.at();
                let needed = state.find.shown().map(|(page, _)| page);
                let others = state
                    .words
                    .keys()
                    .copied()
                    .filter(|one| Some(*one) != needed);
                if let Some(far) = others.max_by_key(|one| one.abs_diff(at)) {
                    state.words.remove(&far);
                }
            }
            state.marks += 1;
            let pages = state.view.pages();
            (pages, state.find.open && state.find.first(pages))
        };
        self.copied();
        self.show_find(first);
        if self.state.borrow().view.seen(0.).contains(&page) && pages > 0 {
            self.draw();
            self.point();
        }
        self.fill();
    }

    // ---- Where it is

    fn resized(&self) {
        let window = self.window();
        let scale = window.window().scale_factor();
        let room = (
            window.get_room_width() * scale,
            self.height(&window) * scale,
        );
        self.state.borrow_mut().view.resize(room, scale);
        self.draw();
        self.fill();
    }

    /// In pixels of the screen, from the corner of the part with the pages.
    fn on_screen(&self, (x, y): (f32, f32)) -> (f32, f32) {
        let scale = self.window().window().scale_factor();
        (x * scale, y * scale)
    }

    /// Changes what is shown. What isn't far away is scrolled to, so that the eye can follow.
    fn change(&self, glides: bool, change: impl FnOnce(&mut View)) {
        let window = self.window();
        let (at, far) = {
            let mut state = self.state.borrow_mut();
            if !state.open {
                return;
            }
            state.held_spot = None;
            let view = &mut state.view;
            let (zoom, down, at) = (view.zoom(), view.down(), view.at());
            change(view);
            let far = (view.down() - down) as f32;
            let near = far.abs() <= 2. * view.room().1;
            let same = view.zoom() == zoom && !view.is_single();
            window.set_grows(glides && view.zoom() != zoom && !view.is_single());
            (at, (glides && same && near).then_some(far))
        };
        if let Some(far) = far.filter(|far| *far != 0.) {
            let scale = window.window().scale_factor();
            let from = window.get_shift() + far / scale;
            window.set_glides(false);
            window.set_shift(from);
            self.draw_with(far.abs().max(from.abs() * scale));
            // Looked at once, or it would start from where it was.
            window.get_shift();
            window.set_glides(true);
            window.set_shift(0.);
        } else {
            self.draw();
        }
        let now = self.state.borrow().view.at();
        if now != at && window.get_list_open() {
            window.invoke_show_small(now as i32);
        }
        self.point();
        self.fill();
    }

    fn turn_to(&self, page: usize) {
        self.change(true, |view| view.turn_to(page));
    }

    fn step(&self, by: isize) {
        self.change(true, |view| {
            // Back to the start of this one first, if it is far up.
            let spot = view.spot();
            let inside = !view.is_single() && spot.page == view.at() && spot.down > 60.; // not a design value
            let to = view.at().saturating_add_signed(by);
            view.turn_to(if by == -1 && inside { view.at() } else { to });
        });
    }

    fn zoom_step(&self, larger: bool) {
        self.change(true, |view| view.step(larger, view.middle()));
    }

    fn scrolled(&self, at: (f32, f32), sideways: f32, down: f32, control: bool) {
        if control {
            let at = self.on_screen(at);
            let by = 1.25_f32.powf(down / NOTCH); // not a design value
            return self.change(false, |view| view.zoom_to(view.zoom() * by, at));
        }
        let (right, below) = self.on_screen((-sideways, -down));
        if !self.state.borrow().view.is_single() {
            return self.change(false, |view| view.scroll(right, f64::from(below)));
        }
        // One page after the other. One that is larger than the screen scrolls first.
        let before = self.state.borrow().view.down();
        self.change(false, |view| view.scroll(right, f64::from(below)));
        let go = {
            let mut state = self.state.borrow_mut();
            let still = state.view.down() == before;
            let now = Instant::now();
            let (far, last) = &mut state.swipe;
            if last.is_none_or(|last| now - last > REST) || !still {
                *far = 0.;
            }
            *last = Some(now);
            let before = *far;
            *far -= down;
            let steps = |far: f32| (far / NOTCH).trunc() as isize;
            if still {
                steps(*far) - steps(before)
            } else {
                0
            }
        };
        if go != 0 {
            self.change(false, |view| {
                view.turn_to(view.at().saturating_add_signed(go));
            });
        }
    }

    fn bar_moved(&self, at: f32) {
        let scale = self.window().window().scale_factor();
        let to = f64::from(-at * scale);
        // It also says so when it was moved from here.
        if (self.state.borrow().view.down() - to).abs() >= 1. {
            self.change(false, |view| view.scroll_to(to));
        }
    }

    fn toggle_list(&self) {
        let on = {
            let mut state = self.state.borrow_mut();
            state.list = !state.list;
            state.list
        };
        let window = self.window();
        window.set_list_open(on);
        self.resized();
        if on {
            window.invoke_show_small(self.state.borrow().view.at() as i32);
            self.fill();
        }
    }

    /// On or off, or the other one of the two.
    fn full_screen(&self, on: Option<bool>) {
        let on = {
            let mut state = self.state.borrow_mut();
            state.whole = on.unwrap_or(!state.whole);
            let whole = state.whole;
            state.view.single(whole);
            whole
        };
        let window = self.window();
        window.set_whole(on);
        window.window().set_fullscreen(on);
        self.resized();
    }

    fn draw(&self) {
        self.draw_with(0.);
    }

    /// Brings the window up to date, with so much more above and below, because it glides.
    fn draw_with(&self, more: f32) {
        let window = self.window();
        let scale = window.window().scale_factor();
        let mut state = self.state.borrow_mut();
        let state = &mut *state;
        if !state.open {
            return;
        }
        window.set_at(state.view.at() as i32);
        window.set_zoom(format!("{:.0}%", state.view.percent()).into());
        window.set_can_move(state.view.is_wide());
        window.set_all((state.view.all() / f64::from(scale)) as f32);
        window.set_bar_at((-state.view.down() / f64::from(scale)) as f32);
        let seen = state.view.seen(more);
        // What is far away is let go of.
        let near = seen.start().saturating_sub(2)..=seen.end() + 2;
        state.pages.retain(|page, _| near.contains(page));
        for slot in &mut state.slots {
            slot.take_if(|page| !seen.contains(page));
        }
        let mut grows = vec![true; state.slots.len()];
        for page in seen {
            if state.slots.contains(&Some(page)) {
                continue;
            }
            let free = state.slots.iter().position(Option::is_none);
            let free = free.unwrap_or_else(|| {
                state.slots.push(None);
                grows.push(false);
                state.slots.len() - 1
            });
            (state.slots[free], grows[free]) = (Some(page), false);
        }
        for i in 0..state.slots.len() {
            let row = match state.slots[i] {
                None => ui::PaperPage::default(),
                Some(page) => ui::PaperPage {
                    grows: grows[i],
                    ..state.row(page, scale)
                },
            };
            match self.rows.row_data(i) {
                None => self.rows.push(row),
                Some(old) if old != row => self.rows.set_row_data(i, row),
                Some(_) => {}
            }
        }
        let pill = [
            window.get_pill_x(),
            window.get_pill_y(),
            window.get_pill_width(),
            window.get_pill_height(),
        ];
        window.set_look(self.glass_over(&window, state, pill));
        if state.find.open {
            let find = [
                window.get_find_x(),
                window.get_find_y(),
                window.get_find_width(),
                window.get_find_height(),
            ];
            window.set_find_look(self.glass_over(&window, state, find));
        }
    }

    /// Glass over the pages that are behind it now.
    fn glass_over(&self, window: &ui::PaperWindow, state: &State, glass: [f32; 4]) -> Image {
        let theme = window.global::<ui::Theme>();
        let scale = window.window().scale_factor();
        let [x, y, width, height] = glass.map(|v| (v * scale).round());
        if width < 1. || height < 1. {
            return Image::default();
        }
        let around = match state.whole {
            true => slint::Color::from_rgb_u8(0, 0, 0),
            false => theme.get_solid_color(),
        };
        // Only as many pixels as the glass looks at.
        let by = glass::over_picture_step(scale);
        let edge = (menu_glass::BLUR as f32 * scale * 3. / by).ceil();
        let (wide, high) = (
            (width / by).ceil() + 2. * edge,
            (height / by).ceil() + 2. * edge,
        );
        let (left, top) = (x - edge * by, y - edge * by);
        let mut behind = Pixels::new(wide as u32, high as u32);
        let side = window.get_room_x() * scale;
        let pages: Vec<(Rect, Option<&Pixels>)> = state
            .slots
            .iter()
            .flatten()
            .map(|page| {
                let base = state.pages.get(page).and_then(|page| page.base.as_ref());
                (state.view.place(*page), base.map(|base| &base.pixels))
            })
            .collect();
        for (row, pixels) in behind
            .make_mut_slice()
            .chunks_exact_mut(wide as usize)
            .enumerate()
        {
            let y = top + (row as f32 + 0.5) * by;
            for (column, pixel) in pixels.iter_mut().enumerate() {
                let x = left + (column as f32 + 0.5) * by - side;
                let here = pages.iter().find(|(place, _)| {
                    (place.x..place.x + place.width).contains(&x)
                        && (place.y..place.y + place.height).contains(&y)
                });
                if let Some((place, base)) = here {
                    *pixel = base.map_or(Rgba8Pixel::new(255, 255, 255, 255), |base| {
                        sample(
                            base,
                            (x - place.x) / place.width,
                            (y - place.y) / place.height,
                            by / place.width,
                        )
                    });
                }
            }
        }
        glass::over_picture(
            &behind,
            Over {
                picture: [left, top, wide * by, high * by],
                glass: [x, y, width, height],
                around,
                dark: theme.get_dark(),
                scale,
            },
        )
    }

    // ---- Words

    fn pointed(&self, at: (f32, f32)) {
        self.state.borrow_mut().mouse = at;
        self.point();
    }

    /// The mouse over words looks like it.
    fn point(&self) {
        let window = self.window();
        let state = self.state.borrow();
        let over = match &state.held {
            Some(Held::Words(..)) => true,
            Some(Held::Page(..)) => false,
            None => state.is_over_words(self.on_screen(state.mouse)),
        };
        window.set_over_words(over);
    }

    fn pressed(&self, at: (f32, f32), shift: bool) {
        let place = self.on_screen(at);
        {
            let mut state = self.state.borrow_mut();
            let state = &mut *state;
            let now = Instant::now();
            let (clicks, last, before) = &mut state.clicks;
            let near = (before.0 - at.0).hypot(before.1 - at.1) < space::SMALL as f32;
            let again = near && last.is_some_and(|last| now - last < AGAIN);
            *clicks = if again { *clicks % 3 + 1 } else { 1 };
            (*last, *before) = (Some(now), at);
            let grain = *clicks;
            state.held = Some(Held::Page(at.0, at.1));
            if state.is_over_words(place)
                && let Some((from, to)) = state.words_at(place, grain)
            {
                match state.chosen.filter(|_| shift) {
                    Some((anchor, _)) => {
                        state.held = Some(Held::Words(anchor, anchor, 1));
                        state.chosen = Some((anchor, to));
                    }
                    None => {
                        state.held = Some(Held::Words(from, to, grain));
                        state.chosen = Some((from, to));
                    }
                }
            } else {
                state.chosen = None;
            }
            state.marks += 1;
        }
        self.draw();
        self.point();
    }

    fn moved(&self, at: (f32, f32)) {
        let held = {
            let mut state = self.state.borrow_mut();
            state.mouse = at;
            state.held.clone()
        };
        match held {
            None => {}
            Some(Held::Page(x, y)) => {
                self.state.borrow_mut().held = Some(Held::Page(at.0, at.1));
                let (right, down) = self.on_screen((x - at.0, y - at.1));
                if self.state.borrow().view.is_wide() {
                    self.change(false, |view| view.scroll(right, f64::from(down)));
                }
            }
            Some(Held::Words(..)) => {
                self.choose_to(at);
                let height = self.height(&self.window());
                if (0. ..height).contains(&at.1) {
                    self.beyond.stop();
                } else if !self.beyond.running() {
                    let weak = self.me.clone();
                    self.beyond.start(TimerMode::Repeated, TICK, move || {
                        if let Some(app) = weak.upgrade() {
                            app.scroll_beyond();
                        }
                    });
                }
            }
        }
    }

    fn scroll_beyond(&self) {
        let (at, held) = {
            let state = self.state.borrow();
            (state.mouse, matches!(state.held, Some(Held::Words(..))))
        };
        let height = self.height(&self.window());
        let far = at.1.min(0.) + (at.1 - height).max(0.);
        if !held || far == 0. {
            return self.beyond.stop();
        }
        // The further away, the faster.
        let (_, down) = self.on_screen((0., far / 6.));
        self.change(false, |view| view.scroll(0., f64::from(down)));
        self.choose_to(at);
    }

    /// What is chosen goes on to here.
    fn choose_to(&self, at: (f32, f32)) {
        let place = self.on_screen(at);
        {
            let mut state = self.state.borrow_mut();
            let Some(Held::Words(from, to, grain)) = state.held else {
                return;
            };
            let Some((start, end)) = state.words_at(place, grain) else {
                return;
            };
            let chosen = Some(if start < from {
                (to, start)
            } else {
                (from, end.max(to))
            });
            if state.chosen == chosen {
                return;
            }
            state.chosen = chosen;
            state.marks += 1;
        }
        self.draw();
    }

    fn released(&self) {
        self.beyond.stop();
        let text = {
            let mut state = self.state.borrow_mut();
            let words = matches!(state.held.take(), Some(Held::Words(..)));
            state.chosen.take_if(|(from, to)| from == to);
            state
                .chosen_here()
                .filter(|text| words && text.len() <= SHARED)
        };
        if let Some(text) = text {
            self.give(&text, Clipboard::SelectionClipboard);
        }
        self.point();
    }

    fn give(&self, text: &str, which: Clipboard) {
        let window = self.window();
        let inner = WindowInner::from_pub(window.window());
        inner.context().platform().set_clipboard_text(text, which);
    }

    fn choose_all(&self) {
        {
            let mut state = self.state.borrow_mut();
            let Some(last) = state.view.pages().checked_sub(1) else {
                return;
            };
            state.chosen = Some(((0, 0), (last, usize::MAX)));
            state.marks += 1;
        }
        self.draw();
    }

    /// Pages that weren't read yet are read first.
    fn copy(&self) {
        {
            let mut state = self.state.borrow_mut();
            let state = &mut *state;
            let Some((from, to)) = state.sorted() else {
                return;
            };
            let mut copying = Copying {
                from,
                to,
                texts: BTreeMap::new(),
            };
            for (page, words) in &state.words {
                copying.add(*page, words);
            }
            state.copying = Some(copying);
        }
        self.copied();
        self.fill();
    }

    fn copied(&self) {
        let done = self
            .state
            .borrow_mut()
            .copying
            .take_if(|copying| copying.is_done());
        if let Some(copying) = done {
            let texts: Vec<_> = copying.texts.into_values().collect();
            self.give(&texts.join("\n"), Clipboard::DefaultClipboard);
        }
    }

    // ---- Find

    fn open_find(&self) {
        let window = self.window();
        {
            let mut state = self.state.borrow_mut();
            if !state.open {
                return;
            }
            let chosen = state.chosen_here();
            let chosen = chosen.filter(|text| text.len() < 100 && !text.contains('\n'));
            if let Some(text) = chosen {
                window.set_find_text(text.into());
            }
            state.find.open = true;
        }
        window.set_find_open(true);
        self.search(&window.get_find_text());
        window.invoke_find_focus();
    }

    fn close_find(&self) {
        let window = self.window();
        window.set_find_open(false);
        {
            let mut state = self.state.borrow_mut();
            state.find.close();
            state.revealing = false;
            state.marks += 1;
        }
        self.draw();
        window.invoke_take_focus();
    }

    fn search(&self, text: &str) {
        let first = {
            let mut state = self.state.borrow_mut();
            let state = &mut *state;
            state.marks += 1;
            let from = state.view.at();
            state.find.search(text, from);
            state.find.first(state.view.pages())
        };
        self.draw();
        self.show_find(first);
        self.fill();
    }

    fn find_step(&self, forward: bool) {
        if self.state.borrow_mut().find.step(forward) {
            self.state.borrow_mut().marks += 1;
            self.show_find(true);
            self.draw();
            self.fill();
        }
    }

    /// Says how many there are, and goes to the one that is shown.
    fn show_find(&self, reveal: bool) {
        let window = self.window();
        let (part, page) = {
            let mut state = self.state.borrow_mut();
            let state = &mut *state;
            let note = state.find.note(state.view.pages());
            window.set_find_note(note.into());
            window.set_found(!state.find.is_empty());
            state.revealing |= reveal;
            let Some((page, range)) = state.find.shown().filter(|_| state.revealing) else {
                return;
            };
            let Some(words) = state.words.get(&page) else {
                return;
            };
            state.revealing = false;
            let areas = words.areas(range).into_iter();
            (areas.reduce(porcelain_pdf::Rect::with), page)
        };
        if let Some(part) = part {
            // The field and the buttons are over the first and last bit of the window.
            let (_, under) =
                self.on_screen((0., file::TOOLBAR_HEIGHT as f32 + 2. * space::LARGE as f32));
            self.change(true, |view| view.reveal(page, part, under));
        }
    }

    // ---- What can be done

    /// Whether there is something for this key here.
    fn key(&self, text: &str, control: bool, shift: bool, alt: bool) -> bool {
        let is = |key: Key| text == SharedString::from(key).as_str();
        if alt {
            if is(Key::Return) {
                self.act(Act::Properties);
            }
            return is(Key::Return);
        }
        if control {
            match text {
                "c" => self.act(Act::Copy),
                "a" => self.act(Act::ChooseAll),
                "f" => self.open_find(),
                "g" | "G" => self.find_step(!shift),
                "+" | "=" => self.zoom_step(true),
                "-" => self.zoom_step(false),
                "0" => self.change(true, View::fit),
                "w" | "q" => {
                    let _ = self.window().hide();
                }
                _ if is(Key::Home) => self.turn_to(0),
                _ if is(Key::End) => self.turn_to(usize::MAX),
                _ => return false,
            }
            return true;
        }
        let (room, wide, single, stays) = {
            let state = self.state.borrow();
            let view = &state.view;
            let stays = view.all() <= f64::from(view.room().1) + 1.;
            (view.room(), view.is_wide(), view.is_single(), stays)
        };
        let scroll = |right: f32, down: f32| {
            self.change(true, |view| {
                view.scroll(right * room.0, f64::from(down * room.1));
            });
        };
        // A little of what was read stays, so that the eye finds on.
        const SCREEN: f32 = 0.9; // not a design value
        const BIT: f32 = 0.125; // not a design value
        let turns = single && stays;
        match text {
            _ if is(Key::LeftArrow) && wide => scroll(-BIT, 0.),
            _ if is(Key::RightArrow) && wide => scroll(BIT, 0.),
            _ if is(Key::UpArrow) && !turns => scroll(0., -BIT),
            _ if is(Key::DownArrow) && !turns => scroll(0., BIT),
            " " if !turns => scroll(0., if shift { -SCREEN } else { SCREEN }),
            " " => self.step(if shift { -1 } else { 1 }),
            _ if is(Key::LeftArrow) || is(Key::PageUp) || is(Key::UpArrow) => self.step(-1),
            _ if is(Key::RightArrow) || is(Key::PageDown) || is(Key::DownArrow) => self.step(1),
            _ if is(Key::Home) => self.turn_to(0),
            _ if is(Key::End) => {
                self.change(true, |view| match view.is_single() {
                    true => view.turn_to(usize::MAX),
                    false => view.scroll_to(f64::MAX),
                });
            }
            _ if is(Key::F11) => self.full_screen(None),
            _ if is(Key::F3) => self.find_step(!shift),
            _ if is(Key::Escape) => self.escape(),
            "+" | "=" => self.zoom_step(true),
            "-" => self.zoom_step(false),
            "0" => self.change(true, View::fit),
            "f" | "F" => self.full_screen(None),
            _ => return false,
        }
        true
    }

    /// One thing after the other.
    fn escape(&self) {
        let (finds, chosen, whole) = {
            let state = self.state.borrow();
            (state.find.open, state.chosen.is_some(), state.whole)
        };
        if finds {
            self.close_find();
        } else if chosen {
            {
                let mut state = self.state.borrow_mut();
                state.chosen = None;
                state.marks += 1;
            }
            self.draw();
        } else if whole {
            self.full_screen(Some(false));
        } else {
            let _ = self.window().hide();
        }
    }

    /// Asked for ahead, so that the menu opens at once.
    fn look_for_openers(&self) {
        if self.state.borrow().openers.is_some() {
            return;
        }
        let (say, path) = (self.tell.clone(), self.path.clone());
        thread::spawn(move || {
            let mut openers = openers::find(&path);
            openers.apps.retain(|app| app.id != ENTRY);
            let _ = say.send(Told::Openers(openers));
        });
    }

    fn show_menu(&self, x: f32, y: f32) {
        // The openers come without a word, as nothing on the screen changes.
        while let Ok(told) = self.told.try_recv() {
            if let Some(app) = self.me.upgrade() {
                app.take(told);
            }
        }
        let item = |icon: &str, text: &str, key: &str| ui::MenuItem {
            icon: icon.into(),
            text: text.into(),
            key: key.into(),
            ..Default::default()
        };
        let window = self.window();
        let mut state = self.state.borrow_mut();
        if !state.open {
            return;
        }
        let mut all = Vec::new();
        if state.chosen.is_some() {
            all.push((vec![Act::Copy], item("copy", "Copy", "Ctrl C")));
        }
        all.push((
            vec![Act::ChooseAll],
            item("check-square", "Select all", "Ctrl A"),
        ));
        let apps = state.openers.as_ref().map(|openers| &openers.apps[..]);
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
        let (acts, items): (Vec<_>, Vec<_>) = all.into_iter().unzip();
        state.menu.1 = acts;
        drop(state);
        let items = ModelRc::new(VecModel::from(items));
        // The menu counts from the window's corner.
        let ticket = window.invoke_show_menu(items, x + window.get_room_x(), y);
        self.state.borrow_mut().menu.0 = ticket;
    }

    fn act(&self, act: Act) {
        match act {
            Act::Copy => self.copy(),
            Act::ChooseAll => self.choose_all(),
            Act::Properties => {
                let of = Of::Things(vec![self.path.clone()]);
                self.keeper.show_properties(of);
            }
            Act::ShowInFiles => self.keeper.show_folder(Some(&self.path)),
            Act::OpenWith(i) => {
                let state = self.state.borrow();
                let apps = state.openers.as_ref().map(|openers| &openers.apps);
                let Some(app) = apps.and_then(|apps| apps.get(i)).cloned() else {
                    return;
                };
                let path = self.path.clone();
                thread::spawn(move || {
                    if !openers::start(&app.id, &[path]) {
                        log::warn!("{} didn't start", app.id);
                    }
                });
            }
        }
    }
}

/// The middle of four pixels around here, which are apart by about half of `by`.
fn sample(from: &Pixels, x: f32, y: f32, by: f32) -> Rgba8Pixel {
    let (wide, high) = (from.width() as usize, from.height() as usize);
    let apart = by * wide as f32 / 4.;
    let source = from.as_slice();
    let mut sum = [0u32; 4];
    for (right, down) in [(-1., -1.), (1., -1.), (-1., 1.), (1., 1.)] {
        let x = (x * wide as f32 + right * apart).max(0.) as usize;
        let y = (y * high as f32 + down * apart).max(0.) as usize;
        let p = source[y.min(high - 1) * wide + x.min(wide - 1)];
        for (sum, v) in sum.iter_mut().zip([p.r, p.g, p.b, p.a]) {
            *sum += u32::from(v);
        }
    }
    let [r, g, b, a] = sum.map(|v| (v / 4) as u8);
    Rgba8Pixel::new(r, g, b, a)
}

impl Copying {
    fn add(&mut self, page: usize, words: &Words) {
        if !(self.from.0..=self.to.0).contains(&page) {
            return;
        }
        let start = if page == self.from.0 { self.from.1 } else { 0 };
        let end = if page == self.to.0 {
            self.to.1
        } else {
            usize::MAX
        };
        let end = end.min(words.len());
        self.texts.insert(page, words.text(start.min(end)..end));
    }

    fn missing(&self) -> Option<usize> {
        (self.from.0..=self.to.0).find(|page| !self.texts.contains_key(page))
    }

    fn is_done(&self) -> bool {
        self.texts.len() == self.to.0 - self.from.0 + 1
    }
}

impl State {
    /// The part of a large page that has to be sharp, and is a little more than what is seen.
    fn part(&self, page: usize) -> Part {
        let place = self.view.place(page);
        let whole = (place.width as u32, place.height as u32);
        let room = self.view.room();
        let within = |at: f32, room: f32, size: u32| {
            let more = room / 8.;
            let from = (-at - more).max(0.) as u32;
            let to = ((room - at + more).max(0.) as u32).min(size);
            (from.min(to), to - from.min(to))
        };
        let (x, width) = within(place.x, room.0, whole.0);
        let (y, height) = within(place.y, room.1, whole.1);
        Part {
            page: page as u32,
            whole,
            x,
            y,
            width,
            height,
        }
    }

    /// How large a page is drawn: as it is shown, unless that is very large.
    fn base(&self, page: usize) -> (u32, u32) {
        let part = self.part(page);
        let (wide, high) = part.whole;
        let all = u64::from(wide) * u64::from(high);
        if all <= MOST || (part.width, part.height) == part.whole {
            return part.whole;
        }
        let by = (MOST as f64 / 2. / all as f64).sqrt();
        let less = |size: u32| ((f64::from(size) * by) as u32).max(1);
        (less(wide), less(high))
    }

    fn next_ask(&self, list: Range<usize>, scale: f32) -> Option<Ask> {
        let seen = self.view.seen(0.);
        let lacks_base = |page: usize| {
            let size = self.base(page);
            let ready = self.pages.get(&page).is_some_and(|one| {
                let is = |base: &Drawn| (base.pixels.width(), base.pixels.height()) == size;
                one.failed || !one.old && one.base.as_ref().is_some_and(is)
            });
            (!ready).then(|| Ask::Draw(Part::whole(page as u32, size)))
        };
        let lacks_part = |page: usize| {
            let part = self.part(page);
            let one = self.pages.get(&page)?;
            if self.base(page) == part.whole || part.bytes() == 0 || one.failed {
                return None;
            }
            // What is seen, without the bit more.
            let place = self.view.place(page);
            let room = self.view.room();
            let ready = one.part.as_ref().is_some_and(|(has, _)| {
                let covers = |at: f32, room: f32, from: u32, size: u32, all: u32| {
                    let (seen, end) = ((-at).max(0.), (room - at).min(all as f32));
                    from as f32 <= seen && (from + size) as f32 >= end
                };
                has.whole == part.whole
                    && covers(place.x, room.0, has.x, has.width, has.whole.0)
                    && covers(place.y, room.1, has.y, has.height, has.whole.1)
            });
            (!ready).then_some(Ask::Draw(part))
        };
        let lacks_words =
            |page: usize| (!self.words.contains_key(&page)).then_some(Ask::Letters(page));
        // The one that is read first, then those around it.
        let at = self.view.at();
        let around = std::iter::once(at).filter(|at| seen.contains(at));
        let around: Vec<_> = around
            .chain(seen.clone().filter(|page| *page != at))
            .collect();
        let each = |ask: &dyn Fn(usize) -> Option<Ask>| around.iter().find_map(|page| ask(*page));
        if let Some(ask) = each(&lacks_base).or_else(|| each(&lacks_part)) {
            return Some(ask);
        }
        let shown = self.find.shown().filter(|_| self.revealing);
        if let Some(ask) = shown.and_then(|(page, _)| lacks_words(page)) {
            return Some(ask);
        }
        if let Some(ask) = each(&lacks_words) {
            return Some(ask);
        }
        for page in list {
            if !self.small.contains_key(&page) {
                let (wide, high) = self.view.size(page);
                let by = (SMALL.0 / wide).min(SMALL.1 / high);
                let size = |side: f32| ((side * by).round().max(1.) * scale).round() as u32;
                let part = Part::whole(page as u32, (size(wide), size(high)));
                return Some(Ask::Small(part));
            }
        }
        // People mostly go on.
        let beside = [seen.end().checked_add(1), seen.start().checked_sub(1)];
        let beside = beside.into_iter().flatten();
        let mut beside = beside.filter(|page| *page < self.view.pages());
        if let Some(ask) = beside.find_map(lacks_base) {
            return Some(ask);
        }
        if let Some(page) = self.copying.as_ref().and_then(Copying::missing) {
            return Some(Ask::Letters(page));
        }
        let next = self.find.next_page(self.view.pages(), at);
        next.map(Ask::Letters)
    }

    fn row(&mut self, number: usize, scale: f32) -> ui::PaperPage {
        let place = self.view.place(number);
        let marks = self.marks_on(number, place, scale);
        let to = |on_screen: f32| on_screen / scale;
        let mut row = ui::PaperPage {
            shown: true,
            number: number as i32 + 1,
            x: to(place.x),
            y: to(place.y),
            width: to(place.width),
            height: to(place.height),
            marks,
            ..Default::default()
        };
        let Some(page) = self.pages.get(&number) else {
            return row;
        };
        row.failed = page.failed;
        if let Some(base) = &page.base {
            (row.has_picture, row.picture) = (true, base.image.clone());
        }
        if let Some((part, drawn)) = &page.part
            && part.whole == (place.width as u32, place.height as u32)
        {
            (row.has_part, row.part) = (true, drawn.image.clone());
            row.part_x = to(part.x as f32);
            row.part_y = to(part.y as f32);
            row.part_width = to(part.width as f32);
            row.part_height = to(part.height as f32);
        }
        row
    }

    fn marks_on(&mut self, number: usize, place: Rect, scale: f32) -> ModelRc<ui::PaperMark> {
        let chosen = self.chosen_on(number);
        let zoom = self.view.zoom();
        let whole = (place.width as u32, place.height as u32);
        let (Some(words), Some(page)) = (self.words.get(&number), self.pages.get_mut(&number))
        else {
            return ModelRc::default();
        };
        let Some(base) = &page.base else {
            return ModelRc::default();
        };
        let part = page.part.as_ref().filter(|(part, _)| part.whole == whole);
        let of = (
            self.marks,
            base.pixels.width(),
            whole.0,
            part.map(|(part, _)| *part),
        );
        if let Some((made_of, marks)) = &page.marks
            && *made_of == of
        {
            return marks.clone();
        }
        let mut marks = Vec::new();
        let mut mark = |area: porcelain_pdf::Rect, pen: Pen| {
            // A little wider than the letters, except where words are chosen up to a letter.
            let more = if pen == Pen::Chosen { 0. } else { scale };
            let (x, y) = (area.x * zoom - more, area.y * zoom);
            let (right, bottom) = (area.right() * zoom + more, area.bottom() * zoom);
            // From the sharp part if it's all in there.
            let inside = part.filter(|(part, _)| {
                x >= part.x as f32
                    && y >= part.y as f32
                    && right <= (part.x + part.width) as f32
                    && bottom <= (part.y + part.height) as f32
            });
            let (from, left, top, by) = match inside {
                Some((part, drawn)) => (&drawn.pixels, part.x as f32, part.y as f32, 1.),
                None => {
                    let by = base.pixels.width() as f32 / place.width;
                    (&base.pixels, 0., 0., by)
                }
            };
            let at = |v: f32, start: f32| ((v - start) * by).round().max(0.) as u32;
            let (x, y) = (at(x, left), at(y, top));
            let size = [
                x,
                y,
                at(right, left).saturating_sub(x),
                at(bottom, top).saturating_sub(y),
            ];
            let Some(mut pixels) = ink::marked(from, size, pen) else {
                return;
            };
            let all = (pixels.width(), pixels.height());
            if pen != Pen::Chosen {
                ink::round(&mut pixels, (0, 0), all, space::TIGHT as f32 * scale * by);
            }
            let to = |v: u32, start: f32| (v as f32 / by + start) / scale;
            marks.push(ui::PaperMark {
                x: to(x, left),
                y: to(y, top),
                width: to(all.0, 0.),
                height: to(all.1, 0.),
                picture: Image::from_rgba8_premultiplied(pixels),
            });
        };
        for (range, shown) in self.find.on(number) {
            let pen = if shown { Pen::Shown } else { Pen::Found };
            words
                .areas(range)
                .into_iter()
                .for_each(|area| mark(area, pen));
        }
        if let Some(range) = chosen {
            words
                .areas(range)
                .into_iter()
                .for_each(|area| mark(area, Pen::Chosen));
        }
        let marks = ModelRc::new(VecModel::from(marks));
        page.marks = Some((of, marks.clone()));
        marks
    }

    // ---- What is chosen

    fn sorted(&self) -> Option<(Place, Place)> {
        let (from, to) = self.chosen?;
        Some((from.min(to), from.max(to)))
    }

    fn chosen_on(&self, page: usize) -> Option<Range<usize>> {
        let (from, to) = self.sorted()?;
        if !(from.0..=to.0).contains(&page) {
            return None;
        }
        let start = if page == from.0 { from.1 } else { 0 };
        let end = if page == to.0 { to.1 } else { usize::MAX };
        Some(start..end)
    }

    /// If all of it is on one page, which was read.
    fn chosen_here(&self) -> Option<String> {
        let (from, to) = self.sorted()?;
        let words = self.words.get(&from.0).filter(|_| from.0 == to.0)?;
        let text = words.text(from.1..to.1.min(words.len()));
        (!text.is_empty()).then_some(text)
    }

    fn is_over_words(&self, at: (f32, f32)) -> bool {
        let Some((page, x, y)) = self.view.on_page(at) else {
            return false;
        };
        let words = self.words.get(&page);
        words.is_some_and(|words| words.is_near(x, y, REACH))
    }

    /// The letter, the word or the line here.
    fn words_at(&self, at: (f32, f32), grain: usize) -> Option<(Place, Place)> {
        let (page, x, y) = self.view.on_page(at)?;
        let words = self.words.get(&page)?;
        let range = match grain {
            2 => words.word(x, y),
            3 => words.line(x, y),
            _ => {
                let between = words.between(x, y);
                between..between
            }
        };
        Some(((page, range.start), (page, range.end)))
    }
}
