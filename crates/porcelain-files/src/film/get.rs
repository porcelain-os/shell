//! Downloads the video decoder for another program, like the browser, which draws the window itself:
//!   porcelain-files --get-video-decoder
//! One line for each thing that happens: `size 14800000` in bytes, `at 0.42` while it comes, and at the
//! end `done` or `failed no-internet`, `failed no-space` or `failed unfit`. If it is here already, only
//! `done`. Told to stop (SIGTERM or SIGINT), or when nobody reads it anymore, it stops, leaves nothing
//! behind, and says nothing.

use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use super::fetch::{Flathub, Shop, Step, Why};

static STOP: AtomicBool = AtomicBool::new(false);

/// Whether it is here now.
pub fn run() -> bool {
    extern "C" fn stop(_: libc::c_int) {
        STOP.store(true, Ordering::Relaxed);
    }
    let stop: extern "C" fn(libc::c_int) = stop;
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        // SAFETY: it only sets a flag, which is allowed there. flatpak starts without it.
        unsafe { libc::signal(signal, stop as libc::sighandler_t) };
    }
    thread::spawn(|| {
        // Nothing is asked for, so this only wakes up when the other side is gone.
        let mut out = libc::pollfd {
            fd: libc::STDOUT_FILENO,
            events: 0,
            revents: 0,
        };
        loop {
            // SAFETY: there is one, and it is ours.
            let found = unsafe { libc::poll(&raw mut out, 1, -1) };
            let was_signal = io::Error::last_os_error().kind() == io::ErrorKind::Interrupted;
            if found >= 0 || !was_signal {
                break;
            }
        }
        STOP.store(true, Ordering::Relaxed);
    });
    get(&Flathub, &STOP, &mut io::stdout())
}

fn get(shop: &dyn Shop, stop: &AtomicBool, out: &mut dyn Write) -> bool {
    let mut say = |line: &str| {
        if writeln!(out, "{line}").and_then(|()| out.flush()).is_err() {
            stop.store(true, Ordering::Relaxed);
        }
    };
    if shop.has_it() {
        say("done");
        return true;
    }
    say(&format!("size {}", shop.size()));
    let (mut done, mut last) = (false, String::new());
    shop.fetch(stop, &mut |step| {
        let line = match step {
            Step::At(part) => format!("at {part:.2}"),
            Step::Done => {
                done = true;
                "done".into()
            }
            Step::Failed(Why::NoInternet) => "failed no-internet".into(),
            Step::Failed(Why::NoSpace) => "failed no-space".into(),
            Step::Failed(Why::Unfit) => "failed unfit".into(),
            Step::Failed(Why::Cancelled) => return,
        };
        if line != last {
            say(&line);
            last = line;
        }
    });
    done
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use porcelain_video::Start;

    use super::*;

    struct Fake(bool, Vec<Step>);

    impl Shop for Fake {
        fn has_it(&self) -> bool {
            self.0
        }
        fn size(&self) -> u64 {
            14_800_000
        }
        fn fetch(&self, stop: &AtomicBool, say: &mut dyn FnMut(Step)) {
            for step in &self.1 {
                if stop.load(Ordering::Relaxed) {
                    return say(Step::Failed(Why::Cancelled));
                }
                say(*step);
            }
        }
        fn start(&self) -> Arc<dyn Start> {
            unreachable!()
        }
    }

    fn told(shop: &Fake) -> (bool, String) {
        let mut out = Vec::new();
        let done = get(shop, &AtomicBool::new(false), &mut out);
        (done, String::from_utf8(out).unwrap())
    }

    #[test]
    fn says_how_it_goes() {
        let steps = vec![Step::At(0.), Step::At(0.421), Step::At(0.424), Step::Done];
        let text = "size 14800000\nat 0.00\nat 0.42\ndone\n";
        assert_eq!(told(&Fake(false, steps)), (true, text.into()));
        assert_eq!(told(&Fake(true, Vec::new())), (true, "done\n".into()));
    }

    #[test]
    fn says_why_not() {
        for (why, text) in [
            (Why::NoInternet, "no-internet"),
            (Why::NoSpace, "no-space"),
            (Why::Unfit, "unfit"),
        ] {
            let text = format!("size 14800000\nfailed {text}\n");
            assert_eq!(told(&Fake(false, vec![Step::Failed(why)])), (false, text));
        }
    }

    #[test]
    fn stops_when_nobody_listens() {
        struct Gone;
        impl Write for Gone {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let shop = Fake(false, vec![Step::At(0.), Step::Done]);
        assert!(!get(&shop, &AtomicBool::new(false), &mut Gone));
    }
}
