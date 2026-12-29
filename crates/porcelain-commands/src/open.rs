//! `open`: opens files, folders and links in the right app, as on a Mac, and returns at once.
//!
//! niri starts the apps, so they don't belong to this Terminal: closing it leaves them open.

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc;
use std::time::Duration;
use std::{env, fs, io};

use anyhow::{Context as _, bail};
use porcelain_ui::apps::{self, App};
use porcelain_ui::niri::{self, Window};
use serde_json::json;

use crate::help::Help;
use crate::{system, ui};

pub const HELP: Help = Help {
    name: "open",
    short: "Opens files, folders and links in the right app",
    usage: "open [-efntW] [-a app | -b app-id] [-u link] [file ...] [--args ...]",
    more: "",
    options: &[
        ("-a app", "In this app. Without a file, the app itself."),
        ("-b app-id", "The same, by the app's id"),
        ("-e", "In Text Editor"),
        ("-t", "In the app for text files"),
        ("-f", "Text from another command"),
        ("-n", "A new window, also when the app is open"),
        ("-u link", "A link, also when a file has that name"),
        ("-W", "Waits until the app's windows are closed"),
        ("--args ...", "The rest goes to the app"),
    ],
    examples: &[
        ("open .", "This folder, in Files"),
        ("open -a Settings", "The app itself"),
        ("ls | open -f", "The list in Text Editor"),
    ],
};
const TEXT_EDITOR: &str = "porcelain-text-editor";
/// How long an app has to show its first window.
const PATIENCE: Duration = Duration::from_secs(30); // not a design value

#[derive(Debug, Default, PartialEq)]
struct Options {
    app: Option<Which>,
    input: bool,
    new: bool,
    wait: bool,
    links: Vec<String>,
    files: Vec<String>,
    args: Vec<String>,
}

#[derive(Debug, PartialEq, Clone)]
enum Which {
    Named(String),
    Id(String),
    /// Whatever opens plain text.
    Text,
}

fn parse(args: &[String]) -> Option<Options> {
    let mut options = Options::default();
    let mut rest = args.iter();
    let mut flags = true;
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--args" => {
                options.args = rest.cloned().collect();
                break;
            }
            "--" if flags => flags = false,
            word if flags && word.len() > 1 && word.starts_with('-') => {
                for (i, flag) in word.char_indices().skip(1) {
                    let mut value = || match &word[i + 1..] {
                        "" => rest.next().cloned(),
                        value => Some(value.to_owned()),
                    };
                    match flag {
                        'a' => options.app = Some(Which::Named(value()?)),
                        'b' => options.app = Some(Which::Id(value()?)),
                        'u' => options.links.push(value()?),
                        'e' => options.app = Some(Which::Id(TEXT_EDITOR.into())),
                        't' => options.app = Some(Which::Text),
                        'f' => options.input = true,
                        'n' => options.new = true,
                        'W' => options.wait = true,
                        _ => return None,
                    }
                    if matches!(flag, 'a' | 'b' | 'u') {
                        break;
                    }
                }
            }
            file => options.files.push(file.to_owned()),
        }
    }
    let anything = options.app.is_some()
        || options.input
        || !(options.files.is_empty() && options.links.is_empty());
    anything.then_some(options)
}

pub fn run(args: &[String]) -> anyhow::Result<ExitCode> {
    if let Some(done) = ui::usage(args, &HELP) {
        return Ok(done);
    }
    let Some(options) = parse(args) else {
        return ui::wrong(&HELP);
    };
    if env::var_os("NIRI_SOCKET").is_none() {
        bail!("only works on the desktop");
    }

    let mut targets = Vec::new();
    for link in &options.links {
        scheme(link).with_context(|| format!("{link} is no link"))?;
        targets.push(link.clone());
    }
    for file in &options.files {
        targets.push(target(file)?);
    }
    let mut app = options.app.clone();
    if options.input {
        targets.push(from_input()?);
        app = app.or(Some(Which::Text));
    }

    let mut opened = Vec::new();
    match app {
        Some(which) => {
            let app = find(&which)?;
            // Without anything to open, one that is open comes to the front.
            let window = (!options.new && targets.is_empty() && options.args.is_empty())
                .then(|| window_of(&app))
                .flatten();
            match window {
                Some(window) => {
                    niri::request(&json!({ "Action": { "FocusWindow": { "id": window.id } } }))?;
                }
                None => start(&app, &targets, &options.args)?,
            }
            opened.push(app);
        }
        None => {
            // Everything for one app goes to it at once.
            let mut groups: Vec<(App, Vec<String>)> = Vec::new();
            for target in targets {
                let app = default_app(&target)?;
                match groups.iter_mut().find(|(known, _)| known.id == app.id) {
                    Some((_, targets)) => targets.push(target),
                    None => groups.push((app, vec![target])),
                }
            }
            for (app, targets) in groups {
                start(&app, &targets, &options.args)?;
                opened.push(app);
            }
        }
    }
    if options.wait {
        for app in &opened {
            wait(app)?;
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// A file's whole path, or a link as it is. A file wins over a link of the same name.
fn target(word: &str) -> anyhow::Result<String> {
    match fs::canonicalize(word) {
        Ok(path) => Ok(path.to_string_lossy().into_owned()),
        Err(_) if scheme(word).is_some() => Ok(word.to_owned()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => bail!("there is no {word}"),
        Err(err) => Err(err).with_context(|| word.to_owned()),
    }
}

/// "https" of "https://example.com", "mailto" of "mailto:someone".
fn scheme(link: &str) -> Option<&str> {
    let (scheme, rest) = link.split_once(':')?;
    let valid = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    (valid && !rest.is_empty()).then_some(scheme)
}

/// Keeps what comes in until the next restart, where only this user can read it.
fn from_input() -> anyhow::Result<String> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let mut text = Vec::new();
    io::stdin().read_to_end(&mut text)?;
    let folder = env::temp_dir();
    for i in 0.. {
        let path = folder.join(format!("open-{}-{i}.txt", std::process::id()));
        let file = fs::File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path);
        match file {
            Ok(mut file) => {
                file.write_all(&text)?;
                return Ok(path.to_string_lossy().into_owned());
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err).context("can't keep the text"),
        }
    }
    unreachable!("there is always another number")
}

fn find(which: &Which) -> anyhow::Result<App> {
    let mut apps = apps::load_all();
    match which {
        Which::Text => default_for("text/plain")?.context("there is no app for text"),
        Which::Id(id) => apps
            .remove(id.trim_end_matches(".desktop"))
            .with_context(|| format!("there is no app {id}")),
        Which::Named(name) => {
            let same = |other: &str| other.eq_ignore_ascii_case(name);
            let program = |app: &App| {
                let path = app.exec.first().map(Path::new)?;
                Some(path.file_name()?.to_string_lossy().into_owned())
            };
            let found = |test: &dyn Fn(&App) -> bool| {
                let mut ids: Vec<_> = apps.values().filter(|app| test(app)).collect();
                ids.sort_by(|a, b| a.id.cmp(&b.id));
                ids.first().map(|app| (*app).clone())
            };
            found(&|app| same(&app.name))
                .or_else(|| found(&|app| same(&app.id)))
                .or_else(|| found(&|app| program(app).is_some_and(|program| same(&program))))
                .with_context(|| format!("there is no app {name}"))
        }
    }
}

fn default_app(target: &str) -> anyhow::Result<App> {
    let path = Path::new(target);
    let (kind, words) = if path.is_absolute() {
        let info = system::output("gio", &["info", "-a", "standard::content-type", target])?;
        let kind = info
            .lines()
            .find_map(|line| line.trim().strip_prefix("standard::content-type: "))
            .with_context(|| format!("can't tell what {target} is"))?
            .to_owned();
        let words = match kind.as_str() {
            "inode/directory" => "folders".to_owned(),
            _ => match path.extension() {
                Some(extension) => format!(".{} files", extension.to_string_lossy()),
                None => format!("this file ({kind})"),
            },
        };
        (kind, words)
    } else {
        let scheme = scheme(target).unwrap_or_default().to_lowercase();
        let words = match scheme.as_str() {
            "http" | "https" => "web pages".to_owned(),
            _ => format!("{scheme}: links"),
        };
        (format!("x-scheme-handler/{scheme}"), words)
    };
    default_for(&kind)?.with_context(|| format!("there is no app for {words} yet"))
}

/// The app that people chose for this kind of file, or the system's.
fn default_for(kind: &str) -> anyhow::Result<Option<App>> {
    let said = system::output("gio", &["mime", kind])?;
    let Some(id) = default_in(&said) else {
        return Ok(None);
    };
    // One that isn't shown among the apps can still open files.
    let app = apps::load_all().remove(id).unwrap_or_else(|| App {
        id: id.to_owned(),
        name: id.to_owned(),
        exec: Vec::new(),
        icon: None,
        wm_class: None,
        keywords: Vec::new(),
        installed: None,
    });
    Ok(Some(app))
}

/// "Default application for “text/plain”: porcelain-text-editor.desktop"
fn default_in(said: &str) -> Option<&str> {
    let line = said
        .lines()
        .next()?
        .strip_prefix("Default application for ")?;
    line.rsplit_once(": ")?.1.trim().strip_suffix(".desktop")
}

fn start(app: &App, targets: &[String], args: &[String]) -> anyhow::Result<()> {
    let entry = entry(&app.id).with_context(|| format!("{} isn't installed", app.name))?;
    let entry = fs::read_to_string(entry)?;
    let exec = field(&entry, "Exec").with_context(|| format!("{} can't be started", app.name))?;
    let mut commands = commands(exec, targets, args);
    if commands.is_empty() {
        bail!("{} doesn't open files", app.name);
    }
    if field(&entry, "Terminal") == Some("true") {
        for command in &mut commands {
            command.insert(0, "foot".to_owned());
        }
    }
    // Not with `gio launch`: it can end before its message to the app is out.
    for command in commands {
        niri::request(&json!({ "Action": { "Spawn": { "command": command } } }))?;
    }
    Ok(())
}

/// A key of a desktop file's main part.
fn field<'a>(entry: &'a str, key: &str) -> Option<&'a str> {
    let main = entry.lines().map(str::trim);
    main.skip_while(|line| *line != "[Desktop Entry]")
        .skip(1)
        .take_while(|line| !line.starts_with('['))
        .filter_map(|line| line.split_once('='))
        .find_map(|(name, value)| (name.trim() == key).then(|| value.trim()))
}

/// An Exec line with the files and links where the app wants them: `%F` and `%U` stand for all of
/// them, `%f` and `%u` for one, and then each gets its own start. None for an app that takes no
/// files.
fn commands(exec: &str, targets: &[String], args: &[String]) -> Vec<Vec<String>> {
    // Out of the way of the parser, which drops them.
    const MARK: char = '\u{1}';
    let mut words = exec.to_owned();
    for code in ["%f", "%F", "%u", "%U"] {
        let marked = format!(" {MARK}{} ", &code[1..]);
        words = format!("{words} ").replace(&format!(" {code} "), &marked);
    }
    let words = apps::exec_argv(&words);
    let place = words.iter().position(|word| word.starts_with(MARK));
    let command = |targets: &[String]| {
        let mut command: Vec<String> = Vec::new();
        for (at, word) in words.iter().enumerate() {
            if Some(at) == place {
                command.extend(args.iter().chain(targets).cloned());
            } else if !word.starts_with(MARK) {
                command.push(word.clone());
            }
        }
        if place.is_none() {
            command.extend(args.iter().cloned());
        }
        command
    };
    let Some(place) = place.filter(|_| !targets.is_empty()) else {
        return if targets.is_empty() {
            vec![command(&[])]
        } else {
            Vec::new()
        };
    };
    if words[place].ends_with(['F', 'U']) {
        vec![command(targets)]
    } else {
        targets.chunks(1).map(command).collect()
    }
}

/// The app's .desktop file, the user's own before the system's.
fn entry(id: &str) -> Option<PathBuf> {
    let own = env::var_os("XDG_DATA_HOME")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(env::var_os("HOME")?).join(".local/share")));
    let system = env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|dirs| !dirs.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".to_owned());
    own.into_iter()
        .chain(system.split(':').map(PathBuf::from))
        .map(|dir| dir.join(format!("applications/{id}.desktop")))
        .find(|path| path.is_file())
}

fn windows() -> anyhow::Result<Vec<Window>> {
    let reply = niri::request(&json!("Windows"))?;
    Ok(serde_json::from_value(reply["Windows"].clone())?)
}

fn window_of(app: &App) -> Option<Window> {
    let owns = |window: &Window| window.app_id.as_deref().is_some_and(|id| app.owns(id));
    windows().ok()?.into_iter().find(owns)
}

/// Until the app has had a window, and has none any more.
fn wait(app: &App) -> anyhow::Result<()> {
    let (sender, changes) = mpsc::channel();
    let app = app.clone();
    let name = app.name.clone();
    niri::spawn(move |state| {
        let open = state
            .windows
            .iter()
            .any(|window| window.app_id.as_deref().is_some_and(|id| app.owns(id)));
        sender.send(open).is_ok()
    });
    loop {
        match changes.recv_timeout(PATIENCE) {
            Ok(true) => break,
            Ok(false) => {}
            Err(_) => bail!("{name} opened no window"),
        }
    }
    while changes.recv().context("niri is gone")? {}
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(text: &str) -> Option<Options> {
        let args: Vec<String> = text.split_whitespace().map(str::to_owned).collect();
        parse(&args)
    }

    #[test]
    fn help_has_every_flag() {
        for flag in ('a'..='z').chain('A'..='Z') {
            let told = HELP
                .options
                .iter()
                .any(|(option, _)| option.starts_with(&format!("-{flag}")));
            assert_eq!(told, of(&format!("-{flag} x y")).is_some(), "-{flag}");
        }
    }

    #[test]
    fn flags_like_the_macs() {
        let editor = Some(Which::Id(TEXT_EDITOR.into()));
        assert_eq!(of("-e notes.txt").unwrap().app, editor);
        let named = of("-na Terminal --args -e top").unwrap();
        assert!(named.new);
        assert_eq!(named.app, Some(Which::Named("Terminal".into())));
        assert_eq!(named.args, ["-e", "top"]);
        assert!(of("-f").unwrap().input);
        assert_eq!(of("a b").unwrap().files, ["a", "b"]);
        assert_eq!(of("-- -e").unwrap().files, ["-e"]);
        for wrong in ["", "-x a", "-a", "-W", "-n"] {
            assert_eq!(of(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn puts_files_where_the_app_wants_them() {
        let list = |text: &str| -> Vec<String> { text.split(' ').map(str::to_owned).collect() };
        let files = list("/a /b");
        assert_eq!(commands("edit %U", &files, &[]), [list("edit /a /b")]);
        assert_eq!(commands("edit %U", &[], &[]), [["edit"]]);
        let each = [list("view -f /a -q"), list("view -f /b -q")];
        assert_eq!(commands("view -f %f -q", &files, &[]), each);
        assert_eq!(
            commands("edit %F", &files, &list("-n")),
            [list("edit -n /a /b")]
        );
        // Such an app could take a file for a command.
        assert!(commands("foot", &files, &[]).is_empty());
        assert_eq!(
            commands("foot", &[], &list("-e top")),
            [list("foot -e top")]
        );
        let spaced = ["/a b".to_owned()];
        assert_eq!(commands("edit %U", &spaced, &[]), [["edit", "/a b"]]);
    }

    #[test]
    fn reads_a_desktop_file() {
        let entry = "[Desktop Entry]\nName=A\nExec=a %u\n[Desktop Action new]\nTerminal=true\n";
        assert_eq!(field(entry, "Exec"), Some("a %u"));
        assert_eq!(field(entry, "Terminal"), None);
    }

    #[test]
    fn links() {
        assert_eq!(scheme("https://example.com"), Some("https"));
        assert_eq!(scheme("mailto:someone@example.com"), Some("mailto"));
        for no in ["example.com", "/a:b", "a b:c", ":x", "x:"] {
            assert_eq!(scheme(no), None, "{no}");
        }
    }

    #[test]
    fn reads_the_default_app() {
        let said = "Default application for “text/plain”: porcelain-text-editor.desktop\nRegistered applications:\n";
        assert_eq!(default_in(said), Some("porcelain-text-editor"));
        assert_eq!(default_in("No default applications for “image/png”"), None);
    }
}
