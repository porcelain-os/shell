//! How long the engine takes. `measure <folder>` makes what it needs in there and removes it.
//!
//! Run it with `--release`, and on the disk it is about.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use porcelain_files_engine::{By, Control, Order, Quiet, copy, list, move_to, sort, trash, undo};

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

fn main() {
    let folder = std::env::args().nth(1).expect("measure <folder> [files]");
    let count: usize = std::env::args()
        .nth(2)
        .map_or(100_000, |n| n.parse().unwrap());
    let base = Path::new(&folder).join(format!("measure-{}", std::process::id()));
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
    for by in [By::Name, By::Size, By::Modified, By::Kind] {
        let order = Order { by, down: false };
        println!(
            "sort by {by:?}: {:.0} ms",
            time(9, || drop(sort(&entries, order)))
        );
    }
    println!("{:.0} MB of memory at most", memory());

    let small = base.join("small");
    fs::create_dir(&small).unwrap();
    for n in 0..100 {
        fs::write(small.join(n.to_string()), "x").unwrap();
    }
    let little = time(50, || list(&small, &control, |_| {}).unwrap());
    println!("a folder of 100: {little:.2} ms");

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
