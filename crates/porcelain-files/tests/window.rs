//! The whole window, driven like a person does it. One test, as Slint lives on one thread.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{Desk, Screen};
use porcelain_disks::{State, Trouble, Volume};
use porcelain_files::properties::Of;
use porcelain_files::sticks::Keeper;
use porcelain_files::ui;
use porcelain_files_engine::{Control, Quiet, delete_all, trash, trashed};
use porcelain_theme::{file, list, settings};
use slint::platform::Key;
use slint::{ComponentHandle as _, Model as _};

/// The middle of a row in the list.
fn in_list(row: usize) -> (f32, f32) {
    (400., 44. + 1. + 32. + 4. + 32. * row as f32 + 16.)
}

/// The first row of the last column, when there are more than fit.
fn in_last_column(screen: &Screen) -> (f32, f32) {
    let line = 1.;
    let end = settings::SIDEBAR_WIDTH as f32 + line + screen.ui().get_columns_width();
    let row = file::TOOLBAR_HEIGHT + list::ROW_HEIGHT / 2.;
    (end - file::COLUMN_WIDTH as f32 / 2., row as f32 + line)
}

fn there(path: impl AsRef<Path>) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn list(desk: &Desk, folder: &Path) -> Screen {
    let mut screen = desk.open(folder);
    screen.ui().invoke_viewed(1);
    screen.turn();
    screen
}

type Step = fn(&Desk);

#[test]
fn the_window() {
    let desk = Desk::new();
    // Only this one, to run them side by side.
    let only = std::env::var("FILES_TEST_STEP").ok();
    let steps: [(&str, Step); 25] = [
        ("going around", going_around),
        ("choosing", choosing),
        ("columns", columns),
        ("copy and paste", copy_and_paste),
        ("a name that is taken", names_taken),
        ("trash and undo", trash_and_undo),
        ("the trash itself", the_trash),
        ("properties", properties),
        ("emptying the trash", emptying),
        ("new folder and rename", names),
        ("dragging", dragging),
        ("following", following),
        ("preview", preview),
        ("sticks", sticks),
        ("closing while copying", closing),
        ("shortcuts", shortcuts),
        ("shortcuts with Caps Lock", caps_lock),
        ("all of them", everything),
        ("Ctrl+Backspace", ctrl_backspace),
        ("view options", view_options),
        ("view options in the trash", options_in_trash),
        ("icon size", icon_size),
        ("typing a path", typing_a_path),
        ("deleting for good", deleting_for_good),
        ("choosing with the keyboard", by_keyboard),
    ];
    for (name, step) in steps {
        if only.as_deref().is_some_and(|only| only != name) {
            continue;
        }
        let start = std::time::Instant::now();
        // No step finds what another one left.
        desk.clean_home();
        step(&desk);
        println!("{name}: {:.0?}", start.elapsed());
    }
}

fn going_around(desk: &Desk) {
    desk.file("Around/Inner/Deep/a.txt", "a");
    desk.file("Around/b.txt", "bb");
    let mut screen = desk.open(&desk.home.join("Around"));
    // It is there with the first picture.
    assert_eq!(screen.names(), ["Inner", "b.txt"]);
    assert_eq!(screen.way(), ["Home", "Around"]);
    assert_eq!(screen.ui().get_name(), "Around");
    assert_eq!(screen.ui().get_count(), "2 items");
    assert!(screen.ui().get_room().ends_with(" free"));
    screen.ui().invoke_opened(0, 0);
    screen.turn();
    assert_eq!(screen.way(), ["Home", "Around", "Inner"]);
    assert!(screen.ui().get_can_back());
    screen.hold(Key::Alt);
    screen.key(Key::LeftArrow);
    screen.let_go(Key::Alt);
    // Coming back, the folder is where you are.
    assert_eq!(screen.way(), ["Home", "Around"]);
    assert_eq!(screen.chosen(), ["Inner"]);
    assert!(screen.ui().get_can_forward());
    screen.key(Key::Return);
    assert_eq!(screen.way(), ["Home", "Around", "Inner"]);
    screen.key(Key::Backspace);
    assert_eq!(screen.chosen(), ["Inner"]);
    screen.ui().invoke_stepped(0);
    screen.turn();
    assert_eq!(screen.way(), ["Home"]);
    assert_eq!(screen.chosen(), ["Around"]);
    // A folder that isn't there anymore: the closest one.
    let gone = desk.folder("Around/Gone/Inside");
    screen.ui().invoke_opened(0, screen.row("Around") as i32);
    screen.turn();
    screen.ui().invoke_opened(0, screen.row("Gone") as i32);
    screen.turn();
    screen.ui().invoke_opened(0, 0);
    screen.turn();
    assert_eq!(screen.way().last().unwrap(), "Inside");
    assert_eq!(screen.ui().get_state_title(), "Empty");
    fs::remove_dir_all(gone.parent().unwrap()).unwrap();
    screen.until("it leaves", |screen| screen.way() == ["Home", "Around"]);
    // A file opens the folder it is in.
    let screen = desk.open(&desk.home.join("Around/b.txt"));
    assert_eq!(screen.chosen(), ["b.txt"]);
}

fn choosing(desk: &Desk) {
    for name in ["a", "b", "c", "d", "e", "f"] {
        desk.file(&format!("Choose/{name}.txt"), "12345");
    }
    desk.file("Choose/.secret", "");
    let mut screen = list(desk, &desk.home.join("Choose"));
    screen.click(in_list(1));
    assert_eq!(screen.chosen(), ["b.txt"]);
    assert_eq!(screen.ui().get_count(), "1 of 6 chosen, 5 B");
    screen.hold(Key::Shift);
    screen.click(in_list(3));
    screen.let_go(Key::Shift);
    assert_eq!(screen.chosen(), ["b.txt", "c.txt", "d.txt"]);
    screen.hold(Key::Control);
    screen.click(in_list(2));
    screen.click(in_list(5));
    screen.let_go(Key::Control);
    assert_eq!(screen.chosen(), ["b.txt", "d.txt", "f.txt"]);
    assert_eq!(screen.ui().get_count(), "3 of 6 chosen, 15 B");
    screen.key(Key::Escape);
    assert!(screen.chosen().is_empty());
    screen.ctrl('a');
    assert_eq!(screen.chosen().len(), 6);
    // Typing goes to a name, and the arrows go on from there.
    screen.write("d.t");
    assert_eq!(screen.chosen(), ["d.txt"]);
    screen.key(Key::DownArrow);
    assert_eq!(screen.chosen(), ["e.txt"]);
    screen.ctrl('h');
    screen.until("hidden files", |screen| screen.names().len() == 7);
    assert_eq!(screen.chosen(), ["e.txt"]);
    screen.ctrl('h');
    screen.until("no hidden files", |screen| screen.names().len() == 6);
    // By size, and back.
    desk.file("Choose/a.txt", "a longer one");
    screen.ui().invoke_sorted(2, true);
    screen.until("the biggest first", |screen| screen.names()[0] == "a.txt");
    screen.ui().invoke_sorted(0, false);
    // The menu opens where the mouse is.
    screen.right_click(in_list(4));
    assert!(
        screen
            .ui()
            .global::<porcelain_files::ui::Menus>()
            .get_open()
    );
    screen.key(Key::Escape);
    screen.wait(300);
    // The keyboard is back.
    screen.key(Key::UpArrow);
    assert_eq!(screen.chosen(), ["d.txt"]);
}

fn columns(desk: &Desk) {
    // Every view has the keyboard as soon as it is chosen.
    desk.file("Flat/a.txt", "a");
    let mut screen = desk.open(&desk.home.join("Flat"));
    for view in [2, 0, 1, 2] {
        screen.ui().invoke_viewed(view);
        screen.wait(50);
        assert_eq!(screen.chosen().len(), 0, "view {view}");
        screen.key(Key::DownArrow);
        assert_eq!(screen.chosen(), ["a.txt"], "view {view}");
        let column = if view == 2 {
            screen.ui().get_active()
        } else {
            0
        };
        screen.ui().invoke_nothing(column);
    }
    drop(screen);
    fs::remove_dir_all(desk.home.join("Flat")).unwrap();
    desk.file("Side/One/Two/x.txt", "x");
    desk.file("Side/One/y.txt", "y");
    desk.file("Side/z.txt", "z");
    let mut screen = desk.open(&desk.home.join("Side"));
    screen.ui().invoke_viewed(2);
    screen.turn();
    // From home on, with the way chosen.
    let shown = screen.columns();
    assert_eq!(shown.len(), 2);
    assert_eq!(shown[0].1, ["Side"]);
    assert_eq!(shown[1].0, ["One", "z.txt"]);
    screen.ui().invoke_clicked(1, 0, false, false);
    screen.turn();
    assert_eq!(screen.columns()[2].0, ["Two", "y.txt"]);
    assert_eq!(screen.way(), ["Home", "Side", "One"]);
    // With the keys.
    screen.ui().invoke_hold();
    screen.turn();
    screen.key(Key::RightArrow);
    assert_eq!(screen.ui().get_active(), 2);
    screen.key(Key::DownArrow);
    screen.key(Key::UpArrow);
    assert_eq!(screen.columns()[3].0, ["x.txt"]);
    assert_eq!(screen.way(), ["Home", "Side", "One", "Two"]);
    // A file has nothing after it.
    screen.ui().invoke_clicked(1, 1, false, false);
    screen.turn();
    assert_eq!(screen.columns().len(), 2);
    screen.ui().invoke_clicked(1, 0, false, false);
    screen.turn();
    fs::remove_dir_all(desk.home.join("Side/One")).unwrap();
    screen.until("its column goes", |screen| screen.columns().len() == 2);
    screen.until("it goes itself", |screen| {
        screen.columns()[1].0 == ["z.txt"]
    });
    // Out of a folder, it isn't chosen: it would be open.
    screen.ui().invoke_stepped(0);
    screen.wait(50);
    assert_eq!(screen.columns(), [(vec!["Side".to_owned()], vec![])]);
    // Going somewhere else chooses nothing there, and the keys start at the top.
    let places = screen.ui().get_places();
    let trash = places
        .iter()
        .position(|place| place.text == "Trash")
        .unwrap();
    screen.ui().invoke_went(trash as i32);
    screen.wait(50);
    screen.ui().invoke_went(0);
    screen.wait(50);
    assert_eq!(screen.columns()[0].1.len(), 0);
    screen.key(Key::DownArrow);
    assert_eq!(screen.columns()[0].1, ["Side"]);
    assert_eq!(screen.columns()[1].0, ["z.txt"]);
    screen.ui().invoke_viewed(0);
    screen.turn();
    assert_eq!(screen.way(), ["Home", "Side"]);
}

fn copy_and_paste(desk: &Desk) {
    desk.file("From/a.txt", "a");
    desk.file("From/Folder/b.txt", "b");
    desk.folder("To");
    let mut screen = list(desk, &desk.home.join("From"));
    screen.ctrl('a');
    screen.ctrl('c');
    screen.ui().invoke_stepped(0);
    screen.turn();
    screen.ui().invoke_opened(0, screen.row("To") as i32);
    screen.turn();
    screen.ctrl('v');
    // What came is chosen.
    screen.until("the copies", |screen| {
        screen.chosen() == ["Folder", "a.txt"]
    });
    assert!(there(desk.home.join("From/a.txt")));
    assert_eq!(fs::read(desk.home.join("To/Folder/b.txt")).unwrap(), b"b");
    // Once more, moved into the folder in there.
    screen.ui().invoke_clicked(0, 1, false, false);
    screen.ctrl('x');
    screen.ui().invoke_opened(0, 0);
    screen.turn();
    screen.ctrl('v');
    screen.until("it moved", |screen| screen.chosen() == ["a.txt"]);
    assert!(!there(desk.home.join("To/a.txt")));
    screen.ctrl('z');
    screen.until("it went back", |_| there(desk.home.join("To/a.txt")));
    screen.until("not here", |screen| screen.names() == ["b.txt"]);
    screen.ctrl('y');
    screen.until("again", |screen| screen.names() == ["a.txt", "b.txt"]);
}

fn names_taken(desk: &Desk) {
    for name in ["a.txt", "b.txt", "c.txt"] {
        desk.file(&format!("New/{name}"), "new");
        desk.file(&format!("Old/{name}"), "old");
    }
    let read = |path: &str| fs::read_to_string(desk.home.join(path)).unwrap_or_default();
    let mut screen = list(desk, &desk.home.join("New"));
    let paste = |screen: &mut Screen| {
        screen.ctrl('a');
        screen.ctrl('c');
        screen.ui().invoke_stepped(0);
        screen.turn();
        screen.ui().invoke_opened(0, screen.row("Old") as i32);
        screen.turn();
        screen.ctrl('v');
    };
    paste(&mut screen);
    screen.answer("“a.txt” is already there", "Skip");
    // From the second one on, the answer is for all.
    screen.answer("“b.txt” is already there", "Keep both, all");
    screen.until("both", |screen| screen.names().len() == 5);
    assert_eq!(read("Old/a.txt"), "old");
    assert_eq!(read("Old/c.txt"), "old");
    screen.ctrl('z');
    screen.until("undone", |screen| screen.names().len() == 3);
    screen.ctrl('v');
    screen.answer("“a.txt” is already there", "Replace");
    screen.until("the next question", |screen| {
        screen.question().is_some_and(|q| q.0.contains("b.txt"))
    });
    assert_eq!(read("Old/a.txt"), "new");
    // Escape stops, and nothing more happens.
    screen.key(Key::Escape);
    screen.until("closed", |screen| screen.question().is_none());
    screen.wait(100);
    assert_eq!(read("Old/b.txt"), "old");
    assert_eq!(screen.question(), None);
    // What was replaced comes back.
    screen.ctrl('z');
    screen.until("the old one", |_| read("Old/a.txt") == "old");
}

fn trash_and_undo(desk: &Desk) {
    desk.file("Bin/a.txt", "a");
    desk.file("Bin/b.txt", "b");
    let mut screen = list(desk, &desk.home.join("Bin"));
    screen.click(in_list(0));
    screen.key(Key::Delete);
    screen.until("gone", |screen| screen.names() == ["b.txt"]);
    let toasts = |screen: &Screen| {
        let toasts = screen.ui().global::<porcelain_files::ui::Toasts>();
        (toasts.get_text().to_string(), toasts.get_ticket())
    };
    screen.until("the message", |screen| {
        toasts(screen).0 == "“a.txt” is in the Trash"
    });
    let ticket = toasts(&screen).1;
    screen
        .ui()
        .global::<porcelain_files::ui::Toasts>()
        .invoke_acted(ticket);
    screen.until("back", |screen| screen.names() == ["a.txt", "b.txt"]);
    // The same message doesn't undo something else.
    screen
        .ui()
        .global::<porcelain_files::ui::Toasts>()
        .invoke_acted(ticket);
    screen.wait(50);
    assert_eq!(screen.names(), ["a.txt", "b.txt"]);
}

fn the_trash(desk: &Desk) {
    // Copies that were undone are in there, too.
    let _ = fs::remove_dir_all(desk.home.join(".local/share/Trash"));
    desk.file("Away/a.txt", "a");
    desk.file("Away/b.txt", "b");
    desk.file("Away/c.txt", "c");
    let mut screen = list(desk, &desk.home.join("Away"));
    screen.ctrl('a');
    screen.key(Key::Delete);
    screen.until("gone", |screen| screen.names().is_empty());
    let trash = screen.ui().get_places();
    let at = trash
        .iter()
        .position(|place| place.text == "Trash")
        .unwrap();
    screen.ui().invoke_went(at as i32);
    screen.turn();
    assert_eq!(screen.way(), ["Trash"]);
    assert_eq!(screen.ui().get_place(), at as i32);
    screen.until("all there", |screen| {
        screen.names() == ["a.txt", "b.txt", "c.txt"]
    });
    screen.ui().invoke_clicked(0, 1, false, false);
    screen.key(Key::Delete);
    screen.answer("Delete “b.txt” for good?", "Cancel");
    screen.wait(50);
    assert_eq!(screen.names().len(), 3);
    screen.key(Key::Delete);
    screen.answer("Delete “b.txt” for good?", "Delete");
    screen.until("two left", |screen| screen.names() == ["a.txt", "c.txt"]);
    // Put back, over the menu.
    screen.right_click(in_list(0));
    screen.key(Key::DownArrow);
    screen.key(Key::Return);
    screen.until("one left", |screen| screen.names() == ["c.txt"]);
    assert!(there(desk.home.join("Away/a.txt")));
    assert!(!there(desk.home.join("Away/b.txt")));
}

/// Into the trash, and there.
fn to_trash(desk: &Desk, names: &[&str]) -> Screen {
    for name in names {
        let path = desk.file(&format!("Old/{name}/a.txt"), "a");
        trash(path.parent().unwrap()).unwrap();
    }
    let mut screen = list(desk, &desk.home);
    let places = screen.ui().get_places();
    let at = places.iter().position(|place| place.text == "Trash");
    screen.ui().invoke_went(at.unwrap() as i32);
    let count = names.len();
    screen.until("the trash", |screen| screen.names().len() == count);
    screen
}

fn emptying(desk: &Desk) {
    let bin = desk.home.join(".local/share/Trash");
    let in_bin = || -> Vec<String> {
        let all = fs::read_dir(&bin).unwrap();
        let mut all: Vec<_> = all
            .map(|one| one.unwrap().file_name().into_string().unwrap())
            .collect();
        all.sort();
        all
    };
    let count = |path: &str| fs::read_dir(bin.join(path)).unwrap().count();
    let left = |screen: &Screen| !screen.files.is_working() && screen.names().is_empty();
    // Pressed again and again: one question, and it's done once.
    let mut screen = to_trash(desk, &["one", "two", "three"]);
    for _ in 0..5 {
        screen.ui().invoke_preview_acted();
    }
    screen.answer("Empty the Trash?", "Delete");
    for _ in 0..5 {
        screen.wait(5);
        screen.ui().invoke_preview_acted();
    }
    screen.until("empty", |screen| {
        left(screen) || screen.question().is_some()
    });
    if screen.question().is_some() {
        screen.answer("Empty the Trash?", "Delete");
    }
    screen.until("empty", left);
    assert_eq!(screen.question(), None);
    assert_eq!((count("files"), count("info")), (0, 0));
    assert_eq!(in_bin(), ["files", "info"]);
    // It still follows what comes, though another folder has the place of the old one.
    let file = desk.file("Old/new.txt", "n");
    trash(&file).unwrap();
    screen.until("the new one", |screen| screen.names() == ["new.txt"]);
    // Another window empties it.
    let all = trashed();
    assert!(delete_all(&all, &Control::new(), &mut Quiet).is_whole());
    screen.until("empty", left);
    trash(&desk.file("Old/newer.txt", "n")).unwrap();
    screen.until("the newer one", |screen| screen.names() == ["newer.txt"]);
    // Paused in the middle, and the window is closed: it goes on without one.
    screen.files.holds_work();
    screen.ui().invoke_preview_acted();
    screen.answer("Empty the Trash?", "Delete");
    screen.wait(50);
    assert_eq!(count("files"), 1);
    let window = screen.ui().window();
    window.dispatch_event(slint::platform::WindowEvent::CloseRequested);
    assert!(!screen.ui().window().is_visible());
    screen.files.ends();
    assert_eq!((count("files"), count("info")), (0, 0));
    assert_eq!(in_bin(), ["files", "info"]);
    drop(screen);
    // Something was cut off the last time. It's finished, and what wasn't meant to go is back.
    for name in ["gone", "sorting"] {
        let aside = format!(".local/share/Trash/.porcelain-{name}-1");
        desk.file(&format!("{aside}/files/{name}/a.txt"), "a");
        desk.file(
            &format!("{aside}/info/{name}.trashinfo"),
            "[Trash Info]\nPath=/x/back\n",
        );
    }
    let mut screen = to_trash(desk, &["one"]);
    screen.files.cleans_up();
    screen.until("it's back", |screen| screen.names() == ["back", "one"]);
    screen.until("tidy", |screen| {
        !screen.files.is_working() && in_bin() == ["files", "info"]
    });
    assert_eq!(screen.names(), ["back", "one"]);
}

fn names(desk: &Desk) {
    desk.file("Names/a.txt", "a");
    desk.file("Names/b.txt", "b");
    let mut screen = list(desk, &desk.home.join("Names"));
    screen.hold(Key::Control);
    screen.hold(Key::Shift);
    screen.write("N");
    screen.let_go(Key::Shift);
    screen.let_go(Key::Control);
    screen.answer_with("New folder", "Create", Some("a/b"));
    // It asks again and says why.
    screen.until("the reason", |screen| {
        screen.question().is_some_and(|q| !q.1.is_empty())
    });
    screen.answer_with("New folder", "Create", Some("Mine"));
    screen.until("it's chosen", |screen| screen.chosen() == ["Mine"]);
    screen.ui().invoke_clicked(0, 1, false, false);
    screen.key(Key::F2);
    screen.answer_with("Rename", "Rename", Some("z.txt"));
    screen.until("renamed", |screen| screen.chosen() == ["z.txt"]);
    assert_eq!(screen.names(), ["Mine", "b.txt", "z.txt"]);
    screen.ctrl('z');
    screen.until("undone", |screen| {
        screen.names() == ["Mine", "a.txt", "b.txt"]
    });
    // Over the menu, with everything typed.
    screen.right_click(in_list(1));
    for _ in 0..4 {
        screen.key(Key::DownArrow);
    }
    screen.key(Key::Return);
    screen.until("the question", |screen| screen.question().is_some());
    screen.wait(300);
    screen.ctrl('a');
    screen.write("typed.txt");
    screen.key(Key::Return);
    screen.until("renamed", |screen| screen.chosen() == ["typed.txt"]);
    screen.key(Key::UpArrow);
    assert_eq!(screen.chosen(), ["b.txt"]);
}

fn dragging(desk: &Desk) {
    desk.file("Drag/a.txt", "a");
    desk.file("Drag/b.txt", "b");
    desk.folder("Drag/Into");
    let mut screen = list(desk, &desk.home.join("Drag"));
    assert_eq!(screen.names(), ["Into", "a.txt", "b.txt"]);
    screen.drag(in_list(1), in_list(0));
    screen.until("it moved", |screen| screen.names() == ["Into", "b.txt"]);
    assert!(there(desk.home.join("Drag/Into/a.txt")));
    // Onto a file isn't into anything: nothing happens.
    screen.drag(in_list(0), in_list(1));
    screen.wait(100);
    assert_eq!(screen.names(), ["Into", "b.txt"]);
}

fn preview(desk: &Desk) {
    // On from the start, also for who has an older file, and off stays off.
    let empty = desk.folder("Empty");
    let likes = desk.home.join(".local/state/porcelain/files.json");
    assert!(!there(&likes));
    assert!(desk.open(&empty).ui().get_preview());
    desk.file(".local/state/porcelain/files.json", r#"{"view":1}"#);
    let mut screen = desk.open(&empty);
    assert_eq!(screen.ui().get_view(), 1);
    assert!(screen.ui().get_preview());
    screen.ui().invoke_preview_changed(false);
    screen.turn();
    drop(screen);
    let screen = desk.open(&empty);
    assert!(!screen.ui().get_preview());
    screen.ui().invoke_viewed(0);
    drop(screen);
    desk.photo("Look/a.jpg", (640, 480));
    desk.file("Look/b.jpg", "this is no picture");
    desk.file("Look/c.txt", "12345");
    desk.file("Look/Folder/In/d.txt", "1234567");
    desk.file("Look/Folder/e.txt", "123");
    let mut screen = desk.open(&desk.home.join("Look"));
    // The icon becomes the picture; the broken one keeps its icon.
    screen.until("the picture", |screen| {
        let files = screen.ui().get_files();
        files.row_data(1).unwrap().has_picture
    });
    screen.wait(50);
    assert!(!screen.ui().get_files().row_data(2).unwrap().has_picture);
    screen.ui().invoke_preview_changed(true);
    screen.turn();
    let known = |screen: &Screen| {
        let ui = screen.ui();
        let facts = ui.get_known();
        let facts = facts.iter().map(|fact| match fact.waits {
            true => format!("{} ...", fact.name),
            false => format!("{} {}", fact.name, fact.value),
        });
        (ui.get_known_name().to_string(), facts.collect::<Vec<_>>())
    };
    assert_eq!(known(&screen), ("Look".into(), vec!["Items 4".to_owned()]));
    screen.ui().invoke_clicked(0, 1, false, false);
    screen.until("all about it", |screen| {
        known(screen).1.iter().all(|fact| !fact.ends_with("..."))
    });
    let (name, facts) = known(&screen);
    assert_eq!(name, "a.jpg");
    assert_eq!(facts[1..3], ["Taken 18 Dec 2026", "Pixels 480 × 640"]);
    assert!(screen.ui().get_known_picture().size().height > 0);
    screen.ui().invoke_clicked(0, 2, false, false);
    // Not what was there before.
    assert_eq!(screen.ui().get_known_picture().size().height, 0);
    screen.until("nothing to know", |screen| known(screen).1.len() == 2);
    screen.ui().invoke_clicked(0, 0, false, false);
    screen.until("its size", |screen| known(screen).1[1] == "Size 10 B");
    assert_eq!(known(&screen).1[0], "Items 2");
    screen.ui().invoke_clicked(0, 3, true, false);
    screen.until("both", |screen| {
        let known = known(screen);
        known.0 == "2 chosen" && known.1 == ["Size 15 B"]
    });
    // Beside it there is still room for the columns.
    screen.ui().invoke_viewed(2);
    screen.wait(50);
    assert!(screen.ui().get_columns_width() > 380.);
    screen.ui().invoke_preview_changed(false);
    screen.wait(50);
    assert!(screen.ui().get_columns_width() > 700.);
    // The column you are in moves into view when the preview takes its room.
    let mut screen = desk.open(&desk.home.join("Look/Folder/In"));
    assert_eq!(screen.columns().len(), 4);
    screen.ui().invoke_preview_changed(true);
    screen.wait(400);
    screen.click(in_last_column(&screen));
    assert_eq!(screen.columns()[3].1, ["d.txt"]);
    screen.ui().invoke_preview_changed(false);
    screen.ui().invoke_viewed(0);
}

fn following(desk: &Desk) {
    desk.file("Live/a.txt", "a");
    desk.file("Live/c.txt", "c");
    let mut screen = list(desk, &desk.home.join("Live"));
    screen.click(in_list(1));
    assert_eq!(screen.chosen(), ["c.txt"]);
    desk.file("Live/b.txt", "b");
    screen.until("the new one", |screen| screen.names().len() == 3);
    // Still the same one, further down, also for the keys.
    assert_eq!(screen.chosen(), ["c.txt"]);
    assert_eq!(screen.ui().get_current(), 2);
    fs::remove_file(desk.home.join("Live/c.txt")).unwrap();
    screen.until("it's gone", |screen| screen.names().len() == 2);
    assert!(screen.chosen().is_empty());
    assert_eq!(screen.ui().get_count(), "2 items");
    // Then it rests.
    screen.wait(700);
    let drawn = (0..100)
        .filter(|_| {
            std::thread::sleep(Duration::from_millis(5));
            screen.turn()
        })
        .count();
    assert_eq!(drawn, 0, "something still moves");
}

/// Opens and ejects only when the test says how it ends.
struct Slow {
    mounts: Mutex<Receiver<Result<PathBuf, Trouble>>>,
    ejects: Mutex<Receiver<Result<(), Trouble>>>,
    /// Which one the Disks window was asked for, and whether to format it.
    disks: Mutex<Vec<(Option<String>, bool)>>,
    /// New windows of Files, with these folders.
    windows: Mutex<Vec<Option<PathBuf>>>,
    properties: Mutex<Vec<Of>>,
}

impl Keeper for Slow {
    fn show_terminal(&self, _: &Path) {
        unreachable!()
    }

    fn show_wallpapers(&self) {
        unreachable!()
    }

    fn mount(&self, _: &Volume) -> Result<PathBuf, Trouble> {
        self.mounts.lock().unwrap().recv().unwrap()
    }

    fn eject(&self, _: &Volume) -> Result<(), Trouble> {
        self.ejects.lock().unwrap().recv().unwrap()
    }

    fn show_disks(&self, device: Option<&str>, format: bool) {
        let device = device.map(str::to_owned);
        self.disks.lock().unwrap().push((device, format));
    }

    fn show_folder(&self, folder: Option<&Path>) {
        let folder = folder.map(Path::to_owned);
        self.windows.lock().unwrap().push(folder);
    }

    fn show_properties(&self, of: Of) {
        self.properties.lock().unwrap().push(of);
    }
}

type Says<T> = Sender<Result<T, Trouble>>;

fn slow() -> (Arc<Slow>, Says<PathBuf>, Says<()>) {
    let ((mounted, mounts), (ejected, ejects)) = (channel(), channel());
    let (mounts, ejects) = (Mutex::new(mounts), Mutex::new(ejects));
    let slow = Slow {
        mounts,
        ejects,
        disks: Mutex::default(),
        windows: Mutex::default(),
        properties: Mutex::default(),
    };
    (Arc::new(slow), mounted, ejected)
}

fn stick(drive: &str, part: &str, label: &str, state: State) -> Volume {
    Volume {
        object: format!("/{drive}/{part}").into(),
        drive: format!("/{drive}").into(),
        device: format!("/dev/{drive}{part}"),
        label: label.into(),
        size: 31_000_000_000,
        state,
        ..Volume::default()
    }
}

fn sticks(desk: &Desk) {
    // The disks on the left, after the heading and the computer's own.
    let rows = |screen: &Screen| -> Vec<ui::Choice> {
        let rows = screen.ui().get_places();
        let rows = rows
            .iter()
            .skip_while(|row| row.text != "Porcelain")
            .skip(1);
        rows.collect()
    };
    let names = |screen: &Screen| -> Vec<String> {
        let rows = rows(screen).into_iter();
        rows.map(|row| row.text.into()).collect()
    };
    let row = |screen: &Screen, name: &str| {
        let rows = screen.ui().get_places();
        let at = rows.iter().position(|row| row.text == name);
        at.unwrap_or_else(|| panic!("no “{name}”")) as i32
    };
    let waits = |screen: &Screen, name: &str| {
        let row = rows(screen).into_iter().find(|row| row.text == name);
        row.is_some_and(|row| row.waits)
    };
    let toast = |screen: &Screen| -> Option<String> {
        let toasts = screen.ui().global::<ui::Toasts>();
        toasts.get_open().then(|| toasts.get_text().into())
    };
    desk.file("in/HOLIDAY/trip/a.txt", "a");
    desk.file("in/HOLIDAY1/b.txt", "b");
    desk.file("here/c.txt", "c");
    let at = |name: &str| desk.home.join("in").join(name);
    let open = |name: &str| State::Open(at(name));
    let (keeper, mounted, ejected) = slow();
    let mut screen = list(desk, &desk.home.join("here"));
    let all = vec![
        stick("one", "1", "HOLIDAY", open("HOLIDAY")),
        stick("one", "2", "LINUX", State::Closed),
        stick("two", "1", "HOLIDAY", open("HOLIDAY1")),
        stick("three", "1", "SECRET", State::Locked),
        stick("four", "1", "", State::Unknown),
    ];
    screen.files.sticks_are(keeper.clone(), all.clone());
    let there = ["HOLIDAY", "LINUX", "HOLIDAY1", "SECRET", "31 GB disk"];
    assert_eq!(names(&screen), there);
    // Each can be ejected, and the computer's own disk can't.
    assert!(rows(&screen).iter().all(|row| row.action == "eject"));
    let own = row(&screen, "Porcelain") as usize;
    let own = screen.ui().get_places().row_data(own).unwrap();
    assert_eq!(own.action, "");

    // A right click on one: what can be done with it.
    let menu = |screen: &mut Screen, name: &str| -> Vec<String> {
        let at = row(screen, name);
        screen.ui().invoke_place_menu(at, 50., 50.);
        screen.turn();
        let menus = screen.ui().global::<ui::Menus>();
        let items = menus.get_items();
        let items = items.iter().filter(|item| !item.line);
        items.map(|item| item.text.into()).collect()
    };
    let pick = |screen: &mut Screen, at: i32| {
        let ticket = screen.ui().global::<ui::Menus>().get_ticket();
        screen.ui().invoke_menu_picked(ticket, at, -1);
        screen.ui().global::<ui::Menus>().invoke_close();
        screen.turn();
    };
    let four = ["Open", "Eject", "Format", "Show in Disks", "Properties"];
    assert_eq!(menu(&mut screen, "LINUX"), four);
    pick(&mut screen, 3);
    assert_eq!(menu(&mut screen, "LINUX"), four);
    pick(&mut screen, 4);
    // Its Format would be the end of the computer.
    let own = ["Open", "Show in Disks", "Properties"];
    assert_eq!(menu(&mut screen, "Porcelain"), own);
    pick(&mut screen, 2);
    menu(&mut screen, "LINUX");
    pick(&mut screen, 6);
    assert_eq!(
        std::mem::take(&mut *keeper.properties.lock().unwrap()),
        [Of::Disk("/dev/one2".into())]
    );
    let mut locked = all.clone();
    locked[1].read_only = true;
    screen.files.sticks_are(keeper.clone(), locked);
    let three = ["Open", "Eject", "Show in Disks", "Properties"];
    assert_eq!(menu(&mut screen, "LINUX"), three);
    screen.ui().global::<ui::Menus>().invoke_close();
    screen.files.sticks_are(keeper.clone(), all.clone());
    // No disk has none.
    for name in ["Home", "Trash", "Disks"] {
        let ticket = screen.ui().global::<ui::Menus>().get_ticket();
        screen.ui().invoke_place_menu(row(&screen, name), 50., 50.);
        assert_eq!(screen.ui().global::<ui::Menus>().get_ticket(), ticket);
    }
    // The same with the mouse: somewhere on the left is its row.
    let hits = (10..600).step_by(10).any(|y| {
        screen.right_click((60., y as f32));
        screen.turn();
        let menus = screen.ui().global::<ui::Menus>();
        let hit = menus.get_open() && menus.get_items().iter().any(|item| item.text == "Eject");
        menus.invoke_close();
        screen.wait(20);
        hit
    });
    assert!(hits, "a right click on a stick opens no menu");
    let asked = std::mem::take(&mut *keeper.disks.lock().unwrap());
    let linux = || Some("/dev/one2".to_owned());
    assert_eq!(
        asked,
        [(linux(), true), (linux(), false), (Some("/".into()), false)]
    );

    // Those that can't be opened say why, and you stay where you are.
    let here = screen.ui().get_place();
    let click = |screen: &mut Screen, name: &str| {
        let at = row(screen, name);
        screen.ui().set_place(at);
        screen.ui().invoke_went(at);
        screen.turn();
    };
    click(&mut screen, "SECRET");
    screen.answer("“SECRET” is locked with a password", "OK");
    click(&mut screen, "31 GB disk");
    screen.answer("“31 GB disk” can't be opened", "OK");
    assert_eq!(screen.ui().get_place(), here);
    assert_eq!(screen.names(), ["c.txt"]);
    for (trouble, says) in [
        (Trouble::Damaged, "It's damaged and needs a repair."),
        (
            Trouble::Unknown,
            "It's empty, or its format isn't known here.",
        ),
    ] {
        click(&mut screen, "LINUX");
        assert!(waits(&screen, "LINUX"));
        // Once is enough.
        click(&mut screen, "LINUX");
        mounted.send(Err(trouble)).unwrap();
        screen.until("why it doesn't open", |screen| screen.question().is_some());
        assert_eq!(screen.question().unwrap().1, says);
        screen.answer("“LINUX” can't be opened", "OK");
        assert!(!waits(&screen, "LINUX"));
    }
    // One that was taken out meanwhile needs no words.
    click(&mut screen, "LINUX");
    mounted.send(Err(Trouble::Gone)).unwrap();
    screen.until("it's done", |screen| !waits(screen, "LINUX"));
    assert!(screen.question().is_none());

    // One that opens when it is clicked.
    desk.file("in/LINUX/l.txt", "l");
    click(&mut screen, "LINUX");
    mounted.send(Ok(at("LINUX"))).unwrap();
    screen.until("it's open", |screen| screen.names() == ["l.txt"]);
    let mut all = all;
    all[1].state = open("LINUX");
    screen.files.sticks_are(keeper.clone(), all.clone());
    assert_eq!(screen.way(), ["LINUX"]);

    // In use: it stays, with who uses it.
    click(&mut screen, "HOLIDAY");
    screen.until("the stick", |screen| screen.names() == ["trip"]);
    let eject = |screen: &mut Screen, name: &str| {
        screen.ui().invoke_ejected(row(screen, name));
        screen.turn();
    };
    eject(&mut screen, "HOLIDAY");
    // Nothing of it is open here while it's let go, and all of the stick waits.
    assert_eq!(screen.way(), ["Home"]);
    assert!(waits(&screen, "HOLIDAY") && waits(&screen, "LINUX"));
    assert!(!waits(&screen, "HOLIDAY1"));
    assert_eq!(toast(&screen), None, "it isn't safe yet");
    // Once is enough here, too, and nobody goes there now.
    eject(&mut screen, "LINUX");
    click(&mut screen, "HOLIDAY");
    assert_eq!(screen.way(), ["Home"]);
    let user = Trouble::InUse(vec!["vlc".into()]);
    ejected.send(Err(user)).unwrap();
    screen.until("why it stays", |screen| screen.question().is_some());
    assert_eq!(screen.question().unwrap().1, "vlc is using it.");
    screen.answer("Don't take out “HOLIDAY” and “LINUX” yet", "OK");
    assert_eq!(toast(&screen), None);
    assert_eq!(names(&screen), there);

    // Then it works. Nothing leads back to it.
    eject(&mut screen, "HOLIDAY");
    ejected.send(Ok(())).unwrap();
    screen.until("it's safe", |screen| toast(screen).is_some());
    assert_eq!(
        toast(&screen).unwrap(),
        "You can take out “HOLIDAY” and “LINUX”"
    );
    all.drain(..2);
    screen.files.sticks_are(keeper.clone(), all.clone());
    assert_eq!(names(&screen), &there[2..]);
    while screen.ui().get_can_back() {
        screen.ui().invoke_act("back".into());
        screen.wait(50);
        assert!(!["HOLIDAY", "LINUX"].contains(&screen.way()[0].as_str()));
    }

    // Not while something is copied to it.
    drop(screen);
    let mut screen = list(desk, &desk.home.join("here"));
    screen.files.sticks_are(keeper.clone(), all.clone());
    screen.files.holds_work();
    screen.until("the file", |screen| screen.names() == ["c.txt"]);
    screen.ui().invoke_everything(0);
    screen.ui().invoke_act("copy".into());
    click(&mut screen, "HOLIDAY1");
    screen.until("the stick", |screen| screen.names() == ["b.txt"]);
    screen.ui().invoke_act("paste".into());
    screen.until("it copies", |screen| {
        screen.ui().get_works().row_count() == 1
    });
    eject(&mut screen, "HOLIDAY1");
    screen.until("why it stays", |screen| screen.question().is_some());
    assert_eq!(screen.question().unwrap().1, "Files is still busy with it.");
    screen.answer("Don't take out “HOLIDAY1” yet", "OK");
    assert!(!waits(&screen, "HOLIDAY1"));
    screen.ui().invoke_stopped(0);
    screen.until("it stopped", |screen| {
        screen.ui().get_works().row_count() == 0
    });

    // Pulled out while it is shown: you are home, and it is gone from the left.
    all.remove(0);
    fs::remove_dir_all(at("HOLIDAY1")).unwrap();
    screen.files.sticks_are(keeper, all);
    screen.until("somewhere else", |screen| screen.way()[0] == "Home");
    assert_eq!(names(&screen), &there[3..]);
}

fn closing(desk: &Desk) {
    // With nothing to lose, it just closes.
    let mut screen = list(desk, &desk.home);
    screen.ctrl('w');
    assert!(!screen.ui().window().is_visible());
    closing_with(desk, |screen| {
        let window = screen.ui().window();
        window.dispatch_event(slint::platform::WindowEvent::CloseRequested);
    });
    desk.clean_home();
    closing_with(desk, |screen| screen.ctrl('w'));
}

fn closing_with(desk: &Desk, close: fn(&mut Screen)) {
    for i in 0..300 {
        desk.file(&format!("Big/{i}.bin"), vec![1; 1_000_000]);
    }
    desk.folder("Into");
    let mut screen = list(desk, &desk.home.join("Big"));
    screen.ctrl('a');
    screen.ctrl('c');
    screen.ui().invoke_stepped(0);
    screen.turn();
    screen.ui().invoke_opened(0, screen.row("Into") as i32);
    screen.turn();
    screen.ctrl('v');
    close(&mut screen);
    assert!(screen.ui().window().is_visible());
    screen.answer("Stop and close?", "Stop");
    screen.until("it closes", |screen| !screen.ui().window().is_visible());
    // Whole files or none, and all of the old ones.
    for file in fs::read_dir(desk.home.join("Into")).unwrap() {
        assert_eq!(file.unwrap().metadata().unwrap().len(), 1_000_000);
    }
    assert_eq!(fs::read_dir(desk.home.join("Big")).unwrap().count(), 300);
}

/// What a keyboard sends for Ctrl and a letter, with Caps Lock on.
fn caps(screen: &mut Screen, letter: char) {
    screen.ctrl(letter.to_ascii_uppercase());
}

fn shortcuts(desk: &Desk) {
    every_shortcut(desk, Screen::ctrl);
}

fn caps_lock(desk: &Desk) {
    every_shortcut(desk, caps);
}

fn every_shortcut(desk: &Desk, ctrl: fn(&mut Screen, char)) {
    desk.file("Keys/a.txt", "a");
    desk.file("Keys/b.txt", "b");
    desk.file("Keys/.secret", "");
    desk.folder("Keys/Into");
    let keys = desk.home.join("Keys");
    let mut screen = list(desk, &keys);
    ctrl(&mut screen, 'a');
    assert_eq!(screen.chosen(), ["Into", "a.txt", "b.txt"]);
    ctrl(&mut screen, 'h');
    screen.until("hidden files", |screen| screen.names().len() == 4);
    ctrl(&mut screen, 'h');
    screen.until("no hidden files", |screen| screen.names().len() == 3);

    let into = |screen: &mut Screen| {
        let row = screen.row("Into") as i32;
        screen.ui().invoke_opened(0, row);
        screen.turn();
    };
    screen.ui().invoke_clicked(0, 1, false, false);
    ctrl(&mut screen, 'c');
    into(&mut screen);
    ctrl(&mut screen, 'v');
    screen.until("the copy", |screen| screen.names() == ["a.txt"]);
    screen.key(Key::Backspace);
    assert_eq!(screen.way().last().unwrap(), "Keys");
    let row = screen.row("b.txt") as i32;
    screen.ui().invoke_clicked(0, row, false, false);
    ctrl(&mut screen, 'x');
    into(&mut screen);
    ctrl(&mut screen, 'v');
    let both = |screen: &Screen| screen.names() == ["a.txt", "b.txt"];
    screen.until("it moved", both);
    assert!(!there(keys.join("b.txt")));

    let one = |screen: &Screen| screen.names() == ["a.txt"];
    ctrl(&mut screen, 'z');
    screen.until("undone", one);
    ctrl(&mut screen, 'y');
    screen.until("again", both);
    ctrl(&mut screen, 'z');
    screen.until("undone", one);
    // Shift turns the letter around: with Caps Lock it is a small one.
    for letter in ['Z', 'z'] {
        screen.hold(Key::Shift);
        screen.ctrl(letter);
        screen.let_go(Key::Shift);
        screen.until("again", both);
        ctrl(&mut screen, 'z');
        screen.until("undone", one);
    }

    let (keeper, ..) = slow();
    screen.files.sticks_are(keeper.clone(), Vec::new());
    ctrl(&mut screen, 'n');
    assert_eq!(*keeper.windows.lock().unwrap(), [Some(keys.join("Into"))]);
    assert_eq!(screen.question(), None);
    for letter in ['N', 'n'] {
        screen.hold(Key::Shift);
        screen.ctrl(letter);
        screen.let_go(Key::Shift);
        screen.answer("New folder", "Cancel");
        screen.wait(300);
    }
    assert_eq!(keeper.windows.lock().unwrap().len(), 1);
    for (key, view) in [('1', 0), ('3', 2), ('2', 1)] {
        ctrl(&mut screen, key);
        assert_eq!(screen.ui().get_view(), view);
    }
    ctrl(&mut screen, 'w');
    assert!(!screen.ui().window().is_visible());
}

/// Ctrl+A, wherever the keyboard is, and with more files than fit.
fn everything(desk: &Desk) {
    const MANY: usize = 300;
    for i in 0..MANY {
        desk.file(&format!("Many/{i}.txt"), "a");
    }
    let many = desk.home.join("Many");
    // How many are chosen and how many there are; of columns, in the one that was used last.
    let count = |screen: &Screen| match screen.ui().get_view() {
        2 => {
            let column = &screen.columns()[screen.ui().get_active() as usize];
            (column.1.len(), column.0.len())
        }
        _ => (screen.chosen().len(), screen.names().len()),
    };
    for view in 0..3 {
        let mut screen = desk.open(&many);
        screen.ui().invoke_viewed(view);
        screen.turn();
        let all = |screen: &mut Screen, after: &str| {
            for key in ['a', 'A'] {
                screen.ctrl(key);
                let (chosen, all) = count(screen);
                assert!(all > 0);
                assert_eq!(chosen, all, "view {view}, {key}, {after}");
                let column = screen.ui().get_active();
                screen.ui().invoke_nothing(column);
                screen.turn();
                assert_eq!(count(screen).0, 0);
            }
        };
        assert_eq!(count(&screen).1, MANY);
        all(&mut screen, "opened");
        screen.ui().invoke_act("new-folder".into());
        screen.answer("New folder", "Cancel");
        screen.wait(300);
        all(&mut screen, "a question");
        screen.right_click((900., 500.));
        screen.key(Key::Escape);
        screen.wait(300);
        let column = screen.ui().get_active();
        screen.ui().invoke_nothing(column);
        all(&mut screen, "a menu");
    }
    // From everything the keyboard can go to.
    for view in 0..3 {
        for tab in 1..=16 {
            let mut screen = desk.open(&many);
            screen.ui().invoke_viewed(view);
            screen.turn();
            for _ in 0..tab {
                screen.key(Key::Tab);
            }
            screen.ctrl(if tab % 2 == 0 { 'a' } else { 'A' });
            let (chosen, all) = count(&screen);
            assert!(all > 0);
            assert_eq!(chosen, all, "view {view}, {tab} times Tab");
        }
    }
    // The buttons and the places, with the mouse.
    let mut screen = desk.open(&many);
    screen.ui().invoke_viewed(1);
    screen.turn();
    let end = 1018.;
    for (x, y) in [
        (end - 30., 22.),
        (end - 30., 22.),
        (end - 110., 22.),
        (430., 22.),
    ] {
        screen.click((x, y));
        screen.ctrl('a');
        let (chosen, all) = count(&screen);
        assert!(all > 0);
        assert_eq!(chosen, all, "{x} {y}");
    }
    screen.click((80., 20.));
    assert_eq!(screen.way(), ["Home"]);
    screen.ctrl('a');
    let (chosen, all) = count(&screen);
    assert_eq!(chosen, all);

    // In the Trash.
    let mut screen = to_trash(desk, &["a", "b", "c"]);
    screen.ctrl('A');
    assert_eq!(screen.chosen().len(), 3);

    // Ctrl alone marks nothing, and leaves a mark where it is.
    let mut screen = list(desk, &many);
    screen.click(in_list(1));
    let shows = |screen: &Screen| screen.ui().global::<ui::Theme>().get_keyboard();
    assert!(!shows(&screen));
    for key in [
        Key::Control,
        Key::ControlR,
        Key::Shift,
        Key::ShiftR,
        Key::Alt,
        Key::AltGr,
        Key::Meta,
        Key::MetaR,
        Key::CapsLock,
    ] {
        screen.key(key);
        assert!(!shows(&screen), "{key:?}");
    }
    screen.key(Key::DownArrow);
    assert!(shows(&screen));
    screen.key(Key::Control);
    assert!(shows(&screen));
}

fn ctrl_backspace(desk: &Desk) {
    for name in ["a", "b", "c"] {
        desk.file(&format!("Back/{name} one.txt"), "a");
    }
    let mut screen = list(desk, &desk.home.join("Back"));
    let press = |screen: &mut Screen| {
        screen.hold(Key::Control);
        screen.key(Key::Backspace);
        screen.let_go(Key::Control);
    };
    // Nothing chosen, nothing gone, and it doesn't go up either.
    press(&mut screen);
    assert_eq!(screen.way().last().unwrap(), "Back");
    assert_eq!(screen.names().len(), 3);
    // In a name it takes a word, and no file.
    screen.ui().invoke_clicked(0, 1, false, false);
    screen.key(Key::F2);
    screen.until("the question", |screen| screen.question().is_some());
    screen.wait(300);
    let words = |screen: &Screen| screen.ui().global::<ui::Dialogs>().get_words().to_string();
    assert_eq!(words(&screen), "b one.txt");
    screen.key(Key::End);
    while !words(&screen).is_empty() {
        let before = words(&screen).len();
        press(&mut screen);
        assert!(words(&screen).len() < before);
    }
    press(&mut screen);
    screen.wait(100);
    assert!(screen.question().is_some());
    screen.answer("Rename", "Cancel");
    screen.wait(300);
    assert_eq!(screen.names().len(), 3);
    // Among the files it is what Delete is.
    press(&mut screen);
    screen.until("gone", |screen| {
        screen.names() == ["a one.txt", "c one.txt"]
    });
    screen.ctrl('z');
    screen.until("back", |screen| screen.names().len() == 3);
    let mut screen = to_trash(desk, &["x", "y"]);
    screen.ui().invoke_clicked(0, 0, false, false);
    press(&mut screen);
    screen.answer("Delete “x” for good?", "Delete");
    screen.until("one left", |screen| screen.names() == ["y"]);
}

/// What the window would look like the next time.
fn likes(desk: &Desk) -> String {
    fs::read_to_string(desk.home.join(".local/state/porcelain/files.json")).unwrap_or_default()
}

fn view_options(desk: &Desk) {
    for name in [
        "Zebra.jpg",
        "ant.txt",
        "photo.jpg.sh",
        "bee.xyz",
        ".secret.txt",
    ] {
        desk.file(&format!("Look/{name}"), "a");
    }
    desk.folder("Look/box.jpg");
    let look = desk.home.join("Look");
    let mut screen = list(desk, &look);
    let all = ["box.jpg", "ant.txt", "bee.xyz", "photo.jpg.sh", "Zebra.jpg"];
    assert_eq!(screen.names(), all);
    // The panel stays open for several changes.
    screen.ui().invoke_show_options();
    screen.wait(300);
    let switch = |row: f32| (805., 84. + row * 42.);
    screen.click(switch(0.));
    screen.until("hidden files", |screen| screen.names().len() == 6);
    screen.click(switch(2.));
    screen.until("mixed", |screen| screen.names()[0] == ".secret.txt");
    screen.click(switch(2.));
    screen.click(switch(0.));
    screen.until("as before", |screen| screen.names() == all);
    screen.click(switch(3.));
    assert!(screen.ui().get_compact());
    screen.click(switch(3.));
    assert!(!screen.ui().get_compact());
    screen.key(Key::Escape);
    screen.wait(300);

    screen.ui().invoke_liked("endings".into(), false);
    screen.turn();
    // Only an ending that says nothing new is left out, and never a folder's.
    let short = ["box.jpg", "ant", "bee.xyz", "photo.jpg.sh", "Zebra"];
    assert_eq!(screen.names(), short);
    screen.ui().invoke_clicked(0, 1, false, false);
    assert_eq!(screen.ui().get_known_name(), "ant");
    // To rename it, all of its name is there.
    screen.key(Key::F2);
    screen.until("the question", |screen| screen.question().is_some());
    let words = screen.ui().global::<ui::Dialogs>().get_words();
    assert_eq!(words, "ant.txt");
    screen.answer("Rename", "Cancel");
    screen.wait(300);

    screen.ui().invoke_liked("folders-first".into(), false);
    let mixed = ["ant", "bee.xyz", "box.jpg", "photo.jpg.sh", "Zebra"];
    screen.until("mixed", |screen| screen.names() == mixed);
    assert_eq!(screen.chosen(), ["ant"]);

    // The key and the switch say the same.
    screen.ctrl('h');
    screen.until("hidden files", |screen| screen.names().len() == 6);
    assert!(screen.ui().get_hidden());
    screen.ui().invoke_liked("hidden".into(), false);
    screen.until("no hidden files", |screen| screen.names().len() == 5);
    screen.ctrl('h');
    screen.until("hidden files", |screen| screen.names().len() == 6);
    screen.ui().invoke_liked("compact".into(), true);

    // The next window is the same.
    let wants = [
        "\"hidden\":true",
        "\"endings\":false",
        "\"folders_first\":false",
        "\"compact\":true",
    ];
    for one in wants {
        assert!(likes(desk).contains(one), "{one} in {}", likes(desk));
    }
    let screen = desk.open(&look);
    assert_eq!(screen.names().len(), 6);
    assert!(screen.names().contains(&"ant".to_owned()));
    let ui = screen.ui();
    assert!(ui.get_hidden() && ui.get_compact() && !ui.get_endings() && !ui.get_folders_first());
}

fn options_in_trash(desk: &Desk) {
    let old = [
        ("b.jpg", 30),
        (".secret.txt", 20),
        ("a.txt", 10),
        ("Folder/x", 1),
    ];
    for (name, size) in old {
        desk.file(&format!("Old/{name}"), vec![b'a'; size]);
    }
    for name in ["b.jpg", ".secret.txt", "a.txt", "Folder"] {
        trash(&desk.home.join("Old").join(name)).unwrap();
    }
    let mut screen = list(desk, &desk.home);
    let places = screen.ui().get_places();
    let at = places
        .iter()
        .position(|place| place.text == "Trash")
        .unwrap();
    screen.ui().invoke_went(at as i32);
    // Emptying takes all of it, so nothing in there is left out.
    let all = ["Folder", ".secret.txt", "a.txt", "b.jpg"];
    let sorted = |screen: &Screen| {
        let mut names = screen.names();
        names[1..].sort();
        names
    };
    screen.until("all of it", |screen| screen.names().len() == 4);
    assert_eq!(sorted(&screen), all);
    screen.ctrl('h');
    screen.wait(50);
    assert_eq!(sorted(&screen), all);
    screen.ctrl('h');
    screen.ui().invoke_liked("folders-first".into(), false);
    screen.ui().invoke_liked("endings".into(), false);
    screen.ui().invoke_liked("compact".into(), true);
    screen.ui().invoke_sorted(2, false);
    screen.until("by size", |screen| {
        screen.names()[1..] == ["a", ".secret", "b"]
    });
    // What is chosen goes, not what was at its place before.
    screen.ui().invoke_clicked(0, 2, false, false);
    screen.key(Key::Delete);
    screen.answer("Delete “.secret.txt” for good?", "Delete");
    screen.until("it's gone", |screen| screen.names()[1..] == ["a", "b"]);
    screen.ui().invoke_clicked(0, 1, false, false);
    screen.ui().invoke_preview_acted();
    screen.until("it's back", |screen| screen.names().len() == 2);
    assert!(there(desk.home.join("Old/a.txt")));
    assert!(!there(desk.home.join("Old/.secret.txt")));
    let left: Vec<_> = trashed().into_iter().filter_map(|one| one.from).collect();
    assert_eq!(left.len(), 2);
    assert!(left.contains(&desk.home.join("Old/b.jpg")));
}

fn icon_size(desk: &Desk) {
    for i in 0..200 {
        desk.file(&format!("Size/{i}.txt"), "a");
    }
    let mut screen = desk.open(&desk.home.join("Size"));
    let first = screen.ui().get_picture();
    let at = (400., 300.);
    screen.hold(Key::Control);
    screen.wheel(at, 60.);
    let second = screen.ui().get_picture();
    assert!(second > first);
    assert!(likes(desk).contains("\"picture\":42"), "{}", likes(desk));
    // A touchpad says the same in small pieces.
    (0..9).for_each(|_| screen.wheel(at, -6.));
    assert_eq!(screen.ui().get_picture(), second);
    (0..2).for_each(|_| screen.wheel(at, -6.));
    assert_eq!(screen.ui().get_picture(), first);
    // It ends at both ends.
    (0..20).for_each(|_| screen.wheel(at, 60.));
    assert_eq!(screen.ui().get_picture(), 1.);
    (0..20).for_each(|_| screen.wheel(at, -60.));
    assert_eq!(screen.ui().get_picture(), 0.);
    screen.let_go(Key::Control);
    // Without Ctrl it scrolls.
    screen.wheel(at, -60.);
    assert_eq!(screen.ui().get_picture(), 0.);
    let screen = desk.open(&desk.home.join("Size"));
    assert_eq!(screen.ui().get_picture(), 0.);
}

fn typing_a_path(desk: &Desk) {
    desk.file("Way/Deep/a.txt", "a");
    desk.file("Way/Deep/b.txt", "b");
    let mut screen = list(desk, &desk.home.join("Way"));
    // Three ways to begin, and what is there can be typed over at once.
    screen.ctrl('l');
    assert!(screen.ui().get_types_path());
    screen.write("~/Way/Deep");
    screen.key(Key::Return);
    assert_eq!(screen.way(), ["Home", "Way", "Deep"]);
    assert!(!screen.ui().get_types_path());
    screen.with(&[Key::Alt], Key::F4);
    assert!(!screen.ui().get_types_path(), "that closes a window");
    screen.hold(Key::Alt);
    screen.write("d");
    screen.let_go(Key::Alt);
    assert!(screen.ui().get_types_path());
    // While typing, the keys belong to the words.
    screen.ctrl('a');
    screen.key(Key::Delete);
    screen.with(&[Key::Control], Key::Backspace);
    screen.with(&[Key::Alt], Key::UpArrow);
    screen.with(&[Key::Control], Key::UpArrow);
    assert_eq!(screen.names(), ["a.txt", "b.txt"]);
    assert_eq!(screen.way(), ["Home", "Way", "Deep"]);
    // Nowhere: it stays, to be put right.
    screen.write("/no/such/place");
    screen.key(Key::Return);
    assert!(screen.ui().get_types_path());
    screen.key(Key::Escape);
    assert!(!screen.ui().get_types_path());
    // The keyboard is back with the files.
    screen.key(Key::DownArrow);
    assert_eq!(screen.chosen(), ["a.txt"]);
    screen.key(Key::F4);
    screen.write("..");
    screen.key(Key::Return);
    assert_eq!(screen.way(), ["Home", "Way"]);
    // A file: its folder, with it chosen.
    screen.key(Key::F4);
    screen.write("Deep/b.txt");
    screen.key(Key::Return);
    assert_eq!(screen.way(), ["Home", "Way", "Deep"]);
    assert_eq!(screen.chosen(), ["b.txt"]);
    screen.with(&[Key::Alt], Key::LeftArrow);
    assert_eq!(screen.way(), ["Home", "Way"]);
    // A click somewhere else ends it.
    screen.ctrl('l');
    screen.click(in_list(3));
    assert!(!screen.ui().get_types_path());
}

fn deleting_for_good(desk: &Desk) {
    for name in ["a", "b", "c", "d"] {
        desk.file(&format!("Good/{name}.txt"), "a");
    }
    desk.file("Good/Full/x.txt", "x");
    let good = desk.home.join("Good");
    let mut screen = list(desk, &good);
    let press = |screen: &mut Screen| screen.with(&[Key::Shift], Key::Delete);
    press(&mut screen);
    screen.wait(100);
    assert_eq!(screen.question(), None, "nothing is chosen");
    let row = screen.row("a.txt") as i32;
    screen.ui().invoke_clicked(0, row, false, false);
    press(&mut screen);
    screen.answer("Delete “a.txt” for good?", "Cancel");
    screen.wait(300);
    assert!(there(good.join("a.txt")));
    press(&mut screen);
    screen.answer("Delete “a.txt” for good?", "Delete");
    screen.until("gone", |screen| screen.names().len() == 4);
    let row = screen.row("Full") as i32;
    screen.ui().invoke_clicked(0, row, false, false);
    let row = screen.row("b.txt") as i32;
    screen.ui().invoke_clicked(0, row, true, false);
    press(&mut screen);
    screen.answer("Delete 2 items for good?", "Delete");
    screen.until("gone", |screen| screen.names() == ["c.txt", "d.txt"]);
    screen.until("it ended", |screen| !screen.files.is_working());
    assert!(!there(good.join("Full")));
    let bin = desk.home.join(".local/share/Trash/files");
    assert_eq!(fs::read_dir(bin).unwrap().count(), 0);
    // Nothing of it can be undone.
    screen.ctrl('z');
    screen.wait(300);
    assert_eq!(screen.names(), ["c.txt", "d.txt"]);
    // Without Shift it is the Trash, as always.
    let row = screen.row("c.txt") as i32;
    screen.ui().invoke_clicked(0, row, false, false);
    screen.key(Key::Delete);
    screen.until("in the trash", |screen| screen.names() == ["d.txt"]);
    screen.ctrl('z');
    screen.until("back", |screen| screen.names().len() == 2);
}

fn by_keyboard(desk: &Desk) {
    for name in ["a", "b", "c", "d"] {
        desk.file(&format!("Hands/{name}.txt"), "a");
    }
    desk.folder("Hands/In");
    let hands = desk.home.join("Hands");
    const CTRL: &[Key] = &[Key::Control];
    const BOTH: &[Key] = &[Key::Control, Key::Shift];
    for view in 0..3 {
        let mut screen = desk.open(&hands);
        screen.ui().invoke_viewed(view);
        screen.turn();
        let chosen = |screen: &Screen| match view {
            2 => screen.columns()[screen.ui().get_active() as usize]
                .1
                .clone(),
            _ => screen.chosen(),
        };
        let (next, toggle) = match view {
            0 => (Key::RightArrow, ' '),
            _ => (Key::DownArrow, ' '),
        };
        // Here and there one, with others in between.
        screen.write("a.t");
        assert_eq!(chosen(&screen), ["a.txt"]);
        screen.with(BOTH, next);
        screen.with(BOTH, next);
        assert_eq!(chosen(&screen), ["a.txt"], "view {view}");
        screen.ctrl(toggle);
        assert_eq!(chosen(&screen), ["a.txt", "c.txt"], "view {view}");
        screen.ctrl(toggle);
        assert_eq!(chosen(&screen), ["a.txt"]);
        screen.ctrl(toggle);
        // Both keys for the menu, and it is about the chosen ones.
        let open = |screen: &Screen| screen.ui().global::<ui::Menus>().get_open();
        for held in [&[][..], &[Key::Shift][..]] {
            screen.with(held, if held.is_empty() { Key::Menu } else { Key::F10 });
            assert!(open(&screen), "view {view}");
            screen.key(Key::Escape);
            screen.wait(300);
            assert_eq!(chosen(&screen), ["a.txt", "c.txt"]);
        }
        // The preview.
        for on in [false, true] {
            screen.hold(Key::Alt);
            screen.write("p");
            screen.let_go(Key::Alt);
            assert_eq!(screen.ui().get_preview(), on);
        }
        if view == 2 {
            continue;
        }
        // Into a folder and out.
        screen.wait(1000);
        screen.write("In");
        screen.with(CTRL, Key::DownArrow);
        assert_eq!(screen.way(), ["Home", "Hands", "In"], "view {view}");
        screen.with(CTRL, Key::UpArrow);
        assert_eq!(screen.way(), ["Home", "Hands"]);
        assert_eq!(chosen(&screen), ["In"]);
    }
}

/// What the window of its own is asked to be about.
fn properties(desk: &Desk) {
    desk.file("here/a.txt", "a");
    desk.file("here/b.txt", "b");
    let here = desk.home.join("here");
    let (keeper, ..) = slow();
    let mut screen = list(desk, &here);
    screen.files.sticks_are(keeper.clone(), Vec::new());
    let asked = || std::mem::take(&mut *keeper.properties.lock().unwrap());
    // Nothing is chosen: the folder.
    screen.ctrl('i');
    assert_eq!(asked(), [Of::Things(vec![here.clone()])]);
    let row = screen.row("a.txt") as i32;
    screen.ui().invoke_clicked(0, row, false, false);
    screen.with(&[Key::Alt], Key::Return);
    assert_eq!(asked(), [Of::Things(vec![here.join("a.txt")])]);
    screen.ctrl('a');
    // As large as Caps Lock makes them.
    screen.ctrl('I');
    let both = vec![here.join("a.txt"), here.join("b.txt")];
    assert_eq!(asked(), [Of::Things(both)]);
}
