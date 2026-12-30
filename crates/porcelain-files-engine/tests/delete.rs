//! Deleting for good, and all of the trash at once. In a file of its own: here the trash is only
//! what each test puts in it.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use common::*;
use porcelain_files_engine::{
    Control, Fault, Phase, Progress, Quiet, Report, Trashed, delete as delete_here, delete_all,
    finish, leftovers, restore_all, trash, trash_all, trashed,
};

/// One test after the other.
fn alone() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    TURN.lock().unwrap_or_else(|failed| failed.into_inner())
}

/// On the disk with the home folder, and on the one that is tried, if there is one.
fn places() -> Vec<Temp> {
    let mut all = vec![Temp::here()];
    if std::env::var_os("FILES_TEST_DISK").is_some() {
        all.push(Temp::other_disk());
    }
    all
}

fn delete(all: &[Trashed]) -> Report {
    delete_all(all, &Control::new(), &mut Quiet)
}

/// Those that this test put there.
fn from(temp: &Temp) -> Vec<Trashed> {
    let mut all = trashed();
    all.retain(|one| {
        one.from
            .as_ref()
            .is_some_and(|from| from.starts_with(&temp.0))
    });
    all
}

fn bin_of(one: &Trashed) -> PathBuf {
    one.item.parent().unwrap().parent().unwrap().to_path_buf()
}

/// What was cut off there.
fn left_in(bin: &Path) -> Vec<PathBuf> {
    let mut left = leftovers();
    left.retain(|one| one.starts_with(bin));
    left
}

/// Nothing of ours is left where nobody sees it, and no note without its thing.
#[track_caller]
fn is_tidy(bin: &Path) {
    let names = |path: &Path| -> Vec<String> {
        let all = fs::read_dir(path).into_iter().flatten().flatten();
        let mut all: Vec<_> = all
            .map(|entry| entry.file_name().into_string().unwrap())
            .collect();
        all.sort();
        all
    };
    assert_eq!(names(bin), ["files", "info"]);
    let notes: Vec<_> = names(&bin.join("files"))
        .iter()
        .map(|name| format!("{name}.trashinfo"))
        .collect();
    let mut notes = notes;
    notes.sort();
    assert_eq!(names(&bin.join("info")), notes);
    assert_eq!(mode(&bin.join("files")) & 0o700, 0o700);
}

/// Some files, a folder with folders in it, and an empty one. All of it goes into the trash.
fn some(temp: &Temp, name: &str) -> Vec<PathBuf> {
    for n in 0..3 {
        temp.file(&format!("{name}{n}.txt"), format!("{name} {n}"));
        temp.file(&format!("{name}Box/{n}/a.txt"), format!("{name} a {n}"));
        temp.file(&format!("{name}Box/{n}/In/b.txt"), format!("{name} b {n}"));
    }
    temp.folder(&format!("{name}Empty"));
    let mut all: Vec<_> = (0..3)
        .map(|n| temp.path(&format!("{name}{n}.txt")))
        .collect();
    all.push(temp.path(&format!("{name}Box")));
    all.push(temp.path(&format!("{name}Empty")));
    let report = whole(trash_all(&all, &Control::new(), &mut Quiet));
    assert_eq!(report.done.steps.len(), all.len());
    all
}

/// All that is in the trash from here, by where it was.
fn in_trash(temp: &Temp) -> Tree {
    let mut tree = Tree::new();
    for one in from(temp) {
        let name = one.from.unwrap();
        let name = name.strip_prefix(&temp.0).unwrap().to_str().unwrap();
        if one.item.is_dir() {
            tree.insert(name.into(), "folder".into());
            let inside = look(&one.item);
            tree.extend(
                inside
                    .into_iter()
                    .map(|(at, what)| (format!("{name}/{at}"), what)),
            );
        } else {
            let text = fs::read_to_string(&one.item).unwrap();
            tree.insert(name.into(), format!("file {text}"));
        }
    }
    tree
}

#[test]
fn all_of_it_is_away_before_the_first_one_is_deleted() {
    let _turn = alone();
    for temp in places() {
        some(&temp, "a");
        let all = from(&temp);
        let bin = bin_of(&all[0]);
        let (mut told, mut last) = (Vec::new(), Progress::default());
        let mut talk = Answers {
            clash: porcelain_files_engine::OnClash::Stop,
            on: |now: &Progress| {
                told.push((now.phase, from(&temp).len()));
                last = now.clone();
            },
        };
        whole(delete_all(&all, &Control::new(), &mut talk));
        assert_eq!(told[0], (Phase::Counting, 0));
        assert!(told.contains(&(Phase::Working, 0)));
        // 3 files, 6 in the box, with its 7 folders, and the empty one.
        assert_eq!(last.all_items, 17);
        is_tidy(&bin);
        assert!(from(&temp).is_empty());
    }
}

#[test]
fn only_what_was_asked_for() {
    let _turn = alone();
    for temp in places() {
        some(&temp, "a");
        let all = from(&temp);
        let bin = bin_of(&all[0]);
        // This came while the question was open.
        some(&temp, "b");
        let (before, new) = (in_trash(&temp), |name: &String| name.starts_with('b'));
        whole(delete(&all));
        let left: Tree = before.into_iter().filter(|(name, _)| new(name)).collect();
        assert_eq!(in_trash(&temp), left);
        is_tidy(&bin);
        whole(delete(&from(&temp)));
    }
}

/// Says so when it goes, also if a test fails: nobody waits for who isn't there anymore.
struct Ends<'a>(&'a AtomicBool);

impl Drop for Ends<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Another program throws things away all the time, while the trash is emptied again and again.
/// Only what was seen may go.
#[test]
fn what_comes_at_the_same_moment_stays() {
    // So many more than one round before, however slow the disk is.
    const AHEAD: usize = 400;
    let _turn = alone();
    for temp in places() {
        let (thrown, rounds) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let (thrown_all, over) = (AtomicBool::new(false), AtomicBool::new(false));
        let mut seen = Vec::new();
        let mut look = || {
            let all = from(&temp);
            for one in &all {
                let from = one.from.as_ref();
                let from = from.unwrap_or_else(|| panic!("{:?} has no note", one.item));
                let number = from.file_stem().unwrap().to_str().unwrap();
                assert_eq!(fs::read_to_string(&one.item).unwrap(), number);
                seen.push(number.parse::<usize>().unwrap());
            }
            all
        };
        thread::scope(|scope| {
            scope.spawn(|| {
                let _ends = Ends(&thrown_all);
                let mut n = 0;
                // Until both were at it at once for a while.
                while n < 1000 || rounds.load(Ordering::Relaxed) < 5 {
                    while n >= (rounds.load(Ordering::Relaxed) + 1) * AHEAD {
                        if over.load(Ordering::Relaxed) {
                            return;
                        }
                        thread::yield_now();
                    }
                    trash(&temp.file(&format!("{n}.txt"), n.to_string())).unwrap();
                    n += 1;
                }
                thrown.store(n, Ordering::Relaxed);
            });
            let _ends = Ends(&over);
            while !thrown_all.load(Ordering::Relaxed) {
                whole(delete(&look()));
                rounds.fetch_add(1, Ordering::Relaxed);
            }
        });
        whole(delete(&look()));
        seen.sort();
        let all: Vec<_> = (0..thrown.into_inner()).collect();
        assert!(seen == all, "{} of {}", seen.len(), all.len());
    }
}

#[test]
fn asked_five_times() {
    let _turn = alone();
    for temp in places() {
        (0..40).for_each(|n| drop(some(&temp, &format!("{n}-"))));
        let all = from(&temp);
        let bin = bin_of(&all[0]);
        thread::scope(|scope| {
            for _ in 0..5 {
                scope.spawn(|| whole(delete(&all)));
            }
        });
        assert!(from(&temp).is_empty());
        is_tidy(&bin);
    }
}

#[test]
fn stopped_anywhere() {
    let _turn = alone();
    for temp in places() {
        for part in [false, true] {
            let mut stops = 0;
            for looks in 0.. {
                some(&temp, "a");
                let mut all = from(&temp);
                let bin = bin_of(&all[0]);
                // Not all of it: then each is moved by itself.
                if part {
                    some(&temp, "stays");
                }
                let before = in_trash(&temp);
                if part {
                    all.pop();
                }
                let report = delete_all(&all, &Control::stops_after(looks), &mut Quiet);
                let left = in_trash(&temp);
                // All that is left is as it was, and has its note.
                for (name, what) in &left {
                    assert_eq!(before.get(name), Some(what), "{name} after {looks} looks");
                }
                let stays =
                    |tree: &Tree| tree.keys().filter(|name| name.starts_with("stays")).count();
                assert_eq!(stays(&left), stays(&before));
                is_tidy(&bin);
                assert!(left_in(&bin).is_empty());
                whole(delete(&from(&temp)));
                if report.ended.is_none() {
                    break;
                }
                stops += 1;
                if stops > 5 {
                    assert!(
                        left.len() < before.len() || looks < 15,
                        "nothing is deleted"
                    );
                }
            }
            assert!(stops > 15, "only {stops} places to stop");
        }
    }
}

/// Not a test of its own: what [`killed_anywhere`] starts and kills.
#[test]
#[ignore]
fn work_to_be_killed() {
    let Some(temp) = std::env::var_os("KILLED").map(PathBuf::from) else {
        return;
    };
    // The home of the test that started this one, not a new one. Other tests have things in the
    // trash of other disks.
    let mut all = trashed();
    all.retain(|one| {
        let from = one
            .from
            .as_ref()
            .and_then(|from| from.strip_prefix(&temp).ok());
        from.is_some_and(|name| !name.to_str().unwrap().starts_with("stays"))
    });
    println!("ready");
    delete(&all);
}

#[test]
fn killed_anywhere() {
    use std::io::{BufRead as _, BufReader};
    let _turn = alone();
    let rounds = std::env::var("FILES_TEST_KILLS").map_or(40u32, |n| n.parse().unwrap());
    let run = |temp: &Temp| {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "work_to_be_killed", "--ignored", "--nocapture"])
            .env("KILLED", &temp.0)
            .env("HOME", home())
            .stdout(std::process::Stdio::piped())
            // It says that nobody listens anymore.
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        while !lines.next().unwrap().unwrap().contains("ready") {}
        child
    };
    for temp in places() {
        let fill = |round: u32| {
            for n in 0..20 {
                some(&temp, &format!("{n}-"));
            }
            // In every other round not all of it goes.
            if round.is_multiple_of(2) {
                some(&temp, "stays");
            }
        };
        fill(1);
        let bin = bin_of(&from(&temp)[0]);
        let start = std::time::Instant::now();
        run(&temp).wait().unwrap();
        let mut long = start.elapsed();
        assert!(from(&temp).is_empty());
        let (mut killed, mut found) = (0, 0);
        for round in 0..rounds {
            fill(round);
            let before = in_trash(&temp);
            let mut child = run(&temp);
            let sleeps = long * round / rounds;
            thread::sleep(sleeps);
            if child.try_wait().unwrap().is_none() {
                killed += 1;
            } else {
                // Other tests slowed it down when it was measured: it takes less than this now.
                long = sleeps.mul_f64(0.7);
            }
            child.kill().unwrap();
            child.wait().unwrap();
            let what = format!("killed in round {round}");
            let left = left_in(&bin);
            found += u32::from(!left.is_empty());
            whole(finish(&left, &Control::new(), &mut Quiet));
            is_tidy(&bin);
            // What nobody asked for is all there. The rest is there whole, or not at all.
            let now = in_trash(&temp);
            for (name, content) in &before {
                let top = name.split('/').next().unwrap();
                let is_there = now.get(name) == Some(content);
                assert!(
                    is_there || !name.starts_with("stays"),
                    "{name} is lost, {what}"
                );
                assert_eq!(is_there, now.contains_key(top), "half of {name}, {what}");
            }
            whole(delete(&from(&temp)));
        }
        assert!(killed > rounds / 8, "only {killed} were killed in time");
        println!("killed {killed} of {rounds} in time, {found} left something to finish");
    }
}

/// While it was made, or taken away again: then there is less in it than usual.
#[test]
fn cut_off_at_the_very_start_or_end() {
    let _turn = alone();
    for temp in places() {
        let one = trash(&temp.file("a.txt", "a")).unwrap();
        let bin = bin_of(&one);
        for mark in ["gone", "sorting"] {
            for parts in [&[][..], &["files"], &["info"], &["files", "info"]] {
                let aside = bin.join(format!(".porcelain-{mark}-1"));
                fs::create_dir(&aside).unwrap();
                for part in parts {
                    fs::create_dir(aside.join(part)).unwrap();
                }
                whole(finish(&left_in(&bin), &Control::new(), &mut Quiet));
                is_tidy(&bin);
                assert_eq!(from(&temp).len(), 1, "{mark} {parts:?}");
            }
        }
        whole(delete(&from(&temp)));
    }
}

#[test]
fn locked_folders_go_and_come_back() {
    let _turn = alone();
    let lock = |path: &Path| fs::set_permissions(path, fs::Permissions::from_mode(0o500)).unwrap();
    for temp in places().into_iter().filter(Temp::is_full_disk) {
        for (part, stop) in [(false, false), (true, false), (false, true), (true, true)] {
            temp.file("Box/In/a.txt", "a");
            let one = trash(&temp.path("Box")).unwrap();
            lock(&one.item.join("In"));
            lock(&one.item);
            // Something new, so that it can't go back in one step, and isn't all of it.
            let other = part.then(|| trash(&temp.file("other.txt", "o")).unwrap());
            let control = if stop {
                Control::stops_after(2)
            } else {
                Control::new()
            };
            let report = delete_all(std::slice::from_ref(&one), &control, &mut Quiet);
            assert_eq!(report.ended.is_some(), stop);
            assert_eq!(one.item.exists(), stop, "part {part}");
            if stop {
                assert_eq!(mode(&one.item), 0o500);
                assert_eq!(from(&temp).len(), 1 + usize::from(part));
            }
            assert!(report.problems.is_empty(), "{report:?}");
            assert!(other.is_none_or(|other| other.item.exists()));
            is_tidy(&bin_of(&one));
            whole(delete(&from(&temp)));
        }
    }
}

#[test]
fn back_beside_something_new_with_the_same_name() {
    let _turn = alone();
    let temp = Temp::here();
    let one = trash(&temp.file("a.txt", "old")).unwrap();
    let control = Control::new();
    let mut new = None;
    let mut talk = Answers {
        clash: porcelain_files_engine::OnClash::Stop,
        on: |now: &Progress| {
            // It is out of the trash, and the name is free.
            if now.phase == Phase::Counting && new.is_none() {
                new = Some(trash(&temp.file("a.txt", "new")).unwrap());
                control.stop();
            }
        },
    };
    let report = delete_all(std::slice::from_ref(&one), &control, &mut talk);
    assert!(report.ended.is_some());
    assert_eq!(new.unwrap().item, one.item);
    let texts: BTreeMap<_, _> = from(&temp)
        .into_iter()
        .map(|one| (fs::read_to_string(&one.item).unwrap(), one.from.unwrap()))
        .collect();
    let path = temp.path("a.txt");
    assert_eq!(
        texts,
        [("new".into(), path.clone()), ("old".into(), path)].into()
    );
    is_tidy(&bin_of(&one));
    whole(delete(&from(&temp)));
}

#[test]
fn many_there_and_back() {
    let _turn = alone();
    for temp in places() {
        let all: Vec<_> = (0..300)
            .map(|n| temp.file(&format!("Many/{n}.txt"), n.to_string()))
            .collect();
        let before = temp.look();
        let mut paths = all.clone();
        // One that isn't there doesn't hold up the others.
        paths.insert(7, temp.path("Many/nothing"));
        let report = trash_all(&paths, &Control::new(), &mut Quiet);
        assert_eq!(report.problems.len(), 1);
        assert_eq!(report.done.steps.len(), 300);
        assert_eq!(fs::read_dir(temp.path("Many")).unwrap().count(), 0);
        // Stopped, some are back and the others are still in the trash.
        let stopped = restore_all(&from(&temp), &Control::stops_after(100), &mut Quiet);
        assert!(stopped.ended.is_some());
        assert_eq!(from(&temp).len(), 200);
        let back = whole(restore_all(&from(&temp), &Control::new(), &mut Quiet));
        assert!(back.done.is_nothing());
        assert_eq!(temp.look(), before);
        thread::sleep(Duration::from_millis(1));
    }
}

/// Without the trash in between: all of it goes, and nothing else.
#[test]
fn from_where_they_are() {
    let _turn = alone();
    for temp in places() {
        let kept = temp.file("Kept/inside.txt", "kept");
        let mut paths = vec![
            temp.file("a.txt", "a"),
            temp.file("Box/Deep/b.txt", "b")
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .to_path_buf(),
        ];
        // Sticks have no links.
        let link = temp.0.join("link");
        if std::os::unix::fs::symlink(kept.parent().unwrap(), &link).is_ok() {
            paths.push(link);
        }
        // One that was thrown away before stays in the trash.
        trash(&temp.file("a.txt", "older")).unwrap();
        temp.file("a.txt", "a");
        let report = delete_here(&paths, &Control::new(), &mut Quiet);
        whole(report);
        assert!(paths.iter().all(|path| fs::symlink_metadata(path).is_err()));
        assert_eq!(fs::read_to_string(&kept).unwrap(), "kept");
        let left = from(&temp);
        assert_eq!(left.len(), 1);
        assert_eq!(fs::read_to_string(&left[0].item).unwrap(), "older");
        is_tidy(&bin_of(&left[0]));
        // What is in the trash already can't go there: it is deleted where it is.
        let report = delete_here(&[left[0].item.clone()], &Control::new(), &mut Quiet);
        whole(report);
        assert!(fs::symlink_metadata(&left[0].item).is_err());
        fs::remove_dir_all(bin_of(&left[0]).join("info")).unwrap();
    }
}

/// Stopped at any moment, each thing is gone or in its old place, and never in the trash.
#[test]
fn stopped_on_the_way() {
    let _turn = alone();
    for temp in places() {
        let mut ended = false;
        for looks in 0..200 {
            let paths: Vec<PathBuf> = (0..6)
                .map(|n| temp.file(&format!("Stop/{n}/x/{n}.txt"), n.to_string()))
                .map(|file| file.parent().unwrap().parent().unwrap().to_path_buf())
                .collect();
            let report = delete_here(&paths, &Control::stops_after(looks), &mut Quiet);
            assert!(report.problems.is_empty(), "{:?}", report.problems);
            assert!(from(&temp).is_empty(), "after {looks} looks");
            for (n, path) in paths.iter().enumerate() {
                let file = path.join(format!("x/{n}.txt"));
                if let Ok(content) = fs::read_to_string(file) {
                    assert_eq!(content, n.to_string());
                }
            }
            let there = paths.iter().filter(|path| path.exists()).count();
            match report.ended {
                Some(Fault::Stopped) if looks == 0 => assert_eq!(there, 6),
                Some(Fault::Stopped) => {}
                None => {
                    assert_eq!(there, 0);
                    ended = true;
                }
                other => panic!("{other:?}"),
            }
            let _ = fs::remove_dir_all(temp.0.join("Stop"));
            if ended {
                break;
            }
        }
        assert!(ended, "it never got to the end");
    }
}
