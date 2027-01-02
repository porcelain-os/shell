//! Starts an app: in its small Linux, which it can't change, with a home of its own. Of the person's
//! files it sees the folders for them: Documents, Pictures, Music, Videos and Downloads, and disks
//! that are plugged in. Screen, sound, camera, internet and messages are the real ones.
//!
//! This keeps an app's files apart from the system and the person's. It isn't a wall against one
//! that means harm: it can talk to the desktop as any program can.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context as _, bail, ensure};

use crate::running;
use crate::store::{Id, Installed, Person, Store};

/// What we put into the small systems while an app runs.
const ROOM: &str = "/usr/share/porcelain/app-room";

const FOLDERS: [&str; 5] = ["DOCUMENTS", "PICTURES", "MUSIC", "VIDEOS", "DOWNLOAD"];

/// What of the desktop's own variables an app gets to know.
const TOLD: [&str; 7] = [
    "WAYLAND_DISPLAY",
    "DISPLAY",
    "DBUS_SESSION_BUS_ADDRESS",
    "XDG_CURRENT_DESKTOP",
    "XDG_SESSION_TYPE",
    "XDG_RUNTIME_DIR",
    "XDG_ACTIVATION_TOKEN",
];

pub fn run(store: &Store, person: &Person, id: &Id, words: &[OsString]) -> anyhow::Result<()> {
    ensure!(!words.is_empty(), "nothing to start");
    let state = store.load()?;
    let app = state
        .find(id)
        .with_context(|| format!("{id} isn't installed"))?;
    let system = store.system(id.kind).context("it has no system")?;
    let number = system.file_name().context("no name")?.to_string_lossy();
    // Two starts at the same moment are two programs.
    let start = std::process::id();
    let mut service = Command::new("/usr/bin/systemd-run");
    service
        .args(["--user", "--collect", "--quiet", "--expand-environment=no"])
        .arg(format!("--unit={}", unit(id, start)))
        .args(["--slice=app.slice", "--property=ExitType=cgroup"])
        .arg(format!(
            "--property=RuntimeDirectory={}/{}",
            running::NAME,
            running::name(id, &number, start)
        ))
        .arg("--")
        .arg("/usr/bin/bwrap")
        .args(room(store, person, app, &system)?)
        .args(words);
    let done = service
        .stdin(Stdio::null())
        .status()
        .context("no systemd-run")?;
    ensure!(done.success(), "it didn't start");
    Ok(())
}

fn unit(id: &Id, start: u32) -> String {
    format!("{}{}-{start}", running::SERVICE, id.file())
}

/// Closes it, with all that belongs to it. It gets the time to put its things in order.
pub fn quit(id: &Id) -> anyhow::Result<()> {
    let which = format!("{}{}-*.service", running::SERVICE, id.file());
    let done = Command::new("/usr/bin/systemctl")
        .args(["--user", "stop", "--", &which])
        .stdin(Stdio::null())
        .status()
        .context("no systemctl")?;
    ensure!(done.success(), "it didn't stop");
    Ok(())
}

/// Files that are only there while it runs. Other starts of the same app see them too, as that's
/// how many of them find out that they run already.
pub fn passing(id: &Id) -> PathBuf {
    let own = rustix::process::getuid().as_raw();
    PathBuf::from(format!("/tmp/porcelain-{own}-{}", id.file()))
}

/// Anybody can put something into /tmp: it has to be ours.
fn make_passing(id: &Id) -> anyhow::Result<PathBuf> {
    let folder = passing(id);
    match fs::DirBuilder::new().mode(0o700).create(&folder) {
        Err(err) if err.kind() != io::ErrorKind::AlreadyExists => return Err(err.into()),
        _ => {}
    }
    let about = fs::symlink_metadata(&folder)?;
    if !about.is_dir() || about.uid() != rustix::process::getuid().as_raw() {
        bail!("{} is somebody else's", folder.display());
    }
    Ok(folder)
}

/// What bubblewrap is told.
fn room(
    store: &Store,
    person: &Person,
    app: &Installed,
    system: &Path,
) -> anyhow::Result<Vec<OsString>> {
    let id = &app.id;
    let own = store.home(id);
    let fonts = own.join(".local/share/fonts");
    fs::create_dir_all(&fonts)?;
    fs::create_dir_all(own.join(".config/dconf"))?;
    let home = &person.home;
    let mut room = Room::default();
    let runtime = PathBuf::from(format!("/run/user/{}", person.id));

    room.say(["--clearenv", "--die-with-parent"]);
    room.show("--ro-bind", system, "/");
    room.show("--dev-bind", "/dev", "/dev");
    // The real one, not of its own: Chrome looks there whether the one that runs is still alive.
    // And not read-only: Chrome and all that is made from it write there when they lock in their
    // own parts, and don't start if they can't. It lets nobody do more than they can without it.
    room.show("--bind", "/proc", "/proc");
    room.show("--ro-bind", "/sys", "/sys");
    room.say(["--tmpfs", "/run", "--tmpfs", "/var/tmp"]);
    room.show("--bind", &make_passing(id)?, "/tmp");
    room.show("--ro-bind-try", "/tmp/.X11-unix", "/tmp/.X11-unix");
    room.show("--bind", &runtime, &runtime);
    for place in ["/run/dbus", "/run/udev"] {
        room.show("--ro-bind-try", place, place);
    }
    room.show("--bind-try", "/run/media", "/run/media");
    // Of all apps in there it sees only itself. So a link, or a file of another kind, opens in the app
    // that people chose for it, and not in one that happens to share this system.
    let entries = Path::new("/usr/share/applications");
    room.say(["--tmpfs", "/usr/share/applications"]);
    for name in own_entries(app) {
        let its = system.join("usr/share/applications").join(&name);
        if its.symlink_metadata().is_ok_and(|about| about.is_file()) {
            room.show("--ro-bind", its, entries.join(name));
        }
    }
    // Most ask xdg-open. The others look for an app themselves, and find one that asks it.
    let ours = Path::new(ROOM);
    for name in ["porcelain-open.desktop", "mimeinfo.cache"] {
        room.show("--ro-bind-try", ours.join(name), entries.join(name));
    }
    for place in ["usr/bin/xdg-open", "usr/local/bin/xdg-open"] {
        if system.join(place).is_file() {
            room.show(
                "--ro-bind-try",
                ours.join("xdg-open"),
                Path::new("/").join(place),
            );
        }
    }
    for file in ["resolv.conf", "hosts", "hostname", "machine-id", "dconf"] {
        let file = Path::new("/etc").join(file);
        room.show("--ro-bind-try", &file, &file);
    }
    let zones = "/usr/share/zoneinfo";
    room.show("--ro-bind-try", zones, zones);

    room.show("--bind", &own, home);
    room.show(
        "--ro-bind-try",
        "/usr/share/fonts",
        home.join(".local/share/fonts"),
    );
    let config = config(person);
    room.show(
        "--ro-bind-try",
        config.join("dconf"),
        home.join(".config/dconf"),
    );
    let dirs = config.join("user-dirs.dirs");
    room.show("--ro-bind-try", &dirs, home.join(".config/user-dirs.dirs"));
    for folder in folders(person, &fs::read_to_string(dirs).unwrap_or_default()) {
        room.show("--bind-try", &folder, &folder);
    }

    for name in TOLD {
        if let Some(value) = std::env::var_os(name) {
            room.set(name, value);
        }
    }
    room.set("HOME", home);
    room.set("USER", &person.name);
    room.set("LOGNAME", &person.name);
    room.set("SHELL", "/bin/sh");
    room.set(
        "PATH",
        "/usr/local/bin:/usr/bin:/bin:/usr/local/games:/usr/games",
    );
    // The system has only this one. The person's language is a wish on top.
    room.set("LANG", "C.UTF-8");
    if let Some(language) = language() {
        room.set("LANGUAGE", language);
    }
    if let Some(zone) = zone() {
        room.set("TZ", zone);
    }
    // GTK's windows for files are the desktop's, and windows are Wayland's own.
    room.set("GTK_USE_PORTAL", "1");
    room.set("ELECTRON_OZONE_PLATFORM_HINT", "auto");
    room.say(["--chdir"]);
    room.0.push(home.into());
    room.say(["--"]);
    Ok(room.0)
}

/// What its entries are called in its own system: among the person's, some have a longer name.
fn own_entries(app: &Installed) -> Vec<String> {
    let longer = format!("{}.", app.id.file());
    let names = app
        .files
        .iter()
        .filter_map(|file| file.file_name()?.to_str());
    let entries = names.filter(|name| name.ends_with(".desktop"));
    entries
        .map(|name| name.strip_prefix(&longer).unwrap_or(name).to_owned())
        .collect()
}

#[derive(Default)]
struct Room(Vec<OsString>);

impl Room {
    fn say<const N: usize>(&mut self, words: [&str; N]) {
        self.0.extend(words.map(OsString::from));
    }

    fn show(&mut self, how: &str, what: impl AsRef<Path>, place: impl AsRef<Path>) {
        let paths = [what.as_ref(), place.as_ref()].map(OsString::from);
        self.0.push(how.into());
        self.0.extend(paths);
    }

    fn set(&mut self, name: &str, value: impl Into<OsString>) {
        self.say(["--setenv", name]);
        self.0.push(value.into());
    }
}

fn config(person: &Person) -> PathBuf {
    let set = std::env::var_os("XDG_CONFIG_HOME").filter(|folder| !folder.is_empty());
    set.map_or_else(|| person.home.join(".config"), PathBuf::from)
}

/// The person's folders for files, by what user-dirs.dirs says. Never the whole home, which it
/// says when there is no such folder.
fn folders(person: &Person, dirs: &str) -> Vec<PathBuf> {
    let usual = ["Documents", "Pictures", "Music", "Videos", "Downloads"];
    let all = FOLDERS.iter().zip(usual).map(|(name, usual)| {
        let key = format!("XDG_{name}_DIR=");
        let said = dirs.lines().find_map(|line| line.trim().strip_prefix(&key));
        let said = said.map(|value| value.trim_matches('"'));
        match said.map(|value| (value, value.strip_prefix("$HOME"))) {
            Some((_, Some(inside))) => person.home.join(inside.trim_start_matches('/')),
            Some((whole, None)) => PathBuf::from(whole),
            None => person.home.join(usual),
        }
    });
    let own = |folder: &PathBuf| {
        folder.is_absolute()
            && !person.home.starts_with(folder)
            && !person.real_home.starts_with(folder)
            && folder.components().all(|part| part.as_os_str() != "..")
            // What is hidden in there isn't for others: keys, passwords and settings.
            && !folder.components().any(|part| part.as_os_str().to_string_lossy().starts_with('.'))
    };
    all.filter(own).collect()
}

/// "cs_CZ.UTF-8" as "cs_CZ:cs".
fn language() -> Option<String> {
    let set = |name| std::env::var(name).ok().filter(|value| !value.is_empty());
    if let Some(list) = set("LANGUAGE") {
        return Some(list);
    }
    let value = set("LC_ALL")
        .or_else(|| set("LC_MESSAGES"))
        .or_else(|| set("LANG"))?;
    let whole = value.split(['.', '@']).next()?;
    if matches!(whole, "C" | "POSIX") {
        return None;
    }
    Some(match whole.split_once('_') {
        Some((short, _)) => format!("{whole}:{short}"),
        None => whole.to_owned(),
    })
}

fn zone() -> Option<String> {
    let place = fs::read_link("/etc/localtime").ok()?;
    let (_, zone) = place.to_str()?.split_once("zoneinfo/")?;
    Some(zone.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_sees_its_own_entries() {
        let app = Installed {
            id: Id::read("debian/discord").unwrap(),
            name: "Discord".into(),
            version: "1".into(),
            bytes: 0,
            files: [
                "/home/anna/.local/share/applications/debian.discord.discord.desktop",
                "/home/anna/.local/share/applications/discord-links.desktop",
                "/home/anna/.local/share/porcelain-apps/pictures/discord.png",
            ]
            .map(PathBuf::from)
            .to_vec(),
            opens: None,
            newest: String::new(),
        };
        assert_eq!(
            own_entries(&app),
            ["discord.desktop", "discord-links.desktop"]
        );
    }

    #[test]
    fn only_folders_for_files_are_shown() {
        let person = Person {
            name: "anna".into(),
            id: 1000,
            group: 1000,
            home: "/home/anna".into(),
            real_home: "/var/home/anna".into(),
        };
        let dirs = "XDG_DOCUMENTS_DIR=\"$HOME/Dokumenty\"\nXDG_PICTURES_DIR=\"$HOME/\"\nXDG_MUSIC_DIR=\"/data/music\"\nXDG_VIDEOS_DIR=\"$HOME/.ssh\"\n";
        let shown = folders(&person, dirs);
        let is = [
            "/home/anna/Dokumenty",
            "/data/music",
            "/home/anna/Downloads",
        ];
        assert_eq!(shown, is.map(PathBuf::from));
    }
}
