//! The Viewer's window for videos, with real keys and clicks, as far as it goes without a screen or
//! a sound card. FFmpeg is never a part of this repository. With it, videos are really played:
//!   PORCELAIN_VIDEO_DECODER=folder cargo test -p porcelain-files --test film
//! after `cargo build -p porcelain-video -p porcelain-video-nothing`. Without it, only the window
//! that asks for the decoder is tried.

mod common;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{Desk, Screen};
use porcelain_disks::{Trouble as DiskTrouble, Volume};
use porcelain_files::film::fetch::{Shop, Step, Why};
use porcelain_files::film::{Film, is_film, open};
use porcelain_files::properties::Of;
use porcelain_files::sticks::Keeper;
use porcelain_files::ui::GetterStep;
use porcelain_video::{Locked, Start};
use slint::ComponentHandle as _;
use slint::platform::Key;

type View = Screen<Film>;

/// Small, as the processor draws it here.
const SIZE: (f32, f32) = (520., 390.);

#[derive(Default)]
struct Asked(Mutex<Vec<String>>);

impl Keeper for Asked {
    fn show_terminal(&self, _: &Path) {
        unreachable!()
    }

    fn show_wallpapers(&self) {
        unreachable!()
    }

    fn mount(&self, _: &Volume) -> Result<PathBuf, DiskTrouble> {
        unreachable!()
    }
    fn eject(&self, _: &Volume) -> Result<(), DiskTrouble> {
        unreachable!()
    }
    fn show_disks(&self, _: Option<&str>, _: bool) {}
    fn show_folder(&self, folder: Option<&Path>) {
        self.0.lock().unwrap().push(format!("folder {folder:?}"));
    }
    fn show_properties(&self, of: Of) {
        self.0.lock().unwrap().push(format!("{of:?}"));
    }
}

/// Flathub as a test wants it: each fetch goes as the next of these says.
#[derive(Default)]
struct Stand {
    here: AtomicBool,
    goes: Mutex<Vec<Vec<Step>>>,
    stopped: AtomicBool,
}

impl Shop for Stand {
    fn has_it(&self) -> bool {
        self.here.load(Ordering::Relaxed)
    }
    fn size(&self) -> u64 {
        14_800_000
    }
    fn fetch(&self, stop: &AtomicBool, say: &mut dyn FnMut(Step)) {
        let steps = self.goes.lock().unwrap().remove(0);
        let ends = !matches!(steps.last(), Some(Step::At(_)));
        for step in steps {
            say(step);
            std::thread::sleep(Duration::from_millis(60));
        }
        while !ends && !stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(1));
        }
        self.stopped.store(!ends, Ordering::Relaxed);
    }
    fn start(&self) -> Arc<dyn Start> {
        let program = std::env::current_exe().unwrap();
        // Of /target/debug/..., wherever the test itself is in there.
        let built = program
            .ancestors()
            .map(|folder| folder.join("porcelain-video-decoder"))
            .find(|path| path.is_file());
        let built = built.unwrap_or_else(|| "/nothing".into());
        Arc::new(Locked {
            nothing: built.with_file_name("libporcelain_video_nothing.so"),
            program: built,
            decoder: decoder().unwrap_or_else(|| "/nothing".into()),
        })
    }
}

fn decoder() -> Option<PathBuf> {
    std::env::var_os("PORCELAIN_VIDEO_DECODER").map(Into::into)
}

fn clip(name: &str) -> PathBuf {
    let clips = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../porcelain-video/tests/clips"
    );
    Path::new(clips).join(name)
}

fn show(desk: &Desk, path: PathBuf, stand: Stand) -> (View, Arc<Stand>, Arc<Asked>) {
    let (asked, stand) = (Arc::new(Asked::default()), Arc::new(stand));
    let film = open(path, stand.clone(), asked.clone()).unwrap();
    (desk.show(film, SIZE, 1.), stand, asked)
}

fn plays(desk: &Desk, name: &str) -> (View, Arc<Asked>) {
    let stand = Stand::default();
    stand.here.store(true, Ordering::Relaxed);
    let (mut screen, _, asked) = show(desk, clip(name), stand);
    screen.until("a picture", |screen| screen.files.window.get_has_picture());
    (screen, asked)
}

fn save(screen: &mut View, name: &str) {
    if let Some(folder) = std::env::var_os("FILM_PICTURES") {
        screen.save(&PathBuf::from(folder).join(format!("{name}.png")));
    }
}

/// The color in the middle of the picture: each second of the clips has another one.
fn color(screen: &View) -> &'static str {
    let picture = screen.files.window.get_picture().to_rgba8().unwrap();
    let (wide, high) = (picture.width() as usize, picture.height() as usize);
    let p = picture.as_slice()[(high * 3 / 8) * wide + wide / 2];
    match (p.r > 140, p.g > 140, p.b > 140) {
        (true, true, true) => "white",
        (true, false, false) => "red",
        (false, true, false) => "green",
        (false, false, true) => "blue",
        _ => "other",
    }
}

fn asks_for_the_decoder(desk: &Desk) {
    let stand = Stand {
        goes: Mutex::new(vec![
            vec![Step::At(0.), Step::At(0.6), Step::Failed(Why::NoInternet)],
            vec![Step::At(0.2)],
        ]),
        ..Stand::default()
    };
    let path = desk.file("ferry.mp4", "");
    let (mut screen, stand, _) = show(desk, path, stand);
    let window = screen.files.window.clone_strong();
    assert_eq!(window.get_getter_step(), GetterStep::Asking);
    assert_eq!(window.get_getter_text(), "15 MB");
    screen.wait(300);
    save(&mut screen, "1-needed");
    screen.key(Key::Return);
    screen.until("9 of 15 MB", |screen| {
        screen.files.window.get_getter_text() == "9 of 15 MB"
    });
    save(&mut screen, "2-coming");
    screen.until("it failed", |screen| {
        screen.files.window.get_getter_step() == GetterStep::Failed
    });
    assert_eq!(window.get_getter_text(), "No internet");
    screen.wait(100);
    save(&mut screen, "3-failed");
    screen.key(Key::Return);
    screen.until("it tries again", |screen| {
        screen.files.window.get_getter_text() == "3 of 15 MB"
    });
    // Cancelled: the download stops, and so does the window.
    screen.key(Key::Escape);
    screen.until("it stopped", |_| stand.stopped.load(Ordering::Relaxed));
    assert!(!window.window().is_visible());
}

fn plays_once_it_came(desk: &Desk) {
    let stand = Stand {
        goes: Mutex::new(vec![vec![Step::At(0.9), Step::Done]]),
        ..Stand::default()
    };
    let (mut screen, ..) = show(desk, clip("h264.mp4"), stand);
    screen.wait(50);
    screen.key(Key::Return);
    screen.until("it plays", |screen| screen.files.window.get_playing());
    screen.until("a picture", |screen| screen.files.window.get_has_picture());
    screen.files.app.end();
}

fn is_played(desk: &Desk) {
    let (mut screen, asked) = plays(desk, "h264.mp4");
    let window = screen.files.window.clone_strong();
    assert_eq!(window.get_name(), "h264.mp4");
    assert!((window.get_long() - 4.).abs() < 0.1 && window.get_has_sound());
    assert_eq!(
        (window.get_picture_width(), window.get_picture_height()),
        SIZE
    );
    assert_eq!(color(&screen), "red");
    // As fast as it should.
    let start = std::time::Instant::now();
    screen.until("the second second", |screen| color(screen) == "green");
    let took = start.elapsed().as_secs_f64();
    assert!((0.5..1.2).contains(&took), "after {took} s");
    assert!(
        (0.95..1.2).contains(&window.get_at()),
        "{}",
        window.get_at()
    );
    screen.move_to(260., 200.);
    screen.wait(300);
    save(&mut screen, "4-plays");

    // Space stops it, and it stands still.
    screen.write(" ");
    screen.wait(100);
    let at = window.get_at();
    assert!(!window.get_playing() && window.get_pill_shown());
    screen.wait(400);
    assert_eq!(window.get_at(), at);
    save(&mut screen, "5-stopped");
    // Along the line, still standing.
    screen.key(Key::Home);
    screen.until("the start", |screen| color(screen) == "red");
    screen.key(Key::RightArrow);
    screen.until("the end", |screen| color(screen) == "white");
    // It is about in the middle of the line, between the two times.
    let pill = window.get_pill_x() + window.get_pill_width() / 2.;
    let down = window.get_pill_y() + window.get_pill_height() / 2.;
    screen.click((pill - 20., down));
    screen.until("the middle", |screen| {
        matches!(color(screen), "green" | "blue")
    });
    let at = window.get_at();
    assert!((1.2..2.6).contains(&at) && !window.get_playing(), "at {at}");

    // To the end, and once more from the start. The line goes along, also after it was used.
    screen.key(Key::RightArrow);
    screen.write(" ");
    screen.until("it is over", |screen| {
        !screen.files.window.get_playing() && screen.files.window.get_at() > 3.9
    });
    screen.wait(50);
    assert!(window.get_line_at() > 0.95, "{}", window.get_line_at());
    screen.write(" ");
    screen.until("it begins again", |screen| {
        screen.files.window.get_playing() && color(screen) == "red"
    });
    screen.write("m");
    assert!(window.get_quiet());
    // The buttons go away while it plays.
    screen.move_to(200., 60.);
    screen.wait(2600);
    assert!(!window.get_pill_shown());
    // A click on the picture stops it, too.
    screen.click((200., 60.));
    screen.wait(50);
    assert!(!window.get_playing());

    screen.write("f");
    screen.wait(50);
    assert!(window.get_whole());
    screen.key(Key::Escape);
    assert!(!window.get_whole());
    screen.right_click((100., 100.));
    screen.wait(300);
    save(&mut screen, "6-menu");
    screen.key(Key::Escape);
    screen.wait(200);
    screen.click((200., 60.));
    screen.wait(100);
    drop(window);
    screen.files.app.end();
    assert!(asked.0.lock().unwrap().is_empty());
}

fn other_shapes(desk: &Desk) {
    // Held upright, and bright.
    let (screen, _) = plays(desk, "turned.mp4");
    let window = screen.files.window.clone_strong();
    let shape = window.get_picture_width() / window.get_picture_height();
    assert!((shape - 0.75).abs() < 0.01, "{shape}");
    screen.files.app.end();
    let (screen, _) = plays(desk, "hlg.mov");
    assert_eq!(color(&screen), "red");
    screen.files.app.end();

    let stand = Stand::default();
    stand.here.store(true, Ordering::Relaxed);
    let (mut screen, ..) = show(desk, clip("short.mp4"), stand);
    screen.until("it says so", |screen| {
        screen.files.window.get_state_title() == "This video can't be read"
    });
    screen.wait(100);
    save(&mut screen, "7-broken");
}

fn what_is_a_video(desk: &Desk) {
    assert!(is_film(&desk.file("a.MKV", "")) && !is_film(&desk.file("a.png", "")));
    assert!(!is_film(
        &desk.file("a.ts", "export const a = 1;\n".repeat(40))
    ));
    let mut stream = vec![0; 376];
    (stream[0], stream[188]) = (0x47, 0x47);
    assert!(is_film(&desk.file("b.ts", stream)));
}

/// One after the other: there is only one set of settings.
#[test]
fn videos() {
    let desk = Desk::new();
    what_is_a_video(&desk);
    asks_for_the_decoder(&desk);
    if decoder().is_some() {
        plays_once_it_came(&desk);
        is_played(&desk);
        other_shapes(&desk);
    }
}
