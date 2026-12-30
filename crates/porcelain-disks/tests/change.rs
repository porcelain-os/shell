//! Formats and partitions made-up disks with the real UDisks2. Only porcelain/test-disks.sh runs
//! this: it sees to it that nothing but loop devices is in reach.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Once};
use std::thread;
use std::time::{Duration, Instant};

use porcelain_disks::{
    BadName, Change, Disk, Disks, Format, Hold, New, STEP, State, Table, Trouble, Watch,
    open_what_comes,
};

const MB: u64 = 1 << 20;

#[track_caller]
fn sh(command: &str) -> String {
    let done = Command::new("bash").args(["-c", command]).output().unwrap();
    let said = String::from_utf8_lossy(&done.stdout).trim().to_owned();
    let trouble = String::from_utf8_lossy(&done.stderr);
    assert!(done.status.success(), "{command}: {said} {trouble}");
    said
}

/// A made-up disk.
struct Made {
    image: PathBuf,
    device: String,
    disks: Disks,
}

impl Made {
    fn new(name: &str, megabytes: u64) -> Self {
        Self::plug(name, megabytes, "")
    }

    fn plug(name: &str, megabytes: u64, options: &str) -> Self {
        let _ = env_logger::builder().is_test(true).try_init();
        // What a login has, so that new ones open by themselves.
        static OPENER: Once = Once::new();
        OPENER.call_once(open_what_comes);
        let dir = std::env::var("DISKS_TEST_IMAGES").expect("porcelain/test-disks.sh runs this");
        let image = Path::new(&dir).join(name);
        if megabytes > 0 {
            let _ = fs::remove_file(&image);
            sh(&format!("truncate -s {megabytes}M {}", image.display()));
        }
        let device = match options.strip_prefix("/dev/") {
            // This one and no other, for a test that changes what is behind it.
            Some(_) => {
                sh(&format!("losetup -P {options} {}", image.display()));
                options.to_owned()
            }
            None => sh(&format!("losetup -fP --show {options} {}", image.display())),
        };
        let disks = Disks::connect().unwrap();
        let made = Self {
            image,
            device,
            disks,
        };
        // UDisks2 can still show what was in the same place before.
        let size = fs::metadata(&made.image).unwrap().len();
        until("it is seen", || {
            made.find().is_some_and(|disk| {
                disk.size == size && matches!(disk.hold, Hold::Free | Hold::ReadOnly)
            })
        });
        thread::sleep(Duration::from_millis(200));
        made
    }

    fn find(&self) -> Option<Disk> {
        let all = self.disks.disks().unwrap();
        all.into_iter().find(|disk| disk.device == self.device)
    }

    #[track_caller]
    fn now(&self) -> Disk {
        self.find().expect("it is there")
    }

    fn does(&self, change: &Change) -> Result<(), Trouble> {
        self.disks.change(&self.now(), change, &Watch::default())
    }

    /// Two partitions with something on them, like a stick that is in use.
    fn with_two(self, first: Format, second: Format) -> Self {
        self.does(&Change::FormatAll(new("FIRST", Format::Btrfs), Table::Gpt))
            .unwrap();
        self.does(&Change::Delete(self.which(0))).unwrap();
        self.settled(|disk| disk.parts.is_empty());
        for (at, name, format) in [(1, "FIRST", first), (401, "SECOND", second)] {
            self.does(&Change::Create {
                offset: at * STEP,
                size: 300 * STEP,
                new: new(name, format),
            })
            .unwrap();
        }
        for part in 0..2 {
            self.fill(part);
        }
        self
    }

    fn which(&self, part: usize) -> porcelain_disks::Which {
        self.now().parts[part].volume.object.clone()
    }

    #[track_caller]
    fn settled(&self, so: impl Fn(&Disk) -> bool) {
        let start = Instant::now();
        while !self.find().is_some_and(|disk| so(&disk)) {
            let now = self.find();
            assert!(start.elapsed() < Duration::from_secs(20), "it is {now:#?}");
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// Where it is open, which takes a moment.
    #[track_caller]
    fn open(&self, part: usize) -> PathBuf {
        let at = |disk: &Disk| match &disk.parts.get(part)?.volume.state {
            State::Open(at) => Some(at.clone()),
            _ => None,
        };
        until("it opens", || at(&self.now()).is_some());
        at(&self.now()).unwrap()
    }

    #[track_caller]
    fn fill(&self, part: usize) {
        let at = self.open(part);
        sh(&format!(
            "head -c 30M /dev/urandom > '{0}/data' && cd '{0}' && sha256sum data > sum && sync -f .",
            at.display()
        ));
    }

    #[track_caller]
    fn is_whole(&self, part: usize) {
        let at = self.open(part);
        sh(&format!(
            "cd '{}' && sha256sum -c --quiet sum",
            at.display()
        ));
    }

    /// Until all of it is closed: some of it may only just be opening.
    #[track_caller]
    fn close_all(&self) {
        self.settled(|disk| {
            let open = disk
                .parts
                .iter()
                .filter_map(|part| match &part.volume.state {
                    State::Open(at) => Some(at),
                    _ => None,
                });
            let closed: Vec<_> = open
                .map(|at| Command::new("umount").arg(at).output())
                .collect();
            closed.is_empty()
        });
    }

    /// Without UDisks2, on one that may just open by itself.
    #[track_caller]
    fn makes(&self, command: &str) {
        let done = || {
            self.close_all();
            let done = Command::new("bash").args(["-c", command]).output();
            done.unwrap().status.success()
        };
        until(command, done);
    }

    /// Partitions come again with a new table, and then they open: that writes on them, too. Waits
    /// until nobody does.
    #[track_caller]
    fn rests(&self) {
        let start = Instant::now();
        loop {
            self.close_all();
            let before = self.sum();
            thread::sleep(Duration::from_secs(1));
            let mut parts = self.now().parts.into_iter();
            let closed = parts.all(|part| !matches!(part.volume.state, State::Open(_)));
            if closed && self.sum() == before {
                return;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "it never rests");
        }
    }

    fn sum(&self) -> String {
        sh(&format!("sync; sha256sum < {}", self.image.display()))
    }

    /// Refuses, and not a byte is any different.
    #[track_caller]
    fn refuses(&self, disk: &Disk, change: &Change, why: Trouble) {
        let before = self.sum();
        let said = self.disks.change(disk, change, &Watch::default());
        assert_eq!(said, Err(why), "{change:?}");
        assert_eq!(self.sum(), before, "{change:?} touched it");
    }
}

impl Drop for Made {
    fn drop(&mut self) {
        let script = format!(
            "grep '^{0}' /proc/mounts | cut -d' ' -f2 | sort -r | xargs -r umount -l; losetup -d {0}",
            self.device
        );
        let _ = Command::new("bash").args(["-c", &script]).output();
        let _ = fs::remove_file(&self.image);
    }
}

#[track_caller]
fn until(what: &str, so: impl Fn() -> bool) {
    let start = Instant::now();
    while !so() {
        assert!(start.elapsed() < Duration::from_secs(20), "never: {what}");
        thread::sleep(Duration::from_millis(20));
    }
}

fn new(name: &str, format: Format) -> New {
    New {
        name: name.into(),
        format,
        overwrite: false,
    }
}

#[test]
#[ignore = "porcelain/test-disks.sh runs it"]
fn formats_all_of_it() {
    let disk = Made::new("all", 600);
    assert_eq!(disk.now().table, Table::None);
    assert!(disk.now().parts.is_empty());
    let windows = "ebd0a0a2-b9e5-4433-87c0-68b6b72699c7";
    let linux = "0fc63daf-8483-4772-8e79-3d69d8477de4";
    for (format, name, table, kind) in [
        (Format::ExFat, "Holiday", Table::Dos, "0x7"),
        (Format::Fat32, "HOLIDAY", Table::Dos, "0xc"),
        (Format::Btrfs, "Žluťoučký kůň", Table::Gpt, linux),
        (Format::Fat32, "SMALL", Table::Gpt, windows),
        (Format::Ntfs, "Žluťoučký kůň", Table::Dos, "0x7"),
        (Format::Ntfs, "Holiday", Table::Gpt, windows),
        (Format::Ext4, "Holiday", Table::Dos, "0x83"),
        (Format::Xfs, "Holiday", Table::Gpt, linux),
        (Format::ExFat, "", Table::Dos, "0x7"),
    ] {
        disk.does(&Change::FormatAll(new(name, format), table))
            .unwrap();
        disk.settled(|disk| disk.parts.len() == 1);
        let now = disk.now();
        let part = &now.parts[0];
        assert_eq!((now.table, part.volume.label.as_str()), (table, name));
        assert_eq!(part.volume.kind, format.kind());
        if format == Format::Fat32 {
            assert_eq!(part.volume.version, "FAT32", "no older one");
        }
        assert!(part.size > 595 * MB, "{}", part.size / MB);
        let is = sh(&format!(
            "blkid -p -s PART_ENTRY_TYPE -o value {}",
            part.volume.device
        ));
        assert_eq!(is, kind, "Windows goes by it");
        // It opens by itself, and is the user's.
        disk.fill(0);
        disk.is_whole(0);
        assert!(now.room().is_none());
    }
    // One without a table, as some cameras make it.
    disk.close_all();
    sh(&format!(
        "wipefs -aq {0}; mkfs.vfat -I -n CAMERA {0}",
        disk.device
    ));
    disk.settled(|disk| {
        let camera = disk
            .parts
            .first()
            .is_some_and(|part| part.volume.label == "CAMERA");
        disk.table == Table::None && camera
    });
    disk.open(0);
    disk.does(&Change::FormatAll(
        new("Holiday", Format::ExFat),
        Table::Dos,
    ))
    .unwrap();
    disk.settled(|disk| disk.table == Table::Dos && disk.parts.len() == 1);
}

#[test]
#[ignore = "porcelain/test-disks.sh runs it"]
fn leaves_the_others_alone() {
    let disk = Made::new("others", 1000).with_two(Format::ExFat, Format::Btrfs);
    // Formatted: the other one stays open meanwhile.
    disk.does(&Change::Format(disk.which(0), new("AGAIN", Format::Fat32)))
        .unwrap();
    disk.settled(|disk| disk.parts[0].volume.label == "AGAIN");
    assert!(!disk.open(0).join("data").exists());
    disk.is_whole(1);
    disk.fill(0);
    // Another name, and it is open again.
    disk.does(&Change::Rename(disk.which(0), "Other".into()))
        .unwrap();
    disk.settled(|disk| disk.parts[0].volume.label == "OTHER");
    disk.is_whole(0);
    disk.does(&Change::Rename(disk.which(1), "Žluť 2".into()))
        .unwrap();
    disk.settled(|disk| disk.parts[1].volume.label == "Žluť 2");
    assert!(disk.open(1).ends_with("Žluť 2"), "{:?}", disk.open(1));
    disk.is_whole(1);
    // One more, in the largest room.
    let room = disk.now().room().unwrap();
    assert_eq!(room.offset, 701 * STEP);
    disk.does(&Change::Create {
        offset: room.offset,
        size: room.size,
        new: new("THIRD", Format::ExFat),
    })
    .unwrap();
    disk.settled(|disk| disk.parts.len() == 3);
    disk.fill(2);
    disk.is_whole(0);
    disk.is_whole(1);
    // And gone, with one that is in use.
    let mut user = Command::new("sleep")
        .arg("60")
        .current_dir(disk.open(0))
        .spawn()
        .unwrap();
    let said = disk.does(&Change::Delete(disk.which(0)));
    assert_eq!(said, Err(Trouble::InUse(vec!["sleep".into()])));
    disk.is_whole(0);
    user.kill().unwrap();
    user.wait().unwrap();
    disk.does(&Change::Delete(disk.which(0))).unwrap();
    disk.settled(|disk| disk.parts.len() == 2);
    disk.is_whole(0);
    disk.is_whole(1);
}

#[test]
#[ignore = "porcelain/test-disks.sh runs it"]
fn touches_nothing_when_it_refuses() {
    let disk = Made::plug("refuses", 1000, "/dev/loop50").with_two(Format::ExFat, Format::Btrfs);
    disk.close_all();
    let was = disk.now();
    let first = was.parts[0].volume.object.clone();
    let every = |name: &str| {
        [
            Change::FormatAll(new(name, Format::ExFat), Table::Dos),
            Change::Format(first.clone(), new(name, Format::ExFat)),
            Change::Create {
                offset: 701 * STEP,
                size: 100 * STEP,
                new: new(name, Format::ExFat),
            },
            Change::Rename(first.clone(), name.into()),
        ]
    };
    // Names that UDisks2 would refuse after it wiped what was there.
    for change in every("twelve chars") {
        disk.refuses(&was, &change, Trouble::Name(BadName::Long(11)));
    }
    let all = |name: &str| {
        let more = [
            Change::Delete(first.clone()),
            Change::Resize(was.parts[1].volume.object.clone(), 280 * STEP),
        ];
        every(name).into_iter().chain(more)
    };

    // Something on it is different from what the question was about.
    sh(&format!(
        "sfdisk -q --part-attrs {} 1 LegacyBIOSBootable",
        disk.device
    ));
    sh(&format!(
        "echo 'start=701MiB, size=20MiB' | sfdisk -qa --no-reread {0}; partx -u {0}",
        disk.device
    ));
    disk.settled(|disk| disk.parts.len() == 3);
    disk.rests();
    for change in all("A") {
        disk.refuses(&was, &change, Trouble::Changed);
    }
    disk.does(&Change::Delete(disk.which(2))).unwrap();
    disk.settled(|disk| disk.parts.len() == 2);
    disk.rests();
    sh(&format!("exfatlabel {} OTHER", was.parts[0].volume.device));
    sh(&format!(
        "echo change > /sys/class/block/{}p1/uevent",
        &disk.device[5..]
    ));
    disk.settled(|disk| disk.parts[0].volume.label == "OTHER");
    for change in all("A") {
        disk.refuses(&was, &change, Trouble::Changed);
    }

    // The system runs from it, though it looks like a stick: a part of it is open elsewhere.
    let was = disk.now();
    let root = tempfile("root");
    sh(&format!(
        "mount {} {}",
        was.parts[1].volume.device,
        root.display()
    ));
    until("it is the system's", || disk.now().hold == Hold::System);
    for change in all("A") {
        disk.refuses(&was, &change, Trouble::NotAllowed);
    }
    sh(&format!("umount {}", root.display()));
    until("it is free", || disk.now().hold == Hold::Free);

    // The same place, another disk.
    let image = disk.image.with_file_name("another");
    sh(&format!(
        "cp --sparse=always {} {}",
        disk.image.display(),
        image.display()
    ));
    sh(&format!(
        "losetup -d {0}; losetup -P {0} {1}",
        disk.device,
        image.display()
    ));
    until("another turn", || {
        disk.find()
            .is_some_and(|now| now.turn != was.turn && now.parts.len() == 2)
    });
    let before = sh(&format!("sha256sum < {}", image.display()));
    for change in all("A") {
        let said = disk.disks.change(&was, &change, &Watch::default());
        assert_eq!(said, Err(Trouble::Gone), "{change:?}");
    }
    assert_eq!(
        sh(&format!("sync; sha256sum < {}", image.display())),
        before
    );
    fs::remove_file(image).unwrap();
}

fn tempfile(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("disks-{name}-{}", std::process::id()));
    fs::create_dir_all(&path).unwrap();
    path
}

#[test]
#[ignore = "porcelain/test-disks.sh runs it"]
fn only_reads_what_is_locked() {
    let disk = Made::new("locked", 300);
    disk.does(&Change::FormatAll(new("A", Format::ExFat), Table::Dos))
        .unwrap();
    disk.close_all();
    let kept = disk.image.with_file_name("kept");
    fs::rename(&disk.image, &kept).unwrap();
    drop(disk);
    let disk = Made::plug("kept", 0, "-r");
    assert_eq!(disk.now().hold, Hold::ReadOnly);
    disk.refuses(
        &disk.now(),
        &Change::FormatAll(new("B", Format::ExFat), Table::Dos),
        Trouble::ReadOnly,
    );
}

#[test]
#[ignore = "porcelain/test-disks.sh runs it"]
fn sizes_change() {
    for (kind, make) in [
        ("btrfs", "mkfs.btrfs -fq"),
        ("ext4", "mkfs.ext4 -qF"),
        ("xfs", "mkfs.xfs -fq"),
    ] {
        for open in [true, false] {
            let disk = Made::new(&format!("sizes-{kind}-{open}"), 2000)
                .with_two(Format::Btrfs, Format::ExFat);
            disk.close_all();
            // Behind the second one there is room.
            let device = disk.now().parts[1].volume.device.clone();
            disk.makes(&format!("wipefs -aq {device}"));
            disk.settled(|disk| disk.parts[1].volume.kind.is_empty());
            // XFS isn't made any smaller than that.
            disk.does(&Change::Delete(disk.which(1))).unwrap();
            disk.settled(|disk| disk.parts.len() == 1);
            disk.does(&Change::Create {
                offset: 401 * STEP,
                size: 700 * STEP,
                new: new("A", Format::ExFat),
            })
            .unwrap();
            disk.makes(&format!("{make} -L SECOND {device}"));
            disk.settled(|disk| disk.parts[1].volume.kind == kind);
            let volume = disk.now().parts[1].volume.clone();
            if volume.state == State::Closed {
                disk.disks.mount(&volume).unwrap();
            }
            disk.fill(1);
            if !open {
                disk.close_all();
            }
            let sizes = porcelain_disks::sizes(kind);
            assert!(sizes.larger);
            let steps: &[u64] = if sizes.smaller {
                &[400, 1500, 300, 800]
            } else {
                &[1000, 1500]
            };
            for size in steps {
                disk.does(&Change::Resize(disk.which(1), size * STEP))
                    .unwrap();
                disk.settled(|disk| disk.parts[1].size == size * STEP);
                let is_open = matches!(disk.now().parts[1].volume.state, State::Open(_));
                assert_eq!(is_open, open, "{kind}, as it was before");
                if !open {
                    disk.disks.mount(&disk.now().parts[1].volume).unwrap();
                }
                disk.is_whole(1);
                let room = sh(&format!(
                    "df -m --output=size '{}' | tail -1",
                    disk.open(1).display()
                ));
                let room: u64 = room.trim().parse().unwrap();
                assert!(
                    room > size * 8 / 10 && room <= *size,
                    "{kind}: {room} of {size}"
                );
                if !open {
                    disk.close_all();
                }
            }
            if sizes.smaller && open {
                // More is on it than fits: it stays as it was.
                sh(&format!(
                    "head -c 400M /dev/urandom > '{}/more'; sync",
                    disk.open(1).display()
                ));
                let said = disk.does(&Change::Resize(disk.which(1), 300 * STEP));
                assert_eq!(said, Err(Trouble::Full), "{kind}");
                assert_eq!(disk.now().parts[1].size, 800 * STEP);
                disk.is_whole(1);
            }
            disk.is_fine(1);
        }
    }
}

impl Made {
    /// What the format's own tool says about it.
    fn is_fine(&self, part: usize) {
        self.close_all();
        let volume = self.now().parts[part].volume.clone();
        let device = &volume.device;
        sh(&match volume.kind.as_str() {
            "btrfs" => format!("btrfs check {device}"),
            "ext4" => format!("e2fsck -fn {device}"),
            "xfs" => format!("xfs_repair -n {device}"),
            other => panic!("{other}"),
        });
    }
}

/// The power goes out between the two steps of another size.
#[test]
#[ignore = "porcelain/test-disks.sh runs it"]
fn sizes_break_off() {
    for (kind, make) in [("btrfs", "mkfs.btrfs -fq"), ("ext4", "mkfs.ext4 -qF")] {
        for (step, size) in [("smaller", 300), ("larger", 900)] {
            let disk = Made::new(&format!("break-{kind}-{step}"), 1000);
            disk.does(&Change::FormatAll(new("A", Format::Btrfs), Table::Gpt))
                .unwrap();
            disk.does(&Change::Delete(disk.which(0))).unwrap();
            disk.settled(|disk| disk.parts.is_empty());
            disk.does(&Change::Create {
                offset: STEP,
                size: 600 * STEP,
                new: new("A", Format::ExFat),
            })
            .unwrap();
            disk.close_all();
            let device = disk.now().parts[0].volume.device.clone();
            disk.makes(&format!("{make} -L HALF {device}"));
            disk.settled(|disk| disk.parts[0].volume.kind == kind);
            if disk.now().parts[0].volume.state == State::Closed {
                disk.disks.mount(&disk.now().parts[0].volume).unwrap();
            }
            disk.fill(0);
            let me = std::env::current_exe().unwrap();
            let done = Command::new(me)
                .args(["--ignored", "--exact", "breaks_off_here"])
                .env("DISKS_TEST_STOP", step)
                .env("DISKS_TEST_RESIZE", format!("{} {size}", disk.device))
                .output()
                .unwrap();
            assert!(!done.status.success(), "it broke off");
            let said = String::from_utf8_lossy(&done.stdout);
            assert!(!said.contains("not reached"), "{said}");
            // Plugged in again.
            disk.close_all();
            let frame = disk.now().parts[0].size;
            assert_eq!(
                frame,
                if step == "smaller" {
                    600 * STEP
                } else {
                    900 * STEP
                }
            );
            disk.disks.mount(&disk.now().parts[0].volume).unwrap();
            disk.is_whole(0);
            // Trying it again finishes it.
            let other = if step == "smaller" { size } else { 700 };
            disk.does(&Change::Resize(disk.which(0), other * STEP))
                .unwrap();
            disk.settled(|disk| disk.parts[0].size == other * STEP);
            disk.is_whole(0);
            disk.is_fine(0);
        }
    }
}

/// Someone unmounts it in a terminal, at the moment when it is to be changed.
#[test]
#[ignore = "porcelain/test-disks.sh runs it"]
fn someone_else_closes_it() {
    let disk = Made::new("closes", 300);
    disk.does(&Change::FormatAll(new("A", Format::ExFat), Table::Dos))
        .unwrap();
    for turn in 0..60 {
        let volume = &disk.now().parts[0].volume;
        disk.disks.mount(volume).unwrap();
        thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(Duration::from_micros(turn % 30 * 500));
                let _ = Command::new("umount").arg(&volume.device).output();
            });
            let done = disk.does(&Change::Rename(volume.object.clone(), format!("N{turn}")));
            assert_eq!(done, Ok(()), "turn {turn}");
        });
    }
}

/// Not a test: the program that breaks off in `sizes_break_off`.
#[test]
#[ignore = "part of sizes_break_off"]
fn breaks_off_here() {
    let Ok(what) = std::env::var("DISKS_TEST_RESIZE") else {
        return;
    };
    let (device, size) = what.split_once(' ').unwrap();
    let disks = Disks::connect().unwrap();
    let all = disks.disks().unwrap();
    let disk = all.iter().find(|disk| disk.device == device).unwrap();
    let change = Change::Resize(
        disk.parts[0].volume.object.clone(),
        size.parse::<u64>().unwrap() * STEP,
    );
    let said = disks.change(disk, &change, &Watch::default());
    println!("not reached: {said:?}");
}

#[test]
#[ignore = "porcelain/test-disks.sh runs it"]
fn writes_over_everything() {
    let disk = Made::new("over", 1500);
    let word = "THE OLD SECRET";
    let has_it = || {
        let found = Command::new("grep")
            .args(["-qa", word])
            .arg(&disk.image)
            .status();
        found.unwrap().success()
    };
    disk.does(&Change::FormatAll(new("A", Format::ExFat), Table::Dos))
        .unwrap();
    disk.close_all();
    // As a file would leave it, far from what a new format writes itself.
    sh(&format!(
        "echo '{word}' | dd of={} bs=1M seek=900 conv=notrunc status=none; sync",
        disk.device
    ));
    assert!(has_it());

    let watch = Arc::new(Watch::default());
    let looks = Arc::clone(&watch);
    let (now, over) = (
        disk.now(),
        New {
            overwrite: true,
            ..new("C", Format::ExFat)
        },
    );
    let all = Change::FormatAll(over.clone(), Table::Dos);
    let work = thread::spawn(move || Disks::connect().unwrap().change(&now, &all, &looks));
    let mut far = Vec::new();
    let mut could_stop = false;
    while !work.is_finished() {
        far.extend(watch.far());
        could_stop |= watch.can_stop();
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(work.join().unwrap(), Ok(()));
    far.dedup();
    println!("how far: {far:.2?}");
    assert!(far.is_sorted() && could_stop);
    assert_eq!(watch.far(), None);
    disk.fill(0);
    disk.is_whole(0);
    disk.close_all();
    assert!(!has_it(), "all of it is written over");

    // Stopped in the middle.
    let watch = Arc::new(Watch::default());
    let looks = Arc::clone(&watch);
    let (now, all) = (disk.now(), Change::FormatAll(over.clone(), Table::Dos));
    let work = thread::spawn(move || Disks::connect().unwrap().change(&now, &all, &looks));
    until("it can be stopped", || {
        watch.can_stop() || work.is_finished()
    });
    watch.stop();
    assert_eq!(work.join().unwrap(), Err(Trouble::Stopped));
    // It is empty, and can be formatted.
    disk.settled(|disk| disk.parts.is_empty());
    disk.does(&Change::FormatAll(new("D", Format::ExFat), Table::Dos))
        .unwrap();
    disk.fill(0);
}

/// What is new opens by itself. That never happens while it is being changed, and a change right
/// after another one never meets something that just opened.
#[test]
#[ignore = "porcelain/test-disks.sh runs it"]
fn nothing_opens_meanwhile() {
    let number = |name| std::env::var(name).ok().and_then(|n| n.parse().ok());
    let turns: u64 = number("DISKS_TEST_TURNS").unwrap_or(25);
    let disks: u64 = number("DISKS_TEST_DISKS").unwrap_or(1);
    let one = |which: u64| {
        let disk = Made::new(&format!("meanwhile-{which}"), 300);
        for turn in 0..turns {
            let all = Change::FormatAll(new("A", Format::ExFat), Table::Dos);
            let does = |change: &Change| {
                let done = disk.does(change);
                assert_eq!(done, Ok(()), "{} in turn {turn}: {change:?}", disk.device);
            };
            does(&all);
            thread::sleep(Duration::from_millis(turn % 25 * 10));
            does(&Change::Delete(disk.which(0)));
            assert!(disk.now().parts.is_empty(), "{turn}");
            let mounts = fs::read_to_string("/proc/self/mounts").unwrap();
            let device = format!("{}p1 ", disk.device);
            assert!(!mounts.contains(&device), "{turn}: it is still open");
        }
    };
    thread::scope(|all| {
        for which in 0..disks {
            all.spawn(move || one(which));
        }
    });
}
