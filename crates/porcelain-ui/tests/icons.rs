//! Every icon the shell draws has the shape of its original in `icons/`: Feather's, or Lucide's
//! where Feather has none. Both are drawn 40 times bigger with a hair-thin line and compared.

use std::path::Path;

use porcelain_ui::paint::{self, Icon};
use porcelain_ui::theme::Color;

/// Pixels per unit of the icons' 24 x 24 grid.
const UNIT: usize = 40;
const SIDE: usize = 24 * UNIT;
/// How far a line may be from the original's, in pixels: 3 are 1/13 of a unit, so less than a
/// tenth of a pixel on screen. Icons are drawn on whole pixels, so half a pixel is normal.
const NEAR: usize = 3;

/// Every icon, and its original.
const ALL: [(Icon, &str); 46] = [
    (Icon::Check, "feather/check"),
    (Icon::Ethernet, "lucide/ethernet-port"),
    (Icon::Headphones, "feather/headphones"),
    (Icon::Keyboard, "lucide/keyboard"),
    (Icon::Lock, "feather/lock"),
    (Icon::Mic, "feather/mic"),
    (Icon::MicOff, "feather/mic-off"),
    (Icon::Moon, "feather/moon"),
    (Icon::Sunset, "feather/sunset"),
    (Icon::Speaker, "feather/speaker"),
    (Icon::Sun, "feather/sun"),
    (Icon::ToggleRight, "feather/toggle-right"),
    (Icon::Wifi, "feather/wifi"),
    (Icon::WifiOff, "feather/wifi-off"),
    (Icon::Volume, "feather/volume"),
    (Icon::Volume1, "feather/volume-1"),
    (Icon::Volume2, "feather/volume-2"),
    (Icon::VolumeX, "feather/volume-x"),
    (Icon::Battery, "feather/battery"),
    (Icon::BatteryCharging, "feather/battery-charging"),
    (Icon::Bell, "feather/bell"),
    (Icon::Terminal, "feather/terminal"),
    (Icon::Settings, "feather/settings"),
    (Icon::Folder, "feather/folder"),
    (Icon::HardDrive, "feather/hard-drive"),
    (Icon::Edit3, "feather/edit-3"),
    (Icon::Eye, "feather/eye"),
    (Icon::Globe, "feather/globe"),
    (Icon::Search, "feather/search"),
    (Icon::Square, "feather/square"),
    (Icon::Monitor, "feather/monitor"),
    (Icon::Sidebar, "feather/sidebar"),
    (Icon::Info, "feather/info"),
    (Icon::Menu, "feather/menu"),
    (Icon::Plus, "feather/plus"),
    (Icon::X, "feather/x"),
    (Icon::ChevronDown, "feather/chevron-down"),
    (Icon::ChevronLeft, "feather/chevron-left"),
    (Icon::ChevronRight, "feather/chevron-right"),
    (Icon::Activity, "feather/activity"),
    (Icon::Power, "feather/power"),
    (Icon::RefreshCw, "feather/refresh-cw"),
    (Icon::ExternalLink, "feather/external-link"),
    (Icon::Pin, "lucide/pin"),
    (Icon::PinOff, "lucide/pin-off"),
    (Icon::Trash2, "feather/trash-2"),
];

fn root() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
}

fn original(name: &str) -> String {
    let path = root().join("icons").join(name).with_extension("svg");
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The pixels a line covers clearly, and all it touches.
struct Lines {
    clear: Vec<bool>,
    touched: Vec<bool>,
}

impl Lines {
    fn new(alpha: impl Iterator<Item = u8>) -> Self {
        let (clear, touched) = alpha.map(|a| (a > 100, a > 20)).unzip();
        Self { clear, touched }
    }

    /// The first clear pixel with nothing of `other` near it.
    fn stray(&self, other: &Self) -> Option<(usize, usize)> {
        (0..SIDE * SIDE)
            .filter(|&i| self.clear[i])
            .map(|i| (i % SIDE, i / SIDE))
            .find(|&(x, y)| {
                let around = |v: usize| v.saturating_sub(NEAR)..(v + NEAR + 1).min(SIDE);
                !around(y).any(|y| around(x).any(|x| other.touched[y * SIDE + x]))
            })
    }
}

fn ours(icon: Icon) -> Lines {
    let mut image = paint::icon_sized(icon, SIDE as f64, 1., Color::hex(0), None).unwrap();
    let stride = image.stride() as usize;
    let data = image.data().unwrap();
    Lines::new((0..SIDE * SIDE).map(|i| data[i / SIDE * stride + i % SIDE * 4 + 3]))
}

fn theirs(name: &str) -> Lines {
    let svg = original(name);
    let thin = svg.replace("stroke-width=\"2\"", "stroke-width=\"0.05\"");
    assert_ne!(svg, thin, "{name}'s lines are 2 wide");
    let tree = resvg::usvg::Tree::from_str(&thin, &Default::default()).unwrap();
    let mut map = resvg::tiny_skia::Pixmap::new(SIDE as u32, SIDE as u32).unwrap();
    let bigger = resvg::tiny_skia::Transform::from_scale(UNIT as f32, UNIT as f32);
    resvg::render(&tree, bigger, &mut map.as_mut());
    Lines::new(map.pixels().iter().map(|p| p.alpha()))
}

#[test]
fn icons_have_their_originals_shape() {
    for (icon, name) in ALL {
        let (ours, theirs) = (ours(icon), theirs(name));
        for (what, stray) in [
            ("has a line that isn't in", ours.stray(&theirs)),
            ("misses a line of", theirs.stray(&ours)),
        ] {
            if let Some((x, y)) = stray {
                let at = |v: usize| v as f64 / UNIT as f64;
                panic!(
                    "{icon:?} {what} icons/{name}.svg, at {:.1} {:.1}",
                    at(x),
                    at(y)
                );
            }
        }
    }
}

/// Circles stay round at the sizes and scales that the screen has: the magnifier is the same
/// when it's turned over its handle.
#[test]
fn the_magnifier_is_round() {
    for size in 12..=32 {
        for scale in [1., 1.25, 1.5, 1.75, 2.] {
            let mut image =
                paint::icon_sized(Icon::Search, f64::from(size), scale, Color::hex(0), None)
                    .unwrap();
            let (side, stride) = (image.width() as usize, image.stride() as usize);
            let data = image.data().unwrap();
            let at = |x: usize, y: usize| data[y * stride + x * 4 + 3];
            for y in 0..side {
                for x in 0..y {
                    // Cairo's own rounding.
                    let apart = at(x, y).abs_diff(at(y, x));
                    assert!(apart < 24, "{size} at {scale}: {apart} at {x} {y}");
                }
            }
        }
    }
}

/// A half circle stays one when its ends move to whole pixels: the lock isn't squashed.
#[test]
fn the_lock_is_as_high_as_it_should_be() {
    for size in 12..=32 {
        for scale in [1., 1.25, 1.5, 1.75, 2.] {
            let mut image =
                paint::icon_sized(Icon::Lock, f64::from(size), scale, Color::hex(0), None).unwrap();
            let (side, stride) = (image.width() as usize, image.stride() as usize);
            let data = image.data().unwrap();
            // The middle of the line at the top, on the grid at 2, and that of the body, at 11.
            let column: Vec<_> = (0..side)
                .map(|y| f64::from(data[y * stride + side / 2 * 4 + 3]))
                .collect();
            let line = |from: usize| {
                let start = (from..side).find(|&y| column[y] > 0.).unwrap();
                let end = (start..side).find(|&y| column[y] == 0.).unwrap();
                let all: f64 = column[start..end].iter().sum();
                let middle = (start..end).map(|y| (y as f64 + 0.5) * column[y]);
                (middle.sum::<f64>() / all, end)
            };
            let (top, end) = line(0);
            let (body, _) = line(end);
            let off = (body - top) - 9. * side as f64 / 24.;
            // Half a pixel for the ends, half a pixel for the width.
            assert!(off.abs() < 1.1, "{size} at {scale}: {off}");
        }
    }
}

#[test]
fn no_icon_is_left_out() {
    let source = include_str!("../src/paint.rs");
    let icons = source.split("pub enum Icon {").nth(1).unwrap();
    for name in icons
        .split('}')
        .next()
        .unwrap()
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("//"))
        .map(|line| line.trim_end_matches(','))
    {
        assert!(
            ALL.iter().any(|(icon, _)| format!("{icon:?}") == name),
            "Icon::{name} has no original in this test"
        );
    }
}

/// The icon files that are installed: an original in the text color.
#[test]
fn installed_icons_are_their_originals() {
    for entry in std::fs::read_dir(root().join("data")).unwrap().flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "svg") {
            continue;
        }
        let file = std::fs::read_to_string(&path).unwrap();
        // The comment on top says which icon it is.
        let name = file.split('"').nth(1).unwrap();
        let icon = file.split_once("-->").unwrap().1.trim();
        let expected = original(&format!("feather/{name}"))
            .replace(&format!(" class=\"feather feather-{name}\""), "")
            .replace("currentColor", "#223149");
        assert_eq!(icon, expected, "{} isn't Feather's", path.display());
    }
}
