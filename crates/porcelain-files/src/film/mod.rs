//! The Viewer for videos. What is read and decoded comes from another program, in a locked room; see
//! `porcelain_video`. What that one decodes with isn't a part of Porcelain: see `fetch`.

use std::cell::RefCell;
use std::fs;
use std::io::Read as _;
use std::os::fd::AsFd as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Context as _;
use porcelain_kit::glass::{self, Over};
use porcelain_theme::menu_glass;
use porcelain_ui::config;
use porcelain_video::{Facts, Fault};
use rustix::event::{PollFd, PollFlags, poll};
use slint::platform::Key;
use slint::{
    ComponentHandle as _, Image, LogicalSize, ModelRc, RenderingState, SharedString, Timer,
    TimerMode, VecModel, Weak,
};

use crate::openers::{self, Openers};
use crate::properties::Of;
use crate::sticks::{self, Keeper};
use crate::ui;
use canvas::Canvas;
use fetch::{Flathub, Shop, Step};
use getter::{Asks, Getter};
use player::{Frame, Player};

mod awake;
mod canvas;
pub mod fetch;
pub mod get;
pub mod getter;
mod player;
mod sound;

const APP_ID: &str = "porcelain-viewer";
const ENTRY: &str = "porcelain-viewer.desktop";
/// The window without its title bar is at most this large at first, and a small video isn't made
/// much larger.
const ROOM: (f64, f64) = (1000., 636.); // not a design value
const LEAST: f64 = 480.; // not a design value
/// For so long the window waits for the video, so that it opens in its shape.
const SHAPE: Duration = Duration::from_millis(700); // not a design value
/// What takes longer shows that it is being read.
const SLOW: Duration = Duration::from_millis(300); // not a design value
/// The glass over a moving picture is made anew this often. It is blurred, so nobody sees it.
const GLASS: Duration = Duration::from_millis(66); // not a design value
/// The arrow keys, in seconds.
const JUMP: f64 = 5.; // not a design value

/// By their names. "ts" is also used for something else, so that one is looked at.
const ENDINGS: [&str; 24] = [
    "mp4", "m4v", "mov", "qt", "mkv", "webm", "avi", "divx", "wmv", "asf", "flv", "f4v", "mpg",
    "mpeg", "mpe", "m2v", "vob", "3gp", "3g2", "ogv", "ogm", "mxf", "m2ts", "mts",
];

pub fn is_film(path: &Path) -> bool {
    let ending = path.extension().unwrap_or_default().to_string_lossy();
    let ending = ending.to_ascii_lowercase();
    if ending == "ts" {
        let mut start = [0; 189];
        let read = fs::File::open(path).and_then(|mut file| file.read_exact(&mut start));
        return read.is_ok() && start[0] == 0x47 && start[188] == 0x47;
    }
    ENDINGS.contains(&&*ending)
}

/// Whether the Viewer is what opens it.
pub fn opens(openers: &Openers) -> bool {
    let sure = openers.has_default || openers.apps.len() == 1;
    sure && openers.apps.first().is_some_and(|app| app.id == ENTRY)
}

enum Told {
    Player(u64, Result<Box<Player>, Fault>),
    Openers(Openers),
    Getter(u64, Step),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    OpenWith(usize),
    ShowInFiles,
    Properties,
}

#[derive(Default)]
struct State {
    /// Counts how often it was opened.
    run: u64,
    player: Option<Box<Player>>,
    facts: Option<Facts>,
    fault: Option<Fault>,
    /// The picture that is shown, which stays in memory for the glass and for another size.
    frame: Option<Frame>,
    /// It has to be drawn, because it is a new one or has another size.
    due: bool,
    glass: Option<Instant>,
    /// Its first picture was on the screen. It plays from then on, not before anybody sees it.
    seen: bool,
    /// It played before somebody took the line's thumb.
    held: Option<bool>,
    quiet: bool,
    whole: bool,
    menu: (i32, Vec<Vec<Act>>),
    openers: Option<Openers>,
    /// While this is there, the screen stays on.
    awake: Option<awake::Awake>,
}

/// How pictures come on the screen.
enum Way {
    /// It isn't known yet.
    Unknown,
    Chip(Box<Canvas>),
    Hand,
}

pub struct App {
    window: Weak<ui::FilmWindow>,
    me: std::rc::Weak<App>,
    path: PathBuf,
    state: RefCell<State>,
    way: RefCell<Way>,
    keeper: Arc<dyn Keeper>,
    getter: Rc<Getter<Asking>>,
    tell: Sender<Told>,
    told: Receiver<Told>,
    slow: Timer,
    /// Tells other threads which window to wake.
    ready: Arc<OnceLock<Weak<ui::FilmWindow>>>,
}

/// An open window.
pub struct Film {
    pub window: ui::FilmWindow,
    pub app: Rc<App>,
}

#[derive(Clone)]
struct Asking {
    window: Weak<ui::FilmWindow>,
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
    fn tell(&self, run: u64, step: Step) {
        let _ = self.tell.send(Told::Getter(run, step));
        let _ = self
            .window
            .upgrade_in_event_loop(|window| window.invoke_news());
    }
}

pub fn run(path: PathBuf) -> anyhow::Result<()> {
    let film = open(path, Arc::new(Flathub), Arc::new(sticks::System))?;
    slint::set_xdg_app_id(APP_ID)?;
    follow_settings(&film.window)?;
    let end = film.window.run().context("the window stopped");
    film.app.end();
    end
}

/// The window, not shown yet.
pub fn open(path: PathBuf, shop: Arc<dyn Shop>, keeper: Arc<dyn Keeper>) -> anyhow::Result<Film> {
    let (tell, told) = channel();
    let ready = Arc::default();
    // Before the window, which takes a moment, too.
    let has_it = shop.has_it();
    if has_it {
        begin(&shop, &path, 0, &tell, &ready);
    }
    let window = ui::FilmWindow::new().context("can't open a window")?;
    let _ = ready.set(window.as_weak());
    connect_kit(&window);
    show_settings(&window);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    window.set_name((*name).into());
    let asking = Asking {
        window: window.as_weak(),
        tell: tell.clone(),
    };
    let app = Rc::new_cyclic(|me| App {
        window: window.as_weak(),
        me: me.clone(),
        path,
        state: RefCell::default(),
        way: RefCell::new(Way::Unknown),
        keeper,
        getter: Getter::new(shop, asking),
        tell,
        told,
        slow: Timer::default(),
        ready,
    });
    connect(&window, &app);
    window
        .window()
        .set_size(LogicalSize::new(ROOM.0 as f32, 563.)); // not a design value
    if has_it {
        if let Ok(told) = app.told.recv_timeout(SHAPE) {
            app.take(told);
        }
        app.wait();
    } else if app.path.exists() {
        app.get();
    } else {
        app.state.borrow_mut().fault = Some(Fault::Broken);
        app.wait();
    }
    window.invoke_take_focus();
    Ok(Film { window, app })
}

type Ready = Arc<OnceLock<Weak<ui::FilmWindow>>>;

/// Opens the video on a thread of its own.
fn begin(shop: &Arc<dyn Shop>, path: &Path, run: u64, tell: &Sender<Told>, ready: &Ready) {
    let (start, path, tell, ready) = (shop.start(), path.to_owned(), tell.clone(), ready.clone());
    thread::spawn(move || {
        // Rung again only once somebody looked, so that a slow computer isn't buried in it.
        let rung = Arc::new(AtomicBool::new(false));
        let wake = move || {
            // Without a window yet, it finds this by itself.
            if let Some(window) = ready.get()
                && !rung.swap(true, Ordering::AcqRel)
            {
                let rung = rung.clone();
                let _ = window.upgrade_in_event_loop(move |window| {
                    rung.store(false, Ordering::Release);
                    window.invoke_news();
                });
            }
        };
        Player::run(&*start, &path, wake.clone(), |player| {
            let _ = tell.send(Told::Player(run, player.map(Box::new)));
            wake();
        });
    });
}

fn connect_kit(window: &ui::FilmWindow) {
    use ui::{Art, Theme};
    porcelain_kit::connect!(window);
}

fn show_settings(window: &ui::FilmWindow) {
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
fn follow_settings(window: &ui::FilmWindow) -> anyhow::Result<()> {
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

fn connect(window: &ui::FilmWindow, app: &Rc<App>) {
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
        "play" => app.play(None),
        "quiet" => app.quiet(),
        _ => app.full_screen(None),
    });
    on!(on_went, |app, at| app.go(at.into()));
    on!(on_holds, |app, on| app.holds(on));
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
    on!(on_getter_go, |app| app.getter.go());
    on!(on_getter_cancelled, |app| {
        app.getter.cancel();
        // There is nothing to see without it.
        let _ = app.window().hide();
    });
    on!(on_news, |app| app.news());
    on!(on_settings_changed, |app| {
        show_settings(&app.window());
        app.state.borrow_mut().glass = None;
        app.draw_glass();
    });
    // Before each time the window is drawn, the picture is. Without a graphics chip nobody asks.
    let weak = Rc::downgrade(app);
    let noticed = window.window().set_rendering_notifier(move |state, api| {
        let Some(app) = weak.upgrade() else { return };
        match state {
            RenderingState::RenderingSetup => {
                let canvas = Canvas::new(api);
                *app.way.borrow_mut() = match canvas {
                    Ok(canvas) => Way::Chip(Box::new(canvas)),
                    Err(err) => {
                        log::warn!("the processor draws the video: {err:#}");
                        Way::Hand
                    }
                };
                app.state.borrow_mut().due = true;
            }
            RenderingState::BeforeRendering => app.draw_by_chip(),
            RenderingState::AfterRendering => app.seen(),
            _ => {}
        }
    });
    if noticed.is_err() {
        *app.way.borrow_mut() = Way::Hand;
    }
}

impl App {
    fn window(&self) -> ui::FilmWindow {
        // The app only runs from the window's callbacks.
        self.window.unwrap()
    }

    pub fn end(&self) {
        let mut state = self.state.borrow_mut();
        // The pictures go back first.
        state.frame = None;
        state.player = None;
        state.awake = None;
        self.getter.cancel();
    }

    /// The window that asks for the decoder.
    fn get(&self) {
        let me = self.me.clone();
        self.getter.ask(move || {
            if let Some(app) = me.upgrade() {
                app.begin();
            }
        });
    }

    fn begin(&self) {
        let run = {
            let mut state = self.state.borrow_mut();
            state.run += 1;
            state.fault = None;
            state.run
        };
        begin(&self.getter.shop, &self.path, run, &self.tell, &self.ready);
        self.wait();
    }

    fn news(&self) {
        while let Ok(told) = self.told.try_recv() {
            self.take(told);
        }
        self.look();
    }

    fn take(&self, told: Told) {
        match told {
            Told::Player(run, _) if run != self.state.borrow().run => {}
            Told::Player(_, Err(Fault::Unfit)) => {
                // Porcelain was updated since, and needs another one.
                self.slow.stop();
                self.get();
            }
            Told::Player(_, Err(fault)) => {
                self.state.borrow_mut().fault = Some(fault);
                self.wait();
            }
            Told::Player(_, Ok(player)) => {
                self.shape(&player.facts);
                {
                    let mut state = self.state.borrow_mut();
                    state.seen = false;
                    player.quiet(state.quiet);
                    state.facts = Some(player.facts);
                    state.player = Some(player);
                }
                self.wait();
                self.look();
                self.look_for_openers();
            }
            Told::Openers(openers) => self.state.borrow_mut().openers = Some(openers),
            Told::Getter(run, step) => self.getter.told(run, step),
        }
    }

    /// The window becomes as wide and high as the video wants it.
    fn shape(&self, facts: &Facts) {
        let window = self.window();
        window.set_has_sound(facts.has_sound);
        window.set_long(facts.long as f32);
        if window.window().is_visible() && window.get_getter_text().is_empty() {
            return;
        }
        let (wide, high) = facts.shown();
        let fits = (ROOM.0 / wide).min(ROOM.1 / high);
        // A small one is only made as large as it has to be.
        let by = fits.min(1f64.max(LEAST / wide.max(high)));
        let size = ((wide * by).max(LEAST), (high * by).max(LEAST / 2.));
        let size = LogicalSize::new(size.0.round() as f32, size.1.round() as f32);
        window.window().set_size(size);
    }

    /// Says what there is instead of a picture.
    fn wait(&self) {
        let window = self.window();
        let (open, fault) = {
            let state = self.state.borrow();
            (state.player.is_some(), state.fault)
        };
        self.slow.stop();
        window.set_opening(false);
        let title = match fault {
            None => "",
            Some(_) if !self.path.exists() => "It isn't there anymore",
            Some(Fault::NoRoom) => "Videos can't be opened right now",
            Some(Fault::TooLarge) => "This video is too large",
            Some(_) => "This video can't be read",
        };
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

    /// Takes the picture that is due, and shows how far it is.
    fn look(&self) {
        let window = self.window();
        let mut first = false;
        let mut guard = self.state.borrow_mut();
        let state = &mut *guard;
        let Some(player) = &state.player else { return };
        let now = player.now();
        if let Some(frame) = player.picture() {
            // The one before it goes back to the decoder.
            state.frame = Some(frame);
            state.due = true;
        }
        // The button doesn't change just because the first picture isn't there yet.
        let plays = state.held.unwrap_or(now.playing) || (!state.seen && now.fault.is_none());
        window.set_playing(plays);
        if window.get_pill_shown() && !window.get_held() && player.going().is_none() {
            window.set_at(now.at as f32);
        }
        if plays != state.awake.is_some() {
            state.awake = plays.then(awake::Awake::new);
        }
        let (fault, has) = (now.fault, state.frame.is_some());
        let due = state.due;
        let was = state.fault;
        // What was already seen stays. A file that is cut off just ends there.
        state.fault = fault.filter(|_| !has);
        let changed = state.fault != was;
        if due && has && !window.get_has_picture() {
            window.set_has_picture(true);
        }
        if changed {
            let me = self.me.clone();
            Timer::single_shot(Duration::ZERO, move || {
                if let Some(app) = me.upgrade() {
                    app.wait();
                }
            });
        }
        if due {
            self.place(&window, state);
            if matches!(&*self.way.borrow(), Way::Hand) {
                self.draw_by_hand(&window, state);
            } else {
                window.window().request_redraw();
            }
            self.glass(&window, state, false);
        }
        if matches!(&*self.way.borrow(), Way::Hand) {
            first = !state.seen && has;
        }
        drop(guard);
        if first {
            // Nobody says when it was drawn.
            self.seen();
        }
    }

    /// The window was drawn.
    fn seen(&self) {
        let Ok(mut state) = self.state.try_borrow_mut() else {
            return;
        };
        if state.seen || state.due || state.frame.is_none() {
            return;
        }
        state.seen = true;
        let me = self.me.clone();
        Timer::single_shot(Duration::ZERO, move || {
            if let Some(app) = me.upgrade() {
                app.play(Some(true));
            }
        });
    }

    /// Where the picture is: as large as fits, in the middle, on whole pixels.
    fn place(&self, window: &ui::FilmWindow, state: &State) -> (u32, u32) {
        let Some(facts) = &state.facts else {
            return (1, 1);
        };
        let scale = f64::from(window.window().scale_factor());
        let size = window.window().size();
        let (wide, high) = facts.shown();
        let (all_wide, all_high) = (f64::from(size.width), f64::from(size.height));
        let by = (all_wide / wide).min(all_high / high);
        // A pixel more or less isn't worth a line at the edge.
        let near = |v: f64, all: f64| if all - v < 2. { all } else { v.round().max(1.) };
        let (w, h) = (near(wide * by, all_wide), near(high * by, all_high));
        let (x, y) = (((all_wide - w) / 2.).floor(), ((all_high - h) / 2.).floor());
        window.set_picture_x((x / scale) as f32);
        window.set_picture_y((y / scale) as f32);
        window.set_picture_width((w / scale) as f32);
        window.set_picture_height((h / scale) as f32);
        (w as u32, h as u32)
    }

    fn draw_by_hand(&self, window: &ui::FilmWindow, state: &mut State) {
        let (Some(facts), Some(frame)) = (&state.facts, &state.frame) else {
            return;
        };
        let size = self.place(window, state);
        let pixels = canvas::by_hand(facts, frame, [0., 0., 1., 1.], size);
        window.set_picture(Image::from_rgba8(pixels));
        state.due = false;
    }

    /// Slint is about to draw, and its graphics context can be used.
    fn draw_by_chip(&self) {
        let Ok(mut state) = self.state.try_borrow_mut() else {
            return;
        };
        let mut way = self.way.borrow_mut();
        let (Way::Chip(canvas), true) = (&mut *way, state.due) else {
            return;
        };
        let window = self.window();
        let size = self.place(&window, &state);
        let (Some(facts), Some(frame)) = (&state.facts, &state.frame) else {
            return;
        };
        match canvas.draw(facts, frame, size) {
            Ok(image) => window.set_picture(image),
            Err(err) => {
                log::warn!("the processor draws the video: {err:#}");
                *way = Way::Hand;
                let me = self.me.clone();
                Timer::single_shot(Duration::ZERO, move || {
                    if let Some(app) = me.upgrade() {
                        app.resized();
                    }
                });
            }
        }
        state.due = false;
    }

    fn resized(&self) {
        let window = self.window();
        let Ok(mut state) = self.state.try_borrow_mut() else {
            return;
        };
        state.due = state.frame.is_some();
        if !state.due {
            return;
        }
        self.place(&window, &state);
        if matches!(&*self.way.borrow(), Way::Hand) {
            self.draw_by_hand(&window, &mut state);
        } else {
            window.window().request_redraw();
        }
        self.glass(&window, &mut state, true);
        if let Some(player) = &state.player
            && !window.get_held()
        {
            window.set_at(player.now().at as f32);
        }
    }

    fn draw_glass(&self) {
        let window = self.window();
        self.glass(&window, &mut self.state.borrow_mut(), true);
    }

    /// Glass over what is behind the buttons now, if they are seen.
    fn glass(&self, window: &ui::FilmWindow, state: &mut State, now: bool) {
        let recent = state.glass.is_some_and(|at| at.elapsed() < GLASS);
        if !window.get_pill_shown() || (recent && !now) {
            return;
        }
        let (Some(facts), Some(frame)) = (&state.facts, &state.frame) else {
            return;
        };
        let theme = window.global::<ui::Theme>();
        let scale = window.window().scale_factor();
        let pill = [
            window.get_pill_x(),
            window.get_pill_y(),
            window.get_pill_width(),
            window.get_pill_height(),
        ];
        let [x, y, width, height] = pill.map(|v| (v * scale).round());
        if width < 1. || height < 1. {
            return;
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
        let place = [
            window.get_picture_x(),
            window.get_picture_y(),
            window.get_picture_width(),
            window.get_picture_height(),
        ];
        let [px, py, pw, ph] = place.map(|v| (v * scale).max(1e-3));
        let part = [
            (left - px) / pw,
            (top - py) / ph,
            wide * by / pw,
            high * by / ph,
        ];
        let behind = canvas::by_hand(facts, frame, part, (wide as u32, high as u32));
        let look = glass::over_picture(
            &behind,
            Over {
                picture: [left, top, wide * by, high * by],
                glass: [x, y, width, height],
                around,
                dark: theme.get_dark(),
                scale,
            },
        );
        window.set_look(look);
        state.glass = Some(Instant::now());
    }

    // ---- Playing

    /// On or off, or the other one of the two.
    fn play(&self, on: Option<bool>) {
        if let Some(player) = &self.state.borrow().player {
            player.play(on.unwrap_or(!player.now().playing));
        }
        self.look();
    }

    fn quiet(&self) {
        let mut state = self.state.borrow_mut();
        state.quiet = !state.quiet;
        if let Some(player) = &state.player {
            player.quiet(state.quiet);
        }
        self.window().set_quiet(state.quiet);
    }

    fn go(&self, at: f64) {
        if let Some(player) = &self.state.borrow().player {
            player.go(at);
        }
        self.window().set_at(at as f32);
        self.look();
    }

    fn jump(&self, by: f64) {
        let at = {
            let state = self.state.borrow();
            let Some(player) = &state.player else { return };
            let at = player.going().unwrap_or_else(|| player.now().at) + by;
            match player.facts.long {
                long if long > 0. => at.clamp(0., long),
                _ => at.max(0.),
            }
        };
        self.window().invoke_show_pill();
        self.go(at);
    }

    /// While the line's thumb is held, the picture stands still under it.
    fn holds(&self, on: bool) {
        {
            let mut state = self.state.borrow_mut();
            let Some(player) = &state.player else { return };
            if on {
                state.held = Some(player.now().playing);
                if let Some(player) = &state.player {
                    player.play(false);
                }
            } else if state.held.take() == Some(true)
                && let Some(player) = &state.player
            {
                player.play(true);
            }
        }
        self.look();
    }

    fn full_screen(&self, on: Option<bool>) {
        let on = {
            let mut state = self.state.borrow_mut();
            state.whole = on.unwrap_or(!state.whole);
            state.whole
        };
        let window = self.window();
        window.set_whole(on);
        window.window().set_fullscreen(on);
        self.resized();
    }

    fn key(&self, text: &str, control: bool, _shift: bool, alt: bool) -> bool {
        let is = |key: Key| text == SharedString::from(key).as_str();
        if alt {
            if is(Key::Return) {
                self.act(Act::Properties);
            }
            return is(Key::Return);
        }
        if control {
            let closes = matches!(text, "w" | "q");
            if closes {
                let _ = self.window().hide();
            }
            return closes;
        }
        match text {
            " " | "k" | "K" => {
                self.play(None);
                self.window().invoke_show_pill();
            }
            "m" | "M" => {
                self.quiet();
                self.window().invoke_show_pill();
            }
            "f" | "F" => self.full_screen(None),
            _ if is(Key::F11) => self.full_screen(None),
            _ if is(Key::LeftArrow) => self.jump(-JUMP),
            _ if is(Key::RightArrow) => self.jump(JUMP),
            _ if is(Key::Home) => self.jump(f64::NEG_INFINITY),
            _ if is(Key::Escape) => {
                if self.state.borrow().whole {
                    self.full_screen(Some(false));
                } else {
                    let _ = self.window().hide();
                }
            }
            _ => return false,
        }
        true
    }

    // ---- The menu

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
            self.take(told);
        }
        let item = |icon: &str, text: &str, key: &str| ui::MenuItem {
            icon: icon.into(),
            text: text.into(),
            key: key.into(),
            ..Default::default()
        };
        let window = self.window();
        let mut state = self.state.borrow_mut();
        if state.player.is_none() {
            return;
        }
        let mut all = Vec::new();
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
        let ticket = window.invoke_show_menu(items, x, y);
        self.state.borrow_mut().menu.0 = ticket;
    }

    fn act(&self, act: Act) {
        match act {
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
