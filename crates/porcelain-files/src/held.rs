//! What was cut or copied. All windows of Files and the desktop share it, so it is a small file
//! that is gone when the user logs out.

use std::cell::RefCell;
use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;

use anyhow::Context as _;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Held {
    // Names can be anything, not only words.
    paths: Vec<OsString>,
    pub cut: bool,
}

impl Held {
    pub fn new(paths: Vec<PathBuf>, cut: bool) -> Self {
        Self {
            paths: paths.into_iter().map(PathBuf::into_os_string).collect(),
            cut,
        }
    }

    pub fn paths(&self) -> Vec<PathBuf> {
        self.paths.iter().map(PathBuf::from).collect()
    }
}

thread_local! {
    /// Where there is no such folder, this window remembers it alone.
    static ALONE: RefCell<Option<Held>> = const { RefCell::new(None) };
}

fn file() -> Option<PathBuf> {
    let folder = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)?;
    folder
        .is_absolute()
        .then(|| folder.join("porcelain/held.json"))
}

pub fn put(held: Held) {
    let Some(file) = file() else {
        ALONE.set(Some(held));
        return;
    };
    let write = || -> anyhow::Result<()> {
        fs::create_dir_all(file.parent().context("a folder")?)?;
        let new = file.with_extension(format!("{}.new", std::process::id()));
        fs::write(&new, serde_json::to_vec(&held)?)?;
        Ok(fs::rename(&new, &file)?)
    };
    if let Err(err) = write() {
        log::warn!("can't remember what was copied: {err:#}");
    }
}

pub fn get() -> Option<Held> {
    match file() {
        Some(file) => serde_json::from_slice(&fs::read(file).ok()?).ok(),
        None => ALONE.with_borrow(Clone::clone),
    }
}

/// Cut things are moved once.
pub fn forget() {
    if let Some(file) = file() {
        let _ = fs::remove_file(file);
    }
    ALONE.set(None);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStringExt as _;

    #[test]
    fn any_name_survives_the_file() {
        let odd = PathBuf::from(OsString::from_vec(b"/tmp/\xffodd \n name".to_vec()));
        let held = Held::new(vec![odd.clone(), "/tmp/ž".into()], true);
        let text = serde_json::to_vec(&held).unwrap();
        let back: Held = serde_json::from_slice(&text).unwrap();
        assert_eq!(back, held);
        assert_eq!(back.paths()[0], odd);
    }
}
