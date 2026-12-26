//! Sudo mode in the window, with the real helper, systemd and polkit, as an administrator in a
//! container that is thrown away: `porcelain/test-files-sudo.sh`. By itself it does nothing.

mod common;

use std::fs;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use common::{Desk, Screen};
use porcelain_disks::{Change, Disk, Trouble, Volume, Watch};
use porcelain_files::disks::Worker;
use porcelain_files::properties::{Of, Properties, open};
use porcelain_files::sticks::System;
use porcelain_files::{Files, ui};
use porcelain_files_helper::{self as helper, mode};
use slint::platform::Key;
use slint::{ComponentHandle as _, Model as _};

/// Made by the script, and root's.
const ETC: &str = "/etc/files-sudo";
/// While this is there, polkit says yes. Otherwise it would have to ask, and nobody can.
const YES: &str = "/run/files-test/yes";
/// What the stand-in for `gio` was asked to open.
const OPENED: &str = "/run/files-test/opened";

fn whose(path: impl AsRef<Path>) -> (u32, u32) {
    let meta = fs::symlink_metadata(path).unwrap();
    (meta.uid(), meta.mode() & 0o7777)
}

fn list(desk: &Desk, folder: impl AsRef<Path>) -> Screen {
    let mut screen = desk.open(folder.as_ref());
    screen.ui().invoke_viewed(1);
    screen.files.offers_sudo(false);
    screen.until("the offer", |screen| screen.ui().get_offers_sudo());
    screen
}

/// The switch in the view options.
fn switch(screen: &mut Screen) {
    screen.ui().invoke_show_options();
    screen.wait(300);
    screen.click((805., 84. + 4. * 42.));
    screen.wait(300);
}

fn title(screen: &Screen) -> String {
    let dialogs = screen.ui().global::<ui::Dialogs>();
    match dialogs.get_open() {
        true => dialogs.get_question().title.into(),
        false => String::new(),
    }
}

fn choose(screen: &mut Screen, name: &str) {
    let row = screen.row(name) as i32;
    screen.ui().invoke_clicked(0, row, false, false);
    screen.turn();
}

fn picture<W: common::Open>(screen: &mut Screen<W>, theme: fn(&W, bool), name: &str) {
    let Some(folder) = std::env::var_os("FILES_PICTURES").map(PathBuf::from) else {
        return;
    };
    for (dark, look) in [(true, "dark"), (false, "light")] {
        theme(&screen.files, dark);
        screen.wait(600);
        screen.save(&folder.join(format!("{name}-{look}.png")));
    }
}

fn files(files: &Files, dark: bool) {
    files.window.global::<ui::Theme>().set_dark(dark);
}

fn facts(properties: &Properties, dark: bool) {
    properties.window.global::<ui::Theme>().set_dark(dark);
}

#[test]
fn sudo() {
    if std::env::var_os("FILES_SUDO_TESTS").is_none() {
        return;
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap();
    let desk = Desk::at(&home);
    assert!(!mode::is_on());
    turning_it_on(&desk);
    changing(&desk);
    the_trash(&desk);
    while_it_is_emptied(&desk);
    closed_folders(&desk);
    properties(&desk);
    nothing_inherits_it(&desk);
    downloads(&desk);
    taken_back(&desk);
}

fn turning_it_on(desk: &Desk) {
    let mut screen = list(desk, ETC);
    assert!(!screen.ui().get_sudo());
    // It is as closed as it always was.
    choose(&mut screen, "old.conf");
    screen.key(Key::Delete);
    screen.until("the problem", |screen| {
        title(screen) == "“old.conf” wasn't moved to Trash"
    });
    screen.answer("“old.conf” wasn't moved to Trash", "OK");
    screen.wait(300);

    // Nobody can ask for the password.
    switch(&mut screen);
    screen.until("that it's off", |screen| {
        title(screen) == "Sudo mode is still off"
    });
    assert!(!screen.ui().get_sudo() && !screen.ui().get_sudo_switch());
    screen.answer("Sudo mode is still off", "OK");
    screen.wait(300);
    assert!(!mode::is_on());

    // With it, it is on at once.
    fs::write(YES, "").unwrap();
    switch(&mut screen);
    screen.until("sudo mode", |screen| screen.ui().get_sudo());
    fs::remove_file(YES).unwrap();
    assert!(mode::is_on() && title(&screen).is_empty());
    screen.wait(300);
    picture(&mut screen, files, "sudo-on");
    screen.ui().invoke_show_options();
    screen.wait(400);
    assert!(screen.ui().get_sudo_switch());
    picture(&mut screen, files, "sudo-options");
    screen.key(Key::Escape);
    screen.wait(300);

    // The button turns it off, for all windows.
    let button = (766., 22.);
    screen.click(button);
    screen.until("that it's off", |screen| !screen.ui().get_sudo());
    assert!(!mode::is_on());

    // From now on without the password. First the question is said no to.
    let asks = |screen: &mut Screen, button: (f32, f32), never: bool| {
        switch(screen);
        screen.wait(500);
        assert!(
            !mode::is_on() && !screen.ui().get_sudo(),
            "it is on already"
        );
        picture(screen, files, "sudo-question");
        if never {
            screen.click((368., 302.));
        }
        screen.click(button);
        screen.wait(300);
    };
    let (cancel, turn_on) = ((532., 353.), (618., 353.));
    asks(&mut screen, cancel, false);
    assert!(!mode::is_on() && !screen.ui().get_sudo_switch());
    asks(&mut screen, turn_on, true);
    assert!(mode::is_on() && screen.ui().get_sudo());
    screen.click(button);
    assert!(!mode::is_on());
    // And never again.
    switch(&mut screen);
    screen.until("sudo mode", |screen| screen.ui().get_sudo());
    // The next window has it, too.
    let next = desk.open(Path::new(ETC));
    assert!(next.ui().get_sudo());
}

fn changing(desk: &Desk) {
    let home = desk.home.clone();
    desk.file("Mine/mine.conf", "mine");
    desk.file("Mine/two.conf", "two");
    let mut screen = list(desk, home.join("Mine"));
    screen.ctrl('a');
    screen.ctrl('c');
    assert!(screen.ui().invoke_path_typed(ETC.into()));
    screen.turn();
    screen.ctrl('v');
    screen.until("the copies", |screen| {
        screen.names().contains(&"two.conf".into())
    });
    screen.until("the end", |screen| !screen.files.is_working());
    for name in ["mine.conf", "two.conf"] {
        assert_eq!(whose(Path::new(ETC).join(name)).0, 0);
        assert_eq!(whose(home.join("Mine").join(name)).0, 1501);
    }
    // Undone, and done again.
    screen.ctrl('z');
    screen.until("undone", |screen| {
        !screen.names().contains(&"two.conf".into())
    });
    screen.until("the end", |screen| !screen.files.is_working());
    screen.ctrl('y');
    screen.until("again", |screen| {
        screen.names().contains(&"two.conf".into())
    });
    screen.until("the end", |screen| !screen.files.is_working());

    // A new folder, and another name.
    screen.hold(Key::Shift);
    screen.ctrl('N');
    screen.let_go(Key::Shift);
    screen.until("the question", |screen| title(screen) == "New folder");
    screen.answer("New folder", "Create");
    screen.until("the folder", |screen| {
        screen.names().contains(&"New folder".into())
    });
    assert_eq!(whose(Path::new(ETC).join("New folder")).0, 0);
    screen.wait(300);
    choose(&mut screen, "two.conf");
    screen.key(Key::F2);
    screen.until("the question", |screen| title(screen) == "Rename");
    screen
        .ui()
        .global::<ui::Dialogs>()
        .set_words("three.conf".into());
    screen.answer("Rename", "Rename");
    screen.until("the name", |screen| {
        screen.names().contains(&"three.conf".into())
    });

    // What we may do ourselves and what not, in one go.
    desk.file("Mixed/ours", "ours");
    let mixed = home.join("Mixed");
    fs::copy("/etc/hostname", mixed.join("also ours")).unwrap();
    let mut screen = list(desk, "/etc/files-sudo/mixed");
    assert_eq!(screen.names(), ["closed", "free.txt"]);
    screen.ctrl('a');
    screen.ctrl('c');
    assert!(
        screen
            .ui()
            .invoke_path_typed(mixed.to_string_lossy().as_ref().into())
    );
    screen.turn();
    screen.ctrl('v');
    screen.until("both", |screen| screen.names().len() == 4);
    screen.until("the end", |screen| !screen.files.is_working());
    // It is in our folder, so it is ours now, and can be read.
    assert_eq!(whose(mixed.join("closed/secret")).0, 1501);
    assert!(title(&screen).is_empty());
}

fn the_trash(desk: &Desk) {
    let mut screen = list(desk, ETC);
    choose(&mut screen, "old");
    screen.key(Key::Delete);
    screen.until("gone", |screen| !screen.names().contains(&"old".into()));
    screen.until("the end", |screen| !screen.files.is_working());
    let trash = desk.home.join(".local/share/Trash");
    assert_eq!(whose(trash.join("files/old")).0, 0);
    assert_eq!(whose(trash.join("files")), (1501, 0o700));
    // Back, and gone for good.
    screen.ctrl('z');
    screen.until("back", |screen| screen.names().contains(&"old".into()));
    screen.until("the end", |screen| !screen.files.is_working());
    choose(&mut screen, "old");
    screen.key(Key::Delete);
    screen.until("the end", |screen| {
        !screen.names().contains(&"old".into()) && !screen.files.is_working()
    });
    screen.ui().invoke_went(
        screen
            .ui()
            .get_places()
            .iter()
            .position(|one| one.text == "Trash")
            .unwrap() as i32,
    );
    screen.until("the trash", |screen| screen.names().contains(&"old".into()));
    screen.ctrl('a');
    screen.key(Key::Delete);
    screen.until("the question", |screen| !title(screen).is_empty());
    let asked = title(&screen);
    screen.answer(&asked, "Delete");
    screen.until("empty", |screen| {
        screen.names().is_empty() && !screen.files.is_working()
    });
    assert!(title(&screen).is_empty(), "{}", title(&screen));
    assert!(!trash.join("files/old").exists());
}

/// What comes into the Trash while that is emptied stays there.
fn while_it_is_emptied(desk: &Desk) {
    let etc = Path::new(ETC);
    let trash = desk.home.join(".local/share/Trash");
    let go_there = |screen: &mut Screen| {
        let places = screen.ui().get_places();
        let at = places.iter().position(|one| one.text == "Trash").unwrap();
        screen.ui().invoke_went(at as i32);
    };
    // Root's own, and a lot.
    let mut here = list(desk, etc.join("busy"));
    choose(&mut here, "many");
    here.key(Key::Delete);
    here.until_within(90, "gone", |screen| {
        !screen.names().contains(&"many".into()) && !screen.files.is_working()
    });
    let mut bin = desk.open(&desk.home);
    go_there(&mut bin);
    bin.until("the trash", |screen| screen.names() == ["many"]);
    bin.ctrl('a');
    bin.key(Key::Delete);
    bin.answer("Delete “many” for good?", "Delete");
    let mut met = 0;
    for name in ["1", "2", "3", "4", "5"] {
        choose(&mut here, name);
        here.key(Key::Delete);
        here.until("gone", |screen| !screen.names().contains(&name.into()));
        met += u32::from(bin.files.is_working());
        here.until("the end", |screen| !screen.files.is_working());
    }
    println!("{met} of 5 while it was emptied");
    assert!(met > 2, "it was over too soon to say anything");
    bin.until_within(90, "the end", |screen| !screen.files.is_working());
    bin.until("the others", |screen| screen.names().len() == 5);
    assert_eq!((title(&here), title(&bin)), (String::new(), String::new()));
    for name in ["1", "2", "3", "4", "5"] {
        assert_eq!(whose(trash.join("files").join(name)).0, 0);
        assert!(trash.join(format!("info/{name}.trashinfo")).exists());
    }
    // And back, each of them, while the rest of it goes.
    here.ctrl('z');
    here.until("back", |screen| screen.names() == ["5"]);
    here.until("the end", |screen| !screen.files.is_working());
    assert_eq!(fs::read_to_string(etc.join("busy/5")).unwrap(), "5\n");
    bin.until("four", |screen| screen.names().len() == 4);
    bin.ctrl('a');
    bin.key(Key::Delete);
    bin.until("the question", |screen| !title(screen).is_empty());
    let asked = title(&bin);
    bin.answer(&asked, "Delete");
    bin.until_within(90, "empty", |screen| {
        screen.names().is_empty() && !screen.files.is_working()
    });
    let left: Vec<_> = fs::read_dir(&trash)
        .unwrap()
        .map(|one| one.unwrap().file_name())
        .collect();
    assert_eq!(left.len(), 2, "{left:?}");
}

fn closed_folders(desk: &Desk) {
    // Before it goes for good: also what only root sees in it.
    let mut screen = list(desk, Path::new(ETC).join("mixed"));
    choose(&mut screen, "closed");
    screen.with(&[Key::Shift], Key::Delete);
    screen.until("what is in it", |screen| {
        let dialogs = screen.ui().global::<ui::Dialogs>();
        dialogs.get_question().text == "2 files, 1 folder inside. This can't be undone."
    });
    screen.answer("Delete “closed” for good?", "Cancel");
    screen.wait(300);
    assert_eq!(screen.names(), ["closed", "free.txt"]);
    let closed = Path::new(ETC).join("mixed/closed");
    let mut screen = list(desk, &closed);
    screen.until("what's in it", |screen| {
        screen.names() == ["deep", "secret"]
    });
    // Nobody tells what changes in there, so it looks again after each thing.
    choose(&mut screen, "secret");
    screen.key(Key::Delete);
    screen.until("gone", |screen| screen.names() == ["deep"]);
    screen.until("the end", |screen| !screen.files.is_working());
    screen.ctrl('z');
    screen.until("back", |screen| screen.names() == ["deep", "secret"]);
    // By typing, further in, and back out.
    let deep = closed.join("deep");
    assert!(
        screen
            .ui()
            .invoke_path_typed(deep.to_string_lossy().as_ref().into())
    );
    screen.until("deeper", |screen| screen.names() == ["bottom"]);
    screen.with(&[Key::Alt], Key::LeftArrow);
    screen.until("back", |screen| screen.names() == ["deep", "secret"]);
    assert!(
        !screen
            .ui()
            .invoke_path_typed(deep.join("nothing").to_string_lossy().as_ref().into())
    );
    // Turned off, it is closed again.
    screen.ui().invoke_liked("sudo".into(), false);
    screen.until("closed", |screen| {
        screen.ui().get_state_title() == "Not allowed"
    });
    screen.ui().invoke_liked("sudo".into(), true);
    screen.until("open", |screen| screen.names() == ["deep", "secret"]);
}

struct Nobody;
impl Worker for Nobody {
    fn change(&self, _: &Disk, _: &Change, _: &Watch) -> Result<(), Trouble> {
        unreachable!("there is no disk")
    }
    fn eject(&self, _: &Volume) -> Result<(), Trouble> {
        unreachable!("there is no disk")
    }
}

fn properties(desk: &Desk) {
    let show = |path: PathBuf| {
        let files = open(Of::Things(vec![path]), Arc::new(System), Arc::new(Nobody)).unwrap();
        desk.show(files, (444., 520.), 1.)
    };
    // In a folder that we can't even look into.
    let secret = Path::new(ETC).join("mixed/closed/secret");
    let mut screen = show(secret.clone());
    let window = screen.files.window.clone_strong();
    window.set_tab(1);
    window.invoke_went(1);
    screen.wait(200);
    assert!(window.get_may_rights() && window.get_may_own() && window.get_renames());
    assert_eq!(
        (window.get_owner(), window.get_group()),
        ("root".into(), "root".into())
    );
    picture(&mut screen, facts, "sudo-permissions");
    window.invoke_octal_typed("640".into());
    screen.turn();
    assert_eq!(helper::about(&secret).unwrap().mode, 0o640);
    // Someone else's, typed with some help.
    screen.click((330., 75.));
    screen.ctrl('a');
    screen.write("ki");
    screen.wait(300);
    assert_eq!(window.get_people().iter().next().as_deref(), Some("kid"));
    picture(&mut screen, facts, "sudo-owner-typed");
    screen.key(Key::Return);
    screen.wait(100);
    assert_eq!(helper::about(&secret).unwrap().owner, 1502);
    window.invoke_owner_typed("nobody-is-called-this".into(), false);
    assert!(window.get_wrong_owner());
    window.invoke_owner_typed("4711".into(), true);
    assert!(window.get_wrong_group());
    window.invoke_owner_typed("1501".into(), true);
    screen.wait(100);
    let about = helper::about(&secret).unwrap();
    assert_eq!((about.owner, about.group), (1502, 1501));
    // Everything inside.
    let folder = Path::new(ETC).join("mixed/closed");
    let mut screen = show(folder.clone());
    let window = screen.files.window.clone_strong();
    window.set_tab(1);
    window.invoke_went(1);
    screen.wait(200);
    picture(&mut screen, facts, "sudo-folder");
    window.invoke_owner_inside();
    screen.wait(100);
    let dialogs = window.global::<ui::Dialogs>();
    let title = "Give everything in “closed” to root and the group root?";
    assert_eq!(dialogs.get_question().title, title);
    dialogs.invoke_reply(1);
    screen.wait(100);
    screen.until("the end", |screen| !screen.files.window.get_applying());
    let about = helper::about(&secret).unwrap();
    assert_eq!((about.owner, about.group), (0, 0));
}

/// What is started from here has nothing of it: no root, and no way to the helper that is open.
fn nothing_inherits_it(desk: &Desk) {
    let seen = desk.home.join("seen");
    let words = format!(
        "#!/bin/sh\nid -u > {0}\necho x > /etc/files-sudo/by-script || echo refused >> {0}\nls -l /proc/self/fd | grep -c socket >> {0}\nsudo -n true || echo asks >> {0}\n",
        seen.display()
    );
    let script = desk.file("Mine/run.sh", words);
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let mut screen = list(desk, desk.home.join("Mine"));
    assert!(screen.ui().get_sudo());
    let row = screen.row("run.sh");
    screen.ui().invoke_opened(0, row as i32);
    screen.until("the script", |_| {
        fs::read_to_string(&seen).is_ok_and(|text| text.ends_with("asks\n"))
    });
    assert_eq!(
        fs::read_to_string(&seen).unwrap(),
        "1501\nrefused\n0\nasks\n"
    );
    assert!(!Path::new("/etc/files-sudo/by-script").exists());
}

fn downloads(desk: &Desk) {
    desk.file("Downloads/setup.sh", "#!/bin/sh\n");
    desk.file("Downloads/photo.jpg", "x");
    let mut screen = list(desk, desk.home.join("Downloads"));
    let opened = || fs::read_to_string(OPENED).unwrap_or_default();
    let open = |screen: &mut Screen, name: &str| {
        fs::write(OPENED, "").unwrap();
        let row = screen.row(name);
        screen.ui().invoke_opened(0, row as i32);
        screen.wait(300);
    };
    // Turned on by hand, someone knows it.
    open(&mut screen, "setup.sh");
    assert!(opened().contains("setup.sh"));
    desk.file(
        ".config/porcelain/settings.json",
        r#"{"files":{"always_sudo":true}}"#,
    );
    open(&mut screen, "photo.jpg");
    assert!(opened().contains("photo.jpg") && title(&screen).is_empty());
    open(&mut screen, "setup.sh");
    assert_eq!(
        (title(&screen).as_str(), opened().as_str()),
        ("Open “setup.sh”?", "")
    );
    picture(&mut screen, files, "sudo-download");
    screen.answer("Open “setup.sh”?", "Cancel");
    screen.wait(300);
    assert_eq!(opened(), "");
    open(&mut screen, "setup.sh");
    screen.answer("Open “setup.sh”?", "Open");
    screen.until("it opens", |_| opened().contains("setup.sh"));

    // It starts with it on, but only when no other window is open.
    mode::turn(false).unwrap();
    let mut screen = desk.open(&desk.home);
    screen.files.offers_sudo(false);
    screen.wait(500);
    assert!(!mode::is_on());
    screen.files.offers_sudo(true);
    screen.until("sudo mode", |screen| screen.ui().get_sudo());
    fs::remove_file(desk.home.join(".config/porcelain/settings.json")).unwrap();
}

fn taken_back(desk: &Desk) {
    let mut screen = list(desk, ETC);
    assert!(screen.ui().get_sudo());
    // As Settings does it.
    let state = helper::take_back().unwrap();
    assert!(state.administrator && !state.allowed && !mode::is_on());
    screen.ui().invoke_sudo_changed();
    assert!(!screen.ui().get_sudo());
    // Someone who only writes the mark gets nothing from it.
    mode::turn(true).unwrap();
    screen.ui().invoke_sudo_changed();
    choose(&mut screen, "old.conf");
    screen.key(Key::Delete);
    screen.until("the problem", |screen| !title(screen).is_empty());
    assert!(Path::new(ETC).join("old.conf").exists());
    let asked = title(&screen);
    screen.answer(&asked, "OK");
    screen.wait(300);
    mode::turn(false).unwrap();
    screen.ui().invoke_sudo_changed();
    // Then the password is needed again.
    switch(&mut screen);
    screen.until("that it's off", |screen| {
        title(screen) == "Sudo mode is still off"
    });
}
