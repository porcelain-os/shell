//! Which apps people open, so that search can show the likely one first. Each opening counts one
//! point, and points fade: after a week, half of one is left. It stays on this computer, in
//! `~/.local/state/porcelain/apps.json`, and holds nothing but the apps' names and two numbers.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};
use std::{env, fs};

use anyhow::Context;
use porcelain_ui::niri::Window;
use serde::{Deserialize, Serialize};

use crate::dock::apps::App;

const HALF_LIFE_SECS: f64 = 7. * 24. * 60. * 60.; // not a design value
/// Less than this is as good as never.
const FORGOTTEN: f64 = 0.01; // not a design value

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
struct Use {
    /// At the time `last`.
    points: f64,
    /// Seconds since 1970.
    last: u64,
}

#[derive(Debug, Default)]
pub struct Used {
    apps: HashMap<String, Use>,
    /// The windows that don't count any more. `None` until niri's first word: windows that were
    /// there before the shell have been counted already.
    windows: Option<HashSet<u64>>,
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn path() -> Option<PathBuf> {
    let state = env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| Some(PathBuf::from(env::var_os("HOME")?).join(".local/state")))?;
    Some(state.join("porcelain/apps.json"))
}

impl Used {
    /// What was saved. Nothing yet, or something broken, is an empty list.
    pub fn load() -> Self {
        let apps = path()
            .and_then(|p| fs::read_to_string(p).ok())
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        Self {
            apps,
            windows: None,
        }
    }

    pub fn points(&self, id: &str, now: u64) -> f64 {
        self.apps.get(id).map_or(0., |u| {
            // A clock that was wrong once doesn't make an app rise for ever.
            let age = now.saturating_sub(u.last) as f64;
            u.points * 0.5f64.powf(age / HALF_LIFE_SECS)
        })
    }

    pub fn opened(&mut self, id: &str, now: u64) {
        let points = self.points(id, now) + 1.;
        self.apps.insert(id.to_owned(), Use { points, last: now });
    }

    /// Counts an app when a new window of it gets the keyboard for the first time. (The browser
    /// opens one at login that nobody sees, to be ready; it never gets the keyboard.) True if
    /// one was counted, so that it gets saved.
    pub fn windows(&mut self, windows: &[Window], apps: &HashMap<String, App>, now: u64) -> bool {
        let Some(counted) = &mut self.windows else {
            self.windows = Some(windows.iter().map(|w| w.id).collect());
            return false;
        };
        counted.retain(|id| windows.iter().any(|w| w.id == *id));
        let Some(window) = windows.iter().find(|w| w.is_focused) else {
            return false;
        };
        if !counted.insert(window.id) {
            return false;
        }
        let app_id = window.app_id.as_deref();
        let app = app_id.and_then(|app_id| apps.values().find(|a| a.owns(app_id)));
        if let Some(app) = app {
            self.opened(&app.id, now);
        }
        app.is_some()
    }

    pub fn save(&mut self) -> anyhow::Result<()> {
        let now = now();
        let forgotten: Vec<String> = self
            .apps
            .keys()
            .filter(|id| self.points(id, now) < FORGOTTEN)
            .cloned()
            .collect();
        for id in forgotten {
            self.apps.remove(&id);
        }
        let path = path().context("there is no home folder")?;
        let dir = path.parent().context("no folder")?;
        fs::create_dir_all(dir)?;
        let tmp = dir.join(".apps.json.tmp");
        fs::write(&tmp, serde_json::to_string(&self.apps)?)?;
        fs::rename(&tmp, &path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = 24 * 60 * 60;

    #[test]
    fn points_fade() {
        let mut used = Used::default();
        assert_eq!(used.points("foot", 0), 0.);
        used.opened("foot", 0);
        assert_eq!(used.points("foot", 7 * DAY), 0.5);
        used.opened("foot", 7 * DAY);
        assert_eq!(used.points("foot", 7 * DAY), 1.5);
        // The clock went back.
        assert_eq!(used.points("foot", DAY), 1.5);
    }

    #[test]
    fn only_new_windows_count() {
        let app = App {
            id: "foot".into(),
            name: "Terminal".into(),
            exec: vec![],
            icon: None,
            wm_class: None,
            keywords: vec![],
            installed: None,
        };
        let apps = HashMap::from([(app.id.clone(), app)]);
        let mut used = Used::default();
        // There before the shell.
        let window = |id: u64, app_id: &str, is_focused: bool| Window {
            id,
            app_id: Some(app_id.into()),
            workspace_id: None,
            is_focused,
            is_maximized: false,
            is_fullscreen: false,
        };
        let first = window(1, "foot", true);
        // There before the shell.
        assert!(!used.windows(std::slice::from_ref(&first), &apps, 0));
        assert!(!used.windows(std::slice::from_ref(&first), &apps, 0));
        // New, but behind the other one so far.
        assert!(!used.windows(&[first, window(2, "foot", false)], &apps, 0));
        assert!(used.windows(&[window(2, "foot", true)], &apps, 0));
        assert!(!used.windows(&[window(2, "foot", true)], &apps, 0));
        assert!(!used.windows(&[window(3, "other", true)], &apps, 0));
        assert_eq!(used.points("foot", 0), 1.);
    }
}
