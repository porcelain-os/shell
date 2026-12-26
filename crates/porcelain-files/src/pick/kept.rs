//! What the window remembers: how it looked, and which folder each program used last.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use serde::{Deserialize, Serialize};

use super::Raw;
use crate::window::Likes;

/// Of so many programs. Then the first by name is forgotten.
const MOST: usize = 200;

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    /// 0 icons, 1 a list.
    view: Option<i32>,
    folders: BTreeMap<String, Raw>,
}

impl Kept {
    fn path() -> PathBuf {
        Likes::path().with_file_name("file-window.json")
    }

    pub fn load() -> Self {
        let text = fs::read(Self::path()).unwrap_or_default();
        serde_json::from_slice(&text).unwrap_or_default()
    }

    fn save(&self) {
        let path = Self::path();
        let write = || -> anyhow::Result<()> {
            fs::create_dir_all(path.parent().context("a folder")?)?;
            // Two windows can be open.
            let new = path.with_extension(format!("{}.new", std::process::id()));
            fs::write(&new, serde_json::to_string(self)?)?;
            Ok(fs::rename(&new, &path)?)
        };
        if let Err(err) = write() {
            log::warn!("can't remember the folder: {err:#}");
        }
    }

    /// Changes what is there now, and not what was there when the window opened.
    fn change(change: impl FnOnce(&mut Self)) {
        let mut now = Self::load();
        change(&mut now);
        now.save();
    }

    /// As it was last, or else as in Files, whose columns are a list here.
    pub fn view(&self, files: i32) -> i32 {
        self.view.unwrap_or(files).clamp(0, 1)
    }

    pub fn folder(&self, app: &str) -> Option<&Path> {
        self.folders.get(app).map(|raw| raw.0.as_path())
    }

    pub fn keep_view(view: i32) {
        Self::change(|kept| kept.view = Some(view));
    }

    pub fn keep_folder(app: &str, folder: &Path) {
        Self::change(|kept| {
            kept.folders.insert(app.into(), folder.to_path_buf().into());
            while kept.folders.len() > MOST {
                kept.folders.pop_first();
            }
        });
    }
}
