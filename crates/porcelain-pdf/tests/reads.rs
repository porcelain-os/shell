//! The reader in its real room, with good files, broken ones, and ones made to harm.

use std::fs::File;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use porcelain_pdf::{Bare, Fault, Locked, Part, Room, Start, Wanted, Words};

mod sample;

fn locked() -> Locked {
    Locked {
        program: env!("CARGO_BIN_EXE_porcelain-pdf-reader").into(),
    }
}

fn file(name: &str, bytes: &[u8]) -> File {
    let folder = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("pdf");
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join(format!("{}-{name}.pdf", std::process::id()));
    std::fs::write(&path, bytes).unwrap();
    let file = File::open(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    file
}

fn open(start: &dyn Start, bytes: &[u8]) -> Result<(Room, Vec<(f32, f32)>), Fault> {
    let name = std::thread::current()
        .name()
        .unwrap_or("x")
        .replace(':', "-");
    Room::open(start, &file(&name, bytes), "")
}

fn drawn(room: &mut Room, part: Part) -> Result<Vec<u8>, Fault> {
    let mut to = vec![7; part.bytes()];
    room.draw(part, &mut to).map(|()| to)
}

#[test]
fn a_page_and_a_part_of_it() {
    let pdf = sample::pdf(&["First page\nwith two lines", "Second"]);
    for start in [&locked() as &dyn Start, &Bare] {
        let (mut room, sizes) = open(start, &pdf).unwrap();
        assert_eq!(sizes, [(595., 842.); 2]);
        let whole = Part::whole(0, (1190, 1684));
        let page = drawn(&mut room, whole).unwrap();
        let dark = page.as_chunks::<4>().0.iter().filter(|p| p[0] < 60).count();
        assert!((2_000..60_000).contains(&dark), "{dark}");
        assert_eq!(page[..4], [255; 4]);
        // The same pixels as in the whole page.
        let part = Part {
            x: 100,
            y: 120,
            width: 400,
            height: 160,
            ..whole
        };
        let small = drawn(&mut room, part).unwrap();
        let mut differ = 0;
        for y in 0..160usize {
            let from = ((120 + y) * 1190 + 100) * 4;
            let row = &page[from..from + 1600];
            let other = &small[y * 1600..(y + 1) * 1600];
            differ += row
                .iter()
                .zip(other)
                .filter(|(a, b)| a.abs_diff(**b) > 8)
                .count();
        }
        assert_eq!(differ, 0);
        assert!(small.as_chunks::<4>().0.iter().any(|p| p[0] < 60));
        // There is no third page, and no part without a size; the reader goes on.
        assert_eq!(room.letters(2), Err(Fault::Broken));
        let nothing = Part { width: 0, ..part };
        assert_eq!(drawn(&mut room, nothing), Err(Fault::Broken));
        let words = Words::new(&room.letters(1).unwrap());
        assert_eq!(words.text(0..words.len()), "Second");
    }
}

#[test]
fn letters_are_where_they_are_drawn() {
    let pdf = sample::pdf(&["First page\nwith two lines"]);
    let (mut room, _) = open(&locked(), &pdf).unwrap();
    let words = Words::new(&room.letters(0).unwrap());
    assert_eq!(words.text(0..words.len()), "First page\nwith two lines");
    let found = words.index().find(&Wanted::new("two").unwrap());
    let [area] = words.areas(found[0].clone())[..] else {
        panic!("one place");
    };
    let page = drawn(&mut room, Part::whole(0, (595, 842))).unwrap();
    let dark = |x: f32, y: f32| page[(y as usize * 595 + x as usize) * 4] < 120;
    let inside = (0..area.width as usize)
        .flat_map(|x| (0..area.height as usize).map(move |y| (x as f32, y as f32)))
        .filter(|(x, y)| dark(area.x + x, area.y + y))
        .count();
    assert!(inside > 40, "{inside} at {area:?}");
    assert!(words.is_near(area.x + 1., area.y + area.height / 2., 0.));
}

#[test]
fn a_password_opens_it() {
    for name in ["rc4", "aes"] {
        let path = format!("{}/tests/{name}.pdf", env!("CARGO_MANIFEST_DIR"));
        let file = File::open(path).unwrap();
        let ask = |password| Room::open(&locked(), &file, password).map(|(_, sizes)| sizes.len());
        assert_eq!(ask(""), Err(Fault::Locked), "{name}");
        assert_eq!(ask("wrong"), Err(Fault::Locked), "{name}");
        assert_eq!(ask("porcelain"), Ok(1), "{name}");
    }
}

#[test]
fn what_is_broken_is_broken_and_nothing_more() {
    let pdf = sample::pdf(&["Some text", "More"]);
    for bytes in [&b""[..], b"%PDF-1.7", b"hello", &[0; 5000]] {
        let fault = open(&locked(), bytes).map(|_| ()).unwrap_err();
        assert!(matches!(fault, Fault::Broken | Fault::NoRoom), "{fault:?}");
    }
    // Cut off, or with holes, it says what it can, or that it can't.
    for end in (100..pdf.len()).step_by(pdf.len() / 7) {
        let _ = open(&locked(), &pdf[..end]);
        let mut holes = pdf.clone();
        holes[end - 40..end].fill(b'<');
        if let Ok((mut room, sizes)) = open(&locked(), &holes) {
            assert!(!sizes.is_empty());
            let _ = drawn(&mut room, Part::whole(0, (200, 300)));
        }
    }
}

#[test]
fn a_harmful_page_ends_and_the_next_one_works() {
    // It fills the page over and over, for hours.
    let endless = sample::with_content(&["0 0 595 842 re f\n".repeat(400_000).as_str(), ""]);
    let (mut room, _) = open(&locked(), &endless).unwrap();
    room.is_patient_for(Duration::from_millis(700));
    let start = Instant::now();
    let page = drawn(&mut room, Part::whole(0, (4000, 5600)));
    assert_eq!(page, Err(Fault::Slow));
    assert!(start.elapsed() < Duration::from_secs(3));
    // This one is over; another opens the same file.
    assert_eq!(room.letters(1).map(|_| ()), Err(Fault::Gone));
    let (mut room, _) = open(&locked(), &endless).unwrap();
    assert!(drawn(&mut room, Part::whole(1, (200, 300))).is_ok());
}

#[test]
fn it_can_do_nothing_else() {
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;
    use std::process::{Command, Stdio};
    // The kernel ends it at the first thing that isn't allowed.
    let program = locked().program;
    let run = |first: &str| {
        let (_line, theirs) = UnixStream::pair().unwrap();
        let pdf = file(&format!("else-{first}"), &sample::pdf(&["x"]));
        let mut reader = Command::new(&program);
        reader
            .env("PORCELAIN_PDF_TRIES", first)
            .stdin(OwnedFd::from(theirs))
            .stdout(Stdio::from(pdf));
        reader.status().unwrap()
    };
    use std::os::unix::process::ExitStatusExt as _;
    for first in ["open", "start", "connect"] {
        assert_eq!(run(first).signal(), Some(31), "{first}");
    }
}
