//! The Viewer's window for documents, with real keys and clicks, as far as it goes without a
//! screen. The reader runs without its room here; porcelain-pdf's tests and
//! porcelain/test-viewer.sh have the real one.

mod common;
#[path = "../../porcelain-pdf/tests/sample/mod.rs"]
mod sample;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use common::{Desk, Screen};
use porcelain_disks::{Trouble as DiskTrouble, Volume};
use porcelain_files::paper::{Paper, open};
use porcelain_files::properties::Of;
use porcelain_files::sticks::Keeper;
use porcelain_files::ui;
use porcelain_pdf::Bare;
use slint::platform::{Clipboard, Key, PointerEventButton};
use slint::{ComponentHandle as _, Model as _};

type View = Screen<Paper>;

const SIZE: (f32, f32) = (760., 636.);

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

const PAGES: [&str; 8] = [
    "A week along the coast\nEight days by ferry",
    "The first crossing\nThe ferry leaves at eight\nand follows the shore",
    "Up behind the church\nA steep path",
    "The long evening",
    "Back to the harbour\nThe last ferry waits",
    "Bread and salt",
    "Rain on the roof",
    "Home again",
];

fn show(desk: &Desk, path: &Path) -> (View, Arc<Asked>) {
    show_as(desk, path, SIZE, 1.)
}

fn show_as(desk: &Desk, path: &Path, size: (f32, f32), scale: f32) -> (View, Arc<Asked>) {
    let asked = Arc::new(Asked::default());
    let paper = open(path.into(), Arc::new(Bare), asked.clone()).unwrap();
    (desk.show(paper, size, scale), asked)
}

fn rows(screen: &View) -> Vec<ui::PaperPage> {
    let pages = screen.files.window.get_pages();
    pages.iter().filter(|page| page.shown).collect()
}

#[track_caller]
fn row(screen: &View, number: i32) -> ui::PaperPage {
    let row = rows(screen).into_iter().find(|page| page.number == number);
    row.unwrap_or_else(|| panic!("page {number} isn't shown"))
}

/// Everything that is seen was drawn, and its words are known.
fn settle(screen: &mut View) {
    screen.until("the pages are drawn", |screen| {
        let rows = rows(screen);
        !rows.is_empty() && rows.iter().all(|page| page.has_picture || page.failed)
    });
    screen.wait(120);
}

fn at(screen: &View) -> i32 {
    screen.files.window.get_at() + 1
}

/// Where a line of the sample's text is in the window: `at` is how far along, in letters.
fn line(screen: &View, page: i32, line: usize, along: f32) -> (f32, f32) {
    let row = row(screen, page);
    let by = row.width / 595.;
    let x = row.x + (60. + along * 12.) * by;
    let y = row.y + (842. - 760. + line as f32 * 30. - 7.) * by;
    (x + screen.files.window.get_room_x(), y)
}

fn copied(screen: &View, which: Clipboard) -> String {
    use slint::private_unstable_api::re_exports::WindowInner;
    let inner = WindowInner::from_pub(screen.files.window.window());
    let text = inner.context().platform().clipboard_text(which);
    text.unwrap_or_default()
}

fn save(screen: &mut View, name: &str) {
    if let Some(folder) = std::env::var_os("PAPER_PICTURES") {
        screen.save(&PathBuf::from(folder).join(format!("{name}.png")));
    }
}

fn everything(desk: &Desk) {
    let path = desk.file("coast.pdf", sample::pdf(&PAGES));
    let (mut screen, asked) = show(desk, &path);
    settle(&mut screen);
    let window = screen.files.window.clone_strong();
    assert_eq!(window.get_name(), "coast.pdf");
    assert_eq!((window.get_count(), at(&screen)), (8, 1));
    assert_eq!(window.get_zoom(), "104%");
    let page = row(&screen, 1);
    assert_eq!((page.x, page.y, page.width), (70., 0., 620.));
    // As many pixels as on the screen.
    assert_eq!(page.picture.size().width, 620);
    save(&mut screen, "1-first");

    // Keys go through it.
    screen.key(Key::PageDown);
    screen.wait(400);
    assert_eq!((at(&screen), row(&screen, 2).y), (2, 0.));
    screen.key(Key::DownArrow);
    screen.wait(400);
    assert!(row(&screen, 2).y < -50.);
    // First to the start of this page, then to the one before.
    screen.key(Key::PageUp);
    screen.wait(400);
    assert_eq!((at(&screen), row(&screen, 2).y), (2, 0.));
    screen.key(Key::PageUp);
    screen.key(Key::End);
    screen.wait(400);
    assert_eq!(at(&screen), 8);
    let last = row(&screen, 8);
    assert_eq!(last.y + last.height, 636.);
    screen.key(Key::Home);
    screen.wait(400);
    assert_eq!((at(&screen), row(&screen, 1).y), (1, 0.));
    screen.wheel((300., 300.), -900.);
    assert_eq!(at(&screen), 2);
    settle(&mut screen);

    // Larger, and what is seen stays sharp.
    screen.ctrl('0');
    screen.key(Key::Home);
    for _ in 0..12 {
        screen.ctrl('+');
    }
    screen.wait(400);
    assert_eq!(window.get_zoom(), "800%");
    screen.until("the part that is seen is sharp", |screen| {
        rows(screen).iter().any(|page| page.has_part)
    });
    let page = rows(&screen)
        .into_iter()
        .find(|page| page.has_part)
        .unwrap();
    assert_eq!(page.part.size().width as f32, page.part_width);
    assert!(page.part_width < 1200. && page.part_x + page.x <= 0.);
    assert!(page.part_x + page.x + page.part_width >= 760.);
    save(&mut screen, "2-large");
    screen.drag((300., 300.), (500., 320.));
    assert_eq!(row(&screen, page.number).x, page.x + 200.);
    screen.ctrl('0');
    screen.wait(400);
    assert_eq!(window.get_zoom(), "104%");
    screen.key(Key::Home);
    screen.wait(400);
    settle(&mut screen);

    words(&mut screen);
    finds(&mut screen);

    // The list at the side.
    window.invoke_act("list".into());
    screen.until("small pages", |screen| {
        let small = screen.files.window.get_small_pages();
        (0..3).all(|i| small.row_data(i).unwrap().has_picture)
    });
    settle(&mut screen);
    save(&mut screen, "5-list");
    screen.click((86., 182. + 60.));
    screen.wait(400);
    assert_eq!((at(&screen), row(&screen, 2).y), (2, 0.));
    screen.key(Key::End);
    screen.wait(400);
    // The list comes along.
    assert!(window.get_list_at() < -500.);
    window.invoke_act("list".into());

    // Full screen has whole pages.
    screen.key(Key::Home);
    screen.key(Key::F11);
    screen.wait(400);
    let page = row(&screen, 1);
    assert_eq!((rows(&screen).len(), page.y, page.height), (1, 0., 636.));
    settle(&mut screen);
    save(&mut screen, "6-full");
    screen.key(Key::RightArrow);
    screen.write(" ");
    screen.wheel((300., 300.), -60.);
    screen.wait(100);
    assert_eq!(at(&screen), 4);
    screen.key(Key::Escape);
    screen.wait(300);
    assert_eq!((at(&screen), row(&screen, 4).y), (4, 0.));

    screen.with(&[Key::Alt], Key::Return);
    let said = std::mem::take(&mut *asked.0.lock().unwrap());
    assert!(said[0].contains("coast.pdf"), "{said:?}");

    // It opens where it was left, also when it is a little longer by then.
    screen.files.app.end();
    drop(screen);
    let (mut screen, _) = show(desk, &path);
    settle(&mut screen);
    assert_eq!((at(&screen), row(&screen, 4).y), (4, 0.));

    // Another program saves it again, first a part of it.
    let mut more = PAGES.to_vec();
    more.push("One more");
    fs::write(&path, &sample::pdf(&more)[..1100]).unwrap();
    screen.until("only a little is there", |screen| {
        screen.files.window.get_count() < 4
    });
    fs::write(&path, sample::pdf(&more)).unwrap();
    screen.until("the new page is there", |screen| {
        screen.files.window.get_count() == 9
    });
    assert_eq!(at(&screen), 4);
    screen.files.app.end();
}

fn words(screen: &mut View) {
    // From the middle of a word on one page to the next page.
    let from = line(screen, 1, 0, 2.);
    screen.move_to(from.0, from.1);
    assert!(screen.files.window.get_over_words());
    screen.move_to(20., 300.);
    assert!(!screen.files.window.get_over_words());
    screen.drag(from, line(screen, 1, 1, 9.));
    screen.wait(60);
    let chosen = copied(screen, Clipboard::SelectionClipboard);
    assert!(
        chosen.starts_with("week along the coast\nEight"),
        "{chosen:?}"
    );
    assert_eq!(row(screen, 1).marks.row_count(), 2);
    save(screen, "3-chosen");
    screen.ctrl('c');
    assert_eq!(copied(screen, Clipboard::DefaultClipboard), chosen);
    // A double click is a word, a third one the line.
    let word = line(screen, 1, 0, 3.);
    screen.click(word);
    screen.click(word);
    screen.ctrl('c');
    assert_eq!(copied(screen, Clipboard::DefaultClipboard), "week");
    screen.click(word);
    screen.ctrl('c');
    assert_eq!(
        copied(screen, Clipboard::DefaultClipboard),
        "A week along the coast"
    );
    // Pages that nobody has seen yet, too.
    screen.ctrl('a');
    screen.ctrl('c');
    screen.until("all is copied", |screen| {
        copied(screen, Clipboard::DefaultClipboard).ends_with("Home again")
    });
    let all = copied(screen, Clipboard::DefaultClipboard);
    assert_eq!(all, PAGES.join("\n"));
    screen.key(Key::Escape);
    screen.wait(60);
    assert_eq!(row(screen, 1).marks.row_count(), 0);
}

fn finds(screen: &mut View) {
    screen.key(Key::Home);
    screen.wait(400);
    screen.ctrl('f');
    assert!(screen.files.window.get_find_open());
    screen.write("ferry");
    let note = |screen: &View| String::from(screen.files.window.get_find_note());
    screen.until("all are found", |screen| note(screen) == "1 of 3");
    screen.wait(400);
    settle(screen);
    assert_eq!(row(screen, 1).marks.row_count(), 1);
    save(screen, "4-found");
    screen.key(Key::Return);
    assert_eq!(note(screen), "2 of 3");
    screen.wait(400);
    // Not under the field.
    let place = line(screen, 2, 1, 0.);
    assert!((90. ..540.).contains(&place.1), "{place:?}");
    screen.with(&[Key::Shift], Key::Return);
    screen.with(&[Key::Shift], Key::Return);
    assert_eq!(note(screen), "3 of 3");
    screen.wait(400);
    assert_eq!(at(screen), 5);
    screen.ctrl('a');
    screen.write("moon");
    screen.until("nothing is found", |screen| note(screen) == "None");
    screen.key(Key::Escape);
    screen.wait(100);
    assert!(!screen.files.window.get_find_open());
    screen.key(Key::Home);
    screen.wait(400);
    assert_eq!(at(screen), 1);
}

fn locked_ones(desk: &Desk) {
    let from = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../porcelain-pdf/tests/aes.pdf"
    );
    let path = desk.file("locked.pdf", fs::read(from).unwrap());
    let (mut screen, _) = show(desk, &path);
    let window = screen.files.window.clone_strong();
    screen.wait(400);
    assert!(window.get_locked() && !window.get_wrong() && !window.get_has_pages());
    save(&mut screen, "7-locked");
    screen.write("wrong");
    screen.key(Key::Return);
    screen.until("it says so", |screen| screen.files.window.get_wrong());
    screen.ctrl('a');
    screen.write("porcelain");
    screen.key(Key::Return);
    screen.until("it opens", |screen| screen.files.window.get_has_pages());
    assert!(!window.get_locked());
    settle(&mut screen);
    // The keys are for the pages again.
    screen.ctrl('+');
    assert_eq!(window.get_zoom(), "130%");
}

fn broken_ones(desk: &Desk) {
    let path = desk.file("broken.pdf", "%PDF-1.7 and nothing more");
    let (mut screen, _) = show(desk, &path);
    screen.wait(100);
    let window = screen.files.window.clone_strong();
    assert_eq!(window.get_state_title(), "This PDF can't be read");
    save(&mut screen, "8-broken");
    for letter in ['f', 'a', 'c', '+'] {
        screen.ctrl(letter);
    }
    screen.right_click((300., 300.));
    screen.key(Key::PageDown);
    screen.wait(60);
    // It is written again, and right this time.
    fs::write(&path, sample::pdf(&["Whole"])).unwrap();
    screen.until("it opens", |screen| screen.files.window.get_has_pages());
    settle(&mut screen);
    assert_eq!(window.get_state_title(), "");

    let gone = desk.home.join("gone.pdf");
    let (mut screen, _) = show(desk, &gone);
    screen.wait(100);
    let title = screen.files.window.get_state_title();
    assert_eq!(title, "It isn't there anymore");
}

fn odd_shapes(desk: &Desk) {
    let mixed = [
        (842, 595, "0 0 1 rg 100 100 300 200 re f"),
        (595, 842, ""),
        (14_000, 300, "1 0 0 rg 0 0 14000 300 re f"),
        (3, 3, ""),
    ];
    let path = desk.file("shapes.pdf", sample::with_sizes(&mixed));
    let (mut screen, _) = show_as(desk, &path, (1000., 636.), 2.);
    settle(&mut screen);
    assert_eq!(row(&screen, 1).width, 816. / 1.5);
    assert_eq!(row(&screen, 1).picture.size().width, 1088);
    for _ in 0..4 {
        screen.key(Key::PageDown);
        screen.wait(250);
    }
    settle(&mut screen);
    for _ in 0..14 {
        screen.ctrl('+');
    }
    screen.wait(300);
    for _ in 0..30 {
        screen.ctrl('-');
    }
    screen.wait(300);
    settle(&mut screen);
    screen.right_click((500., 300.));
    screen.press(5., 5., PointerEventButton::Left);
    screen.release(5., 5., PointerEventButton::Left);
}

/// One after the other: there is only one clipboard and one set of settings.
#[test]
fn documents() {
    let desk = Desk::new();
    everything(&desk);
    locked_ones(&desk);
    broken_ones(&desk);
    odd_shapes(&desk);
}
