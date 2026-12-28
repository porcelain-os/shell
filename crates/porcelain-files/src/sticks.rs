//! Sticks, cards and other disks that come and go: what they are called, and what is said about
//! those that don't open or can't be let go.

use std::ffi::OsStr;
use std::io::Write as _;
use std::os::unix::ffi::OsStringExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;

use porcelain_disks::{Disks, State, Trouble, Volume};

use crate::properties::Of;
use crate::words;

/// Who opens them and lets them go. In tests, someone else.
pub trait Keeper: Send + Sync {
    fn mount(&self, volume: &Volume) -> Result<PathBuf, Trouble>;
    fn eject(&self, volume: &Volume) -> Result<(), Trouble>;
    /// The Disks window, with this one shown, or with the question whether to format it.
    fn show_disks(&self, device: Option<&str>, format: bool);
    /// A new window of Files, with this folder or the usual one.
    fn show_folder(&self, folder: Option<&Path>);
    /// What is known about these, in a window of its own.
    fn show_properties(&self, of: Of);
    /// The Terminal, in this folder.
    fn show_terminal(&self, folder: &Path);
    /// Settings, where the wallpaper is.
    fn show_wallpapers(&self);
}

/// UDisks2. Each of these can take long, and has a connection of its own.
pub struct System;

impl Keeper for System {
    fn mount(&self, volume: &Volume) -> Result<PathBuf, Trouble> {
        Disks::connect()?.mount(volume)
    }

    fn eject(&self, volume: &Volume) -> Result<(), Trouble> {
        Disks::connect()?.eject(volume)
    }

    fn show_disks(&self, device: Option<&str>, format: bool) {
        let format = format.then_some("--format");
        start(["--disks"].into_iter().chain(device).chain(format));
    }

    fn show_folder(&self, folder: Option<&Path>) {
        start(folder);
    }

    fn show_properties(&self, of: Of) {
        match of {
            Of::Disk(device) => start(["--properties", &device]),
            Of::Things(paths) => {
                let paths = paths.into_iter().map(PathBuf::into_os_string);
                let names = paths.flat_map(|path| [path.into_vec(), vec![0]].concat());
                start_with(["--properties"], names.collect());
            }
        }
    }

    fn show_terminal(&self, folder: &Path) {
        run(Command::new("foot").arg("-D").arg(folder), Vec::new());
    }

    fn show_wallpapers(&self) {
        run(&mut Command::new("porcelain-settings"), Vec::new());
    }
}

/// Another window, as a program of its own: closing this one doesn't stop what it does.
fn start(args: impl IntoIterator<Item = impl AsRef<OsStr>>) {
    start_with(args, Vec::new());
}

/// The same, with something to read for it.
fn start_with(args: impl IntoIterator<Item = impl AsRef<OsStr>>, input: Vec<u8>) {
    let me = std::env::current_exe().unwrap_or_else(|_| "porcelain-files".into());
    run(Command::new(me).args(args), input);
}

fn run(window: &mut Command, input: Vec<u8>) {
    match window.stdin(Stdio::piped()).spawn() {
        Ok(mut window) => drop(thread::spawn(move || {
            // It closes at the end of this, or the window would wait for more.
            let sent = window.stdin.take().map(|mut to| to.write_all(&input));
            if let Some(Err(err)) = sent {
                log::warn!("the new window didn't listen: {err}");
            }
            window.wait()
        })),
        Err(err) => log::warn!("no new window: {err}"),
    }
}

pub fn place(volume: &Volume) -> Option<&Path> {
    match &volume.state {
        State::Open(path) => Some(path),
        _ => None,
    }
}

/// What people called it. The second of two with the same name has a number, as its folder does.
pub fn name(volume: &Volume) -> String {
    if volume.label.is_empty() {
        return format!("{} disk", words::size(volume.size));
    }
    let folder = place(volume).and_then(Path::file_name);
    let folder = folder.unwrap_or_default().to_string_lossy();
    let number = folder.strip_prefix(&volume.label);
    match number {
        Some(number) if number.parse::<u32>().is_ok() => folder.into_owned(),
        _ => volume.label.clone(),
    }
}

/// "“FIRST” and “SECOND”"
pub fn names<'a>(volumes: impl IntoIterator<Item = &'a Volume>) -> String {
    let quoted = |volume| format!("“{}”", name(volume));
    let names: Vec<_> = volumes.into_iter().map(quoted).collect();
    match &names[..] {
        [] => String::new(),
        [one] => one.clone(),
        [most @ .., last] => format!("{} and {last}", most.join(", ")),
    }
}

/// What went wrong. Where nothing better is known, with the reason that the system gives.
pub fn plain(trouble: &Trouble) -> String {
    let text = match trouble {
        Trouble::InUse(who) => {
            // The name of the program isn't the name of the app.
            let ours = |name: &String| match name.as_str() {
                "porcelain-files" => "Files".into(),
                _ => name.clone(),
            };
            let who: Vec<_> = who.iter().map(ours).collect();
            match &who[..] {
                [] => "Something else is using it.",
                [one] => return format!("{one} is using it."),
                [most @ .., last] => {
                    return format!("{} and {last} are using it.", most.join(", "));
                }
            }
        }
        Trouble::Unknown => "Its format isn't known here.",
        Trouble::Damaged => "It's damaged and needs a repair.",
        Trouble::NotAllowed => "That isn't allowed.",
        Trouble::Gone => "It was taken out.",
        Trouble::Changed => "Something on it changed in the meantime.",
        Trouble::Stopped => "It was stopped.",
        Trouble::ReadOnly => "It's write-protected.",
        Trouble::Name(_) => "It can't have that name.",
        Trouble::Size => "That size isn't possible.",
        Trouble::Full => "More is on it than fits.",
        Trouble::Broken => "It can't be read or written. It may be broken.",
        Trouble::Other(why) if why.is_empty() => "It didn't work.",
        Trouble::Other(why) => return format!("It didn't work: {why}"),
    };
    text.into()
}

/// Why it doesn't open: the title and the text. Nothing for one that is out again, or that someone
/// gave no password for.
pub fn why_closed(name: &str, trouble: &Trouble) -> Option<(String, String)> {
    let text = match trouble {
        Trouble::Gone | Trouble::Stopped => return None,
        Trouble::Unknown => "It's empty, or its format isn't known here.".into(),
        trouble => plain(trouble),
    };
    Some((format!("“{name}” can't be opened"), text))
}

/// It broke off once, like when it was pulled out while something was copied to it.
pub fn needs_repair(volume: &Volume) -> (String, String) {
    let text = "Its files can be read, but nothing can be changed.";
    // Nothing on Linux repairs these as well.
    let windows = if volume.kind == "ntfs" {
        " Windows can repair it."
    } else {
        ""
    };
    (
        format!("“{}” needs a repair", name(volume)),
        format!("{text}{windows}"),
    )
}

/// Why it can't be let go. `names` has the quotes already.
pub fn why_kept(names: &str, trouble: &Trouble) -> Option<(String, String)> {
    let text = match trouble {
        Trouble::Gone => return None,
        Trouble::InUse(who) if who.is_empty() => "Something on it is still open.".into(),
        trouble => plain(trouble),
    };
    Some((format!("Don't take out {names} yet"), text))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stick(label: &str, at: Option<&str>) -> Volume {
        Volume {
            label: label.into(),
            size: 31_000_000_000,
            state: at.map_or(State::Closed, |at| State::Open(at.into())),
            ..Volume::default()
        }
    }

    #[test]
    fn what_they_are_called() {
        assert_eq!(name(&stick("PHOTOS", None)), "PHOTOS");
        assert_eq!(
            name(&stick("PHOTOS", Some("/run/media/u/PHOTOS"))),
            "PHOTOS"
        );
        assert_eq!(
            name(&stick("PHOTOS", Some("/run/media/u/PHOTOS1"))),
            "PHOTOS1"
        );
        // UDisks2 leaves out what folders can't be called.
        assert_eq!(name(&stick("a/b", Some("/run/media/u/a_b"))), "a/b");
        assert_eq!(
            name(&stick("", Some("/run/media/u/A1B2-C3D4"))),
            "31 GB disk"
        );
        let all = [stick("A", None), stick("B", None), stick("C", None)];
        assert_eq!(names(&all[..1]), "“A”");
        assert_eq!(names(&all[..2]), "“A” and “B”");
        assert_eq!(names(&all), "“A”, “B” and “C”");
    }

    #[test]
    fn why_it_stays() {
        let who = |who: &[&str]| {
            let who = who.iter().map(|&one| one.into()).collect();
            why_kept("“A”", &Trouble::InUse(who)).unwrap().1
        };
        assert_eq!(who(&[]), "Something on it is still open.");
        assert_eq!(who(&["vlc"]), "vlc is using it.");
        assert_eq!(who(&["porcelain-files"]), "Files is using it.");
        assert_eq!(who(&["bash", "vlc"]), "bash and vlc are using it.");
        assert_eq!(why_kept("“A”", &Trouble::Gone), None);
        assert_eq!(why_closed("A", &Trouble::Gone), None);
        assert_eq!(why_closed("A", &Trouble::Stopped), None);
        // Nobody may think that it can be taken out.
        assert!(why_kept("“A”", &Trouble::Stopped).is_some());
        let raw = Trouble::Other("bad option".into());
        let says = "It didn't work: bad option";
        assert_eq!(why_closed("A", &raw).unwrap().1, says);
        assert_eq!(why_kept("“A”", &raw).unwrap().1, says);
        assert_eq!(plain(&Trouble::Other(String::new())), "It didn't work.");
    }
}
