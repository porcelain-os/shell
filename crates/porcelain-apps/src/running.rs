//! Which apps run right now. Each start has a folder that systemd makes and takes away again, so
//! nobody has to look around for programs: it's enough to watch where those folders are.

use std::fs;
use std::path::PathBuf;

use crate::reader::Kind;
use crate::store::Id;

/// Where the folders are, inside of the person's folder for running programs.
pub const NAME: &str = "porcelain-apps";

pub fn folder() -> Option<PathBuf> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").filter(|folder| !folder.is_empty())?;
    Some(PathBuf::from(runtime).join(NAME))
}

/// "debian.discord.4.8f2a": which app, in which system, and a number of its own.
pub fn name(id: &Id, system: &str, number: u32) -> String {
    format!("{}.{system}.{number:x}", id.file())
}

fn read(name: &str) -> Option<(Id, &str)> {
    let mut parts = name.rsplitn(3, '.');
    let (_number, system, app) = (parts.next()?, parts.next()?, parts.next()?);
    let id = Id::read(&app.replacen('.', "/", 1))?;
    Some((id, system))
}

fn all() -> Vec<String> {
    let entries = folder().and_then(|folder| fs::read_dir(folder).ok());
    let names = entries.into_iter().flatten().flatten();
    names
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect()
}

/// The apps that run, with or without a window.
pub fn apps() -> Vec<Id> {
    let mut apps: Vec<Id> = Vec::new();
    for (id, _) in all().iter().filter_map(|name| read(name)) {
        if !apps.contains(&id) {
            apps.push(id);
        }
    }
    apps
}

/// Whether something runs in this system.
pub fn uses(kind: Kind, system: &str) -> bool {
    let all = all();
    let mut all = all.iter().filter_map(|name| read(name));
    all.any(|(id, its)| id.kind == kind && its == system)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_can_be_read_again() {
        let id = Id::read("fedora/org.gnome.Boxes").unwrap();
        let name = name(&id, "12", 0xab);
        assert_eq!(name, "fedora.org.gnome.Boxes.12.ab");
        assert_eq!(read(&name), Some((id, "12")));
        assert_eq!(read("x"), None);
    }
}
