//! The lock screen: swaylock, in Porcelain's colors, until Porcelain has its own.

use std::io::PipeReader;
use std::os::fd::{AsFd, AsRawFd as _, BorrowedFd, OwnedFd};
use std::process::{Child, Command};
use std::time::Duration;

use anyhow::{Context as _, bail};
use porcelain_ui::theme::token::{DARK, LIGHT, font};
use porcelain_ui::theme::{Color, Palette};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::process::{Pid, PidfdFlags, pidfd_open};

const PROGRAM: &str = "swaylock";

/// logind waits 5 seconds before it goes to sleep regardless (`InhibitDelayMaxSec`).
const PATIENCE: Duration = Duration::from_secs(4); // not a design value

#[derive(Default)]
pub struct Lock {
    screen: Option<Screen>,
}

struct Screen {
    child: Child,
    /// Readable once it has ended.
    ended: OwnedFd,
}

/// How a lock screen went away.
#[derive(Debug, PartialEq, Eq)]
pub enum Ended {
    /// With the password.
    Unlocked,
    /// It crashed. niri keeps the screen locked, so another one is needed to get back in.
    Crashed,
}

impl Lock {
    /// Locks the screen, and returns once nothing of the desktop is visible.
    pub fn lock(&mut self, dark: bool) -> anyhow::Result<()> {
        if self.screen.is_some() {
            return Ok(());
        }
        let (locked, tell) = std::io::pipe()?;
        // The lock screen inherits this end; the other one stays here.
        rustix::io::fcntl_setfd(&tell, rustix::io::FdFlags::empty())?;
        let mut child = Command::new(PROGRAM)
            .args(["--ready-fd", &tell.as_raw_fd().to_string()])
            .args(look(if dark { &DARK } else { &LIGHT }))
            .spawn()
            .with_context(|| format!("can't start {PROGRAM}"))?;
        drop(tell);
        let ended = Pid::from_raw(child.id().cast_signed())
            .context("no process id")
            .and_then(|pid| Ok(pidfd_open(pid, PidfdFlags::empty())?));
        let ended = match ended {
            Ok(ended) => ended,
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(err);
            }
        };
        let ready = is_locked(&locked);
        if matches!(ready, Ok(true)) {
            self.screen = Some(Screen { child, ended });
            return Ok(());
        }
        if matches!(child.try_wait(), Ok(None)) && matches!(ready, Ok(false)) {
            // Slow, but it may still get there: keep it.
            self.screen = Some(Screen { child, ended });
            bail!("{PROGRAM} isn't ready after {PATIENCE:?}");
        }
        // It ended by itself. The usual reason is that the screen is locked already.
        let status = child.wait()?;
        bail!("{PROGRAM} ended with {status}; is the screen locked already?")
    }

    pub fn is_locked(&self) -> bool {
        self.screen.is_some()
    }

    /// Readable when the lock screen has ended.
    pub fn fd(&self) -> Option<BorrowedFd<'_>> {
        self.screen.as_ref().map(|screen| screen.ended.as_fd())
    }

    /// Looks after the lock screen that has ended.
    pub fn ended(&mut self) -> Option<Ended> {
        let status = match self.screen.as_mut()?.child.try_wait() {
            Ok(None) => return None,
            Ok(Some(status)) => status,
            Err(err) => {
                log::warn!("lost the lock screen: {err}");
                self.screen = None;
                return Some(Ended::Crashed);
            }
        };
        self.screen = None;
        Some(if status.success() {
            Ended::Unlocked
        } else {
            log::warn!("{PROGRAM} ended with {status}");
            Ended::Crashed
        })
    }
}

/// Waits for the lock screen's word that it covers everything. An error means it closed the pipe
/// without one.
fn is_locked(pipe: &PipeReader) -> anyhow::Result<bool> {
    let mut fds = [PollFd::new(pipe, PollFlags::IN)];
    let patience = Timespec::try_from(PATIENCE)?;
    if poll(&mut fds, Some(&patience))? == 0 {
        return Ok(false);
    }
    let mut word = [0];
    if rustix::io::read(pipe, &mut word)? == 0 {
        bail!("no word from {PROGRAM}");
    }
    Ok(true)
}

/// Every color swaylock has, from Porcelain's palette, and the interface font.
fn look(palette: &Palette) -> Vec<String> {
    let over = |color: Color| {
        // On the background, so that nothing shines through where shapes meet.
        palette.desktop_bottom.mix(color.with_alpha(1.), color.a)
    };
    let hex = |color: Color| {
        let byte = |channel: f32| (channel * 255.).round() as u8;
        format!(
            "{:02x}{:02x}{:02x}",
            byte(color.r),
            byte(color.g),
            byte(color.b)
        )
    };
    let text = palette.text;
    let mut arguments = vec![format!("--font={}", font::FAMILY)];
    // The states: at rest, cleared, Caps Lock, checking the password, and a wrong one.
    for (state, ring) in [
        ("", palette.track),
        ("-clear", palette.track),
        ("-caps-lock", palette.status_yellow),
        ("-ver", palette.accent),
        ("-wrong", palette.status_red),
    ] {
        for (part, color) in [
            ("inside", palette.desktop_top),
            ("line", palette.desktop_top),
            ("ring", ring),
            ("text", text),
        ] {
            arguments.push(format!("--{part}{state}-color={}", hex(over(color))));
        }
    }
    for (part, color) in [
        ("color", palette.desktop_bottom),
        ("key-hl-color", palette.accent),
        ("bs-hl-color", palette.secondary_text),
        ("caps-lock-key-hl-color", palette.accent),
        ("caps-lock-bs-hl-color", palette.secondary_text),
        ("separator-color", palette.desktop_top),
        ("layout-bg-color", palette.desktop_top),
        ("layout-border-color", palette.desktop_top),
        ("layout-text-color", text),
    ] {
        arguments.push(format!("--{part}={}", hex(over(color))));
    }
    // Something to look at before the first key, so it isn't taken for a broken screen.
    arguments.push("--indicator-idle-visible".to_owned());
    arguments
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_color_is_left_to_swaylock() {
        // Every color option of `swaylock --help`, version 1.8.6.
        let mut options = vec!["color".to_owned()];
        for state in ["", "-clear", "-caps-lock", "-ver", "-wrong"] {
            for part in ["inside", "line", "ring", "text"] {
                options.push(format!("{part}{state}-color"));
            }
        }
        for option in [
            "bs-hl-color",
            "caps-lock-bs-hl-color",
            "caps-lock-key-hl-color",
            "key-hl-color",
            "layout-bg-color",
            "layout-border-color",
            "layout-text-color",
            "separator-color",
        ] {
            options.push(option.to_owned());
        }
        for palette in [&LIGHT, &DARK] {
            let look = look(palette);
            for option in &options {
                let prefix = format!("--{option}=");
                let color = look.iter().find_map(|a| a.strip_prefix(&prefix));
                assert!(color.is_some_and(|c| c.len() == 6), "{option}");
            }
        }
        assert!(look(&LIGHT).contains(&"--color=eef2f8".to_owned()));
        assert!(look(&DARK).contains(&"--ring-wrong-color=ed6666".to_owned()));
    }
}
