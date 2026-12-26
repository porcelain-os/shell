//! The Properties window, driven like a person does it. Its pictures: `FILES_PICTURES=folder cargo
//! test --test properties -- --ignored`.

mod common;

use std::fs;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use common::{Desk, Screen};
use porcelain_disks::{Change, Disk, Hold, Part, STEP, State, Table, Trouble, Volume, Watch};
use porcelain_files::disks::Worker;
use porcelain_files::properties::{Of, Properties, open};
use porcelain_files::sticks::{Keeper, System};
use porcelain_files::ui;
use slint::platform::Key;
use slint::{ComponentHandle as _, Model as _};

/// Does what it is told to right away, and remembers it.
#[derive(Default)]
struct Quick {
    asked: Mutex<Vec<Change>>,
    fails: bool,
}

impl Worker for Quick {
    fn change(&self, _: &Disk, change: &Change, _: &Watch) -> Result<(), Trouble> {
        self.asked.lock().unwrap().push(change.clone());
        if self.fails {
            Err(Trouble::InUse(vec!["porcelain-files".into()]))
        } else {
            Ok(())
        }
    }

    fn eject(&self, _: &Volume) -> Result<(), Trouble> {
        unreachable!("nobody ejects from here")
    }
}

type Window = Screen<Properties>;

const SIZE: (f32, f32) = (444., 520.);

fn show(desk: &Desk, of: Of) -> Window {
    show_with(desk, of, Arc::new(Quick::default()), 1.)
}

fn show_with(desk: &Desk, of: Of, worker: Arc<Quick>, scale: f32) -> Window {
    let keeper: Arc<dyn Keeper> = Arc::new(System);
    desk.show(open(of, keeper, worker).unwrap(), SIZE, scale)
}

fn one(desk: &Desk, path: &Path) -> Window {
    show(desk, Of::Things(vec![path.to_path_buf()]))
}

fn facts(screen: &Window) -> Vec<(String, String)> {
    let facts = screen.files.window.get_facts();
    let facts = facts.iter().filter(|fact| !fact.waits);
    facts
        .map(|fact| (fact.name.into(), fact.value.into()))
        .collect()
}

fn fact(screen: &Window, name: &str) -> Option<String> {
    let mut facts = facts(screen).into_iter();
    facts.find(|(one, _)| one == name).map(|(_, value)| value)
}

fn tabs(screen: &Window) -> Vec<String> {
    let tabs = screen.files.window.get_tabs();
    tabs.iter().map(|tab| tab.text.into()).collect()
}

fn go(screen: &mut Window, tab: i32) {
    screen.files.window.set_tab(tab);
    screen.files.window.invoke_went(tab);
    screen.turn();
}

fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().mode() & 0o7777
}

fn chmod(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

#[track_caller]
fn answer(screen: &mut Window, title: &str, button: i32) {
    screen.until(&format!("the question “{title}”"), |screen| {
        let dialogs = screen.files.window.global::<ui::Dialogs>();
        dialogs.get_open() && dialogs.get_question().title == title
    });
    let dialogs = screen.files.window.global::<ui::Dialogs>();
    dialogs.invoke_reply(button);
    screen.turn();
}

#[test]
fn properties() {
    let desk = Desk::new();
    a_file(&desk);
    sums(&desk);
    rights(&desk);
    apps(&desk);
    a_folder(&desk);
    several(&desk);
    links(&desk);
    others_change_it(&desk);
    a_disk(&desk);
}

fn a_file(desk: &Desk) {
    let file = desk.file("Pictures/Norway/notes.txt", vec![b'a'; 1234]);
    chmod(&file, 0o664);
    let mut screen = one(desk, &file);
    let window = screen.files.window.clone_strong();
    assert_eq!(tabs(&screen), ["General", "Permissions", "Checksums"]);
    assert_eq!(window.get_heading(), "notes.txt");
    assert_eq!(window.get_picture(), "file-text");
    let known = fact(&screen, "Folder");
    assert_eq!(known.as_deref(), Some("Home / Pictures / Norway"));
    let known = fact(&screen, "Size");
    assert_eq!(known.as_deref(), Some("1.23 KB (1,234 bytes)"));
    assert!(fact(&screen, "Changed").unwrap().starts_with("Today, "));
    screen.until("its type", |screen| {
        fact(screen, "Kind").as_deref() == Some("Text (text/plain)")
    });

    // Another name, typed into the field.
    screen.click((250., 72.));
    screen.ctrl('a');
    screen.write("a/b");
    assert_ne!(window.get_wrong_name(), "");
    screen.key(Key::Return);
    assert!(file.exists());
    // Escape gives up on the name first, and only then closes the window.
    screen.key(Key::Escape);
    assert_eq!(window.get_name(), "notes.txt");
    assert_eq!(window.get_wrong_name(), "");
    assert!(window.window().is_visible());
    desk.file("Pictures/Norway/taken.txt", "b");
    screen.ctrl('a');
    screen.write("taken.txt");
    screen.key(Key::Return);
    assert_ne!(
        window.get_wrong_name(),
        "",
        "it would overwrite another one"
    );
    screen.ctrl('a');
    screen.write("list.txt");
    assert_eq!(window.get_wrong_name(), "");
    screen.key(Key::Return);
    let list = file.with_file_name("list.txt");
    assert!(list.exists() && !file.exists());
    assert_eq!(window.get_heading(), "list.txt");

    window.invoke_set_read_only(true);
    assert_eq!(mode(&list), 0o444);
    assert!(window.get_read_only());
    window.invoke_set_read_only(false);
    assert_eq!(mode(&list), 0o664);
    window.invoke_set_hidden(true);
    let hidden = file.with_file_name(".list.txt");
    assert!(hidden.exists());
    assert_eq!(window.get_name(), ".list.txt");
    // The news of that come by themselves, and change nothing.
    screen.wait(400);
    assert!(window.get_is_hidden() && window.window().is_visible());
    window.invoke_set_hidden(false);
    assert!(list.exists() && !hidden.exists());

    // What doesn't work leaves the switch as it was.
    desk.file("Pictures/Norway/.list.txt", "someone else's");
    window.set_is_hidden(true);
    window.invoke_set_hidden(true);
    answer(&mut screen, "“list.txt” wasn't changed", 0);
    assert!(!window.get_is_hidden());
    screen.wait(400);
    screen.key(Key::Escape);
    screen.until("it closes", |screen| {
        !screen.files.window.window().is_visible()
    });
}

fn sums(desk: &Desk) {
    let file = desk.file("abc", "abc");
    let mut screen = one(desk, &file);
    let window = screen.files.window.clone_strong();
    screen.wait(100);
    assert!(
        window.get_sums().iter().all(|sum| sum.waits),
        "nobody looked"
    );
    go(&mut screen, 2);
    let known = |screen: &Window| {
        let sums = screen.files.window.get_sums();
        sums.iter().all(|sum| !sum.waits)
    };
    screen.until("the checksums", known);
    let sums: Vec<_> = window.get_sums().iter().map(|sum| sum.value).collect();
    assert_eq!(sums[2], "900150983cd24fb0d6963f7d28e17f72");
    let compare = |text: &str| {
        window.set_compare(text.into());
        window.invoke_compare_typed(text.into());
        (window.get_compared().to_string(), window.get_matches())
    };
    let line = format!("{}  abc\n", sums[0].to_uppercase());
    assert_eq!(compare(&line), ("SHA-256 matches".into(), true));
    assert_eq!(compare(&sums[1]), ("SHA-1 matches".into(), true));
    let other = sums[1].replace('a', "b");
    assert_eq!(compare(&other), ("SHA-1 doesn't match".into(), false));
    assert_eq!(compare("hello"), ("Not a checksum".into(), false));
    assert_eq!(compare(" "), (String::new(), false));
}

fn rights(desk: &Desk) {
    let file = desk.file("script.sh", "#!/bin/sh");
    chmod(&file, 0o644);
    let mut screen = one(desk, &file);
    let window = screen.files.window.clone_strong();
    go(&mut screen, 1);
    let owners: Vec<_> = window.get_owners().iter().map(|one| one.value).collect();
    assert!(owners.iter().all(|name| !name.is_empty()));
    assert_eq!(window.get_octal(), "644");
    // The third box of the first row, with the mouse.
    let hit = (0..40).map(|i| 100. + i as f32 * 6.).find(|y| {
        screen.click((444. - 24. - 45., *y));
        mode(&file) != 0o644
    });
    assert!(hit.is_some(), "no box there");
    assert_eq!(mode(&file), 0o744);
    assert_eq!(window.get_octal(), "744");
    window.invoke_octal_typed("99".into());
    assert!(window.get_wrong_octal());
    window.invoke_octal_typed("600".into());
    assert_eq!(mode(&file), 0o600);
    assert!(!window.get_wrong_octal());
    let boxes: Vec<_> = window.get_rights().iter().collect();
    assert_eq!(boxes[..3], [true, true, false]);
    assert!(boxes[3..].iter().all(|on| !on));
    assert!(!window.get_folder());
}

fn apps(desk: &Desk) {
    let file = desk.file("Pictures/a.txt", "a");
    for (id, name) in [("one", "Editor One"), ("two", "Editor Two")] {
        let text = format!(
            "[Desktop Entry]\nType=Application\nName={name}\nExec=true %f\nNoDisplay=true\nMimeType=text/plain;\n"
        );
        desk.file(&format!(".local/share/applications/{id}.desktop"), text);
    }
    desk.file(
        ".config/mimeapps.list",
        "[Default Applications]\ntext/plain=one.desktop\n[Added Associations]\ntext/plain=one.desktop;two.desktop;\n",
    );
    let names = |screen: &Window| -> Vec<String> {
        let apps = screen.files.window.get_apps();
        apps.iter().map(Into::into).collect()
    };
    let mut screen = one(desk, &file);
    screen.until("the apps", |screen| !names(screen).is_empty());
    assert_eq!(names(&screen), ["Editor One", "Editor Two"]);
    assert_eq!(screen.files.window.get_app(), 0);
    screen.files.window.invoke_app_picked(1);
    let mut screen = one(desk, &file);
    screen.until("the apps", |screen| !names(screen).is_empty());
    assert_eq!(names(&screen)[0], "Editor Two");
}

fn a_folder(desk: &Desk) {
    let top = desk.folder("Trip");
    desk.file("Trip/a.txt", vec![1; 2000]);
    desk.file("Trip/in/run.sh", vec![1; 500]);
    chmod(&top, 0o755);
    chmod(&top.join("a.txt"), 0o644);
    chmod(&top.join("in/run.sh"), 0o755);
    let mut screen = one(desk, &top);
    let window = screen.files.window.clone_strong();
    assert_eq!(tabs(&screen), ["General", "Permissions"]);
    screen.until("how much is inside", |screen| {
        fact(screen, "Size on disk").is_some()
    });
    let known = fact(&screen, "Inside");
    assert_eq!(known.as_deref(), Some("2 files, 1 folder"));
    let known = fact(&screen, "Size");
    assert_eq!(known.as_deref(), Some("2.50 KB (2,500 bytes)"));
    assert_eq!(fact(&screen, "Opened"), None);
    go(&mut screen, 1);
    window.invoke_octal_typed("750".into());
    assert_eq!(mode(&top.join("a.txt")), 0o644, "nobody asked for that yet");
    window.invoke_everything_inside();
    answer(&mut screen, "Change everything in “Trip” to 750?", 0);
    screen.wait(50);
    assert_eq!(mode(&top.join("a.txt")), 0o644);
    window.invoke_everything_inside();
    answer(&mut screen, "Change everything in “Trip” to 750?", 1);
    screen.until("all of it is changed", |screen| {
        !screen.files.window.get_applying()
    });
    assert_eq!(mode(&top.join("a.txt")), 0o640);
    assert_eq!(mode(&top.join("in/run.sh")), 0o750);
    assert_eq!(mode(&top.join("in")), 0o750);
}

fn several(desk: &Desk) {
    let all = ["a.jpg", "b.png", ".c.txt"].map(|name| desk.file(&format!("Mix/{name}"), "abc"));
    let folder = desk.folder("Mix/in");
    desk.file("Mix/in/d", "abc");
    chmod(&all[0], 0o444);
    chmod(&all[1], 0o644);
    let mut paths = all.to_vec();
    paths.push(folder.clone());
    let mut screen = show(desk, Of::Things(paths));
    let window = screen.files.window.clone_strong();
    assert_eq!(window.get_heading(), "4 items");
    assert_eq!(tabs(&screen), ["General"]);
    assert!(!window.get_renames());
    let kinds = fact(&screen, "Kind");
    assert_eq!(kinds.as_deref(), Some("2 pictures, 1 document, 1 folder"));
    screen.until("how large they are", |screen| {
        fact(screen, "Size").as_deref() == Some("12 bytes")
    });
    assert!(window.get_some_read_only() && !window.get_read_only());
    assert!(window.get_some_hidden() && !window.get_is_hidden());
    window.invoke_set_read_only(true);
    assert!(window.get_read_only() && !window.get_some_read_only());
    assert_eq!(mode(&all[1]), 0o444);
    window.invoke_set_read_only(false);
    assert_eq!(mode(&all[1]), 0o644);
    window.invoke_set_hidden(true);
    assert!(folder.with_file_name(".in").exists());
    window.invoke_set_hidden(false);
    assert!(folder.exists() && folder.with_file_name("c.txt").exists());
}

fn links(desk: &Desk) {
    desk.file("real.txt", "a");
    let link = desk.home.join("link.txt");
    std::os::unix::fs::symlink("real.txt", &link).unwrap();
    let screen = one(desk, &link);
    assert_eq!(tabs(&screen), ["General"]);
    assert_eq!(fact(&screen, "Leads to").as_deref(), Some("real.txt"));
    assert!(!screen.files.window.get_has_read_only());
}

fn others_change_it(desk: &Desk) {
    let file = desk.file("Shared/a.txt", "a");
    let mut screen = one(desk, &file);
    let window = screen.files.window.clone_strong();
    // The first look has to be over, or nobody saw what it was before.
    screen.wait(300);
    fs::write(&file, "abc").unwrap();
    chmod(&file, 0o600);
    screen.until("its new size and rights", |screen| {
        fact(screen, "Size").as_deref() == Some("3 bytes")
            && screen.files.window.get_octal() == "600"
    });
    let other = file.with_file_name("b.txt");
    fs::rename(&file, &other).unwrap();
    screen.until("its new name", |screen| {
        screen.files.window.get_heading() == "b.txt"
    });
    // How many programs save: the new one takes the place of the old one.
    let new = desk.file("Shared/new", "saved");
    fs::rename(&new, &other).unwrap();
    screen.until("what was saved", |screen| {
        fact(screen, "Size").as_deref() == Some("5 bytes")
    });
    assert_eq!(window.get_name(), "b.txt");
    fs::remove_file(&other).unwrap();
    screen.until("it closes", |screen| {
        !screen.files.window.window().is_visible()
    });
}

fn stick() -> Disk {
    const GB: u64 = 1_000_000_000;
    let part = Part {
        volume: Volume {
            object: "/sda1".into(),
            drive: "/drive/sda".into(),
            device: "/dev/sda1".into(),
            id: "A1B2-C3D4".into(),
            label: "HOLIDAY".into(),
            kind: "exfat".into(),
            size: 64 * GB,
            state: State::Open("/".into()),
            ..Volume::default()
        },
        offset: STEP,
        size: 64 * GB,
        used: Some(38_200_000_000),
        ..Part::default()
    };
    Disk {
        object: "/sda".into(),
        device: "/dev/sda".into(),
        maker: "SanDisk".into(),
        model: "Extreme".into(),
        serial: "4C530001230831".into(),
        bus: "usb".into(),
        size: 64 * GB + 2 * STEP,
        turn: 7,
        table: Table::Dos,
        parts: vec![part],
        hold: Hold::Free,
        ..Disk::default()
    }
}

fn a_disk(desk: &Desk) {
    let of = || Of::Disk("/dev/sda1".into());
    let worker = Arc::new(Quick::default());
    let mut screen = show_with(desk, of(), worker.clone(), 1.);
    let window = screen.files.window.clone_strong();
    screen.files.disks_are(vec![stick()]);
    screen.turn();
    let known = |name: &str, value: &str| {
        assert_eq!(fact(&screen, name).as_deref(), Some(value));
    };
    known("Format", "exFAT");
    known("UUID", "A1B2-C3D4");
    known("Disk", "SanDisk Extreme (USB)");
    known("Mounted at", "/");
    assert_eq!(window.get_free_text(), "26 GB");
    assert!(window.get_renames() && !window.get_has_read_only());
    window.set_name("HOLIDAY WITH FRIENDS".into());
    window.invoke_edited();
    assert_eq!(window.get_wrong_name(), "At most 11 characters");
    window.set_name("FRIENDS".into());
    window.invoke_edited();
    window.invoke_renamed("FRIENDS".into());
    screen.until("it has another name", |screen| {
        !screen.files.window.get_renaming()
    });
    let asked = worker.asked.lock().unwrap().clone();
    assert_eq!(asked, [Change::Rename("/sda1".into(), "FRIENDS".into())]);
    let mut now = stick();
    now.parts[0].volume.label = "FRIENDS".into();
    screen.files.disks_are(vec![now.clone()]);
    assert_eq!(window.get_heading(), "FRIENDS");
    assert_eq!(window.get_name(), "FRIENDS");

    // The one that the system is on can't get another name from here.
    let mut own = stick();
    own.hold = Hold::System;
    (own.parts[0].system, own.parts[0].root) = (true, true);
    let root = show(desk, Of::Disk("/".into()));
    root.files.disks_are(vec![own]);
    assert_eq!(root.files.window.get_heading(), "Porcelain");
    assert!(!root.files.window.get_renames());

    let fails = Arc::new(Quick {
        fails: true,
        ..Quick::default()
    });
    let mut screen = show_with(desk, of(), fails, 1.);
    screen.files.disks_are(vec![stick()]);
    screen.files.window.set_name("B".into());
    screen.files.window.invoke_renamed("B".into());
    answer(&mut screen, "“HOLIDAY” wasn't renamed", 0);
    // It was taken out.
    screen.files.disks_are(Vec::new());
    screen.until("it closes", |screen| {
        !screen.files.window.window().is_visible()
    });
}

/// On a disk that goes away: `porcelain/test-files-sudo.sh` runs it as root, to mount one.
#[test]
#[ignore = "mounts something"]
fn on_a_stick() {
    let desk = Desk::new();
    let place = desk.folder("Stick");
    let run = |program: &str, args: &[&str]| {
        let mut command = std::process::Command::new(program);
        command.args(args).arg(&place).status().unwrap().success()
    };
    let plug = || {
        assert!(run("mount", &["-t", "tmpfs", "-o", "size=300M", "stick"]));
        for i in 0..2000 {
            desk.file(&format!("Stick/many/{}/{i}", i % 20), "a");
        }
        desk.file("Stick/a.txt", vec![b'a'; 200 << 20])
    };
    let closes = |screen: &mut Window, what: &str| {
        screen.until(what, |screen| !screen.files.window.window().is_visible());
    };
    let (file, folder) = (plug(), place.join("many"));

    // Looking at it doesn't keep it from being ejected.
    let mut screens = [one(&desk, &file), one(&desk, &folder), one(&desk, &place)];
    screens.iter_mut().for_each(|screen| screen.wait(300));
    assert!(run("umount", &[]), "it is held");
    screens[..2]
        .iter_mut()
        .for_each(|screen| closes(screen, "it closes"));

    // Formatted: another disk is at the same place, with something of the same name.
    plug();
    let mut screen = one(&desk, &file);
    screen.wait(300);
    assert!(run("umount", &[]));
    fs::write(plug(), "new").unwrap();
    screen.wait(300);
    if screen.files.window.window().is_visible() {
        assert_eq!(fact(&screen, "Size").as_deref(), Some("3 bytes"));
    }

    // Taken away while its checksum is worked out and all in it is counted. Nothing breaks that off
    // here, as a stick that is pulled out does, so it closes when it is through.
    desk.file("Stick/a.txt", vec![b'a'; 20 << 20]);
    let mut screens = [one(&desk, &file), one(&desk, &folder)];
    screens[0].files.window.set_tab(2);
    screens[0].files.window.invoke_went(2);
    screens[0].turn();
    assert!(run("umount", &["-l"]));
    screens
        .iter_mut()
        .for_each(|screen| closes(screen, "it closes"));
}

#[test]
#[ignore = "draws pictures"]
fn pictures() {
    let to = PathBuf::from(std::env::var_os("FILES_PICTURES").expect("a folder for them"));
    let desk = Desk::new();
    let photo = desk.photo("Pictures/Norway/fjord-morning.jpg", (1200, 1600));
    chmod(&photo, 0o644);
    let mut all = vec![photo.clone()];
    for name in ["cabin.jpg", "Hike/1.jpg", "Hike/2.jpg", "Hike/Lake/3.jpg"] {
        desk.photo(&format!("Pictures/Norway/{name}"), (1600, 1200));
    }
    let norway = desk.home.join("Pictures/Norway");
    all.extend([norway.join("cabin.jpg"), norway.join("Hike")]);
    chmod(&all[1], 0o444);
    desk.file(
        ".local/share/applications/pictures.desktop",
        "[Desktop Entry]\nType=Application\nName=Pictures\nExec=true %f\nMimeType=image/jpeg;\n",
    );
    desk.file(
        ".config/mimeapps.list",
        "[Default Applications]\nimage/jpeg=pictures.desktop\n[Added Associations]\nimage/jpeg=pictures.desktop;\n",
    );
    let worker = || Arc::new(Quick::default());
    for dark in [false, true] {
        let save = |screen: &mut Window, what: &str| {
            screen.files.window.global::<ui::Theme>().set_dark(dark);
            screen.wait(700);
            let mode = if dark { "dark" } else { "light" };
            screen.save(&to.join(format!("properties-{what}-{mode}.png")));
        };
        let mut screen = show_with(&desk, Of::Things(vec![photo.clone()]), worker(), 1.5);
        screen.until("the apps", |screen| {
            screen.files.window.get_apps().row_count() > 0
        });
        save(&mut screen, "file");
        screen.files.window.set_name("fjord.jpg".into());
        save(&mut screen, "rename");
        go(&mut screen, 1);
        save(&mut screen, "permissions");
        go(&mut screen, 2);
        screen.until("the checksums", |screen| {
            let sums = screen.files.window.get_sums();
            sums.iter().all(|sum| !sum.waits)
        });
        let sum = screen.files.window.get_sums().row_data(0).unwrap().value;
        screen.files.window.set_compare(sum.clone());
        screen.files.window.invoke_compare_typed(sum);
        save(&mut screen, "checksums");
        let mut screen = show_with(&desk, Of::Things(vec![norway.clone()]), worker(), 1.5);
        save(&mut screen, "folder");
        go(&mut screen, 1);
        save(&mut screen, "folder-permissions");
        let mut screen = show_with(&desk, Of::Things(all.clone()), worker(), 1.5);
        save(&mut screen, "several");
        let mut screen = show_with(&desk, Of::Disk("/dev/sda1".into()), worker(), 1.5);
        screen.files.disks_are(vec![stick()]);
        save(&mut screen, "disk");
    }
}
