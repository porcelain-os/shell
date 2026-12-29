//! Displays: what niri reports, and the changes that bring them to the settings file.

use std::collections::HashMap;

use porcelain_ui::config::{Display, Settings};
use serde::Deserialize;
use serde_json::{Value, json};

/// The parts of niri's `Output` the settings use.
#[derive(Debug, Clone, Deserialize)]
pub struct Output {
    /// The display's own name, like "U2720Q".
    #[serde(default)]
    pub model: String,
    pub modes: Vec<Mode>,
    pub current_mode: Option<usize>,
    pub logical: Option<Logical>,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq)]
pub struct Mode {
    pub width: u16,
    pub height: u16,
    /// Millihertz.
    pub refresh_rate: u32,
    #[serde(default)]
    pub is_preferred: bool,
    /// The display doesn't offer it itself: the graphics chip fits it to the display.
    #[serde(skip)]
    pub fitted: bool,
}

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Logical {
    pub scale: f64,
}

impl Mode {
    pub fn hz(&self) -> f64 {
        f64::from(self.refresh_rate) / 1000.
    }

    fn label(&self) -> String {
        format!(
            "{}x{}@{}",
            self.width,
            self.height,
            (self.hz() * 100.).round() / 100.
        )
    }
}

impl Output {
    pub fn current(&self) -> Option<Mode> {
        self.current_mode.and_then(|i| self.modes.get(i).copied())
    }

    /// The mode to use for a resolution and an optional refresh rate: the closest rate, or the
    /// highest one if there's no rate.
    pub fn find(&self, (width, height): (u16, u16), hz: Option<f64>) -> Option<Mode> {
        let mut candidates: Vec<Mode> = self
            .modes
            .iter()
            .copied()
            .filter(|m| m.width == width && m.height == height)
            .collect();
        match hz {
            Some(hz) => {
                candidates.sort_by(|a, b| (a.hz() - hz).abs().total_cmp(&(b.hz() - hz).abs()))
            }
            None => candidates.sort_by_key(|m| std::cmp::Reverse(m.refresh_rate)),
        }
        candidates.first().copied()
    }
}

/// Whether a display is part of the computer, from its connector's name.
pub fn built_in(id: &str) -> bool {
    ["eDP", "LVDS", "DSI"].iter().any(|c| id.starts_with(c))
}

/// Usual sizes, as wide and as high.
const USUAL: [(u16, u16); 14] = [
    (2560, 1600),
    (2560, 1440),
    (1920, 1200),
    (1920, 1080),
    (1680, 1050),
    (1600, 900),
    (1440, 900),
    (1366, 768),
    (1280, 800),
    (1280, 720),
    (2256, 1504),
    (1920, 1280),
    (1504, 1003),
    (1280, 853),
];

/// A laptop's display only names the one size it has, but its graphics chip fits smaller ones to
/// it. This adds those of the same shape.
fn fit(output: &mut Output) {
    let Some(own) = output.modes.iter().copied().find(|mode| mode.is_preferred) else {
        return;
    };
    let shape = |(width, height): (u16, u16)| f64::from(width) / f64::from(height);
    for (width, height) in USUAL {
        let same = (shape((width, height)) / shape((own.width, own.height)) - 1.).abs() < 0.01;
        let known = output
            .modes
            .iter()
            .any(|m| (m.width, m.height) == (width, height));
        if same && !known && width < own.width {
            output.modes.push(Mode {
                width,
                height,
                is_preferred: false,
                fitted: true,
                ..own
            });
        }
    }
}

/// The connected displays, by name.
pub fn outputs() -> anyhow::Result<HashMap<String, Output>> {
    let reply = porcelain_ui::niri::request(&json!("Outputs"))?;
    let outputs = reply
        .get("Outputs")
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("niri didn't list the outputs"))?;
    let mut outputs: HashMap<String, Output> = serde_json::from_value(outputs)?;
    for (_, output) in outputs.iter_mut().filter(|(id, _)| built_in(id)) {
        fit(output);
    }
    Ok(outputs)
}

/// Adds the connected displays to the settings, with their current resolution and scale, and
/// refreshes the list of resolutions each offers. Settings already in the file stay.
pub fn fill_in(settings: &mut Settings, outputs: &HashMap<String, Output>) {
    for (name, output) in outputs {
        let display = settings.displays.entry(name.clone()).or_insert_with(|| {
            let mut display = Display::default();
            if let Some(mode) = output.current() {
                display.resolution = Some(format!("{}x{}", mode.width, mode.height));
            }
            display.scale = output.logical.map(|l| l.scale);
            display
        });
        let mut available: Vec<String> = Vec::new();
        for mode in &output.modes {
            let label = mode.label();
            if !available.contains(&label) {
                available.push(label);
            }
        }
        display.available = available;
    }
}

/// One change to send to niri.
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    Mode {
        width: u16,
        height: u16,
        hz: f64,
        fitted: bool,
    },
    Scale(f64),
}

impl Change {
    /// niri's `OutputAction`, as JSON.
    pub fn action(&self) -> Value {
        match self {
            Change::Mode {
                width,
                height,
                hz,
                fitted,
            } => {
                let mode = json!({ "width": width, "height": height, "refresh": hz });
                match fitted {
                    true => json!({ "CustomMode": { "mode": mode } }),
                    false => json!({ "Mode": { "mode": { "Specific": mode } } }),
                }
            }
            Change::Scale(scale) => json!({ "Scale": { "scale": { "Specific": scale } } }),
        }
    }
}

/// The smallest and largest scale accepted, as niri's own limits.
pub const SCALE_RANGE: (f64, f64) = (0.5, 4.);

/// What to change on `output` so it matches `display`. Values the display can't do are
/// skipped (with a warning), so a typo never leaves the screen black.
pub fn changes(output: &Output, display: &Display) -> Vec<Change> {
    let mut changes = Vec::new();
    if display.resolution.is_some() {
        match display.size() {
            Some(size) => match output.find(size, display.refresh_rate) {
                Some(mode) if Some(mode) != output.current() => changes.push(Change::Mode {
                    width: mode.width,
                    height: mode.height,
                    hz: mode.hz(),
                    fitted: mode.fitted,
                }),
                Some(_) => {}
                None => log::warn!(
                    "the display doesn't offer {:?}; see \"available\"",
                    display.resolution
                ),
            },
            None => log::warn!("resolution {:?} isn't WIDTHxHEIGHT", display.resolution),
        }
    }
    if let Some(scale) = display.scale {
        if !(SCALE_RANGE.0..=SCALE_RANGE.1).contains(&scale) {
            log::warn!("scale {scale} is outside {SCALE_RANGE:?}");
        } else if output
            .logical
            .is_none_or(|l| (l.scale - scale).abs() > 0.001)
        {
            changes.push(Change::Scale(scale));
        }
    }
    changes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output() -> Output {
        let mode = |width, height, refresh_rate, is_preferred| Mode {
            width,
            height,
            refresh_rate,
            is_preferred,
            fitted: false,
        };
        Output {
            model: String::new(),
            modes: vec![
                mode(2560, 1600, 60000, true),
                mode(1920, 1080, 60000, false),
                mode(1920, 1080, 144000, false),
                mode(1280, 800, 59810, false),
            ],
            current_mode: Some(0),
            logical: Some(Logical { scale: 1.5 }),
        }
    }

    fn display(resolution: Option<&str>, hz: Option<f64>, scale: Option<f64>) -> Display {
        Display {
            resolution: resolution.map(str::to_owned),
            refresh_rate: hz,
            scale,
            available: Vec::new(),
        }
    }

    #[test]
    fn nothing_changes_when_it_matches() {
        assert!(changes(&output(), &display(Some("2560x1600"), None, Some(1.5))).is_empty());
        assert!(changes(&output(), &display(None, None, None)).is_empty());
    }

    #[test]
    fn picks_the_highest_rate_or_the_closest() {
        assert_eq!(
            changes(&output(), &display(Some("1920x1080"), None, None)),
            [Change::Mode {
                width: 1920,
                height: 1080,
                hz: 144.,
                fitted: false
            }]
        );
        assert_eq!(
            changes(
                &output(),
                &display(Some("1920x1080"), Some(59.9), Some(1.0))
            ),
            [
                Change::Mode {
                    width: 1920,
                    height: 1080,
                    hz: 60.,
                    fitted: false
                },
                Change::Scale(1.0)
            ]
        );
    }

    #[test]
    fn skips_what_the_display_cant_do() {
        assert!(changes(&output(), &display(Some("1024x768"), None, Some(9.))).is_empty());
        assert!(changes(&output(), &display(Some("big"), None, None)).is_empty());
    }

    #[test]
    fn a_laptops_display_gets_smaller_sizes() {
        let mode = |width, height, is_preferred| Mode {
            width,
            height,
            refresh_rate: 60010,
            is_preferred,
            fitted: false,
        };
        let mut laptop = output();
        laptop.modes = vec![mode(1920, 1080, true)];
        fit(&mut laptop);
        let sizes: Vec<_> = laptop.modes.iter().map(|m| (m.width, m.height)).collect();
        let expected = [(1920, 1080), (1600, 900), (1366, 768), (1280, 720)];
        assert_eq!(sizes, expected);
        let changes = changes(&laptop, &display(Some("1600x900"), None, None));
        assert_eq!(
            changes[0].action(),
            json!({"CustomMode": {"mode": {"width": 1600, "height": 900, "refresh": 60.01}}})
        );
        // One that is in use is in niri's list, and stays there once.
        laptop.modes = vec![mode(1920, 1080, true), mode(1600, 900, false)];
        fit(&mut laptop);
        assert_eq!(laptop.modes.len(), 4);
        laptop.modes = vec![mode(1920, 1200, true)];
        fit(&mut laptop);
        let last = laptop.modes.last().unwrap();
        assert_eq!((last.width, last.height), (1280, 800));
    }

    #[test]
    fn fills_in_new_displays_and_keeps_edits() {
        let mut settings = Settings::default();
        settings
            .displays
            .insert("eDP-1".into(), display(Some("1280x800"), None, Some(1.25)));
        let outputs: HashMap<String, Output> =
            [("eDP-1".into(), output()), ("HDMI-A-1".into(), output())].into();
        fill_in(&mut settings, &outputs);
        let laptop = &settings.displays["eDP-1"];
        assert_eq!(laptop.resolution.as_deref(), Some("1280x800"));
        assert_eq!(laptop.scale, Some(1.25));
        assert_eq!(laptop.available[0], "2560x1600@60");
        assert_eq!(laptop.available[3], "1280x800@59.81");
        let tv = &settings.displays["HDMI-A-1"];
        assert_eq!(tv.resolution.as_deref(), Some("2560x1600"));
        assert_eq!(tv.scale, Some(1.5));
    }

    #[test]
    fn actions_are_niris_json() {
        assert_eq!(
            Change::Scale(1.25).action(),
            json!({"Scale": {"scale": {"Specific": 1.25}}})
        );
        assert_eq!(
            Change::Mode {
                width: 1920,
                height: 1080,
                hz: 60.,
                fitted: false
            }
            .action(),
            json!({"Mode": {"mode": {"Specific": {"width": 1920, "height": 1080, "refresh": 60.0}}}})
        );
    }
}
