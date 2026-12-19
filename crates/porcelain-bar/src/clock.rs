//! The clock: a timer that fires at the start of every minute.
//!
//! It is a real-time timerfd armed for the next whole minute, so the bar wakes once a minute
//! and never polls. `CANCEL_ON_SET` wakes it early when the system clock jumps (time sync,
//! a manual change, resume from suspend), so the time shown is never stale.

use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};

use rustix::time::{
    ClockId, Itimerspec, TimerfdClockId, TimerfdFlags, TimerfdTimerFlags, Timespec, timerfd_create,
    timerfd_settime,
};

pub struct MinuteTimer {
    fd: OwnedFd,
}

impl MinuteTimer {
    pub fn new() -> io::Result<Self> {
        let fd = timerfd_create(
            TimerfdClockId::Realtime,
            TimerfdFlags::CLOEXEC | TimerfdFlags::NONBLOCK,
        )?;
        let timer = Self { fd };
        timer.arm()?;
        Ok(timer)
    }

    /// Arms the timer for the start of the next minute.
    fn arm(&self) -> io::Result<()> {
        let now = rustix::time::clock_gettime(ClockId::Realtime);
        let spec = Itimerspec {
            it_interval: Timespec {
                tv_sec: 0,
                tv_nsec: 0,
            },
            it_value: Timespec {
                tv_sec: next_minute(now.tv_sec),
                tv_nsec: 0,
            },
        };
        timerfd_settime(
            &self.fd,
            TimerfdTimerFlags::ABSTIME | TimerfdTimerFlags::CANCEL_ON_SET,
            &spec,
        )?;
        Ok(())
    }

    /// Call when the fd is readable: the minute changed or the clock jumped.
    pub fn fired(&self) -> io::Result<()> {
        let mut buf = [0u8; 8];
        // ECANCELED means the clock was set; either way, re-arm from the new time.
        let _ = rustix::io::read(&self.fd, &mut buf);
        self.arm()
    }
}

impl AsFd for MinuteTimer {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }
}

/// The Unix time of the next whole minute after `secs`.
fn next_minute(secs: i64) -> i64 {
    secs - secs.rem_euclid(60) + 60
}

/// The date and time as the bar shows them, e.g. ("Tue 9 Dec", "13:41").
pub fn now() -> (String, String) {
    let now = chrono::Local::now();
    (
        now.format("%a %-d %b").to_string(),
        now.format("%H:%M").to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_minute_is_aligned_and_ahead() {
        assert_eq!(next_minute(0), 60);
        assert_eq!(next_minute(59), 60);
        assert_eq!(next_minute(60), 120);
        assert_eq!(next_minute(1_797_000_061), 1_797_000_120);
    }

    #[test]
    fn date_format_matches_the_deck() {
        use chrono::TimeZone;
        let t = chrono::Utc
            .with_ymd_and_hms(2026, 12, 8, 13, 41, 0)
            .unwrap();
        assert_eq!(t.format("%a %-d %b").to_string(), "Tue 8 Dec");
        assert_eq!(t.format("%H:%M").to_string(), "13:41");
    }
}
