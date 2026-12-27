//! The decoder in its real room, with clips of our own and FFmpeg from Flathub. Without it, which is
//! never a part of this repository, only what needs no FFmpeg is tried:
//!   PORCELAIN_VIDEO_DECODER=folder cargo test -p porcelain-video

use std::fs::File;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use porcelain_video::{Ask, Facts, Fault, Light, Locked, Look, Room, Tell};

fn clip(name: &str) -> File {
    let clips = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/clips");
    File::open(format!("{clips}/{name}")).unwrap()
}

fn start() -> Option<Locked> {
    let decoder = std::env::var_os("PORCELAIN_VIDEO_DECODER")?;
    let mut start = Locked::new(decoder.into());
    start.program = env!("CARGO_BIN_EXE_porcelain-video-decoder").into();
    start.nothing = nothing();
    Some(start)
}

fn nothing() -> PathBuf {
    let program = PathBuf::from(env!("CARGO_BIN_EXE_porcelain-video-decoder"));
    program.with_file_name("libporcelain_video_nothing.so")
}

/// The color a bit above the middle, as it is shown.
fn color(room: &Room, facts: &Facts, slot: u32, look: Look) -> [u8; 3] {
    let at = room.area.slot(facts, slot as usize).cast_const();
    let each = if facts.deep { 2 } else { 1 };
    let number = |plane: usize, wide: u32, x: u32, y: u32| {
        let before: usize = facts.planes()[..plane].iter().sum();
        // SAFETY: inside of the picture, which isn't written to before it is given back.
        unsafe {
            let at = at.add(before + (y as usize * wide as usize + x as usize) * each);
            match facts.deep {
                true => f32::from(at.cast::<u16>().read_unaligned()) / 1023.,
                false => f32::from(at.read()) / 255.,
            }
        }
    };
    let (x, y) = (facts.width / 2, facts.height * 3 / 8);
    let half = facts.half().0;
    let from = [
        number(0, facts.width, x, y),
        number(1, half, x / 2, y / 2),
        number(2, half, x / 2, y / 2),
    ];
    let mix = look.mix(facts.deep);
    let color = mix.map(|row| row[0] * from[0] + row[1] * from[1] + row[2] * from[2] + row[3]);
    look.onto_screen(color).map(|v| (v * 255.) as u8)
}

fn is(color: [u8; 3]) -> &'static str {
    match color {
        [r, g, b] if r > 170 && g > 170 && b > 170 => "white",
        [r, g, b] if r > 150 && g < 90 && b < 90 => "red",
        [r, g, b] if g > 150 && r < 110 && b < 110 => "green",
        [r, g, b] if b > 150 && r < 110 && g < 110 => "blue",
        _ => "other",
    }
}

#[derive(Default)]
struct Heard {
    pictures: Vec<(f64, &'static str)>,
    sound: Vec<f32>,
    from: Option<f64>,
    end: f64,
}

/// Plays from a second to the end, as fast as it goes.
fn play(room: &Room, facts: &Facts, start: u64, at: f64) -> Heard {
    room.ask(Ask::From { start, at }).unwrap();
    let mut heard = Heard::default();
    loop {
        match Tell::hear(&mut &room.line).unwrap() {
            Tell::Picture {
                start: of,
                slot,
                look,
                at,
            } => {
                if of == start {
                    heard
                        .pictures
                        .push((at, is(color(room, facts, slot, look))));
                    // As if it was shown.
                    room.ask(Ask::Now { start, at }).unwrap();
                }
                room.ask(Ask::Free(slot)).unwrap();
            }
            Tell::Sound {
                start: of,
                at,
                sound,
            } if of == start => {
                let next = heard.from.unwrap_or(at) + heard.sound.len() as f64 / 96_000.;
                assert!((at - next).abs() < 0.001, "a gap in the sound at {at}");
                heard.from.get_or_insert(at);
                heard.sound.extend(sound);
            }
            Tell::End { start: of, at } if of == start => {
                heard.end = at;
                return heard;
            }
            Tell::Sound { .. } | Tell::End { .. } => {}
            told => panic!("{told:?}"),
        }
    }
}

fn check(name: &str, light: Light, turn: u8, long: f64) {
    let Some(start) = start() else { return };
    let (room, facts) = Room::open(&start, &clip(name)).unwrap();
    assert_eq!(
        (facts.width, facts.height, facts.turn),
        (320, 240, turn),
        "{name}"
    );
    assert_eq!(facts.deep, light != Light::Usual, "{name}");
    assert!(
        (facts.long - long).abs() < 0.1 && (facts.rate - 30.).abs() < 0.1,
        "{facts:?}"
    );
    let _ = room.line.set_read_timeout(Some(Duration::from_secs(20)));
    let heard = play(&room, &facts, 1, 0.);
    assert_eq!(heard.pictures.len(), (long * 30.) as usize, "{name}");
    for (i, (at, color)) in heard.pictures.iter().enumerate() {
        assert!((at - i as f64 / 30.).abs() < 0.002, "{name}: {i} at {at}");
        assert_eq!(
            *color,
            ["red", "green", "blue", "white"][*at as usize % 4],
            "{name} at {at}"
        );
    }
    assert!(
        (heard.end - long).abs() < 0.1,
        "{name} ends at {}",
        heard.end
    );
    if facts.has_sound {
        let long = heard.sound.len() as f64 / 96_000.;
        assert!((long - heard.end).abs() < 0.12, "{name}: {long} s of sound");
        // A beep at the start of each second, and nothing after it.
        let loud = |from: f64, to: f64| {
            let part = &heard.sound[(from * 48_000.) as usize * 2..(to * 48_000.) as usize * 2];
            part.iter().fold(0f32, |most, v| most.max(v.abs()))
        };
        assert!(
            loud(1.01, 1.09) > 0.2 && loud(1.3, 1.9) < 0.02,
            "{name}: no beep"
        );
    }
    // Then from elsewhere, twice at once: only the second counts.
    room.ask(Ask::From { start: 2, at: 0.2 }).unwrap();
    let heard = play(&room, &facts, 3, 1.5);
    let (first, color) = heard.pictures[0];
    assert!(
        (first - 1.5).abs() < 0.02 && color == "green",
        "{name}: {first} {color}"
    );
    assert!(heard.from.is_none_or(|from| from == 1.5));
    // Right at the end, the last one is shown.
    assert!(
        !play(&room, &facts, 4, 1000.).pictures.is_empty(),
        "{name}: nothing at the end"
    );
}

#[test]
fn h264() {
    check("h264.mp4", Light::Usual, 0, 4.);
}

#[test]
fn h265() {
    check("hevc.mov", Light::Usual, 0, 4.);
}

#[test]
fn a_bright_one_from_a_phone() {
    check("hlg.mov", Light::Hlg, 0, 4.);
}

#[test]
fn one_that_was_held_upright() {
    check("turned.mp4", Light::Usual, 1, 2.);
}

#[test]
fn what_is_no_video_says_so() {
    let Some(start) = start() else { return };
    for name in ["none.txt", "short.mp4"] {
        let fault = Room::open(&start, &clip(name)).map(|_| ()).unwrap_err();
        assert_eq!(fault, Fault::Broken, "{name}");
    }
    assert_eq!(Room::fits(&start), Ok(()));
}

#[test]
fn a_damaged_one_ends() {
    let Some(start) = start() else { return };
    let whole = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/clips/hevc.mov"));
    let mut bytes = whole.unwrap();
    // Not where it says what it is, but nearly everywhere else.
    for i in (400..bytes.len() * 3 / 4).step_by(97) {
        bytes[i] ^= 0x5a;
    }
    let path = std::env::temp_dir().join(format!("damaged-{}", std::process::id()));
    std::fs::write(&path, bytes).unwrap();
    let opened = Room::open(&start, &File::open(&path).unwrap());
    let _ = std::fs::remove_file(&path);
    if let Ok((room, facts)) = opened {
        let _ = room.line.set_read_timeout(Some(Duration::from_secs(20)));
        assert!(play(&room, &facts, 1, 0.).end >= 0.);
    }
}

#[test]
fn another_folder_doesnt_fit() {
    if !std::path::Path::new("/usr/bin/bwrap").exists() || !nothing().exists() {
        return;
    }
    let mut start = Locked::new("/usr/share".into());
    start.program = env!("CARGO_BIN_EXE_porcelain-video-decoder").into();
    start.nothing = nothing();
    assert_eq!(Room::fits(&start), Err(Fault::Unfit));
}

#[cfg(debug_assertions)]
#[test]
fn it_can_do_nothing_else() {
    use std::os::unix::process::ExitStatusExt as _;
    let ends = |tries: &str| {
        let mut program = Command::new(env!("CARGO_BIN_EXE_porcelain-video-decoder"));
        program
            .env("PORCELAIN_VIDEO_TRIES", tries)
            .status()
            .unwrap()
    };
    // The first is told that there is no such file. A library may look for one without ending.
    assert!(ends("open").success());
    assert!(ends("thread").success());
    for tries in ["start", "connect"] {
        assert_eq!(ends(tries).signal(), Some(libc::SIGSYS), "{tries}");
    }
}
