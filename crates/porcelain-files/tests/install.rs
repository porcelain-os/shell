//! The windows that install and uninstall apps, driven like a person does it. The work itself is
//! tested where it's done, in `porcelain/test-apps.sh`. Pictures: `FILES_PICTURES=folder cargo test
//! --test install -- --ignored`.

mod common;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use common::{Desk, Screen};
use porcelain_apps::look::Heard;
use porcelain_apps::reader::{About, App, Kind};
use porcelain_apps::step::{Step, Why};
use porcelain_apps::store::{Id, Installed, State, Store};
use porcelain_files::install::{Install, Job, Of, Worker, open};
use porcelain_files::ui;
use slint::ComponentHandle as _;
use slint::platform::Key;

type Say = Box<dyn FnMut(Step) + Send>;

/// Says what a test wants to hear.
#[derive(Default)]
struct Told {
    finds: Vec<Heard>,
    started: Mutex<Vec<String>>,
    say: Mutex<Option<Say>>,
    dropped: Arc<Mutex<u32>>,
    opened: Mutex<Vec<String>>,
}

struct Work(Arc<Mutex<u32>>);

impl Job for Work {}

impl Drop for Work {
    fn drop(&mut self) {
        *self.0.lock().unwrap() += 1;
    }
}

impl Worker for Told {
    fn look(&self, _: &Path, _: &str, heard: &mut dyn FnMut(Heard) -> bool) -> anyhow::Result<()> {
        anyhow::ensure!(!self.finds.is_empty(), "broken");
        self.finds.iter().cloned().all(heard);
        Ok(())
    }

    fn start(&self, words: &[OsString], say: Say) -> Box<dyn Job> {
        let words: Vec<_> = words.iter().map(|word| word.to_string_lossy()).collect();
        self.started.lock().unwrap().push(words.join(" "));
        *self.say.lock().unwrap() = Some(say);
        Box::new(Work(self.dropped.clone()))
    }

    fn open(&self, entry: &str) {
        self.opened.lock().unwrap().push(entry.into());
    }
}

impl Told {
    fn new(machine: &str, driver: bool) -> Arc<Self> {
        let about = About {
            kind: Kind::Debian,
            package: "timelapse-studio".into(),
            version: "2.1".into(),
            machine: machine.into(),
            driver,
        };
        let app = App {
            id: "timelapse".into(),
            name: "Timelapse Studio".into(),
            icon: "timelapse".into(),
        };
        let mut picture = Vec::new();
        let blue = image::RgbaImage::from_pixel(64, 64, image::Rgba([80, 90, 240, 255]));
        let mut to = std::io::Cursor::new(&mut picture);
        blue.write_to(&mut to, image::ImageFormat::Png).unwrap();
        Arc::new(Self {
            finds: vec![
                Heard::About(about),
                Heard::Apps(vec![app]),
                Heard::Picture("png".into(), picture),
            ],
            ..Self::default()
        })
    }

    fn say(&self, step: Step) {
        self.say.lock().unwrap().as_mut().unwrap()(step);
    }

    fn started(&self) -> Vec<String> {
        self.started.lock().unwrap().clone()
    }
}

type Window = Screen<Install>;

fn show(desk: &Desk, of: Of, told: &Arc<Told>, scale: f32) -> Window {
    let install = open(of, told.clone()).unwrap();
    let high = install.window.get_wanted_height();
    desk.show(install, (348., high), scale)
}

fn file(desk: &Desk) -> PathBuf {
    desk.file("Downloads/timelapse.deb", vec![0; 24_000_000])
}

/// Its heading, the line under it, the warning, and its two buttons.
fn says(screen: &Window) -> [String; 5] {
    let window = &screen.files.window;
    [
        window.get_heading(),
        window.get_text(),
        window.get_warning(),
        window.get_other(),
        window.get_main(),
    ]
    .map(Into::into)
}

fn until(screen: &mut Window, heading: &str) {
    screen.until(heading, |screen| says(screen)[0] == heading);
}

fn is_open(screen: &Window) -> bool {
    screen.files.window.window().is_visible()
}

#[test]
fn everything() {
    let desk = Desk::new();
    // SAFETY: no other thread reads it now.
    unsafe { std::env::set_var("XDG_RUNTIME_DIR", &desk.home) };
    installs(&desk);
    cancels(&desk);
    fails(&desk);
    refuses(&desk);
    uninstalls(&desk);
}

fn installs(desk: &Desk) {
    let told = Told::new("all", false);
    let mut screen = show(desk, Of::Install(file(desk)), &told, 1.);
    let asks = [
        "Install Timelapse Studio?",
        "24 MB",
        "Not a known app",
        "Install anyway",
        "Cancel",
    ];
    assert_eq!(says(&screen), asks);
    screen.until("the picture", |s| s.files.window.get_has_picture());
    // Tab, once, is the first button: it installs, though Enter alone doesn't.
    screen.key(Key::Tab);
    screen.key(Key::Return);
    let path = desk.home.join("Downloads/timelapse.deb");
    assert_eq!(told.started(), [format!("install {}", path.display())]);
    assert_eq!(says(&screen)[0], "Installing Timelapse Studio");
    told.say(Step::At(0.25));
    told.say(Step::Got {
        now: 41_000_000,
        all: 98_000_000,
    });
    screen.until("how far", |s| says(s)[1] == "41 of 98 MB");
    assert_eq!(screen.files.window.get_part(), 0.25);
    is_installed(desk);
    told.say(Step::Done);
    until(&mut screen, "Timelapse Studio is installed");
    assert_eq!(says(&screen)[3..], ["Done", "Open"]);
    screen.key(Key::Return);
    assert_eq!(*told.opened.lock().unwrap(), ["timelapse"]);
    assert!(!is_open(&screen));

    // The same file again.
    let screen = show(desk, Of::Install(path), &told, 1.);
    assert_eq!(says(&screen)[0], "Timelapse Studio is installed");
}

fn is_installed(desk: &Desk) {
    let picture = desk.file("p.svg", "<svg xmlns='http://www.w3.org/2000/svg'/>");
    let app = Installed {
        id: Id::read("debian/timelapse-studio").unwrap(),
        name: "Timelapse Studio".into(),
        version: "2.1".into(),
        bytes: 814_000_000,
        files: vec![picture],
        opens: Some("timelapse".into()),
        newest: String::new(),
    };
    Store::new()
        .unwrap()
        .save(&State { apps: vec![app] })
        .unwrap();
}

fn cancels(desk: &Desk) {
    desk.clean_home();
    // Enter is the safe button for an app nobody knows.
    let told = Told::new("all", false);
    let mut screen = show(desk, Of::Install(file(desk)), &told, 1.);
    screen.key(Key::Return);
    assert!(!is_open(&screen) && told.started().is_empty());

    let mut screen = show(desk, Of::Install(file(desk)), &told, 1.);
    screen.key(Key::Tab);
    screen.key(Key::Return);
    assert_eq!(says(&screen)[3..], ["Cancel", ""]);
    screen.key(Key::Escape);
    assert!(!is_open(&screen));
    assert_eq!(
        *told.dropped.lock().unwrap(),
        1,
        "the work was told to stop"
    );
}

fn fails(desk: &Desk) {
    let told = Told::new("all", false);
    let mut screen = show(desk, Of::Install(file(desk)), &told, 1.);
    screen.key(Key::Tab);
    screen.key(Key::Return);
    told.say(Step::Failed(Why::NoInternet));
    until(&mut screen, "Timelapse Studio couldn’t be installed");
    assert_eq!(
        says(&screen)[1..],
        ["No internet", "", "Close", "Try again"]
    );
    screen.key(Key::Return);
    assert_eq!(told.started().len(), 2);
    // What the first try still says is about nothing anymore.
    assert_eq!(says(&screen)[0], "Installing Timelapse Studio");
}

fn refuses(desk: &Desk) {
    let of = || Of::Install(file(desk));
    let screen = show(desk, of(), &Told::new("s390x", false), 1.);
    let expected = [
        "Timelapse Studio won’t work here",
        "It’s for another kind of computer",
        "",
        "",
        "Close",
    ];
    // The name comes right after, so it isn't there yet.
    assert_eq!(says(&screen)[1..], expected[1..]);
    let screen = show(desk, of(), &Told::new("all", true), 1.);
    assert_eq!(says(&screen)[1], "It needs a driver");
    let mut screen = show(desk, of(), &Arc::default(), 1.);
    screen.until("it's broken", |s| says(s)[1] == "The file is broken");
    assert_eq!(says(&screen)[0], "timelapse.deb won’t work here");
}

fn uninstalls(desk: &Desk) {
    is_installed(desk);
    let told = Told::new("all", false);
    let id = Id::read("debian/timelapse-studio").unwrap();
    let mut screen = show(desk, Of::Uninstall(id), &told, 1.);
    let asks = [
        "Uninstall Timelapse Studio?",
        "814 MB",
        "",
        "Cancel",
        "Uninstall",
    ];
    assert_eq!(says(&screen), asks);
    screen.key(Key::Return);
    assert!(
        told.started().is_empty(),
        "Enter never does what can't be undone"
    );
    screen.key(Key::Tab);
    screen.key(Key::Tab);
    screen.key(Key::Return);
    assert_eq!(told.started(), ["uninstall debian/timelapse-studio"]);
    told.say(Step::Done);
    screen.until("it closes", |screen| !is_open(screen));
}

#[test]
#[ignore = "only makes pictures"]
fn pictures() {
    let Some(folder) = std::env::var_os("FILES_PICTURES").map(PathBuf::from) else {
        return;
    };
    let desk = Desk::new();
    // SAFETY: no other thread reads it now.
    unsafe { std::env::set_var("XDG_RUNTIME_DIR", &desk.home) };
    for dark in [false, true] {
        let name = |what: &str| folder.join(format!("install-{what}-{dark}.png"));
        let told = Told::new("all", false);
        let mut screen = show(&desk, Of::Install(file(&desk)), &told, 2.);
        let theme = |screen: &Window| screen.files.window.global::<ui::Theme>().set_dark(dark);
        theme(&screen);
        screen.wait(300);
        screen.save(&name("asks"));
        screen.key(Key::Tab);
        screen.key(Key::Return);
        told.say(Step::At(0.42));
        screen.wait(600);
        screen.save(&name("comes"));
    }
}
