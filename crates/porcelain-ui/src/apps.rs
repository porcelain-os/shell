//! Installed apps, from their .desktop files (freedesktop Desktop Entry spec), and their icons
//! (the icon theme spec's hicolor fallback, which is where apps install them).

use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use crate::paint::Icon;

#[derive(Debug, Clone, PartialEq)]
pub struct App {
    /// The desktop entry id: the file's name without `.desktop`.
    pub id: String,
    pub name: String,
    /// The command, without the entry's field codes.
    pub exec: Vec<String>,
    pub icon: Option<String>,
    pub wm_class: Option<String>,
    /// Other words search finds it by: its Keywords and GenericName, lower case.
    pub keywords: Vec<String>,
    /// Which one it is of those that people installed from a file, like "debian/discord". The ones
    /// that are a part of the system have none.
    pub installed: Option<String>,
}

impl App {
    /// Whether a window with this app id belongs to this app.
    pub fn owns(&self, app_id: &str) -> bool {
        self.wm_class
            .as_deref()
            .is_some_and(|c| c.eq_ignore_ascii_case(app_id))
            || self.id.eq_ignore_ascii_case(app_id)
    }
}

/// What a tile shows.
#[derive(Debug, Clone, PartialEq)]
pub enum Picture {
    /// Porcelain's own icons are Feather icons, drawn crisp at 1px.
    Glyph(Icon),
    Image(PathBuf),
}

/// Porcelain's own apps' icons, drawn as Feather glyphs.
fn glyph(icon: &str) -> Option<Icon> {
    match icon {
        "porcelain-terminal" => Some(Icon::Terminal),
        "porcelain-settings" => Some(Icon::Settings),
        "porcelain-files" => Some(Icon::Folder),
        "porcelain-disks" => Some(Icon::HardDrive),
        "porcelain-text-editor" => Some(Icon::Edit3),
        "porcelain-viewer" => Some(Icon::Eye),
        "porcelain-browser" => Some(Icon::Globe),
        _ => None,
    }
}

/// An app's picture: its Feather glyph, its icon file, or Feather's square.
pub fn picture(icon: Option<&str>) -> Picture {
    match icon {
        Some(name) => glyph(name)
            .map(Picture::Glyph)
            .or_else(|| find_icon(name).map(Picture::Image))
            .unwrap_or(Picture::Glyph(Icon::Square)),
        None => Picture::Glyph(Icon::Square),
    }
}

/// `$XDG_DATA_HOME` then `$XDG_DATA_DIRS`, most important first.
fn data_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    match env::var_os("XDG_DATA_HOME").filter(|d| !d.is_empty()) {
        Some(home) => dirs.push(PathBuf::from(home)),
        None => {
            if let Some(home) = env::var_os("HOME") {
                dirs.push(PathBuf::from(home).join(".local/share"));
            }
        }
    }
    let system = env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".to_owned());
    dirs.extend(
        system
            .split(':')
            .filter(|d| !d.is_empty())
            .map(PathBuf::from),
    );
    dirs
}

/// Whether there is such an app, by desktop entry id.
pub fn is_installed(id: &str) -> bool {
    let file = format!("applications/{id}.desktop");
    data_dirs().iter().any(|dir| dir.join(&file).is_file())
}

/// Every visible app, by desktop entry id. Earlier data dirs win.
pub fn load_all() -> HashMap<String, App> {
    let mut apps = HashMap::new();
    let mut hidden = Vec::new();
    for dir in data_dirs() {
        let Ok(entries) = fs::read_dir(dir.join("applications")) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(id) = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(".desktop"))
            else {
                continue;
            };
            if apps.contains_key(id) || hidden.iter().any(|h| h == id) {
                continue;
            }
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            match parse(id, &text) {
                Some(app) => {
                    apps.insert(id.to_owned(), app);
                }
                None => hidden.push(id.to_owned()),
            }
        }
    }
    apps
}

/// Reads a desktop entry. `None` for entries that aren't shown as apps.
pub fn parse(id: &str, text: &str) -> Option<App> {
    let mut in_entry = false;
    let mut fields: HashMap<&str, &str> = HashMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry || line.starts_with('#') {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            // Localized keys (Name[cs]) are skipped; the shell is in English for now.
            fields.entry(key.trim()).or_insert(value.trim());
        }
    }
    let is_true = |key| fields.get(key).is_some_and(|v| *v == "true");
    if fields.get("Type").copied() != Some("Application")
        || is_true("NoDisplay")
        || is_true("Hidden")
    {
        return None;
    }
    let exec = exec_argv(fields.get("Exec")?);
    if exec.is_empty() {
        return None;
    }
    Some(App {
        id: id.to_owned(),
        name: fields.get("Name").copied().unwrap_or(id).to_owned(),
        exec,
        icon: fields.get("Icon").map(|s| (*s).to_owned()),
        wm_class: fields.get("StartupWMClass").map(|s| (*s).to_owned()),
        keywords: fields
            .get("Keywords")
            .into_iter()
            .flat_map(|k| k.split(';'))
            .chain(
                fields
                    .get("GenericName")
                    .into_iter()
                    .flat_map(|g| g.split(' ')),
            )
            .map(|w| w.trim().to_lowercase())
            .filter(|w| !w.is_empty())
            .collect(),
        installed: fields.get("X-Porcelain-App").map(|s| (*s).to_owned()),
    })
}

/// Splits an Exec line into arguments: double quotes group, backslash escapes, and field codes
/// (%f, %U...) are dropped, as the dock opens apps without files.
pub fn exec_argv(exec: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut has = false;
    let mut quoted = false;
    let mut chars = exec.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                has = true;
            }
            '\\' if quoted => {
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            }
            ' ' | '\t' if !quoted => {
                if has {
                    args.push(std::mem::take(&mut current));
                    has = false;
                }
            }
            _ => {
                current.push(c);
                has = true;
            }
        }
    }
    if has {
        args.push(current);
    }
    args.into_iter()
        .filter_map(|arg| {
            if arg.len() == 2 && arg.starts_with('%') {
                // %% is a literal percent sign; the others are field codes.
                (arg == "%%").then(|| "%".to_owned())
            } else {
                Some(arg.replace("%%", "%"))
            }
        })
        .collect()
}

/// Finds an icon's file: an absolute path, or the name in hicolor (scalable first, then the
/// PNG that is large enough and no larger than needed), then in pixmaps.
pub fn find_icon(name: &str) -> Option<PathBuf> {
    let path = Path::new(name);
    if path.is_absolute() {
        return path.is_file().then(|| path.to_path_buf());
    }
    let dirs = data_dirs();
    let mut candidates = Vec::new();
    for dir in &dirs {
        candidates.push(dir.join(format!("icons/hicolor/scalable/apps/{name}.svg")));
    }
    // The largest picture of an app is 40 logical pixels wide, so 128 are enough at any scale.
    for size in [
        "128x128", "256x256", "512x512", "96x96", "64x64", "48x48", "32x32",
    ] {
        for dir in &dirs {
            candidates.push(dir.join(format!("icons/hicolor/{size}/apps/{name}.png")));
        }
    }
    for dir in &dirs {
        candidates.push(dir.join(format!("pixmaps/{name}.svg")));
        candidates.push(dir.join(format!("pixmaps/{name}.png")));
    }
    candidates.into_iter().find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_an_entry() {
        let app = parse(
            "org.gnome.TextEditor",
            "[Desktop Entry]\nName=Text Editor\nName[cs]=Textový editor\nExec=gnome-text-editor %U\nIcon=org.gnome.TextEditor\nType=Application\n\n[Desktop Action new-window]\nExec=gnome-text-editor --new-window\n",
        )
        .unwrap();
        assert_eq!(app.name, "Text Editor");
        assert_eq!(app.exec, ["gnome-text-editor"]);
        assert!(app.owns("org.gnome.TextEditor"));
        assert!(!app.owns("foot"));
    }

    #[test]
    fn hidden_entries_are_not_apps() {
        assert!(
            parse(
                "x",
                "[Desktop Entry]\nType=Application\nExec=x\nNoDisplay=true\n"
            )
            .is_none()
        );
        assert!(parse("x", "[Desktop Entry]\nType=Link\nURL=https://example.com\n").is_none());
    }

    #[test]
    fn splits_exec_lines() {
        assert_eq!(exec_argv("foot"), ["foot"]);
        assert_eq!(
            exec_argv(r#"sh -c "echo \"hi\" %%" %F"#),
            ["sh", "-c", r#"echo "hi" %"#]
        );
        assert_eq!(exec_argv("app --x=%u  --y"), ["app", "--x=%u", "--y"]);
    }

    #[test]
    fn wm_class_matches() {
        let app = parse(
            "firefox",
            "[Desktop Entry]\nType=Application\nExec=firefox %u\nStartupWMClass=Firefox\n",
        )
        .unwrap();
        assert!(app.owns("firefox") && app.owns("Firefox"));
    }

    #[test]
    fn own_apps_are_glyphs() {
        assert_eq!(
            picture(Some("porcelain-terminal")),
            Picture::Glyph(Icon::Terminal)
        );
        assert_eq!(
            picture(Some("porcelain-text-editor")),
            Picture::Glyph(Icon::Edit3)
        );
        assert_eq!(
            picture(Some("no-such-icon-anywhere")),
            Picture::Glyph(Icon::Square)
        );
    }
}
