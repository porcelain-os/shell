//! The desktop, driven like a person does it. One test, as Slint lives on one thread.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use common::{Desk, Screen};
use porcelain_disks::{Trouble, Volume};
use porcelain_files::properties::Of;
use porcelain_files::sticks::Keeper;
use porcelain_files::ui;
use porcelain_theme::desk;
use slint::platform::Key;
use slint::{ComponentHandle as _, Model as _};

/// As many fit into a column at this size.
const SIZE: (f32, f32) = (1280., 800.);
const DOWN: usize = 6;

/// The middle of the file with this number.
fn at(index: usize) -> (f32, f32) {
    let across = desk::LEFT + (desk::ITEM_WIDTH + desk::GAP) * (index / DOWN) as f64;
    let down = desk::TOP + (desk::ITEM_HEIGHT + desk::GAP) * (index % DOWN) as f64;
    (
        (across + desk::ITEM_WIDTH / 2.) as f32,
        (down + desk::ITEM_HEIGHT / 2.) as f32,
    )
}

/// Remembers which windows were asked for.
#[derive(Default)]
struct Asked(Mutex<Vec<String>>);

impl Asked {
    fn note(&self, what: String) {
        self.0.lock().unwrap().push(what);
    }

    fn take(&self) -> Vec<String> {
        std::mem::take(&mut self.0.lock().unwrap())
    }
}

impl Keeper for Asked {
    fn mount(&self, _: &Volume) -> Result<PathBuf, Trouble> {
        unreachable!()
    }

    fn eject(&self, _: &Volume) -> Result<(), Trouble> {
        unreachable!()
    }

    fn show_disks(&self, _: Option<&str>, _: bool) {
        unreachable!()
    }

    fn show_folder(&self, folder: Option<&Path>) {
        self.note(format!("folder {}", folder.unwrap().display()));
    }

    fn show_properties(&self, of: Of) {
        let Of::Things(paths) = of else {
            unreachable!()
        };
        self.note(format!("properties of {}", paths.len()));
    }

    fn show_terminal(&self, folder: &Path) {
        self.note(format!("terminal {}", folder.display()));
    }

    fn show_wallpapers(&self) {
        self.note("wallpapers".into());
    }
}

fn open(desk: &Desk) -> (Screen, Arc<Asked>) {
    let files = porcelain_files::open_desktop(desk.folder("Desktop")).unwrap();
    let asked = Arc::<Asked>::default();
    files.sticks_are(asked.clone(), Vec::new());
    (desk.show(files, SIZE, 1.), asked)
}

fn menu(screen: &Screen) -> Vec<String> {
    let menus = screen.ui().global::<ui::Menus>();
    assert!(menus.get_open(), "no menu");
    let items = menus.get_items();
    items
        .iter()
        .filter(|item| !item.line)
        .map(|item| item.text.into())
        .collect()
}

#[track_caller]
fn pick(screen: &mut Screen, name: &str, inside: i32) {
    let menus = screen.ui().global::<ui::Menus>();
    let at = menus.get_items().iter().position(|item| item.text == name);
    let at = at.unwrap_or_else(|| panic!("no “{name}”"));
    menus.invoke_pick(at as i32, inside);
    screen.turn();
}

fn there(path: impl AsRef<Path>) -> bool {
    fs::symlink_metadata(path).is_ok()
}

#[test]
fn the_desktop() {
    let desk = Desk::new();
    for step in [mouse, keys, menus, order, alone] {
        desk.clean_home();
        step(&desk);
    }
}

fn mouse(desk: &Desk) {
    for name in ["a", "b", "c", "d", "e", "f", "g"] {
        desk.file(&format!("Desktop/{name}.txt"), name);
    }
    desk.file("Desktop/Into/x.txt", "x");
    let (mut screen, asked) = open(desk);
    assert_eq!(screen.names()[..2], ["Into", "a.txt"]);
    // The first of the second column.
    screen.click(at(6));
    assert_eq!(screen.chosen(), ["f.txt"]);
    // Between them is the desktop: it lets go of all.
    screen.click((500., 400.));
    assert!(screen.chosen().is_empty());
    // A box takes what it touches, in both columns.
    let far = (at(6).0 + 60., at(6).1);
    screen.drag((at(5).0 + 50., at(5).1 + 53.), far);
    assert_eq!(screen.chosen(), ["f.txt", "g.txt"]);
    screen.click(at(1));
    screen.drag((at(1).0, at(1).1 + 54.), (60., at(3).1));
    assert_eq!(screen.chosen(), ["b.txt", "c.txt"]);
    // Dragged into the folder, both.
    screen.drag(at(2), at(0));
    screen.until("they moved", |screen| screen.names().len() == 6);
    assert!(there(desk.home.join("Desktop/Into/b.txt")));
    assert!(there(desk.home.join("Desktop/Into/c.txt")));
    // To another place on the desktop is nowhere.
    screen.drag(at(1), (600., 500.));
    screen.wait(50);
    assert_eq!(screen.names().len(), 6);
    // A folder opens a window of Files, and the desktop stays.
    screen.click(at(0));
    screen.click(at(0));
    screen.turn();
    let into = desk.home.join("Desktop/Into");
    assert_eq!(asked.take(), [format!("folder {}", into.display())]);
    assert_eq!(screen.names().len(), 6);
}

fn keys(desk: &Desk) {
    for name in ["a", "b", "c", "d", "e", "f", "g", "h"] {
        desk.file(&format!("Desktop/{name}.txt"), name);
    }
    let (mut screen, asked) = open(desk);
    screen.key(Key::DownArrow);
    assert_eq!(screen.chosen(), ["a.txt"]);
    screen.key(Key::DownArrow);
    screen.key(Key::RightArrow);
    assert_eq!(screen.chosen(), ["h.txt"]);
    screen.key(Key::LeftArrow);
    screen.key(Key::LeftArrow);
    assert_eq!(screen.chosen(), ["b.txt"]);
    screen.with(&[Key::Shift], Key::DownArrow);
    assert_eq!(screen.chosen(), ["b.txt", "c.txt"]);
    screen.ctrl('a');
    assert_eq!(screen.chosen().len(), 8);
    screen.key(Key::Escape);
    assert!(screen.chosen().is_empty());
    screen.write("d");
    assert_eq!(screen.chosen(), ["d.txt"]);
    screen.key(Key::F2);
    screen.answer_with("Rename", "Rename", Some("z.txt"));
    screen.until("the new name", |screen| screen.chosen() == ["z.txt"]);
    screen.key(Key::Delete);
    screen.until("it's gone", |screen| screen.names().len() == 7);
    screen.ctrl('z');
    screen.until("it's back", |screen| screen.names().len() == 8);
    screen.with(&[Key::Alt], Key::Return);
    assert_eq!(asked.take().len(), 1);
    // What leads elsewhere in a window does nothing here.
    screen.key(Key::Backspace);
    screen.with(&[Key::Alt], Key::UpArrow);
    screen.ctrl('w');
    screen.ctrl('2');
    screen.ctrl('l');
    screen.ctrl('h');
    screen.turn();
    assert_eq!(screen.names().len(), 8);
    assert_eq!(screen.ui().get_view(), 0);
    assert!(!screen.ui().get_types_path());
}

fn menus(desk: &Desk) {
    desk.file("Desktop/a.txt", "a");
    let (mut screen, asked) = open(desk);
    let empty = (700., 300.);
    screen.right_click(empty);
    let all = [
        "New folder",
        "Sort by",
        "Icon size",
        "Change wallpaper",
        "Open in Terminal",
    ];
    assert_eq!(menu(&screen), all);
    // What shows it over the windows knows where it is.
    screen.wait(300);
    let over = screen.ui().get_over_menu();
    assert_eq!((over.x, over.y, over.shown), (empty.0, empty.1, 1.));
    assert_eq!(screen.ui().get_over_question().shown, 0.);
    pick(&mut screen, "Change wallpaper", -1);
    screen.wait(300);
    assert_eq!(screen.ui().get_over_menu().shown, 0.);
    screen.right_click(empty);
    pick(&mut screen, "Open in Terminal", -1);
    let folder = desk.home.join("Desktop");
    let terminal = format!("terminal {}", folder.display());
    assert_eq!(asked.take(), ["wallpapers".to_owned(), terminal]);
    screen.right_click(at(0));
    assert_eq!(screen.chosen(), ["a.txt"]);
    pick(&mut screen, "Copy", -1);
    screen.right_click(empty);
    assert_eq!(menu(&screen)[1], "Paste");
    pick(&mut screen, "New folder", -1);
    screen.answer_with("New folder", "Create", Some("Stuff"));
    screen.until("the folder", |screen| screen.chosen() == ["Stuff"]);
}

fn order(desk: &Desk) {
    desk.file("Desktop/a.txt", "1");
    desk.file("Desktop/b.txt", "333");
    desk.file("Desktop/c.txt", "22");
    let (mut screen, _) = open(desk);
    assert_eq!(screen.names(), ["a.txt", "b.txt", "c.txt"]);
    screen.right_click((700., 300.));
    pick(&mut screen, "Sort by", 2);
    screen.until("the largest first", |screen| {
        screen.names() == ["b.txt", "c.txt", "a.txt"]
    });
    drop(screen);
    // It stays so, and isn't how Files sorts.
    let (screen, _) = open(desk);
    assert_eq!(screen.names(), ["b.txt", "c.txt", "a.txt"]);
    drop(screen);
    let screen = desk.open(&desk.home.join("Desktop"));
    assert_eq!(screen.names(), ["a.txt", "b.txt", "c.txt"]);
    assert_eq!(screen.ui().get_view(), 0);
    assert!(screen.ui().get_preview());
}

/// Nothing moves while nothing happens, and the folder comes back if someone deletes it.
fn alone(desk: &Desk) {
    desk.file("Desktop/a.txt", "a");
    let (mut screen, _) = open(desk);
    screen.wait(700);
    let drawn = (0..60).filter(|_| {
        std::thread::sleep(std::time::Duration::from_millis(5));
        screen.turn()
    });
    assert_eq!(drawn.count(), 0, "something still moves");
    fs::remove_dir_all(desk.home.join("Desktop")).unwrap();
    screen.until("it's empty", |screen| screen.names().is_empty());
    screen.until("the folder", |_| there(desk.home.join("Desktop")));
    desk.file("Desktop/new.txt", "new");
    screen.until("the new one", |screen| screen.names() == ["new.txt"]);
}
