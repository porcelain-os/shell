//! Where each document was left, so that it opens there again.

use std::path::{Path, PathBuf};

use anyhow::Context as _;
use serde::{Deserialize, Serialize};

use super::view::Spot;
use crate::places;

const MOST: usize = 200;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Left {
    path: PathBuf,
    page: usize,
    down: f32,
}

fn file() -> PathBuf {
    let state = std::env::var_os("XDG_STATE_HOME").map(PathBuf::from);
    let state = state.filter(|path| path.is_absolute());
    state
        .unwrap_or_else(|| places::home().join(".local/state"))
        .join("porcelain/viewer.json")
}

/// The last one first.
fn all() -> Vec<Left> {
    let text = std::fs::read_to_string(file()).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or_default()
}

pub fn spot(path: &Path) -> Spot {
    let left = all().into_iter().find(|left| left.path == path);
    left.filter(|left| left.down.is_finite())
        .map_or_else(Spot::default, |left| Spot {
            page: left.page,
            down: left.down,
        })
}

pub fn keep(path: &Path, spot: Spot) {
    let mut all = all();
    let before = all.clone();
    all.retain(|left| left.path != path);
    // The start is where all others open.
    if spot != Spot::default() {
        let left = Left {
            path: path.into(),
            page: spot.page,
            down: spot.down,
        };
        all.insert(0, left);
        all.truncate(MOST);
    }
    if all == before {
        return;
    }
    let write = || -> anyhow::Result<()> {
        let path = file();
        std::fs::create_dir_all(path.parent().context("a folder")?)?;
        let new = path.with_extension(format!("{}.new", std::process::id()));
        std::fs::write(&new, serde_json::to_vec(&all)?)?;
        Ok(std::fs::rename(new, &path)?)
    };
    if let Err(err) = write() {
        log::warn!("can't remember where a document was left: {err:#}");
    }
}
