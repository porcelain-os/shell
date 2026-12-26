//! Tries a decoder with videos of our own, from beginning to end:
//!   porcelain-video-decoder --try folder [--without-room] video...
//! The image's build and the job that looks for new decoders use it. A container has no right to make
//! a locked room; everything else is the same.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail, ensure};

use crate::room::Bare;
use crate::{Ask, Locked, RATE, Room, Start, Tell};

pub fn run(args: impl IntoIterator<Item = String>) -> anyhow::Result<()> {
    let mut args = args.into_iter().peekable();
    let folder: PathBuf = args
        .next()
        .context("which folder is the decoder in?")?
        .into();
    let mut start: Box<dyn Start> = Box::new(Locked::new(folder.clone()));
    let mut names = None;
    if args.next_if(|arg| arg == "--without-room").is_some() {
        let folder_of_names = std::env::temp_dir().join(format!("nothing-{}", std::process::id()));
        std::fs::create_dir(&folder_of_names)?;
        start = Box::new(Bare(Locked::new(folder), folder_of_names.clone()));
        names = Some(folder_of_names);
    }
    let done = (|| {
        if let Err(fault) = Room::fits(&*start) {
            bail!("the decoder doesn't start: {fault:?}");
        }
        for video in args {
            play(&*start, Path::new(&video)).with_context(|| video.clone())?;
        }
        Ok(())
    })();
    if let Some(names) = names {
        let _ = std::fs::remove_dir_all(names);
    }
    done
}

fn play(start: &dyn Start, video: &Path) -> anyhow::Result<()> {
    let begin = Instant::now();
    let opened = Room::open(start, &File::open(video)?);
    let (room, facts) = opened.map_err(|fault| anyhow::anyhow!("it doesn't open: {fault:?}"))?;
    let first = begin.elapsed();
    let patience = Duration::from_secs(60); // not a design value
    room.line.set_read_timeout(Some(patience))?;
    room.ask(Ask::From { start: 1, at: 0. })?;
    let (mut pictures, mut sound, mut peak) = (0u32, 0usize, 0f32);
    let end = loop {
        match Tell::hear(&mut &room.line)? {
            Tell::Picture { slot, at, .. } => {
                pictures += 1;
                room.ask(Ask::Now { start: 1, at })?;
                room.ask(Ask::Free(slot))?;
            }
            Tell::Sound { sound: some, .. } => {
                sound += some.len() / 2;
                peak = some.iter().fold(peak, |most, v| most.max(v.abs()));
            }
            Tell::End { at, .. } => break at,
            told => bail!("{told:?}"),
        }
    };
    let (took, seconds) = (
        begin.elapsed().as_secs_f64(),
        sound as f64 / f64::from(RATE),
    );
    println!(
        "{}: {} x {}, {:.0} a second, {pictures} pictures and {seconds:.1} s of sound in {took:.2} s \
         (open after {} ms)",
        video.display(),
        facts.width,
        facts.height,
        facts.rate,
        first.as_millis(),
    );
    let wanted = end * facts.rate;
    ensure!(
        f64::from(pictures) > wanted * 0.9,
        "pictures are missing: {wanted:.0} were expected"
    );
    ensure!(
        !facts.has_sound || seconds > end * 0.9 && peak > 0.,
        "sound is missing"
    );
    Ok(())
}
