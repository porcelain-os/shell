//! Lockdown, for the programs that show it or switch it: no network, camera, microphone or
//! location. `porcelain-lockdown.service` is the switch: starting it turns lockdown on, which
//! everyone at the computer may do, and stopping it turns it off, which needs an administrator.
//! While it's on, the service keeps this state in a file.

use std::path::Path;
use std::{fs, io};

use serde::{Deserialize, Serialize};

use crate::config::Watcher;

pub const SERVICE: &str = "porcelain-lockdown.service";
pub const DIR: &str = "/run/porcelain";
pub const FILE: &str = "/run/porcelain/lockdown.json";

/// What is really off, checked after switching. All of it, unless something went wrong.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Lockdown {
    pub network: bool,
    /// Wi-Fi, Bluetooth and mobile radios.
    pub radios: bool,
    pub camera: bool,
    pub microphone: bool,
    pub location: bool,
}

impl Lockdown {
    /// What is still on.
    pub fn gaps(&self) -> Vec<&'static str> {
        [
            ("The network", self.network),
            ("A radio", self.radios),
            ("The camera", self.camera),
            ("The microphone", self.microphone),
            ("Location", self.location),
        ]
        .into_iter()
        .filter_map(|(name, off)| (!off).then_some(name))
        .collect()
    }
}

/// `None` while lockdown is off.
pub fn load() -> Option<Lockdown> {
    let text = fs::read_to_string(FILE).ok()?;
    // On, whatever the file says: better an "on" with gaps than an "off" that isn't.
    Some(serde_json::from_str(&text).unwrap_or_default())
}

/// Wakes when lockdown is switched: when its descriptor is readable, call `drain`, then `load`.
/// Other states of the system are in the same folder, so it can wake for them too.
pub fn watcher() -> io::Result<Watcher> {
    Watcher::of(Path::new(DIR))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_what_is_still_on() {
        let all: Lockdown = serde_json::from_str(
            r#"{"network":true,"radios":true,"camera":true,"microphone":true,"location":true}"#,
        )
        .unwrap();
        assert!(all.gaps().is_empty());
        let some = Lockdown {
            camera: false,
            ..all
        };
        assert_eq!(some.gaps(), ["The camera"]);
        // A part that a file doesn't name isn't claimed to be off.
        let unknown: Lockdown = serde_json::from_str("{}").unwrap();
        assert_eq!(unknown.gaps().len(), 5);
    }
}
