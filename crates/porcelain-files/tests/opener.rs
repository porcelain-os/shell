//! "What should open it?", with small programs as the apps.

mod common;

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use common::{Desk, Screen};
use porcelain_files::film::fetch::{Shop, Step};
use slint::Model as _;
use slint::platform::Key;

fn question(screen: &Screen) -> (String, Vec<String>, bool) {
    let opening = screen.ui().get_opening();
    let apps = opening.apps.iter().map(Into::into).collect();
    (opening.title.into(), apps, opening.others)
}

#[track_caller]
fn asks(screen: &mut Screen, title: &str) -> Vec<String> {
    screen.until(&format!("it asks “{title}”"), |screen| {
        question(screen).0 == title
    });
    screen.wait(250);
    question(screen).1
}

fn open(screen: &mut Screen, name: &str) {
    let row = screen.row(name);
    screen.ui().invoke_opened(0, row as i32);
}

/// An app that only notes what it was given.
fn app(desk: &Desk, id: &str, name: &str, more: &str) {
    let note = desk.home.join(format!("{id}.note"));
    desk.file(
        &format!(".local/share/applications/{id}.desktop"),
        format!(
            "[Desktop Entry]\nType=Application\nName={name}\nExec=cp %f {}\n{more}\n",
            note.display()
        ),
    );
}

fn noted(desk: &Desk, id: &str) -> Option<String> {
    fs::read_to_string(desk.home.join(format!("{id}.note"))).ok()
}

#[test]
fn what_should_open_it() {
    let desk = Desk::new();
    // Nothing from this computer.
    // SAFETY: there is no other thread yet.
    unsafe { std::env::set_var("XDG_DATA_DIRS", desk.home.join("none")) };
    let mime = "/usr/share/mime";
    if !Path::new(mime).exists() {
        return eprintln!("this system knows no kinds of files");
    }
    std::os::unix::fs::symlink(mime, {
        desk.folder(".local/share");
        desk.home.join(".local/share/mime")
    })
    .unwrap();
    app(&desk, "paint", "Paint", "");
    app(&desk, "part", "Part of something", "NoDisplay=true");
    let folder = desk.folder("things");
    desk.file("things/ferry.mp4", "a film");
    desk.file("things/train.mp4", "another film");
    let mut screen = desk.open(&folder);

    // Nothing says that it opens this. Any app can be picked.
    open(&mut screen, "ferry.mp4");
    assert!(asks(&mut screen, "No app here opens “ferry.mp4”").is_empty());
    screen.ui().invoke_opener_answered(-1, false);
    let apps = asks(&mut screen, "What should open “ferry.mp4”?");
    assert_eq!(apps, ["Paint"]);
    assert_eq!(screen.ui().get_opening().always, "Always for MP4");
    assert!(!question(&screen).2);
    screen.key(Key::Escape);
    screen.wait(200);
    assert_eq!(noted(&desk, "paint"), None);

    // Two say so, and nobody said which one.
    app(&desk, "film", "Film", "MimeType=video/mp4;");
    app(&desk, "movie", "Movie", "MimeType=video/mp4;");
    desk.file(
        ".local/share/applications/mimeinfo.cache",
        "[MIME Cache]\nvideo/mp4=film.desktop;movie.desktop;\n",
    );
    open(&mut screen, "ferry.mp4");
    screen.until("both are there", |screen| question(screen).1.len() == 2);
    screen.wait(250);
    let (title, apps, others) = question(&screen);
    assert_eq!(title, "What should open “ferry.mp4”?");
    assert!(apps.contains(&"Film".into()) && apps.contains(&"Movie".into()) && others);
    if let Some(folder) = std::env::var_os("VIEWER_PICTURES") {
        screen.save(&Path::new(&folder).join("open-with.png"));
    }
    // Enter: the first one, from now on.
    screen.key(Key::Return);
    let first = if apps[0] == "Film" { "film" } else { "movie" };
    screen.until("it is opened", |_| {
        noted(&desk, first).as_deref() == Some("a film")
    });

    // It isn't asked again.
    open(&mut screen, "train.mp4");
    screen.until("it is opened", |_| {
        noted(&desk, first).as_deref() == Some("another film")
    });

    // The Viewer opens it from now on, but its decoder isn't there: it is asked for, and the video
    // opens once it is.
    fs::write(desk.home.join(".config/mimeapps.list"), "").unwrap();
    app(&desk, "porcelain-viewer", "Viewer", "MimeType=video/mp4;");
    desk.file(
        ".local/share/applications/mimeinfo.cache",
        "[MIME Cache]\nvideo/mp4=porcelain-viewer.desktop;\n",
    );
    for id in ["film", "movie"] {
        fs::remove_file(
            desk.home
                .join(format!(".local/share/applications/{id}.desktop")),
        )
        .unwrap();
    }
    screen.files.app.decoder_from(Arc::new(Quick::default()));
    open(&mut screen, "ferry.mp4");
    screen.until("it asks for the decoder", |screen| {
        screen.ui().get_getter_text() == "15 MB"
    });
    screen.wait(250);
    if let Some(folder) = std::env::var_os("VIEWER_PICTURES") {
        screen.save(&Path::new(&folder).join("decoder.png"));
    }
    assert_eq!(noted(&desk, "porcelain-viewer"), None);
    screen.key(Key::Return);
    screen.until("it is opened", |_| {
        noted(&desk, "porcelain-viewer").as_deref() == Some("a film")
    });
    // The keyboard is back with the files.
    screen.wait(250);
    open(&mut screen, "train.mp4");
    screen.until("it is opened at once", |_| {
        noted(&desk, "porcelain-viewer").as_deref() == Some("another film")
    });
}

/// Has the decoder right after it was asked for.
#[derive(Default)]
struct Quick(AtomicBool);

impl Shop for Quick {
    fn has_it(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
    fn size(&self) -> u64 {
        15_000_000
    }
    fn fetch(&self, _: &AtomicBool, say: &mut dyn FnMut(Step)) {
        say(Step::At(0.5));
        self.0.store(true, Ordering::Relaxed);
        say(Step::Done);
    }
    fn start(&self) -> Arc<dyn porcelain_video::Start> {
        unreachable!()
    }
}
