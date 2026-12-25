//! No file stays open. In a program of its own, because the other tests have files open, too.

mod common;

use std::fs;

use common::*;
use porcelain_files_engine::{Control, Fault, Quiet, delete_for_good, trash};
use rustix::process::{Resource, getrlimit, setrlimit};

fn open_files() -> usize {
    fs::read_dir("/proc/self/fd").unwrap().count()
}

#[test]
fn nothing_stays_open() {
    drop((Temp::here(), Temp::other_disk()));
    let before = open_files();
    // One left open in each round, or one for each folder, and it fails.
    let few = before as u64 + 12;
    let mut limit = getrlimit(Resource::Nofile);
    limit.current = Some(few);
    setrlimit(Resource::Nofile, limit).unwrap();

    for (moves, other) in [(false, false), (false, true), (true, false), (true, true)] {
        let work = if moves {
            porcelain_files_engine::move_to
        } else {
            porcelain_files_engine::copy
        };
        for looks in 0.. {
            assert!(looks < 500, "it never ends");
            let here = Temp::here();
            let there = if other {
                Temp::other_disk()
            } else {
                Temp::here()
            };
            here.file("Trip/Notes/one.txt", "1");
            here.file("Trip/big.bin", vec![7; 20 << 20]);
            here.folder("Trip/Nothing");
            let from = [here.path("Trip"), here.file("z.txt", "z")];
            let control = Control::stops_after(looks);
            let report = work(&from, &there.0, &control, &mut Quiet);
            let what = format!("after {looks} looks, moves {moves}, other disk {other}");
            assert_eq!(open_files(), before, "{what}");
            whole(undo(&report));
            assert_eq!(open_files(), before, "{what}, undone");
            if report.ended.is_none() {
                break;
            }
        }
    }

    // Folders in each other, as deep as they are copied: stopped on the way, and then all.
    let here = Temp::here();
    let there = Temp::other_disk();
    let deep = here.path(&"d/".repeat(450));
    fs::create_dir_all(&deep).unwrap();
    fs::write(deep.join("f"), "deep").unwrap();
    let from = [here.path("d")];
    let control = Control::stops_after(800);
    let report = porcelain_files_engine::copy(&from, &there.0, &control, &mut Quiet);
    assert!(matches!(report.ended, Some(Fault::Stopped)), "{report:?}");
    assert!(there.look().is_empty());
    whole(porcelain_files_engine::move_to(
        &from,
        &there.0,
        &Control::new(),
        &mut Quiet,
    ));
    assert!(here.look().is_empty());
    let trashed = trash(&there.path("d")).unwrap();
    delete_for_good(&trashed).unwrap();
    assert!(!trashed.item.exists());
    assert_eq!(open_files(), before);
}
