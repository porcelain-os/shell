//! Explanations that are only there the first few times. How often they were seen isn't a
//! setting, so it's kept in the user's state folder.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Context as _;

/// How many openings of Settings explain what the Engine key is.
const TIMES: u32 = 3;

/// Whether to explain the Engine key now, which counts as one time.
pub fn engine_key() -> bool {
    match folder() {
        Some(folder) => again(&folder.join("porcelain/engine-key-seen")),
        None => true,
    }
}

fn folder() -> Option<PathBuf> {
    let absolute = |path: &PathBuf| path.is_absolute();
    let state = std::env::var_os("XDG_STATE_HOME").map(PathBuf::from);
    state.filter(absolute).or_else(|| {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        Some(home.filter(absolute)?.join(".local/state"))
    })
}

/// A count that can't be read or kept only means that it's explained once more.
fn again(count: &Path) -> bool {
    let seen = fs::read_to_string(count)
        .ok()
        .and_then(|text| text.trim().parse().ok())
        .unwrap_or(0_u32);
    if seen >= TIMES {
        return false;
    }
    if let Err(err) = keep(count, seen + 1) {
        log::warn!("{err:#}");
    }
    true
}

fn keep(count: &Path, seen: u32) -> anyhow::Result<()> {
    count
        .parent()
        .map_or(Ok(()), fs::create_dir_all)
        .and_then(|()| fs::write(count, format!("{seen}\n")))
        .with_context(|| format!("can't write {}", count.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_times_and_then_never_again() {
        let dir = std::env::temp_dir().join(format!("porcelain-hints-{}", std::process::id()));
        let count = dir.join("porcelain/seen");
        let shown = || [(); 5].map(|()| again(&count));
        assert_eq!(shown(), [true, true, true, false, false]);
        // Unreadable: from the start.
        fs::write(&count, "?").unwrap();
        assert_eq!(shown(), [true, true, true, false, false]);
        fs::remove_dir_all(&dir).unwrap();
        // It can't be kept, because a file is where the folder should be.
        fs::write(&dir, "").unwrap();
        assert_eq!(shown(), [true; 5]);
        fs::remove_file(&dir).unwrap();
    }
}
