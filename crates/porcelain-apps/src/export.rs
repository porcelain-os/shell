//! Puts an app's entry and picture where the search, the dock and other programs find them.

use std::fs::{self, File};
use std::io::Read as _;
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use rustix::fs::{Mode, OFlags, ResolveFlags, open, openat2};

use crate::entry::Entry;
use crate::reader::{LARGEST_PICTURE, worth};
use crate::store::{Id, Store, data, write};

/// Says in an entry which app it belongs to.
pub const KEY: &str = "X-Porcelain-App";
const PROGRAM: &str = "/usr/libexec/porcelain-apps";

/// What is going to be written, so that nothing is before everything is known.
#[derive(Debug, Default)]
pub struct Export {
    pub files: Vec<(PathBuf, Vec<u8>)>,
    /// The entry that people see, and what it's called.
    pub opens: Option<String>,
    pub name: Option<String>,
}

/// Reads a file of the small system. Links in there lead to places in there, never out of it.
fn read(system: &Path, path: &str) -> anyhow::Result<Vec<u8>> {
    let folder = open(system, OFlags::PATH | OFlags::CLOEXEC, Mode::empty())?;
    let file = openat2(
        folder,
        path.trim_start_matches('/'),
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
        ResolveFlags::IN_ROOT | ResolveFlags::NO_MAGICLINKS,
    )?;
    let mut bytes = Vec::new();
    File::from(file)
        .take(LARGEST_PICTURE)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

pub fn prepare(
    store: &Store,
    id: &Id,
    system: &Path,
    entries: &[String],
    picture: &str,
) -> anyhow::Result<Export> {
    let applications = data()?.join("applications");
    let mut export = Export::default();
    for path in entries {
        let Ok(text) = read(system, path) else {
            continue;
        };
        let Some(mut entry) = Entry::read(&String::from_utf8_lossy(&text)) else {
            continue;
        };
        let Some(its) = Path::new(path).file_stem().and_then(|name| name.to_str()) else {
            continue;
        };
        if entry.get("Type") != Some("Application") || !crate::look::is_name(its) {
            continue;
        }
        let name = free(&applications, id, its);
        if name != its && entry.get("StartupWMClass").is_none() {
            entry.set("StartupWMClass", its);
        }
        entry.change("Exec", |exec| Some(format!("{PROGRAM} run {id} -- {exec}")));
        for key in ["TryExec", "DBusActivatable", "Path", KEY] {
            entry.change(key, |_| None);
        }
        entry.set(KEY, &id.to_string());

        let icon = entry.get("Icon").unwrap_or_default().to_owned();
        let found = [picture, &icon]
            .into_iter()
            .find_map(|icon| find(system, icon));
        if let Some((ending, bytes)) = found {
            let place = store
                .folder
                .join("pictures")
                .join(format!("{name}.{ending}"));
            // Only the main part: menus of an app name others.
            entry.set("Icon", &place.to_string_lossy());
            export.files.push((place, bytes));
        }
        if export.opens.is_none() && entry.is_shown() {
            export.opens = Some(name.clone());
            export.name = entry.get("Name").map(crate::look::tidy);
        }
        let place = applications.join(format!("{name}.desktop"));
        export.files.push((place, entry.text().into_bytes()));
    }
    Ok(export)
}

/// Its own name, unless there's one like that already: the system's, or one the person made.
fn free(applications: &Path, id: &Id, name: &str) -> String {
    let file = format!("{name}.desktop");
    let is_ours =
        |text: &str| Entry::read(text).is_some_and(|entry| entry.get(KEY) == Some(&id.to_string()));
    let taken = match fs::read_to_string(applications.join(&file)) {
        Ok(text) => !is_ours(&text),
        Err(_) => Path::new("/usr/share/applications").join(&file).exists(),
    };
    if taken {
        format!("{}.{name}", id.file())
    } else {
        name.to_owned()
    }
}

/// The best picture for this name or path in the system.
fn find(system: &Path, icon: &str) -> Option<(String, Vec<u8>)> {
    let icon = icon.trim_start_matches('/');
    if icon.is_empty() {
        return None;
    }
    let mut places = vec![icon.to_owned()];
    if !icon.contains('/') {
        let themes = fs::read_dir(system.join("usr/share/icons/hicolor"));
        let mut folders = vec!["usr/share/pixmaps".to_owned()];
        folders.extend(themes.into_iter().flatten().flatten().map(|size| {
            format!(
                "usr/share/icons/hicolor/{}/apps",
                size.file_name().to_string_lossy()
            )
        }));
        places = folders
            .iter()
            .flat_map(|folder| ["", ".png", ".svg"].map(|end| format!("{folder}/{icon}{end}")))
            .collect();
    }
    let mut all: Vec<(u32, String)> = places
        .into_iter()
        .filter_map(|place| Some((worth(&place, icon)?, place)))
        .collect();
    all.sort_by(|a, b| b.cmp(a));
    all.into_iter().find_map(|(_, place)| {
        let ending = [".png", ".svg"]
            .into_iter()
            .find(|end| place.ends_with(end))?;
        let bytes = read(system, &place)
            .ok()
            .filter(|bytes| !bytes.is_empty())?;
        Some((ending[1..].to_owned(), bytes))
    })
}

impl Export {
    /// Writes them, and takes away what an earlier version had and this one doesn't.
    pub fn write(self, before: &[PathBuf]) -> anyhow::Result<Vec<PathBuf>> {
        for (path, bytes) in &self.files {
            write(path, bytes).with_context(|| format!("no {}", path.display()))?;
        }
        let now: Vec<PathBuf> = self.files.into_iter().map(|(path, _)| path).collect();
        remove(before.iter().filter(|path| !now.contains(path)));
        refresh();
        Ok(now)
    }
}

pub fn remove<'a>(files: impl Iterator<Item = &'a PathBuf>) {
    for file in files {
        if let Err(err) = fs::remove_file(file) {
            log::warn!("{} stays: {err}", file.display());
        }
    }
}

/// Which app opens which kind of file and link stands in one list, made from all entries.
pub fn refresh() {
    let Ok(data) = data() else { return };
    let made = std::process::Command::new("/usr/bin/update-desktop-database")
        .arg("-q")
        .arg(data.join("applications"))
        .status();
    if let Err(err) = made {
        log::warn!("no update-desktop-database: {err}");
    }
}
