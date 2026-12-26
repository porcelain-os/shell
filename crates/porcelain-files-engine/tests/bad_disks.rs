//! Disks that are full, or break off in the middle. `disks.sh` makes them and runs these.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use common::*;
use porcelain_files_engine::{
    Control, Fault, News, OnClash, Phase, Progress, Quiet, clean_up, delete_all, delete_for_good,
    follow, trash,
};

fn path(name: &str) -> PathBuf {
    std::env::var_os(name)
        .unwrap_or_else(|| panic!("run it through disks.sh, which sets {name}"))
        .into()
}

fn free(folder: &Path) -> u64 {
    let stat = rustix::fs::statvfs(folder).unwrap();
    stat.f_bavail * stat.f_frsize
}

/// Runs what the script gave: `break`, or `mend`, which also mounts it again. `leave` takes it out
/// as it should be, `back` puts it in again, `forget` lets Linux forget its names, and `fresh`
/// formats it.
fn disk(what: &str) {
    assert!(ask(what, &[]), "{what}");
}

/// With paths: `inside` opens another disk at one, `bind` makes the first show up at the second,
/// too, `outside` closes it, and `subvolume` makes a btrfs folder with a number of its own.
fn ask(what: &str, paths: &[&Path]) -> bool {
    let mut script = Command::new("bash");
    script.arg(path("FILES_TEST_SCRIPT")).arg(what).args(paths);
    script.status().unwrap().success()
}

/// Following a folder doesn't hold on to its disk.
#[test]
#[ignore]
fn a_followed_disk_is_taken_out() {
    let stick = Temp::other_disk();
    stick.file("Box/a.txt", "a");
    let (send, news) = std::sync::mpsc::channel();
    let follow = follow(&stick.path("Box"), move |now| drop(send.send(now)));
    let next = || news.recv_timeout(Duration::from_secs(20));
    while !matches!(next().unwrap(), News::Read { follows: true }) {}
    stick.file("Box/b.txt", "b");
    assert!(matches!(next(), Ok(News::Changed { .. } | News::All(_))));
    std::thread::sleep(Duration::from_millis(500));
    disk("leave");
    let last = news.iter().last();
    disk("back");
    assert!(matches!(last, Some(News::Ended(Fault::Gone))), "{last:?}");
    drop(follow);
}

/// Sticks call the same file `Photo.txt` and `PHOTO.TXT`. Once Linux has forgotten how it is really
/// called, it tells of changes to it under the name that a program used.
#[test]
#[ignore]
fn another_case_is_no_second_file() {
    let stick = Temp::other_disk();
    stick.file("Photo.txt", "1");
    let mut shown = Shown::new(&stick.0);
    disk("forget");
    fs::write(stick.path("PHOTO.TXT"), "12").unwrap();
    shown.is_right(&stick.0);
    disk("forget");
    fs::remove_file(stick.path("pHoTo.txt")).ok();
    // So that it hears of something in any case.
    stick.file("last.txt", "");
    while !shown.files.contains_key("last.txt") {
        assert!(shown.next(LONG).is_some());
    }
    shown.is_right(&stick.0);
}

/// What is on a disk that is open in a folder stays, whatever is done to the folder.
#[test]
#[ignore]
fn another_disk_inside() {
    let refused = |fault: &Fault| matches!(fault, Fault::DiskInside);
    // Also one that has the same number, as it is a second way to the same disk.
    for (on_stick, same) in [(false, false), (false, true), (true, false), (true, true)] {
        let round = format!("on the stick {on_stick}, the same disk {same}");
        println!("{round}");
        let (here, there) = if on_stick {
            (Temp::other_disk(), Temp::here())
        } else {
            (Temp::here(), Temp::other_disk())
        };
        here.file("Box/A/mine.txt", "mine");
        here.file("Box/z.txt", "z");
        let at = here.folder("Box/In it/My Disk");
        let real = here.folder("Real");
        let open = |at: &Path| {
            let done = if same {
                ask("bind", &[&real, at])
            } else {
                ask("inside", &[at])
            };
            assert!(done, "{round}");
            fs::write(at.join("keep.txt"), "keep").unwrap();
        };
        open(&at);
        let boxed = here.path("Box");
        let before = here.look();
        assert_eq!(before["Box/In it/My Disk/keep.txt"], "file keep");

        // The folder, and the disk itself.
        for what in [&boxed, &at] {
            let fault = trash(what).unwrap_err();
            assert!(refused(&fault), "{round}: {fault:?}");
            let report = move_to(&[what], &there.0);
            assert!(refused(one_problem(&report)), "{round}: {report:?}");
            assert!(there.look().is_empty(), "{round}");
        }
        // A new one can't take its place.
        let new = there.file("Box/new.txt", "new");
        let mut talk = Answers {
            clash: OnClash::Replace,
            on: |_: &Progress| {},
        };
        let from = [there.path("Box")];
        let report = porcelain_files_engine::copy(&from, &here.0, &Control::new(), &mut talk);
        assert!(refused(one_problem(&report)), "{round}: {report:?}");
        fs::remove_file(new).unwrap();
        fs::remove_dir(&from[0]).unwrap();
        assert_eq!(here.look(), before, "{round}");

        // Moved on its own disk, it goes along, and back. A copy has what is on it, too.
        let into = here.folder("Into");
        let moved = whole(move_to(&[&boxed], &into));
        assert!(into.join("Box/In it/My Disk/keep.txt").exists(), "{round}");
        whole(undo(&moved));
        fs::remove_dir(&into).unwrap();
        whole(copy(&[&boxed], &there.0));
        let copied = there.path("Box/In it/My Disk/keep.txt");
        assert_eq!(fs::read(copied).unwrap(), b"keep", "{round}");
        assert_eq!(here.look(), before, "{round}");
        assert!(ask("outside", &[&at]));

        // Opened in something that is in the trash.
        let trashed = trash(&boxed).unwrap();
        let at = trashed.item.join("In it/My Disk");
        open(&at);
        let before = look(&trashed.item);
        let fault = delete_for_good(&trashed).unwrap_err();
        assert!(refused(&fault), "{round}: {fault:?}");
        assert_eq!(look(&trashed.item), before, "{round}");
        // All of it at once: the other one goes.
        let other = trash(&here.file("other.txt", "o")).unwrap();
        let both = [trashed.clone(), other.clone()];
        let report = delete_all(&both, &Control::new(), &mut Quiet);
        assert!(refused(one_problem(&report)), "{round}: {report:?}");
        assert_eq!(look(&trashed.item), before, "{round}");
        assert!(!other.item.exists());
        assert!(ask("outside", &[&at]));
        delete_for_good(&trashed).unwrap();
        assert!(!trashed.item.exists());
    }

    // A part of btrfs has a number of its own, but it is no other disk.
    if std::env::var("FILES_TEST_KIND").is_ok_and(|kind| kind == "btrfs") {
        let stick = Temp::other_disk();
        stick.file("Box/a.txt", "a");
        assert!(ask("subvolume", &[&stick.path("Box/Part")]));
        stick.file("Box/Part/b.txt", "b");
        delete_for_good(&trash(&stick.path("Box")).unwrap()).unwrap();
        assert!(stick.look().is_empty());
    }
}

/// Opened there while the folder is already being removed.
#[test]
#[ignore]
fn a_disk_that_opens_meanwhile() {
    let (mut opened, mut middle) = (0, 0);
    let mut many = 1500;
    for round in 0..15 {
        let stick = Temp::other_disk();
        let keep = stick.file("Real/keep.txt", "keep");
        // No files: a FAT stick takes its time for each.
        for n in 0..many {
            stick.folder(&format!("Box/{n}/a"));
        }
        let all = many;
        let at = stick.folder("Box/700/Disk");
        let real = stick.path("Real");
        let trashed = trash(&stick.path("Box")).unwrap();
        let at = trashed
            .item
            .join(at.strip_prefix(stick.path("Box")).unwrap());
        let result = std::thread::scope(|scope| {
            let removes = scope.spawn(|| delete_for_good(&trashed));
            std::thread::sleep(Duration::from_millis(round));
            // Too late in some rounds: then it is gone.
            let in_time = ask("bind", &[&real, &at]);
            opened += u32::from(in_time);
            if !in_time {
                many = (many * 2).min(24_000);
            }
            removes.join().unwrap()
        });
        assert_eq!(
            fs::read(&keep).unwrap(),
            b"keep",
            "round {round}: {result:?}"
        );
        if let Err(fault) = result {
            assert!(
                matches!(fault, Fault::DiskInside),
                "round {round}: {fault:?}"
            );
            // Some of it has gone: so it wasn't the look before the start that stopped it.
            middle += u32::from(fs::read_dir(&trashed.item).unwrap().count() < all);
            assert!(ask("outside", &[&at]));
            delete_for_good(&trashed).unwrap();
        }
    }
    a_disk_that_opens_aside();
    println!("opened in {opened} of 15 rounds, in {middle} of them in the middle");
    assert!(middle > 0, "it was never in the middle");
}

/// The same while all of the trash is on its way out: the folder is somewhere else by then.
fn a_disk_that_opens_aside() {
    let mut middle = 0;
    for round in 0..8 {
        let stick = Temp::other_disk();
        let keep = stick.file("Real/keep.txt", "keep");
        for n in 0..300 {
            stick.folder(&format!("Box/{n}/a"));
        }
        let at = stick.folder("Box/150/Disk");
        let trashed = trash(&stick.path("Box")).unwrap();
        let bin = trashed.item.parent().unwrap().parent().unwrap().to_owned();
        let mut opened = None;
        let mut talk = Answers {
            clash: OnClash::Stop,
            on: |now: &Progress| {
                if now.phase == Phase::Working && opened.is_none() {
                    let mut aside = fs::read_dir(&bin).unwrap().map(|one| one.unwrap().path());
                    let hidden = |path: &PathBuf| path.to_str().unwrap().contains("/.porcelain-");
                    let aside = aside.find(hidden).unwrap();
                    let at = aside
                        .join("files/Box")
                        .join(at.strip_prefix(stick.path("Box")).unwrap());
                    opened = Some(ask("bind", &[&stick.path("Real"), &at]));
                }
            },
        };
        let all = std::slice::from_ref(&trashed);
        let report = delete_all(all, &Control::new(), &mut talk);
        assert_eq!(
            fs::read(&keep).unwrap(),
            b"keep",
            "round {round}: {report:?}"
        );
        assert_eq!(opened, Some(true));
        assert!(
            matches!(one_problem(&report), Fault::DiskInside),
            "{report:?}"
        );
        // What is left of it is in the trash again.
        let left = fs::read_dir(&trashed.item).unwrap().count();
        assert!(left > 0);
        middle += u32::from(left < 300);
        assert!(ask("outside", &[&trashed.item.join("150/Disk")]));
        delete_for_good(&trashed).unwrap();
    }
    assert!(middle > 0, "it was never in the middle");
}

/// A 40 MB disk.
#[test]
#[ignore]
fn a_full_disk() {
    let small = Temp::other_disk();
    let here = Temp::here();
    small.file("mine.txt", "mine");
    for n in 0..60 {
        here.file(&format!("Big/{n}.bin"), vec![n; 1 << 20]);
    }
    let (before_here, before_there) = (here.look(), small.look());
    // Known before anything is written.
    let mut most = 0;
    let mut talk = Answers {
        clash: OnClash::KeepBoth,
        on: |now: &Progress| most = most.max(now.bytes),
    };
    let from = [here.path("Big")];
    let report = porcelain_files_engine::copy(&from, &small.0, &Control::new(), &mut talk);
    let Some(Fault::NoSpace { needed, free }) = report.ended else {
        panic!("{report:?}");
    };
    assert!(
        needed == 60 << 20 && free < needed && most == 0,
        "{needed} {free} {most}"
    );
    assert_eq!(small.look(), before_there);

    // Another program fills it meanwhile.
    for n in 30..60 {
        fs::remove_file(here.path(&format!("Big/{n}.bin"))).unwrap();
    }
    let before_less = here.look();
    for work in [
        porcelain_files_engine::copy,
        porcelain_files_engine::move_to,
    ] {
        let filler = small.path("filler");
        let mut filled = false;
        let mut talk = Answers {
            clash: OnClash::KeepBoth,
            on: |now: &Progress| {
                if now.phase == Phase::Working && !filled {
                    filled = true;
                    let _ = Command::new("dd")
                        .arg("if=/dev/zero")
                        .arg(format!("of={}", filler.display()))
                        .args(["bs=1M", "count=25", "status=none"])
                        .status();
                }
            },
        };
        let report = work(&from, &small.0, &Control::new(), &mut talk);
        assert!(
            matches!(report.ended, Some(Fault::NoSpace { .. })),
            "{report:?}"
        );
        assert_eq!(here.look(), before_less);
        fs::remove_file(&filler).unwrap();
        assert_eq!(small.look(), before_there);
    }
    assert!(before_here.len() > before_less.len());

    // Tiny files, which take far more room than their sizes say.
    for n in 0..60_000 {
        fs::write(here.path(&format!("Big/{n}")), "x").unwrap();
    }
    let count = fs::read_dir(here.path("Big")).unwrap().count();
    let report = porcelain_files_engine::move_to(&from, &small.0, &Control::new(), &mut Quiet);
    assert!(
        matches!(report.ended, Some(Fault::NoSpace { .. })),
        "{:?}",
        report.ended
    );
    assert_eq!(fs::read_dir(here.path("Big")).unwrap().count(), count);
    assert!(
        small.look() == before_there,
        "{} things are left",
        small.look().len()
    );
    // Full to the last byte, and the trash can still be emptied.
    let one = trash(&small.file("old.bin", vec![1; 4 << 20])).unwrap();
    for size in [1 << 20, 4096, 1] {
        for n in 0.. {
            let more = small.path(&format!("more {size} {n}"));
            if fs::write(more, vec![2; size]).is_err() || n == 2000 {
                break;
            }
        }
    }
    let full = crate::free(&small.0);
    whole(delete_all(&[one], &Control::new(), &mut Quiet));
    assert!(crate::free(&small.0) >= full + (3 << 20));
}

/// The disk with the home folder never fills up all the way.
#[test]
#[ignore]
fn the_systems_disk_keeps_some_room() {
    let here = Temp::here();
    let from = Temp::other_disk();
    let one = from.file("one.bin", vec![1; 1 << 20]);
    let stat = rustix::fs::statvfs(&here.0).unwrap();
    let keep = stat.f_blocks * stat.f_frsize / 50;
    let mut fault = None;
    for _ in 0..200 {
        let report = copy(&[&one], &here.0);
        fault = report.ended;
        if fault.is_some() {
            break;
        }
    }
    assert!(matches!(fault, Some(Fault::NoSpace { .. })), "{fault:?}");
    let left = free(&here.0);
    // A little less for what the disk itself notes down.
    assert!(
        left > keep / 2 && left < keep + (3 << 20),
        "{left} of {keep}"
    );
}

/// Breaks off while it is written to, and at the very end, when all seems done.
#[test]
#[ignore]
fn a_disk_that_breaks_off() {
    let often = std::env::var("FILES_TEST_BREAKS").map_or(1, |n| n.parse().unwrap());
    let rounds = [(false, false), (false, true), (true, false), (true, true)];
    for (at_end, moves) in std::iter::repeat_n(rounds, often).flatten() {
        let here = Temp::here();
        here.file("Trip/photo.jpg", vec![7; 5 << 20]);
        here.file("Trip/Notes/a.txt", "a");
        here.file("big.bin", vec![3; 24 << 20]);
        let before = here.look();
        let round = format!("at the end {at_end}, moves {moves}");
        println!("{round}");
        // No round has to live with what the one before broke.
        disk("fresh");
        let stick = path("FILES_TEST_DISK");
        let into = stick.join("into");
        fs::create_dir(&into).unwrap_or_else(|err| panic!("{round}: a new folder: {err}"));
        let mut broken = false;
        let mut talk = Answers {
            clash: OnClash::KeepBoth,
            on: |now: &Progress| {
                // The disk has the unfinished piece, but not yet that it got its name.
                if at_end && now.phase == Phase::Working {
                    rustix::fs::syncfs(fs::File::open(&into).unwrap()).unwrap();
                }
                let now = if at_end {
                    now.phase == Phase::Finishing
                } else {
                    now.phase == Phase::Working
                };
                if now && !broken {
                    broken = true;
                    disk("break");
                }
            },
        };
        let from = [here.path("Trip"), here.path("big.bin")];
        let work = if moves {
            porcelain_files_engine::move_to
        } else {
            porcelain_files_engine::copy
        };
        let report = work(&from, &into, &Control::new(), &mut talk);
        let what = format!("{round}: {report:?}");
        assert!(broken, "{what}");
        if at_end && report.is_whole() {
            // All of it was on the disk by then, by chance. That has to be true.
            disk("mend");
            assert_eq!(look(&into), before, "{what}");
            assert!(moves || here.look() == before, "{what}");
            println!("safe before it broke off ({round})");
            continue;
        }
        assert!(!report.is_whole(), "{what}");
        assert!(
            matches!(report.ended, Some(Fault::DiskGone | Fault::ReadOnly)),
            "{what}"
        );
        assert_eq!(here.look(), before, "{what}");
        // It comes back.
        disk("mend");
        clean_up();
        if !into.exists() || !has_pieces(&into) {
            continue;
        }
        // Linux's NTFS can refuse every change to a disk that broke off, until it is repaired.
        // Nothing else is a reason to leave pieces there.
        let refused = fs::write(stick.join("probe"), "x").err();
        let kind = std::env::var("FILES_TEST_KIND").unwrap_or_default();
        let known = kind == "ntfs3" && refused.is_some();
        assert!(
            known,
            "{what}: pieces are left, and a new file: {refused:?}"
        );
        println!("KNOWN: {kind} can't be written to after it broke off ({round}): {refused:?}");
    }
}

/// Copying from a disk that breaks off leaves nothing half there.
#[test]
#[ignore]
fn an_original_on_a_disk_that_breaks_off() {
    let from = path("FILES_TEST_DISK").join("from");
    disk("fresh");
    fs::create_dir(&from).unwrap();
    for n in 0..20 {
        fs::write(from.join(format!("{n}.bin")), vec![n; 1 << 20]).unwrap();
    }
    // So that it has to be read from the disk again.
    disk("mend");
    let to = Temp::here();
    let mut broken = false;
    let mut talk = Answers {
        clash: OnClash::KeepBoth,
        on: |now: &Progress| {
            if now.phase == Phase::Working && !broken {
                broken = true;
                disk("break");
            }
        },
    };
    let all: Vec<_> = (0..20).map(|n| from.join(format!("{n}.bin"))).collect();
    let report = porcelain_files_engine::move_to(&all, &to.0, &Control::new(), &mut talk);
    assert!(!report.is_whole(), "{report:?}");
    assert!(!has_pieces(&to.0));
    for (name, what) in to.look() {
        let n: u8 = name.trim_end_matches(".bin").parse().unwrap();
        fs::write(to.path("same"), vec![n; 1 << 20]).unwrap();
        assert_eq!(to.look()["same"], what, "{name}");
        fs::remove_file(to.path("same")).unwrap();
    }
    disk("mend");
    // Whatever didn't arrive is still there.
    for n in 0..20 {
        let name = format!("{n}.bin");
        assert!(
            from.join(&name).exists() || to.path(&name).exists(),
            "{name}"
        );
    }
}
