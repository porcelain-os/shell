//! The dock: a compact layer-shell surface centered at the bottom of every output, with the
//! launcher button and the search field (both open app search), the pinned apps and then other
//! open apps, each with a running dot. Clicking an app focuses its window, or starts it. It
//! slides away from maximized windows, like the top bar.

pub mod app;
pub use porcelain_ui::apps;
#[cfg(feature = "preview")]
pub mod preview;
pub mod search;
pub mod tile;
mod tile_files;
pub mod used;
pub mod view;

use std::path::PathBuf;

pub use app::Panel;

/// Where the running shell listens for `--search` (Super+D).
pub fn socket_path() -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    dir.join("porcelain-shell.sock")
}
