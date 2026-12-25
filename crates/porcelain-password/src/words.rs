//! What the window says. For what Porcelain does itself it's in our words, chosen by what polkit
//! says is about to happen; a program can't bring its own. For everything else it's polkit's own
//! sentence.

use std::collections::HashMap;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Words {
    pub title: String,
    /// The program that asks, unless the title says it.
    pub asker: String,
    /// One more sentence, where something has to be known before saying yes.
    pub text: String,
    pub button: String,
}

/// Files' sudo mode. It's only asked for once, so whoever sees it hasn't been told yet.
const SUDO_MODE: &str = "org.porcelain.files.allow";

/// What the system says before Lockdown is turned off. polkit doesn't tell us the service's name or
/// what is to happen to it in any other way. In another language it stays the system's sentence.
const LOCKDOWN_OFF: &str = "to stop 'porcelain-lockdown.service'";

/// `message` is polkit's own sentence. It comes from the service that the action belongs to; no
/// other program can bring its own. `details` are polkit's, about who asks.
pub fn words(action: &str, message: &str, details: &HashMap<String, String>) -> Words {
    let detail = |name: &str| details.get(name).map(String::as_str);
    let (title, button, text) = match action {
        SUDO_MODE => {
            return Words {
                title: "Turn on sudo mode in Files".into(),
                asker: String::new(),
                text: "Other programs you run could then change the system, too.".into(),
                button: "Turn on".into(),
            };
        }
        "org.freedesktop.systemd1.manage-units" if message.contains(LOCKDOWN_OFF) => {
            ("Turn off Lockdown", "Turn off", "")
        }
        _ => (message.trim(), "Allow", ""),
    };
    Words {
        title: title.into(),
        asker: detail("polkit.subject-pid")
            .and_then(|number| number.parse().ok())
            .map(asker)
            .unwrap_or_default(),
        text: text.into(),
        button: button.into(),
    }
}

/// What the program with this number is called.
fn asker(number: u32) -> String {
    let place = PathBuf::from(format!("/proc/{number}"));
    let Ok(program) = std::fs::read_link(place.join("exe")) else {
        // Not one of the person's own, or one that hides. The system's say their name.
        return match std::fs::read_to_string(place.join("status")) {
            Ok(status) if is_systems(&status) => std::fs::read_to_string(place.join("comm"))
                .map(|name| name.trim().to_owned())
                .unwrap_or_default(),
            _ => UNKNOWN.into(),
        };
    };
    // A program can put itself in the place of another where only it sees that.
    let file = |path: &Path| {
        std::fs::metadata(path)
            .map(|file| (file.dev(), file.ino()))
            .ok()
    };
    if file(&place.join("exe")).is_none_or(|it| file(&program) != Some(it)) {
        return UNKNOWN.into();
    }
    name(&program)
}

const UNKNOWN: &str = "Unknown program";

/// Whether all of a process's four users are root.
fn is_systems(status: &str) -> bool {
    status
        .lines()
        .find_map(|line| line.strip_prefix("Uid:"))
        .is_some_and(|users| users.split_whitespace().all(|user| user == "0"))
}

/// Only what came with the system goes by its name: anything else could call itself Files, so it's
/// shown with its place.
fn name(program: &Path) -> String {
    let known = match program.to_str() {
        Some("/usr/bin/porcelain-files") => "Files",
        Some("/usr/bin/porcelain-settings") => "Settings",
        Some("/usr/bin/foot") => "Terminal",
        _ => "",
    };
    if !known.is_empty() {
        return known.to_owned();
    }
    match program.file_name() {
        Some(file) if program.starts_with("/usr") && !program.starts_with("/usr/local") => {
            file.to_string_lossy().into_owned()
        }
        _ => short(program).to_string_lossy().into_owned(),
    }
}

/// `~` for the person's own folder.
fn short(program: &Path) -> PathBuf {
    match std::env::home_dir().map(|home| program.strip_prefix(home).map(Path::to_owned)) {
        Some(Ok(rest)) => Path::new("~").join(rest),
        _ => program.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(action: &str, message: &str) -> Words {
        words(action, message, &HashMap::new())
    }

    #[test]
    fn says_what_porcelain_does_in_our_words() {
        let units = "org.freedesktop.systemd1.manage-units";
        let off = ask(
            units,
            "Authentication is required to stop 'porcelain-lockdown.service'.",
        );
        assert_eq!(off.title, "Turn off Lockdown");
        assert_eq!(off.button, "Turn off");
        for (action, message) in [
            (units, "Authentication is required to stop 'sshd.service'."),
            (
                units,
                "Authentication is required to restart 'porcelain-lockdown.service'.",
            ),
            (
                "org.example.stop",
                "Authentication is required to stop 'porcelain-lockdown.service'.",
            ),
        ] {
            let other = ask(action, message);
            assert_eq!(other.title, message);
            assert_eq!(other.button, "Allow");
            assert_eq!(other.text, "");
        }
        assert_ne!(ask(SUDO_MODE, "Anything").text, "");
    }

    #[test]
    fn a_program_cant_pass_for_another() {
        assert_eq!(name(Path::new("/usr/bin/porcelain-files")), "Files");
        assert_eq!(name(Path::new("/usr/bin/gnome-disks")), "gnome-disks");
        assert_eq!(
            name(Path::new("/usr/local/bin/porcelain-files")),
            "/usr/local/bin/porcelain-files"
        );
        assert_eq!(name(Path::new("/tmp/Files")), "/tmp/Files");
        let home = std::env::home_dir().unwrap();
        assert_eq!(name(&home.join("Downloads/setup")), "~/Downloads/setup");
    }

    #[test]
    fn only_the_systems_programs_are_believed() {
        assert!(is_systems("Name:\tudisksd\nUid:\t0\t0\t0\t0\nGid:\t0\n"));
        assert!(!is_systems("Name:\tFiles\nUid:\t1000\t0\t0\t0\n"));
        assert!(!is_systems(""));
    }

    #[test]
    fn finds_the_asker() {
        let me = std::process::id().to_string();
        let details = HashMap::from([("polkit.subject-pid".to_owned(), me)]);
        let asked = words("x", "", &details);
        assert!(asked.asker.contains("porcelain_password"), "{asked:?}");
        assert_eq!(ask("x", "").asker, "");
        assert_eq!(asker(u32::MAX), UNKNOWN);
    }
}
