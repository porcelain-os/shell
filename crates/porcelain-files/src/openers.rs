//! Which apps open what.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use porcelain_ui::apps::{self, Picture};
use porcelain_ui::paint;
use porcelain_ui::theme::LIGHT;

use crate::places;

/// An app that opens files of a kind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Opener {
    /// Like "porcelain-viewer.desktop".
    pub id: String,
    pub name: String,
    /// What its picture is called.
    pub icon: String,
}

/// What is known about a kind of file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Openers {
    /// Like "image/jpeg". Empty if the file can't be looked at.
    pub kind: String,
    /// The one that opens it now first, if there is one.
    pub apps: Vec<Opener>,
    pub has_default: bool,
}

/// Which apps say that they open this.
pub fn find(path: &Path) -> Openers {
    let kind = content_type(path).unwrap_or_default();
    let text = if kind.is_empty() {
        None
    } else {
        gio(["mime", &kind])
    };
    let text = text.unwrap_or_default();
    let apps = openers(&text).into_iter().filter_map(|id| {
        let app = App::read(&id)?;
        Some(app.opener(id))
    });
    Openers {
        has_default: text.starts_with("Default"),
        apps: apps.collect(),
        kind,
    }
}

/// Every app that opens files at all, by name.
pub fn all() -> Vec<Opener> {
    let mut all: Vec<Opener> = Vec::new();
    for folder in folders() {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let id = entry.file_name().to_string_lossy().into_owned();
            // The same one again is further down in the list, and doesn't count.
            if !id.ends_with(".desktop") || all.iter().any(|one| one.id == id) {
                continue;
            }
            if let Some(app) = App::read(&id).filter(|app| app.takes_files && !app.hidden) {
                all.push(app.opener(id));
            }
        }
    }
    all.sort_by_key(|one| one.name.to_lowercase());
    all
}

/// Opens these files with this app. False if it doesn't start.
pub fn start(id: &str, files: &[PathBuf]) -> bool {
    let Some(app) = App::read(id) else {
        return false;
    };
    let words = [OsStr::new("launch"), app.path.as_os_str()];
    let files = files.iter().map(|path| path.as_os_str());
    gio(words.into_iter().chain(files)).is_some()
}

/// Whether someone said which app opens this kind: the person, or the system for them.
pub fn is_set(kind: &str) -> bool {
    let home = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    let home = home.unwrap_or_else(|| places::home().join(".config"));
    let lists = [home, "/etc/xdg".into()].into_iter().chain(folders());
    lists.into_iter().any(|folder| {
        let text = fs::read_to_string(folder.join("mimeapps.list"));
        text.is_ok_and(|text| sets(&text, kind))
    })
}

fn sets(list: &str, kind: &str) -> bool {
    let mut lines = list.lines().map(str::trim);
    lines.any(|line| line == "[Default Applications]")
        && lines
            .take_while(|line| !line.starts_with('['))
            .filter_map(|line| line.split_once('='))
            .any(|(one, apps)| one.trim() == kind && !apps.trim().is_empty())
}

/// An app's picture, by what it is called.
pub fn picture(icon: &str, size: f32, scale: f32) -> slint::Image {
    let (size, scale) = (size.into(), scale.into());
    let drawn = match apps::picture(Some(icon)) {
        Picture::Glyph(icon) => paint::icon_sized(icon, size, scale, LIGHT.text, None),
        Picture::Image(path) => paint::image(&path, size, scale, None),
    };
    match drawn.and_then(paint::rgba) {
        Ok((wide, high, pixels)) => slint::Image::from_rgba8_premultiplied(
            slint::SharedPixelBuffer::clone_from_slice(&pixels, wide, high),
        ),
        Err(err) => {
            log::warn!("can't draw {icon}: {err:#}");
            slint::Image::default()
        }
    }
}

/// From now on this app opens all files of this kind.
pub fn always(kind: &str, id: &str) -> bool {
    gio(["mime", kind, id]).is_some()
}

/// Asks the same program that opens files for us, so both always mean the same app.
pub fn gio(args: impl IntoIterator<Item = impl AsRef<OsStr>>) -> Option<String> {
    let mut gio = Command::new("gio");
    // Its answers in English, but names with letters of all languages.
    gio.args(args).env("LC_ALL", "C.UTF-8").stdin(Stdio::null());
    let answer = gio.output().ok()?;
    let text = String::from_utf8_lossy(&answer.stdout).into_owned();
    answer.status.success().then_some(text)
}

/// Like "image/jpeg".
pub fn content_type(path: &Path) -> Option<String> {
    let what = "standard::content-type";
    let args = ["info", "-a", what].map(OsStr::new);
    let text = gio(args.into_iter().chain([path.as_os_str()]))?;
    let kind = text.lines().find_map(|line| line.trim().strip_prefix(what));
    Some(kind?.trim_start_matches(':').trim().to_owned())
}

/// The apps in what `gio mime` says, the one that opens it now first.
pub fn openers(text: &str) -> Vec<String> {
    let mut all = Vec::new();
    for line in text.lines() {
        if line.starts_with("Recommended") {
            break;
        }
        // "Default application for “image/jpeg”: imv.desktop", then one in each line.
        let id = line.rsplit([' ', '\t']).next().unwrap_or_default();
        if id.ends_with(".desktop") && !all.iter().any(|one| one == id) {
            all.push(id.to_owned());
        }
    }
    all
}

/// What an app says about itself.
struct App {
    path: PathBuf,
    name: String,
    icon: String,
    takes_files: bool,
    /// It isn't shown among the apps.
    hidden: bool,
}

impl App {
    fn opener(self, id: String) -> Opener {
        // Feather's square stands for an app without a picture, as in the dock.
        let icon = Some(self.icon).filter(|icon| !icon.is_empty());
        Opener {
            id,
            name: self.name,
            icon: icon.unwrap_or_else(|| "none".into()),
        }
    }

    fn read(id: &str) -> Option<Self> {
        let found = folders().find_map(|folder| {
            let path = folder.join(id);
            fs::read_to_string(&path).ok().map(|text| (path, text))
        });
        let (path, text) = found?;
        Self::from(path, &text)
    }

    fn from(path: PathBuf, text: &str) -> Option<Self> {
        let entry = text.split("[Desktop Entry]").nth(1)?;
        let lines = entry.lines().map(str::trim);
        let lines: Vec<_> = lines.take_while(|line| !line.starts_with('[')).collect();
        let value = |key: &str| {
            let mut values = lines.iter().filter_map(|line| line.split_once('='));
            values.find_map(|(name, value)| (name.trim() == key).then(|| value.trim()))
        };
        let exec = value("Exec").unwrap_or_default();
        Some(Self {
            path,
            name: value("Name")?.to_owned(),
            icon: value("Icon").unwrap_or_default().to_owned(),
            takes_files: ["%f", "%F", "%u", "%U"]
                .iter()
                .any(|way| exec.contains(way)),
            hidden: ["NoDisplay", "Hidden"]
                .iter()
                .any(|key| value(key) == Some("true")),
        })
    }
}

/// Where apps are listed, the person's own ones first.
fn folders() -> impl Iterator<Item = PathBuf> {
    let home = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from);
    let home = home.unwrap_or_else(|| places::home().join(".local/share"));
    let system = std::env::var("XDG_DATA_DIRS").unwrap_or_default();
    let system = Some(system).filter(|dirs| !dirs.is_empty());
    let system = system.unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let system: Vec<_> = system.split(':').map(PathBuf::from).collect();
    let all = [home].into_iter().chain(system);
    all.map(|folder| folder.join("applications"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apps_for_a_kind() {
        let text = "Default application for “image/jpeg”: imv.desktop\nRegistered applications:\n\
                    \timv.desktop\n\torg.gimp.GIMP.desktop\nRecommended applications:\n\tother.desktop\n";
        assert_eq!(openers(text), ["imv.desktop", "org.gimp.GIMP.desktop"]);
        assert!(
            openers("No default applications for “a/b”\nNo registered applications\n").is_empty()
        );
    }

    #[test]
    fn what_was_set() {
        let list = "[Added Associations]\na/b=x.desktop;\n[Default Applications]\nvideo/mp4=vlc.desktop\n\
                    c/d=\n[Removed Associations]\ne/f=x.desktop\n";
        assert!(sets(list, "video/mp4"));
        assert!(!sets(list, "a/b") && !sets(list, "c/d") && !sets(list, "e/f"));
    }

    #[test]
    fn what_an_app_says() {
        let text = "# x\n[Desktop Entry]\nName=Viewer\nName[cs]=Prohlížeč\nExec=view %F\n\
                    [Desktop Action new]\nName=New\nNoDisplay=true\n";
        let app = App::from("a".into(), text).unwrap();
        assert!(app.name == "Viewer" && app.takes_files && !app.hidden);
        let text = "[Desktop Entry]\nName=Part\nExec=part\nNoDisplay=true\n";
        let app = App::from("a".into(), text).unwrap();
        assert!(!app.takes_files && app.hidden);
        assert!(App::from("a".into(), "Name=x").is_none());
    }
}
