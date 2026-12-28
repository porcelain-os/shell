//! The Text Editor, with real keys and clicks, as far as it goes without a screen.

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::{Desk, Screen};
use porcelain_files::text::{Start, TextApp, open};
use porcelain_files::ui;
use porcelain_ui::config::After;
use slint::platform::{Key, PointerEventButton};
use slint::{ComponentHandle as _, Model as _};

type Text = Screen<TextApp>;

const SIZE: (f32, f32) = (700., 460.);

fn show(desk: &Desk, files: &[&Path], tabs: bool) -> Text {
    let start = Start {
        files: files.iter().map(|path| path.to_path_buf()).collect(),
        left: false,
    };
    let text = open(start, tabs).unwrap().expect("a window");
    let mut screen = desk.show(text, SIZE, 1.);
    screen.until("it is read", |screen| !screen.files.window.get_opening());
    screen
}

fn rows(screen: &Text) -> Vec<String> {
    let rows = screen.files.window.get_rows();
    rows.iter().map(|row| row.text.to_string()).collect()
}

fn name(screen: &Text) -> String {
    screen.files.window.get_name().into()
}

fn ctrl_key(screen: &mut Text, key: Key) {
    screen.with(&[Key::Control], key);
}

fn saved(screen: &mut Text, path: &Path, text: &str) {
    screen.ctrl('s');
    screen.until("it is saved", |screen| {
        !name(screen).ends_with('•') && fs::read_to_string(path).is_ok_and(|now| now == text)
    });
}

fn question(screen: &mut Text) -> String {
    screen.until("it asks", |screen| {
        screen.files.window.global::<ui::Dialogs>().get_open()
    });
    let dialogs = screen.files.window.global::<ui::Dialogs>();
    dialogs.get_question().title.into()
}

fn answer(screen: &mut Text, button: i32) {
    let dialogs = screen.files.window.global::<ui::Dialogs>();
    dialogs.invoke_reply(button);
    screen.wait(30);
}

/// Where a letter of a row is, about.
fn spot(screen: &Text, row: usize, x: f32) -> (f32, f32) {
    let window = &screen.files.window;
    let row = window.get_rows().row_data(row).unwrap();
    let y = row.y + window.get_row_height() / 2.;
    (window.get_text_x() + row.x + x, window.get_text_y() + y)
}

fn chosen(screen: &mut Text) -> Option<String> {
    screen.ctrl('c');
    slint_clipboard(screen)
}

fn slint_clipboard(screen: &Text) -> Option<String> {
    use slint::private_unstable_api::re_exports::WindowInner;
    let window = WindowInner::from_pub(screen.files.window.window());
    let platform = window.context().platform();
    platform.clipboard_text(slint::platform::Clipboard::DefaultClipboard)
}

fn left_behind(desk: &Desk) -> Vec<PathBuf> {
    let folder = desk.home.join(".local/state/porcelain/text-editor");
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let paths = entries.map(|entry| entry.path());
    paths
        .filter(|path| path.extension().is_none_or(|ending| ending != "lock"))
        .filter(|path| path.is_file() && fs::metadata(path).unwrap().len() > 0)
        .collect()
}

#[test]
fn the_editor() {
    let desk = Desk::new();
    writes(&desk);
    chooses(&desk);
    looks(&desk);
    finds(&desk);
    keeps(&desk);
    asks(&desk);
    saves_by_itself(&desk);
    others_change_it(&desk);
    has_tabs(&desk);
    encodes(&desk);
}

fn writes(desk: &Desk) {
    let path = desk.file("Notes.txt", "One\nTwo\nThree");
    let mut screen = show(desk, &[&path], false);
    assert_eq!(name(&screen), "Notes");
    assert_eq!(rows(&screen), ["One", "Two", "Three"]);
    assert!(!screen.files.window.get_has_tabs());
    screen.write("Příliš ");
    assert_eq!(rows(&screen)[0], "Příliš One");
    assert_eq!(name(&screen), "Notes •");
    screen.key(Key::End);
    screen.key(Key::Return);
    screen.write("new");
    assert_eq!(rows(&screen), ["Příliš One", "new", "Two", "Three"]);
    screen.key(Key::Backspace);
    screen.key(Key::LeftArrow);
    screen.key(Key::Delete);
    assert_eq!(rows(&screen)[1], "n");
    saved(&mut screen, &path, "Příliš One\nn\nTwo\nThree");
    // Taken back until it is what it was, and further on again.
    for _ in 0..9 {
        screen.ctrl('z');
    }
    assert_eq!(rows(&screen), ["One", "Two", "Three"]);
    assert_eq!(name(&screen), "Notes •");
    for _ in 0..9 {
        screen.ctrl('y');
    }
    assert_eq!(rows(&screen)[1], "n");
    assert_eq!(name(&screen), "Notes");
    ctrl_key(&mut screen, Key::Home);
    ctrl_key(&mut screen, Key::Delete);
    assert_eq!(rows(&screen)[0], "One");
    screen.with(&[Key::Alt], Key::DownArrow);
    assert_eq!(rows(&screen)[..2], ["n", "One"]);
    // Date and time.
    ctrl_key(&mut screen, Key::End);
    screen.key(Key::F5);
    assert!(rows(&screen)[3].starts_with("Three"));
    assert!(rows(&screen)[3].len() > 15);
}

fn chooses(desk: &Desk) {
    let path = desk.file("Words.txt", "alpha beta gamma\nsecond line\n\nlast");
    let mut screen = show(desk, &[&path], false);
    let second = spot(&screen, 0, 50.);
    screen.click(second);
    screen.click(second);
    assert_eq!(chosen(&mut screen).as_deref(), Some("beta"));
    screen.click(second);
    assert_eq!(chosen(&mut screen).as_deref(), Some("alpha beta gamma\n"));
    screen.wait(450);
    let (from, to) = (spot(&screen, 0, 0.), spot(&screen, 1, 300.));
    screen.drag(from, to);
    let all = Some("alpha beta gamma\nsecond line");
    assert_eq!(chosen(&mut screen).as_deref(), all);
    // Pasted over itself, and at the end with the middle button: that one takes what is chosen.
    screen.ctrl('v');
    assert_eq!(rows(&screen).len(), 3);
    screen.with(&[Key::Shift], Key::Home);
    assert_eq!(chosen(&mut screen).as_deref(), Some("second line"));
    let end = spot(&screen, 2, 200.);
    screen.press(end.0, end.1, PointerEventButton::Middle);
    screen.release(end.0, end.1, PointerEventButton::Middle);
    assert_eq!(rows(&screen)[2], "lastsecond line");
    screen.ctrl('a');
    screen.ctrl('X');
    assert!(rows(&screen).is_empty());
    screen.ctrl('v');
    assert_eq!(rows(&screen).len(), 3);
    // Shift and the arrows.
    ctrl_key(&mut screen, Key::Home);
    screen.with(&[Key::Control, Key::Shift], Key::RightArrow);
    assert_eq!(
        chosen(&mut screen)
            .map(|text| text.trim().to_owned())
            .as_deref(),
        Some("alpha")
    );
    screen.with(&[Key::Shift], Key::DownArrow);
    screen.key(Key::RightArrow);
    screen.write("|");
    assert!(rows(&screen)[1].contains('|'));
    // Several lines go in and out together.
    screen.ctrl('a');
    screen.key(Key::Tab);
    screen.with(&[Key::Shift], Key::Backtab);
    assert!(rows(&screen)[0].starts_with("alpha"));
}

fn looks(desk: &Desk) {
    let long = "word ".repeat(200);
    let path = desk.file("Long.txt", format!("a\tb\n{long}\nend\u{1f600}"));
    let mut screen = show(desk, &[&path], false);
    // A tab goes to the next stop, and what is behind it stands alone.
    let first = screen.files.window.get_rows().row_data(0).unwrap();
    let second = screen.files.window.get_rows().row_data(1).unwrap();
    assert_eq!((first.text.as_str(), second.text.as_str()), ("a", "b"));
    assert!(second.x > first.x + 10. && second.y == first.y);
    assert!(rows(&screen).len() > 8, "it wraps");
    // At the end of a row the caret stays in that row.
    screen.key(Key::DownArrow);
    screen.key(Key::End);
    let y = screen.files.window.get_caret_y();
    assert!(screen.files.window.get_caret_x() > 300.);
    screen.key(Key::Home);
    assert_eq!(screen.files.window.get_caret_y(), y);
    screen.key(Key::DownArrow);
    let row = screen.files.window.get_row_height();
    assert_eq!(screen.files.window.get_caret_y(), y + row);
    // Letters get larger and smaller, for the next window, too.
    screen.ctrl('+');
    assert!(screen.files.window.get_row_height() > row);
    let next = show(desk, &[], false);
    assert!(next.files.window.get_row_height() > row);
    drop(next);
    screen.ctrl('0');
    assert_eq!(screen.files.window.get_row_height(), row);
    // To the end of a long file and back.
    let lines: String = (1..=5000).map(|n| format!("line {n}\n")).collect();
    let path = desk.file("Lines.txt", &lines);
    let mut screen = show(desk, &[&path], false);
    ctrl_key(&mut screen, Key::End);
    assert_eq!(rows(&screen).last().unwrap(), "line 5000");
    screen.wheel((200., 200.), 120.);
    screen.wheel((200., 200.), 6000.);
    assert!(rows(&screen)[0] != "line 1");
    ctrl_key(&mut screen, Key::Home);
    assert_eq!(rows(&screen)[0], "line 1");
    screen.key(Key::PageDown);
    screen.key(Key::PageUp);
    screen.write("x");
    assert_eq!(rows(&screen)[0], "xline 1");
    screen.wheel((200., 200.), -60.);
    screen.wheel((200., 200.), 600.);
    assert_eq!(rows(&screen)[0], "xline 1");
    // The scroll bar, down to the end.
    screen.drag((SIZE.0 - 6., 15.), (SIZE.0 - 6., SIZE.1 + 40.));
    assert_eq!(rows(&screen).last().unwrap(), "line 5000");
}

fn finds(desk: &Desk) {
    let path = desk.file("Find.txt", "Bergen\nOslo bergen\nBergen, Bergen");
    let mut screen = show(desk, &[&path], false);
    screen.ctrl('f');
    screen.write("berg");
    screen.until("they are found", |screen| {
        screen.files.window.get_found() == 4
    });
    let window = screen.files.window.as_weak();
    let at = move || window.unwrap().get_found_at();
    assert_eq!(at(), 0);
    assert_eq!(screen.files.window.get_marks().row_count(), 4);
    screen.key(Key::Return);
    assert_eq!(at(), 1);
    screen.key(Key::F3);
    screen.key(Key::F3);
    screen.key(Key::F3);
    assert_eq!(at(), 0, "from the last one to the first");
    screen.files.window.set_with("Tr".into());
    screen.files.window.invoke_replaced(false);
    assert_eq!(rows(&screen)[0], "Tren");
    screen.until("three are left", |screen| {
        screen.files.window.get_found() == 3
    });
    screen.files.window.invoke_replaced(true);
    assert_eq!(rows(&screen), ["Tren", "Oslo Tren", "Tren, Tren"]);
    screen.key(Key::Escape);
    assert!(!screen.files.window.get_finds());
    screen.ctrl('z');
    assert_eq!(rows(&screen)[1], "Oslo bergen");
}

fn keeps(desk: &Desk) {
    let mut screen = show(desk, &[], false);
    assert_eq!(name(&screen), "Untitled");
    screen.write("Not saved yet");
    assert_eq!(name(&screen), "Untitled •");
    screen.wait(2300);
    assert_eq!(left_behind(desk).len(), 1);
    // As if it had crashed.
    drop(screen);
    let mut screen = show(desk, &[], false);
    assert_eq!(rows(&screen), ["Not saved yet"]);
    assert_eq!(name(&screen), "Untitled •");
    screen.write("!");
    assert_eq!(rows(&screen), ["Not saved yet!"]);
    screen.ctrl('w');
    assert_eq!(question(&mut screen), "Save “Untitled”?");
    answer(&mut screen, 1);
    assert!(screen.files.window.window().is_visible());
    screen.ctrl('w');
    question(&mut screen);
    answer(&mut screen, 0);
    assert!(!screen.files.window.window().is_visible());
    assert!(left_behind(desk).is_empty(), "{:?}", left_behind(desk));
}

fn asks(desk: &Desk) {
    // It ends in the middle of saving, over the old text because that has two names.
    let path = desk.file("Long.txt", "long ".repeat(2_000_000));
    fs::hard_link(&path, desk.home.join("Second.txt")).unwrap();
    let mut screen = show(desk, &[&path], false);
    screen.write("a ");
    screen.files.window.invoke_act("save".into());
    screen.files.app.end();
    let now = fs::read_to_string(&path).unwrap();
    assert!(now.starts_with("a long") && now.len() == 10_000_002);
    assert!(left_behind(desk).is_empty());
    drop(screen);
    let path = desk.file("Asks.txt", "x");
    let mut screen = show(desk, &[&path], false);
    screen.write("y");
    screen.ctrl('w');
    question(&mut screen);
    answer(&mut screen, 2);
    screen.until("it is closed", |screen| {
        !screen.files.window.window().is_visible()
    });
    assert_eq!(fs::read_to_string(&path).unwrap(), "yx");
    // Something else than text isn't opened.
    let path = desk.file("photo.jpg", b"\xff\xd8\0\0\0");
    let mut screen = show(desk, &[&path], false);
    assert_eq!(question(&mut screen), "“photo.jpg” didn't open");
    answer(&mut screen, 0);
    assert!(!screen.files.window.window().is_visible());
    // A name that isn't there yet.
    let path = desk.home.join("New.md");
    let mut screen = show(desk, &[&path], false);
    assert_eq!(name(&screen), "New.md");
    screen.write("# Hi");
    saved(&mut screen, &path, "# Hi");
}

fn saves_by_itself(desk: &Desk) {
    let path = desk.file("Itself.txt", "one");
    let mut screen = show(desk, &[&path], false);
    screen.write("a ");
    screen.wait(300);
    assert_eq!(fs::read_to_string(&path).unwrap(), "one");
    let soon = After::minutes(0.2 / 60.);
    screen.files.app.save_after(soon);
    screen.until("it is saved", |screen| name(screen) == "Itself");
    assert_eq!(fs::read_to_string(&path).unwrap(), "a one");
    screen.write("b ");
    screen.until("it is saved again", |screen| name(screen) == "Itself");
    assert_eq!(fs::read_to_string(&path).unwrap(), "a b one");
    // Not over what another program wrote.
    fs::write(&path, "theirs").unwrap();
    screen.write("c ");
    screen.wait(600);
    assert_eq!(fs::read_to_string(&path).unwrap(), "theirs");
    screen.ctrl('w');
    question(&mut screen);
    answer(&mut screen, 0);
    // A text without a name has no place to go.
    let mut screen = show(desk, &[], false);
    screen.files.app.save_after(soon);
    screen.write("x");
    screen.wait(600);
    assert_eq!(name(&screen), "Untitled •");
    screen.ctrl('w');
    question(&mut screen);
    answer(&mut screen, 0);
}

fn others_change_it(desk: &Desk) {
    let path = desk.file("Shared.txt", "one");
    let mut screen = show(desk, &[&path], false);
    fs::write(&path, "two\nlines").unwrap();
    screen.files.window.invoke_focused(true);
    screen.until("it is read again", |screen| {
        rows(screen) == ["two", "lines"]
    });
    assert_eq!(name(&screen), "Shared");
    screen.write("my ");
    fs::write(&path, "three").unwrap();
    screen.files.window.invoke_focused(true);
    assert_eq!(rows(&screen), ["my two", "lines"]);
    assert_eq!(screen.files.window.get_note(), "Changed by another program");
    screen.ctrl('s');
    assert_eq!(question(&mut screen), "Save over “Shared”?");
    answer(&mut screen, 0);
    assert_eq!(fs::read_to_string(&path).unwrap(), "three");
    screen.files.window.invoke_note_acted();
    screen.until("it is loaded", |screen| rows(screen) == ["three"]);
    assert_eq!(screen.files.window.get_note(), "");
}

fn has_tabs(desk: &Desk) {
    let (a, b) = (
        desk.file("A.txt", "first"),
        desk.file("B.txt", "second two"),
    );
    let mut screen = show(desk, &[&a, &b], true);
    assert!(screen.files.window.get_has_tabs());
    assert_eq!(
        screen.files.window.get_tabs().iter().collect::<Vec<_>>(),
        ["A", "B"]
    );
    assert_eq!(rows(&screen), ["first"]);
    ctrl_key(&mut screen, Key::Tab);
    assert_eq!(rows(&screen), ["second two"]);
    screen.until("the words are counted", |screen| {
        screen.files.window.get_count() == "2 words"
    });
    assert_eq!(screen.files.window.get_place(), "Line 1, column 1");
    screen.write("a ");
    screen.ctrl('1');
    assert_eq!(rows(&screen), ["first"]);
    screen.ctrl('2');
    assert_eq!(rows(&screen), ["a second two"]);
    screen.ctrl('t');
    assert_eq!(screen.files.window.get_tabs().row_count(), 3);
    screen.write("new");
    screen.ctrl('w');
    question(&mut screen);
    answer(&mut screen, 0);
    assert_eq!(screen.files.window.get_tabs().row_count(), 2);
    // What is written while a tab is saved to be closed isn't lost with it.
    screen.write("b");
    screen.ctrl('w');
    question(&mut screen);
    let dialogs = screen.files.window.global::<ui::Dialogs>();
    dialogs.invoke_reply(2);
    // Now it is being saved, but the window hasn't heard yet that it is done.
    slint::platform::update_timers_and_animations();
    screen.files.window.invoke_typed("late ".into());
    assert_eq!(question(&mut screen), "Save “B”?");
    assert_eq!(screen.files.window.get_tabs().row_count(), 2);
    assert_eq!(fs::read_to_string(&b).unwrap(), "a bsecond two");
    answer(&mut screen, 1);
    assert_eq!(rows(&screen), ["a blate second two"]);
    // Asked for twice in a row, the second one counts, too.
    screen.files.window.invoke_act("save".into());
    screen.files.window.invoke_typed("er ".into());
    screen.files.window.invoke_act("save".into());
    screen.until("both are saved", |screen| {
        !name(screen).ends_with('•')
            && fs::read_to_string(&b).is_ok_and(|now| now == "a blate er second two")
    });
    assert!(left_behind(desk).is_empty());
    screen.write("d");
    // Both are asked about at once, and saved one after the other.
    screen.ctrl('1');
    screen.write("c ");
    screen
        .files
        .window
        .window()
        .dispatch_event(slint::platform::WindowEvent::CloseRequested);
    assert_eq!(question(&mut screen), "Save 2 files?");
    answer(&mut screen, 2);
    screen.until("it is closed", |screen| {
        !screen.files.window.window().is_visible()
    });
    assert_eq!(fs::read_to_string(&a).unwrap(), "c first");
    assert!(fs::read_to_string(&b).unwrap().contains("second two"));
    assert!(left_behind(desk).is_empty());
}

fn encodes(desk: &Desk) {
    // "Žluť" from an old Windows.
    let path = desk.file("Old.txt", b"\x8elu\x9d \xf8eka\r\nk\xf9\xf2\r\n");
    let mut screen = show(desk, &[&path], false);
    assert_eq!(rows(&screen), ["Žluť řeka", "kůň"]);
    screen.write("x");
    screen.ctrl('s');
    screen.until("it is saved", |screen| name(screen) == "Old");
    assert_eq!(
        fs::read(&path).unwrap(),
        b"x\x8elu\x9d \xf8eka\r\nk\xf9\xf2\r\n"
    );
    screen.write("\u{65e5}");
    screen.ctrl('s');
    assert_eq!(question(&mut screen), "Save as UTF-8?");
    answer(&mut screen, 1);
    screen.until("it is saved", |screen| name(screen) == "Old");
    let now = fs::read_to_string(&path).unwrap();
    assert_eq!(now, "x\u{65e5}Žluť řeka\r\nkůň\r\n");
}
