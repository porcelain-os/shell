//! Gives up all that isn't needed, before anything of what Files said is looked at.

use std::io;

use rustix::fs::CWD;
use rustix::mount::{MountPropagationFlags, mount_change};
use rustix::thread::{
    CapabilitySet, CapabilitySets, UnshareFlags, remove_capability_from_bounding_set,
    set_capabilities, set_no_new_privs, unshare_unsafe,
};

/// What the kernel calls it. `libc` doesn't have it for every system.
#[repr(C)]
#[derive(Default)]
struct MountAttr {
    set: u64,
    clear: u64,
    propagation: u64,
    userns_fd: u64,
}
const NO_LINKS: u64 = 0x0020_0000;
const ALL_IN_IT: libc::c_int = 0x8000;

pub fn lock() -> io::Result<()> {
    // Mounts of our own, which others don't see. New ones of theirs still show up.
    // SAFETY: nothing here has any idea of the mounts yet.
    unsafe { unshare_unsafe(UnshareFlags::NEWNS)? };
    mount_change(
        "/",
        MountPropagationFlags::DOWNSTREAM | MountPropagationFlags::REC,
    )?;
    // On these, Linux follows no link in any path. A link can still be made, moved, read and removed.
    links(c"/", false)?;
    // Our own things in there are links, too. No path that Files gives may lead in.
    links(c"/proc", true)?;

    let keeps = CapabilitySet::CHOWN
        | CapabilitySet::DAC_OVERRIDE
        | CapabilitySet::DAC_READ_SEARCH
        | CapabilitySet::FOWNER
        // A folder keeps that what is made in it gets its group. Linux would take that away.
        | CapabilitySet::FSETID
        | CapabilitySet::LEASE;
    for one in CapabilitySet::all().difference(keeps).iter() {
        // This Linux may not know all of them.
        let _ = remove_capability_from_bounding_set(one);
    }
    set_no_new_privs(true)?;
    set_capabilities(
        None,
        CapabilitySets {
            effective: keeps,
            permitted: keeps,
            inheritable: CapabilitySet::empty(),
        },
    )?;
    Ok(())
}

fn links(at: &std::ffi::CStr, follow: bool) -> io::Result<()> {
    use std::os::fd::AsRawFd as _;
    let attr = MountAttr {
        set: if follow { 0 } else { NO_LINKS },
        clear: if follow { NO_LINKS } else { 0 },
        ..MountAttr::default()
    };
    // SAFETY: a path that ends, and a struct of the size that is given.
    let done = unsafe {
        libc::syscall(
            libc::SYS_mount_setattr,
            CWD.as_raw_fd(),
            at.as_ptr(),
            ALL_IN_IT,
            &attr,
            size_of::<MountAttr>(),
        )
    };
    if done == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}
