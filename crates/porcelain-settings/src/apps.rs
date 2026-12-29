//! Dark mode for the apps that don't read Porcelain's settings: the Terminal and GTK apps.
//! Open windows switch as well as new ones.

use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::process::Command;

use anyhow::Context as _;
use porcelain_kit::porcelain_theme::{Accent, Color, Palette};
use porcelain_ui::config;
use rustix::process::{Pid, Signal, getuid, kill_process};

/// The Terminal's program, and the file that tells a new one which colors to start with. The
/// OS's `/etc/xdg/foot/foot.ini` includes it.
const TERMINAL: &str = "/usr/bin/foot";
const TERMINAL_FILE: &str = "terminal.ini";

/// Where GTK apps (and Flatpaks, through the settings portal) find the light or dark choice.
const GTK_SCHEMA: &str = "org.gnome.desktop.interface";

pub fn set_dark_mode(dark: bool) {
    if let Err(err) = set_terminals(dark) {
        log::warn!("can't switch the Terminal: {err:#}");
    }
    if let Err(err) = set_gtk(dark) {
        log::warn!("can't switch GTK apps: {err:#}");
    }
}

/// The file with the colors that follow the user's accent, for programs that aren't written in Rust,
/// like the browser: `{"light": {"text": "rgb(…)", …}, "dark": {…}}`, with the names of tokens.css.
const COLORS_FILE: &str = "colors.json";

/// Without an accent of the user's own there is no file, and everyone's colors are right as they are.
pub fn set_colors(dir: &Path, accent: Option<Accent>) -> anyhow::Result<()> {
    let path = dir.join(COLORS_FILE);
    let Some(accent) = accent else {
        return match fs::remove_file(&path) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => Err(err.into()),
            _ => Ok(()),
        };
    };
    let colors = |dark| {
        let named = Palette::of(dark, Some(accent)).named();
        let css = |c: Color| {
            let byte = |v: f32| (v * 255.).round() as u8;
            let (r, g, b) = (byte(c.r), byte(c.g), byte(c.b));
            format!("rgb({r} {g} {b} / {:.3})", c.a)
        };
        let named = named.map(|(name, color)| (name.to_owned(), css(color).into()));
        serde_json::Value::Object(named.into_iter().collect())
    };
    let text = serde_json::json!({ "light": colors(false), "dark": colors(true) }).to_string();
    if fs::read_to_string(&path).is_ok_and(|now| now == text) {
        return Ok(());
    }
    fs::create_dir_all(dir)?;
    let tmp = dir.join(".colors.json.tmp");
    fs::write(&tmp, text).with_context(|| format!("can't write {}", tmp.display()))?;
    fs::rename(&tmp, &path).with_context(|| format!("can't replace {}", path.display()))
}

/// New Terminals read the file; open ones switch on a signal. Nothing happens if the file
/// already says so (writing it also wakes the settings watcher, which must then find no change).
fn set_terminals(dark: bool) -> anyhow::Result<()> {
    let text = format!(
        "# Written by Porcelain from settings.json (appearance: dark_mode).\n\
         [main]\ninitial-color-theme={}\n",
        if dark { "dark" } else { "light" }
    );
    let path = config::dir().join(TERMINAL_FILE);
    if fs::read_to_string(&path).is_ok_and(|now| now == text) {
        return Ok(());
    }
    let tmp = config::dir().join(".terminal.ini.tmp");
    fs::write(&tmp, text).with_context(|| format!("can't write {}", tmp.display()))?;
    fs::rename(&tmp, &path).with_context(|| format!("can't replace {}", path.display()))?;

    // foot(1), "Signals": USR1 switches to its dark colors, USR2 to its light ones.
    let signal = if dark { Signal::USR1 } else { Signal::USR2 };
    for pid in terminals(signal)? {
        if let Err(err) = kill_process(pid, signal) {
            log::warn!("can't switch Terminal {pid:?}: {err}");
        }
    }
    Ok(())
}

/// The user's open Terminals. One that is still starting would be ended by the signal, so only
/// those that already handle it count.
fn terminals(signal: Signal) -> io::Result<Vec<Pid>> {
    let mut found = Vec::new();
    for entry in fs::read_dir("/proc")?.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse().ok())
            .and_then(Pid::from_raw)
        else {
            continue;
        };
        let dir = entry.path();
        let ours = entry.metadata().is_ok_and(|m| m.uid() == getuid().as_raw());
        if ours
            && fs::read_link(dir.join("exe")).is_ok_and(|exe| exe == Path::new(TERMINAL))
            && fs::read_to_string(dir.join("status")).is_ok_and(|s| catches(&s, signal))
        {
            found.push(pid);
        }
    }
    Ok(found)
}

/// Whether a process has a handler for `signal`, from its `/proc/PID/status`.
fn catches(status: &str, signal: Signal) -> bool {
    status
        .lines()
        .find_map(|line| line.strip_prefix("SigCgt:"))
        .and_then(|mask| u64::from_str_radix(mask.trim(), 16).ok())
        .is_some_and(|mask| mask & (1 << (signal.as_raw() - 1)) != 0)
}

fn set_gtk(dark: bool) -> anyhow::Result<()> {
    let scheme = if dark { "prefer-dark" } else { "prefer-light" };
    set_gsetting("color-scheme", scheme)?;
    // GTK 3 apps don't follow color-scheme, only the theme's name. One the user picked stays.
    let (from, to) = if dark {
        ("Adwaita", "Adwaita-dark")
    } else {
        ("Adwaita-dark", "Adwaita")
    };
    if gsetting("gtk-theme")? == from {
        set_gsetting("gtk-theme", to)?;
    }
    Ok(())
}

fn gsetting(key: &str) -> anyhow::Result<String> {
    let output = Command::new("gsettings")
        .args(["get", GTK_SCHEMA, key])
        .output()
        .context("can't run gsettings")?;
    anyhow::ensure!(output.status.success(), "gsettings: {}", output.status);
    // Strings come in quotes.
    let value = String::from_utf8_lossy(&output.stdout);
    Ok(value.trim().trim_matches('\'').to_owned())
}

fn set_gsetting(key: &str, value: &str) -> anyhow::Result<()> {
    if gsetting(key)? == value {
        return Ok(());
    }
    let status = Command::new("gsettings")
        .args(["set", GTK_SCHEMA, key, value])
        .status()
        .context("can't run gsettings")?;
    anyhow::ensure!(status.success(), "gsettings: {status}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_for_the_browser() {
        let dir = std::env::temp_dir().join(format!("porcelain-colors-{}", std::process::id()));
        let path = dir.join(COLORS_FILE);
        set_colors(&dir, None).unwrap();
        set_colors(&dir, Accent::parse("#A3485E")).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        let colors: serde_json::Value = serde_json::from_str(&text).unwrap();
        for mode in ["light", "dark"] {
            let accent = colors[mode]["accent"].as_str().unwrap();
            assert!(accent.starts_with("rgb("), "{accent}");
            assert!(colors[mode]["window-tint"].is_string());
        }
        set_colors(&dir, None).unwrap();
        assert!(!path.exists());
        fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn only_signals_processes_that_handle_it() {
        // Bit 9 is USR1 (10), bit 11 is USR2 (12).
        let status = |mask: &str| format!("Name:\tfoot\nSigIgn:\tffffffff\nSigCgt:\t{mask}\n");
        assert!(catches(&status("0000000000000200"), Signal::USR1));
        assert!(!catches(&status("0000000000000200"), Signal::USR2));
        assert!(catches(&status("0000000000000a00"), Signal::USR2));
        assert!(!catches(&status("0000000000000000"), Signal::USR1));
        assert!(!catches("Name:\tfoot\n", Signal::USR1));
    }
}
