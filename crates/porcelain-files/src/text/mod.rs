//! The Text Editor: a window with nothing but the text, one for each file. With tabs turned on in
//! Settings, a window has several.
//!
//! What isn't saved is kept a moment after the last key, and is there again after a crash or a
//! restart.

mod doc;
mod keys;
mod others;
pub mod view;

use std::cell::{Cell, OnceCell, RefCell};
use std::os::fd::{AsFd as _, OwnedFd};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Context as _;
use porcelain_portal as pick;
use porcelain_text::file::{self, Encoding, Ending, Opened, Stamp, Trouble};
use porcelain_text::find::{self, Wanted};
use porcelain_text::{Chosen, How, Rope, kept};
use porcelain_theme::font;
use porcelain_ui::config::{self, After};
use rustix::event::{PollFd, PollFlags, poll};
use rustix::fs::inotify::{self, CreateFlags, WatchFlags};
use serde::{Deserialize, Serialize};
use slint::platform::Clipboard;
use slint::private_unstable_api::re_exports::WindowInner;
use slint::{CloseRequestResponse, ComponentHandle, Model, ModelRc, SharedString, Timer, VecModel};

use self::doc::Doc;
use self::others::Wish;
use self::view::{Grain, Mark, View};
use crate::pick::parent;
use crate::{places, ui};

/// The app id, which the dock and niri's rules know the window by.
const APP_ID: &str = "porcelain-text-editor";
/// What takes longer goes on while the window already shows something.
const SOON: Duration = Duration::from_millis(120); // not a design value
/// Matches usually come before the next picture is drawn.
const AT_ONCE: Duration = Duration::from_millis(12); // not a design value
/// The next click belongs to the last one.
const DOUBLE: Duration = Duration::from_millis(400); // not a design value
/// The words are counted after so long without a change.
const COUNTS: Duration = Duration::from_millis(300); // not a design value
/// The smallest and the largest letters.
const SIZES: (f32, f32) = (9., 48.); // not a design value
/// Longer texts aren't there for the middle mouse button.
const SHARED: usize = 1 << 20;

/// How the user likes it, for the next window.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Likes {
    wrap: bool,
    numbers: bool,
    size: f32,
}

impl Default for Likes {
    fn default() -> Self {
        Self {
            wrap: true,
            numbers: false,
            size: font::INTERFACE as f32,
        }
    }
}

impl Likes {
    fn path() -> PathBuf {
        let state = std::env::var_os("XDG_STATE_HOME").map(PathBuf::from);
        let state = state.filter(|path| path.is_absolute());
        state
            .unwrap_or_else(|| places::home().join(".local/state"))
            .join("porcelain/text-editor.json")
    }

    fn load() -> Self {
        let text = std::fs::read_to_string(Self::path()).unwrap_or_default();
        let likes: Self = serde_json::from_str(&text).unwrap_or_default();
        Self {
            size: likes.size.clamp(SIZES.0, SIZES.1),
            ..likes
        }
    }

    fn save(self) {
        let path = Self::path();
        let write = || -> anyhow::Result<()> {
            std::fs::create_dir_all(path.parent().context("a folder")?)?;
            let new = path.with_extension("new");
            std::fs::write(&new, serde_json::to_vec(&self)?)?;
            Ok(std::fs::rename(new, &path)?)
        };
        if let Err(err) = write() {
            log::warn!("can't remember how the text looks: {err:#}");
        }
    }
}

/// What the window opens with.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Start {
    pub files: Vec<PathBuf>,
    /// Only for what was left behind unsaved.
    pub left: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    New,
    NewWindow,
    Open,
    Save,
    SaveAs,
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    All,
    Wrap,
    Numbers,
    Mono,
    Encoding(Encoding),
    Ending(Ending),
}

/// What happens when a file is saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Then {
    Stay,
    CloseTab,
    CloseWindow,
}

enum Told {
    Opened(u64, PathBuf, Result<Opened, Trouble>),
    Saved(u64, u64, PathBuf, Result<Stamp, Trouble>, Then),
    Kept(u64, u64, Option<Duration>),
    Found(u64, Vec<usize>),
    Words(u64, usize),
    ToOpen(anyhow::Result<Vec<PathBuf>>),
    ToSave(u64, anyhow::Result<Option<PathBuf>>, Then),
    /// No other window has this file.
    Mine(PathBuf),
    Asked(Wish, PathBuf, Sender<bool>),
}

type Answered = Box<dyn FnOnce(&Rc<App>, i32)>;

struct Ask {
    title: String,
    text: String,
    words: &'static [&'static str],
    then: Answered,
}

#[derive(Default)]
struct Finding {
    open: bool,
    exact: bool,
    wanted: Option<Wanted>,
    found: Vec<usize>,
    /// The text changed since they were found.
    old: bool,
    /// From here on the first one is shown.
    from: usize,
    jump: bool,
    run: u64,
    stop: Arc<AtomicBool>,
}

struct State {
    docs: Vec<Doc>,
    at: usize,
    ids: u64,
    tabs: bool,
    /// How long after a change a file is saved by itself.
    save_after: After,
    likes: Likes,
    menu: (i32, Vec<Vec<Option<Act>>>),
    asking: Option<(i32, Answered)>,
    later: Vec<Ask>,
    find: Finding,
    /// The last press of the mouse, and how many it was in a row.
    press: Option<(Instant, f32, f32, usize)>,
    /// Files whose tabs were closed.
    closed: Vec<PathBuf>,
    /// Counts the words, and is stopped when they change.
    counting: Arc<AtomicBool>,
    words: Option<usize>,
    /// The window opened for a file. If that can't be shown, it has no reason to stay.
    only_for: Option<u64>,
}

/// The rows of what is on the screen, which only change where they have to.
struct Models {
    rows: Rc<VecModel<ui::TextRow>>,
    marks: Rc<VecModel<ui::TextMark>>,
    over: Rc<VecModel<ui::TextRow>>,
    emoji: Rc<VecModel<ui::TextEmoji>>,
    numbers: Rc<VecModel<ui::TextNumber>>,
    tabs: Rc<VecModel<SharedString>>,
}

pub struct App {
    window: slint::Weak<ui::TextWindow>,
    me: std::rc::Weak<App>,
    state: RefCell<State>,
    models: Models,
    tell: Sender<Told>,
    told: Receiver<Told>,
    /// What is being written right now.
    saves: RefCell<Vec<thread::JoinHandle<()>>>,
    keeps: Timer,
    autosaves: Timer,
    counts: Timer,
    /// Says when something in the files' folders changes.
    folders: Option<Arc<OwnedFd>>,
    /// The window for files is open. One is enough.
    asks: Cell<bool>,
    /// What that one knows this window by.
    named: OnceCell<Option<parent::Named>>,
}

/// An open window.
pub struct TextApp {
    pub window: ui::TextWindow,
    pub app: Rc<App>,
}

pub fn run(start: Start) -> anyhow::Result<()> {
    let likes = config::load().unwrap_or_default().text_editor;
    let tabs = likes.tabs;
    let mut files: Vec<_> = start.files.iter().map(|path| whole(path)).collect();
    let wanted = !files.is_empty();
    files.retain(|path| !others::ask(Wish::Show, path));
    if tabs {
        files.retain(|path| !others::ask(Wish::Take, path));
    }
    if wanted && files.is_empty() {
        return Ok(());
    }
    if !tabs && files.len() > 1 {
        files.drain(1..).for_each(|path| new_window([path]));
    }
    let start = Start { files, ..start };
    let Some(text) = open(start, tabs)? else {
        return Ok(());
    };
    slint::set_xdg_app_id(APP_ID)?;
    follow_settings(&text.window)?;
    text.app.save_after(likes.save_after);
    text.app.follow_folders()?;
    let _mine = text.app.listen();
    let end = text.window.run().context("the window stopped");
    text.app.end();
    end
}

/// From the root, so that it means the same everywhere.
fn whole(path: &Path) -> PathBuf {
    let whole = std::fs::canonicalize(path).or_else(|_| std::path::absolute(path));
    whole.unwrap_or_else(|_| path.into())
}

/// Another window, as a program of its own.
fn new_window(args: impl IntoIterator<Item = impl AsRef<std::ffi::OsStr>>) {
    let me = std::env::current_exe().unwrap_or_else(|_| "porcelain-files".into());
    let mut window = std::process::Command::new(me);
    match window.arg("--text").args(args).spawn() {
        // Someone has to notice when it ends, or it stays in the list of processes.
        Ok(mut window) => drop(thread::spawn(move || window.wait())),
        Err(err) => log::warn!("can't open another window: {err}"),
    }
}

/// The window, not shown yet. None if it was only for what was left behind, and nothing was.
pub fn open(start: Start, tabs: bool) -> anyhow::Result<Option<TextApp>> {
    let mut left = kept::left();
    if start.left && left.is_empty() {
        return Ok(None);
    }
    let mut ids = 0..;
    let mut docs = Vec::new();
    let mut to_open = Vec::new();
    for path in &start.files {
        let mut doc = Doc::new(ids.next().unwrap_or_default());
        // It may have changes that were never saved.
        let known = left.iter().position(|place| {
            let note = place.read().ok();
            note.and_then(|(note, _)| note.path()).as_ref() == Some(path)
        });
        if let Some(restored) = known.and_then(|at| Doc::left(doc.id, left.remove(at))) {
            docs.push(restored);
            continue;
        }
        doc.path = Some(path.clone());
        to_open.push(doc.id);
        docs.push(doc);
    }
    while (tabs || docs.is_empty()) && !left.is_empty() {
        docs.extend(Doc::left(ids.next().unwrap_or_default(), left.remove(0)));
    }
    let more = !left.is_empty();
    // Lets go of them, so that the next window can have them.
    drop(left);
    if more {
        new_window(["--left"]);
    }
    if docs.is_empty() {
        docs.push(Doc::new(ids.next().unwrap_or_default()));
    }
    let window = ui::TextWindow::new().context("can't open a window")?;
    connect_kit(&window);
    show_settings(&window);
    let models = Models {
        rows: Rc::default(),
        marks: Rc::default(),
        over: Rc::default(),
        emoji: Rc::default(),
        numbers: Rc::default(),
        tabs: Rc::default(),
    };
    window.set_rows(models.rows.clone().into());
    window.set_marks(models.marks.clone().into());
    window.set_over(models.over.clone().into());
    window.set_emoji(models.emoji.clone().into());
    window.set_numbers(models.numbers.clone().into());
    window.set_tabs(models.tabs.clone().into());
    let (tell, told) = channel();
    let folders = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK);
    let app = Rc::new_cyclic(|me| App {
        window: window.as_weak(),
        me: me.clone(),
        state: RefCell::new(State {
            docs,
            at: 0,
            ids: ids.start,
            tabs,
            save_after: After::NEVER,
            likes: Likes::load(),
            menu: (-1, Vec::new()),
            asking: None,
            later: Vec::new(),
            find: Finding::default(),
            press: None,
            closed: Vec::new(),
            counting: Arc::default(),
            words: None,
            only_for: to_open.first().copied().filter(|_| start.files.len() == 1),
        }),
        models,
        tell,
        told,
        saves: RefCell::default(),
        keeps: Timer::default(),
        autosaves: Timer::default(),
        counts: Timer::default(),
        folders: folders.ok().map(Arc::new),
        asks: Cell::new(false),
        named: OnceCell::new(),
    });
    connect(&window, &app);
    for id in to_open {
        app.read(id, None);
    }
    app.watch();
    app.show();
    window.invoke_take_focus();
    Ok(Some(TextApp { window, app }))
}

fn connect_kit(window: &ui::TextWindow) {
    use ui::{Art, Theme};
    porcelain_kit::connect!(window);
}

fn show_settings(window: &ui::TextWindow) {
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
fn follow_settings(window: &ui::TextWindow) -> anyhow::Result<()> {
    let settings = config::Watcher::new().context("can't watch the settings folder")?;
    let weak = window.as_weak();
    follow("text-settings", settings, move |settings| {
        settings.drain();
        weak.upgrade_in_event_loop(|window| window.invoke_settings_changed())
            .is_ok()
    })
}

/// Calls `then` on a thread of its own whenever there is something to read, until it says no.
fn follow<F: std::os::fd::AsFd + Send + 'static>(
    name: &str,
    from: F,
    then: impl Fn(&F) -> bool + Send + 'static,
) -> anyhow::Result<()> {
    thread::Builder::new().name(name.into()).spawn(move || {
        loop {
            match poll(
                &mut [PollFd::from_borrowed_fd(from.as_fd(), PollFlags::IN)],
                None,
            ) {
                Ok(_) if then(&from) => {}
                Err(rustix::io::Errno::INTR) => {}
                Err(err) => return log::warn!("can't wait for changes: {err}"),
                Ok(_) => return,
            }
        }
    })?;
    Ok(())
}

fn connect(window: &ui::TextWindow, app: &Rc<App>) {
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
    on!(on_resized, |app| app.show());
    on!(on_key, |app, text, control, shift, alt| app
        .key(&text, control, shift, alt));
    on!(on_typed, |app, text| app.put(&text, How::Typed));
    on!(on_scrolled, |app, sideways, down, control| {
        if control {
            return app.resize_letters(if down > 0. { 1. } else { -1. });
        }
        app.view(|view, _| view.scroll(-sideways, -down));
    });
    on!(on_gone_to, |app, part| app
        .view(|view, rope| view.go(rope, part)));
    on!(on_pressed, |app, x, y, shift| app.pressed(x, y, shift));
    on!(on_dragged, |app, x, y| app
        .view(|view, rope| view.drag(rope, x, y)));
    on!(on_released, |app| app.share());
    on!(on_pasted_here, |app, x, y| {
        if let Some(text) = app.clipboard(Clipboard::SelectionClipboard) {
            app.view(|view, rope| view.press(rope, x, y, Grain::Letter, false));
            app.put(&text, How::Other);
        }
    });
    on!(on_asked, |app, x, y| app.text_menu(x, y));
    on!(on_focused, |app, on| {
        if on {
            app.look_outside();
        }
    });
    on!(on_act, |app, what| match &*what {
        "save" => app.act(Act::Save),
        "new-tab" => app.new_tab(),
        "find-toggle" if app.state.borrow().find.open => app.close_find(),
        "find-toggle" => app.open_find(),
        _ => app.close_find(),
    });
    on!(on_menu_asked, |app, x, y, up| app.main_menu(x, y, up));
    on!(on_menu_picked, |app, ticket, index, inside| {
        let act = {
            let state = app.state.borrow();
            let acts = state.menu.1.get(index as usize);
            let act = acts.and_then(|acts| acts.get(inside.max(0) as usize));
            act.copied().flatten().filter(|_| state.menu.0 == ticket)
        };
        if let Some(act) = act {
            app.act(act);
        }
    });
    on!(on_searched, |app, text| {
        let exact = app.state.borrow().find.exact;
        app.state.borrow_mut().find.wanted = Wanted::new(&text, exact);
        app.search(true);
    });
    on!(on_exact_changed, |app, exact| {
        app.state.borrow_mut().find.exact = exact;
        let text = app.window().get_find();
        app.state.borrow_mut().find.wanted = Wanted::new(&text, exact);
        app.search(true);
    });
    on!(on_stepped, |app, way| app.step(way > 0));
    on!(on_replaced, |app, all| app.replace(all));
    on!(on_note_acted, |app| app.note_acted());
    on!(on_went, |app, i| app.go_to_tab(i as usize));
    on!(on_closed, |app, i| {
        let id = app.state.borrow().docs.get(i as usize).map(|doc| doc.id);
        if let Some(id) = id {
            app.close_tab(id);
        }
    });
    on!(on_news, |app| app.news());
    on!(on_settings_changed, |app| {
        show_settings(&app.window());
        if let Ok(settings) = config::load() {
            app.state.borrow_mut().tabs = settings.text_editor.tabs;
            app.save_after(settings.text_editor.save_after);
            app.show();
        }
    });
    let weak = Rc::downgrade(app);
    let dialogs = window.global::<ui::Dialogs>();
    dialogs.on_answered(move |ticket, button, _| {
        if let Some(app) = weak.upgrade() {
            app.answered(ticket, button);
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

/// Sets only what is different.
fn put<T: Clone + PartialEq + 'static>(model: &VecModel<T>, new: Vec<T>) {
    while model.row_count() > new.len() {
        model.remove(model.row_count() - 1);
    }
    for (at, one) in new.into_iter().enumerate() {
        match model.row_data(at) {
            Some(old) if old == one => {}
            Some(_) => model.set_row_data(at, one),
            None => model.push(one),
        }
    }
}

impl App {
    fn window(&self) -> ui::TextWindow {
        self.window.unwrap()
    }

    /// Tells the window something from any thread.
    fn teller(&self) -> impl Fn(Told) + Send + Clone + 'static {
        let (tell, window) = (self.tell.clone(), self.window.clone());
        move |told| {
            let _ = tell.send(told);
            let _ = window.upgrade_in_event_loop(|window| window.invoke_news());
        }
    }

    /// For what is usually done before anyone could see that it wasn't.
    fn wait(self: &Rc<Self>, long: Duration) {
        if let Ok(told) = self.told.recv_timeout(long) {
            self.hear(told);
        }
    }

    fn news(self: &Rc<Self>) {
        while let Ok(told) = self.told.try_recv() {
            self.hear(told);
        }
    }

    // ---- What is on the screen

    fn show(&self) {
        let window = self.window();
        let state = &mut *self.state.borrow_mut();
        let has_tabs = state.tabs || state.docs.len() > 1;
        let (likes, at) = (state.likes, state.at);
        let titles = state.docs.iter().map(|doc| doc.title().into());
        put(&self.models.tabs, titles.collect());
        window.set_has_tabs(has_tabs);
        window.set_tab(at as i32);
        let doc = &mut state.docs[at];
        window.set_name(doc.title().into());
        let mono = doc.is_mono();
        let view = &mut doc.view;
        if (view.mono, view.size, view.wrap) != (mono, likes.size, likes.wrap) {
            (view.mono, view.size, view.wrap) = (mono, likes.size, likes.wrap);
            view.again();
        }
        let scale = window.window().scale_factor();
        view.resize(window.get_text_width(), window.get_text_height(), scale);
        let rope = doc.text.rope();
        let wanted = state.find.wanted.as_ref().filter(|_| state.find.open);
        let mut seen = view.see(rope, wanted);
        if doc.opening {
            seen = view::Seen::default();
        }
        let row = |(x, y, text)| ui::TextRow { x, y, text };
        put(&self.models.rows, seen.rows.into_iter().map(row).collect());
        put(&self.models.over, seen.over.into_iter().map(row).collect());
        let marks = seen
            .marks
            .into_iter()
            .map(|(x, y, width, mark)| ui::TextMark {
                x,
                y,
                width,
                kind: match mark {
                    Mark::Chosen => 0,
                    Mark::Found => 1,
                    Mark::Here => 2,
                },
            });
        put(&self.models.marks, marks.collect());
        let emoji = seen.emoji.into_iter().map(|(x, y, one)| ui::TextEmoji {
            x,
            y,
            width: one.wide / scale,
            height: one.high / scale,
            image: one.image,
        });
        put(&self.models.emoji, emoji.collect());
        let numbers = seen.numbers.into_iter().filter(|_| likes.numbers);
        let numbers = numbers.map(|(y, number)| ui::TextNumber {
            y,
            text: number.to_string().into(),
        });
        put(&self.models.numbers, numbers.collect());
        window.set_numbers_width(match likes.numbers {
            true => view.numbers_width(rope.len_lines()),
            false => 0.,
        });
        window.set_font(if mono { view::MONO } else { font::FAMILY }.into());
        window.set_size(likes.size);
        window.set_row_height(view.row_height());
        window.set_has_caret(seen.caret.is_some());
        if let Some((x, y)) = seen.caret {
            window.set_caret_x(x);
            window.set_caret_y(y);
        }
        let (all, shown, down) = view.bar(rope);
        window.set_all(all);
        window.set_seen(shown);
        window.set_down(down);
        window.set_opening(doc.opening);
        window.set_locked(doc.read_only);
        let line = rope.byte_to_line(view.chosen.caret);
        window.set_spoken(spoken(rope, line));
        let (note, care, action) = if doc.changed_outside {
            ("Changed by another program", true, "Load again")
        } else if doc.read_only {
            ("Read only", false, "Save a copy")
        } else {
            ("", false, "")
        };
        window.set_note(note.into());
        window.set_note_care(care);
        window.set_note_action(action.into());
        window.set_finds(state.find.open);
        if state.find.open {
            let start = view.chosen.range().start;
            let found = &state.find.found;
            let index = found.binary_search(&start).map_or(-1, |index| index as i32);
            window.set_found(found.len() as i32);
            window.set_found_at(if view.chosen.is_empty() { -1 } else { index });
        }
        if has_tabs {
            let words = state.words.map_or(String::new(), |words| match words {
                1 => "1 word".into(),
                words => format!("{} words", crate::words::thousands(words as u64)),
            });
            window.set_count(words.into());
            let column = rope.byte_slice(rope.line_to_byte(line)..view.chosen.caret);
            let column = match column.len_bytes() {
                // Counting them would take too long to do after every key.
                100_000.. => String::new(),
                _ => format!(", column {}", column.len_chars() + 1),
            };
            window.set_place(format!("Line {}{column}", line + 1).into());
        }
    }

    /// Does something with the view, and shows that.
    fn view(&self, change: impl FnOnce(&mut View, &Rope)) {
        {
            let state = &mut *self.state.borrow_mut();
            let doc = &mut state.docs[state.at];
            let before = doc.view.chosen;
            change(&mut doc.view, doc.text.rope());
            if doc.view.chosen != before {
                doc.text.pause();
            }
        }
        self.window().invoke_wake();
        self.show();
    }

    /// Changes the text that is open, if that is allowed, and all that hangs on it.
    fn edit(&self, change: impl FnOnce(&mut Doc)) {
        {
            let state = &mut *self.state.borrow_mut();
            let doc = &mut state.docs[state.at];
            if doc.read_only || doc.opening {
                return;
            }
            change(doc);
        }
        self.after_change();
    }

    fn after_change(&self) {
        self.keep_soon();
        self.autosave_soon();
        self.count_soon();
        if self.state.borrow().find.open
            && let Some(app) = self.me.upgrade()
        {
            app.search(false);
        }
        self.window().invoke_wake();
        self.show();
    }

    fn put(&self, text: &str, how: How) {
        // Text from elsewhere can have line ends of any kind.
        let text = match text.contains('\r') {
            true => text.replace("\r\n", "\n").replace('\r', "\n").into(),
            false => std::borrow::Cow::Borrowed(text),
        };
        self.edit(|doc| doc.put(&text, how));
    }

    // ---- The mouse

    fn pressed(&self, x: f32, y: f32, shift: bool) {
        let count = {
            let mut state = self.state.borrow_mut();
            let near = |a: f32, b: f32| (a - b).abs() < 5.; // not a design value
            let again = state.press.filter(|(when, old_x, old_y, _)| {
                when.elapsed() < DOUBLE && near(*old_x, x) && near(*old_y, y)
            });
            let count = again.map_or(0, |(_, _, _, count)| (count + 1) % 3);
            state.press = Some((Instant::now(), x, y, count));
            count
        };
        let grain = [Grain::Letter, Grain::Word, Grain::Line][count];
        self.view(|view, rope| view.press(rope, x, y, grain, shift));
    }

    fn text_menu(&self, x: f32, y: f32) {
        let (read_only, chosen, undo, redo) = {
            let state = &mut *self.state.borrow_mut();
            let doc = &mut state.docs[state.at];
            let rope = doc.text.rope();
            // What is chosen stays chosen when the menu is about it.
            if !doc.view.is_chosen(rope, x, y) {
                doc.view.press(rope, x, y, Grain::Letter, false);
            }
            let chosen = !doc.view.chosen.is_empty();
            let (undo, redo) = (doc.text.can_undo(), doc.text.can_redo());
            (doc.read_only, chosen, undo, redo)
        };
        self.show();
        let paste = self.clipboard(Clipboard::DefaultClipboard).is_some();
        let off = |off: bool, mut item: ui::MenuItem| {
            item.off = off;
            item
        };
        let items = vec![
            (
                Act::Cut,
                off(read_only || !chosen, item("scissors", "Cut", "Ctrl X")),
            ),
            (Act::Copy, off(!chosen, item("copy", "Copy", "Ctrl C"))),
            (
                Act::Paste,
                off(read_only || !paste, item("clipboard", "Paste", "Ctrl V")),
            ),
        ];
        let more = vec![
            (
                Act::Undo,
                off(read_only || !undo, item("", "Undo", "Ctrl Z")),
            ),
            (
                Act::Redo,
                off(read_only || !redo, item("", "Redo", "Ctrl Y")),
            ),
        ];
        let all = vec![(Act::All, item("", "Select all", "Ctrl A"))];
        let items = with_lines([items, more, all]);
        let window = self.window();
        let (x, y) = (x + window.get_text_x(), y + window.get_text_y());
        self.show_menu(items, x, y, y, false);
    }

    fn main_menu(&self, x: f32, y: f32, up: f32) {
        let (items, view, encoding, ending) = {
            let state = self.state.borrow();
            let doc = &state.docs[state.at];
            let new = match state.tabs {
                true => vec![
                    (Act::New, item("plus", "New tab", "Ctrl N")),
                    (Act::NewWindow, item("", "New window", "Ctrl Shift N")),
                ],
                false => vec![(Act::New, item("plus", "New", "Ctrl N"))],
            };
            let files = [
                (Act::Open, item("folder", "Open", "Ctrl O")),
                (Act::Save, item("save", "Save", "Ctrl S")),
                (Act::SaveAs, item("copy", "Save as", "Ctrl Shift S")),
            ];
            let tick = |on: bool, text: &str| ui::MenuItem {
                tick: on,
                ..item("", text, "")
            };
            let view = vec![
                (Act::Wrap, tick(state.likes.wrap, "Word wrap")),
                (Act::Numbers, tick(state.likes.numbers, "Line numbers")),
                (Act::Mono, tick(doc.is_mono(), "Monospace")),
            ];
            let items: Vec<_> = new.into_iter().chain(files).collect();
            (items, view, doc.encoding, doc.ending)
        };
        let mut items = with_lines([items, view]);
        items.push((Vec::new(), line()));
        let encodings = Encoding::ALL.map(|one| (Act::Encoding(one), one.name(), one == encoding));
        items.push(inside("Encoding", &encodings));
        let endings = [(Ending::Lf, "LF"), (Ending::CrLf, "CRLF")];
        let endings = endings.map(|(one, name)| (Act::Ending(one), name, one == ending));
        items.push(inside("Line endings", &endings));
        self.show_menu(items, x, y, up, true);
    }

    fn show_menu(&self, items: Vec<Entry>, x: f32, y: f32, up: f32, to_left: bool) {
        let (acts, items): (Vec<_>, Vec<_>) = items.into_iter().unzip();
        let items = ModelRc::new(VecModel::from(items));
        let ticket = self.window().invoke_show_menu(items, x, y, up, to_left);
        self.state.borrow_mut().menu = (ticket, acts);
    }

    fn act(self: &Rc<Self>, act: Act) {
        match act {
            Act::New if self.state.borrow().tabs => self.new_tab(),
            Act::New | Act::NewWindow => new_window([] as [&str; 0]),
            Act::Open => self.ask_what_to_open(),
            Act::Save => self.save(self.id(), Then::Stay),
            Act::SaveAs => self.save_as(self.id(), Then::Stay),
            Act::Undo => self.edit(|doc| doc.undo(false)),
            Act::Redo => self.edit(|doc| doc.undo(true)),
            Act::Cut => {
                self.copy();
                self.put("", How::Other);
            }
            Act::Copy => self.copy(),
            Act::Paste => {
                if let Some(text) = self.clipboard(Clipboard::DefaultClipboard) {
                    self.put(&text, How::Other);
                }
            }
            Act::All => self.view(|view, rope| {
                view.choose(Chosen {
                    from: 0,
                    caret: rope.len_bytes(),
                });
            }),
            Act::Wrap => self.likes(|likes| likes.wrap = !likes.wrap),
            Act::Numbers => self.likes(|likes| likes.numbers = !likes.numbers),
            Act::Mono => {
                {
                    let state = &mut *self.state.borrow_mut();
                    let doc = &mut state.docs[state.at];
                    doc.mono = Some(!doc.is_mono());
                }
                self.show();
            }
            Act::Encoding(encoding) => self.encode(encoding),
            Act::Ending(ending) => {
                self.edit(|doc| {
                    if doc.ending != ending {
                        doc.ending = ending;
                        doc.text.is_nowhere();
                    }
                });
            }
        }
    }

    fn likes(&self, change: impl FnOnce(&mut Likes)) {
        let likes = {
            let mut state = self.state.borrow_mut();
            let last = state.likes;
            change(&mut state.likes);
            (state.likes != last).then_some(state.likes)
        };
        if let Some(likes) = likes {
            likes.save();
            self.show();
        }
    }

    fn resize_letters(&self, by: f32) {
        self.likes(|likes| {
            likes.size = match by {
                0. => Likes::default().size,
                by => (likes.size + by).clamp(SIZES.0, SIZES.1),
            }
        });
    }

    /// Between two old encodings, the letters were read wrong and are read again. Otherwise the
    /// text stays and is saved in another way.
    fn encode(self: &Rc<Self>, encoding: Encoding) {
        let state = &mut *self.state.borrow_mut();
        let doc = &mut state.docs[state.at];
        if doc.encoding == encoding || doc.opening {
            return;
        }
        if doc.encoding.is_old() && encoding.is_old() {
            let Ok(rope) = file::read_as(doc.text.rope(), doc.encoding, encoding) else {
                return;
            };
            let saved = doc.text.is_saved();
            let old = doc.view.chosen.caret;
            doc.text = match saved {
                true => porcelain_text::Text::new(rope),
                false => porcelain_text::Text::unsaved(rope),
            };
            let rope = doc.text.rope();
            let caret = rope.char_to_byte(rope.byte_to_char(old.min(rope.len_bytes())));
            doc.view.choose(Chosen::at(caret));
            doc.view.changed(rope, porcelain_text::Changed::All);
        } else {
            doc.text.is_nowhere();
        }
        doc.encoding = encoding;
        let app = self.clone();
        // The state is still in use here.
        Timer::single_shot(Duration::ZERO, move || app.after_change());
    }

    // ---- The clipboard

    fn clipboard(&self, which: Clipboard) -> Option<String> {
        let window = self.window();
        let inner = WindowInner::from_pub(window.window());
        let text = inner.context().platform().clipboard_text(which);
        text.filter(|text| !text.is_empty())
    }

    fn chosen_text(&self) -> Option<String> {
        let state = self.state.borrow();
        let doc = &state.docs[state.at];
        let chosen = doc.view.chosen;
        (!chosen.is_empty()).then(|| doc.text.rope().byte_slice(chosen.range()).to_string())
    }

    fn copy(&self) {
        if let Some(text) = self.chosen_text() {
            self.give(&text, Clipboard::DefaultClipboard);
        }
    }

    fn give(&self, text: &str, which: Clipboard) {
        let window = self.window();
        let inner = WindowInner::from_pub(window.window());
        inner.context().platform().set_clipboard_text(text, which);
    }

    /// What is chosen can be put elsewhere with the middle mouse button.
    fn share(&self) {
        let short = {
            let state = self.state.borrow();
            state.docs[state.at].view.chosen.range().len() <= SHARED
        };
        if short && let Some(text) = self.chosen_text() {
            self.give(&text, Clipboard::SelectionClipboard);
        }
    }

    // ---- Files

    fn id(&self) -> u64 {
        let state = self.state.borrow();
        state.docs[state.at].id
    }

    /// Does something with this one, if it is still there.
    fn doc<T>(&self, id: u64, with: impl FnOnce(&mut Doc) -> T) -> Option<T> {
        let mut state = self.state.borrow_mut();
        state.docs.iter_mut().find(|doc| doc.id == id).map(with)
    }

    /// Reads its file, on another thread.
    fn read(self: &Rc<Self>, id: u64, encoding: Option<Encoding>) {
        let Some(Some(path)) = self.doc(id, |doc| {
            doc.opening = true;
            doc.path.clone()
        }) else {
            return;
        };
        let tell = self.teller();
        thread::spawn(move || {
            let opened = file::open(&path, encoding);
            tell(Told::Opened(id, path, opened));
        });
        self.wait(SOON);
    }

    fn open_all(self: &Rc<Self>, paths: Vec<PathBuf>) {
        for path in paths {
            let path = whole(&path);
            if self.go_to_file(&path) {
                continue;
            }
            // The others may be busy, or ask this one meanwhile.
            let tell = self.teller();
            thread::spawn(move || {
                if !others::ask(Wish::Show, &path) {
                    tell(Told::Mine(path));
                }
            });
        }
    }

    /// Whether it is open here. Then it is shown.
    fn go_to_file(self: &Rc<Self>, path: &Path) -> bool {
        let at = {
            let state = self.state.borrow();
            let mut docs = state.docs.iter();
            docs.position(|doc| doc.path.as_deref() == Some(path))
        };
        if let Some(at) = at {
            self.go_to_tab(at);
        }
        at.is_some()
    }

    /// Opens it here if there is room, and otherwise in another window.
    fn open_here(self: &Rc<Self>, path: PathBuf) {
        let id = {
            let state = &mut *self.state.borrow_mut();
            let empty = state.docs[state.at].is_empty();
            if !empty && !state.tabs {
                None
            } else {
                if !empty {
                    state.ids += 1;
                    state.docs.push(Doc::new(state.ids));
                    state.at = state.docs.len() - 1;
                }
                let doc = &mut state.docs[state.at];
                doc.path = Some(path.clone());
                Some(doc.id)
            }
        };
        match id {
            Some(id) => {
                self.read(id, None);
                self.watch();
                self.tab_changed();
            }
            None => new_window([path]),
        }
    }

    fn folder(&self) -> Option<PathBuf> {
        let state = self.state.borrow();
        let path = state.docs[state.at].path.as_deref();
        let folder = path.and_then(Path::parent).map(Path::to_path_buf);
        folder.or_else(|| {
            let documents = places::home().join("Documents");
            documents.is_dir().then_some(documents)
        })
    }

    fn my_name(&self) -> String {
        let named = self.named.get_or_init(|| {
            let window = self.window.upgrade()?;
            let named = parent::name(window.window());
            // It opens on its own then.
            named
                .inspect_err(|err| log::info!("no name for this window: {err:#}"))
                .ok()
        });
        named
            .as_ref()
            .map(|named| named.name.clone())
            .unwrap_or_default()
    }

    fn ask_what_to_open(&self) {
        if self.asks.replace(true) {
            return;
        }
        let (tell, folder, me) = (self.teller(), self.folder(), self.my_name());
        thread::spawn(move || tell(Told::ToOpen(pick::open(&me, folder.as_deref()))));
    }

    fn save_as(&self, id: u64, then: Then) {
        let Some(name) = self.doc(id, |doc| match &doc.path {
            Some(_) => doc.file_name(),
            None => {
                let rope = doc.text.rope();
                format!("{}.txt", suggested(rope))
            }
        }) else {
            return;
        };
        if self.asks.replace(true) {
            return;
        }
        let (tell, folder, me) = (self.teller(), self.folder(), self.my_name());
        thread::spawn(move || {
            let answer = pick::save(&me, folder.as_deref(), &name);
            tell(Told::ToSave(id, answer, then));
        });
    }

    fn save(self: &Rc<Self>, id: u64, then: Then) {
        let look = |doc: &mut Doc| (doc.path.clone(), doc.read_only, doc.stamp, doc.saving);
        let Some((path, read_only, stamp, saving)) = self.doc(id, look) else {
            return;
        };
        let Some(path) = path.filter(|_| !read_only) else {
            return self.save_as(id, then);
        };
        let now = Stamp::at(&path);
        // While it is being saved, it is us who change it.
        if now.is_some() && now != stamp && !saving {
            let name = self.doc(id, |doc| doc.name()).unwrap_or_default();
            return self.ask(Ask {
                title: format!("Save over “{name}”?"),
                text: "Another program changed it.".into(),
                words: &["Cancel", "Save"],
                then: Box::new(move |app, button| {
                    if button == 1 {
                        app.write(id, path, then);
                    }
                }),
            });
        }
        self.write(id, path, then);
    }

    fn write(self: &Rc<Self>, id: u64, path: PathBuf, then: Then) {
        let Some(Some((rope, version, encoding, ending, keep))) = self.doc(id, |doc| {
            if doc.opening {
                return None;
            }
            if doc.saving {
                doc.again = Some((path.clone(), then));
                return None;
            }
            doc.saving = true;
            // Until it worked, nobody knows what is in the file.
            doc.text.is_nowhere();
            let keep = doc.keep();
            let version = doc.text.version();
            let rope = doc.text.rope().clone();
            Some((rope, version, doc.encoding, doc.ending, keep))
        }) else {
            return;
        };
        let tell = self.teller();
        let save = thread::spawn(move || {
            let (doc, mut keep) = (keep.doc, Some(keep));
            // If the power goes while it is written over the old one, this is what is left.
            let saved = file::save(&rope, &path, encoding, ending, || {
                if let Some(keep) = keep.take() {
                    keep_now(keep, &tell);
                }
            });
            if keep.is_some() {
                tell(Told::Kept(doc, version, None));
            }
            tell(Told::Saved(id, version, path, saved, then));
        });
        let mut saves = self.saves.borrow_mut();
        saves.retain(|save| !save.is_finished());
        saves.push(save);
    }

    fn hear(self: &Rc<Self>, told: Told) {
        if matches!(told, Told::ToOpen(_) | Told::ToSave(..)) {
            self.asks.set(false);
        }
        match told {
            Told::Opened(id, path, Ok(opened)) => {
                self.doc(id, |doc| {
                    // It may have been saved elsewhere meanwhile.
                    if doc.path.as_ref() == Some(&path) {
                        doc.opened(opened);
                    }
                });
                self.state.borrow_mut().only_for = None;
                self.watch();
                self.count_soon();
                if self.state.borrow().find.open {
                    self.search(false);
                }
                self.show();
            }
            Told::Opened(id, path, Err(trouble)) => self.not_opened(id, &path, &trouble),
            Told::Saved(id, version, path, Ok(stamp), then) => {
                let again = self.doc(id, |doc| {
                    (doc.saving, doc.by_hand) = (false, false);
                    doc.text.was_saved(version);
                    doc.path = Some(whole(&path));
                    doc.stamp = Some(stamp);
                    doc.read_only = false;
                    doc.changed_outside = false;
                    if doc.text.is_saved() {
                        doc.forget();
                    }
                    doc.again.take()
                });
                self.watch();
                self.keep_soon();
                self.autosave_soon();
                self.show();
                if let Some((path, then)) = again.flatten() {
                    return self.write(id, path, then);
                }
                match then {
                    Then::Stay => {}
                    // Asks again if something was written meanwhile.
                    Then::CloseTab => self.close_tab(id),
                    Then::CloseWindow => self.close_or_ask(false),
                }
            }
            Told::Saved(id, _, path, Err(trouble), then) => {
                self.doc(id, |doc| {
                    (doc.saving, doc.by_hand, doc.again) = (false, true, None);
                });
                self.not_saved(id, path, trouble, then);
            }
            Told::Kept(id, version, took) => {
                self.doc(id, |doc| doc.was_kept(version, took));
                self.keep_soon();
            }
            Told::Found(run, found) => self.found(run, found),
            Told::Words(id, words) => {
                if self.id() == id {
                    self.state.borrow_mut().words = Some(words);
                    self.show();
                }
            }
            Told::ToOpen(Ok(paths)) => self.open_all(paths),
            Told::ToSave(_, Ok(None), _) => {}
            Told::ToSave(id, Ok(Some(path)), then) => self.write(id, path, then),
            Told::ToOpen(Err(err)) | Told::ToSave(_, Err(err), _) => {
                log::warn!("no window for files: {err:#}");
                self.tell("The file window didn't open", "");
            }
            Told::Mine(path) => {
                if !self.go_to_file(&path) {
                    self.open_here(path);
                }
            }
            Told::Asked(wish, path, answer) => {
                let done = match wish {
                    Wish::Show => self.go_to_file(&path),
                    Wish::Take => {
                        let takes = self.state.borrow().tabs;
                        if takes && !self.go_to_file(&path) {
                            self.open_here(path);
                        }
                        takes
                    }
                };
                let _ = answer.send(done);
                if done {
                    others::come_forward();
                }
            }
        }
    }

    fn not_opened(self: &Rc<Self>, id: u64, path: &Path, trouble: &Trouble) {
        // A name that isn't there yet is for a new file.
        if !path.exists() && path.parent().is_some_and(Path::is_dir) {
            self.doc(id, |doc| doc.opening = false);
            self.show();
            return;
        }
        let name = path.file_name().unwrap_or(path.as_os_str());
        let title = format!("“{}” didn't open", name.to_string_lossy());
        let known = self.doc(id, |doc| {
            doc.opening = false;
            let known = doc.stamp.is_some();
            if !known {
                doc.path = None;
            }
            known
        });
        self.show();
        let leaves = self.state.borrow_mut().only_for.take() == Some(id);
        self.ask(Ask {
            title,
            text: trouble.to_string(),
            words: &["OK"],
            then: Box::new(move |app, _| {
                if leaves {
                    let _ = app.window().hide();
                } else if known == Some(false) && app.state.borrow().docs.len() > 1 {
                    app.close_doc(id);
                }
            }),
        });
    }

    fn not_saved(self: &Rc<Self>, id: u64, path: PathBuf, trouble: Trouble, then: Then) {
        if let Trouble::NoLetter(..) = trouble {
            return self.ask(Ask {
                title: "Save as UTF-8?".into(),
                text: trouble.to_string(),
                words: &["Cancel", "Save"],
                then: Box::new(move |app, button| {
                    if button == 1 {
                        app.doc(id, |doc| doc.encoding = Encoding::Utf8);
                        app.write(id, path, then);
                    }
                }),
            });
        }
        let name = path.file_name().unwrap_or(path.as_os_str());
        let title = format!("“{}” wasn't saved", name.to_string_lossy());
        self.tell(&title, &trouble.to_string());
    }

    fn note_acted(self: &Rc<Self>) {
        let id = self.id();
        let changed = self.doc(id, |doc| doc.changed_outside);
        match changed {
            // Loading it again throws away what was written here.
            Some(true) => {
                self.doc(id, |doc| doc.changed_outside = false);
                self.read(id, None);
                self.show();
            }
            _ => self.save_as(id, Then::Stay),
        }
    }

    // ---- What other programs do

    /// Someone else may have changed the files.
    fn look_outside(self: &Rc<Self>) {
        let mut again = Vec::new();
        for doc in &mut self.state.borrow_mut().docs {
            let Some(path) = doc.path.as_deref().filter(|_| !doc.opening && !doc.saving) else {
                continue;
            };
            let now = Stamp::at(path);
            if now == doc.stamp {
                continue;
            }
            if now.is_none() {
                doc.stamp = None;
                doc.text.is_nowhere();
            } else if doc.text.is_saved() {
                again.push(doc.id);
            } else if !doc.changed_outside {
                doc.changed_outside = true;
                self.window().set_note_closed(false);
            }
        }
        again.into_iter().for_each(|id| self.read(id, None));
        self.keep_soon();
        self.show();
    }

    /// Listens for changes in the folders of all open files.
    fn watch(&self) {
        let Some(folders) = &self.folders else { return };
        let state = self.state.borrow();
        let paths = state.docs.iter().filter_map(|doc| doc.path.as_deref());
        for folder in paths.filter_map(Path::parent) {
            let flags = WatchFlags::CLOSE_WRITE
                | WatchFlags::MOVED_TO
                | WatchFlags::MOVED_FROM
                | WatchFlags::DELETE
                | WatchFlags::ONLYDIR;
            // The same folder again changes nothing.
            if let Err(err) = inotify::add_watch(folders.as_fd(), folder, flags) {
                log::warn!("can't watch a folder: {err}");
            }
        }
    }

    fn follow_folders(self: &Rc<Self>) -> anyhow::Result<()> {
        let Some(folders) = self.folders.clone() else {
            return Ok(());
        };
        let weak = self.window.clone();
        follow("text-folders", folders, move |folders| {
            // Programs change several things in a row.
            thread::sleep(Duration::from_millis(50)); // not a design value
            let mut events = [0u8; 4096];
            while rustix::io::read(folders.as_fd(), &mut events).is_ok_and(|read| read > 0) {}
            weak.upgrade_in_event_loop(|window| window.invoke_focused(true))
                .is_ok()
        })
    }

    /// Lets other windows ask this one. As long as the answer lives.
    fn listen(&self) -> Option<others::Mine> {
        let tell = self.teller();
        let mine = others::listen(move |wish, path| {
            let (answer, answered) = channel();
            tell(Told::Asked(wish, path, answer));
            answered
                .recv_timeout(Duration::from_secs(1)) // not a design value
                .unwrap_or(false)
        });
        mine.inspect_err(|err| log::warn!("other windows can't ask this one: {err}"))
            .ok()
    }

    // ---- What isn't saved

    fn keep_soon(&self) {
        let pause = {
            let state = self.state.borrow();
            let docs = state.docs.iter().filter(|doc| doc.wants_keeping());
            docs.map(|doc| doc.pause).min()
        };
        let Some(pause) = pause.filter(|_| !self.keeps.running()) else {
            return;
        };
        let (weak, tell) = (self.me.clone(), self.teller());
        self.keeps
            .start(slint::TimerMode::SingleShot, pause, move || {
                let Some(app) = weak.upgrade() else { return };
                let mut state = app.state.borrow_mut();
                for doc in state.docs.iter_mut().filter(|doc| doc.wants_keeping()) {
                    let (keep, tell) = (doc.keep(), tell.clone());
                    thread::spawn(move || keep_now(keep, &tell));
                }
            });
    }

    /// `After::NEVER` turns it off.
    pub fn save_after(&self, after: After) {
        let before = std::mem::replace(&mut self.state.borrow_mut().save_after, after);
        if before != after {
            self.autosaves.stop();
            self.autosave_soon();
        }
    }

    /// Counts from the first change on, so that someone who writes all the time is saved, too.
    fn autosave_soon(&self) {
        let after = {
            let state = self.state.borrow();
            let any = state.docs.iter().any(Doc::saves_itself);
            state.save_after.duration().filter(|_| any)
        };
        let Some(after) = after.filter(|_| !self.autosaves.running()) else {
            return;
        };
        let weak = self.me.clone();
        self.autosaves
            .start(slint::TimerMode::SingleShot, after, move || {
                if let Some(app) = weak.upgrade() {
                    app.autosave();
                }
            });
    }

    fn autosave(self: &Rc<Self>) {
        let ready: Vec<_> = {
            let state = self.state.borrow();
            let docs = state.docs.iter().filter(|doc| doc.saves_itself());
            docs.filter_map(|doc| Some((doc.id, doc.path.clone()?, doc.stamp)))
                .collect()
        };
        for (id, path, stamp) in ready {
            // Gone, or changed by someone else: that is for whoever writes to decide.
            if Stamp::at(&path) == stamp {
                self.write(id, path, Then::Stay);
            }
        }
    }

    /// The window has gone. What isn't saved, because nobody was asked, is kept.
    pub fn end(&self) {
        // A file mustn't stay half written.
        for save in self.saves.take() {
            let _ = save.join();
        }
        let mut state = self.state.borrow_mut();
        for told in self.told.try_iter() {
            if let Told::Saved(id, version, _, Ok(_), _) = told
                && let Some(doc) = state.docs.iter_mut().find(|doc| doc.id == id)
            {
                doc.text.was_saved(version);
                if doc.text.is_saved() {
                    doc.forget();
                }
            }
        }
        for doc in state.docs.iter_mut().filter(|doc| doc.wants_keeping()) {
            if let Err(err) = doc.keep().run() {
                log::warn!("can't keep what isn't saved: {err}");
            }
        }
    }

    // ---- Tabs and closing

    fn new_tab(self: &Rc<Self>) {
        {
            let mut state = self.state.borrow_mut();
            state.ids += 1;
            let doc = Doc::new(state.ids);
            state.docs.push(doc);
            state.at = state.docs.len() - 1;
        }
        self.tab_changed();
    }

    fn go_to_tab(self: &Rc<Self>, at: usize) {
        let there = {
            let mut state = self.state.borrow_mut();
            let there = at < state.docs.len();
            if there {
                state.at = at;
            }
            there
        };
        if there {
            self.tab_changed();
        }
    }

    fn tab_changed(self: &Rc<Self>) {
        self.state.borrow_mut().words = None;
        self.window().set_note_closed(false);
        self.count_soon();
        if self.state.borrow().find.open {
            self.search(false);
        }
        self.show();
        self.window().invoke_take_focus();
    }

    /// Closes it if nothing gets lost, and otherwise asks.
    fn close_tab(self: &Rc<Self>, id: u64) {
        let look = |doc: &mut Doc| doc.is_unsaved().then(|| doc.name());
        let Some(name) = self.doc(id, look).flatten() else {
            return self.close_doc(id);
        };
        let at = self.state.borrow().docs.iter().position(|doc| doc.id == id);
        self.go_to_tab(at.unwrap_or_default());
        self.ask(Ask {
            title: format!("Save “{name}”?"),
            text: String::new(),
            words: &["Don't save", "Cancel", "Save"],
            then: Box::new(move |app, button| match button {
                0 => app.close_doc(id),
                2 => app.save(id, Then::CloseTab),
                _ => {}
            }),
        });
    }

    /// Takes the tab away, whatever is in it. The last one takes the window along.
    fn close_doc(self: &Rc<Self>, id: u64) {
        let last = {
            let state = &mut *self.state.borrow_mut();
            let Some(at) = state.docs.iter().position(|doc| doc.id == id) else {
                return;
            };
            state.docs[at].forget();
            let last = state.docs.len() == 1;
            if last {
                state.docs[at] = Doc::new(id);
            } else {
                let doc = state.docs.remove(at);
                state.closed.extend(doc.path);
                if state.at > at || state.at == state.docs.len() {
                    state.at -= 1;
                }
            }
            last
        };
        if last {
            let _ = self.window().hide();
        } else {
            self.tab_changed();
        }
    }

    fn close(self: &Rc<Self>) -> CloseRequestResponse {
        self.close_or_ask(true);
        CloseRequestResponse::KeepWindowShown
    }

    /// Closes the window if nothing gets lost, and otherwise asks, or saves the next one.
    fn close_or_ask(self: &Rc<Self>, asks: bool) {
        let unsaved: Vec<_> = {
            let state = self.state.borrow();
            let docs = state.docs.iter().filter(|doc| doc.is_unsaved());
            docs.map(|doc| (doc.id, doc.name())).collect()
        };
        let title = match &unsaved[..] {
            [] => {
                let _ = self.window().hide();
                return;
            }
            [(id, _), ..] if !asks => return self.save(*id, Then::CloseWindow),
            [(_, name)] => format!("Save “{name}”?"),
            more => format!("Save {} files?", more.len()),
        };
        self.ask(Ask {
            title,
            text: String::new(),
            words: &["Don't save", "Cancel", "Save"],
            then: Box::new(|app, button| match button {
                0 => {
                    for doc in &mut app.state.borrow_mut().docs {
                        doc.forget();
                        *doc = Doc::new(doc.id);
                    }
                    let _ = app.window().hide();
                }
                2 => app.close_or_ask(false),
                _ => {}
            }),
        });
    }

    // ---- Find

    fn open_find(self: &Rc<Self>) {
        // What is chosen is what is looked for, if it's a word and not half the text.
        let chosen = self
            .chosen_text()
            .filter(|text| text.len() < 200 && !text.contains('\n'));
        let window = self.window();
        {
            let state = &mut *self.state.borrow_mut();
            if let Some(text) = chosen {
                window.set_find(text.into());
            }
            state.find.open = true;
            state.find.wanted = Wanted::new(&window.get_find(), state.find.exact);
            state.find.from = state.docs[state.at].view.chosen.range().start;
        }
        self.search(false);
        self.show();
        window.invoke_find_focus();
    }

    fn close_find(&self) {
        {
            let mut state = self.state.borrow_mut();
            state.find.open = false;
            state.find.stop.store(true, Ordering::Relaxed);
            state.find.found = Vec::new();
        }
        self.show();
        self.window().invoke_take_focus();
    }

    /// Looks for all of them on another thread.
    fn search(self: &Rc<Self>, jump: bool) {
        let (run, wanted, rope, stop) = {
            let state = &mut *self.state.borrow_mut();
            let find = &mut state.find;
            find.stop.store(true, Ordering::Relaxed);
            find.stop = Arc::default();
            find.run += 1;
            find.old = true;
            find.jump |= jump;
            let rope = state.docs[state.at].text.rope().clone();
            (find.run, find.wanted.clone(), rope, find.stop.clone())
        };
        let Some(wanted) = wanted else {
            self.found(run, Vec::new());
            return;
        };
        let tell = self.teller();
        thread::spawn(move || {
            if let Some(found) = find::all(&rope, &wanted, &stop) {
                tell(Told::Found(run, found));
            }
        });
        self.wait(AT_ONCE);
    }

    fn found(&self, run: u64, found: Vec<usize>) {
        {
            let state = &mut *self.state.borrow_mut();
            let find = &mut state.find;
            if find.run != run {
                return;
            }
            (find.found, find.old) = (found, false);
            if std::mem::take(&mut find.jump) {
                let doc = &mut state.docs[state.at];
                let rope = doc.text.rope();
                let next = find.wanted.as_ref();
                let next = next.and_then(|wanted| find::next(rope, wanted, find.from));
                doc.view
                    .choose(next.map_or(Chosen::at(find.from), |range| Chosen {
                        from: range.start,
                        caret: range.end,
                    }));
                doc.view.reveal(rope);
            }
        }
        self.show();
    }

    fn step(&self, forward: bool) {
        {
            let state = &mut *self.state.borrow_mut();
            let doc = &mut state.docs[state.at];
            let rope = doc.text.rope();
            let Some(wanted) = &state.find.wanted else {
                return;
            };
            let chosen = doc.view.chosen.range();
            let to = match forward {
                true => find::next(rope, wanted, chosen.end),
                false => find::last(rope, wanted, chosen.start),
            };
            let Some(range) = to else { return };
            state.find.from = range.start;
            doc.view.choose(Chosen {
                from: range.start,
                caret: range.end,
            });
            doc.view.reveal(rope);
        }
        self.show();
    }

    fn replace(self: &Rc<Self>, all: bool) {
        let with = self.window().get_with();
        let wanted = self.state.borrow().find.wanted.clone();
        let Some(wanted) = wanted else { return };
        if all {
            let mut count = 0;
            self.edit(|doc| {
                let rope = doc.text.rope();
                let Some((range, new, replaced)) = find::replaced(rope, &wanted, &with) else {
                    return;
                };
                count = replaced;
                let at = Chosen::at(range.start);
                doc.change_long(range, new, at);
            });
            if count > 0 {
                let text = match count {
                    1 => "1 replaced".into(),
                    count => format!("{} replaced", crate::words::thousands(count as u64)),
                };
                let window = self.window();
                window
                    .global::<ui::Toasts>()
                    .invoke_say(text.into(), "".into());
            }
            return;
        }
        // The one that is shown. If none is, the next one is shown first.
        let here = {
            let state = self.state.borrow();
            let doc = &state.docs[state.at];
            let chosen = doc.view.chosen.range();
            let found = find::next(doc.text.rope(), &wanted, chosen.start);
            !chosen.is_empty() && found == Some(chosen)
        };
        if here {
            self.edit(|doc| doc.put(&with, How::Other));
        }
        self.step(true);
    }

    // ---- Words

    fn count_soon(&self) {
        let has_tabs = {
            let state = self.state.borrow();
            state.counting.store(true, Ordering::Relaxed);
            state.tabs || state.docs.len() > 1
        };
        if !has_tabs {
            return;
        }
        let (weak, tell) = (self.me.clone(), self.teller());
        self.counts
            .start(slint::TimerMode::SingleShot, COUNTS, move || {
                let Some(app) = weak.upgrade() else { return };
                let state = &mut *app.state.borrow_mut();
                let doc = &state.docs[state.at];
                let (id, rope) = (doc.id, doc.text.rope().clone());
                let stop: Arc<AtomicBool> = Arc::default();
                state.counting = stop.clone();
                let tell = tell.clone();
                thread::spawn(move || {
                    if let Some(words) = find::words(&rope, &stop) {
                        tell(Told::Words(id, words));
                    }
                });
            });
    }

    // ---- Questions

    fn tell(self: &Rc<Self>, title: &str, text: &str) {
        self.ask(Ask {
            title: title.into(),
            text: text.into(),
            words: &["OK"],
            then: Box::new(|_, _| {}),
        });
    }

    fn ask(self: &Rc<Self>, ask: Ask) {
        if self.state.borrow().asking.is_some() {
            return self.state.borrow_mut().later.push(ask);
        }
        let last = ask.words.len() - 1;
        let buttons = ask.words.iter().enumerate();
        let buttons = buttons.map(|(i, word)| ui::DialogButton {
            text: (*word).into(),
            main: i == last,
            ..Default::default()
        });
        let question = ui::Question {
            icon: "file-text".into(),
            title: ask.title.into(),
            text: ask.text.into(),
            buttons: ModelRc::new(VecModel::from(buttons.collect::<Vec<_>>())),
            ..Default::default()
        };
        let window = self.window();
        let ticket = window
            .global::<ui::Dialogs>()
            .invoke_ask(question, "".into());
        self.state.borrow_mut().asking = Some((ticket, ask.then));
    }

    fn answered(self: &Rc<Self>, ticket: i32, button: i32) {
        let asking = self.state.borrow_mut().asking.take();
        let Some((_, then)) = asking.filter(|(mine, _)| *mine == ticket) else {
            return;
        };
        // The question closes first, so that the next one gets the keyboard.
        let app = self.clone();
        Timer::single_shot(Duration::ZERO, move || {
            then(&app, button);
            let next = {
                let mut state = app.state.borrow_mut();
                let next = !state.later.is_empty() && state.asking.is_none();
                next.then(|| state.later.remove(0))
            };
            if let Some(next) = next {
                app.ask(next);
            }
        });
    }
}

fn keep_now(keep: doc::Keep, tell: &impl Fn(Told)) {
    let (doc, version) = (keep.doc, keep.version);
    let took = keep.run();
    if let Err(err) = &took {
        log::warn!("can't keep what isn't saved: {err}");
    }
    tell(Told::Kept(doc, version, took.ok().flatten()));
}

/// The line with the caret, for who can't see it.
fn spoken(rope: &Rope, line: usize) -> SharedString {
    let line = rope.line(line);
    let line = line.slice(..line.len_chars().min(1000));
    line.to_string().trim_end().into()
}

/// A name for a new file: how its first line begins.
fn suggested(rope: &Rope) -> String {
    let mut lines = rope.lines().take(20);
    let first = lines.find_map(|line| {
        let line = line.slice(..line.len_chars().min(200)).to_string();
        let words = line.split_whitespace().collect::<Vec<_>>().join(" ");
        let words: String = words
            .chars()
            .filter(|letter| !letter.is_control() && !r#"/\:*?"<>|"#.contains(*letter))
            .take(40)
            .collect();
        let words = words.trim_matches([' ', '.', '#', '-']);
        (!words.is_empty()).then(|| words.to_owned())
    });
    first.unwrap_or_else(|| "Untitled".into())
}

/// An entry of a menu, and what it does. Several if there is a menu in it.
type Entry = (Vec<Option<Act>>, ui::MenuItem);

fn item(icon: &str, text: &str, key: &str) -> ui::MenuItem {
    ui::MenuItem {
        icon: icon.into(),
        text: text.into(),
        key: key.into(),
        ..Default::default()
    }
}

fn line() -> ui::MenuItem {
    ui::MenuItem {
        line: true,
        ..Default::default()
    }
}

fn with_lines<const N: usize>(groups: [Vec<(Act, ui::MenuItem)>; N]) -> Vec<Entry> {
    let mut all: Vec<Entry> = Vec::new();
    for group in groups {
        if !all.is_empty() {
            all.push((Vec::new(), line()));
        }
        all.extend(group.into_iter().map(|(act, item)| (vec![Some(act)], item)));
    }
    all
}

fn inside(name: &str, choices: &[(Act, &str, bool)]) -> Entry {
    let items = choices.iter().map(|(_, text, tick)| ui::SubItem {
        text: (*text).into(),
        tick: *tick,
        ..Default::default()
    });
    let item = ui::MenuItem {
        items: ModelRc::new(VecModel::from(items.collect::<Vec<_>>())),
        ..item("", name, "")
    };
    (choices.iter().map(|(act, ..)| Some(*act)).collect(), item)
}
