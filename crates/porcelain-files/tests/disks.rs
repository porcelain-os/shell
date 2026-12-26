//! The Disks window, driven like a person does it. Nothing here is a real disk: what the window
//! asks for ends up in a list. One test, as Slint lives on one thread.

mod common;

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use common::{Desk, Screen};
use porcelain_disks::{
    BadName, Change, Disk, Format, Hold, New, Part, Role, STEP, State, Table, Trouble, Volume,
    Watch,
};
use porcelain_files::disks::{DisksApp, Start, Worker, open};
use porcelain_files::ui;
use slint::platform::Key;
use slint::platform::WindowEvent;
use slint::{ComponentHandle as _, Model as _};

const GB: u64 = 1_000_000_000;

/// Says what it was asked to do, and is done when the test says so.
struct Slow {
    asked: Sender<(String, Change)>,
    results: Mutex<Receiver<Result<(), Trouble>>>,
    ejects: Mutex<Receiver<Result<(), Trouble>>>,
    /// Runs until it is stopped.
    stops: bool,
}

impl Worker for Slow {
    fn change(&self, disk: &Disk, change: &Change, watch: &Watch) -> Result<(), Trouble> {
        self.asked
            .send((disk.device.clone(), change.clone()))
            .unwrap();
        if self.stops {
            std::thread::sleep(std::time::Duration::from_millis(100));
            watch.set_can_stop(true);
            while !watch.is_stopped() {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            return Err(Trouble::Stopped);
        }
        self.results.lock().unwrap().recv().unwrap()
    }

    fn eject(&self, _: &Volume) -> Result<(), Trouble> {
        self.ejects.lock().unwrap().recv().unwrap()
    }
}

struct Ends {
    worker: Arc<Slow>,
    asked: Receiver<(String, Change)>,
    done: Sender<Result<(), Trouble>>,
    ejected: Sender<Result<(), Trouble>>,
}

fn worker(stops: bool) -> Ends {
    let ((asks, asked), (done, results), (ejected, ejects)) = (channel(), channel(), channel());
    let worker = Slow {
        asked: asks,
        results: Mutex::new(results),
        ejects: Mutex::new(ejects),
        stops,
    };
    Ends {
        worker: Arc::new(worker),
        asked,
        done,
        ejected,
    }
}

fn part(disk: &str, number: u64, label: &str, kind: &str, (from, size): (u64, u64)) -> Part {
    Part {
        volume: Volume {
            object: format!("/{disk}{number}").into(),
            drive: format!("/drive/{disk}").into(),
            device: format!("/dev/{disk}{number}"),
            label: label.into(),
            kind: kind.into(),
            size,
            state: State::Open(format!("/run/media/u/{label}").into()),
            ..Volume::default()
        },
        offset: STEP + from,
        size,
        used: Some(size * 3 / 10),
        ..Part::default()
    }
}

fn disk(name: &str, maker: &str, size: u64, parts: Vec<Part>) -> Disk {
    Disk {
        object: format!("/{name}").into(),
        device: format!("/dev/{name}"),
        maker: maker.into(),
        model: "Ultra".into(),
        size,
        turn: 7,
        table: Table::Gpt,
        parts,
        hold: Hold::Free,
        ..Disk::default()
    }
}

/// The stick from the pictures.
fn sandisk() -> Disk {
    let parts = vec![
        part("sda", 1, "HOLIDAY", "exfat", (0, 40 * GB)),
        part("sda", 2, "LINUX", "btrfs", (40 * GB, 20 * GB)),
    ];
    disk("sda", "SanDisk", 64 * GB, parts)
}

fn samsung() -> Disk {
    let mut parts = vec![
        part("nvme0n1p", 1, "", "vfat", (0, 2 * GB)),
        part("nvme0n1p", 2, "", "ntfs", (2 * GB, 120 * GB)),
        part("nvme0n1p", 3, "installer", "btrfs", (122 * GB, 388 * GB)),
    ];
    parts[0].role = Role::Efi;
    parts[0].volume.version = "FAT32".into();
    parts[0].system = true;
    (parts[2].system, parts[2].root) = (true, true);
    Disk {
        built_in: true,
        hold: Hold::System,
        ..disk("nvme0n1", "Samsung", 512 * GB, parts)
    }
}

type Window = Screen<DisksApp>;

fn show(desk: &Desk, start: Start) -> Window {
    desk.show(open(start).unwrap(), (860., 600.), 1.)
}

fn ui(screen: &Window) -> &ui::DisksWindow {
    &screen.files.window
}

fn act(screen: &mut Window, what: &str) {
    ui(screen).invoke_act(what.into());
    screen.wait(30);
}

fn title(screen: &Window) -> Option<String> {
    let window = ui(screen);
    window.get_asks().then(|| window.get_asking().title.into())
}

fn text(screen: &Window) -> String {
    ui(screen).get_asking().text.into()
}

/// The last button, and whether it can be pressed.
fn yes(screen: &Window) -> (String, bool, bool) {
    let buttons = ui(screen).get_asking().buttons;
    let last = buttons.iter().last().unwrap();
    (last.text.into(), last.red, !last.off)
}

fn note(screen: &Window) -> String {
    ui(screen).get_note().into()
}

/// What typing or a click in the question does.
fn set(screen: &mut Window, set: impl Fn(&ui::DisksWindow)) {
    set(ui(screen));
    ui(screen).invoke_edited();
    screen.turn();
}

fn slide(screen: &mut Window, to: f32) {
    ui(screen).set_size(to);
    ui(screen).invoke_slid();
    screen.turn();
}

fn write(screen: &mut Window, size: &str) {
    ui(screen).set_size_text(size.into());
    ui(screen).invoke_size_typed();
    screen.turn();
}

fn press(screen: &mut Window, button: i32) {
    ui(screen).set_asks(false);
    ui(screen).invoke_answered(button);
    screen.turn();
}

fn close(screen: &Window) {
    let window = ui(screen).window();
    window.dispatch_event(WindowEvent::CloseRequested);
}

fn places(screen: &Window) -> Vec<String> {
    let places = ui(screen).get_places();
    places.iter().map(|one| one.text.into()).collect()
}

fn new(name: &str, format: Format) -> New {
    New {
        name: name.into(),
        format,
        overwrite: false,
    }
}

type Step = fn(&Desk);

#[test]
fn the_window() {
    let desk = Desk::new();
    let steps: [(&str, Step); 9] = [
        ("what it shows", shows),
        ("formatting", formatting),
        ("names and sizes", names_and_sizes),
        ("a new one", creating),
        ("the keys", keys),
        ("something else is there now", stale),
        ("it doesn't work", troubles),
        ("overwriting and stopping", overwriting),
        ("ejecting and closing", ejecting),
    ];
    for (name, step) in steps {
        println!("{name}");
        step(&desk);
    }
}

fn shows(desk: &Desk) {
    let ends = worker(false);
    let mut screen = show(desk, Start::default());
    assert_eq!(places(&screen), [""; 0]);
    // Without a disk there is nothing to press.
    assert_eq!(screen.colors_from(220), 1);
    screen.files.disks_are(ends.worker.clone(), Vec::new());
    screen.turn();
    assert_eq!(ui(&screen).get_state_title(), "No disks");
    screen
        .files
        .disks_are(ends.worker.clone(), vec![samsung(), sandisk()]);
    screen.turn();
    assert_eq!(
        places(&screen),
        ["Built in", "Samsung", "Plugged in", "SanDisk"]
    );
    // The one that was plugged in is shown, and only that can be let go.
    assert_eq!(ui(&screen).get_place(), 3);
    let ejects: Vec<_> = ui(&screen)
        .get_places()
        .iter()
        .map(|one| one.action)
        .collect();
    assert_eq!(ejects, ["", "", "", "eject"]);
    let rows = |screen: &Window| -> Vec<(String, String, String)> {
        let parts = ui(screen).get_parts();
        let parts = parts.iter();
        parts
            .map(|one| (one.text.into(), one.under.into(), one.value.into()))
            .collect()
    };
    let row = |name: &str, under: &str, size: &str| (name.into(), under.into(), size.into());
    let both = [
        row("HOLIDAY", "sda1 · exFAT · 12 GB used", "40 GB"),
        row("LINUX", "sda2 · Btrfs · 6.0 GB used", "20 GB"),
    ];
    assert_eq!(rows(&screen), both);
    assert_eq!(ui(&screen).get_free_text(), "4.0 GB");
    // exFAT keeps its size, so there is no button for it.
    assert!(ui(&screen).get_renames() && !ui(&screen).get_resizes());
    ui(&screen).invoke_chose(1);
    screen.turn();
    assert_eq!(ui(&screen).get_part(), 1);
    assert!(ui(&screen).get_renames() && ui(&screen).get_resizes());

    assert_eq!(
        ui(&screen).get_facts(),
        "/dev/sda · SanDisk Ultra · 64 GB · GPT"
    );

    // The computer's own is only there to look at, whatever is asked.
    ui(&screen).invoke_went(1);
    screen.turn();
    let all = [
        row(
            "EFI system partition",
            "nvme0n1p1 · FAT32 · 600 MB used · in use by the system",
            "2.0 GB",
        ),
        row("No name", "nvme0n1p2 · NTFS · 36 GB used", "120 GB"),
        row(
            "Porcelain",
            "nvme0n1p3 · Btrfs · 116 GB used · in use by the system",
            "388 GB",
        ),
    ];
    assert_eq!(rows(&screen), all);
    let legend = |screen: &Window| -> Vec<String> {
        let bars = ui(screen).get_bars();
        bars.iter().map(|bar| bar.name.into()).collect()
    };
    assert_eq!(
        legend(&screen)[..3],
        ["EFI system partition", "No name", "Porcelain"]
    );
    assert!(ui(&screen).get_shown_only());
    for what in [
        "format",
        "format-all",
        "delete",
        "rename",
        "resize",
        "create",
        "format-this",
    ] {
        ui(&screen).invoke_chose(1);
        act(&mut screen, what);
        assert_eq!(title(&screen), None, "{what}");
    }

    // Only where the running system itself is: the same label elsewhere is someone's own, also on
    // a disk that the system uses.
    let mut other = samsung();
    other.parts[2].root = false;
    screen.files.disks_are(ends.worker.clone(), vec![other]);
    screen.turn();
    assert_eq!(rows(&screen)[2].0, "installer");
    assert_eq!(legend(&screen)[2], "installer");

    // More than the bar has colors for.
    let many = (0..6).map(|n| part("sdb", n, "P", "exfat", (n * GB, (n + 1) * GB / 2)));
    let many = disk("sdb", "Kingston", 32 * GB, many.collect());
    screen.files.disks_are(ends.worker.clone(), vec![many]);
    screen.turn();
    // The disk that was shown is gone, and this one is left.
    assert_eq!(places(&screen), ["Plugged in", "Kingston"]);
    let bars: Vec<_> = ui(&screen).get_bars().iter().map(|bar| bar.name).collect();
    assert_eq!(bars, ["P", "P", "P", "Other"]);
    screen.files.disks_are(ends.worker, Vec::new());
    screen.turn();
    assert_eq!(ui(&screen).get_state_title(), "No disks");
}

fn formatting(desk: &Desk) {
    let ends = worker(false);
    // The computer's own from Files: the partition that the system is on.
    let start = Start {
        device: Some("/".into()),
        format: false,
    };
    let mut screen = show(desk, start);
    screen
        .files
        .disks_are(ends.worker.clone(), vec![sandisk(), samsung()]);
    screen.wait(30);
    assert_eq!(ui(&screen).get_place(), 1);
    assert_eq!(ui(&screen).get_part(), 2);
    assert_eq!(title(&screen), None);
    drop(screen);
    // From Files: this one, right away.
    let start = Start {
        device: Some("/dev/sda2".into()),
        format: true,
    };
    let mut screen = show(desk, start);
    screen
        .files
        .disks_are(ends.worker.clone(), vec![samsung(), sandisk()]);
    screen.wait(30);
    assert_eq!(title(&screen).unwrap(), "Format “LINUX” (sda2)?");
    assert_eq!(text(&screen), "Everything on it will be lost.");
    // It keeps its name and what it is for, unless someone says otherwise.
    assert_eq!(ui(&screen).get_name(), "LINUX");
    assert_eq!(ui(&screen).get_format(), 4);
    assert_eq!(yes(&screen), ("Format".into(), true, true));
    press(&mut screen, 0);
    assert_eq!(title(&screen), None);
    assert!(ends.asked.try_recv().is_err(), "nothing happened");

    act(&mut screen, "format");
    set(&mut screen, |ui| {
        ui.set_name("Photos".into());
        ui.set_format(0);
    });
    press(&mut screen, 1);
    let (device, change) = ends.asked.recv().unwrap();
    assert_eq!(device, "/dev/sda");
    assert_eq!(
        change,
        Change::Format("/sda2".into(), new("Photos", Format::ExFat))
    );
    // While it runs, nothing else can be done with this disk.
    assert!(ui(&screen).get_works());
    assert_eq!(ui(&screen).get_work().name, "Formatting “LINUX” (sda2)");
    for what in ["format", "delete", "create"] {
        act(&mut screen, what);
        assert_eq!(title(&screen), None);
    }
    ends.done.send(Ok(())).unwrap();
    screen.until("it's done", |screen| !ui(screen).get_works());
    assert_eq!(title(&screen), None);

    // All of it: what is lost is said by name.
    act(&mut screen, "format-all");
    assert_eq!(title(&screen).unwrap(), "Format “SanDisk” (sda)?");
    assert_eq!(
        text(&screen),
        "“HOLIDAY” (sda1) and “LINUX” (sda2) will be lost."
    );
    // The table stays what it is, unless someone says otherwise.
    assert_eq!(ui(&screen).get_table(), 0);
    set(&mut screen, |ui| {
        ui.set_table(1);
        ui.set_format(2);
    });
    press(&mut screen, 1);
    let (_, change) = ends.asked.recv().unwrap();
    assert_eq!(change, Change::FormatAll(new("", Format::Ntfs), Table::Dos));
    ends.done.send(Ok(())).unwrap();
    screen.until("it's done", |screen| !ui(screen).get_works());

    // An empty one gets what the most devices read, and a huge one what has room for it.
    for (size, table) in [(64 * GB, 1), (4000 * GB, 0)] {
        let mut empty = sandisk();
        (empty.size, empty.table) = (size, Table::None);
        empty.parts.clear();
        screen.files.disks_are(ends.worker.clone(), vec![empty]);
        screen.turn();
        act(&mut screen, "format-all");
        assert_eq!(ui(&screen).get_table(), table);
        assert!(yes(&screen).2);
        set(&mut screen, |ui| ui.set_table(1));
        assert_eq!(yes(&screen).2, table == 1, "MBR ends at 2 TiB");
        press(&mut screen, 0);
    }

    // With only one on it, Files means the whole stick: it gets a new table, too.
    let mut one = sandisk();
    one.parts.truncate(1);
    // It is preset to exFAT, whatever it was.
    one.parts[0].volume.kind = "vfat".into();
    let start = Start {
        device: Some("/dev/sda1".into()),
        format: true,
    };
    let mut screen = show(desk, start);
    screen.files.disks_are(ends.worker.clone(), vec![one]);
    screen.wait(30);
    assert_eq!(title(&screen).unwrap(), "Format “SanDisk” (sda)?");
    press(&mut screen, 1);
    let (_, change) = ends.asked.recv().unwrap();
    assert_eq!(
        change,
        Change::FormatAll(new("HOLIDAY", Format::ExFat), Table::Gpt)
    );
    ends.done.send(Ok(())).unwrap();
    screen.until("it's done", |screen| !ui(screen).get_works());
    // It asks only once.
    screen.files.disks_are(ends.worker, vec![sandisk()]);
    screen.wait(30);
    assert_eq!(title(&screen), None);
}

fn names_and_sizes(desk: &Desk) {
    let ends = worker(false);
    let mut screen = show(desk, Start::default());
    screen.files.disks_are(ends.worker.clone(), vec![sandisk()]);
    act(&mut screen, "format");
    let name = |screen: &mut Window, name: &str, format: i32| {
        set(screen, |ui| {
            ui.set_name(name.into());
            ui.set_format(format);
        });
        (note(screen), yes(screen).2)
    };
    assert_eq!(name(&mut screen, "Dovolená", 0), (String::new(), true));
    let long = name(&mut screen, "Dovolená v horách", 0);
    assert_eq!(long, ("At most 11 characters".into(), false));
    assert!(ui(&screen).get_wrong_name());
    assert_eq!(
        name(&mut screen, "Dovolená v horách", 4),
        (String::new(), true)
    );
    assert!(!ui(&screen).get_wrong_name());
    let accents = name(&mut screen, "Dovolená", 1);
    assert_eq!(accents, ("Only ASCII characters".into(), false));
    assert_eq!(name(&mut screen, "a.b", 1), ("Without “.”".into(), false));
    assert_eq!(name(&mut screen, "AB", 1), (String::new(), true));
    press(&mut screen, 0);

    act(&mut screen, "rename");
    assert_eq!(title(&screen).unwrap(), "Rename “HOLIDAY” (sda1)");
    // The same name is nothing to do.
    assert_eq!(yes(&screen), ("Rename".into(), false, false));
    set(&mut screen, |ui| ui.set_name("Summer".into()));
    assert!(yes(&screen).2);
    press(&mut screen, 1);
    let (_, change) = ends.asked.recv().unwrap();
    assert_eq!(change, Change::Rename("/sda1".into(), "Summer".into()));
    ends.done.send(Ok(())).unwrap();
    screen.until("it's done", |screen| !ui(screen).get_works());

    ui(&screen).invoke_chose(1);
    act(&mut screen, "resize");
    assert_eq!(title(&screen).unwrap(), "Resize “LINUX” (sda2)");
    assert_eq!(text(&screen), "6.0 GB of it is used.");
    assert_eq!(ui(&screen).get_size_text(), "20 GB");
    assert!(!yes(&screen).2, "it has that size already");
    slide(&mut screen, 0.);
    assert_eq!(ui(&screen).get_size_text(), "6.62 GB");
    slide(&mut screen, 1.);
    assert_eq!(ui(&screen).get_size_text(), "24 GB");
    assert_eq!(note(&screen), "");
    // What isn't a size, or none it can have.
    for wrong in ["", "big", "5 GB", "25 GB"] {
        write(&mut screen, wrong);
        assert_eq!(note(&screen), "6.62 GB to 24 GB", "{wrong}");
        assert!(ui(&screen).get_wrong_size() && !yes(&screen).2);
    }
    write(&mut screen, "20 GB");
    assert!(!ui(&screen).get_wrong_size() && !yes(&screen).2, "as it is");
    write(&mut screen, "22,3");
    assert_eq!(note(&screen), "1.7 GB stays free");
    let slider = ui(&screen).get_size();
    assert!((0.89..0.91).contains(&slider), "{slider}");
    press(&mut screen, 1);
    let (_, change) = ends.asked.recv().unwrap();
    let Change::Resize(which, size) = change else {
        panic!("{change:?}")
    };
    assert_eq!((&*which, size / GB, size % STEP), ("/sda2", 22, 0));
    ends.done.send(Ok(())).unwrap();
    screen.until("it's done", |screen| !ui(screen).get_works());

    act(&mut screen, "delete");
    assert_eq!(title(&screen).unwrap(), "Delete “LINUX” (sda2)?");
    assert_eq!(yes(&screen), ("Delete".into(), true, true));
    press(&mut screen, 1);
    let (_, change) = ends.asked.recv().unwrap();
    assert_eq!(change, Change::Delete("/sda2".into()));
    ends.done.send(Ok(())).unwrap();
    screen.until("it's done", |screen| !ui(screen).get_works());
}

fn creating(desk: &Desk) {
    let ends = worker(false);
    let mut screen = show(desk, Start::default());
    screen.files.disks_are(ends.worker.clone(), vec![sandisk()]);
    screen.turn();
    assert!(ui(&screen).get_has_room());
    act(&mut screen, "create");
    assert_eq!(title(&screen).unwrap(), "New partition");
    assert_eq!(yes(&screen), ("Create".into(), false, true));
    // All of the room, to begin with.
    assert_eq!(ui(&screen).get_size_text(), "4 GB");
    slide(&mut screen, 0.5);
    assert_eq!(note(&screen), "2.0 GB stays free");
    slide(&mut screen, 0.);
    assert!(yes(&screen).2);
    for (format, least) in [
        (1, "FAT32 needs at least 41.94 MB"),
        (4, "Btrfs needs at least 134.22 MB"),
        (5, "XFS needs at least 314.57 MB"),
    ] {
        set(&mut screen, |ui| ui.set_format(format));
        assert_eq!((note(&screen).as_str(), yes(&screen).2), (least, false));
    }
    set(&mut screen, |ui| ui.set_format(4));
    slide(&mut screen, 1.);
    press(&mut screen, 1);
    let (_, change) = ends.asked.recv().unwrap();
    let room = sandisk().room().unwrap();
    let all = Change::Create {
        offset: room.offset,
        size: room.size,
        new: new("", Format::Btrfs),
    };
    assert_eq!(change, all);
    ends.done.send(Err(Trouble::Full)).unwrap();
    screen.until("what's wrong", |screen| title(screen).is_some());
    assert_eq!(title(&screen).unwrap(), "The new partition wasn't created");
    press(&mut screen, 0);

    // No room, no button.
    let mut full = sandisk();
    full.parts[1].size = 24 * GB;
    screen.files.disks_are(ends.worker, vec![full]);
    screen.turn();
    assert!(!ui(&screen).get_has_room());
    act(&mut screen, "create");
    assert_eq!(title(&screen), None);
}

/// With real keys: what can't be undone needs more than Enter.
fn keys(desk: &Desk) {
    let ends = worker(false);
    let mut screen = show(desk, Start::default());
    screen.files.disks_are(ends.worker.clone(), vec![sandisk()]);
    act(&mut screen, "format");
    screen.wait(300);
    screen.write("NEW");
    assert_eq!(ui(&screen).get_name(), "NEW", "the old name was chosen");
    screen.key(Key::Return);
    screen.wait(50);
    assert!(title(&screen).is_some() && ends.asked.try_recv().is_err());
    screen.key(Key::Escape);
    screen.until("it's gone", |screen| title(screen).is_none());
    assert!(ends.asked.try_recv().is_err());
    act(&mut screen, "delete");
    screen.key(Key::Return);
    screen.wait(50);
    assert!(title(&screen).is_some() && ends.asked.try_recv().is_err());
    screen.key(Key::Escape);
    screen.until("it's gone", |screen| title(screen).is_none());

    act(&mut screen, "rename");
    screen.wait(300);
    screen.write("a much too long name");
    screen.key(Key::Return);
    screen.wait(50);
    assert!(title(&screen).is_some(), "this name isn't possible");
    screen.ctrl('a');
    screen.write("Good");
    screen.key(Key::Return);
    let (_, change) = {
        screen.until("it's asked", |screen| title(screen).is_none());
        ends.asked.recv().unwrap()
    };
    assert_eq!(change, Change::Rename("/sda1".into(), "Good".into()));
    ends.done.send(Ok(())).unwrap();
    screen.until("it's done", |screen| !ui(screen).get_works());
}

/// While someone reads the question, the disk changes: nothing is done.
fn stale(desk: &Desk) {
    let ends = worker(false);
    let mut screen = show(desk, Start::default());
    let mut renamed = sandisk();
    renamed.parts[0].volume.label = "OTHER".into();
    let mut another = sandisk();
    another.turn = 8;
    let mut systems = sandisk();
    systems.hold = Hold::System;
    let mut fewer = sandisk();
    fewer.parts.pop();
    let acts = ["format", "format-all", "delete", "rename", "create"];
    for (what, now) in [
        ("another name", vec![renamed]),
        ("another stick in the same place", vec![another]),
        ("the system uses it", vec![systems]),
        ("a partition went away", vec![fewer]),
        ("taken out", Vec::new()),
    ] {
        for one in acts {
            screen
                .files
                .disks_are(ends.worker.clone(), vec![sandisk(), samsung()]);
            screen.turn();
            act(&mut screen, one);
            assert!(title(&screen).is_some(), "{one}");
            screen.files.disks_are(ends.worker.clone(), now.clone());
            screen.turn();
            assert_eq!(title(&screen), None, "{one}: {what}");
            // A click that was on its way.
            ui(&screen).invoke_answered(1);
            screen.wait(20);
            assert!(ends.asked.try_recv().is_err(), "{one}: {what}");
        }
    }
    // What has nothing to do with it leaves the question alone.
    screen
        .files
        .disks_are(ends.worker.clone(), vec![sandisk(), samsung()]);
    screen.turn();
    act(&mut screen, "format");
    let mut fuller = sandisk();
    fuller.parts[0].used = Some(39 * GB);
    fuller.parts[1].volume.state = State::Closed;
    screen.files.disks_are(ends.worker, vec![fuller]);
    screen.turn();
    assert!(title(&screen).is_some());
}

fn troubles(desk: &Desk) {
    let ends = worker(false);
    let mut screen = show(desk, Start::default());
    screen.files.disks_are(ends.worker.clone(), vec![sandisk()]);
    for (trouble, says) in [
        (Trouble::Gone, "It was taken out."),
        (Trouble::InUse(vec!["vlc".into()]), "vlc is using it."),
        (Trouble::Changed, "Something on it changed in the meantime."),
        (Trouble::NotAllowed, "Permission denied."),
        (Trouble::ReadOnly, "The disk is write-protected."),
        (Trouble::Name(BadName::Plain), "It can't have that name."),
        (
            Trouble::Broken,
            "Input/output error. The disk may be failing.",
        ),
        (
            Trouble::Other("mkfs.exfat: exit code 1".into()),
            "It didn't work: mkfs.exfat: exit code 1",
        ),
    ] {
        act(&mut screen, "format");
        press(&mut screen, 1);
        ends.asked.recv().unwrap();
        ends.done.send(Err(trouble)).unwrap();
        screen.until("what's wrong", |screen| title(screen).is_some());
        assert_eq!(title(&screen).unwrap(), "“HOLIDAY” (sda1) wasn't formatted");
        assert_eq!(text(&screen), says);
        press(&mut screen, 0);
        assert_eq!(title(&screen), None);
    }
    // Someone else, like another window, is at work on it.
    let mut busy = sandisk();
    busy.busy = true;
    screen.files.disks_are(ends.worker, vec![busy]);
    screen.turn();
    assert!(ui(&screen).get_works());
    act(&mut screen, "format");
    assert_eq!(title(&screen), None);
}

fn overwriting(desk: &Desk) {
    let ends = worker(true);
    let mut screen = show(desk, Start::default());
    screen
        .files
        .disks_are(ends.worker.clone(), vec![sandisk(), samsung()]);
    act(&mut screen, "format");
    ui(&screen).set_overwrite(true);
    press(&mut screen, 1);
    let (_, change) = ends.asked.recv().unwrap();
    assert!(matches!(
        change,
        Change::Format(
            _,
            New {
                overwrite: true,
                ..
            }
        )
    ));
    // It can be stopped once it writes, not a moment earlier.
    let work = |screen: &Window| {
        let work = ui(screen).get_work();
        (String::from(work.name), work.stops)
    };
    let name = || "Overwriting “HOLIDAY” (sda1)".to_owned();
    assert_eq!(work(&screen), (name(), false));
    screen.until("it can be stopped", |screen| work(screen) == (name(), true));
    // Closing asks first, and going on goes on.
    close(&screen);
    screen.wait(30);
    assert_eq!(title(&screen).unwrap(), "Stop and close?");
    press(&mut screen, 1);
    assert!(ui(&screen).get_works() && ui(&screen).window().is_visible());
    ui(&screen).invoke_stopped();
    assert_eq!(work(&screen), ("Stopping".into(), false));
    screen.until("it stopped", |screen| !ui(screen).get_works());
    // That was wanted: nothing to say about it.
    assert_eq!(title(&screen), None);
    // Off again, the next time.
    act(&mut screen, "format");
    assert!(!ui(&screen).get_overwrite());
    ui(&screen).set_overwrite(true);
    press(&mut screen, 1);
    ends.asked.recv().unwrap();
    close(&screen);
    screen.wait(30);
    press(&mut screen, 0);
    screen.until("it closed", |screen| !ui(screen).window().is_visible());
}

fn ejecting(desk: &Desk) {
    let ends = worker(false);
    let mut screen = show(desk, Start::default());
    screen.files.disks_are(ends.worker.clone(), vec![sandisk()]);
    screen.turn();
    let toast = |screen: &Window| -> Option<String> {
        let toasts = ui(screen).global::<ui::Toasts>();
        toasts.get_open().then(|| toasts.get_text().into())
    };
    ui(&screen).invoke_ejected(1);
    screen.turn();
    assert!(ui(&screen).get_places().row_data(1).unwrap().waits);
    act(&mut screen, "format");
    assert_eq!(title(&screen), None, "it's being let go");
    ends.ejected
        .send(Err(Trouble::InUse(vec!["vlc".into()])))
        .unwrap();
    screen.until("why it stays", |screen| title(screen).is_some());
    let kept = "Don't take out “HOLIDAY” and “LINUX” yet";
    assert_eq!(
        (title(&screen).unwrap().as_str(), toast(&screen)),
        (kept, None)
    );
    press(&mut screen, 0);
    ui(&screen).invoke_ejected(1);
    ends.ejected.send(Ok(())).unwrap();
    screen.until("it's safe", |screen| toast(screen).is_some());

    // What takes only a moment is waited for: nothing breaks off in the middle.
    act(&mut screen, "delete");
    press(&mut screen, 1);
    ends.asked.recv().unwrap();
    close(&screen);
    screen.wait(50);
    assert!(ui(&screen).window().is_visible() && title(&screen).is_none());
    ends.done.send(Ok(())).unwrap();
    screen.until("it closed", |screen| !ui(screen).window().is_visible());
}

/// Pictures of it, to look at: `FILES_PICTURES=folder cargo test --test disks -- --ignored`.
#[test]
#[ignore = "draws pictures"]
fn pictures() {
    let to = std::path::PathBuf::from(std::env::var_os("FILES_PICTURES").expect("a folder"));
    let desk = Desk::new();
    let ends = worker(true);
    for dark in [false, true] {
        let mut screen = desk.show(open(Start::default()).unwrap(), (860., 600.), 1.25);
        ui(&screen).global::<ui::Theme>().set_dark(dark);
        let save = |screen: &mut Window, name: &str| {
            screen.wait(700);
            let light = if dark { "dark" } else { "light" };
            screen.save(&to.join(format!("disks-{name}-{light}.png")));
        };
        screen
            .files
            .disks_are(ends.worker.clone(), vec![samsung(), sandisk()]);
        ui(&screen).invoke_chose(1);
        save(&mut screen, "stick");
        for what in [
            "format",
            "format-all",
            "create",
            "rename",
            "resize",
            "delete",
        ] {
            act(&mut screen, what);
            if what == "create" {
                set(&mut screen, |ui| {
                    ui.set_format(3);
                });
                slide(&mut screen, 0.7);
            }
            if what == "resize" {
                slide(&mut screen, 0.9);
            }
            save(&mut screen, what);
            press(&mut screen, 0);
            screen.wait(300);
        }
        act(&mut screen, "format");
        press(&mut screen, 1);
        save(&mut screen, "working");
        ui(&screen).invoke_stopped();
        screen.until("it stopped", |screen| !ui(screen).get_works());
        act(&mut screen, "format");
        ui(&screen).set_overwrite(true);
        press(&mut screen, 1);
        save(&mut screen, "overwriting");
        ui(&screen).invoke_stopped();
        screen.until("it stopped", |screen| !ui(screen).get_works());
        ui(&screen).invoke_went(1);
        save(&mut screen, "computer");
    }
}
