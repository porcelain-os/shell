//! The trash and undo.

mod common;

use std::fs;
use std::os::unix::fs::symlink;

use common::*;
use porcelain_files_engine::{
    Clash, Control, Fault, History, OnClash, OnProblem, Problem, Quiet, Talk, Trashed,
    delete_for_good, new_folder, rename, restore, trash, trashed,
};

#[test]
fn into_the_trash_and_back() {
    for temp in [Temp::here(), Temp::other_disk()] {
        temp.file("My things/ž 100%.txt", "one");
        let folder = temp.path("My things");
        let before = temp.look();
        let mine = trash(&folder).unwrap();
        assert!(!folder.exists());
        assert_eq!(mine.from.as_deref(), Some(&*folder));
        let listed = trashed();
        let found = listed.iter().find(|one| one.item == mine.item);
        assert_eq!(found, Some(&mine));
        assert_eq!(restore(&mine).unwrap(), folder);
        let mut now = temp.look();
        now.retain(|name, _| !name.starts_with(".Trash"));
        assert_eq!(now, before);
        assert!(!trashed().iter().any(|one| one.item == mine.item));
    }
}

#[test]
fn other_apps_can_read_it() {
    let temp = Temp::here();
    let file = temp.file("a b.txt", "x");
    trash(&file).unwrap();
    let bin = home().join(".local/share/Trash");
    assert_eq!(mode(&bin), 0o700);
    let notes: Vec<_> = fs::read_dir(bin.join("info"))
        .unwrap()
        // The other tests take theirs out meanwhile.
        .filter_map(|entry| fs::read_to_string(entry.unwrap().path()).ok())
        .collect();
    let path = file.to_str().unwrap().replace(' ', "%20");
    let note = notes.iter().find(|note| note.contains(&path)).unwrap();
    let lines: Vec<_> = note.lines().collect();
    assert_eq!(lines[0], "[Trash Info]");
    assert_eq!(lines[1], format!("Path={path}"));
    let date = lines[2].strip_prefix("DeletionDate=").unwrap();
    assert!(date.len() == 19 && date.as_bytes()[10] == b'T', "{date}");
}

#[test]
fn many_with_the_same_name() {
    let temp = Temp::here();
    let file = temp.path("same.txt");
    let all: Vec<_> = (0..20)
        .map(|n| {
            fs::write(&file, n.to_string()).unwrap();
            trash(&file).unwrap()
        })
        .collect();
    fs::write(&file, "still here").unwrap();
    for (n, one) in all.iter().enumerate().rev() {
        let back = restore(one).unwrap();
        assert_ne!(back, file);
        assert_eq!(fs::read_to_string(back).unwrap(), n.to_string());
    }
    assert_eq!(fs::read(&file).unwrap(), b"still here");
    assert_eq!(temp.look().len(), 21);
}

#[test]
fn the_longest_name_and_a_folder_that_is_gone() {
    let temp = Temp::here();
    let name = format!("{}.txt", "ř".repeat(125));
    let file = temp.file(&format!("Gone/Deeper/{name}"), "long");
    let one = trash(&file).unwrap();
    fs::remove_dir_all(temp.path("Gone")).unwrap();
    assert_eq!(restore(&one).unwrap(), file);
}

#[test]
fn a_link_goes_and_what_it_leads_to_stays() {
    let temp = Temp::here();
    temp.file("Real/keep.txt", "keep");
    let link = temp.path("link");
    symlink(temp.path("Real"), &link).unwrap();
    let inside = temp.folder("Box");
    symlink(temp.path("Real"), inside.join("way out")).unwrap();
    for path in [&link, &inside] {
        delete_for_good(&trash(path).unwrap()).unwrap();
        assert!(fs::symlink_metadata(path).is_err());
    }
    assert_eq!(fs::read(temp.path("Real/keep.txt")).unwrap(), b"keep");
}

#[test]
fn a_locked_folder_can_be_deleted_for_good() {
    use std::os::unix::fs::PermissionsExt as _;
    let temp = Temp::here();
    temp.file("Box/In/a.txt", "a");
    let one = trash(&temp.path("Box")).unwrap();
    for path in ["In", ""] {
        fs::set_permissions(one.item.join(path), fs::Permissions::from_mode(0o500)).unwrap();
    }
    delete_for_good(&one).unwrap();
    assert!(!one.item.exists());
}

#[test]
fn the_trash_itself_and_what_is_around_it_stay() {
    let temp = Temp::here();
    let one = trash(&temp.file("a.txt", "a")).unwrap();
    assert!(matches!(trash(&one.item), Err(Fault::NoTrash)));
    assert!(matches!(trash(&home()), Err(Fault::IntoItself)));
    assert!(matches!(
        trash(&home().join(".local")),
        Err(Fault::IntoItself)
    ));
    assert!(one.item.exists());
}

#[test]
fn a_stick_cannot_send_files_elsewhere() {
    let temp = Temp::other_disk();
    let one = trash(&temp.file("a.txt", "a")).unwrap();
    let bin = one.item.parent().unwrap().parent().unwrap();
    if bin.starts_with(home()) {
        return;
    }
    let note = bin.join("info").join(format!(
        "{}.trashinfo",
        one.item.file_name().unwrap().to_str().unwrap()
    ));
    for path in ["../../../etc/cron.d/x", "/etc/cron.d/x", "a/../../../x"] {
        fs::write(&note, format!("[Trash Info]\nPath={path}\n")).unwrap();
        let listed = trashed();
        let found = listed.iter().find(|other| other.item == one.item).unwrap();
        assert_eq!(found.from, None, "{path}");
        assert!(restore(found).is_err());
    }
    delete_for_good(&one).unwrap();
}

#[test]
fn undo_leaves_alone_what_became_something_else() {
    let here = Temp::here();
    let to = Temp::here();
    let one = here.file("one.txt", "1");
    let two = here.file("two.txt", "2");
    let copied = whole(copy(&[&one], &to.0));
    let moved = whole(move_to(&[&two], &to.0));
    // Saved the way most programs do: a new file takes the name.
    for name in ["one.txt", "two.txt"] {
        fs::write(to.path("new"), "mine").unwrap();
        fs::rename(to.path("new"), to.path(name)).unwrap();
    }
    for report in [copied, moved] {
        assert!(matches!(one_problem(&undo(&report)), Fault::Changed));
    }
    assert_eq!(
        to.look().into_values().collect::<Vec<_>>(),
        ["file mine", "file mine"]
    );
}

#[test]
fn undo_gives_back_a_copy_that_was_written_to() {
    let here = Temp::here();
    let to = Temp::here();
    let report = whole(copy(&[&here.file("one.txt", "1")], &to.0));
    fs::write(to.path("one.txt"), "an hour of work").unwrap();
    let undone = whole(undo(&report));
    assert!(to.look().is_empty());
    whole(undo(&undone));
    assert_eq!(to.look()["one.txt"], "file an hour of work");
}

#[test]
fn undo_back_to_a_name_that_is_taken() {
    let here = Temp::here();
    let to = Temp::here();
    let report = whole(move_to(&[&here.file("one.txt", "1")], &to.0));
    here.file("one.txt", "new");
    whole(undo(&report));
    let now = here.look();
    assert_eq!(
        (&*now["one.txt"], &*now["one (2).txt"]),
        ("file new", "file 1")
    );
}

/// Always the same numbers, so that a failure can be looked at.
struct Dice(u64);
impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % sides as u64) as usize
    }
}

struct Any(Dice);
impl Talk for Any {
    fn clash(&mut self, _: &Clash) -> OnClash {
        use OnClash::*;
        [
            KeepBoth, Replace, Merge, Skip, KeepBoth, Replace, Merge, Stop,
        ][self.0.roll(8)]
    }
    fn problem(&mut self, _: &Problem) -> OnProblem {
        OnProblem::Skip
    }
}

#[test]
fn a_hundred_random_things_and_all_undone() {
    let rounds = std::env::var("FILES_TEST_ROUNDS").map_or(40, |n| n.parse().unwrap());
    for round in 1..=rounds {
        let mut dice = Dice(u64::wrapping_mul(round, 0x9e37_79b9_7f4a_7c15));
        let disks = [Temp::here(), Temp::other_disk()];
        // Few names, so that they clash.
        let names = ["a", "b", "c.txt"];
        let mut count = 0;
        for disk in &disks {
            for _ in 0..12 {
                let depth = dice.roll(3);
                let mut path: String = (0..depth).map(|_| ["a/", "b/"][dice.roll(2)]).collect();
                path.push_str(["c.txt", "d.txt", "e"][dice.roll(3)]);
                if !disk.path(&path).exists() {
                    count += 1;
                    disk.file(&path, format!("{round}-{count}"));
                }
            }
        }
        let look_all = || {
            let mut trees = [disks[0].look(), disks[1].look()];
            trees
                .iter_mut()
                .for_each(|tree| tree.retain(|name, _| !name.starts_with(".Trash")));
            trees
        };
        let ours = |one: &Trashed| {
            let from = one.from.as_ref();
            from.is_some_and(|from| disks.iter().any(|disk| from.starts_with(&disk.0)))
        };
        let before = look_all();
        let contents: Vec<String> = before
            .iter()
            .flat_map(|tree| tree.values().filter(|what| *what != "folder").cloned())
            .collect();
        let mut history = History::default();
        let mut log = Vec::new();
        for _ in 0..25 {
            let now = look_all();
            let any = |dice: &mut Dice, folders: bool| {
                let disk = dice.roll(2);
                let all: Vec<_> = now[disk]
                    .iter()
                    .filter(|(_, what)| !folders || *what == "folder")
                    .map(|(name, _)| disks[disk].path(name))
                    .chain(folders.then(|| disks[disk].0.clone()))
                    .collect();
                (!all.is_empty()).then(|| all[dice.roll(all.len())].clone())
            };
            let from: Vec<_> = (0..1 + dice.roll(3))
                .filter_map(|_| any(&mut dice, false))
                .collect();
            let Some(first) = from.first().cloned() else {
                continue;
            };
            let into = any(&mut dice, true).unwrap();
            let name = names[dice.roll(3)];
            let mut talk = Any(Dice(dice.roll(1 << 30) as u64 + 1));
            let control = if dice.roll(4) == 0 {
                Control::stops_after(dice.roll(40) as u64)
            } else {
                Control::new()
            };
            // Copies of copies of copies would fill the disk.
            let many = now[0].len() + now[1].len() > 150;
            let action = if many { 2 + dice.roll(4) } else { dice.roll(6) };
            log.push(format!("{action} {from:?} {into:?} {name}"));
            match action {
                0 | 1 => {
                    let report = porcelain_files_engine::copy(&from, &into, &control, &mut talk);
                    history.add(report.done);
                }
                2 | 3 => {
                    let report = porcelain_files_engine::move_to(&from, &into, &control, &mut talk);
                    history.add(report.done);
                }
                4 => {
                    if let Ok(done) = rename(&first, name.as_ref()) {
                        history.add(done);
                    }
                }
                _ if dice.roll(2) == 0 => {
                    if let Ok((_, done)) = new_folder(&into, name.as_ref()) {
                        history.add(done);
                    }
                }
                _ => {
                    let mut done = porcelain_files_engine::Done::default();
                    let one = trash(&first).unwrap();
                    done.steps.push(porcelain_files_engine::Step::Trashed(one));
                    history.add(done);
                }
            }
            // All there ever was is somewhere.
            let mut all: std::collections::HashSet<String> = look_all()
                .into_iter()
                .flat_map(|tree| tree.into_values())
                .collect();
            for one in trashed().into_iter().filter(ours) {
                if one.item.is_dir() {
                    all.extend(look(&one.item).into_values());
                } else if let Ok(text) = fs::read_to_string(&one.item) {
                    all.insert(format!("file {text}"));
                }
            }
            for content in &contents {
                assert!(
                    all.contains(content),
                    "{content} is lost in round {round}: {log:#?}"
                );
            }
            for disk in &disks {
                assert!(!has_pieces(&disk.0), "round {round}: {log:#?}");
            }
        }
        let after = look_all();
        let quiet = &mut Quiet;
        while history.can_undo() {
            let report = history.undo(&Control::new(), quiet).unwrap();
            assert!(report.is_whole(), "round {round}: {report:?} {log:#?}");
        }
        assert_eq!(look_all(), before, "undone in round {round}: {log:#?}");
        while history.can_redo() {
            let report = history.redo(&Control::new(), quiet).unwrap();
            assert!(report.is_whole(), "round {round}: {report:?} {log:#?}");
        }
        assert_eq!(look_all(), after, "done again in round {round}: {log:#?}");
        for one in trashed().iter().filter(|one| ours(one)) {
            delete_for_good(one).unwrap();
        }
    }
}
