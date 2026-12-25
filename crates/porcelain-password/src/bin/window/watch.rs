//! Ends the window when it hangs, so that it can't keep the keyboard. The system does it: it only has
//! to be told before each piece of work, and after it. At rest nothing is set, so nothing wakes up.

use std::io;

use calloop::{EventIterator, EventSource, Poll, PostAction, Readiness, Token, TokenFactory};

/// How long one piece of work may take, in seconds.
pub const WORK: u32 = 10;
/// The same for the start, when nothing is in memory yet.
pub const START: u32 = 30;

/// From now on, the window has this long. 0 is for ever.
pub fn within(seconds: u32) {
    // SAFETY: can't fail. Nobody handles the signal, so it ends the program.
    unsafe { libc::alarm(seconds) };
}

/// Belongs into the event loop.
pub struct Watch(pub u32);

impl EventSource for Watch {
    type Event = ();
    type Metadata = ();
    type Ret = ();
    type Error = io::Error;

    const NEEDS_EXTRA_LIFECYCLE_EVENTS: bool = true;

    fn before_sleep(&mut self) -> calloop::Result<Option<(Readiness, Token)>> {
        within(0);
        Ok(None)
    }

    fn before_handle_events(&mut self, _: EventIterator<'_>) {
        within(self.0);
    }

    fn process_events<F: FnMut((), &mut ())>(
        &mut self,
        _: Readiness,
        _: Token,
        _: F,
    ) -> io::Result<PostAction> {
        Ok(PostAction::Continue)
    }

    fn register(&mut self, _: &mut Poll, _: &mut TokenFactory) -> calloop::Result<()> {
        Ok(())
    }

    fn reregister(&mut self, _: &mut Poll, _: &mut TokenFactory) -> calloop::Result<()> {
        Ok(())
    }

    fn unregister(&mut self, _: &mut Poll) -> calloop::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{Duration, Instant};

    use calloop::EventLoop;
    use calloop::timer::{TimeoutAction, Timer};

    use super::*;

    static ENDED: AtomicU32 = AtomicU32::new(0);

    extern "C" fn ended(_: libc::c_int) {
        ENDED.fetch_add(1, Ordering::SeqCst);
    }

    #[test]
    fn only_a_hang_ends_it() {
        let handler = ended as extern "C" fn(libc::c_int);
        // SAFETY: the handler only counts.
        unsafe { libc::signal(libc::SIGALRM, handler as libc::sighandler_t) };
        let mut events: EventLoop<()> = EventLoop::try_new().unwrap();
        events
            .handle()
            .insert_source(Watch(1), |_, _, _| {})
            .unwrap();
        // Waiting for longer than that is fine.
        events
            .dispatch(Duration::from_millis(1500), &mut ())
            .unwrap();
        within(0);
        assert_eq!(ENDED.load(Ordering::SeqCst), 0);
        events
            .handle()
            .insert_source(Timer::immediate(), |_, _, _| {
                let start = Instant::now();
                while start.elapsed() < Duration::from_millis(1500) {}
                TimeoutAction::Drop
            })
            .unwrap();
        events.dispatch(Duration::from_secs(1), &mut ()).unwrap();
        assert_eq!(ENDED.load(Ordering::SeqCst), 1);
    }
}
