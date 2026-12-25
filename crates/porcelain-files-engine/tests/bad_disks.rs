//! Disks that are full, or break off in the middle. `disks.sh` makes them and runs these.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use common::*;
use porcelain_files_engine::{
    Control, Fault, News, OnClash, Phase, Progress, Quiet, clean_up, follow,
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
    let script = path("FILES_TEST_SCRIPT");
    let done = Command::new("bash").arg(script).arg(what).status().unwrap();
    assert!(done.success(), "{what}");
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
    for (at_end, moves) in [(false, false), (false, true), (true, false), (true, true)] {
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
