//! Where nothing is done, whoever asks.

use std::ffi::{CStr, OsStr};
use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

use porcelain_files_engine::Fault;

/// These aren't files, but ways to talk to Linux.
const NO_FILES: [&str; 3] = ["/proc", "/sys", "/dev"];
/// What the computer starts from. A mistake in there, and it doesn't anymore.
const CLOSED: [&str; 4] = ["/boot", "/efi", "/ostree", "/sysroot"];
/// All that is right in these belongs to the system.
const TOPS: [&str; 2] = ["/", "/var"];

/// The same, wherever they are.
const NO_DISKS: [u32; 12] = [
    0x9fa0,      // proc
    0x6265_6572, // sysfs
    0x6367_7270, // cgroup2
    0x0027_e0eb, // cgroup
    0x1cd1,      // devpts
    0x6462_6720, // debugfs
    0x7472_6163, // tracefs
    0x7363_6673, // securityfs
    0xf97c_ff8c, // selinuxfs
    0x6265_6570, // configfs
    0xcafe_4a11, // bpf
    0xde5e_81e4, // efivarfs
];

static HOMES: OnceLock<Vec<PathBuf>> = OnceLock::new();
/// The numbers of everyone, and of all groups.
static PEOPLE: OnceLock<[Vec<u32>; 2]> = OnceLock::new();

/// Everyone, and their home folders. Before links are turned off, as /home is one.
pub fn load() {
    let mut homes = Vec::new();
    let [mut users, mut groups] = [Vec::new(), Vec::new()];
    // SAFETY: there is only one thread yet, and what is found is copied right away.
    unsafe {
        libc::setpwent();
        loop {
            let one = libc::getpwent();
            if one.is_null() {
                break;
            }
            let home = Path::new(OsStr::from_bytes(CStr::from_ptr((*one).pw_dir).to_bytes()));
            homes.push(fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf()));
            users.push((*one).pw_uid);
        }
        libc::endpwent();
        libc::setgrent();
        while let Some(one) = libc::getgrent().as_ref() {
            groups.push(one.gr_gid);
        }
        libc::endgrent();
    }
    let _ = HOMES.set(homes);
    let _ = PEOPLE.set([users, groups]);
}

/// Someone here has this number, and so has a group.
pub fn known(user: u32, group: u32) -> [bool; 2] {
    let is = |at: usize, id| PEOPLE.get().is_some_and(|all| all[at].contains(&id));
    [is(0, user), is(1, group)]
}

/// A complete path without any detours, on something that is a disk.
pub fn look(path: &Path) -> Result<(), Fault> {
    let mut parts = path.components();
    let whole = parts.next() == Some(Component::RootDir)
        && parts.all(|part| matches!(part, Component::Normal(_)));
    // `components` leaves out what means nothing, like "/./" and a slash at the end.
    if !whole || path.components().collect::<PathBuf>().as_os_str() != path.as_os_str() {
        return Err(Fault::BadName);
    }
    if NO_FILES.iter().any(|folder| path.starts_with(folder)) {
        return Err(Fault::NotAllowed);
    }
    Ok(())
}

/// Something in this folder is going to change, or it is going to be made.
pub fn open(folder: &Path) -> Result<(), Fault> {
    look(folder)?;
    match CLOSED.iter().any(|closed| folder.starts_with(closed)) {
        true => Err(Fault::NotAllowed),
        false => Ok(()),
    }
}

/// The same for one that is there.
pub fn into(folder: &Path) -> Result<(), Fault> {
    open(folder)?;
    let disk = rustix::fs::statfs(folder)?.f_type as u32;
    if NO_DISKS.contains(&disk) {
        return Err(Fault::NotAllowed);
    }
    Ok(())
}

/// This is going to be moved, renamed or deleted, or someone else's.
pub fn whole(path: &Path) -> Result<(), Fault> {
    let folder = path.parent().ok_or(Fault::NotAllowed)?;
    into(folder)?;
    look(path)?;
    let is_home = || {
        HOMES
            .get()
            .is_some_and(|homes| homes.iter().any(|home| home == path))
    };
    if TOPS.iter().any(|top| folder == Path::new(top))
        || CLOSED.iter().any(|closed| path.starts_with(closed))
        || is_home()
    {
        return Err(Fault::NotAllowed);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detours() {
        for path in [
            "",
            "etc",
            "/etc/",
            "/etc/../root",
            "/etc/./hosts",
            "//etc",
            "/..",
            ".",
        ] {
            assert!(
                matches!(look(Path::new(path)), Err(Fault::BadName)),
                "{path}"
            );
        }
        for path in ["/", "/etc", "/var/home/a b/…"] {
            assert!(look(Path::new(path)).is_ok(), "{path}");
        }
        for path in ["/proc/1/root/etc", "/sys", "/dev/sda"] {
            assert!(
                matches!(look(Path::new(path)), Err(Fault::NotAllowed)),
                "{path}"
            );
        }
        // Only the names are alike.
        assert!(look(Path::new("/system")).is_ok());
    }

    #[test]
    fn as_a_whole() {
        for path in [
            "/",
            "/etc",
            "/var",
            "/var/home",
            "/var/lib",
            "/boot/x",
            "/sysroot/ostree",
        ] {
            assert!(whole(Path::new(path)).is_err(), "{path}");
        }
        assert!(whole(Path::new("/etc/hosts")).is_ok());
    }
}
