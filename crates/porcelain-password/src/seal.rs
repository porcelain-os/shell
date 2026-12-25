//! Keeps the person's other programs out: they can't read this one's memory, and a crash leaves
//! nothing behind.
//!
//! The installed listener also belongs to a group of its own (setgid), which nothing else can have,
//! and the window it starts inherits it. So niri and the window know that it's really them, and the
//! system loads no code into them that isn't theirs.

use std::io;
use std::os::fd::{AsRawFd, BorrowedFd};

/// The first thing both programs do.
pub fn seal() {
    // SAFETY: plain system calls, with values the manual gives.
    let closed = unsafe {
        let none = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        libc::setrlimit(libc::RLIMIT_CORE, &none);
        libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0)
    };
    assert_eq!(closed, 0, "can't close the memory to other programs");
    // Says where it went wrong, never what was in it.
    std::panic::set_hook(Box::new(|info| match info.location() {
        Some(at) => eprintln!("stopped at {}:{}", at.file(), at.line()),
        None => eprintln!("stopped"),
    }));
}

/// Reads files with the person's group again, not our own: only so does the system say which program
/// asks. Who we are for others stays as it is.
pub fn read_as_the_person() {
    // SAFETY: can't fail; it changes only how files are opened.
    unsafe { libc::setfsgid(libc::getgid()) };
}

/// The group that makes this the real thing. `None` for a window that someone else started, and for a
/// build that is only tried out.
fn own_group() -> Option<libc::gid_t> {
    // SAFETY: these can't fail.
    let (group, person) = unsafe { (libc::getegid(), libc::getgid()) };
    (group != person).then_some(group)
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
