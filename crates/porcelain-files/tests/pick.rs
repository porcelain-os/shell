//! The window that opens and saves files, driven like a person does it. Its pictures:
//! `FILES_PICTURES=folder cargo test --test pick -- --ignored`.

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use common::{Desk, Open, Screen};
use porcelain_files::pick::{Answer, Extra, Pick, Question, Raw, Rule, Type, What, open};
use porcelain_files::ui;
use slint::platform::Key;
use slint::{ComponentHandle as _, Model as _};

impl Open for Pick {
    fn show(&self) {
        self.window.show().unwrap();
    }

    fn waits(&self) -> bool {
        Pick::waits(self)
    }

    fn about(&self) -> String {
        let dialogs = self.window.global::<ui::Dialogs>();
        let asks = dialogs.get_open().then(|| dialogs.get_question());
        let files: Vec<_> = self.window.get_files().iter().collect();
        let files = files.iter().map(|file| (&file.name, file.off, file.chosen));
        format!(
            "{:?} {:?} “{}” question: {asks:?}",
            files.collect::<Vec<_>>(),
            self.window.get_file_name(),
            self.window.get_note(),
        )
    }
}

type Window = Screen<Pick>;
type Step = fn(&Desk);

const SIZE: (f32, f32) = (720., 444.);
// The list: below the toolbar, right of the places.
const LEFT: f32 = 300.;
const FIRST: f32 = 48. + 32. + 16.;

fn ask(what: What) -> Question {
    Question {
        what,
        title: String::new(),
        yes: String::new(),
        app: "test".into(),
        parent: String::new(),
        folder: None,
        types: Vec::new(),
        kind: 0,
        extras: Vec::new(),
    }
}

fn save(name: &str) -> Question {
    ask(What::Save { name: name.into() })
}

fn files(several: bool) -> Question {
    ask(What::Files { several })
}

fn text_or_all() -> Vec<Type> {
    let kind = |name: &str, rules: &[&str]| Type {
        name: name.into(),
        rules: rules
            .iter()
            .map(|rule| Rule::Name((*rule).into()))
            .collect(),
    };
    vec![kind("Text", &["*.txt", "*.md"]), kind("All files", &["*"])]
}

fn show(desk: &Desk, question: Question) -> Window {
    desk.show(open(question).unwrap(), SIZE, 1.)
}

fn in_folder(mut question: Question, folder: &Path) -> Question {
    question.folder = Some(folder.to_path_buf().into());
    question
}

fn all(screen: &Window) -> Vec<ui::File> {
    screen.files.window.get_files().iter().collect()
}

fn names(screen: &Window) -> Vec<String> {
    all(screen)
        .iter()
        .map(|file| file.name.to_string())
        .collect()
}

fn chosen(screen: &Window) -> Vec<String> {
    let all = all(screen);
    let chosen = all.iter().filter(|file| file.chosen);
    chosen.map(|file| file.name.to_string()).collect()
}

fn off(screen: &Window) -> Vec<String> {
    let all = all(screen);
    let off = all.iter().filter(|file| file.off);
    off.map(|file| file.name.to_string()).collect()
}

fn click(screen: &mut Window, name: &str, more: bool, range: bool) {
    let row = row(screen, name);
    screen.files.window.invoke_clicked(row, more, range);
    screen.turn();
}

fn row(screen: &Window, name: &str) -> i32 {
    let names = names(screen);
    let at = names.iter().position(|one| one == name);
    at.unwrap_or_else(|| panic!("no {name} in {names:?}")) as i32
}

fn way(screen: &Window) -> Vec<String> {
    screen
        .files
        .window
        .get_path()
        .iter()
        .map(Into::into)
        .collect()
}

fn note(screen: &Window) -> String {
    screen.files.window.get_note().into()
}

fn ready(screen: &Window) -> bool {
    screen.files.window.get_ready()
}

fn accept(screen: &mut Window) {
    screen.files.window.invoke_accepted();
    screen.turn();
}

fn question(screen: &Window) -> Option<(String, Vec<String>)> {
    let dialogs = screen.files.window.global::<ui::Dialogs>();
    let question = dialogs.get_question();
    let buttons = question.buttons.iter().map(|one| one.text.into());
    dialogs
        .get_open()
        .then(|| (question.title.into(), buttons.collect()))
}

#[track_caller]
fn reply(screen: &mut Window, title: &str, button: &str, words: Option<&str>) {
    screen.until(&format!("the question “{title}”"), |screen| {
        question(screen).is_some_and(|(now, _)| now == title)
    });
    let (_, buttons) = question(screen).unwrap();
    let at = buttons.iter().position(|one| one == button).unwrap();
    let window = screen.files.window.as_weak().unwrap();
    let dialogs = window.global::<ui::Dialogs>();
    if let Some(words) = words {
        dialogs.set_words(words.into());
    }
    dialogs.invoke_reply(at as i32);
    screen.turn();
}

#[track_caller]
fn answer(screen: &mut Window) -> Answer {
    screen.until("an answer", |screen| screen.files.answer().is_some());
    screen.files.answer().unwrap()
}

#[track_caller]
fn answers(screen: &mut Window, paths: &[&Path]) {
    assert_eq!(answer(screen).paths(), paths);
}

/// Slint has one platform for the whole program, so all of it is one test.
#[test]
fn a_person_opens_and_saves() {
    let desk = Desk::new();
    let steps: [(&str, Step); 13] = [
        ("opens one", opens_one),
        ("only what is asked for", only_what_is_asked_for),
        ("several", several),
        ("a folder", a_folder),
        ("saves", saves),
        ("never replaces by itself", never_replaces_by_itself),
        ("odd names", odd_names),
        ("read only", read_only),
        ("saves several", saves_several),
        ("new folder", new_folder),
        ("keys", keys),
        ("remembers", remembers),
        ("follows files", follows_files),
    ];
    let only = std::env::var("FILES_TEST_STEP").ok();
    for (name, step) in steps {
        if only.as_deref().is_none_or(|only| only == name) {
            println!("{name}");
            desk.clean_home();
            step(&desk);
        }
    }
}

fn opens_one(desk: &Desk) {
    let file = desk.file("Documents/a.txt", "a");
    desk.file("Documents/b.txt", "b");
    desk.file("Documents/More/c.txt", "c");
    let mut screen = show(desk, files(false));
    // Nothing said where, so it's the documents.
    assert_eq!(way(&screen), ["Home", "Documents"]);
    assert_eq!(names(&screen), ["More", "a.txt", "b.txt"]);
    assert!(!ready(&screen));
    assert!(!screen.files.window.get_makes_folders());
    // No trash on the left.
    let places = screen.files.window.get_places();
    assert!(places.iter().all(|place| place.text != "Trash"));

    // A real click on the second row.
    screen.click((LEFT, FIRST + 32.));
    assert_eq!(chosen(&screen).len(), 1, "{}", screen.files.about());
    // Not two, even with Ctrl.
    click(&mut screen, "a.txt", false, false);
    click(&mut screen, "b.txt", true, false);
    assert_eq!(chosen(&screen), ["b.txt"]);
    screen.files.window.invoke_everything();
    assert_eq!(chosen(&screen), ["b.txt"]);
    // A folder is gone into, not answered.
    click(&mut screen, "More", false, false);
    assert!(ready(&screen));
    accept(&mut screen);
    assert_eq!(way(&screen), ["Home", "Documents", "More"]);
    assert_eq!(screen.files.answer(), None);
    screen.files.window.invoke_act("back".into());
    screen.turn();
    click(&mut screen, "a.txt", false, false);
    accept(&mut screen);
    answers(&mut screen, &[&file]);
}

fn only_what_is_asked_for(desk: &Desk) {
    for name in ["a.txt", "B.TXT", "c.png", "notes", "Folder/x"] {
        desk.file(&format!("Documents/{name}"), "words");
    }
    desk.file("Documents/data", [1, 0, 2]);
    std::os::unix::fs::symlink("nowhere", desk.home.join("Documents/lost")).unwrap();
    let mut wish = files(true);
    wish.types = text_or_all();
    let mut screen = show(desk, wish.clone());
    assert_eq!(off(&screen), ["c.png", "data", "lost", "notes"]);
    // They can't be chosen in any way.
    click(&mut screen, "c.png", false, false);
    assert!(chosen(&screen).is_empty());
    screen.files.window.invoke_everything();
    screen.turn();
    assert_eq!(chosen(&screen), ["a.txt", "B.TXT"]);
    let png = row(&screen, "c.png");
    screen.files.window.invoke_opened(png);
    screen.turn();
    assert_eq!(screen.files.answer(), None);
    // Another kind.
    screen.files.window.invoke_kind_picked(1);
    screen.turn();
    assert_eq!(off(&screen), ["lost"]);
    click(&mut screen, "c.png", false, false);
    accept(&mut screen);
    assert_eq!(answer(&mut screen).kind, 1);

    // By what the system knows: files without an ending are looked into.
    wish.types[0].rules = vec![Rule::Kind("text/plain".into())];
    let screen = &mut show(desk, wish);
    screen.until("all are known", |screen| {
        off(screen).contains(&"data".into())
    });
    assert!(!off(screen).contains(&"notes".into()), "{:?}", off(screen));
}

fn several(desk: &Desk) {
    let all: Vec<PathBuf> = ["a", "b", "c", "d"]
        .map(|name| desk.file(&format!("Documents/{name}.txt"), name))
        .into();
    desk.folder("Documents/Folder");
    let mut screen = show(desk, files(true));
    click(&mut screen, "a.txt", false, false);
    assert_eq!(note(&screen), "");
    click(&mut screen, "c.txt", false, true);
    assert_eq!(note(&screen), "3 files");
    // A folder isn't one of several files.
    click(&mut screen, "Folder", true, false);
    assert_eq!(chosen(&screen), ["a.txt", "b.txt", "c.txt"]);
    accept(&mut screen);
    let all: Vec<&Path> = all.iter().map(PathBuf::as_path).collect();
    answers(&mut screen, &all[..3]);

    let mut screen = show(desk, files(true));
    screen.wait(30);
    screen.ctrl('a');
    assert_eq!(note(&screen), "4 files");
    screen.key(Key::Return);
    answers(&mut screen, &all);
}

fn a_folder(desk: &Desk) {
    let inner = desk.folder("Documents/Inner");
    desk.file("Documents/a.txt", "a");
    let wish = ask(What::Folders { several: false });
    let mut screen = show(desk, wish.clone());
    assert_eq!(off(&screen), ["a.txt"]);
    // With none chosen it's the one that is open.
    assert!(ready(&screen));
    accept(&mut screen);
    answers(&mut screen, &[&desk.home.join("Documents")]);
    let mut screen = show(desk, wish);
    click(&mut screen, "Inner", false, false);
    accept(&mut screen);
    answers(&mut screen, &[&inner]);
}

fn saves(desk: &Desk) {
    let folder = desk.folder("Documents");
    let mut screen = show(desk, save("Norway.txt"));
    assert_eq!(screen.files.window.get_yes(), "Save");
    // The part before the ending is chosen, and has the keyboard.
    screen.write("Sweden");
    assert_eq!(screen.files.window.get_file_name(), "Sweden.txt");
    screen.key(Key::Return);
    answers(&mut screen, &[&folder.join("Sweden.txt")]);
    // The program writes it, not we.
    assert!(!folder.join("Sweden.txt").exists());

    let mut screen = show(desk, save(""));
    assert!(!ready(&screen));
    screen.key(Key::Return);
    assert_eq!(screen.files.answer(), None);
    screen.key(Key::Escape);
    assert_eq!(screen.files.answer(), None);
}

fn never_replaces_by_itself(desk: &Desk) {
    let old = desk.file("Documents/old.txt", "old");
    desk.folder("Documents/taken.txt");
    let title = "“old.txt” is already there";
    let mut screen = show(desk, save("new.txt"));
    // A click takes the name.
    click(&mut screen, "old.txt", false, false);
    assert_eq!(screen.files.window.get_file_name(), "old.txt");
    accept(&mut screen);
    screen.until("the question", |screen| question(screen).is_some());
    assert_eq!(
        question(&screen),
        Some((title.into(), vec!["Cancel".into(), "Replace".into()]))
    );
    // Someone in a hurry presses Enter again and again.
    for _ in 0..3 {
        screen.key(Key::Return);
        screen.wait(20);
    }
    assert_eq!(screen.files.answer(), None);
    reply(&mut screen, title, "Cancel", None);
    assert_eq!(screen.files.answer(), None);
    // It asks each time.
    accept(&mut screen);
    reply(&mut screen, title, "Replace", None);
    answers(&mut screen, &[&old]);
    assert_eq!(fs::read(&old).unwrap(), b"old");

    // A folder is never replaced.
    let mut screen = show(desk, save("taken.txt"));
    accept(&mut screen);
    reply(&mut screen, "“taken.txt” is already there", "OK", None);
    assert_eq!(screen.files.answer(), None);

    // One that appears while the window is open counts, too.
    let mut screen = show(desk, save("late.txt"));
    desk.file("Documents/late.txt", "late");
    accept(&mut screen);
    reply(&mut screen, "“late.txt” is already there", "Cancel", None);

    // The name changes while it still looks whether the first one is taken.
    let mut screen = show(desk, save("new.txt"));
    let window = screen.files.window.as_weak().unwrap();
    window.invoke_accepted();
    window.set_file_name("old.txt".into());
    screen.until("the end of looking", |screen| !Pick::waits(&screen.files));
    assert_eq!(screen.files.answer(), None);
    accept(&mut screen);
    reply(&mut screen, title, "Cancel", None);
}

fn odd_names(desk: &Desk) {
    desk.folder("Documents");
    let mut screen = show(desk, save("a.txt"));
    for (name, good) in [
        ("a/b", false),
        ("..", false),
        ("   ", false),
        (&*"x".repeat(256), false),
        (&*"x".repeat(255), true),
        ("čaj: 5 * 5?.txt", true),
        (".hidden", true),
    ] {
        screen.files.window.set_file_name(name.into());
        screen.files.window.invoke_named(name.into());
        screen.turn();
        assert_eq!(ready(&screen), good, "{name}");
        assert_eq!(screen.files.window.get_wrong_name(), !good, "{name}");
        let text = if good {
            ""
        } else {
            "The name can't be used here"
        };
        assert_eq!(note(&screen), text);
    }
}

fn read_only(desk: &Desk) {
    if rustix::process::geteuid().is_root() {
        // Nothing is read-only for root.
        println!("  left out: this is root");
        return;
    }
    let folder = desk.folder("Documents/Locked");
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).unwrap();
    let mut screen = show(desk, in_folder(save("a.txt"), &folder));
    screen.until("it knows", |screen| note(screen) == "Read only");
    assert!(!ready(&screen));
    assert!(!screen.files.window.get_makes_folders());
    screen.files.window.invoke_act("up".into());
    screen.until("it can save here", ready);
    assert!(screen.files.window.get_makes_folders());
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
}

fn saves_several(desk: &Desk) {
    let folder = desk.folder("Documents");
    let wish = |names: &[&str]| {
        let names = names.iter().map(|name| Raw(PathBuf::from(name))).collect();
        ask(What::SaveAll { names })
    };
    let all =
        |names: &[&str]| -> Vec<PathBuf> { names.iter().map(|name| folder.join(name)).collect() };
    let paths =
        |answer: Answer| -> Vec<PathBuf> { answer.files.into_iter().map(|raw| raw.0).collect() };
    let mut screen = show(desk, wish(&["a.png", "b.png"]));
    assert_eq!(note(&screen), "2 files");
    assert!(!screen.files.window.get_names());
    accept(&mut screen);
    assert_eq!(paths(answer(&mut screen)), all(&["a.png", "b.png"]));

    desk.file("Documents/a.png", "a");
    desk.file("Documents/a (2).png", "a");
    desk.file("Documents/b.png", "b");
    let mut screen = show(desk, wish(&["a.png", "a (3).png", "b.png"]));
    screen.wait(30);
    screen.key(Key::Return);
    reply(&mut screen, "2 files are already there", "Keep both", None);
    assert_eq!(
        paths(answer(&mut screen)),
        all(&["a (4).png", "a (3).png", "b (2).png"])
    );
}

fn new_folder(desk: &Desk) {
    desk.folder("Documents");
    let mut screen = show(desk, save("a.txt"));
    screen.files.window.invoke_act("new-folder".into());
    screen.turn();
    reply(&mut screen, "New folder", "Create", Some("a/b"));
    screen.wait(50);
    reply(&mut screen, "New folder", "Create", Some("Trips"));
    screen.until("it is open", |screen| {
        way(screen) == ["Home", "Documents", "Trips"]
    });
    // The name has the keyboard again.
    screen.wait(50);
    screen.write("b");
    screen.key(Key::Return);
    answers(&mut screen, &[&desk.home.join("Documents/Trips/b.txt")]);
}

fn keys(desk: &Desk) {
    let file = desk.file("Documents/Deep/note.txt", "n");
    desk.file("Documents/Deep/other.txt", "n");
    desk.file("Documents/Deep/.secret", "n");
    let mut screen = show(desk, files(false));
    screen.wait(30);
    // A letter finds the folder, Enter goes in.
    screen.write("d");
    screen.wait(30);
    screen.key(Key::Return);
    screen.until("in it", |screen| way(screen).len() == 3);
    screen.key(Key::Backspace);
    assert_eq!(way(&screen).len(), 2);
    screen.with(&[Key::Alt], Key::LeftArrow);
    assert_eq!(way(&screen).len(), 3);
    assert_eq!(names(&screen).len(), 2);
    screen.ctrl('h');
    screen.until("hidden ones", |screen| names(screen).len() == 3);
    // A path.
    let typed = file.to_str().unwrap();
    screen.write("/");
    screen.wait(30);
    assert!(screen.files.window.get_types_path());
    screen.write(&typed[1..]);
    screen.key(Key::Return);
    assert_eq!(chosen(&screen), ["note.txt"]);
    screen.wait(30);
    assert!(!screen.files.window.get_types_path());
    // Escape leaves the field first, then the window.
    screen.ctrl('l');
    screen.wait(30);
    assert!(screen.files.window.get_types_path());
    screen.key(Key::Escape);
    screen.wait(30);
    assert!(!screen.files.window.get_types_path());
    assert!(screen.files.window.window().is_visible());
    screen.key(Key::Return);
    answers(&mut screen, &[&file]);
    assert!(!screen.files.window.window().is_visible());

    // To save, a path can end in a new name.
    let mut screen = show(desk, save("a.txt"));
    let deep = desk.home.join("Documents/Deep");
    let typed = deep.join("new.txt");
    assert!(
        !screen
            .files
            .window
            .invoke_path_typed("/no/such/place".into())
    );
    assert!(
        screen
            .files
            .window
            .invoke_path_typed(typed.to_str().unwrap().into())
    );
    screen.turn();
    assert_eq!(screen.files.window.get_file_name(), "new.txt");
    accept(&mut screen);
    answers(&mut screen, &[&typed]);
}

fn remembers(desk: &Desk) {
    desk.folder("Documents");
    let other = desk.folder("Other");
    let named = desk.folder("Named");
    let mut screen = show(desk, in_folder(save("a"), &other));
    screen.files.window.invoke_viewed(1);
    accept(&mut screen);
    answer(&mut screen);
    let screen = show(desk, save("a"));
    assert_eq!(way(&screen), ["Home", "Other"]);
    assert_eq!(screen.files.window.get_view(), 1);
    // Of another program, and where the program says it.
    let mut wish = save("a");
    wish.app = "another".into();
    assert_eq!(way(&show(desk, wish)), ["Home", "Documents"]);
    let screen = show(desk, in_folder(save("a"), &named));
    assert_eq!(way(&screen), ["Home", "Named"]);
    // It's gone meanwhile.
    fs::remove_dir(&other).unwrap();
    assert_eq!(way(&show(desk, save("a"))), ["Home", "Documents"]);
}

fn follows_files(desk: &Desk) {
    desk.file("Documents/.a", "");
    desk.file("Documents/b.txt", "");
    desk.file("Documents/a.png", "");
    desk.folder("Documents/z");
    desk.file(
        ".local/state/porcelain/files.json",
        r#"{"view": 2, "hidden": true, "endings": false, "folders_first": false, "compact": true, "down": true}"#,
    );
    let mut wish = save("x.txt");
    wish.extras = vec![
        Extra {
            id: "letters".into(),
            name: "Letters".into(),
            choices: vec![
                ("u8".into(), "UTF-8".into()),
                ("w".into(), "Windows".into()),
            ],
            now: "w".into(),
        },
        Extra {
            id: "end".into(),
            name: "New line at the end".into(),
            choices: vec![],
            now: "true".into(),
        },
    ];
    let mut screen = show(desk, wish);
    assert_eq!(names(&screen), ["z", "b", "a", ".a"]);
    let window = &screen.files.window;
    assert_eq!((window.get_view(), window.get_compact()), (1, true));
    window.invoke_extra_turned(1, false);
    // Its whole name, whatever is shown.
    click(&mut screen, "b", false, false);
    assert_eq!(screen.files.window.get_file_name(), "b.txt");
    screen.files.window.set_file_name("c.txt".into());
    accept(&mut screen);
    let extras = answer(&mut screen).extras;
    let extras: Vec<_> = extras.iter().map(|(a, b)| (&**a, &**b)).collect();
    assert_eq!(extras, [("letters", "w"), ("end", "false")]);
}

/// Pictures of it, to look at.
#[test]
#[ignore = "draws pictures"]
fn pictures() {
    let out = PathBuf::from(std::env::var_os("FILES_PICTURES").expect("where to?"));
    let desk = Desk::new();
    for name in [
        "Letter.txt",
        "Notes.md",
        "Plan.pdf",
        "Recipes.txt",
        "Budget.ods",
    ] {
        desk.file(&format!("Documents/{name}"), "words".repeat(300));
    }
    for name in [
        "Documents/Norway",
        "Downloads",
        "Pictures",
        "Music",
        "Videos",
    ] {
        desk.folder(name);
    }
    for i in 1..=5 {
        desk.photo(&format!("Pictures/IMG_{i}.jpg"), (400 + i * 40, 300));
    }
    for dark in [false, true] {
        let to = |name: &str| out.join(format!("{name}{}.png", if dark { "-dark" } else { "" }));
        let show = |question: Question| {
            let mut screen = desk.show(open(question).unwrap(), SIZE, 2.);
            let window = screen.files.window.as_weak().unwrap();
            window.global::<ui::Theme>().set_dark(dark);
            window.global::<ui::Theme>().set_solid(true);
            screen.wait(800);
            screen
        };
        let mut wish = files(true);
        wish.types = text_or_all();
        let mut screen = show(wish);
        screen.files.window.invoke_viewed(1);
        click(&mut screen, "Recipes.txt", false, false);
        screen.wait(300);
        screen.save(&to("open"));

        let mut screen = show(save("Norway.txt"));
        screen.wait(300);
        screen.save(&to("save"));

        let mut wish = save("Letter.txt");
        wish.extras = vec![
            Extra {
                id: "a".into(),
                name: "Letters".into(),
                choices: vec![("a".into(), "UTF-8".into())],
                now: "a".into(),
            },
            Extra {
                id: "b".into(),
                name: "New line at the end".into(),
                choices: vec![],
                now: "true".into(),
            },
        ];
        let mut screen = show(wish);
        screen.save(&to("extras"));
        accept(&mut screen);
        screen.wait(600);
        screen.save(&to("replace"));

        let mut screen = show(in_folder(files(true), &desk.home.join("Pictures")));
        screen.files.window.invoke_viewed(0);
        screen.wait(500);
        screen.files.window.invoke_everything();
        screen.wait(500);
        screen.save(&to("icons"));
    }
}
