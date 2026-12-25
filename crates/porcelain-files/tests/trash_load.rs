//! Big things in the Trash, in the real window: how long all of it takes, and whether the window
//! ever waits. Too much for every time. To run one of them, in the box the other tests run in and
//! with `FILES_TEST_HOME` on the disk to try:
//! `cargo test --release -p porcelain-files --test trash_load -- --ignored --nocapture emptying`

mod common;

use std::fs;
use std::path::Path;
use std::thread::sleep;
use std::time::{Duration, Instant};

use common::{Desk, Screen};
use slint::Model as _;

fn number(name: &str, usual: usize) -> usize {
    std::env::var(name).map_or(usual, |n| n.parse().unwrap())
}

/// What a person would have thrown away: one folder with all of it, many folders, or each alone.
fn fill(trash: &Path, kind: &str, count: usize) {
    let (files, info) = (trash.join("files"), trash.join("info"));
    fs::create_dir_all(&files).unwrap();
    fs::create_dir_all(&info).unwrap();
    let note = |name: &str| {
        let text = format!("[Trash Info]\nPath=/tmp/{name}\nDeletionDate=2026-12-25T10:00:00\n");
        fs::write(info.join(format!("{name}.trashinfo")), text).unwrap();
    };
    match kind {
        "folder" => {
            note("Big");
            // As a project has them: many folders with some files each.
            for n in 0..count.div_ceil(1000) {
                let folder = files.join(format!("Big/{n}"));
                fs::create_dir_all(&folder).unwrap();
                (0..1000).for_each(|n| fs::write(folder.join(format!("f{n}")), "x").unwrap());
            }
        }
        "one" => {
            note("Big");
            fs::create_dir(files.join("Big")).unwrap();
            (0..count).for_each(|n| fs::write(files.join(format!("Big/f{n}")), "x").unwrap());
        }
        "folders" => {
            for n in 0..count / 2 {
                note(&format!("d{n}"));
                fs::create_dir(files.join(format!("d{n}"))).unwrap();
                fs::write(files.join(format!("d{n}/f")), "x").unwrap();
            }
        }
        "items" => {
            for n in 0..count {
                note(&format!("f{n}"));
                fs::write(files.join(format!("f{n}")), "x").unwrap();
            }
        }
        other => panic!("{other}?"),
    }
}

fn left(folder: &Path) -> usize {
    fs::read_dir(folder).map_or(0, |all| all.count())
}

/// Lets the window go on until this is so. Says how long that took, and how long the window
/// waited at most.
fn until(screen: &mut Screen, so: impl Fn(&Screen) -> bool) -> (Duration, Duration) {
    let start = Instant::now();
    let mut longest = Duration::ZERO;
    loop {
        let turn = Instant::now();
        screen.turn_once();
        longest = longest.max(turn.elapsed());
        if so(screen) {
            return (start.elapsed(), longest);
        }
        assert!(start.elapsed() < Duration::from_secs(300), "it never ends");
        sleep(Duration::from_millis(1));
    }
}

#[test]
#[ignore = "takes long"]
fn emptying() {
    let desk = Desk::new();
    let count = number("TRASH_COUNT", 100_000);
    let kinds = std::env::var("TRASH_KINDS").unwrap_or("folder one folders items".into());
    for kind in kinds.split(' ') {
        desk.clean_home();
        let trash = desk.home.join(".local/share/Trash");
        fill(&trash, kind, count);
        let by_rm = desk.home.join("rm");
        fill(&by_rm, kind, count);
        rustix::fs::sync();
        let start = Instant::now();
        let mut rm = std::process::Command::new("rm");
        assert!(rm.arg("-rf").arg(&by_rm).status().unwrap().success());
        let rm = start.elapsed();

        let mut screen = desk.open(&desk.home);
        let places = screen.ui().get_places();
        let at = places.iter().position(|place| place.text == "Trash");
        screen.ui().invoke_went(at.unwrap() as i32);
        let (shown, _) = until(&mut screen, |screen| {
            screen.ui().get_files().row_count() > 0
        });
        until(&mut screen, |screen| !screen.files.is_reading());
        let pressed = Instant::now();
        let mut longest = Duration::ZERO;
        for press in 0..number("TRASH_PRESSES", 1) {
            let turn = Instant::now();
            screen.ui().invoke_preview_acted();
            longest = longest.max(turn.elapsed());
            until(&mut screen, |screen| {
                press > 0 || screen.question().is_some()
            });
            if screen.question().is_some() {
                let turn = Instant::now();
                screen.answer("Empty the Trash?", "Delete");
                longest = longest.max(turn.elapsed());
            }
        }
        let (_, wait) = until(&mut screen, |screen| {
            screen.ui().get_files().row_count() == 0
        });
        let looks_empty = pressed.elapsed();
        longest = longest.max(wait);
        let bar = std::cell::RefCell::new(Vec::new());
        let gone = |screen: &Screen| {
            let works = screen.ui().get_works();
            bar.borrow_mut().extend(
                works
                    .row_data(0)
                    .map(|work| (pressed.elapsed().as_secs_f32(), work.value, work.under)),
            );
            works.row_count() == 0 && !screen.files.is_working() && left(&trash.join("files")) == 0
        };
        let (_, wait) = until(&mut screen, gone);
        longest = longest.max(wait);
        println!(
            "{kind}: rm -rf {rm:.2?}, shown {shown:.2?}, looks empty {looks_empty:.2?}, done {:.2?}, the window waited {longest:.0?} at most",
            pressed.elapsed()
        );
        let bar = bar.into_inner();
        for part in 1..5 {
            if let Some((at, value, under)) = bar.get(bar.len() * part / 5) {
                println!("  after {at:.1} s: {:.0} %, {under}", value * 100.);
            }
        }
        assert_eq!(left(&trash.join("info")), 0);
    }
}

/// Many things into the Trash, back with Undo, in again, and back from the Trash itself.
#[test]
#[ignore = "takes long"]
fn there_and_back() {
    let desk = Desk::new();
    let count = number("TRASH_COUNT", 100_000);
    let from = desk.folder("Many");
    (0..count).for_each(|n| fs::write(from.join(format!("f{n}")), "x").unwrap());
    let files = desk.home.join(".local/share/Trash/files");
    let mut screen = desk.open(&from);
    let step = |screen: &mut Screen, what: &str, act: &dyn Fn(&mut Screen), away: bool| {
        until(screen, |screen| {
            !screen.files.is_reading() && screen.ui().get_files().row_count() == count
        });
        let start = Instant::now();
        act(screen);
        let first = start.elapsed();
        let (_, wait) = until(screen, |screen| {
            let rows = screen.ui().get_files().row_count();
            // Counting what is on the disk holds the work up, so only at the end.
            if screen.files.is_working() {
                return false;
            }
            if away {
                (left(&from), left(&files)) == (0, count) && rows == 0
            } else {
                (left(&from), left(&files)) == (count, 0)
            }
        });
        println!(
            "{what}: {:.2?}, the window waited {:.0?} at most",
            start.elapsed(),
            wait.max(first)
        );
    };
    let choose_and = |screen: &mut Screen, key: slint::platform::Key| {
        screen.ctrl('a');
        screen.key(key);
    };
    use slint::platform::Key;
    step(
        &mut screen,
        "into the Trash",
        &|s| choose_and(s, Key::Delete),
        true,
    );
    let start = Instant::now();
    screen.ctrl('z');
    let (_, wait) = until(&mut screen, |screen| {
        !screen.files.is_working() && left(&from) == count
    });
    println!(
        "undone: {:.2?}, the window waited {wait:.0?} at most",
        start.elapsed()
    );
    step(
        &mut screen,
        "and again",
        &|s| choose_and(s, Key::Delete),
        true,
    );
    let places = screen.ui().get_places();
    let at = places.iter().position(|place| place.text == "Trash");
    screen.ui().invoke_went(at.unwrap() as i32);
    let put_back = |screen: &mut Screen| {
        screen.ctrl('a');
        screen.ui().invoke_preview_acted();
    };
    step(&mut screen, "put back", &put_back, false);
}
