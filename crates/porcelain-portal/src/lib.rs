//! Asks the user for a file to open, or a place to save one. The system has the window for that,
//! behind its portal, so it is the same one in every program.

use std::collections::HashMap;
use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Context as _;
use dbus::arg::{PropMap, RefArg, Variant};
use dbus::blocking::Connection;
use dbus::message::MatchRule;

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const DESKTOP: &str = "/org/freedesktop/portal/desktop";
const CHOOSER: &str = "org.freedesktop.portal.FileChooser";
const REQUEST: &str = "org.freedesktop.portal.Request";
// How long to wait for another program, not a design value.
const ANSWER: Duration = Duration::from_secs(25);

/// Texts to open. `parent` is the name of the window that asks, or nothing. None if the user
/// thought better of it.
pub fn open(parent: &str, folder: Option<&Path>) -> anyhow::Result<Vec<PathBuf>> {
    let mut options = PropMap::new();
    options.insert("multiple".into(), Variant(Box::new(true)));
    let kinds = vec![
        ("Text".to_owned(), vec![(1u32, "text/plain".to_owned())]),
        ("All files".to_owned(), vec![(0, "*".to_owned())]),
    ];
    options.insert("filters".into(), Variant(Box::new(kinds)));
    ask("OpenFile", "Open", parent, folder, options)
}

/// One picture, of these types, like "image/png".
pub fn picture(types: &[&str]) -> anyhow::Result<Option<PathBuf>> {
    let mut options = PropMap::new();
    let types: Vec<_> = types
        .iter()
        .map(|kind| (1u32, (*kind).to_owned()))
        .collect();
    let kinds = vec![("Pictures".to_owned(), types)];
    options.insert("filters".into(), Variant(Box::new(kinds)));
    Ok(ask("OpenFile", "Open", "", None, options)?.pop())
}

pub fn save(parent: &str, folder: Option<&Path>, name: &str) -> anyhow::Result<Option<PathBuf>> {
    let mut options = PropMap::new();
    options.insert("current_name".into(), Variant(Box::new(name.to_owned())));
    Ok(ask("SaveFile", "Save", parent, folder, options)?.pop())
}

/// Waits until the user has answered, however long that takes.
fn ask(
    method: &str,
    title: &str,
    parent: &str,
    folder: Option<&Path>,
    mut options: PropMap,
) -> anyhow::Result<Vec<PathBuf>> {
    if let Some(folder) = folder {
        // With a zero at the end, as the portal wants it.
        let folder = [folder.as_os_str().as_bytes(), &[0]].concat();
        options.insert("current_folder".into(), Variant(Box::new(folder)));
    }
    let token = format!("porcelain{}", std::process::id());
    let bus = Connection::new_session().context("no session bus")?;
    options.insert("handle_token".into(), Variant(Box::new(token.clone())));
    let me = bus.unique_name().trim_start_matches(':').replace('.', "_");
    let request = format!("/org/freedesktop/portal/desktop/request/{me}/{token}");
    // It is listened for before it is asked, or the answer could be missed.
    let (tell, told) = std::sync::mpsc::channel();
    let rule = MatchRule::new_signal(REQUEST, "Response").with_path(request);
    bus.add_match(rule, move |(code, results): (u32, PropMap), _, _| {
        let _ = tell.send((code, paths(&results)));
        true
    })?;
    let portal = bus.with_proxy(PORTAL, DESKTOP, ANSWER);
    let _: (dbus::Path,) = portal
        .method_call(CHOOSER, method, (parent, title, options))
        .context("the system's window for files didn't open")?;
    loop {
        // How long to wait for another program, not a design value.
        bus.process(Duration::from_secs(3600))?;
        match told.try_recv() {
            Ok((0, paths)) => return Ok(paths),
            Ok((1, _)) => return Ok(Vec::new()),
            Ok(_) => anyhow::bail!("the system's window for files failed"),
            Err(_) => {}
        }
    }
}

fn paths(results: &HashMap<String, Variant<Box<dyn RefArg>>>) -> Vec<PathBuf> {
    let Some(uris) = results.get("uris").and_then(|uris| uris.0.as_iter()) else {
        return Vec::new();
    };
    uris.filter_map(|uri| path(uri.as_str()?)).collect()
}

/// "file:///home/anna/A%20b" is "/home/anna/A b".
fn path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?.as_bytes();
    let mut path = Vec::with_capacity(rest.len());
    let mut at = 0;
    while let Some(&byte) = rest.get(at) {
        let hex = rest.get(at + 1..at + 3).filter(|_| byte == b'%');
        let hex = hex.and_then(|hex| std::str::from_utf8(hex).ok());
        if let Some(byte) = hex.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
            path.push(byte);
            at += 3;
        } else {
            path.push(byte);
            at += 1;
        }
    }
    path.starts_with(b"/")
        .then(|| OsString::from_vec(path).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_becomes_a_path() {
        assert_eq!(
            path("file:///a/b%20c%C4%8D.txt"),
            Some("/a/b cč.txt".into())
        );
        assert_eq!(path("file:///100%"), Some("/100%".into()));
        assert_eq!(path("https://example.org"), None);
    }
}
