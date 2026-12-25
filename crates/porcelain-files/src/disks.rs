//! The Disks window: what is on every disk, and what can be done with those that were plugged in.
//! Each button asks first, and what is asked is about the disk as it is on the screen: when that
//! changes, the question goes away and nothing is done.

use std::cell::{Cell, RefCell};
use std::os::fd::AsFd as _;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Context as _;
use porcelain_disks::{
    BadName, Change, DOS_MOST, Disk, Disks, Format, Hold, New, Part, Role, Room, SMALLEST, STEP,
    State as Is, Table, Trouble, Volume, Watch, Which, named, renames, sizes,
};
use porcelain_ui::config;
use rustix::event::{PollFd, PollFlags, poll};
use slint::{CloseRequestResponse, ComponentHandle, ModelRc, Timer, TimerMode, VecModel, Weak};

use crate::{places, sticks, ui, words};

/// The app id, which the dock and niri's rules know the window by.
const APP_ID: &str = "porcelain-disks";
/// How often it shows how far something is.
const LOOK: Duration = Duration::from_millis(250); // not a design value
/// After that the time that is left can be told.
const KNOWN: Duration = Duration::from_secs(5); // not a design value
/// Less than this isn't worth moving an end for.
const WORTH: u64 = 16 * STEP;
/// No partition is smaller than that.
const LEAST: u64 = 8 * STEP;

/// Who does it. In tests, someone else.
pub trait Worker: Send + Sync {
    fn change(&self, disk: &Disk, change: &Change, watch: &Watch) -> Result<(), Trouble>;
    fn eject(&self, volume: &Volume) -> Result<(), Trouble>;
}

/// UDisks2. Each of these can take long, and has a connection of its own.
struct System;

impl Worker for System {
    fn change(&self, disk: &Disk, change: &Change, watch: &Watch) -> Result<(), Trouble> {
        Disks::connect()?.change(disk, change, watch)
    }

    fn eject(&self, volume: &Volume) -> Result<(), Trouble> {
        Disks::connect()?.eject(volume)
    }
}

pub(crate) fn system() -> Arc<dyn Worker> {
    Arc::new(System)
}

/// What the window opens with.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Start {
    /// Like "/dev/sda1", or "/" for the one that the running system is on.
    pub device: Option<String>,
    /// Asks right away whether to format it.
    pub format: bool,
}

/// What a question is about.
#[derive(Clone, Debug, PartialEq, Eq)]
enum About {
    /// All of the disk, or one partition.
    Format(Option<Which>),
    Create(Room),
    Rename(Part),
    /// From the smallest to the largest it can get.
    Resize(Part, u64, u64),
    Delete(Which),
    /// Nothing to decide.
    Told,
    /// The window wants to close while something runs.
    Close,
}

struct Question {
    /// As it was when it was asked.
    disk: Option<Disk>,
    about: About,
}

struct Job {
    disk: Disk,
    /// "“HOLIDAY” wasn't formatted", if it comes to that.
    failed: String,
    title: String,
    long: bool,
    watch: Arc<Watch>,
    start: Instant,
}

enum Told {
    Disks(Vec<Disk>),
    /// The disk it was on.
    Ended(Which, Result<(), Trouble>),
    Ejected(Box<Disk>, String, Result<(), Trouble>),
}

struct State {
    disks: Vec<Disk>,
    worker: Arc<dyn Worker>,
    /// The disk that is shown, and what is chosen on it.
    shown: Option<Which>,
    chosen: Option<Which>,
    /// What is on the left. `None` is a heading.
    rows: Vec<Option<Which>>,
    jobs: Vec<Job>,
    /// Those that are being let go.
    leaving: Vec<Which>,
    asking: Option<Question>,
    /// What went wrong while a question was open.
    later: Vec<(String, String)>,
    start: Start,
    closing: bool,
}

pub struct App {
    window: Weak<ui::DisksWindow>,
    me: std::rc::Weak<App>,
    state: RefCell<State>,
    tell: Sender<Told>,
    told: Receiver<Told>,
    looks: Timer,
    /// What the slider or the field next to it says, if that is a size.
    size: Cell<Option<u64>>,
}

/// An open window.
pub struct DisksApp {
    pub window: ui::DisksWindow,
    pub app: Rc<App>,
}

impl DisksApp {
    /// For tests: these are in, and someone else does the work.
    pub fn disks_are(&self, worker: Arc<dyn Worker>, disks: Vec<Disk>) {
        self.app.state.borrow_mut().worker = worker;
        self.app.hear(Told::Disks(disks));
    }
}

pub fn run(start: Start) -> anyhow::Result<()> {
    let disks = open(start)?;
    slint::set_xdg_app_id(APP_ID)?;
    follow_settings(&disks.window)?;
    disks.app.follow()?;
    disks.window.run().context("the window stopped")
}

/// The window, not shown yet.
pub fn open(start: Start) -> anyhow::Result<DisksApp> {
    let window = ui::DisksWindow::new().context("can't open a window")?;
    connect_kit(&window);
    show_settings(&window);
    let formats = Format::ALL.map(|format| words::formats(format).into());
    window.set_formats(ModelRc::new(VecModel::from(formats.to_vec())));
    let (tell, told) = channel();
    let app = Rc::new_cyclic(|me| App {
        window: window.as_weak(),
        me: me.clone(),
        state: RefCell::new(State {
            disks: Vec::new(),
            worker: Arc::new(System),
            shown: None,
            chosen: None,
            rows: Vec::new(),
            jobs: Vec::new(),
            leaving: Vec::new(),
            asking: None,
            later: Vec::new(),
            start,
            closing: false,
        }),
        tell,
        told,
        looks: Timer::default(),
        size: Cell::new(None),
    });
    connect(&window, &app);
    Ok(DisksApp { window, app })
}

/// What the design kit draws by itself: icons, glows, edges, menus' glass.
fn connect_kit(window: &ui::DisksWindow) {
    use ui::{Art, Theme};
    porcelain_kit::connect!(window);
}

fn show_settings(window: &ui::DisksWindow) {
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
fn follow_settings(window: &ui::DisksWindow) -> anyhow::Result<()> {
    let settings = config::Watcher::new().context("can't watch the settings folder")?;
    let weak = window.as_weak();
    thread::Builder::new()
        .name("disks-watch".into())
        .spawn(move || {
            loop {
                match poll(
                    &mut [PollFd::from_borrowed_fd(settings.as_fd(), PollFlags::IN)],
                    None,
                ) {
                    Ok(_) => {}
                    Err(rustix::io::Errno::INTR) => continue,
                    Err(err) => return log::warn!("can't wait for changes: {err}"),
                }
                settings.drain();
                let told = weak.upgrade_in_event_loop(|window| window.invoke_settings_changed());
                if told.is_err() {
                    return;
                }
            }
        })?;
    Ok(())
}

fn connect(window: &ui::DisksWindow, app: &Rc<App>) {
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
        let to = app.state.borrow().rows.get(i as usize).cloned().flatten();
        {
            let mut state = app.state.borrow_mut();
            if to != state.shown {
                state.chosen = None;
            }
            state.shown = to;
        }
        app.show();
    });
    on!(on_ejected, |app, i| {
        let disk = app.state.borrow().rows.get(i as usize).cloned().flatten();
        if let Some(disk) = disk.and_then(|disk| app.disk(&disk)) {
            app.eject(disk);
        }
    });
    on!(on_chose, |app, i| {
        let part = app.shown().and_then(|disk| {
            let part = disk.parts.get(i as usize);
            part.map(|part| part.volume.object.clone())
        });
        app.state.borrow_mut().chosen = part;
        app.show();
    });
    on!(on_act, |app, what| app.act(&what));
    on!(on_edited, |app| app.check());
    on!(on_slid, |app| app.slid());
    on!(on_size_typed, |app| app.size_typed());
    on!(on_answered, |app, button| app.answered(button));
    on!(on_stopped, |app| {
        let state = app.state.borrow();
        let job = state
            .jobs
            .iter()
            .find(|job| Some(&job.disk.object) == state.shown.as_ref());
        if let Some(job) = job {
            job.watch.stop();
        }
        drop(state);
        app.show_work();
    });
    on!(on_news, |app| while let Ok(told) = app.told.try_recv() {
        app.hear(told);
    });
    on!(on_settings_changed, |app| show_settings(&app.window()));
    let weak = Rc::downgrade(app);
    window
        .window()
        .on_close_requested(move || match weak.upgrade() {
            Some(app) => app.close(),
            None => CloseRequestResponse::HideWindow,
        });
}

// ---- What things are called

/// What the maker calls it: "SanDisk". Two of the same maker have more words.
fn maker(disk: &Disk, all: &[Disk]) -> String {
    let names = |disk: &Disk| {
        let model = disk.model.replace('_', " ").trim().to_owned();
        // These say nothing about who made it.
        let nobody = ["", "ATA", "NVMe", "USB", "Generic", "Generic-"];
        let mut names = Vec::new();
        if !nobody.contains(&disk.maker.as_str()) {
            names.push(disk.maker.clone());
            names.push(format!("{} {model}", disk.maker));
        }
        names.push(model);
        names.retain(|name| !name.is_empty());
        names
    };
    let others = all.iter().filter(|other| other.object != disk.object);
    let taken: Vec<_> = others.flat_map(names).collect();
    let mine = names(disk);
    let size = words::size(disk.size);
    match (mine.iter().find(|name| !taken.contains(name)), mine.first()) {
        (Some(alone), _) => alone.clone(),
        (None, Some(name)) => format!("{name}, {size}"),
        (None, None) => format!("{size} disk"),
    }
}

/// What it is called, if anything. The same as on the left in Files.
fn own_name(part: &Part) -> &str {
    if part.root {
        places::SYSTEM
    } else {
        &part.volume.label
    }
}

/// Its name on its own row.
fn row_name(part: &Part) -> String {
    let volume = &part.volume;
    match (part.role, &volume.state) {
        (Role::Efi, _) => "EFI system partition".into(),
        (Role::Boot, _) => "Extended boot loader partition".into(),
        (Role::BiosBoot, _) => "BIOS boot partition".into(),
        (Role::Reserved, _) => "Microsoft reserved partition".into(),
        (Role::Recovery, _) => "Windows recovery partition".into(),
        (Role::Files, _) if !own_name(part).is_empty() => own_name(part).into(),
        (Role::Files, Is::Open(at)) if part.system => at.display().to_string(),
        (Role::Files, _) => "No name".into(),
    }
}

/// "sda1"
fn short(device: &str) -> &str {
    device.strip_prefix("/dev/").unwrap_or(device)
}

/// In the middle of a sentence: "“HOLIDAY” (sda1)" or "sda1".
fn called(part: &Part) -> String {
    let device = short(&part.volume.device);
    match own_name(part) {
        "" => device.into(),
        name => format!("“{name}” ({device})"),
    }
}

fn first_big(text: &str) -> String {
    // A device is written as it is.
    if text.starts_with(|c: char| c.is_ascii_lowercase()) && !text.starts_with("the ") {
        return text.to_owned();
    }
    let mut letters = text.chars();
    let first = letters.next().map(|first| first.to_uppercase().to_string());
    first.unwrap_or_default() + letters.as_str()
}

fn row(part: &Part) -> ui::CardPick {
    let mut under = vec![
        short(&part.volume.device).to_owned(),
        words::format(&part.volume),
    ];
    if let Some(used) = part.used {
        under.push(format!("{} used", words::size(used)));
    }
    if part.system {
        under.push("in use by the system".into());
    }
    let starts = matches!(part.role, Role::Efi | Role::Boot | Role::BiosBoot);
    ui::CardPick {
        icon: if starts { "cpu" } else { "hard-drive" }.into(),
        text: row_name(part).into(),
        under: under.join(" · ").into(),
        value: words::size(part.size).into(),
    }
}

/// "/dev/sda · SanDisk Ultra · 64 GB · GPT"
fn facts(disk: &Disk) -> String {
    let model = disk.model.replace('_', " ");
    let table = match disk.table {
        Table::Gpt => "GPT",
        Table::Dos => "MBR",
        Table::None => "No partition table",
        Table::Other => "Another partition table",
    };
    let all = [
        disk.device.clone(),
        format!("{} {}", disk.maker, model.trim()).trim().to_owned(),
        words::size(disk.size),
        table.to_owned(),
    ];
    let all: Vec<_> = all.into_iter().filter(|one| !one.is_empty()).collect();
    all.join(" · ")
}

/// The colored bar has room for four. The smallest of more are one together.
fn bars(disk: &Disk) -> Vec<ui::Bar> {
    let mut large: Vec<_> = disk.parts.iter().collect();
    large.sort_by_key(|part| std::cmp::Reverse(part.size));
    large.truncate(if disk.parts.len() > 4 { 3 } else { 4 });
    let bar = |name: String, size: u64| ui::Bar {
        name: name.into(),
        value: size as f32,
        text: words::size(size).into(),
    };
    let shown = |part: &&Part| large.iter().any(|one| one.offset == part.offset);
    let parts = disk.parts.iter().filter(shown);
    let mut bars: Vec<_> = parts.map(|part| bar(row_name(part), part.size)).collect();
    if disk.parts.len() > 4 {
        let others = disk.parts.iter().filter(|part| !shown(part));
        bars.push(bar("Other".into(), others.map(|part| part.size).sum()));
    }
    bars
}

/// How small and how large it can get, if that is any different from now.
fn stretch(disk: &Disk, part: &Part) -> Option<(u64, u64)> {
    let can = sizes(&part.volume.kind);
    // The format needs some room for itself as well.
    let least = part.used.map_or(0, |used| used + used / 10 + WORTH);
    let least = least.max(SMALLEST).div_ceil(STEP) * STEP;
    let from = if can.smaller {
        least.min(part.size)
    } else {
        part.size
    };
    let to = if can.larger {
        disk.most(part)
    } else {
        part.size
    };
    (to - from >= WORTH && part.offset > 0).then_some((from, to))
}

/// What was typed as a size, and the ends that it may be. Close enough to one of `known` is that
/// one: nobody types all the digits.
fn typed(text: &str, (from, to): (u64, u64), known: &[u64]) -> Option<u64> {
    let bytes = words::bytes(text)?;
    let shown = words::exact(bytes);
    let mut known = known.iter().chain([&to, &from]);
    let size = known.find(|one| words::exact(**one) == shown);
    let size = size.copied().unwrap_or(bytes / STEP * STEP);
    (from..=to).contains(&size).then_some(size)
}

/// From where the slider is to a size, and back.
fn slid(at: f32, (from, to): (u64, u64)) -> u64 {
    let size = from + ((to - from) as f64 * f64::from(at.clamp(0., 1.))) as u64;
    if at >= 1. {
        to
    } else {
        (size / STEP * STEP).max(from)
    }
}

fn slides(size: u64, (from, to): (u64, u64)) -> f32 {
    ((size - from) as f64 / (to - from).max(1) as f64) as f32
}

fn buttons(all: &[(&str, bool, bool)]) -> ModelRc<ui::DialogButton> {
    let last = all.len() - 1;
    let buttons = all
        .iter()
        .enumerate()
        .map(|(i, (text, red, off))| ui::DialogButton {
            text: (*text).into(),
            main: i == last && !red,
            red: *red,
            off: *off,
        });
    ModelRc::new(VecModel::from(buttons.collect::<Vec<_>>()))
}

/// What went wrong, in the words for those who work with disks.
pub(crate) fn why(trouble: &Trouble) -> String {
    match trouble {
        Trouble::Unknown => "The format isn't supported.",
        Trouble::Damaged => "The file system is damaged.",
        Trouble::NotAllowed => "Permission denied.",
        Trouble::ReadOnly => "The disk is write-protected.",
        Trouble::Full => "The files on it need more room.",
        Trouble::Broken => "Input/output error. The disk may be failing.",
        trouble => return sticks::plain(trouble),
    }
    .into()
}

/// Why it can't be called that, if it can't.
pub(crate) fn bad_name(name: &str, kind: &str) -> Option<String> {
    let text = match named(name, kind).err()? {
        BadName::Long(most) if ["ext4", "btrfs", "xfs"].contains(&kind) => {
            format!("At most {most} bytes")
        }
        BadName::Long(most) => format!("At most {most} characters"),
        BadName::Plain => "Only ASCII characters".into(),
        BadName::Has(' ') => "Without spaces".into(),
        BadName::Has(odd) if odd.is_control() => "Without control characters".into(),
        BadName::Has(odd) => format!("Without “{odd}”"),
    };
    Some(text)
}

/// From the smallest to the largest it can be.
fn question_range(about: &About) -> Option<(u64, u64)> {
    match about {
        About::Create(room) => Some((LEAST, room.size)),
        About::Resize(_, from, to) => Some((*from, *to)),
        _ => None,
    }
}

impl App {
    fn window(&self) -> ui::DisksWindow {
        self.window.upgrade().expect("the window lives as long")
    }

    fn disk(&self, object: &Which) -> Option<Disk> {
        let state = self.state.borrow();
        state
            .disks
            .iter()
            .find(|disk| disk.object == *object)
            .cloned()
    }

    fn shown(&self) -> Option<Disk> {
        let shown = self.state.borrow().shown.clone();
        shown.and_then(|shown| self.disk(&shown))
    }

    fn chosen(&self) -> Option<Part> {
        let chosen = self.state.borrow().chosen.clone()?;
        self.shown()?.part(&chosen).cloned()
    }

    /// The disks as they are now and from then on.
    fn follow(&self) -> anyhow::Result<()> {
        let say = self.teller();
        thread::Builder::new()
            .name("disks-follow".into())
            .spawn(move || {
                let end = Disks::connect().map(|disks| {
                    let mut last = None;
                    disks.follow_disks(|now| {
                        if last.as_ref() != Some(&now) {
                            last = Some(now.clone());
                            return say(Told::Disks(now));
                        }
                        true
                    })
                });
                log::warn!("no news of the disks: {}", end.unwrap_or_else(|end| end));
                // Rather none than ones that may be long gone.
                say(Told::Disks(Vec::new()));
            })?;
        Ok(())
    }

    /// Tells the window something, from any thread. Says whether it still listens.
    fn teller(&self) -> impl Fn(Told) -> bool + Send + 'static {
        let (tell, window) = (self.tell.clone(), self.window.clone());
        move |told| {
            let sent = tell.send(told).is_ok();
            sent && window
                .upgrade_in_event_loop(|window| window.invoke_news())
                .is_ok()
        }
    }

    fn hear(&self, told: Told) {
        match told {
            Told::Disks(disks) => self.disks_changed(disks),
            Told::Ended(disk, result) => self.ended(&disk, result),
            Told::Ejected(disk, names, result) => {
                self.state
                    .borrow_mut()
                    .leaving
                    .retain(|one| *one != disk.object);
                match result {
                    Ok(()) => {
                        let window = self.window();
                        let toasts = window.global::<ui::Toasts>();
                        toasts.invoke_say(format!("You can take out {names}").into(), "".into());
                    }
                    Err(trouble) => {
                        log::warn!("can't eject {}: {trouble}", disk.device);
                        if let Some((title, text)) = sticks::why_kept(&names, &trouble) {
                            self.tell(title, text);
                        }
                    }
                }
                self.show();
            }
        }
    }

    fn disks_changed(&self, disks: Vec<Disk>) {
        let start = {
            let mut state = self.state.borrow_mut();
            state.disks = disks;
            std::mem::take(&mut state.start)
        };
        // What was asked about isn't what is there now: nobody agreed to anything about that.
        let stale = {
            let state = self.state.borrow();
            let asked = state
                .asking
                .as_ref()
                .and_then(|asking| asking.disk.as_ref());
            asked.is_some_and(|asked| {
                !state
                    .disks
                    .iter()
                    .any(|now| now.is_same(asked) && now.hold == asked.hold)
            })
        };
        if stale {
            self.state.borrow_mut().asking = None;
            self.window().set_asks(false);
        }
        if let Some(device) = &start.device {
            let found = {
                let state = self.state.borrow();
                let mut disks = state.disks.iter();
                let is_it = |part: &Part| match device.as_str() {
                    "/" => part.root,
                    device => part.volume.device == device,
                };
                disks.find_map(|disk| {
                    let part = disk.parts.iter().find(|part| is_it(part));
                    let part = part.map(|part| part.volume.object.clone());
                    (part.is_some() || disk.device == *device).then(|| (disk.object.clone(), part))
                })
            };
            if let Some((disk, part)) = found {
                {
                    let mut state = self.state.borrow_mut();
                    state.shown = Some(disk);
                    state.chosen = part;
                }
                self.show();
                if start.format {
                    self.act("format-this");
                }
                return;
            }
        }
        self.show();
    }

    // ---- Showing

    /// Everything in the window, from what is known.
    fn show(&self) {
        let window = self.window();
        let mut state = self.state.borrow_mut();
        let state = &mut *state;
        let is_there = |shown: &Which| state.disks.iter().any(|disk| disk.object == *shown);
        if !state.shown.as_ref().is_some_and(is_there) {
            // Rather one that was plugged in.
            let next = state.disks.iter().find(|disk| !disk.built_in);
            let next = next.or(state.disks.first());
            state.shown = next.map(|disk| disk.object.clone());
            state.chosen = None;
        }
        let mut places = Vec::new();
        state.rows.clear();
        for (built_in, heading) in [(true, "Built in"), (false, "Plugged in")] {
            let mut disks = state
                .disks
                .iter()
                .filter(|disk| disk.built_in == built_in)
                .peekable();
            if disks.peek().is_none() {
                continue;
            }
            state.rows.push(None);
            places.push(ui::Choice {
                text: heading.into(),
                heading: true,
                ..Default::default()
            });
            for disk in disks {
                let waits = state.leaving.contains(&disk.object);
                let ejects = !built_in && !disk.parts.is_empty() && disk.hold != Hold::System;
                state.rows.push(Some(disk.object.clone()));
                places.push(ui::Choice {
                    icon: "hard-drive".into(),
                    text: maker(disk, &state.disks).into(),
                    action: if ejects { "eject" } else { "" }.into(),
                    action_name: "Eject".into(),
                    waits,
                    ..Default::default()
                });
            }
        }
        window.set_places(ModelRc::new(VecModel::from(places)));
        let place = state
            .rows
            .iter()
            .position(|row| row.is_some() && *row == state.shown);
        window.set_place(place.map_or(-1, |place| place as i32));
        let shown = state.shown.as_ref();
        let Some(disk) = state.disks.iter().find(|disk| Some(&disk.object) == shown) else {
            window.set_state_title("No disks".into());
            window.set_works(false);
            return;
        };
        window.set_state_title("".into());

        let bars = bars(disk);
        let full: u64 = disk.parts.iter().map(|part| part.size).sum();
        let free = disk.size.saturating_sub(full);
        window.set_whole(disk.size as f32);
        // What a table needs for itself isn't free room.
        let free = if free < WORTH { 0 } else { free };
        window.set_free(free as f32);
        let free = if free > 0 {
            words::size(free)
        } else {
            String::new()
        };
        window.set_free_text(free.into());
        window.set_facts(facts(disk).into());
        window.set_bars(ModelRc::new(VecModel::from(bars)));
        let rows: Vec<_> = disk.parts.iter().map(row).collect();
        window.set_parts(ModelRc::new(VecModel::from(rows)));
        let shown_only = disk.hold != Hold::Free;
        window.set_shown_only(shown_only);
        let why_not = match disk.hold {
            Hold::ReadOnly => "Write-protected",
            Hold::System if !disk.built_in => "In use by the system",
            _ => "",
        };
        window.set_why_not(why_not.into());
        if !shown_only
            && state
                .chosen
                .as_ref()
                .is_none_or(|part| disk.part(part).is_none())
        {
            state.chosen = disk.parts.first().map(|part| part.volume.object.clone());
        }
        let chosen = state.chosen.as_ref();
        let at = disk
            .parts
            .iter()
            .position(|part| Some(&part.volume.object) == chosen);
        window.set_part(at.map_or(-1, |at| at as i32));
        let part = at.and_then(|at| disk.parts.get(at));
        window.set_renames(part.is_some_and(|part| renames(&part.volume.kind)));
        window.set_resizes(part.is_some_and(|part| stretch(disk, part).is_some()));
        window.set_partition(part.is_some_and(|part| part.offset > 0));
        window.set_has_room(disk.room().is_some());

        let job = state.jobs.iter().find(|job| job.disk.object == disk.object);
        let leaves = state.leaving.contains(&disk.object);
        window.set_works(job.is_some() || disk.busy || leaves);
        window.set_work(job.map_or_else(
            || {
                ui::Working {
                    name: if leaves {
                        "Ejecting"
                    } else {
                        "Something else is working on it"
                    }
                    .into(),
                    ..Default::default()
                }
            },
            working,
        ));
    }

    // ---- Asking

    fn act(&self, what: &str) {
        let Some(disk) = self.shown() else { return };
        let busy = {
            let state = self.state.borrow();
            let works = state.jobs.iter().any(|job| job.disk.object == disk.object);
            works || state.leaving.contains(&disk.object) || state.asking.is_some()
        };
        if busy || disk.busy || disk.hold != Hold::Free {
            return;
        }
        let window = self.window();
        let part = self.chosen();
        let mut asking = ui::Asking {
            icon: "hard-drive".into(),
            ..Default::default()
        };
        window.set_overwrite(false);
        // As it is, or what the most devices can read.
        let gpt = match disk.table {
            Table::Gpt => true,
            _ => disk.size > DOS_MOST,
        };
        window.set_table(if gpt { 0 } else { 1 });
        let lost = "Everything on it will be lost.";
        let about = match (what, part) {
            ("format-this", part) => {
                // The only thing on it: then the whole disk, so that its table is a new one, too.
                let part = part.filter(|_| disk.parts.len() > 1);
                return self.act(if part.is_some() {
                    "format"
                } else {
                    "format-all"
                });
            }
            ("format", Some(part)) if part.offset > 0 => {
                asking.title = format!("Format {}?", called(&part)).into();
                asking.text = lost.into();
                self.start_with(&part.volume);
                About::Format(Some(part.volume.object))
            }
            ("format-all", _) => {
                let parts = &disk.parts[..];
                asking.title = format!("Format {}?", self.whole(&disk)).into();
                asking.text = match parts {
                    [] => "".into(),
                    [one] => format!("{} will be lost.", first_big(&called(one))).into(),
                    [most @ .., last] => {
                        let most: Vec<_> = most.iter().map(called).collect();
                        let all = format!("{} and {}", most.join(", "), called(last));
                        format!("{} will be lost.", first_big(&all)).into()
                    }
                };
                // exFAT, whatever it was: nearly everything reads that.
                self.start_with(&Volume::default());
                if let [one] = parts {
                    window.set_name(one.volume.label.as_str().into());
                }
                About::Format(None)
            }
            ("create", _) => {
                let Some(room) = disk.room() else { return };
                asking.icon = "plus".into();
                asking.title = "New partition".into();
                asking.size = room.size >= SMALLEST;
                self.start_with(&Volume::default());
                self.start_size(room.size, (LEAST, room.size));
                About::Create(room)
            }
            ("rename", Some(part)) if renames(&part.volume.kind) => {
                asking.icon = "edit-2".into();
                asking.title = format!("Rename {}", called(&part)).into();
                window.set_name(part.volume.label.as_str().into());
                About::Rename(part)
            }
            ("resize", Some(part)) => {
                let Some((from, to)) = stretch(&disk, &part) else {
                    return;
                };
                asking.icon = "maximize-2".into();
                asking.title = format!("Resize {}", called(&part)).into();
                asking.size = true;
                if let Some(used) = part.used {
                    asking.text = format!("{} of it is used.", words::size(used)).into();
                }
                self.start_size(part.size, (from, to));
                About::Resize(part, from, to)
            }
            ("delete", Some(part)) if part.offset > 0 => {
                asking.icon = "trash-2".into();
                asking.title = format!("Delete {}?", called(&part)).into();
                asking.text = lost.into();
                About::Delete(part.volume.object)
            }
            _ => return,
        };
        let formats = matches!(about, About::Format(_));
        asking.name = formats || matches!(about, About::Create(_) | About::Rename(_));
        asking.format = formats || matches!(about, About::Create(_));
        asking.table = matches!(about, About::Format(None));
        asking.overwrite = formats;
        self.ask(Some(disk), about, asking);
    }

    fn ask(&self, disk: Option<Disk>, about: About, asking: ui::Asking) {
        self.state.borrow_mut().asking = Some(Question { disk, about });
        let window = self.window();
        window.set_note("".into());
        window.set_asking(asking);
        self.check();
        window.set_asks(true);
    }

    /// The name and the format it has now, to begin with.
    fn start_with(&self, volume: &Volume) {
        let window = self.window();
        window.set_name(volume.label.as_str().into());
        let now = Format::of(&volume.kind).unwrap_or_default();
        let at = Format::ALL.iter().position(|one| *one == now);
        window.set_format(at.unwrap_or_default() as i32);
    }

    /// "“SanDisk” (sda)"
    fn whole(&self, disk: &Disk) -> String {
        let maker = maker(disk, &self.state.borrow().disks);
        format!("“{maker}” ({})", short(&disk.device))
    }

    fn start_size(&self, size: u64, range: (u64, u64)) {
        self.size.set(Some(size));
        self.window().set_size(slides(size, range));
        self.window().set_size_text(words::exact(size).into());
    }

    fn range(&self) -> Option<(u64, u64)> {
        let state = self.state.borrow();
        question_range(&state.asking.as_ref()?.about)
    }

    /// The slider moved: the field next to it says how far.
    fn slid(&self) {
        let Some(range) = self.range() else { return };
        let size = slid(self.window().get_size(), range);
        self.size.set(Some(size));
        self.window().set_size_text(words::exact(size).into());
        self.check();
    }

    /// A size was typed: the slider goes there.
    fn size_typed(&self) {
        let Some(range) = self.range() else { return };
        let now = match &self.state.borrow().asking {
            Some(Question {
                about: About::Resize(part, ..),
                ..
            }) => vec![part.size],
            _ => Vec::new(),
        };
        let size = typed(&self.window().get_size_text(), range, &now);
        self.size.set(size);
        if let Some(size) = size {
            self.window().set_size(slides(size, range));
        }
        self.check();
    }

    /// What the controls in the question say now.
    fn answer(&self) -> Option<Change> {
        let window = self.window();
        let state = self.state.borrow();
        let question = state.asking.as_ref()?;
        let new = || New {
            name: window.get_name().into(),
            format: *Format::ALL
                .get(window.get_format() as usize)
                .unwrap_or(&Format::ExFat),
            overwrite: window.get_overwrite(),
        };
        Some(match &question.about {
            About::Format(None) => {
                let gpt = window.get_table() == 0;
                Change::FormatAll(new(), if gpt { Table::Gpt } else { Table::Dos })
            }
            About::Format(Some(part)) => Change::Format(part.clone(), new()),
            About::Create(room) => Change::Create {
                offset: room.offset,
                size: self.size.get().unwrap_or(0),
                new: new(),
            },
            About::Rename(part) => {
                Change::Rename(part.volume.object.clone(), window.get_name().into())
            }
            About::Resize(part, ..) => {
                Change::Resize(part.volume.object.clone(), self.size.get().unwrap_or(0))
            }
            About::Delete(part) => Change::Delete(part.clone()),
            About::Told | About::Close => return None,
        })
    }

    /// Says what the controls lead to, and whether it can be done.
    fn check(&self) {
        let window = self.window();
        let Some(change) = self.answer() else { return };
        let state = self.state.borrow();
        let Some(Question {
            disk: Some(disk),
            about,
        }) = &state.asking
        else {
            return;
        };
        let bad_new = |new: &New, size: u64| {
            let format = words::formats(new.format);
            let too = if size < new.format.least() {
                format!(
                    "{format} needs at least {}",
                    words::exact(new.format.least())
                )
            } else {
                format!("{format} can be at most 2 TiB")
            };
            let size = (!new.format.fits(size)).then_some(too);
            bad_name(&new.name, new.format.kind()).or(size)
        };
        let free = |left: u64| match left {
            left if left < WORTH => String::new(),
            left => format!("{} stays free", words::size(left)),
        };
        let wrong = match &change {
            Change::FormatAll(new, _) | Change::Format(_, new) | Change::Create { new, .. } => {
                bad_name(&new.name, new.format.kind())
            }
            Change::Rename(which, name) => disk
                .part(which)
                .and_then(|part| bad_name(name, &part.volume.kind)),
            _ => None,
        };
        window.set_wrong_name(wrong.is_some());
        let range = question_range(about);
        let no_size = |range: &Option<(u64, u64)>| {
            let (from, to) = (*range)?;
            let (from, to) = (words::exact(from), words::exact(to));
            self.size.get().is_none().then(|| format!("{from} to {to}"))
        };
        window.set_wrong_size(range.is_some() && self.size.get().is_none());
        let mut same = false;
        let (bad, note, yes, red) = match (&change, about) {
            (Change::FormatAll(new, table), _) => {
                let mbr = *table == Table::Dos && disk.size > DOS_MOST;
                let bad = mbr.then(|| "MBR can be at most 2 TiB".to_owned());
                let bad = bad.or(bad_new(new, disk.size));
                (bad, String::new(), "Format", true)
            }
            (Change::Format(which, new), _) => {
                let size = disk.part(which).map_or(0, |part| part.size);
                (bad_new(new, size), String::new(), "Format", true)
            }
            (Change::Create { size, new, .. }, About::Create(room)) => (
                no_size(&range).or(bad_new(new, *size)),
                free(room.size.saturating_sub(*size)),
                "Create",
                false,
            ),
            (Change::Rename(_, name), About::Rename(part)) => {
                same = *name == part.volume.label;
                let bad = bad_name(name, &part.volume.kind);
                (bad, String::new(), "Rename", false)
            }
            (Change::Resize(_, size), About::Resize(part, _, _)) => {
                same = *size / STEP == part.size / STEP;
                let left = free(disk.most(part).saturating_sub(*size));
                (no_size(&range), left, "Resize", false)
            }
            _ => (None, String::new(), "Delete", true),
        };
        let off = bad.is_some() || same;
        window.set_note(bad.unwrap_or(note).into());
        let mut asking = window.get_asking();
        asking.buttons = buttons(&[("Cancel", false, false), (yes, red, off)]);
        window.set_asking(asking);
    }

    fn answered(&self, button: i32) {
        let change = self.answer();
        let Some(question) = self.state.borrow_mut().asking.take() else {
            return;
        };
        match (question.about, question.disk, change) {
            (About::Close, ..) if button == 0 => {
                let mut state = self.state.borrow_mut();
                state.closing = true;
                state.jobs.iter().for_each(|job| job.watch.stop());
                drop(state);
                self.close_if_done();
            }
            (About::Told | About::Close, ..) => {}
            (about, Some(disk), Some(change)) if button == 1 => self.change(disk, &about, change),
            _ => {}
        }
        self.tell_next();
    }

    /// Tells something that can't be missed.
    fn tell(&self, title: String, text: String) {
        self.state.borrow_mut().later.push((title, text));
        self.tell_next();
    }

    /// There is room for one question at a time.
    fn tell_next(&self) {
        let next = {
            let mut state = self.state.borrow_mut();
            if state.asking.is_some() || state.later.is_empty() {
                return;
            }
            state.later.remove(0)
        };
        let asking = ui::Asking {
            title: next.0.into(),
            text: next.1.into(),
            buttons: buttons(&[("OK", false, false)]),
            ..Default::default()
        };
        self.ask(None, About::Told, asking);
    }

    // ---- Doing

    fn change(&self, disk: Disk, about: &About, change: Change) {
        let state = self.state.borrow();
        let part = |which: &Which| disk.part(which).map(called).unwrap_or_default();
        let (title, name, done) = match (&change, about) {
            (Change::FormatAll(new, _), _) => {
                let name = match &disk.parts[..] {
                    [one] if !one.volume.label.is_empty() => called(one),
                    _ => self.whole(&disk),
                };
                (
                    if new.overwrite {
                        "Overwriting"
                    } else {
                        "Formatting"
                    },
                    name,
                    "formatted",
                )
            }
            (Change::Format(which, new), _) => {
                let doing = if new.overwrite {
                    "Overwriting"
                } else {
                    "Formatting"
                };
                (doing, part(which), "formatted")
            }
            (Change::Create { .. }, _) => ("Creating", "the new partition".into(), "created"),
            (Change::Rename(which, _), _) => ("Renaming", part(which), "renamed"),
            (Change::Resize(which, _), _) => ("Resizing", part(which), "resized"),
            (Change::Delete(which), _) => ("Deleting", part(which), "deleted"),
        };
        let long = match &change {
            Change::FormatAll(new, _) | Change::Format(_, new) => new.overwrite,
            _ => false,
        };
        let worker = state.worker.clone();
        drop(state);
        let watch = Arc::new(Watch::default());
        let job = Job {
            disk: disk.clone(),
            failed: format!("{} wasn't {done}", first_big(&name)),
            title: format!("{title} {name}"),
            long,
            watch: watch.clone(),
            start: Instant::now(),
        };
        let say = self.teller();
        let object = disk.object.clone();
        let work = move || {
            let result = worker.change(&disk, &change, &watch);
            say(Told::Ended(object, result));
        };
        if let Err(err) = thread::Builder::new()
            .name("disks-change".into())
            .spawn(work)
        {
            log::warn!("no thread for it: {err}");
            return self.tell(job.failed, why(&Trouble::Other(String::new())));
        }
        self.state.borrow_mut().jobs.push(job);
        self.show();
        if long {
            let me = self.me.clone();
            self.looks.start(TimerMode::Repeated, LOOK, move || {
                if let Some(app) = me.upgrade() {
                    app.show_work();
                }
            });
        }
    }

    /// Only how far it is, a few times a second.
    fn show_work(&self) {
        let state = self.state.borrow();
        if !state.jobs.iter().any(|job| job.long) {
            return self.looks.stop();
        }
        let job = state
            .jobs
            .iter()
            .find(|job| Some(&job.disk.object) == state.shown.as_ref());
        if let Some(job) = job {
            self.window().set_work(working(job));
        }
    }

    fn ended(&self, disk: &Which, result: Result<(), Trouble>) {
        let job = {
            let mut state = self.state.borrow_mut();
            let at = state.jobs.iter().position(|job| job.disk.object == *disk);
            at.map(|at| state.jobs.remove(at))
        };
        self.show();
        if let (Some(job), Err(trouble)) = (job, result)
            && trouble != Trouble::Stopped
        {
            self.tell(job.failed, why(&trouble));
        }
        self.close_if_done();
    }

    fn eject(&self, disk: Disk) {
        let state = self.state.borrow();
        let works = state.jobs.iter().any(|job| job.disk.object == disk.object);
        let Some(first) = disk.parts.first().map(|part| part.volume.clone()) else {
            return;
        };
        if works || disk.busy || state.leaving.contains(&disk.object) {
            return;
        }
        let worker = state.worker.clone();
        drop(state);
        let names = sticks::names(disk.parts.iter().map(|part| &part.volume));
        self.state.borrow_mut().leaving.push(disk.object.clone());
        self.show();
        let say = self.teller();
        let object = disk.object.clone();
        let work = move || {
            let result = worker.eject(&first);
            say(Told::Ejected(Box::new(disk), names, result));
        };
        if let Err(err) = thread::Builder::new()
            .name("disks-eject".into())
            .spawn(work)
        {
            log::warn!("no thread to eject with: {err}");
            let mut state = self.state.borrow_mut();
            state.leaving.retain(|one| *one != object);
            drop(state);
            self.show();
        }
    }

    // ---- Closing

    /// What takes long is asked about. The rest is done in a moment, and the window waits for it.
    fn close(&self) -> CloseRequestResponse {
        let long = {
            let mut state = self.state.borrow_mut();
            if state.jobs.is_empty() {
                return CloseRequestResponse::HideWindow;
            }
            let long = state.jobs.iter().find(|job| job.long);
            let long = long.map(|job| job.title.clone());
            state.closing = long.is_none();
            long.filter(|_| state.asking.is_none())
        };
        if let Some(title) = long {
            let asking = ui::Asking {
                title: "Stop and close?".into(),
                text: title.into(),
                buttons: buttons(&[("Stop", false, false), ("Go on", false, false)]),
                ..Default::default()
            };
            self.ask(None, About::Close, asking);
        }
        CloseRequestResponse::KeepWindowShown
    }

    fn close_if_done(&self) {
        let state = self.state.borrow();
        let done = state.closing && state.jobs.is_empty() && state.asking.is_none();
        drop(state);
        if done {
            let _ = self.window().hide();
        }
    }
}

fn working(job: &Job) -> ui::Working {
    if job.watch.is_stopped() {
        return ui::Working {
            name: "Stopping".into(),
            ..Default::default()
        };
    }
    let far = job.watch.far();
    let took = job.start.elapsed();
    let under = far.map(|far| {
        let part = format!("{:.0}%", far * 100.);
        match far {
            far if far > 0. && took > KNOWN => {
                let left = took.as_secs_f64() / far * (1. - far);
                format!("{part}, {}", words::left(left))
            }
            _ => part,
        }
    });
    ui::Working {
        name: job.title.as_str().into(),
        under: under.unwrap_or_default().into(),
        value: far.map_or(-1., |far| far as f32),
        stops: job.long && job.watch.can_stop(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn disk(object: &str, maker: &str, model: &str) -> Disk {
        Disk {
            object: object.to_owned().into(),
            maker: maker.into(),
            model: model.into(),
            size: 64_000_000_000,
            ..Disk::default()
        }
    }

    #[test]
    fn what_disks_are_called() {
        let names = |all: &[Disk]| -> Vec<_> { all.iter().map(|one| maker(one, all)).collect() };
        let one = disk("/a", "SanDisk", "Ultra");
        let nvme = disk("/b", "", "Samsung SSD 970 EVO 500GB");
        assert_eq!(
            names(&[one.clone(), nvme]),
            ["SanDisk", "Samsung SSD 970 EVO 500GB"]
        );
        let other = disk("/c", "SanDisk", "Cruzer_Blade");
        let both = names(&[one.clone(), other]);
        assert_eq!(both, ["SanDisk Ultra", "SanDisk Cruzer Blade"]);
        let twin = disk("/d", "SanDisk", "Ultra");
        assert_eq!(names(&[one, twin])[0], "SanDisk, 64 GB");
        assert_eq!(names(&[disk("/e", "Generic", "")]), ["64 GB disk"]);
    }

    #[test]
    fn how_the_slider_counts() {
        let range = (300 * STEP, 1000 * STEP + 17);
        assert_eq!(slid(0., range), 300 * STEP);
        assert_eq!(slid(1., range), 1000 * STEP + 17);
        assert_eq!(slid(0.5, range) % STEP, 0);
        for size in [300, 417, 999] {
            let there = slid(slides(size * STEP, range), range);
            assert!(there.abs_diff(size * STEP) <= STEP, "{size}");
        }
    }

    #[test]
    fn how_small_and_large() {
        let part = |kind: &str, used| Part {
            volume: Volume {
                kind: kind.into(),
                ..Volume::default()
            },
            offset: STEP,
            size: 2000 * STEP,
            used,
            ..Part::default()
        };
        let all = |part: &Part| Disk {
            size: 3001 * STEP,
            table: porcelain_disks::Table::Gpt,
            parts: vec![part.clone()],
            ..Disk::default()
        };
        let ask =
            |part: Part| stretch(&all(&part), &part).map(|(from, to)| (from / STEP, to / STEP));
        assert_eq!(ask(part("btrfs", Some(1000 * STEP))), Some((1116, 2999)));
        assert_eq!(ask(part("btrfs", Some(0))), Some((256, 2999)));
        assert_eq!(ask(part("xfs", Some(0))), Some((2000, 2999)));
        assert_eq!(ask(part("exfat", Some(0))), None);
        // Nearly full: only larger.
        assert_eq!(ask(part("ext4", Some(1990 * STEP))), Some((2000, 2999)));
    }
}
