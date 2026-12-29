//! The window that installs an app from a file, and the one that uninstalls it. The work is done by
//! `porcelain-apps`, a program of its own, so an app is whole or not there, whatever happens here.

use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::io::{BufRead as _, BufReader};
use std::os::fd::AsFd as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Context as _;
use porcelain_apps::list::{self, Known};
use porcelain_apps::look::{self, Heard};
use porcelain_apps::reader::About;
use porcelain_apps::step::{Step, Why};
use porcelain_apps::store::{Id, Store};
use porcelain_apps::system;
use porcelain_ui::config;
use rustix::event::{PollFd, PollFlags, poll};
use slint::ComponentHandle as _;

use crate::{openers, ui, words};

const APP_ID: &str = "porcelain-install";
/// What most packages need to say who they are. The window waits so long, so that its name doesn't
/// change right after it opened. Some take seconds.
const FIRST_LOOK: Duration = Duration::from_millis(400); // not a design value

/// Who does the work. In tests, someone else.
pub trait Worker: Send + Sync {
    fn look(
        &self,
        file: &Path,
        picture: &str,
        heard: &mut dyn FnMut(Heard) -> bool,
    ) -> anyhow::Result<()>;
    /// Runs `porcelain-apps` with these words. What it says goes there, always with an end.
    fn start(&self, words: &[OsString], say: Box<dyn FnMut(Step) + Send>) -> Box<dyn Job>;
    fn open(&self, entry: &str);
}

/// Work that goes on until it's done, or this is dropped.
pub trait Job {}

pub struct Apps;

struct Running(Option<Child>);

impl Job for Running {}

impl Drop for Running {
    fn drop(&mut self) {
        // Without its input it stops, and tidies up. We don't wait for that.
        if let Some(mut child) = self.0.take() {
            drop(child.stdin.take());
            thread::spawn(move || child.wait());
        }
    }
}

impl Worker for Apps {
    fn look(
        &self,
        file: &Path,
        picture: &str,
        heard: &mut dyn FnMut(Heard) -> bool,
    ) -> anyhow::Result<()> {
        look::look(file, picture, heard)
    }

    fn start(&self, words: &[OsString], mut say: Box<dyn FnMut(Step) + Send>) -> Box<dyn Job> {
        let child = Command::new(porcelain_room::program("porcelain-apps"))
            .args(words)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn();
        let mut child = match child {
            Ok(child) => child,
            Err(err) => {
                log::error!("no porcelain-apps: {err}");
                say(Step::Failed(Why::Other));
                return Box::new(Running(None));
            }
        };
        let said = child.stdout.take();
        thread::spawn(move || {
            let lines = said
                .into_iter()
                .flat_map(|said| BufReader::new(said).lines());
            for line in lines.map_while(Result::ok) {
                let Ok(step) = serde_json::from_str(&line) else {
                    continue;
                };
                let is_end = matches!(step, Step::Done | Step::Failed(_));
                say(step);
                if is_end {
                    return;
                }
            }
            say(Step::Failed(Why::Other));
        });
        Box::new(Running(Some(child)))
    }

    fn open(&self, entry: &str) {
        if !openers::start(&format!("{entry}.desktop"), &[]) {
            log::error!("{entry} doesn't open");
        }
    }
}

/// What a window is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Of {
    Install(PathBuf),
    Uninstall(Id),
}

/// What the window shows.
#[derive(Clone, Debug, PartialEq)]
enum Stage {
    Asks,
    /// It can't be: why, in a few words.
    Cant(&'static str),
    /// Not yet.
    Later,
    Installing,
    Installed,
    Failed(Why),
    AsksToUninstall,
    Uninstalling,
    CantUninstall,
}

enum Told {
    Heard(Heard),
    /// The file was looked through.
    Looked(bool),
    /// With the number of the try.
    Step(u32, Step),
}

struct State {
    stage: Stage,
    about: Option<About>,
    name: String,
    known: Option<Known>,
    /// Where the file is from, as a browser noted it.
    origin: Option<String>,
    bytes: u64,
    part: f32,
    got: Option<(u64, u64)>,
    job: Option<Box<dyn Job>>,
}

struct App {
    window: slint::Weak<ui::InstallWindow>,
    of: Of,
    worker: Arc<dyn Worker>,
    state: RefCell<State>,
    tell: Sender<Told>,
    told: Receiver<Told>,
    turn: Cell<u32>,
}

/// An open window.
pub struct Install {
    pub window: ui::InstallWindow,
    app: Rc<App>,
}

pub fn run(of: Of) -> anyhow::Result<()> {
    let install = open(of, Arc::new(Apps))?;
    slint::set_xdg_app_id(APP_ID)?;
    follow_settings(&install.window)?;
    install.window.run().context("the window stopped")
}

/// The window, not shown yet.
pub fn open(of: Of, worker: Arc<dyn Worker>) -> anyhow::Result<Install> {
    let window = ui::InstallWindow::new().context("can't open a window")?;
    connect_kit(&window);
    show_settings(&window);
    let (tell, told) = channel();
    let mut state = State {
        stage: Stage::Asks,
        about: None,
        name: String::new(),
        known: None,
        origin: None,
        bytes: 0,
        part: 0.,
        got: None,
        job: None,
    };
    let mut picture = None;
    match &of {
        Of::Install(file) => {
            let about = std::fs::metadata(file).context("it isn't there")?;
            state.bytes = about.len();
            state.origin = list::origin(file);
            state.name = file
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
        }
        Of::Uninstall(id) => {
            let store = Store::new()?;
            let app = store
                .load()?
                .find(id)
                .cloned()
                .context("it isn't installed")?;
            state.stage = Stage::AsksToUninstall;
            state.bytes = app.bytes + store.keeps(id);
            state.name = app.name;
            let is_picture = |file: &&PathBuf| file.extension().is_some_and(|e| e != "desktop");
            picture = app.files.iter().find(is_picture).cloned();
        }
    }
    let app = Rc::new(App {
        window: window.as_weak(),
        of,
        worker,
        state: RefCell::new(state),
        tell,
        told,
        turn: Cell::new(0),
    });
    connect(&window, &app);
    if let Some(picture) = picture {
        app.show_picture(&picture);
    }
    if let Of::Install(file) = &app.of {
        app.look(file)?;
        app.wait_for_name();
    }
    app.show();
    Ok(Install { window, app })
}

/// What the design kit draws by itself.
fn connect_kit(window: &ui::InstallWindow) {
    use ui::{Art, Theme};
    porcelain_kit::connect!(window);
}

fn show_settings(window: &ui::InstallWindow) {
    if let Some(appearance) = config::appearance() {
        crate::dress(window, appearance);
    }
}

/// The thread sleeps until the system says that something changed; nothing polls.
fn follow_settings(window: &ui::InstallWindow) -> anyhow::Result<()> {
    let settings = config::Watcher::new().context("can't watch the settings folder")?;
    let weak = window.as_weak();
    thread::spawn(move || {
        loop {
            match poll(&mut [PollFd::new(&settings.as_fd(), PollFlags::IN)], None) {
                Ok(_) => {}
                Err(rustix::io::Errno::INTR) => continue,
                Err(err) => return log::warn!("can't wait for changes: {err}"),
            }
            settings.drain();
            if weak
                .upgrade_in_event_loop(|window| show_settings(&window))
                .is_err()
            {
                return;
            }
        }
    });
    Ok(())
}

fn connect(window: &ui::InstallWindow, app: &Rc<App>) {
    macro_rules! on {
        ($callback:ident, $what:ident) => {
            let weak = Rc::downgrade(app);
            window.$callback(move || {
                if let Some(app) = weak.upgrade() {
                    app.$what();
                }
            });
        };
    }
    on!(on_main_clicked, main);
    on!(on_other_clicked, other);
    on!(on_left, leave);
    let weak = Rc::downgrade(app);
    window.on_news(move || {
        if let Some(app) = weak.upgrade() {
            while let Ok(told) = app.told.try_recv() {
                app.hear(told);
            }
            app.show();
        }
    });
}

/// Brings news from another thread into the window.
fn teller(
    tell: &Sender<Told>,
    window: &slint::Weak<ui::InstallWindow>,
) -> impl Fn(Told) -> bool + Send + 'static {
    let (tell, window) = (tell.clone(), window.clone());
    move |told| {
        tell.send(told).is_ok()
            && window
                .upgrade_in_event_loop(|window| window.invoke_news())
                .is_ok()
    }
}

impl App {
    fn look(&self, file: &Path) -> anyhow::Result<()> {
        let (file, worker) = (file.to_path_buf(), self.worker.clone());
        let say = teller(&self.tell, &self.window);
        thread::Builder::new().name("look".into()).spawn(move || {
            // Where the picture is may stand in our list, by the name that comes first.
            let mut hint = String::new();
            let mut has_picture = false;
            let mut hear = |heard: Heard| {
                match &heard {
                    Heard::About(about) => {
                        let known = list::find(about.kind, &about.package);
                        hint = known.map(|known| known.picture).unwrap_or_default();
                    }
                    Heard::Picture(..) => has_picture = true,
                    Heard::Apps(_) => {}
                }
                let is_about = matches!(heard, Heard::About(_));
                // Once more, then with the hint.
                say(Told::Heard(heard)) && !(is_about && !hint.is_empty())
            };
            let mut looked = worker.look(&file, "", &mut hear);
            if !hint.is_empty() {
                let place = std::mem::take(&mut hint);
                looked = worker.look(&file, &place, &mut |heard| match heard {
                    Heard::About(_) => true,
                    heard => say(Told::Heard(heard)),
                });
            }
            if let Err(err) = &looked {
                log::warn!("{}: {err:#}", file.display());
            }
            say(Told::Looked(looked.is_ok()));
        })?;
        Ok(())
    }

    /// Takes what comes in the first moment before there is a window.
    fn wait_for_name(&self) {
        let start = Instant::now();
        while !self.has_name() {
            let left = FIRST_LOOK.saturating_sub(start.elapsed());
            match self.told.recv_timeout(left) {
                Ok(told) => self.hear(told),
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    fn has_name(&self) -> bool {
        let state = self.state.borrow();
        state.known.is_some() || state.stage != Stage::Asks
    }

    fn hear(&self, told: Told) {
        match told {
            Told::Heard(Heard::About(about)) => self.state.borrow_mut().is(about),
            Told::Heard(Heard::Apps(apps)) => {
                let mut state = self.state.borrow_mut();
                if state.known.is_none()
                    && let Some(app) = apps.first().filter(|app| !app.name.is_empty())
                {
                    state.name.clone_from(&app.name);
                }
            }
            Told::Heard(Heard::Picture(ending, bytes)) => self.keep_picture(&ending, &bytes),
            Told::Looked(fine) => {
                let mut state = self.state.borrow_mut();
                if !fine && state.about.is_none() {
                    state.stage = Stage::Cant("The file is broken");
                }
            }
            Told::Step(turn, step) if turn == self.turn.get() => self.goes_on(step),
            Told::Step(..) => {}
        }
    }

    fn goes_on(&self, step: Step) {
        let mut state = self.state.borrow_mut();
        let removes = state.stage == Stage::Uninstalling;
        match step {
            Step::At(part) => state.part = part,
            Step::Got { now, all } => state.got = (now < all).then_some((now, all)),
            Step::Done if removes => {
                drop(state);
                self.leave();
            }
            Step::Done => {
                state.job = None;
                state.stage = Stage::Installed;
            }
            Step::Failed(why) => {
                state.job = None;
                state.stage = if removes {
                    Stage::CantUninstall
                } else {
                    Stage::Failed(why)
                };
            }
        }
    }

    /// The one that does what the window is for, or that is the safe one.
    fn main(&self) {
        let stage = self.state.borrow().stage.clone();
        match stage {
            Stage::Asks if !self.is_known() => self.leave(),
            Stage::Asks | Stage::Failed(_) => self.install(),
            Stage::Installed => {
                if let Some(entry) = self.entry() {
                    self.worker.open(&entry);
                }
                self.leave();
            }
            Stage::AsksToUninstall | Stage::CantUninstall => self.uninstall(),
            Stage::Cant(_) | Stage::Later => self.leave(),
            Stage::Installing | Stage::Uninstalling => {}
        }
    }

    fn other(&self) {
        let is_unknown = self.state.borrow().stage == Stage::Asks && !self.is_known();
        if is_unknown {
            self.install()
        } else {
            self.leave()
        }
    }

    /// Whatever still goes on ends with the window. Not the uninstalling, which has no way back.
    fn leave(&self) {
        let job = self.state.borrow_mut().job.take();
        drop(job);
        if let Some(window) = self.window.upgrade() {
            let _ = window.hide();
        }
    }

    fn install(&self) {
        let Of::Install(file) = &self.of else { return };
        self.start(Stage::Installing, &["install".into(), file.into()]);
    }

    fn uninstall(&self) {
        let Of::Uninstall(id) = &self.of else { return };
        self.start(
            Stage::Uninstalling,
            &["uninstall".into(), id.to_string().into()],
        );
    }

    fn start(&self, stage: Stage, words: &[OsString]) {
        let turn = self.turn.get() + 1;
        self.turn.set(turn);
        {
            let mut state = self.state.borrow_mut();
            (state.stage, state.part, state.got) = (stage, 0., None);
        }
        let say = teller(&self.tell, &self.window);
        let job = self.worker.start(
            words,
            Box::new(move |step| {
                let _ = say(Told::Step(turn, step));
            }),
        );
        self.state.borrow_mut().job = Some(job);
        self.show();
    }

    fn is_known(&self) -> bool {
        self.state.borrow().is_known()
    }

    /// What opens the app that is installed now.
    fn entry(&self) -> Option<String> {
        let id = self.state.borrow().id()?;
        Store::new().ok()?.load().ok()?.find(&id)?.opens.clone()
    }

    /// Our own place, that nobody else sees, and that is gone when the person logs out.
    fn keep_picture(&self, ending: &str, bytes: &[u8]) {
        let Some(folder) = std::env::var_os("XDG_RUNTIME_DIR") else {
            return;
        };
        let name = format!("porcelain-install-{}.{ending}", std::process::id());
        let file = Path::new(&folder).join(name);
        if std::fs::write(&file, bytes).is_ok() {
            self.show_picture(&file);
            let _ = std::fs::remove_file(&file);
        }
    }

    fn show_picture(&self, file: &Path) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let scale = window.window().scale_factor().max(MOST_SCALE);
        let picture = openers::picture(&file.to_string_lossy(), window.get_picture_size(), scale);
        if picture.size().width > 0 {
            window.set_picture(picture);
            window.set_has_picture(true);
        }
    }

    fn show(&self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let opens = self.state.borrow().stage == Stage::Installed && self.entry().is_some();
        let state = self.state.borrow();
        let name = &state.name;
        let is_known = state.is_known();
        let size = words::size(state.bytes);
        // The heading, the line under it, and the two buttons.
        let (heading, text, other, main) = match &state.stage {
            Stage::Asks => {
                let from = state.from();
                let text = from.map_or(size.clone(), |from| format!("From {from} · {size}"));
                let (other, main) = if is_known {
                    ("Cancel", "Install")
                } else {
                    ("Install anyway", "Cancel")
                };
                (format!("Install {name}?"), text, other, main)
            }
            Stage::Cant(why) => {
                let instead = state.known.as_ref().map_or("", |known| &known.instead);
                let text = if instead.is_empty() {
                    (*why).to_owned()
                } else {
                    format!("{instead} does the same")
                };
                (format!("{name} won’t work here"), text, "", "Close")
            }
            Stage::Later => (
                format!("{name} can’t be installed yet"),
                String::new(),
                "",
                "Close",
            ),
            Stage::Installing => {
                let text = state.got.map(|(now, all)| {
                    let megabytes = |bytes: u64| bytes.div_ceil(1_000_000);
                    format!("{} of {} MB", megabytes(now), megabytes(all))
                });
                (
                    format!("Installing {name}"),
                    text.unwrap_or_default(),
                    "Cancel",
                    "",
                )
            }
            Stage::Installed if opens => (
                format!("{name} is installed"),
                String::new(),
                "Done",
                "Open",
            ),
            Stage::Installed => (format!("{name} is installed"), String::new(), "", "Done"),
            Stage::Failed(why) => {
                let text = reason(*why).to_owned();
                (
                    format!("{name} couldn’t be installed"),
                    text,
                    "Close",
                    "Try again",
                )
            }
            Stage::AsksToUninstall => (format!("Uninstall {name}?"), size, "Cancel", "Uninstall"),
            Stage::Uninstalling => (format!("Uninstalling {name}"), String::new(), "", ""),
            Stage::CantUninstall => (
                format!("{name} couldn’t be uninstalled"),
                String::new(),
                "Close",
                "Try again",
            ),
        };
        let works = matches!(state.stage, Stage::Installing | Stage::Uninstalling);
        let warns = state.stage == Stage::Asks && !is_known;
        if window.get_heading() != heading.as_str() {
            window.invoke_begin_again();
        }
        window.set_heading(heading.into());
        window.set_text(text.into());
        window.set_warning(if warns { "Not a known app" } else { "" }.into());
        window.set_part(if works { state.part } else { -1. });
        window.set_other(other.into());
        window.set_main(main.into());
        window.set_red(state.stage == Stage::AsksToUninstall);
    }
}

/// Pictures are sharp on every screen.
const MOST_SCALE: f32 = 2.; // not a design value

fn reason(why: Why) -> &'static str {
    match why {
        Why::NoInternet => "No internet",
        Why::NoSpace => "The disk is full",
        Why::Unfit => "It needs something that isn’t available",
        Why::Machine => MACHINE,
        Why::Broken => "The file is broken",
        Why::Cancelled | Why::Other => "",
    }
}

const MACHINE: &str = "It’s for another kind of computer";

impl State {
    /// The package said who it is.
    fn is(&mut self, about: About) {
        self.known = list::find(about.kind, &about.package);
        self.name = match &self.known {
            Some(known) if !known.name.is_empty() => known.name.clone(),
            _ => about.package.clone(),
        };
        let needs = |what: fn(&Known) -> bool| self.known.as_ref().is_some_and(what);
        self.stage = if system::fits(about.kind, &about.machine).is_err() {
            Stage::Cant(MACHINE)
        } else if about.driver || needs(|known| known.driver) {
            Stage::Cant("It needs a driver")
        } else if needs(|known| known.system) {
            Stage::Later
        } else if self.is_there(&about) {
            Stage::Installed
        } else {
            Stage::Asks
        };
        self.about = Some(about);
    }

    /// Whether this very version is installed.
    fn is_there(&self, about: &About) -> bool {
        let id = Id {
            kind: about.kind,
            package: about.package.clone(),
        };
        let state = Store::new()
            .and_then(|store| store.load())
            .unwrap_or_default();
        state
            .find(&id)
            .is_some_and(|app| app.version == about.version)
    }

    fn id(&self) -> Option<Id> {
        self.about.as_ref().map(|about| Id {
            kind: about.kind,
            package: about.package.clone(),
        })
    }

    /// On our list, and really from its maker.
    fn is_known(&self) -> bool {
        let (Some(known), Some(origin)) = (&self.known, &self.origin) else {
            return false;
        };
        known.is_from(origin)
    }

    /// The maker's own address says more than that of a server for files.
    fn from(&self) -> Option<String> {
        let server = list::server(self.origin.as_deref()?)?;
        let known = self.known.as_ref().filter(|_| self.is_known());
        let its = known.and_then(|known| known.from.first()?.split('/').next());
        Some(its.map_or(server, str::to_owned))
    }
}

impl Install {
    /// For tests: what goes on.
    pub fn about(&self) -> String {
        let window = &self.window;
        format!(
            "“{}” “{}” “{}” {} [{}] [{}]{}",
            window.get_heading(),
            window.get_text(),
            window.get_warning(),
            window.get_part(),
            window.get_other(),
            window.get_main(),
            if self.app.state.borrow().job.is_some() {
                " works"
            } else {
                ""
            },
        )
    }
}
