//! What is known about files, their checksums, and who may do what with them.

mod common;

use std::fs;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};
use std::path::Path;

use common::Temp;
use porcelain_files_engine::{
    Control, Fault, Kind, about, count, set_read_only, set_rights, set_rights_inside, sums,
};

fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().mode() & 0o7777
}

fn chmod(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn a_file_a_folder_and_links() {
    let temp = Temp::here();
    let file = temp.0.join("a.txt");
    fs::write(&file, vec![1; 5000]).unwrap();
    let known = about(&file).unwrap();
    assert_eq!((known.kind, known.size), (Kind::File, 5000));
    assert!(known.on_disk.is_multiple_of(512));
    assert!(known.leads_to.is_none());
    assert_eq!(about(&temp.0).unwrap().kind, Kind::Folder);
    let link = temp.0.join("link");
    symlink("a.txt", &link).unwrap();
    let known = about(&link).unwrap();
    assert_eq!(known.kind, Kind::FileLink);
    assert_eq!(known.leads_to.as_deref(), Some(Path::new("a.txt")));
    fs::remove_file(&file).unwrap();
    assert_eq!(about(&link).unwrap().kind, Kind::BrokenLink);
    assert!(matches!(about(&file), Err(Fault::Gone)));
}

#[test]
fn how_much_is_inside() {
    let temp = Temp::here();
    let top = temp.0.join("top");
    fs::create_dir_all(top.join("in/deeper")).unwrap();
    fs::write(top.join("a"), vec![1; 10_000]).unwrap();
    fs::write(top.join("in/b"), vec![1; 2000]).unwrap();
    // The same file under a second name takes no more room.
    fs::hard_link(top.join("a"), top.join("in/a2")).unwrap();
    // What a link leads to isn't in here.
    symlink("/usr", top.join("usr")).unwrap();
    let alone = temp.0.join("alone");
    fs::write(&alone, vec![1; 300]).unwrap();
    let control = Control::default();
    let all = count(std::slice::from_ref(&top), &control, |_| {}).unwrap();
    assert_eq!((all.files, all.folders, all.closed), (4, 2, 0));
    assert_eq!(all.size, 22_004);
    let both = count(&[top.clone(), alone.clone()], &control, |_| {}).unwrap();
    assert_eq!((both.files, both.folders), (4, 2));
    assert_eq!(both.size, 22_304);
    let two = about(&top.join("a")).unwrap().on_disk + about(&top.join("in/b")).unwrap().on_disk;
    assert!(all.on_disk >= two && all.on_disk < two + 40_000);
    control.stop();
    assert!(matches!(
        count(&[top], &control, |_| {}),
        Err(Fault::Stopped)
    ));
}

#[test]
fn checksums() {
    let temp = Temp::here();
    let file = temp.0.join("abc");
    fs::write(&file, "abc").unwrap();
    let control = Control::default();
    let all = sums(&file, &control, |_| {}).unwrap();
    assert_eq!(
        all.sha256,
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(all.sha1, "a9993e364706816aba3e25717850c26c9cd0d89d");
    assert_eq!(all.md5, "900150983cd24fb0d6963f7d28e17f72");
    // More than is read at once, and not a round number.
    fs::write(&file, vec![7; 5_000_001]).unwrap();
    let mut told = 0;
    let large = sums(&file, &control, |done| told = done).unwrap();
    assert_eq!(told, 5_000_001);
    let their = std::process::Command::new("sha256sum").arg(&file).output();
    let their = String::from_utf8(their.unwrap().stdout).unwrap();
    assert_eq!(their.split(' ').next(), Some(&*large.sha256));
    fs::write(&file, "").unwrap();
    let empty = sums(&file, &control, |_| {}).unwrap();
    assert_eq!(empty.md5, "d41d8cd98f00b204e9800998ecf8427e");
    assert!(sums(&temp.0, &control, |_| {}).is_err());
    control.stop();
    fs::write(&file, "abc").unwrap();
    assert!(matches!(sums(&file, &control, |_| {}), Err(Fault::Stopped)));
}

#[test]
fn rights() {
    let temp = Temp::here();
    let file = temp.0.join("a");
    fs::write(&file, "a").unwrap();
    chmod(&file, 0o664);
    let seen = about(&file).unwrap();
    set_read_only(&file, &seen, true, 0).unwrap();
    assert_eq!(mode(&file), 0o444);
    // As it was before.
    let seen = about(&file).unwrap();
    set_read_only(&file, &seen, false, 0o220).unwrap();
    assert_eq!(mode(&file), 0o664);
    // Nobody knows how it was: only its owner can write.
    chmod(&file, 0o444);
    let seen = about(&file).unwrap();
    set_read_only(&file, &seen, false, 0).unwrap();
    assert_eq!(mode(&file), 0o644);
    set_rights(&file, &seen, 0o4750).unwrap();
    assert_eq!(mode(&file), 0o4750);

    // Something else is there now.
    fs::rename(&file, temp.0.join("b")).unwrap();
    fs::write(&file, "new").unwrap();
    chmod(&file, 0o600);
    assert!(matches!(
        set_rights(&file, &seen, 0o777),
        Err(Fault::Changed)
    ));
    assert_eq!(mode(&file), 0o600);
    // A link in its place doesn't lead anywhere else.
    fs::remove_file(&file).unwrap();
    symlink("b", &file).unwrap();
    assert!(set_rights(&file, &seen, 0o777).is_err());
    let link = about(&file).unwrap();
    assert!(matches!(
        set_rights(&file, &link, 0o777),
        Err(Fault::NotAFile)
    ));
    assert_eq!(mode(&temp.0.join("b")), 0o4750);
}

#[test]
fn rights_of_all_inside() {
    let temp = Temp::here();
    let top = temp.0.join("top");
    let outside = temp.0.join("outside");
    fs::create_dir_all(top.join("in/deeper")).unwrap();
    for (name, rights) in [("a", 0o600), ("in/program", 0o700), ("in/deeper/b", 0o000)] {
        fs::write(top.join(name), "x").unwrap();
        chmod(&top.join(name), rights);
    }
    fs::write(&outside, "x").unwrap();
    chmod(&outside, 0o600);
    symlink(&outside, top.join("link")).unwrap();
    // Nobody can look into this one now.
    chmod(&top.join("in/deeper"), 0o000);
    chmod(&top, 0o755);
    let control = Control::default();
    let all = |rights: u32| {
        chmod(&top, 0o755);
        let seen = about(&top).unwrap();
        assert_eq!(set_rights_inside(&top, &seen, rights, &control).unwrap(), 0);
        // The folder itself isn't inside.
        assert_eq!(mode(&top), 0o755);
        let modes = ["in", "in/deeper", "a", "in/program", "in/deeper/b"];
        modes.map(|name| {
            // On the way back out, so that each can be looked at.
            mode_through(&top, name)
        })
    };
    assert_eq!(all(0o755), [0o755, 0o755, 0o644, 0o755, 0o644]);
    // Without the right to look into folders, all inside still gets it.
    assert_eq!(all(0o640), [0o640, 0o640, 0o640, 0o640, 0o640]);
    // Nothing can be executed anymore, so nothing gets that back.
    assert_eq!(all(0o755), [0o755, 0o755, 0o644, 0o644, 0o644]);
    assert_eq!(mode(&outside), 0o600);
    let seen = about(&top).unwrap();
    control.stop();
    let stopped = set_rights_inside(&top, &seen, 0o700, &control);
    assert!(matches!(stopped, Err(Fault::Stopped)));
    assert_eq!(mode(&top.join("in")), 0o755);
}

/// The rights of something in folders that nobody may look into, which stay as they were.
fn mode_through(top: &Path, name: &str) -> u32 {
    let mut path = top.to_path_buf();
    let mut closed = Vec::new();
    for part in Path::new(name).components() {
        let now = mode(&path);
        if now & 0o700 != 0o700 {
            closed.push((path.clone(), now));
            chmod(&path, now | 0o700);
        }
        path.push(part);
    }
    let found = mode(&path);
    for (path, before) in closed.into_iter().rev() {
        chmod(&path, before);
    }
    found
}

/// On every kind of disk, sticks too.
#[test]
fn read_only_on_other_disks() {
    let temp = Temp::other_disk();
    let file = temp.0.join("a.txt");
    fs::write(&file, "a").unwrap();
    let before = about(&file).unwrap();
    let wrote = before.mode & 0o222;
    set_read_only(&file, &before, true, 0).unwrap();
    let now = about(&file).unwrap();
    assert_eq!(now.mode & 0o222, 0);
    set_read_only(&file, &now, false, wrote).unwrap();
    assert_eq!(about(&file).unwrap().mode, before.mode);
    // From before the window was opened.
    set_read_only(&file, &before, true, 0).unwrap();
    let now = about(&file).unwrap();
    set_read_only(&file, &now, false, 0).unwrap();
    assert_ne!(about(&file).unwrap().mode & 0o200, 0);
    fs::write(&file, "b").unwrap();
}
