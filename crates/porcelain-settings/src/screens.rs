//! What the Displays page offers for a display, and what a choice means for the settings file.

use porcelain_settings::displays::{Mode, Output, SCALE_RANGE, built_in};
use porcelain_ui::config::Display;
use porcelain_ui::theme::token::{settings, title_bar};

/// The sizes offered, as niri's scale.
const SCALES: [f64; 4] = [1., 1.25, 1.5, 2.];

/// One display as the page shows it: every list with the index of the current choice.
#[derive(Debug, Clone, PartialEq)]
pub struct Screen {
    pub id: String,
    pub name: String,
    pub resolutions: Vec<(u16, u16)>,
    pub resolution_labels: Vec<String>,
    pub resolution: Option<usize>,
    pub rates: Vec<f64>,
    pub rate_labels: Vec<String>,
    pub rate: Option<usize>,
    pub scales: Vec<f64>,
    pub scale: Option<usize>,
}

/// The connected displays in the page's order: the built-in one first, then by connector.
pub fn order(ids: &mut [String]) {
    ids.sort_by_key(|id| (!built_in(id), id.clone()));
}

fn name(id: &str, output: &Output) -> String {
    let model = output.model.trim();
    if built_in(id) {
        "Built-in display".to_owned()
    } else if model.is_empty() || model.eq_ignore_ascii_case("unknown") {
        format!("Display {id}")
    } else {
        model.to_owned()
    }
}

/// The mode the settings ask for, or the one in use if they ask for none the display has.
fn mode(output: &Output, display: &Display) -> Option<Mode> {
    display
        .size()
        .and_then(|size| output.find(size, display.refresh_rate))
        .or_else(|| output.current())
}

/// Whether the desktop still has room for this window at `scale`, so a size can be undone.
fn fits((width, height): (u16, u16), scale: f64) -> bool {
    f64::from(width) / scale >= settings::WIDTH
        && f64::from(height) / scale >= settings::HEIGHT + title_bar::HEIGHT
}

fn same(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.001
}

/// The rates as whole numbers, or with decimals where two would look the same (59.94 and 60).
fn rate_labels(rates: &[f64]) -> Vec<String> {
    rates
        .iter()
        .map(|hz| {
            let alone = rates.iter().filter(|r| r.round() == hz.round()).count() == 1;
            if alone {
                format!("{} Hz", hz.round())
            } else {
                format!("{} Hz", (hz * 100.).round() / 100.)
            }
        })
        .collect()
}

pub fn screen(id: &str, output: &Output, display: &Display) -> Screen {
    let mut resolutions: Vec<(u16, u16)> =
        output.modes.iter().map(|m| (m.width, m.height)).collect();
    resolutions.sort_by_key(|&size| std::cmp::Reverse(size));
    resolutions.dedup();
    let best = output.modes.iter().find(|m| m.is_preferred);
    let resolution_labels = resolutions
        .iter()
        .map(|&(w, h)| {
            let best = best.is_some_and(|m| (m.width, m.height) == (w, h));
            format!("{w} × {h}{}", if best { " (best)" } else { "" })
        })
        .collect();

    let mode = mode(output, display);
    let size = mode.map(|m| (m.width, m.height));
    let mut rates: Vec<f64> = output
        .modes
        .iter()
        .filter(|m| Some((m.width, m.height)) == size)
        .map(Mode::hz)
        .collect();
    rates.sort_by(|a, b| b.total_cmp(a));
    rates.dedup_by(|a, b| (*a - *b).abs() < 0.01);

    let scale = display
        .scale
        .filter(|s| (SCALE_RANGE.0..=SCALE_RANGE.1).contains(s))
        .or(output.logical.map(|l| l.scale));
    let mut scales: Vec<f64> = SCALES
        .into_iter()
        .filter(|&s| scale.is_some_and(|c| same(c, s)) || size.is_none_or(|size| fits(size, s)))
        .collect();
    // A size set by hand, or picked by niri, is shown too.
    if let Some(scale) = scale
        && !scales.iter().any(|&s| same(s, scale))
    {
        scales.push(scale);
        scales.sort_by(f64::total_cmp);
    }

    Screen {
        id: id.to_owned(),
        name: name(id, output),
        resolution: resolutions.iter().position(|&r| Some(r) == size),
        resolution_labels,
        resolutions,
        rate: rates
            .iter()
            .position(|&r| mode.is_some_and(|m| (m.hz() - r).abs() < 0.01)),
        rate_labels: rate_labels(&rates),
        rates,
        scale: scale.and_then(|c| scales.iter().position(|&s| same(s, c))),
        scales,
    }
}

impl Screen {
    pub fn scale_labels(&self) -> Vec<String> {
        self.scales
            .iter()
            .map(|s| format!("{}%", (s * 100.).round()))
            .collect()
    }

    /// Picks a resolution: at its highest refresh rate, and smaller if the current size would
    /// leave no room for this window.
    pub fn pick_resolution(&self, index: usize, display: &mut Display) {
        let Some(&(width, height)) = self.resolutions.get(index) else {
            return;
        };
        display.resolution = Some(format!("{width}x{height}"));
        display.refresh_rate = None;
        let scale = self.scale.map(|i| self.scales[i]);
        if let Some(scale) = scale
            && !fits((width, height), scale)
        {
            let largest = SCALES.into_iter().rfind(|&s| fits((width, height), s));
            display.scale = Some(largest.unwrap_or(SCALES[0]).min(scale));
        }
    }

    pub fn pick_rate(&self, index: usize, display: &mut Display) {
        let Some(&rate) = self.rates.get(index) else {
            return;
        };
        // The rate belongs to the resolution it was offered for.
        if let Some((width, height)) = self.resolution.map(|i| self.resolutions[i]) {
            display.resolution = Some(format!("{width}x{height}"));
        }
        display.refresh_rate = Some((rate * 1000.).round() / 1000.);
    }

    /// What brings back the mode that is in use now, whatever `display` leaves to niri.
    pub fn as_now(&self, display: &Display) -> Display {
        let mut before = display.clone();
        if let Some((width, height)) = self.resolution.map(|i| self.resolutions[i]) {
            before.resolution = Some(format!("{width}x{height}"));
        }
        if let Some(rate) = self.rate {
            self.pick_rate(rate, &mut before);
        }
        before
    }

    pub fn pick_scale(&self, index: usize, display: &mut Display) {
        if let Some(&scale) = self.scales.get(index) {
            display.scale = Some(scale);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use porcelain_settings::displays::Logical;

    fn output() -> Output {
        let mode = |width, height, refresh_rate, is_preferred| Mode {
            width,
            height,
            refresh_rate,
            is_preferred,
            fitted: false,
        };
        Output {
            model: "U2720Q".to_owned(),
            modes: vec![
                mode(1280, 720, 60000, false),
                mode(1920, 1080, 59940, false),
                mode(1920, 1080, 60000, true),
                mode(1920, 1080, 144000, false),
            ],
            current_mode: Some(2),
            logical: Some(Logical { scale: 1.25 }),
        }
    }

    #[test]
    fn shows_what_the_display_does_now() {
        let screen = screen("HDMI-A-1", &output(), &Display::default());
        assert_eq!(screen.name, "U2720Q");
        assert_eq!(
            screen.resolution_labels,
            ["1920 × 1080 (best)", "1280 × 720"]
        );
        assert_eq!(screen.resolution, Some(0));
        assert_eq!(screen.rate_labels, ["144 Hz", "60 Hz", "59.94 Hz"]);
        assert_eq!(screen.rate, Some(1));
        assert_eq!(screen.scale_labels(), ["100%", "125%", "150%", "200%"]);
        assert_eq!(screen.scale, Some(1));
    }

    #[test]
    fn follows_the_settings_file() {
        let display = Display {
            resolution: Some("1280x720".to_owned()),
            scale: Some(1.1),
            ..Display::default()
        };
        let screen = screen("eDP-1", &output(), &display);
        assert_eq!(screen.name, "Built-in display");
        assert_eq!(screen.resolution, Some(1));
        assert_eq!(screen.rate_labels, ["60 Hz"]);
        // 1280 × 720 has no room for this window at 200%; the file's own 110% is listed.
        assert_eq!(screen.scale_labels(), ["100%", "110%", "125%", "150%"]);
        assert_eq!(screen.scale, Some(1));
    }

    #[test]
    fn a_smaller_resolution_keeps_room_for_the_window() {
        let mut display = Display {
            scale: Some(2.),
            refresh_rate: Some(144.),
            ..Display::default()
        };
        let screen = screen("eDP-1", &output(), &display);
        screen.pick_resolution(1, &mut display);
        assert_eq!(display.resolution.as_deref(), Some("1280x720"));
        assert_eq!(display.refresh_rate, None);
        assert_eq!(display.scale, Some(1.5));
    }

    #[test]
    fn a_rate_keeps_its_resolution() {
        let mut display = Display::default();
        let screen = screen("eDP-1", &output(), &display);
        screen.pick_rate(2, &mut display);
        assert_eq!(display.resolution.as_deref(), Some("1920x1080"));
        assert_eq!(display.refresh_rate, Some(59.94));
        // A choice that isn't there changes nothing.
        screen.pick_rate(9, &mut display);
        assert_eq!(display.refresh_rate, Some(59.94));
    }

    #[test]
    fn going_back_is_going_back_to_what_was_there() {
        // Nothing was chosen yet: niri took the best mode, at 60 Hz, though there is a faster one.
        let now = screen("eDP-1", &output(), &Display::default());
        let before = now.as_now(&Display::default());
        let mut display = before.clone();
        now.pick_resolution(1, &mut display);
        assert_ne!(display, before);
        let back = screen("eDP-1", &output(), &before);
        assert_eq!((back.resolution, back.rate), (now.resolution, now.rate));
    }

    #[test]
    fn the_built_in_display_comes_first() {
        let mut ids = vec!["DP-2".to_owned(), "eDP-1".to_owned(), "DP-1".to_owned()];
        order(&mut ids);
        assert_eq!(ids, ["eDP-1", "DP-1", "DP-2"]);
    }
}
