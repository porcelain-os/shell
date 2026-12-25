//! Following an open folder.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use common::*;
use porcelain_files_engine::{Control, Entry, Fault, Follow, Kind, News, follow, list};

const LONG: Duration = Duration::from_secs(20);

/// What a window that follows the folder shows.
struct Shown {
    files: BTreeMap<String, Entry>,
    ended: Option<Fault>,
    news: Receiver<News>,
    follow: Option<Follow>,
}

type Fact = (Kind, u64, i64);

fn facts(files: &BTreeMap<String, Entry>) -> BTreeMap<String, Fact> {
    // What happens in a folder in it isn't followed, so its time may be an older one.
    let fact = |e: &Entry| match e.kind.is_folder() {
        true => (e.kind, 0, 0),
        false => (e.kind, e.size, e.modified),
    };
    files
        .iter()
        .map(|(name, e)| (name.clone(), fact(e)))
        .collect()
}

fn really(folder: &Path) -> BTreeMap<String, Fact> {
    let mut all = Vec::new();
    list(folder, &Control::new(), |some| all.extend(some)).unwrap();
    facts(&named(all).collect())
}

fn named(files: Vec<Entry>) -> impl Iterator<Item = (String, Entry)> {
    let name = |e: &Entry| e.name.to_string_lossy().into_owned();
    files.into_iter().map(move |e| (name(&e), e))
}

impl Shown {
    fn new(folder: &Path) -> Self {
        let (send, news) = channel();
        let follow = follow(folder, move |news| drop(send.send(news)));
        let mut shown = Self {
            files: BTreeMap::new(),
            ended: None,
            news,
            follow: Some(follow),
        };
        while !matches!(shown.next(LONG), Some(News::Read { follows: true })) {
            assert!(shown.ended.is_none(), "{:?}", shown.ended);
        }
        shown
    }

    fn next(&mut self, most: Duration) -> Option<News> {
        let news = self.news.recv_timeout(most).ok()?;
        match &news {
            News::More(more) => self.files.extend(named(more.clone())),
            News::Read { .. } => {}
            News::Changed { now, gone } => {
                assert!(!now.is_empty() || !gone.is_empty(), "news about nothing");
                for name in gone {
                    self.files.remove(&*name.to_string_lossy());
                }
                self.files.extend(named(now.clone()));
            }
            News::All(all) => self.files = named(all.clone()).collect(),
            News::Ended(Fault::Gone) => self.ended = Some(Fault::Gone),
            News::Ended(fault) => panic!("{fault:?}"),
        }
        Some(news)
    }

    /// Waits until it shows what is really there.
    #[track_caller]
    fn is_right(&mut self, folder: &Path) {
        let start = Instant::now();
        while facts(&self.files) != really(folder) {
            assert!(self.ended.is_none(), "{:?}", self.ended);
            if start.elapsed() > LONG {
                assert_eq!(facts(&self.files), really(folder));
            }
            self.next(Duration::from_millis(50));
        }
    }

    #[track_caller]
    fn ends(&mut self) {
        while self.ended.is_none() {
            assert!(self.next(LONG).is_some(), "it doesn't notice");
        }
    }
}

#[test]
fn every_change_shows() {
    let temp = Temp::other_disk();
    temp.file("old.txt", "old");
    temp.folder("Box");
    let mut shown = Shown::new(&temp.0);
    assert_eq!(facts(&shown.files), really(&temp.0));

    let there = |shown: &mut Shown, name: &str, size: Option<u64>| {
        shown.is_right(&temp.0);
        assert_eq!(shown.files.get(name).map(|e| e.size), size, "{name}");
    };
    temp.file("new.txt", "12345");
    there(&mut shown, "new.txt", Some(5));
    temp.file("new.txt", "1234567");
    there(&mut shown, "new.txt", Some(7));
    fs::rename(temp.path("new.txt"), temp.path("newer.txt")).unwrap();
    there(&mut shown, "new.txt", None);
    there(&mut shown, "newer.txt", Some(7));
    // To and from a folder in it.
    fs::rename(temp.path("newer.txt"), temp.path("Box/newer.txt")).unwrap();
    there(&mut shown, "newer.txt", None);
    fs::rename(temp.path("Box/newer.txt"), temp.path("back.txt")).unwrap();
    there(&mut shown, "back.txt", Some(7));
    // As editors save: over the old one.
    temp.file("save.tmp", "123456789");
    fs::rename(temp.path("save.tmp"), temp.path("back.txt")).unwrap();
    there(&mut shown, "back.txt", Some(9));
    there(&mut shown, "save.tmp", None);
    fs::remove_file(temp.path("back.txt")).unwrap();
    there(&mut shown, "back.txt", None);
    fs::create_dir(temp.path("Folder")).unwrap();
    there(&mut shown, "Folder", Some(0));
    fs::remove_dir(temp.path("Folder")).unwrap();
    there(&mut shown, "Folder", None);
}

/// Sticks call the same file `a.txt` and `A.TXT`, and it may be written to under either name.
#[test]
fn another_case_is_no_second_file() {
    let temp = Temp::other_disk();
    temp.file("Photo.txt", "1");
    let mut shown = Shown::new(&temp.0);
    fs::write(temp.path("PHOTO.TXT"), "12").unwrap();
    shown.is_right(&temp.0);
    porcelain_files_engine::rename(&temp.path("PHOTO.TXT"), "photo.txt".as_ref()).unwrap();
    shown.is_right(&temp.0);
    fs::remove_file(temp.path("pHoTo.txt")).ok();
    shown.is_right(&temp.0);
}

#[test]
fn copies_show_when_they_are_whole() {
    let (here, there) = (Temp::here(), Temp::other_disk());
    let from = here.file("big.bin", vec![1; 20 << 20]);
    let mut shown = Shown::new(&there.0);
    let copied = whole(copy(&[&from], &there.0));
    shown.is_right(&there.0);
    assert_eq!(shown.files["big.bin"].size, 20 << 20);
    whole(undo(&copied));
    shown.is_right(&there.0);
    drop(shown.follow.take());
    while let Ok(news) = shown.news.recv_timeout(LONG) {
        assert!(!format!("{news:?}").contains(".porcelain-part-"));
    }
}

/// Changes it at random while it is followed, also during the first reading.
#[test]
fn after_a_lot_it_shows_what_is_there() {
    let temp = Temp::other_disk();
    for n in 0..1500 {
        fs::write(temp.path(&format!("start {n}")), "x").unwrap();
    }
    for seed in 1..=3u64 {
        std::thread::scope(|scope| {
            let folder = &temp;
            let work = scope.spawn(move || {
                let mut random = seed;
                let mut pick = |of: u64| {
                    random ^= random << 13;
                    random ^= random >> 7;
                    random ^= random << 17;
                    random % of
                };
                let until = Instant::now() + Duration::from_millis(700);
                while Instant::now() < until {
                    let (a, b) = (pick(40), pick(40));
                    let (a, b) = (folder.path(&format!("f{a}")), folder.path(&format!("f{b}")));
                    // Many of these can't be done, which is fine.
                    let _ = match pick(6) {
                        0 | 1 => fs::write(a, vec![b'x'; pick(3000) as usize]),
                        2 => fs::rename(a, b),
                        3 => fs::remove_file(a),
                        4 => fs::create_dir(a),
                        _ => fs::remove_dir(a),
                    };
                    if pick(200) == 0 {
                        std::thread::sleep(Duration::from_millis(pick(150)));
                    }
                }
            });
            let mut shown = Shown::new(&temp.0);
            while !work.is_finished() {
                shown.next(Duration::from_millis(20));
            }
            work.join().unwrap();
            shown.is_right(&temp.0);
        });
    }
}

/// More at once than the system remembers.
#[test]
fn too_much_at_once() {
    let temp = Temp::here();
    let (send, news) = channel();
    let (go, wait) = channel::<()>();
    let mut blocks = false;
    let _follow = follow(&temp.0, move |now| {
        let _ = send.send(now);
        if std::mem::replace(&mut blocks, true) {
            // It hears nothing until all of that has happened.
            let _ = wait.recv();
        }
    });
    assert!(matches!(news.recv_timeout(LONG), Ok(News::More(_))));
    let most = fs::read_to_string("/proc/sys/fs/inotify/max_queued_events").unwrap();
    let most: usize = most.trim().parse().unwrap();
    for n in 0..most {
        // Two bits of news each.
        fs::File::create(temp.path(&n.to_string())).unwrap();
    }
    drop(go);
    let all = loop {
        match news.recv_timeout(LONG).unwrap() {
            News::All(all) => break all,
            News::Read { follows: true } => {}
            // As it goes in with the first ones before the system runs out.
            News::Changed { .. } => {}
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(all.len(), most);
}

#[test]
fn a_folder_that_goes_away() {
    let temp = Temp::other_disk();
    type Way = fn(&Temp);
    let ways: [(&str, Way); 5] = [
        ("deleted", |temp| {
            fs::remove_dir_all(temp.path("A")).unwrap();
        }),
        ("deleted while a terminal is in it", |temp| {
            let _in_it = fs::File::open(temp.path("A/B/C")).unwrap();
            fs::remove_dir_all(temp.path("A")).unwrap();
            std::thread::sleep(Duration::from_millis(300));
        }),
        ("renamed", |temp| {
            fs::rename(temp.path("A/B/C"), temp.path("A/B/D")).unwrap();
        }),
        ("renamed further up", |temp| {
            fs::rename(temp.path("A"), temp.path("Z")).unwrap();
        }),
        ("to the trash", |temp| {
            let trashed = porcelain_files_engine::trash(&temp.path("A/B/C")).unwrap();
            porcelain_files_engine::delete_for_good(&trashed).unwrap();
        }),
    ];
    for (what, way) in ways {
        temp.file("A/B/C/file.txt", "x");
        let mut shown = Shown::new(&temp.path("A/B/C"));
        println!("{what}");
        way(&temp);
        shown.ends();
        let _ = fs::remove_dir_all(temp.path("A"));
        let _ = fs::remove_dir_all(temp.path("Z"));
    }
    // It never was.
    let (send, news) = channel();
    let _follow = follow(&temp.path("no"), move |news| drop(send.send(news)));
    let first = news.recv_timeout(LONG);
    assert!(matches!(first, Ok(News::Ended(Fault::Gone))), "{first:?}");
}

#[test]
fn it_stops_when_dropped() {
    let temp = Temp::here();
    let mut shown = Shown::new(&temp.0);
    drop(shown.follow.take());
    // Its thread is gone, and with it the other end.
    let end = shown.news.recv_timeout(LONG);
    assert!(
        matches!(end, Err(RecvTimeoutError::Disconnected)),
        "{end:?}"
    );
}
