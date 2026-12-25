//! How long the engine takes. `measure <folder>` makes what it needs in there and removes it.
//! `measure check <folder>` fails if it takes much longer than it should.
//! `measure list <folder>` only lists what is there, once, for a disk that was just mounted, and
//! `measure move <from> <folder>` moves something, for two disks.
//!
//! Run it with `--release`, and on the disk it is about.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use porcelain_files_engine::{
    By, Control, News, Order, Quiet, copy, follow, list, move_to, sort, trash, undo,
};

/// The middle one of several.
fn time(times: usize, mut run: impl FnMut()) -> f64 {
    let mut all: Vec<f64> = (0..times)
        .map(|_| {
            let start = Instant::now();
            run();
            start.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    all.sort_by(f64::total_cmp);
    all[all.len() / 2]
}

fn memory() -> f64 {
    let status = fs::read_to_string("/proc/self/status").unwrap();
    let line = status
        .lines()
        .find(|line| line.starts_with("VmHWM"))
        .unwrap();
    line.split_whitespace()
        .nth(1)
        .unwrap()
        .parse::<f64>()
        .unwrap()
        / 1024.0
}

/// How often the thread that follows a folder woke up so far.
fn wakes() -> u64 {
    let tasks = fs::read_dir("/proc/self/task").unwrap();
    let all = tasks.filter_map(|task| fs::read_to_string(task.ok()?.path().join("status")).ok());
    let ours = all
        .into_iter()
        .find(|status| status.contains("files-follow"));
    let ours = ours.expect("it is running");
    let line = ours.lines().find(|line| line.starts_with("voluntary"));
    line.unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap()
}

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let start = Instant::now();
    let took = || start.elapsed().as_secs_f64() * 1000.0;
    match args[..] {
        ["list", folder] => {
            let (mut count, mut first) = (0, 0.0);
            let got = |batch: Vec<_>| {
                if count == 0 {
                    first = took();
                }
                count += batch.len();
            };
            list(Path::new(folder), &Control::new(), got).unwrap();
            println!(
                "{count} files: first names after {first:.1} ms, all after {:.0} ms",
                took()
            );
        }
        ["move", from, to] => {
            let from = [PathBuf::from(from)];
            let report = move_to(&from, Path::new(to), &Control::new(), &mut Quiet);
            assert!(
                report.is_whole(),
                "{:?} {:?}",
                report.ended,
                report.problems
            );
            println!("moved in {:.2} s", took() / 1000.0);
        }
        ["check", folder] => all(folder, true),
        [folder] => all(folder, false),
        _ => panic!("measure [check|list|move <from>] <folder>"),
    }
}

fn all(folder: &str, check: bool) {
    let count = 100_000;
    // What it may take at most, on a slow computer too. Only looked at if asked.
    let most = |what: &str, took: f64, most: f64| {
        assert!(
            !check || took <= most,
            "{what}: {took:.1}, may be {most} at most"
        );
    };
    let base = Path::new(folder).join(format!("measure-{}", std::process::id()));
    let many = base.join("many");
    fs::create_dir_all(&many).unwrap();
    for n in 0..count {
        let name = match n % 4 {
            0 => format!("IMG_{n}.jpg"),
            1 => format!("Report {} (final).pdf", n * 7919 % count),
            2 => format!("příloha č. {n}.docx"),
            _ => format!("track {n:06}.mp3"),
        };
        fs::write(many.join(name), []).unwrap();
    }
    println!("{count} files, {:.0} MB of memory so far", memory());

    let control = Control::new();
    let mut entries = Vec::new();
    let mut first = 0.0;
    let all = time(9, || {
        entries = Vec::new();
        let start = Instant::now();
        list(&many, &control, |batch| {
            if entries.is_empty() {
                first = start.elapsed().as_secs_f64() * 1000.0;
            }
            entries.extend(batch);
        })
        .unwrap();
    });
    println!("list: first names after {first:.1} ms, all after {all:.0} ms");
    most("ms to the first names", first, 10.0);
    most("ms to list", all, 150.0);
    for by in [By::Name, By::Size, By::Modified, By::Kind] {
        let order = Order {
            by,
            down: false,
            folders_first: true,
        };
        let took = time(9, || drop(sort(&entries, order)));
        println!("sort by {by:?}: {took:.0} ms");
        most("ms to sort", took, 250.0);
    }
    println!("{:.0} MB of memory at most", memory());
    most("MB of memory", memory(), 60.0);

    let small = base.join("small");
    fs::create_dir(&small).unwrap();
    for n in 0..100 {
        fs::write(small.join(n.to_string()), "x").unwrap();
    }
    let little = time(50, || list(&small, &control, |_| {}).unwrap());
    println!("a folder of 100: {little:.2} ms");
    most("ms for a small folder", little, 1.0);

    // The big one open, and one file in it changes now and then.
    let (send, news) = channel();
    let open = follow(&many, move |now| drop(send.send((Instant::now(), now))));
    while !matches!(news.recv().unwrap().1, News::Read { follows: true }) {}
    let late = {
        let mut all: Vec<_> = (0..9)
            .map(|n| {
                std::thread::sleep(Duration::from_millis(150));
                let start = Instant::now();
                fs::create_dir(many.join(format!("new {n}"))).unwrap();
                (news.recv().unwrap().0 - start).as_secs_f64() * 1000.0
            })
            .collect();
        all.sort_by(f64::total_cmp);
        all[all.len() / 2]
    };
    println!("a change shows after {late:.2} ms");
    most("ms until a change shows", late, 5.0);
    std::thread::sleep(Duration::from_millis(200));
    let before = wakes();
    std::thread::sleep(Duration::from_secs(2));
    let wakes = wakes() - before;
    println!("woke up {wakes} times in 2 s in which nothing changed");
    most("times it woke up for nothing", wakes as f64, 0.0);
    drop(open);
    for n in 0..9 {
        fs::remove_dir(many.join(format!("new {n}"))).unwrap();
    }

    let quiet = &mut Quiet;
    let from = [many.clone()];
    let to: PathBuf = base.join("to");
    fs::create_dir(&to).unwrap();
    let start = Instant::now();
    let report = copy(&from, &to, &control, quiet);
    println!("copy all of them: {:.2} s", start.elapsed().as_secs_f64());
    assert!(report.is_whole(), "{:?}", report.ended);
    let cp = Instant::now();
    let to_cp = base.join("cp");
    assert!(
        std::process::Command::new("cp")
            .arg("-a")
            .args([&many, &to_cp])
            .status()
            .unwrap()
            .success()
    );
    println!("  the same with cp -a: {:.2} s", cp.elapsed().as_secs_f64());

    let big = base.join("big.bin");
    fs::write(&big, vec![7u8; 512 << 20]).unwrap();
    rustix::fs::syncfs(fs::File::open(&base).unwrap()).unwrap();
    let start = Instant::now();
    assert!(copy(std::slice::from_ref(&big), &to, &control, quiet).is_whole());
    println!(
        "copy 512 MB on the same disk: {:.0} ms",
        start.elapsed().as_secs_f64() * 1000.0
    );

    let start = Instant::now();
    let one = base.join("box");
    fs::create_dir(&one).unwrap();
    let moved = move_to(&[to.join("many")], &one, &control, quiet);
    assert!(moved.is_whole());
    println!(
        "move the folder: {:.1} ms",
        start.elapsed().as_secs_f64() * 1000.0
    );
    let start = Instant::now();
    assert!(undo(&moved.done, &control, quiet).is_whole());
    println!(
        "undo that: {:.1} ms",
        start.elapsed().as_secs_f64() * 1000.0
    );

    let start = Instant::now();
    let trashed: Vec<_> = (0..1000)
        .map(|n| trash(&many.join(format!("IMG_{}.jpg", n * 4))).unwrap())
        .collect();
    println!(
        "1,000 files into the trash: {:.0} ms",
        start.elapsed().as_secs_f64() * 1000.0
    );
    for one in &trashed {
        porcelain_files_engine::delete_for_good(one).unwrap();
    }
    fs::remove_dir_all(&base).unwrap();
}
