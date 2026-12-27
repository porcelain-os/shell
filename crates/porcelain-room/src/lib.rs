//! A locked room for a small program that reads a file from the internet, which can be made to harm
//! what reads it. `command` takes away the network and all files but this one, and `lock`, which the
//! program calls itself before it looks at the file, nearly everything it can ask of the system.

mod lock;

use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub use lock::{May, lock};

/// The one next to this program, when that was just built; otherwise the installed one.
pub fn program(name: &str) -> PathBuf {
    let here = std::env::current_exe().ok();
    let near = here.map(|here| here.with_file_name(name));
    let near = near.filter(|near| near.exists());
    near.unwrap_or_else(|| PathBuf::from("/usr/libexec").join(name))
}

/// Starts it with `line` as its input, and the file as its output, which it only reads. `more` can
/// give it further things that it sees. Without a room it isn't started at all.
pub fn command(
    program: &Path,
    line: OwnedFd,
    file: OwnedFd,
    more: impl FnOnce(&mut Command),
) -> Command {
    let mut room = Command::new("/usr/bin/bwrap");
    // Nothing is shared: no network, no other programs. It sees the system's libraries and
    // itself, and ends with the thread that started it.
    room.args(["--unshare-all", "--die-with-parent", "--new-session"])
        .args(["--cap-drop", "ALL", "--clearenv", "--chdir", "/"])
        .args(["--ro-bind", "/usr", "/usr"])
        .args(["--symlink", "usr/lib", "/lib"])
        .args(["--symlink", "usr/lib64", "/lib64"])
        .args(["--ro-bind-try", "/etc/ld.so.cache", "/etc/ld.so.cache"]);
    more(&mut room);
    room.arg("--ro-bind")
        .arg(program)
        .args(["/reader", "--", "/reader"])
        .env_clear()
        .stdin(line)
        .stdout(Stdio::from(file));
    room
}
