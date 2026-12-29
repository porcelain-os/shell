//! Runs programs in the small Linux that apps live in. No rights over the real system are needed:
//! Linux gives everyone a range of numbers for users of their own, and "root" in there is one of
//! them. The person keeps their own number.

use std::fs;
use std::io;
use std::os::fd::{AsRawFd as _, OwnedFd, RawFd};
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{Context as _, ensure};
use rustix::io::FdFlags;

use crate::store::Person;

/// So many users there are in a Linux.
const USERS: u32 = 65536;

/// The numbers of those users, for the programs that are started with it.
pub struct Space {
    users: OwnedFd,
}

/// Where a person's range starts.
fn range(file: &str, person: &Person) -> anyhow::Result<u32> {
    let text = fs::read_to_string(file).with_context(|| format!("can't read {file}"))?;
    let found = text.lines().find_map(|line| {
        let mut parts = line.split(':');
        let who = parts.next()?;
        let mine = who == person.name || who == person.id.to_string();
        let start = parts.next()?.parse().ok()?;
        let count: u32 = parts.next()?.trim().parse().ok()?;
        (mine && count >= USERS - 1).then_some(start)
    });
    found.with_context(|| format!("{file} has no numbers for {}", person.name))
}

impl Space {
    pub fn new(person: &Person) -> anyhow::Result<Self> {
        let mut first = Command::new("/usr/bin/cat");
        first
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::null());
        // SAFETY: one system call between fork and exec.
        unsafe {
            first.pre_exec(|| match libc::unshare(libc::CLONE_NEWUSER) {
                0 => Ok(()),
                _ => Err(io::Error::last_os_error()),
            });
        }
        // It only waits, until its input is closed at the end of this function.
        let mut first = first.spawn().context("no users of our own")?;
        let made = Self::fill(first.id(), person);
        drop(first.stdin.take());
        let _ = first.wait();
        made
    }

    fn fill(process: u32, person: &Person) -> anyhow::Result<Self> {
        let maps = [
            ("/usr/bin/newuidmap", "/etc/subuid", person.id),
            ("/usr/bin/newgidmap", "/etc/subgid", person.group),
        ];
        for (tool, file, own) in maps {
            let start = range(file, person)?;
            ensure!((1..USERS).contains(&own), "an odd number: {own}");
            let mut parts = vec![(0, start, own), (own, own, 1)];
            if own + 1 < USERS {
                parts.push((own + 1, start + own, USERS - own - 1));
            }
            let numbers = parts.into_iter().flat_map(|(inside, outside, count)| {
                [inside, outside, count].map(|number| number.to_string())
            });
            let done = Command::new(tool)
                .arg(process.to_string())
                .args(numbers)
                .output();
            let done = done.with_context(|| format!("no {tool}"))?;
            let said = String::from_utf8_lossy(&done.stderr);
            ensure!(done.status.success(), "{tool}: {}", said.trim());
        }
        let users = fs::File::open(format!("/proc/{process}/ns/user"))?;
        Ok(Self {
            users: users.into(),
        })
    }

    /// One of the real system's programs, as "root" over the files of the small one.
    pub fn root(&self, program: &str) -> Command {
        let mut command = Command::new(program);
        let users = self.users.as_raw_fd();
        // SAFETY: only system calls between fork and exec. The descriptor is open: whoever starts
        // the command holds the space.
        unsafe {
            command.pre_exec(move || {
                let fine = libc::setns(users, libc::CLONE_NEWUSER) == 0
                    && libc::setgroups(0, std::ptr::null()) == 0
                    && libc::setresgid(0, 0, 0) == 0
                    && libc::setresuid(0, 0, 0) == 0;
                if fine {
                    Ok(())
                } else {
                    Err(io::Error::last_os_error())
                }
            });
        }
        ends_with_us(&mut command);
        command
    }

    /// Starts in the small system at `/`. Everything else is up to the caller.
    pub fn inside(&self) -> Command {
        let mut command = Command::new("/usr/bin/bwrap");
        let users = self.users.as_raw_fd();
        command.arg("--userns").arg(users.to_string());
        // SAFETY: one system call between fork and exec.
        unsafe {
            command.pre_exec(move || pass_on(users));
        }
        command
    }

    /// For changing it: "root" in there, with no way to the person's files.
    pub fn changing(&self, system: &Path) -> Command {
        let mut command = self.inside();
        command
            .args([
                "--die-with-parent",
                "--unshare-pid",
                "--unshare-ipc",
                "--clearenv",
            ])
            .args(["--uid", "0", "--gid", "0", "--cap-add", "ALL"])
            .arg("--bind")
            .arg(system)
            .arg("/")
            .args(["--proc", "/proc", "--dev", "/dev", "--tmpfs", "/run"])
            .args(["--perms", "1777", "--tmpfs", "/tmp"])
            .args(["--ro-bind", "/etc/resolv.conf", "/etc/resolv.conf"]);
        let env = [
            (
                "PATH",
                "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
            ),
            ("HOME", "/root"),
            ("LC_ALL", "C.UTF-8"),
            ("DEBIAN_FRONTEND", "noninteractive"),
            // There is no systemd in here that could start anything: `systemctl` knows then.
            ("SYSTEMD_OFFLINE", "1"),
        ];
        for (name, value) in env {
            command.args(["--setenv", name, value]);
        }
        command
    }
}

/// Lets a program that is started have this file, too.
fn pass_on(fd: RawFd) -> io::Result<()> {
    // SAFETY: it is open: the caller holds it until the program runs.
    let fd = unsafe { std::os::fd::BorrowedFd::borrow_raw(fd) };
    Ok(rustix::io::fcntl_setfd(fd, FdFlags::empty())?)
}

/// It is told to stop when this program ends, however that ends.
pub fn ends_with_us(command: &mut Command) {
    // SAFETY: one system call between fork and exec.
    unsafe {
        command.pre_exec(
            || match libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) {
                0 => Ok(()),
                _ => Err(io::Error::last_os_error()),
            },
        );
    }
}
