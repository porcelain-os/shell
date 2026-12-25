//! `speed`: how fast this connection downloads and uploads, measured with Cloudflare's test
//! server, the one behind speed.cloudflare.com.
//!
//! A few connections run at the same time, as in a browser, since one alone seldom fills a fast
//! line. At most 100 MB go each way, and less on a slow line.

use std::io::{Read as _, Write as _};
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail};

use crate::help::Help;
use crate::{system, ui};

pub const HELP: Help = Help {
    name: "speed",
    short: "Measures the internet connection",
    usage: "speed",
    more: "Downloads and uploads for a few seconds, with Cloudflare's servers. Uses up to\n200 MB.",
    options: &[],
    examples: &[],
};
const SERVER: &str = "https://speed.cloudflare.com";
const CONNECTIONS: usize = 4; // not a design value
/// For each connection. The server refuses much larger ones.
const BYTES: u64 = 25_000_000; // not a design value
const LONGEST: Duration = Duration::from_secs(8); // not a design value
const SAMPLE: Duration = Duration::from_millis(50); // not a design value
/// A connection starts slowly, so this share of the time doesn't count.
const START: f64 = 0.3; // not a design value

#[derive(Clone, Copy, PartialEq)]
enum Way {
    Down,
    Up,
}

pub fn run(args: &[String]) -> anyhow::Result<ExitCode> {
    if !args.is_empty() {
        return ui::usage(args, &HELP).map_or_else(|| ui::wrong(&HELP), Ok);
    }
    if let Some(problem) = system::offline() {
        bail!("{problem}");
    }
    // An upload that is stopped mustn't end this program too.
    // SAFETY: ignoring a signal runs none of our code.
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_IGN) };
    for (name, way) in [("Download", Way::Down), ("Upload", Way::Up)] {
        let mut line = ui::Line::new();
        let show = |speed| {
            format!(
                "{}  {}",
                ui::dim(format!("{name:8}")),
                ui::bold(words(speed))
            )
        };
        let speed = measure(way, |speed| line.show(show(speed)))?;
        line.show(show(speed));
        line.done();
    }
    Ok(ExitCode::SUCCESS)
}

/// In the unit that connections are sold in.
fn words(bits: f64) -> String {
    let speed = bits / 1e6;
    if speed < 9.95 {
        format!("{speed:.1} Mbit/s")
    } else {
        format!("{speed:.0} Mbit/s")
    }
}

/// Bits per second.
fn measure(way: Way, mut show: impl FnMut(f64)) -> anyhow::Result<f64> {
    let moved = Arc::new(AtomicU64::new(0));
    let mut connections = Vec::new();
    for _ in 0..CONNECTIONS {
        connections.push(connect(way, &moved)?);
    }
    let start = Instant::now();
    let mut samples = vec![(0., 0)];
    let ended = loop {
        thread::sleep(SAMPLE);
        let bytes = moved.load(Ordering::Relaxed);
        samples.push((start.elapsed().as_secs_f64(), bytes));
        if bytes > 0 {
            show(rate(&samples));
        }
        // The first that ends leaves the line emptier, so the measuring ends with it.
        let mut ended = None;
        for connection in &mut connections {
            if let Some(status) = connection.try_wait()? {
                ended = Some(status);
            }
        }
        if ended.is_some() || start.elapsed() > LONGEST {
            break ended;
        }
    };
    for connection in &mut connections {
        let _ = connection.kill();
        let _ = connection.wait();
    }
    let failed = ended.is_some_and(|status| !status.success());
    if failed || moved.load(Ordering::Relaxed) == 0 {
        bail!(
            "{}",
            system::offline().unwrap_or("the test server doesn't answer")
        );
    }
    Ok(rate(&samples))
}

/// Between the end of the slow start and the last sample.
fn rate(samples: &[(f64, u64)]) -> f64 {
    let Some((end, all)) = samples.last() else {
        return 0.;
    };
    let from = samples.iter().find(|(at, _)| *at >= end * START);
    let (start, before) = from.unwrap_or(&(0., 0));
    if end <= start {
        return 0.;
    }
    (all - before) as f64 * 8. / (end - start)
}

fn connect(way: Way, moved: &Arc<AtomicU64>) -> anyhow::Result<Child> {
    let mut curl = Command::new("curl");
    // -q: the user's own curl settings could slow it down.
    curl.args(["-q", "-sSf", "--connect-timeout", "5"])
        .stderr(Stdio::null());
    match way {
        Way::Down => curl
            .arg(format!("{SERVER}/__down?bytes={BYTES}"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped()),
        Way::Up => curl
            .args(["-X", "POST", "-T", "-"])
            .args(["-H", "Content-Type: application/octet-stream"])
            .arg(format!("{SERVER}/__up"))
            .stdin(Stdio::piped())
            .stdout(Stdio::null()),
    };
    let mut curl = curl.spawn().context("can't run curl")?;
    let moved = Arc::clone(moved);
    let mut buffer = vec![0; 64 * 1024]; // not a design value
    if let Some(mut data) = curl.stdout.take() {
        thread::spawn(move || {
            while let Ok(count @ 1..) = data.read(&mut buffer) {
                moved.fetch_add(count as u64, Ordering::Relaxed);
            }
        });
    } else if let Some(mut data) = curl.stdin.take() {
        thread::spawn(move || {
            let mut left = BYTES as usize;
            while left > 0 {
                let count = left.min(buffer.len());
                if data.write_all(&buffer[..count]).is_err() {
                    break;
                }
                left -= count;
                moved.fetch_add(count as u64, Ordering::Relaxed);
            }
        });
    }
    Ok(curl)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaves_the_slow_start_out() {
        // Nothing in the first second, then 1 MB each second.
        let samples: Vec<_> = (0..=10)
            .map(|second: u64| (second as f64, second.saturating_sub(1) * 1_000_000))
            .collect();
        assert_eq!(rate(&samples).round(), 8e6);
        assert_eq!(rate(&[]), 0.);
        assert_eq!(rate(&[(0., 0)]), 0.);
    }

    #[test]
    fn speeds_read_plainly() {
        assert_eq!(words(214_400_000.), "214 Mbit/s");
        assert_eq!(words(3_140_000.), "3.1 Mbit/s");
    }
}
