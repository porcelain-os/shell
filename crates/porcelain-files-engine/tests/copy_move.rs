//! Copying and moving, on one disk and to another one (`FILES_TEST_DISK`, or the one in memory).

mod common;

use std::fs::{self, File};
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use common::*;
use porcelain_files_engine::{
    Control, Fault, OnClash, Phase, Progress, Quiet, clean_up, new_folder, rename, trashed,
};

/// A folder with a bit of everything.
fn trip(temp: &Temp, links: bool) -> std::path::PathBuf {
    temp.file("Trip/photo.jpg", vec![7; 3 << 20]);
    temp.file("Trip/empty.txt", "");
    temp.file("Trip/Notes/žluťoučký kůň.txt", "ahoj");
    temp.folder("Trip/Nothing");
    if links {
        symlink("photo.jpg", temp.path("Trip/best")).unwrap();
        symlink("/nowhere/at/all", temp.path("Trip/broken")).unwrap();
    }
    temp.path("Trip")
}

#[test]
fn a_copy_is_the_same_on_both_disks() {
    for other in [false, true] {
        let here = Temp::here();
        let there = if other {
            Temp::other_disk()
        } else {
            Temp::here()
        };
        let trip = trip(&here, there.is_full_disk());
        let time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_500_000_000);
        for name in ["photo.jpg", "Notes", ""] {
            File::open(trip.join(name))
                .unwrap()
                .set_modified(time)
                .unwrap();
        }
        let before = here.look();
        let report = whole(copy(&[&trip], &there.0));
        assert_eq!(here.look(), before);
        assert_eq!(there.look(), before);
        assert_eq!(report.placed, [there.path("Trip")]);
        for name in ["Trip/photo.jpg", "Trip/Notes", "Trip"] {
            let copied = fs::metadata(there.path(name)).unwrap().modified().unwrap();
            assert_eq!(copied, time, "{name}");
        }
        // Undone, it is in the trash; done again, it is back.
        let undone = whole(undo(&report));
        assert_eq!(
            there.look().len() - usize::from(there.path(&bin()).exists()),
            left_in_bin(&there)
        );
        whole(undo(&undone));
        let mut now = there.look();
        now.retain(|name, _| !name.starts_with(".Trash"));
        assert_eq!(now, before);
        assert_eq!(here.look(), before);
    }
}

fn bin() -> String {
    format!(".Trash-{}", rustix::process::getuid().as_raw())
}

/// What lies in the trash of the test's own folder, which has one only if it is a disk's top.
fn left_in_bin(temp: &Temp) -> usize {
    let bin = temp.path(&bin());
    if bin.exists() { look(&bin).len() } else { 0 }
}

#[test]
fn permissions_and_programs_notes_are_kept() {
    let here = Temp::here();
    let run = here.file("Tools/run.sh", "echo");
    let locked = here.file("Tools/Locked/read.txt", "only");
    fs::set_permissions(&run, fs::Permissions::from_mode(0o4755)).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o400)).unwrap();
    fs::set_permissions(here.path("Tools/Locked"), fs::Permissions::from_mode(0o500)).unwrap();
    let flags = rustix::fs::XattrFlags::empty();
    let noted = rustix::fs::setxattr(&run, "user.from", b"web", flags).is_ok();
    let to = Temp::here();
    let report = whole(copy(&[&here.path("Tools")], &to.0));
    // A program that runs as its owner is not something a copy should be.
    assert_eq!(mode(&to.path("Tools/run.sh")), 0o755);
    assert_eq!(
        fs::metadata(to.path("Tools/run.sh")).unwrap().mode() & 0o7000,
        0
    );
    assert_eq!(mode(&to.path("Tools/Locked")), 0o500);
    assert_eq!(mode(&to.path("Tools/Locked/read.txt")), 0o400);
    if noted {
        let mut value = [0; 8];
        let length = rustix::fs::getxattr(to.path("Tools/run.sh"), "user.from", &mut value);
        assert_eq!(&value[..length.unwrap()], b"web");
    }
    whole(undo(&report));
}

#[test]
fn a_big_empty_file_stays_small() {
    let here = Temp::here();
    let there = Temp::other_disk();
    let disk = here.file("machine.img", "");
    let file = File::options().write(true).open(&disk).unwrap();
    file.set_len(64 << 20).unwrap();
    use std::os::unix::fs::FileExt as _;
    file.write_at(b"in the middle", 40 << 20).unwrap();
    drop(file);
    let before = here.look();
    // Not every disk can leave them out: FAT, exFAT and NTFS.
    let kind = rustix::fs::statfs(&there.0).unwrap().f_type as u32;
    let leaves_out = ![0x4d44, 0x2011_bab0, 0x7366_746e].contains(&kind);
    let mut last = Progress::default();
    let mut talk = Answers {
        clash: OnClash::KeepBoth,
        on: |now: &Progress| last = now.clone(),
    };
    let from = [disk];
    whole(porcelain_files_engine::copy(
        &from,
        &there.0,
        &Control::new(),
        &mut talk,
    ));
    assert_eq!(there.look(), before);
    assert_eq!((last.bytes, last.all_bytes), (64 << 20, 64 << 20));
    // Only what is really written counts for the time it takes.
    let near = |bytes: u64| {
        if leaves_out {
            bytes < 8 << 20
        } else {
            bytes == 64 << 20
        }
    };
    assert!(
        near(last.written()) && last.to_write() < 8 << 20,
        "{last:?}"
    );
    if leaves_out {
        let blocks = fs::metadata(there.path("machine.img")).unwrap().blocks();
        assert!(blocks * 512 < 8 << 20, "{blocks} blocks");
    }
}

#[test]
fn a_move_and_back_on_both_disks() {
    for other in [false, true] {
        let here = Temp::here();
        let there = if other {
            Temp::other_disk()
        } else {
            Temp::here()
        };
        let trip = trip(&here, there.is_full_disk());
        let note = here.file("note.txt", "a note");
        let before = here.look();
        let report = whole(move_to(&[&trip, &note], &there.0));
        assert_eq!(there.look(), before);
        assert!(here.look().is_empty());
        let undone = whole(undo(&report));
        assert_eq!(here.look(), before);
        assert!(there.look().is_empty());
        whole(undo(&undone));
        assert_eq!(there.look(), before);
        assert!(here.look().is_empty());
    }
}

#[test]
fn a_copy_next_to_itself_gets_a_number() {
    let here = Temp::here();
    let photo = here.file("photo.jpg", "sea");
    let trip = trip(&here, true);
    whole(copy(&[&photo, &trip], &here.0));
    whole(copy(&[&photo], &here.0));
    let now = here.look();
    for name in ["photo.jpg", "photo (2).jpg", "photo (3).jpg"] {
        assert_eq!(now[name], "file sea");
    }
    assert_eq!(look(&here.path("Trip")), look(&here.path("Trip (2)")));
    // A move to where it is does nothing.
    let report = whole(move_to(&[&photo], &here.0));
    assert!(report.done.is_nothing());
    assert_eq!(here.look(), now);
}

#[test]
fn every_answer_when_the_name_is_taken() {
    for moves in [false, true] {
        for other in [false, true] {
            for clash in [
                OnClash::KeepBoth,
                OnClash::Replace,
                OnClash::Merge,
                OnClash::Skip,
                OnClash::Stop,
            ] {
                let here = Temp::here();
                let there = if other {
                    Temp::other_disk()
                } else {
                    Temp::here()
                };
                let from = [here.file("a.txt", "new"), here.folder("Box")];
                here.file("Box/same.txt", "new same");
                here.file("Box/only new.txt", "n");
                there.file("a.txt", "old");
                there.file("Box/same.txt", "old same");
                there.file("Box/only old.txt", "o");
                let (before_here, before_there) = (here.look(), there.look());

                let control = Control::new();
                let work = if moves {
                    porcelain_files_engine::move_to
                } else {
                    porcelain_files_engine::copy
                };
                let report = work(&from, &there.0, &control, &mut answer(clash));
                let what = format!("{moves} {other} {clash:?} {report:?}");
                assert!(report.problems.is_empty(), "{what}");
                let now = there.look();
                let has = |name: &str, content: &str| {
                    assert_eq!(
                        now.get(name),
                        Some(&format!("file {content}")),
                        "{name} {what}"
                    );
                };
                match clash {
                    OnClash::KeepBoth => {
                        has("a.txt", "old");
                        has("a (2).txt", "new");
                        has("Box/same.txt", "old same");
                        has("Box (2)/same.txt", "new same");
                    }
                    OnClash::Replace => {
                        has("a.txt", "new");
                        has("Box/same.txt", "new same");
                        assert!(!now.contains_key("Box/only old.txt"), "{what}");
                    }
                    // Only folders merge: the files in both are skipped by this answer.
                    OnClash::Merge => {
                        has("a.txt", "old");
                        has("Box/same.txt", "old same");
                        has("Box/only new.txt", "n");
                        has("Box/only old.txt", "o");
                    }
                    OnClash::Skip => assert_eq!(now, before_there, "{what}"),
                    OnClash::Stop => {
                        assert!(matches!(report.ended, Some(Fault::Stopped)));
                        assert_eq!(now, before_there, "{what}");
                    }
                }
                // There and back.
                let undone = whole(undo(&report));
                assert_eq!(here.look(), before_here, "{what}");
                assert_eq!(there.look(), before_there, "{what}");
                let mut again = whole(undo(&undone));
                assert_eq!(there.look(), now, "{what}");
                again = whole(undo(&again));
                assert_eq!(
                    (here.look(), there.look()),
                    (before_here, before_there),
                    "{what}"
                );
                drop(again);
            }
        }
    }
}

#[test]
fn a_folder_does_not_go_into_itself() {
    let here = Temp::here();
    here.file("a/b/c/deep.txt", "deep");
    here.file("a/b/a/inner.txt", "inner");
    symlink("a/b/c", here.path("way in")).unwrap();
    let before = here.look();
    for into in ["a", "a/b/c", "way in"] {
        for report in [
            copy(&[&here.path("a")], &here.path(into)),
            move_to(&[&here.path("a")], &here.path(into)),
        ] {
            assert!(matches!(one_problem(&report), Fault::IntoItself), "{into}");
        }
        assert_eq!(here.look(), before);
    }
    // `a/b/a` would replace the `a` that it is in.
    for work in [
        porcelain_files_engine::copy,
        porcelain_files_engine::move_to,
    ] {
        let from = [here.path("a/b/a")];
        let report = work(
            &from,
            &here.0,
            &Control::new(),
            &mut answer(OnClash::Replace),
        );
        assert!(matches!(one_problem(&report), Fault::IntoItself));
        assert_eq!(here.look(), before);
    }
}

#[test]
fn the_same_thing_twice_moves_once() {
    let here = Temp::here();
    let trip = trip(&here, true);
    let inside = trip.join("photo.jpg");
    let before = here.look();
    let to = Temp::here();
    whole(move_to(&[&inside, &trip, &trip], &to.0));
    assert_eq!(to.look(), before);
}

#[test]
fn a_thing_that_is_no_file_is_left_out() {
    let here = Temp::here();
    here.file("Box/a.txt", "a");
    let pipe = here.path("Box/pipe");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&pipe)
            .status()
            .unwrap()
            .success()
    );
    let there = Temp::other_disk();
    let report = copy(&[&here.path("Box")], &there.0);
    assert!(matches!(one_problem(&report), Fault::NotAFile));
    assert_eq!(there.look().len(), 2);
    // A move leaves the original whole then.
    let report = move_to(&[&here.path("Box")], &there.0);
    assert!(matches!(one_problem(&report), Fault::NotAFile));
    assert!(pipe.exists() && here.path("Box/a.txt").exists());
}

#[test]
fn what_may_not_be_read_is_left_out_and_nothing_is_lost() {
    if is_root() {
        eprintln!("skipped: an administrator may read everything");
        return;
    }
    let here = Temp::here();
    let there = Temp::other_disk();
    here.file("Box/a.txt", "a");
    let secret = here.file("Box/secret.txt", "s");
    here.file("Box/Closed/in.txt", "i");
    let closed = here.path("Box/Closed");
    fs::set_permissions(&secret, fs::Permissions::from_mode(0o000)).unwrap();
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();
    for work in [
        porcelain_files_engine::copy,
        porcelain_files_engine::move_to,
    ] {
        let from = [here.path("Box")];
        let report = work(&from, &there.0, &Control::new(), &mut Quiet);
        assert_eq!(report.problems.len(), 2, "{report:?}");
        assert!(
            report
                .problems
                .iter()
                .all(|p| matches!(p.fault, Fault::NotAllowed))
        );
        assert!(secret.exists() && closed.exists() && here.path("Box/a.txt").exists());
    }
    assert_eq!(there.look().len(), 4);

    // Out of a folder that may not be changed, and into one.
    let fixed = here.file("Fixed/f.txt", "f");
    fs::set_permissions(here.path("Fixed"), fs::Permissions::from_mode(0o500)).unwrap();
    let before = there.look();
    let report = move_to(&[&fixed], &there.0);
    assert!(matches!(one_problem(&report), Fault::NotAllowed));
    assert_eq!(there.look(), before);
    let report = copy(&[&here.path("Box/a.txt")], &here.path("Fixed"));
    assert!(matches!(one_problem(&report), Fault::NotAllowed));
    assert_eq!(fs::read(&fixed).unwrap(), b"f");
}

#[test]
fn what_changes_during_a_move_keeps_its_original() {
    type Change = fn(&Path);
    let changes: [Change; 4] = [
        |trip| fs::write(trip.join("Notes/new.txt"), "new").unwrap(),
        |trip| fs::write(trip.join("empty.txt"), "not anymore").unwrap(),
        |trip| fs::remove_file(trip.join("photo.jpg")).unwrap(),
        |trip| fs::rename(trip.join("photo.jpg"), trip.join("sea.jpg")).unwrap(),
    ];
    for change in changes {
        let here = Temp::here();
        let there = Temp::other_disk();
        let trip = trip(&here, there.is_full_disk());
        let mut changed = None;
        let mut talk = Answers {
            clash: OnClash::KeepBoth,
            on: |now: &Progress| {
                if now.phase == Phase::Finishing && changed.is_none() {
                    change(&trip);
                    changed = Some(here.look());
                }
            },
        };
        let from = [trip.clone()];
        let report = porcelain_files_engine::move_to(&from, &there.0, &Control::new(), &mut talk);
        assert!(!report.problems.is_empty(), "{report:?}");
        assert_eq!(here.look(), changed.unwrap());
        assert!(there.path("Trip/photo.jpg").exists());
    }
}

#[test]
fn a_file_that_never_rests_is_not_copied_half() {
    let here = Temp::here();
    let there = Temp::other_disk();
    let log = here.file("Box/log.txt", vec![b'x'; 12 << 20]);
    here.file("Box/calm.txt", "calm");
    let (writes, stop) = (AtomicUsize::new(0), AtomicBool::new(false));
    thread::scope(|scope| {
        scope.spawn(|| {
            use std::io::Write as _;
            let mut file = File::options().append(true).open(&log).unwrap();
            while !stop.load(Ordering::Relaxed) {
                file.write_all(b"more").unwrap();
                writes.fetch_add(1, Ordering::Relaxed);
                thread::sleep(Duration::from_micros(50));
            }
        });
        while writes.load(Ordering::Relaxed) == 0 {
            thread::yield_now();
        }
        let report = move_to(&[&here.path("Box")], &there.0);
        stop.store(true, Ordering::Relaxed);
        let fault = one_problem(&report);
        assert!(matches!(fault, Fault::Changed | Fault::InUse), "{report:?}");
    });
    assert!(here.path("Box/calm.txt").exists());
    let whole = |path: &Path| {
        let bytes = fs::read(path).unwrap();
        let (first, more) = bytes.split_at(12 << 20);
        assert!(first.iter().all(|&byte| byte == b'x') && more.len() % 4 == 0);
        assert!(more.chunks(4).all(|four| four == b"more"));
        more.len() / 4
    };
    assert_eq!(whole(&log), writes.into_inner(), "all that was written");
    // It may have paused just long enough for a whole copy.
    let copy = there.path("Box/log.txt");
    if copy.exists() {
        whole(&copy);
    }
}

/// Someone who only paused writes on later, and it has to end up somewhere.
#[test]
fn a_file_that_is_still_open_stays() {
    use std::io::Write as _;
    let here = Temp::here();
    let there = Temp::other_disk();
    let log = here.file("Box/log.txt", "one");
    here.file("Box/calm.txt", "calm");
    let mut file = File::options().append(true).open(&log).unwrap();
    let report = move_to(&[&here.path("Box")], &there.0);
    assert!(matches!(one_problem(&report), Fault::InUse), "{report:?}");
    file.write_all(b", two").unwrap();
    drop(file);
    assert_eq!(fs::read(&log).unwrap(), b"one, two");
    assert!(here.path("Box/calm.txt").exists());

    // Only read: nothing speaks against it.
    let file = File::open(&log).unwrap();
    let report = move_to(&[&here.path("Box")], &there.0);
    assert!(report.is_whole(), "{report:?}");
    assert!(!here.path("Box").exists());
    drop(file);
}

/// Each thing is whole in one of the two places, and there are no pieces.
#[track_caller]
fn nothing_lost(before: &Tree, here: &Temp, there: &Temp, moves: bool, what: &str) {
    let (left, arrived) = (here.look(), there.look());
    assert!(!has_pieces(&there.0), "pieces {what}");
    let tops = before.keys().filter(|name| !name.contains('/'));
    for top in tops {
        let of = |tree: &Tree| -> Tree {
            tree.iter()
                .filter(|(name, _)| *name == top || name.starts_with(&format!("{top}/")))
                .map(|(name, what)| (name.clone(), what.clone()))
                .collect()
        };
        let (was, left, arrived) = (of(before), of(&left), of(&arrived));
        assert!(
            arrived.is_empty() || arrived == was,
            "half of {top} arrived {what}"
        );
        assert!(
            left == was || moves && arrived == was,
            "{top} is lost {what}"
        );
    }
}

#[test]
fn stopped_at_every_point() {
    for (moves, other) in [(false, false), (false, true), (true, false), (true, true)] {
        for looks in 0.. {
            assert!(looks < 500, "it never ends");
            let here = Temp::here();
            let there = if other {
                Temp::other_disk()
            } else {
                Temp::here()
            };
            let from = [
                trip(&here, there.is_full_disk()),
                here.file("big.bin", vec![3; 20 << 20]),
                here.file("z.txt", "z"),
            ];
            let before = here.look();
            let control = Control::stops_after(looks);
            let work = if moves {
                porcelain_files_engine::move_to
            } else {
                porcelain_files_engine::copy
            };
            let report = work(&from, &there.0, &control, &mut Quiet);
            let what = format!("after {looks} looks, moves {moves}, other disk {other}");
            nothing_lost(&before, &here, &there, moves, &what);
            if report.ended.is_none() {
                assert_eq!(there.look(), before, "{what}");
                assert!(looks > 1);
                break;
            }
            assert!(matches!(report.ended, Some(Fault::Stopped)), "{report:?}");
            whole(undo(&report));
            assert_eq!(here.look(), before, "{what}");
        }
    }
}

/// Not a test of its own: what [`killed_at_any_moment`] starts and kills.
#[test]
#[ignore]
fn work_to_be_killed() {
    let path = |name| std::env::var_os(name).map(std::path::PathBuf::from);
    let (Some(from), Some(into)) = (path("KILLED_FROM"), path("KILLED_INTO")) else {
        return;
    };
    // The home of the test that started this one, not a new one.
    let from: Vec<_> = fs::read_dir(from)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    let work = if std::env::var_os("KILLED_MOVES").is_some() {
        porcelain_files_engine::move_to
    } else {
        porcelain_files_engine::copy
    };
    println!("ready");
    work(&from, &into, &Control::new(), &mut Quiet);
}

#[test]
fn killed_at_any_moment() {
    use std::io::{BufRead as _, BufReader};
    let mut killed = 0;
    let rounds = std::env::var("FILES_TEST_KILLS").map_or(60u32, |n| n.parse().unwrap());
    // How long it takes here when nobody stops it. The first two are only for that.
    let mut whole = [Duration::ZERO; 2];
    for (round, measures) in (0..2)
        .map(|n| (n, true))
        .chain((0..rounds).map(|n| (n, false)))
    {
        let moves = round % 2 == 0;
        let here = Temp::here();
        let there = Temp::other_disk();
        trip(&here, there.is_full_disk());
        for n in 0..30 {
            here.file(&format!("Many/{n}.bin"), vec![n; 200_000]);
        }
        here.file("big.bin", vec![9; 30 << 20]);
        let before = here.look();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child
            .args(["--exact", "work_to_be_killed", "--ignored", "--nocapture"])
            .env("KILLED_FROM", &here.0)
            .env("KILLED_INTO", &there.0)
            .env("HOME", home())
            .stdout(std::process::Stdio::piped());
        if moves {
            child.env("KILLED_MOVES", "1");
        }
        let mut child = child.spawn().unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        while !lines.next().unwrap().unwrap().contains("ready") {}
        let whole = &mut whole[usize::from(moves)];
        if measures {
            let start = Instant::now();
            assert!(child.wait().unwrap().success());
            *whole = start.elapsed();
            clean_up();
            continue;
        }
        // More of them early on, and the last ones when it may be done.
        let far = f64::from(round) / f64::from(rounds);
        let sleeps = whole.mul_f64(far * far * 1.2);
        thread::sleep(sleeps);
        if child.try_wait().unwrap().is_none() {
            killed += 1;
        } else {
            // It was measured while other tests slowed it down, and takes less than this now.
            *whole = sleeps.mul_f64(0.7);
        }
        child.kill().unwrap();
        child.wait().unwrap();
        clean_up();
        let what = format!("killed in round {round}");
        assert!(!has_pieces(&there.0), "{what}");
        // A move may be cut off while it removes originals: then all of it has arrived.
        let (left, arrived) = (here.look(), there.look());
        for (name, content) in &before {
            let top = name.split('/').next().unwrap();
            let has = |tree: &Tree| tree.get(name) == Some(content);
            assert!(
                has(&left) || moves && has(&arrived),
                "{name} is lost, {what}"
            );
            assert_eq!(
                arrived.contains_key(top),
                has(&arrived),
                "half of {name}, {what}"
            );
        }
    }
    assert!(killed > rounds / 3, "only {killed} were killed in time");
}

/// A program puts something new into a folder while its originals are being removed. The folder
/// stays, with that, and undo brings all the rest back next to it.
#[test]
fn something_new_while_originals_go() {
    let count = 4000;
    let all = |folder: &Path| fs::read_dir(folder).map(|all| all.flatten().count());
    // On a busy computer the folder can be gone before the program had a look. Then once more.
    let in_time = (0..20).find_map(|_| {
        let (here, there) = (Temp::here(), Temp::other_disk());
        for n in 0..count {
            here.file(&format!("Trip/{n}"), n.to_string());
        }
        let trip = here.path("Trip");
        let writer = {
            let trip = trip.clone();
            thread::spawn(move || {
                while all(&trip)? == count {}
                fs::write(trip.join("new"), "new")
            })
        };
        let report = move_to(&[&trip], &there.0);
        match writer.join().unwrap() {
            Ok(()) => Some((here, there, report)),
            Err(error) => {
                assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
                // Nothing got lost on the way.
                assert!(!trip.exists());
                assert_eq!(all(&there.path("Trip")).unwrap(), count);
                None
            }
        }
    });
    let (here, there, report) = in_time.expect("the program is never in time");
    let (trip, there_trip) = (here.path("Trip"), there.path("Trip"));
    assert!(matches!(&report.problems[..], [one] if matches!(one.fault, Fault::Changed)));
    assert_eq!((all(&trip).unwrap(), all(&there_trip).unwrap()), (1, count));
    let undone = whole(undo(&report));
    assert_eq!(all(&trip).unwrap(), 1);
    assert!(!there_trip.exists());
    let back = here.path("Trip (2)");
    assert_eq!(undone.placed, std::slice::from_ref(&back));
    for n in 0..count {
        let words = fs::read_to_string(back.join(n.to_string())).unwrap();
        assert_eq!(words, n.to_string());
    }
}

#[test]
fn work_that_goes_on_keeps_its_pieces() {
    let here = Temp::here();
    let there = Temp::other_disk();
    here.file("big.bin", vec![5; 40 << 20]);
    let before = here.look();
    let mut cleaned = 0;
    let mut talk = Answers {
        clash: OnClash::KeepBoth,
        on: |now: &Progress| {
            if now.phase != Phase::Counting {
                clean_up();
                cleaned += 1;
            }
        },
    };
    let from = [here.path("big.bin")];
    whole(porcelain_files_engine::copy(
        &from,
        &there.0,
        &Control::new(),
        &mut talk,
    ));
    assert!(cleaned > 0);
    assert_eq!(there.look(), before);
}

#[test]
fn many_at_once_with_the_same_name() {
    let to = Temp::here();
    let far = Temp::other_disk();
    let sources: Vec<_> = (0..24)
        .map(|n| {
            let temp = if n % 3 == 0 {
                Temp::other_disk()
            } else {
                Temp::here()
            };
            temp.file("same.txt", format!("number {n}"));
            temp
        })
        .collect();
    for (into, last) in [(&to, false), (&far, true)] {
        thread::scope(|scope| {
            for (n, source) in sources.iter().enumerate() {
                scope.spawn(move || {
                    let from = [source.path("same.txt")];
                    let control = Control::new();
                    whole(if last && n % 2 == 1 {
                        porcelain_files_engine::move_to(&from, &into.0, &control, &mut Quiet)
                    } else {
                        porcelain_files_engine::copy(&from, &into.0, &control, &mut Quiet)
                    });
                });
            }
        });
        let mut contents: Vec<_> = into.look().into_values().collect();
        contents.sort();
        let mut all: Vec<_> = (0..24).map(|n| format!("file number {n}")).collect();
        all.sort();
        assert_eq!(contents, all);
    }
}

#[test]
fn very_deep_folders() {
    for (depth, works) in [(450, true), (1800, false)] {
        let here = Temp::here();
        let mut path = here.path("d");
        (1..depth).for_each(|_| path.push("d"));
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("f"), "deep").unwrap();
        let to = Temp::other_disk();
        let report = move_to(&[&here.path("d")], &to.0);
        assert_eq!(report.is_whole(), works);
        assert_eq!(to.look().values().any(|what| what == "file deep"), works);
        assert_eq!(path.exists(), !works);
        if !works {
            assert!(matches!(one_problem(&report), Fault::TooDeep));
        }
        // From the inside: all at once takes an open file for each, which the other tests need.
        let top = if works { &to.0 } else { &here.0 };
        let mut path = top.join(path.strip_prefix(&here.0).unwrap());
        fs::remove_file(path.join("f")).unwrap();
        while path != *top {
            fs::remove_dir(&path).unwrap();
            path.pop();
        }
    }
}

#[test]
fn a_new_name() {
    let here = Temp::here();
    let one = here.file("one.txt", "1");
    here.file("two.txt", "2");
    let before = here.look();
    assert!(matches!(
        rename(&one, "two.txt".as_ref()),
        Err(Fault::NameTaken)
    ));
    for bad in ["", "..", "a/b", &"x".repeat(256)] {
        assert!(
            matches!(rename(&one, bad.as_ref()), Err(Fault::BadName)),
            "{bad}"
        );
    }
    assert_eq!(here.look(), before);
    let done = rename(&one, "ONE.txt".as_ref()).unwrap();
    assert_eq!(here.look()["ONE.txt"], "file 1");
    let report = porcelain_files_engine::undo(&done, &Control::new(), &mut Quiet);
    whole(report);
    assert_eq!(here.look(), before);

    // On a stick, big and small letters can be the same.
    let stick = Temp::other_disk();
    let photo = stick.file("photo.jpg", "sea");
    rename(&photo, "Photo.jpg".as_ref()).unwrap();
    assert_eq!(
        stick.look().into_iter().collect::<Vec<_>>(),
        [("Photo.jpg".into(), "file sea".into())]
    );
}

#[test]
fn a_new_folder() {
    let here = Temp::here();
    let (one, _) = new_folder(&here.0, "New folder".as_ref()).unwrap();
    let (two, done) = new_folder(&here.0, "New folder".as_ref()).unwrap();
    assert_eq!(
        (one, &two),
        (here.path("New folder"), &here.path("New folder (2)"))
    );
    let in_trash = trashed().len();
    whole(porcelain_files_engine::undo(
        &done,
        &Control::new(),
        &mut Quiet,
    ));
    assert!(!two.exists());
    // An empty one just goes.
    assert!(
        trashed().iter().all(|t| t.from.as_ref() != Some(&two)),
        "{in_trash}"
    );
}
