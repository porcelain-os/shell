//! Listing folders.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use common::*;
use porcelain_files_engine::{Control, Entry, Fault, Kind, list};

fn all(folder: &Path) -> BTreeMap<String, Entry> {
    let mut all = BTreeMap::new();
    list(folder, &Control::new(), |batch| {
        all.extend(
            batch
                .into_iter()
                .map(|e| (e.name.to_string_lossy().into_owned(), e)),
        );
    })
    .unwrap();
    all
}

#[test]
fn what_each_thing_is() {
    let temp = Temp::here();
    temp.file("a.txt", "12345");
    temp.file(".hidden", "");
    temp.folder("Box");
    temp.file(".porcelain-part-1-2-3-4", "half");
    for (to, link) in [
        ("Box", "to box"),
        ("a.txt", "to a"),
        ("nowhere", "to nothing"),
    ] {
        symlink(to, temp.path(link)).unwrap();
    }
    let all = all(&temp.0);
    let kinds: Vec<_> = all
        .iter()
        .map(|(name, e)| (name.as_str(), e.kind, e.hidden))
        .collect();
    assert_eq!(
        kinds,
        [
            (".hidden", Kind::File, true),
            ("Box", Kind::Folder, false),
            ("a.txt", Kind::File, false),
            ("to a", Kind::FileLink, false),
            ("to box", Kind::FolderLink, false),
            ("to nothing", Kind::BrokenLink, false),
        ]
    );
    assert_eq!(all["a.txt"].size, 5);
    assert!(all["a.txt"].modified > 1_700_000_000);
}

#[test]
fn a_big_folder_is_all_there() {
    let temp = Temp::here();
    for n in 0..5000 {
        fs::write(temp.path(&format!("{n}.txt")), n.to_string()).unwrap();
    }
    let all = all(&temp.0);
    assert_eq!(all.len(), 5000);
    assert!((0..5000).all(|n| all[&format!("{n}.txt")].size == n.to_string().len() as u64));
    let mut batches = 0;
    let stopped = list(&temp.0, &Control::stops_after(3), |_| batches += 1);
    assert!(matches!(stopped, Err(Fault::Stopped)) && batches <= 3);
}

#[test]
fn a_folder_that_is_not_there() {
    let temp = Temp::here();
    let missing = list(&temp.path("no"), &Control::new(), |_| {});
    assert!(matches!(missing, Err(Fault::Gone)));
}
