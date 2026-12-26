//! The Properties window: what is known about a file, a folder, several of them or a disk, and the
//! few things that can be changed about them.

use std::cell::RefCell;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::os::fd::AsFd as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use anyhow::Context as _;
use porcelain_disks::{Change, Disk, Disks, Hold, Part, State as Is, Trouble, Volume, Watch};
use porcelain_files_engine::{self as engine, About, Control, Count, Fault, Kind, News, Sums};
use porcelain_files_helper::mode;
use porcelain_ui::config;
use rustix::event::{PollFd, PollFlags, poll};
use rustix::fs::Access;
use slint::{ComponentHandle, Model as _, ModelRc, SharedString, VecModel, Weak};

use crate::disks::{Worker, bad_name, why};
use crate::sticks::Keeper;
use crate::{Place, places, sticks, sudo, ui, words};

/// The dock shows it with Files.
const APP_ID: &str = "porcelain-files";
const PERMISSIONS: &str = "Permissions";
const CHECKSUMS: &str = "Checksums";
/// So many names are offered at once.
const MOST_FOUND: usize = 5;

/// What a window is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Of {
    /// All of them in the same folder.
    Things(Vec<PathBuf>),
    /// Like "/dev/sda1", or "/" for the one that the running system is on.
    Disk(String),
}

struct Thing {
    path: PathBuf,
    about: About,
    /// Who could write before it was made read-only.
    wrote: u32,
}

/// An app that opens files of this kind.
struct Opener {
    id: String,
    name: String,
}

enum Told {
    /// These were looked at again. Those that are gone aren't among them.
    Looked(Vec<(PathBuf, About)>),
    Counted(Count, bool),
    /// The type, the apps, and the one that opens it now.
    Kind(String, Vec<Opener>, Option<usize>),
    Sums(Result<Sums, Fault>),
    /// How many inside didn't change.
    Inside(Result<u64, Fault>),
    Disks(Vec<Disk>),
    Renamed(Result<(), Trouble>),
}

type Then = Box<dyn FnOnce(&App)>;

#[derive(Default)]
struct State {
    things: Vec<Thing>,
    count: Option<(Count, bool)>,
    /// Like "image/jpeg".
    kind: String,
    openers: Vec<Opener>,
    /// Asked for once, when they are looked at.
    adds: bool,
    sums: Option<Result<Sums, Fault>>,
    /// Like "/dev/sda1", and the disk it is on.
    device: Option<String>,
    disk: Option<(Disk, Part)>,
    renaming: bool,
    applying: bool,
    /// Everyone here, and all groups, by name and number.
    people: [Vec<(String, u32)>; 2],
    asking: Option<(i32, Then)>,
}

struct App {
    window: Weak<ui::PropertiesWindow>,
    me: std::rc::Weak<App>,
    state: RefCell<State>,
    tell: Sender<Told>,
    told: Receiver<Told>,
    control: Control,
    keeper: Arc<dyn Keeper>,
    worker: Arc<dyn Worker>,
    facts: Rc<VecModel<ui::Fact>>,
    rights: Rc<VecModel<bool>>,
}

impl Drop for App {
    fn drop(&mut self) {
        self.control.stop();
    }
}

/// An open window.
pub struct Properties {
    pub window: ui::PropertiesWindow,
    app: Rc<App>,
}

impl Properties {
    /// For tests: these are in.
    pub fn disks_are(&self, disks: Vec<Disk>) {
        self.app.hear(Told::Disks(disks));
    }
}

pub fn run(of: Of) -> anyhow::Result<()> {
    let properties = open(of, Arc::new(sticks::System), crate::disks::system())?;
    slint::set_xdg_app_id(APP_ID)?;
    follow_settings(&properties.window)?;
    if properties.app.state.borrow().device.is_some() {
        properties.app.follow_disks()?;
    }
    properties.window.run().context("the window stopped")
}

/// The window, not shown yet.
pub fn open(
    of: Of,
    keeper: Arc<dyn Keeper>,
    worker: Arc<dyn Worker>,
) -> anyhow::Result<Properties> {
    let window = ui::PropertiesWindow::new().context("can't open a window")?;
    connect_kit(&window);
    show_settings(&window);
    let (tell, told) = channel();
    let app = Rc::new_cyclic(|me| App {
        window: window.as_weak(),
        me: me.clone(),
        state: RefCell::default(),
        tell,
        told,
        control: Control::default(),
        keeper,
        worker,
        facts: Rc::default(),
        rights: Rc::new(VecModel::from(vec![false; 9])),
    });
    window.set_facts(ModelRc::from(app.facts.clone()));
    window.set_rights(ModelRc::from(app.rights.clone()));
    connect(&window, &app);
    match of {
        Of::Disk(device) => {
            window.set_disk(true);
            app.state.borrow_mut().device = Some(device);
        }
        Of::Things(paths) => {
            // What is there as soon as the window is. The rest comes from other threads.
            let things: Vec<_> = look(&paths);
            anyhow::ensure!(!things.is_empty(), "none of it is there");
            app.state.borrow_mut().things = things.into_iter().map(Thing::new).collect();
            app.start()?;
        }
    }
    app.show();
    Ok(Properties { window, app })
}

impl Thing {
    fn new((path, about): (PathBuf, About)) -> Self {
        Self {
            path,
            wrote: about.mode & engine::WRITE,
            about,
        }
    }

    fn is_link(&self) -> bool {
        self.about.leads_to.is_some()
    }

    fn name(&self) -> &OsStr {
        self.path.file_name().unwrap_or(self.path.as_os_str())
    }

    fn is_hidden(&self) -> bool {
        self.name().as_encoded_bytes().starts_with(b".")
    }

    fn is_read_only(&self) -> bool {
        self.about.mode & engine::WRITE == 0
    }

    /// Whether it can be made one that can only be read. FAT can't do that to a folder.
    fn has_read_only(&self) -> bool {
        match self.about.kind {
            Kind::File => true,
            Kind::Folder => self.about.keeps_rights,
            _ => false,
        }
    }

    /// Only its owner may change what everyone may do with it.
    fn is_ours(&self) -> bool {
        let me = rustix::process::geteuid();
        me.is_root() || me.as_raw() == self.about.owner || sudo::is_on()
    }

    /// Whether we may give it another name.
    fn may_rename(&self) -> bool {
        let folder = self.path.parent();
        sudo::is_on()
            || folder.is_some_and(|folder| rustix::fs::access(folder, Access::WRITE_OK).is_ok())
    }
}

fn look(paths: &[PathBuf]) -> Vec<(PathBuf, About)> {
    let looked = paths
        .iter()
        .filter_map(|path| Some((path.clone(), sudo::about(path).ok()?)));
    looked.collect()
}

/// What the design kit draws by itself: icons, glows, edges, menus' glass.
fn connect_kit(window: &ui::PropertiesWindow) {
    use ui::{Art, Theme};
    porcelain_kit::connect!(window);
}

fn show_settings(window: &ui::PropertiesWindow) {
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
fn follow_settings(window: &ui::PropertiesWindow) -> anyhow::Result<()> {
    let settings = config::Watcher::new().context("can't watch the settings folder")?;
    // With sudo mode more can be changed.
    let sudo = mode::folder().and_then(|folder| config::Watcher::of(&folder).ok());
    let weak = window.as_weak();
    thread::Builder::new()
        .name("properties-watch".into())
        .spawn(move || {
            loop {
                let watched = [Some(&settings), sudo.as_ref()].into_iter().flatten();
                let watched =
                    watched.map(|one| PollFd::from_borrowed_fd(one.as_fd(), PollFlags::IN));
                match poll(&mut watched.collect::<Vec<_>>(), None) {
                    Ok(_) => {}
                    Err(rustix::io::Errno::INTR) => continue,
                    Err(err) => return log::warn!("can't wait for changes: {err}"),
                }
                settings.drain();
                sudo.iter().for_each(config::Watcher::drain);
                let told = weak.upgrade_in_event_loop(|window| window.invoke_settings_changed());
                if told.is_err() {
                    return;
                }
            }
        })?;
    Ok(())
}

fn connect(window: &ui::PropertiesWindow, app: &Rc<App>) {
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
    on!(on_went, |app, _tab| app.add_up());
    on!(on_edited, |app| app.check_name());
    on!(on_renamed, |app, name| app.rename(&name));
    on!(on_app_picked, |app, i| app.open_with(i as usize));
    on!(on_set_read_only, |app, on| app.set_read_only(on));
    on!(on_set_hidden, |app, on| app.set_hidden(on));
    on!(on_right, |app, i, on| {
        let bit = 0o400 >> i;
        app.set_rights(|mode| if on { mode | bit } else { mode & !bit });
    });
    on!(on_octal_typed, |app, text| app.octal_typed(&text));
    on!(on_everything_inside, |app| app.ask_inside());
    on!(on_owner_inside, |app| app.ask_owner_inside());
    on!(on_owner_edited, |app, text, group| app
        .find_people(&text, group));
    on!(on_owner_typed, |app, text, group| app
        .owner_typed(&text, group));
    on!(on_owner_left, |app| app.show());
    on!(on_compare_typed, |app, _text| app.compare());
    on!(on_show_in_disks, |app| {
        let device = app.state.borrow().device.clone();
        app.keeper.show_disks(device.as_deref(), false);
    });
    on!(on_closed, |app| app.close());
    on!(on_news, |app| while let Ok(told) = app.told.try_recv() {
        app.hear(told);
    });
    on!(on_settings_changed, |app| {
        show_settings(&app.window());
        app.show();
    });
    let weak = Rc::downgrade(app);
    let dialogs = window.global::<ui::Dialogs>();
    dialogs.on_answered(move |ticket, button, _| {
        let Some(app) = weak.upgrade() else { return };
        let asking = app.state.borrow_mut().asking.take();
        if let Some((_, then)) = asking.filter(|(mine, _)| *mine == ticket)
            && button == 1
        {
            then(&app);
        }
    });
}

fn fact(name: &str, value: impl Into<SharedString>) -> ui::Fact {
    ui::Fact {
        name: name.into(),
        value: value.into(),
        waits: false,
    }
}

/// Found out while the window is open already.
fn later(name: &str, value: Option<String>) -> ui::Fact {
    ui::Fact {
        waits: value.is_none(),
        ..fact(name, value.unwrap_or_default())
    }
}

/// "Home / Pictures / Norway". A long way loses its middle, never the folder it ends in.
fn way(folder: &Path) -> String {
    let spots = places::all(&[]);
    let way = places::way(&spots, &Place::Folder(folder.into()));
    let names: Vec<_> = way.into_iter().map(|(name, _)| name).collect();
    match &names[..] {
        [first, _, .., before, last] if names.len() > 4 => {
            format!("{first} / … / {before} / {last}")
        }
        names => names.join(" / "),
    }
}

/// Everyone on this computer, or all groups, with their numbers.
fn everyone(group: bool) -> Vec<(String, u32)> {
    let mut all = Vec::new();
    let name = |name: *const libc::c_char| {
        // SAFETY: it is one that the system just gave, and is copied before the next one comes.
        let name = unsafe { std::ffi::CStr::from_ptr(name) };
        name.to_string_lossy().into_owned()
    };
    // SAFETY: only the thread of the window goes through these lists.
    unsafe {
        if group {
            libc::setgrent();
            while let Some(one) = libc::getgrent().as_ref() {
                all.push((name(one.gr_name), one.gr_gid));
            }
            libc::endgrent();
        } else {
            libc::setpwent();
            while let Some(one) = libc::getpwent().as_ref() {
                all.push((name(one.pw_name), one.pw_uid));
            }
            libc::endpwent();
        }
    }
    all.sort();
    all.dedup();
    all
}

/// The name of a user or a group, or its number if it has none.
fn who(id: u32, group: bool) -> String {
    let mut room = vec![0; 1 << 14];
    // SAFETY: each writes into what it gets, as large as it is told, and the name is read before
    // that is gone.
    let name = unsafe {
        let start: *mut libc::c_char = room.as_mut_ptr();
        let name = if group {
            let (mut about, mut found) = (std::mem::zeroed(), std::ptr::null_mut());
            libc::getgrgid_r(id, &mut about, start, room.len(), &mut found);
            (!found.is_null()).then_some(about.gr_name)
        } else {
            let (mut about, mut found) = (std::mem::zeroed(), std::ptr::null_mut());
            libc::getpwuid_r(id, &mut about, start, room.len(), &mut found);
            (!found.is_null()).then_some(about.pw_name)
        };
        name.map(|name| {
            std::ffi::CStr::from_ptr(name)
                .to_string_lossy()
                .into_owned()
        })
    };
    name.unwrap_or_else(|| id.to_string())
}

// ---- Which app opens it

/// Asks the same program that opens files for us, so both always mean the same app.
fn gio(args: impl IntoIterator<Item = impl AsRef<OsStr>>) -> Option<String> {
    let mut gio = Command::new("gio");
    // Its answers in English, but names with letters of all languages.
    gio.args(args).env("LC_ALL", "C.UTF-8").stdin(Stdio::null());
    let answer = gio.output().ok()?;
    let text = String::from_utf8_lossy(&answer.stdout).into_owned();
    answer.status.success().then_some(text)
}

/// Like "image/jpeg".
fn content_type(path: &Path) -> Option<String> {
    let what = "standard::content-type";
    let args = ["info", "-a", what].map(OsStr::new);
    let text = gio(args.into_iter().chain([path.as_os_str()]))?;
    let kind = text.lines().find_map(|line| line.trim().strip_prefix(what));
    Some(kind?.trim_start_matches(':').trim().to_owned())
}

/// The apps in what `gio mime` says, the one that opens it now first.
fn openers(text: &str) -> Vec<String> {
    let mut all = Vec::new();
    for line in text.lines() {
        if line.starts_with("Recommended") {
            break;
        }
        // "Default application for “image/jpeg”: imv.desktop", then one in each line.
        let id = line.rsplit([' ', '\t']).next().unwrap_or_default();
        if id.ends_with(".desktop") && !all.iter().any(|one| one == id) {
            all.push(id.to_owned());
        }
    }
    all
}

/// What an app is called, also one that isn't shown among the apps.
fn app_name(id: &str) -> Option<String> {
    let home = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from);
    let home = home.unwrap_or_else(|| places::home().join(".local/share"));
    let system = std::env::var("XDG_DATA_DIRS").unwrap_or_default();
    let system = Some(system).filter(|dirs| !dirs.is_empty());
    let system = system.unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let mut dirs = [home]
        .into_iter()
        .chain(system.split(':').map(PathBuf::from));
    let text = dirs.find_map(|dir| fs::read_to_string(dir.join("applications").join(id)).ok())?;
    let entry = text.split("[Desktop Entry]").nth(1)?;
    let mut lines = entry.lines().take_while(|line| !line.starts_with('['));
    lines.find_map(|line| line.trim().strip_prefix("Name=").map(str::to_owned))
}

/// What a disk is mounted with: "rw, nosuid, nodev, relatime".
fn mounted_with(mounts: &str, at: &Path) -> Option<String> {
    let at = at.to_string_lossy();
    let lines = mounts.lines().rev();
    let words = lines.map(|line| line.split(' ').collect::<Vec<_>>());
    let line = { words }.find(|words| {
        words
            .get(4)
            .is_some_and(|one| one.replace(r"\040", " ") == at)
    });
    Some(line?.get(5)?.replace(',', ", "))
}

/// The letters and numbers of a checksum in what was typed or pasted, which may be a whole line of
/// a list: "9f2c…  porcelain.iso".
fn typed_sum(text: &str) -> Option<String> {
    let words = text.split(|c: char| !c.is_ascii_hexdigit());
    let long = { words }.find(|word| [32, 40, 64].contains(&word.len()));
    long.map(str::to_lowercase)
}

/// Puts these in without building the rows anew that stay.
fn put<T: Clone + PartialEq + 'static>(model: &VecModel<T>, now: Vec<T>) {
    if model.row_count() != now.len() {
        model.set_vec(now);
        return;
    }
    for (i, one) in now.into_iter().enumerate() {
        if model.row_data(i).as_ref() != Some(&one) {
            model.set_row_data(i, one);
        }
    }
}

impl App {
    fn window(&self) -> ui::PropertiesWindow {
        self.window.upgrade().expect("the window is open")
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

    /// Whatever takes longer than a moment.
    fn away(&self, name: &str, work: impl FnOnce() -> Told + Send + 'static) {
        let say = self.teller();
        let started = thread::Builder::new()
            .name(format!("properties-{name}"))
            .spawn(move || say(work()));
        if let Err(err) = started {
            log::warn!("no thread for {name}: {err}");
        }
    }

    // ---- Finding out

    fn start(&self) -> anyhow::Result<()> {
        let state = self.state.borrow();
        let things = &state.things;
        let paths: Vec<_> = things.iter().map(|thing| thing.path.clone()).collect();
        if paths.len() > 1 || things[0].about.kind == Kind::Folder {
            let (say, control, paths) = (self.teller(), self.control.clone(), paths.clone());
            thread::Builder::new()
                .name("properties-count".into())
                .spawn(move || {
                    let mut last = Count::default();
                    let end = sudo::count(&paths, &control, |count| {
                        last = *count;
                        say(Told::Counted(*count, false));
                    });
                    match end {
                        Ok(count) => say(Told::Counted(count, true)),
                        Err(Fault::Stopped) => false,
                        Err(_) => say(Told::Counted(last, true)),
                    };
                })?;
        }
        if let [one] = &things[..]
            && matches!(one.about.kind, Kind::File | Kind::FileLink)
        {
            let path = one.path.clone();
            self.window().set_finds_apps(true);
            self.away("kind", move || {
                let kind = content_type(&path).unwrap_or_default();
                let text = if kind.is_empty() {
                    None
                } else {
                    gio(["mime", &kind])
                };
                let text = text.unwrap_or_default();
                let now = text.starts_with("Default").then_some(0);
                let ids = openers(&text).into_iter();
                let apps = ids.filter_map(|id| {
                    let name = app_name(&id)?;
                    Some(Opener { id, name })
                });
                Told::Kind(kind, apps.collect(), now)
            });
        }
        drop(state);
        self.follow(paths)
    }

    /// Looks again when something happens to them. All are in the same folder.
    fn follow(&self, mut paths: Vec<PathBuf>) -> anyhow::Result<()> {
        // The top of a disk isn't in a folder.
        let Some(folder) = paths[0].parent().map(Path::to_path_buf) else {
            return Ok(());
        };
        let (say, control) = (self.teller(), self.control.clone());
        thread::Builder::new()
            .name("properties-follow".into())
            .spawn(move || {
                let mut last = look(&paths);
                let (news, hear) = channel();
                let _follow = engine::follow(&folder, move |one| drop(news.send(one)));
                for one in hear {
                    let mut found: Vec<PathBuf> = match one {
                        News::Changed { now, gone } => {
                            let touched = |path: &PathBuf| {
                                let name = path.file_name().unwrap_or_default();
                                gone.iter().any(|one| one == name)
                                    || now.iter().any(|one| &*one.name == name)
                            };
                            if !paths.iter().any(touched) {
                                continue;
                            }
                            now.iter().map(|one| folder.join(&*one.name)).collect()
                        }
                        News::All(now) => now.iter().map(|one| folder.join(&*one.name)).collect(),
                        News::Ended(_) => Vec::new(),
                        News::More(_) | News::Read { .. } => continue,
                    };
                    if control.check().is_err() {
                        return;
                    }
                    let mut now = Vec::new();
                    for (path, about) in &last {
                        let still = sudo::about(path).ok();
                        if let Some(still) = still.filter(|still| still.is_same(about)) {
                            now.push((path.clone(), still));
                            continue;
                        }
                        // It has another name now. Some programs save a file by putting a new one
                        // in its place: then it is what has the name.
                        let new = found.iter().find_map(|path| {
                            let one = sudo::about(path).ok()?;
                            one.is_same(about).then(|| (path.clone(), one))
                        });
                        let new = new.or_else(|| Some((path.clone(), sudo::about(path).ok()?)));
                        now.extend(new);
                    }
                    found.clear();
                    paths = now.iter().map(|(path, _)| path.clone()).collect();
                    last = now.clone();
                    if !say(Told::Looked(now)) || paths.is_empty() {
                        return;
                    }
                }
            })?;
        Ok(())
    }

    fn follow_disks(&self) -> anyhow::Result<()> {
        let say = self.teller();
        thread::Builder::new()
            .name("properties-disks".into())
            .spawn(move || {
                let end =
                    Disks::connect().map(|disks| disks.follow_disks(|now| say(Told::Disks(now))));
                log::warn!("no news of the disks: {}", end.unwrap_or_else(|end| end));
                say(Told::Disks(Vec::new()));
            })?;
        Ok(())
    }

    fn hear(&self, told: Told) {
        let mut state = self.state.borrow_mut();
        match told {
            Told::Looked(now) if now.is_empty() => {
                drop(state);
                return self.close();
            }
            Told::Looked(now) => {
                let mut old: Vec<_> = std::mem::take(&mut state.things);
                state.things = { now.into_iter() }
                    .map(|(path, about)| {
                        let was = old.iter().position(|one| one.about.is_same(&about));
                        let mut thing = Thing::new((path, about));
                        if let Some(was) = was
                            && thing.is_read_only()
                        {
                            thing.wrote = old.swap_remove(was).wrote;
                        }
                        thing
                    })
                    .collect();
            }
            Told::Counted(count, done) => state.count = Some((count, done)),
            Told::Kind(kind, openers, now) => {
                state.kind = kind;
                state.openers = openers;
                let names = state.openers.iter().map(|one| one.name.as_str().into());
                let names: Vec<SharedString> = names.collect();
                let window = self.window();
                window.set_finds_apps(false);
                window.set_apps(ModelRc::new(VecModel::from(names)));
                window.set_app(now.map_or(-1, |i: usize| i as i32));
            }
            Told::Sums(sums) => {
                if let Err(fault) = &sums {
                    log::warn!("no checksums: {fault}");
                }
                state.sums = Some(sums);
                drop(state);
                self.show_sums();
                return self.compare();
            }
            Told::Inside(result) => {
                state.applying = false;
                drop(state);
                let text = match result {
                    Ok(0) | Err(Fault::Stopped) => None,
                    Ok(1) => Some("1 item inside couldn't be changed.".into()),
                    Ok(many) => Some(format!("{many} items inside couldn't be changed.")),
                    Err(fault) => Some(fault.to_string()),
                };
                if let Some(text) = text {
                    self.tell("Not everything was changed".into(), text);
                }
                return self.show();
            }
            Told::Disks(disks) => {
                let device = state.device.clone().unwrap_or_default();
                let mut parts = disks
                    .iter()
                    .flat_map(|disk| disk.parts.iter().map(move |part| (disk, part)));
                let found = parts.find(|(_, part)| match device.as_str() {
                    "/" => part.root,
                    device => part.volume.device == device,
                });
                let found = found.map(|(disk, part)| (disk.clone(), part.clone()));
                // It was taken out, or formatted: then it is another one.
                let other = |old: &(Disk, Part)| {
                    found.as_ref().is_none_or(|(disk, part)| {
                        !disk.is_still(&old.0) || part.volume.id != old.1.volume.id
                    })
                };
                if state.disk.as_ref().is_some_and(other) {
                    drop(state);
                    return self.close();
                }
                state.disk = found;
            }
            Told::Renamed(result) => {
                state.renaming = false;
                let old = state
                    .disk
                    .as_ref()
                    .map(|(_, part)| sticks::name(&part.volume));
                drop(state);
                if let Err(trouble) = result
                    && trouble != Trouble::Stopped
                {
                    let title = format!("“{}” wasn't renamed", old.unwrap_or_default());
                    self.tell(title, why(&trouble));
                }
                return self.show();
            }
        }
        drop(state);
        self.show();
    }

    // ---- What is shown

    fn show(&self) {
        let state = self.state.borrow();
        let window = self.window();
        window.set_renaming(state.renaming);
        window.set_applying(state.applying);
        if state.device.is_some() {
            if let Some((disk, part)) = &state.disk {
                self.show_disk(disk, part, state.renaming);
            }
            return;
        }
        let things = &state.things;
        let one = match &things[..] {
            [one] => Some(one),
            _ => None,
        };
        let title = match one {
            Some(one) => one.name().to_string_lossy().into_owned(),
            None => words::items(things.len() as u64),
        };
        window.set_heading(title.as_str().into());
        self.show_name(&title);
        window.set_several(one.is_none());
        window.set_renames(one.is_some_and(Thing::may_rename));
        let icon = one.map_or("layers", |one| {
            if one.is_link() {
                "link"
            } else {
                words::kind(one.name(), one.about.kind).0
            }
        });
        window.set_picture(icon.into());

        let rights = one.filter(|one| !one.is_link() && one.about.keeps_rights);
        let mut tabs = vec!["General"];
        tabs.extend(rights.map(|_| PERMISSIONS));
        tabs.extend(
            one.filter(|one| one.about.kind == Kind::File)
                .map(|_| CHECKSUMS),
        );
        if window.get_tabs().row_count() != tabs.len() {
            let tabs = tabs.iter().map(|tab| ui::Segment {
                text: (*tab).into(),
                ..Default::default()
            });
            window.set_tabs(ModelRc::new(VecModel::from(tabs.collect::<Vec<_>>())));
        }
        put(&self.facts, facts(&state, one));

        let all = |is: fn(&Thing) -> bool| things.iter().all(is);
        let any = |is: fn(&Thing) -> bool| things.iter().any(is);
        window.set_has_read_only(all(Thing::has_read_only));
        window.set_may_read_only(all(Thing::is_ours));
        window.set_read_only(all(Thing::is_read_only));
        window.set_some_read_only(any(Thing::is_read_only) && !all(Thing::is_read_only));
        // The top of a disk has no name to begin with a dot.
        window.set_has_hidden(things.iter().all(|one| one.path.file_name().is_some()));
        window.set_may_hide(all(Thing::may_rename));
        window.set_is_hidden(all(Thing::is_hidden));
        window.set_some_hidden(any(Thing::is_hidden) && !all(Thing::is_hidden));

        if let Some(one) = rights {
            let about = &one.about;
            let owners = vec![
                fact("Owner", who(about.owner, false)),
                fact("Group", who(about.group, true)),
            ];
            window.set_owners(ModelRc::new(VecModel::from(owners)));
            // Only root gives something to someone else.
            window.set_may_own(sudo::is_on());
            if !window.get_types_owner() {
                window.set_owner(who(about.owner, false).into());
                window.set_wrong_owner(false);
            }
            if !window.get_types_group() {
                window.set_group(who(about.group, true).into());
                window.set_wrong_group(false);
            }
            window.set_may_rights(one.is_ours());
            window.set_folder(about.kind == Kind::Folder);
            put(
                &self.rights,
                (0..9).map(|i| about.mode & (0o400 >> i) != 0).collect(),
            );
            window.set_looks(window.get_looks().wrapping_add(1));
            if !window.get_types_octal() {
                window.set_octal(format!("{:03o}", about.mode).into());
                window.set_wrong_octal(false);
            }
        }
        drop(state);
        self.show_sums();
    }

    /// Not over what someone is typing.
    fn show_name(&self, name: &str) {
        let window = self.window();
        if window.get_name() == window.get_last_name() {
            window.set_name(name.into());
        }
        window.set_last_name(name.into());
    }

    fn show_sums(&self) {
        let state = self.state.borrow();
        let sum = |name: &str, which: fn(&Sums) -> &String| match &state.sums {
            None => later(name, None),
            Some(Ok(sums)) => fact(name, which(sums).as_str()),
            Some(Err(fault)) => fact(name, fault.to_string()),
        };
        let mut sums = vec![
            sum("SHA-256", |sums| &sums.sha256),
            sum("SHA-1", |sums| &sums.sha1),
            sum("MD5", |sums| &sums.md5),
        ];
        // Once is enough.
        if matches!(state.sums, Some(Err(_))) {
            sums.truncate(1);
        }
        self.window().set_sums(ModelRc::new(VecModel::from(sums)));
    }

    fn show_disk(&self, disk: &Disk, part: &Part, renaming: bool) {
        let window = self.window();
        let volume = &part.volume;
        let title = if part.root {
            places::SYSTEM.to_owned()
        } else {
            sticks::name(volume)
        };
        window.set_heading(title.as_str().into());
        window.set_picture("hard-drive".into());
        let renames = may_rename(disk, part);
        window.set_renames(renames);
        // Without a name of its own, the field is empty.
        if !renaming {
            self.show_name(if renames { &volume.label } else { &title });
        }
        if let Some(used) = part.used {
            let bar = ui::Bar {
                name: "Used".into(),
                value: used as f32,
                text: words::size(used).into(),
            };
            window.set_bars(ModelRc::new(VecModel::from(vec![bar])));
            window.set_whole(part.size as f32);
            window.set_free(part.size.saturating_sub(used) as f32);
            window.set_free_text(words::size(part.size.saturating_sub(used)).into());
        } else {
            window.set_bars(ModelRc::default());
        }
        put(&self.facts, disk_facts(disk, part));
    }

    // ---- Checksums

    /// Only once someone looks at them: a large file takes a while.
    fn add_up(&self) {
        let window = self.window();
        let tab = window.get_tabs().row_data(window.get_tab() as usize);
        if tab.is_none_or(|tab| tab.text != CHECKSUMS) {
            return;
        }
        let mut state = self.state.borrow_mut();
        if std::mem::replace(&mut state.adds, true) {
            return;
        }
        let Some(one) = state.things.first() else {
            return;
        };
        let (path, control) = (one.path.clone(), self.control.clone());
        drop(state);
        self.away("sums", move || {
            Told::Sums(engine::sums(&path, &control, |_| {}))
        });
    }

    fn compare(&self) {
        let window = self.window();
        let state = self.state.borrow();
        let text = window.get_compare();
        let (words, matches) = match (typed_sum(&text), &state.sums) {
            _ if text.trim().is_empty() => ("", false),
            (None, _) => ("Not a checksum", false),
            (Some(sum), Some(Ok(sums))) if sum == sums.sha256 => ("SHA-256 matches", true),
            (Some(sum), Some(Ok(sums))) if sum == sums.sha1 => ("SHA-1 matches", true),
            (Some(sum), Some(Ok(sums))) if sum == sums.md5 => ("MD5 matches", true),
            (Some(sum), Some(Ok(_))) => match sum.len() {
                64 => ("SHA-256 doesn't match", false),
                40 => ("SHA-1 doesn't match", false),
                _ => ("MD5 doesn't match", false),
            },
            _ => ("", false),
        };
        window.set_compared(words.into());
        window.set_matches(matches);
    }

    // ---- Changing something

    fn check_name(&self) {
        let window = self.window();
        let state = self.state.borrow();
        let name = window.get_name();
        let wrong = match &state.disk {
            Some((_, part)) => bad_name(&name, &part.volume.kind),
            None if name.is_empty() => None,
            None => engine::check_name(name.as_str().as_ref())
                .err()
                .map(|fault| fault.to_string()),
        };
        window.set_wrong_name(wrong.unwrap_or_default().into());
    }

    fn rename(&self, name: &str) {
        self.check_name();
        let window = self.window();
        if window.get_wrong_name() != "" || window.get_last_name() == name {
            return;
        }
        let mut state = self.state.borrow_mut();
        if let Some((disk, part)) = state.disk.clone() {
            state.renaming = true;
            drop(state);
            self.show();
            let change = Change::Rename(part.volume.object.clone(), name.into());
            let worker = self.worker.clone();
            return self.away("rename", move || {
                Told::Renamed(worker.change(&disk, &change, &Watch::default()))
            });
        }
        let Some(one) = state.things.first_mut() else {
            return;
        };
        let done = sudo::rename(&one.path, name.as_ref());
        match done {
            Ok(_) => {
                one.path = one.path.with_file_name(name);
                window.set_last_name(name.into());
                drop(state);
                self.show();
            }
            Err(fault) => window.set_wrong_name(fault.to_string().into()),
        }
    }

    fn open_with(&self, i: usize) {
        let state = self.state.borrow();
        let Some(app) = state.openers.get(i) else {
            return;
        };
        let args = ["mime".to_owned(), state.kind.clone(), app.id.clone()];
        let name = app.name.clone();
        drop(state);
        if gio(args).is_none() {
            self.tell(format!("“{name}” wasn't chosen"), "It didn't work.".into());
        }
    }

    /// Does something to each of them, and tells once if anything didn't work.
    fn each(&self, mut change: impl FnMut(&mut Thing) -> Result<(), Fault>) {
        let mut wrong = None;
        for thing in &mut self.state.borrow_mut().things {
            if let Err(fault) = change(thing) {
                let name = thing.name().to_string_lossy().into_owned();
                wrong.get_or_insert((name, fault.to_string()));
            }
            // As it really is now.
            if let Ok(about) = sudo::about(&thing.path) {
                thing.about = about;
            }
        }
        if let Some((name, text)) = wrong {
            self.tell(format!("“{name}” wasn't changed"), text);
        }
        self.show();
    }

    fn set_read_only(&self, on: bool) {
        self.each(|thing| {
            if thing.is_read_only() == on {
                return Ok(());
            }
            if on {
                thing.wrote = thing.about.mode & engine::WRITE;
            }
            sudo::set_read_only(&thing.path, &thing.about, on, thing.wrote)
        });
    }

    fn set_hidden(&self, on: bool) {
        self.each(|thing| {
            if thing.is_hidden() == on {
                return Ok(());
            }
            let old = thing.name();
            let name = if on {
                let mut name = OsString::from(".");
                name.push(old);
                name
            } else {
                use std::os::unix::ffi::OsStrExt as _;
                let bytes = old.as_bytes();
                let dots = bytes.iter().take_while(|&&byte| byte == b'.').count();
                OsStr::from_bytes(&bytes[dots..]).to_owned()
            };
            sudo::rename(&thing.path, &name)?;
            thing.path = thing.path.with_file_name(name);
            Ok(())
        });
    }

    fn set_rights(&self, change: impl Fn(u32) -> u32) {
        self.each(|thing| sudo::set_rights(&thing.path, &thing.about, change(thing.about.mode)));
    }

    fn octal_typed(&self, text: &str) {
        let window = self.window();
        let mode = u32::from_str_radix(text.trim(), 8).ok();
        let mode = mode.filter(|_| (3..=4).contains(&text.trim().len()));
        window.set_wrong_octal(mode.is_none());
        let Some(mode) = mode else { return };
        let now = self.state.borrow().things.first().map(|one| one.about.mode);
        if now != Some(mode) {
            self.set_rights(|_| mode);
        }
    }

    fn ask_inside(&self) {
        let state = self.state.borrow();
        let Some(one) = state.things.first() else {
            return;
        };
        let name = one.name().to_string_lossy();
        let title = format!(
            "Change everything in “{name}” to {:03o}?",
            one.about.mode & engine::RIGHTS
        );
        let text = match state.count {
            Some((count, true)) => words::inside(&count),
            _ => String::new(),
        };
        let (path, about, control) = (one.path.clone(), one.about.clone(), self.control.clone());
        drop(state);
        self.ask(title, text, &["Cancel", "Change"], move |app| {
            app.change_inside(move || sudo::set_rights_inside(&path, &about, about.mode, &control));
        });
    }

    fn change_inside(&self, change: impl FnOnce() -> Result<u64, Fault> + Send + 'static) {
        self.state.borrow_mut().applying = true;
        self.show();
        self.away("inside", move || Told::Inside(change()));
    }

    fn ask_owner_inside(&self) {
        let state = self.state.borrow();
        let Some(one) = state.things.first() else {
            return;
        };
        let to = (one.about.owner, one.about.group);
        let title = format!(
            "Give everything in “{}” to {} and the group {}?",
            one.name().to_string_lossy(),
            who(to.0, false),
            who(to.1, true),
        );
        let text = match state.count {
            Some((count, true)) => words::inside(&count),
            _ => String::new(),
        };
        let (path, about, control) = (one.path.clone(), one.about.clone(), self.control.clone());
        drop(state);
        self.ask(title, text, &["Cancel", "Change"], move |app| {
            app.change_inside(move || sudo::set_owner(&path, &about, to, true, &control));
        });
    }

    // ---- The owner and the group

    /// The names that have this in them, those that begin with it first.
    fn find_people(&self, text: &str, group: bool) {
        let mut state = self.state.borrow_mut();
        let all = &mut state.people[usize::from(group)];
        if all.is_empty() {
            *all = everyone(group);
        }
        let names = all.iter().map(|(name, _)| name);
        let mut found: Vec<_> = names.filter(|name| name.contains(text)).collect();
        found.sort_by_key(|name| (!name.starts_with(text), name.len()));
        let found = found.into_iter().take(MOST_FOUND);
        let found: Vec<SharedString> = found.map(|name| name.into()).collect();
        let found = ModelRc::new(VecModel::from(found));
        match group {
            true => self.window().set_groups(found),
            false => self.window().set_people(found),
        }
    }

    fn owner_typed(&self, text: &str, group: bool) {
        let window = self.window();
        let text = text.trim();
        let state = self.state.borrow();
        let Some(one) = state.things.first() else {
            return;
        };
        let now = (one.about.owner, one.about.group);
        drop(state);
        let all = everyone(group);
        let found = all.iter().find(|(name, _)| name == text).map(|(_, id)| *id);
        // Also by the number.
        let number = |id: &u32| all.iter().any(|(_, one)| one == id);
        let id = found.or_else(|| text.parse().ok().filter(number));
        match group {
            true => window.set_wrong_group(id.is_none()),
            false => window.set_wrong_owner(id.is_none()),
        }
        let Some(id) = id else { return };
        let to = match group {
            true => (now.0, id),
            false => (id, now.1),
        };
        if to != now {
            self.each(|thing| {
                let control = Control::new();
                sudo::set_owner(&thing.path, &thing.about, to, false, &control).map(drop)
            });
        }
    }

    // ---- Questions

    fn ask(
        &self,
        title: String,
        text: String,
        buttons: &[&str],
        then: impl FnOnce(&Self) + 'static,
    ) {
        let last = buttons.len() - 1;
        let buttons = buttons.iter().enumerate();
        let buttons = buttons.map(|(i, word)| ui::DialogButton {
            text: (*word).into(),
            main: i == last,
            ..Default::default()
        });
        let question = ui::Question {
            title: title.into(),
            text: text.into(),
            buttons: ModelRc::new(VecModel::from(buttons.collect::<Vec<_>>())),
            ..Default::default()
        };
        let window = self.window();
        let ticket = window
            .global::<ui::Dialogs>()
            .invoke_ask(question, "".into());
        self.state.borrow_mut().asking = Some((ticket, Box::new(then)));
    }

    fn tell(&self, title: String, text: String) {
        self.ask(title, text, &["OK"], |_| {});
    }

    fn close(&self) {
        self.control.stop();
        // From here it may be in the middle of something.
        let me = self.me.clone();
        slint::Timer::single_shot(std::time::Duration::ZERO, move || {
            if let Some(app) = me.upgrade() {
                let _ = app.window().hide();
            }
        });
    }
}

fn facts(state: &State, one: Option<&Thing>) -> Vec<ui::Fact> {
    let mut facts = Vec::new();
    let things = &state.things;
    let folder = things.first().and_then(|one| one.path.parent());
    let kind = match one {
        Some(one) if one.is_link() => "Link".into(),
        Some(one) => {
            let kind = words::kind(one.name(), one.about.kind).1;
            // For what nobody knows, it says nothing.
            let known = !["", "application/octet-stream"].contains(&state.kind.as_str());
            let known = known && one.about.kind == Kind::File;
            if known {
                format!("{kind} ({})", state.kind)
            } else {
                kind
            }
        }
        None => words::kinds(things.iter().map(|one| (one.name(), one.about.kind))),
    };
    facts.push(fact("Kind", kind));
    if let Some(to) = one.and_then(|one| one.about.leads_to.as_ref()) {
        facts.push(fact("Leads to", to.to_string_lossy().as_ref()));
    }
    facts.extend(folder.map(|folder| fact("Folder", way(folder))));
    let folders = things.iter().any(|one| one.about.kind == Kind::Folder);
    match one {
        Some(one) if one.about.kind != Kind::Folder => {
            if !one.is_link() {
                facts.push(fact("Size", words::full_size(one.about.size)));
                facts.push(fact("Size on disk", words::full_size(one.about.on_disk)));
            }
        }
        _ => {
            // Numbers that still grow are better than none, but the last one says that it goes on.
            let count = state.count.map(|(count, _)| count);
            let done = state.count.is_some_and(|(_, done)| done);
            let on_disk = count.filter(|_| done);
            if folders {
                facts.push(later("Inside", count.map(|count| words::inside(&count))));
            }
            facts.push(later(
                "Size",
                count.map(|count| words::full_size(count.size)),
            ));
            let on_disk = on_disk.map(|count| words::full_size(count.on_disk));
            facts.push(later("Size on disk", on_disk));
        }
    }
    if let Some(Thing { about, .. }) = one {
        let made = about
            .created
            .map(|made| fact("Created", words::moment(made)));
        facts.extend(made);
        facts.push(fact("Changed", words::moment(about.changed)));
        // Looking into a folder, as Files does, isn't what anyone means by it.
        if about.kind == Kind::File {
            let opened = if about.opened_day {
                words::day(about.opened)
            } else {
                words::moment(about.opened)
            };
            facts.push(fact("Opened", opened));
        }
    }
    facts
}

fn may_rename(disk: &Disk, part: &Part) -> bool {
    let free = disk.hold == Hold::Free && !part.system && !part.volume.read_only;
    free && porcelain_disks::renames(&part.volume.kind)
}

fn disk_facts(disk: &Disk, part: &Part) -> Vec<ui::Fact> {
    let volume: &Volume = &part.volume;
    let mut facts = vec![
        fact("Format", words::format(volume)),
        fact("Size", words::full_size(part.size)),
        fact("Device", volume.device.as_str()),
    ];
    if !volume.id.is_empty() {
        facts.push(fact("UUID", volume.id.as_str()));
    }
    if let Is::Open(at) = &volume.state {
        facts.push(fact("Mounted at", at.to_string_lossy().as_ref()));
        let mounts = fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
        let options = mounted_with(&mounts, at);
        facts.extend(options.map(|options| fact("Mount options", options)));
        if let Ok(about) = rustix::fs::statvfs(at) {
            // Windows' formats have clusters, the others blocks.
            let clusters = ["vfat", "exfat", "ntfs"].contains(&volume.kind.as_str());
            let name = if clusters {
                "Cluster size"
            } else {
                "Block size"
            };
            facts.push(fact(name, words::block(about.f_frsize)));
        }
    }
    let model = disk.model.replace('_', " ");
    let name = format!("{} {}", disk.maker, model.trim());
    let bus = match disk.bus.as_str() {
        "" => String::new(),
        "sdio" => " (SD)".into(),
        bus => format!(" ({})", bus.to_uppercase()),
    };
    if !name.trim().is_empty() {
        facts.push(fact("Disk", format!("{}{bus}", name.trim())));
    }
    if !disk.serial.is_empty() {
        facts.push(fact("Serial number", disk.serial.as_str()));
    }
    facts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apps_that_open_it() {
        let text = "Default application for “image/jpeg”: imv.desktop\nRegistered applications:\n\
                    \timv.desktop\n\torg.gimp.GIMP.desktop\nRecommended applications:\n\tother.desktop\n";
        assert_eq!(openers(text), ["imv.desktop", "org.gimp.GIMP.desktop"]);
        assert!(
            openers("No default applications for “a/b”\nNo registered applications\n").is_empty()
        );
    }

    #[test]
    fn pasted_sums() {
        let sum = "9F2C41E07B6AD35580C1F4D2E93AB7741D0BE5C8";
        let line = format!("SHA1 (porcelain.iso) = {sum}\n");
        assert_eq!(typed_sum(&line), Some(sum.to_lowercase()));
        assert_eq!(typed_sum("9f2c41"), None);
    }

    #[test]
    fn mounts() {
        let text = "1 0 8:1 / /run/media/u/MY\\040DISK rw,nosuid,nodev,relatime shared:1 - exfat /dev/sda1 rw,uid=1000\n";
        let options = mounted_with(text, Path::new("/run/media/u/MY DISK"));
        assert_eq!(options.as_deref(), Some("rw, nosuid, nodev, relatime"));
        assert_eq!(mounted_with(text, Path::new("/")), None);
    }
}
