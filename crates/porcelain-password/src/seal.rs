//! Keeps the person's other programs out: they can't read this one's memory, a crash leaves nothing
//! behind, and nothing that whoever started it left lying around counts.
//!
//! The installed listener also belongs to a group of its own (setgid), which nothing else can have,
//! and the window it starts inherits it. So niri and the window know that it's really them, and the
//! system loads no code into them that isn't theirs.

use std::ffi::OsStr;
use std::io;
use std::os::fd::{AsRawFd, BorrowedFd};
use std::os::unix::ffi::OsStrExt as _;

/// All that counts of the environment: which desktop it is, and the language. Everything else
/// could come from anyone, and tell a library to load or read something else.
pub const KEPT: [&str; 4] = ["WAYLAND_DISPLAY", "LANG", "LC_ALL", "LC_CTYPE"];

/// The first thing both programs do, before there is a second thread.
pub fn seal() {
    // Says where it went wrong, never what was in it.
    std::panic::set_hook(Box::new(|info| match info.location() {
        Some(at) => eprintln!("stopped at {}:{}", at.file(), at.line()),
        None => eprintln!("stopped"),
    }));
    close_memory();
    let strangers: Vec<_> = std::env::vars_os()
        .filter(|(name, value)| !(KEPT.iter().any(|kept| name == kept) && plain(value)))
        .map(|(name, _)| name)
        .collect();
    for name in strangers {
        // SAFETY: there is only this thread.
        unsafe { std::env::remove_var(name) };
    }
    std::env::set_current_dir("/").expect("there is always a /");
    // SAFETY: plain system calls. Nothing here has opened a file yet, so none of ours is closed.
    unsafe {
        libc::umask(0o077);
        libc::alarm(0);
        libc::close_range(3, libc::c_uint::MAX, 0);
        let mut none: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut none);
        libc::sigprocmask(libc::SIG_SETMASK, &none, std::ptr::null_mut());
        for signal in 1..=libc::SIGRTMAX() {
            let mut now: libc::sigaction = std::mem::zeroed();
            // Rust itself ignores SIGPIPE.
            if signal != libc::SIGPIPE
                && libc::sigaction(signal, std::ptr::null(), &mut now) == 0
                && now.sa_sigaction == libc::SIG_IGN
            {
                libc::signal(signal, libc::SIG_DFL);
            }
        }
    }
}

/// A name, not a place.
fn plain(value: &OsStr) -> bool {
    let value = value.as_bytes();
    !value.is_empty()
        && value.len() < 64
        && value[0] != b'.'
        && value
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.@".contains(b))
}

/// The system opens it again whenever a program's group changes, so it's also done after that.
fn close_memory() {
    // SAFETY: plain system calls, with values the manual gives.
    let closed = unsafe {
        let none = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        libc::setrlimit(libc::RLIMIT_CORE, &none);
        libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0);
        libc::prctl(libc::PR_GET_DUMPABLE, 0, 0, 0, 0)
    };
    assert_eq!(closed, 0, "can't close the memory to other programs");
}

/// Reads files with the person's group again, not our own: only so does the system say which program
/// asks. Who we are for others stays as it is.
pub fn read_as_the_person() {
    // SAFETY: can't fail; it changes only how files are opened.
    unsafe { libc::setfsgid(libc::getgid()) };
    close_memory();
}

/// Gives the group back for good. niri looked at it when the window connected, and nothing later
/// needs it, least of all what the window starts.
pub fn leave_the_group() -> io::Result<()> {
    // SAFETY: plain system calls.
    let result = unsafe {
        let person = libc::getgid();
        libc::setresgid(person, person, person)
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    close_memory();
    Ok(())
}

/// The group that makes this the real thing. `None` for a window that someone else started, and for a
/// build that is only tried out.
fn own_group() -> Option<libc::gid_t> {
    // SAFETY: these can't fail.
    let (group, person) = unsafe { (libc::getegid(), libc::getgid()) };
    (group != person).then_some(group)
}

/// Whether the session started this listener. One that is started by hand has nothing to do: there
/// is one already, and polkit takes only one.
pub fn is_the_service() -> bool {
    own_group().is_none()
        || std::fs::read_to_string("/proc/self/cgroup")
            .is_ok_and(|place| place.trim_end().ends_with("/porcelain-password.service"))
}

/// Whether the listener made the other end of `socket`. A debug build without the group takes
/// everyone's word, so that it can be tried out.
pub fn is_ours(socket: BorrowedFd) -> io::Result<bool> {
    let Some(group) = own_group() else {
        return Ok(cfg!(debug_assertions));
    };
    let mut peer = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut size = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: `peer` is as big as `size` says.
    let result = unsafe {
        libc::getsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut peer).cast(),
            &mut size,
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: can't fail.
    Ok(peer.gid == group && peer.uid == unsafe { libc::getuid() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_names_are_kept() {
        for good in ["wayland-1", "cs_CZ.UTF-8", "ca_ES@valencia"] {
            assert!(plain(OsStr::new(good)), "{good}");
        }
        for bad in ["", "/tmp/wayland", "../wayland-1", ".hidden", "a b", "a\n"] {
            assert!(!plain(OsStr::new(bad)), "{bad:?}");
        }
        assert!(!plain(OsStr::new(&"a".repeat(64))));
    }
}
