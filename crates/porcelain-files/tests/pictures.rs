//! Pictures of the real window, to look at: `FILES_PICTURES=folder cargo test --test pictures
//! -- --ignored`. The glass is see-through in them.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use common::Desk;
use porcelain_disks::{State, Volume};
use porcelain_files::sticks::System;
use porcelain_files::ui;
use slint::platform::Key;
use slint::{ComponentHandle as _, Model as _};

#[test]
#[ignore = "draws pictures"]
fn pictures() {
    let to = PathBuf::from(std::env::var_os("FILES_PICTURES").expect("a folder for them"));
    let desk = Desk::new();
    for name in ["Documents", "Downloads", "Music", "Videos", "Projects"] {
        desk.folder(name);
    }
    for (name, size) in [
        ("fjord-morning.jpg", 3_840_000),
        ("cabin.jpg", 2_910_000),
        ("northern-lights-over-the-lake.jpg", 5_120_000),
        ("drone-over-the-bay.mp4", 184_000_000),
        ("ferry-song.mp3", 6_300_000),
        ("packing-list.txt", 1_200),
        ("tickets.pdf", 482_000),
        ("photos.zip", 61_000_000),
    ] {
        let file = desk.file(&format!("Pictures/Norway/{name}"), "");
        fs::File::options()
            .write(true)
            .open(file)
            .unwrap()
            .set_len(size)
            .unwrap();
    }
    for i in 0..12 {
        desk.file(&format!("Pictures/Norway/Hike/{i}.jpg"), "a");
    }
    desk.photo("Pictures/Norway/cabin.jpg", (1600, 1200));
    desk.photo("Pictures/Norway/fjord-morning.jpg", (1200, 1600));
    desk.folder("Pictures/Norway/Boat");
    desk.folder("Pictures/Empty");
    let norway = desk.home.join("Pictures/Norway");
    for dark in [false, true] {
        let name = |what: &str| {
            to.join(format!(
                "{what}-{}.png",
                if dark { "dark" } else { "light" }
            ))
        };
        for (view, what) in ["icons", "list", "columns"].iter().enumerate() {
            let mut screen = desk.open_sized(&norway, 1.25);
            screen.ui().global::<ui::Theme>().set_dark(dark);
            screen.ui().invoke_viewed(view as i32);
            screen.wait(50);
            let column = if view == 2 { 2 } else { 0 };
            screen.ui().invoke_clicked(column, 3, false, false);
            screen.wait(400);
            screen.save(&name(what));
            screen.ui().invoke_preview_changed(true);
            screen.ui().invoke_clicked(column, 2, false, false);
            screen.wait(600);
            screen.save(&name(&format!("{what}-preview")));
            if view == 0 {
                for row in [5, 6] {
                    screen.ui().invoke_clicked(column, row, true, false);
                }
                screen.wait(400);
                screen.save(&name("several"));
                screen.ui().invoke_clicked(column, 1, false, false);
                let works = [ui::Work {
                    icon: "copy".into(),
                    name: "Copying 248 items to Backup".into(),
                    under: "3.1 GB of 7.4 GB, about 2 minutes left".into(),
                    value: 0.42,
                    paused: false,
                }];
                screen
                    .ui()
                    .set_works(slint::ModelRc::new(slint::VecModel::from(works.to_vec())));
                screen.wait(600);
                screen.save(&name("folder"));
            }
            screen.ui().invoke_preview_changed(false);
            if view != 1 {
                continue;
            }
            screen.right_click((400., 240.));
            screen.wait(400);
            screen.save(&name("menu"));
            screen.key(Key::Escape);
            screen.wait(400);
            let stick = Volume {
                device: "/dev/sda1".into(),
                label: "HOLIDAY".into(),
                state: State::Closed,
                ..Volume::default()
            };
            screen.files.sticks_are(Arc::new(System), vec![stick]);
            screen.wait(50);
            for (at, what) in ["Porcelain", "HOLIDAY"].iter().enumerate() {
                let places = screen.ui().get_places();
                let row = places.iter().position(|place| place.text == *what);
                screen
                    .ui()
                    .invoke_place_menu(row.unwrap() as i32, 90., 330.);
                screen.wait(400);
                screen.save(&name(["computer-menu", "stick-menu"][at]));
                screen.key(Key::Escape);
                screen.wait(400);
            }
            screen.key(Key::F2);
            screen.wait(500);
            screen.save(&name("rename"));
            screen.key(Key::Escape);
            screen.wait(400);
            screen.key(Key::Delete);
            screen.wait(700);
            screen.save(&name("trashed"));
            screen.ctrl('z');
            screen.until("it's back", |screen| screen.names().len() == 10);
            let places = screen.ui().get_places();
            let trash = places.iter().position(|place| place.text == "Trash");
            screen.ui().invoke_went(trash.unwrap() as i32);
            screen.wait(400);
            screen.save(&name("empty"));
        }
        view_options(&desk, &norway, dark, &name);
    }
}

/// The panel, icons of all sizes, and the path as something to type.
fn view_options(desk: &Desk, folder: &Path, dark: bool, name: &dyn Fn(&str) -> PathBuf) {
    let mut screen = desk.open_sized(folder, 1.25);
    screen.ui().global::<ui::Theme>().set_dark(dark);
    let mut look = |view: i32, size: Option<f32>, compact: bool, panel: bool, what: &str| {
        screen.ui().invoke_viewed(view);
        if let Some(size) = size {
            screen.ui().invoke_sized(size);
        }
        screen.ui().set_compact(compact);
        screen.wait(600);
        if panel {
            screen.ui().invoke_show_options();
            screen.wait(500);
        }
        screen.save(&name(what));
        if panel {
            screen.key(Key::Escape);
            screen.wait(400);
        }
    };
    look(0, None, false, true, "options-icons");
    look(0, Some(0.), false, false, "size-smallest");
    look(0, Some(0.5), false, false, "size-half");
    look(0, Some(1.), false, false, "size-largest");
    look(0, Some(12. / 72.), true, false, "compact-icons");
    look(1, None, true, true, "options-list");
    look(2, None, true, false, "compact-columns");
    screen.ui().set_compact(false);
    screen.ctrl('l');
    screen.wait(400);
    screen.save(&name("path"));
    screen.write("/no/such");
    screen.key(Key::Return);
    screen.wait(400);
    screen.save(&name("path-wrong"));
}
