//! The clock on the wall: local times as moments, and a timer that also wakes when the clock is
//! set. The kernel keeps counting while the computer sleeps, so a moment that passed meanwhile
//! wakes the daemon right after.

use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use porcelain_ui::config::{TimeOfDay, Watcher};
use rustix::time::{
    Itimerspec, TimerfdClockId, TimerfdFlags, TimerfdTimerFlags, Timespec, timerfd_create,
    timerfd_settime,
};

/// Seconds since 1970.
pub type Moment = i64;

pub fn now() -> Moment {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() as Moment)
}

/// When the clock shows `time`, `days` after the local day that `moment` is on. A time that a
/// change to summer time skips is moved on by the hour that is missing.
pub fn local(moment: Moment, days: i32, time: TimeOfDay) -> Moment {
    // SAFETY: `tm` is plain numbers and a pointer that may be null; both calls only read and
    // write the values passed to them, and nothing else in this process changes the time zone.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&(moment as libc::time_t), &mut tm).is_null() {
            return moment;
        }
        tm.tm_mday += days;
        tm.tm_hour = time.hour().into();
        tm.tm_min = time.minute().into();
        tm.tm_sec = 0;
        // Whether it's summer time then is for the C library to find out.
        tm.tm_isdst = -1;
        libc::mktime(&mut tm) as Moment
    }
}

unsafe extern "C" {
    /// Reads the time zone again if it was changed (`man tzset`).
    safe fn tzset();
}

/// Wakes at a moment, when the clock is set, and when the time zone changes.
pub struct Alarm {
    timer: OwnedFd,
    /// The folder with `localtime`, the link to the time zone.
    zone: Option<Watcher>,
    set: Option<Moment>,
}

impl Alarm {
    pub fn new() -> io::Result<Self> {
        let timer = timerfd_create(
            TimerfdClockId::Realtime,
            TimerfdFlags::CLOEXEC | TimerfdFlags::NONBLOCK,
        )?;
        Ok(Self {
            timer,
            zone: None,
            set: None,
        })
    }

    /// Wakes at `moment`; with `None`, not at all.
    pub fn set(&mut self, moment: Option<Moment>) -> io::Result<()> {
        if moment.is_some() && self.zone.is_none() {
            self.zone = Some(Watcher::of(Path::new("/etc"))?);
            tzset();
        } else if moment.is_none() {
            self.zone = None;
        }
        if self.set == moment {
            return Ok(());
        }
        let at = |tv_sec| Timespec { tv_sec, tv_nsec: 0 };
        timerfd_settime(
            &self.timer,
            TimerfdTimerFlags::ABSTIME | TimerfdTimerFlags::CANCEL_ON_SET,
            &Itimerspec {
                it_interval: at(0),
                // Zero turns it off.
                it_value: at(moment.unwrap_or(0)),
            },
        )?;
        self.set = moment;
        Ok(())
    }

    pub fn fds(&self) -> impl Iterator<Item = BorrowedFd<'_>> {
        std::iter::once(self.timer.as_fd()).chain(self.zone.as_ref().map(AsFd::as_fd))
    }

    /// After waking: what was waited for is over, and the time zone may be another one.
    pub fn drain(&mut self) {
        // An error means that the clock was set, which is as good a reason to look again.
        let mut count = [0; 8];
        if rustix::io::read(&self.timer, &mut count) != Err(rustix::io::Errno::AGAIN) {
            self.set = None;
        }
        if let Some(zone) = &self.zone {
            zone.drain();
            tzset();
        }
    }
}
