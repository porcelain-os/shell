//! How far an update of the system is. The service that gets it writes this down, for the Terminal and
//! for Settings.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

pub const SERVICE: &str = "porcelain-update.service";
pub const STATE: &str = "/run/porcelain/update.json";
/// While this is there, the system doesn't fetch updates by itself: it would undo going back.
/// Not in /etc, which goes back with the system.
pub const HELD: &str = "/var/lib/porcelain/updates-held";
/// ostree's own note about a version that the next restart uses.
pub const STAGED: &str = "/run/ostree/staged-deployment";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum State {
    Looking,
    Downloading {
        bytes: u64,
        total: u64,
    },
    Installing,
    /// Used after the next restart.
    Ready {
        name: String,
    },
    UpToDate {
        name: String,
    },
    Failed {
        problem: String,
    },
}

pub fn load() -> Option<State> {
    serde_json::from_str(&fs::read_to_string(STATE).ok()?).ok()
}

/// Whether the next restart uses another version, whoever got it.
pub fn is_ready() -> bool {
    Path::new(STAGED).exists()
}
