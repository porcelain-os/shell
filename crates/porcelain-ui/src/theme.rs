//! Colors and sizes from the Porcelain design deck.
//!
//! Colors come from the deck's Color Palette and Glass Material slides. Sizes the deck doesn't
//! give were measured from its Prototype Desktop slide, scaled so the bar is [`BAR_HEIGHT`] tall,
//! and put on the 6 px spacing grid.

/// Height of the top bar in logical pixels (the user's choice; the prototype's is about 33).
pub const BAR_HEIGHT: u32 = 30;

/// Space between the screen edges and the outermost items.
pub const EDGE_PADDING: f64 = 18.;

/// The interface font from the deck.
pub const FONT_FAMILY: &str = "Red Hat Display";

/// Date and time.
pub const CLOCK_FONT_SIZE: f64 = 14.;

/// Space between the date and the time ("Tue 9 Dec   13:41").
pub const CLOCK_GAP: f64 = 12.;

/// The battery percentage, a little smaller than the clock as in the prototype.
pub const PERCENT_FONT_SIZE: f64 = 12.;

/// Space between the battery icon and its percentage.
pub const PERCENT_GAP: f64 = 6.;

/// Size of the box each Feather icon (24-unit grid) is drawn into.
pub const ICON_SIZE: f64 = 16.;

/// Stroke width of Feather icons: thin, 1 px ("Decisions from testing").
pub const ICON_STROKE: f64 = 1.;

/// Space between status icons on the right.
pub const ICON_GAP: f64 = 12.;

/// The active workspace's pill and the other workspaces' dots.
pub const PILL_WIDTH: f64 = 24.;
pub const DOT_SIZE: f64 = 8.;
pub const DOT_GAP: f64 = 6.;

/// Inactive workspace dots: the text color at 40%, as measured on the prototype.
pub const INACTIVE_DOT_ALPHA: f32 = 0.4;

/// How far the hover glow spreads around a shape (its blur radius), as on the title bars.
pub const GLOW_RADIUS: f64 = 6.;

/// Hover glow fade times ("Decisions from testing").
pub const HOVER_FADE_IN_MS: u64 = 150;
pub const HOVER_FADE_OUT_MS: u64 = 220;

/// How strong the hover glow is (the user's choice: 35% of the first version), as on the
/// title bars.
pub const GLOW_STRENGTH: f32 = 0.35;

/// A pressed control's glow dims to this fraction.
pub const PRESSED_GLOW: f32 = 0.5;

/// An sRGB color with straight (not premultiplied) alpha.
/// The status menus (glass, 12 px corners per the deck's "Widget cards, menus"). Their inner
/// layout isn't in the deck; it follows the mockup the user approved, on the 6 px grid.
pub const MENU_WIDTH: f64 = 288.;
pub const MENU_RADIUS: f64 = 12.;
/// Space between the bar and a menu.
pub const MENU_GAP: f64 = 6.;
/// Space above the first row and below the last.
pub const MENU_PADDING: f64 = 6.;
/// Where row contents start and end, from the menu's sides.
pub const MENU_INSET: f64 = 18.;
pub const ROW_HEIGHT: f64 = 36.;
/// A section label ("Output") row.
pub const LABEL_ROW_HEIGHT: f64 = 24.;
/// A separator row; its line is inset this much less than the rows.
pub const SEPARATOR_HEIGHT: f64 = 13.;
pub const SEPARATOR_INSET: f64 = 12.;
/// An empty menu's message ("No notifications").
pub const EMPTY_ROW_HEIGHT: f64 = 66.;
pub const MENU_FONT_SIZE: f64 = 14.;
pub const LABEL_FONT_SIZE: f64 = 12.;
/// Space between a row's icon and its text.
pub const ROW_ICON_GAP: f64 = 12.;
/// The Wi-Fi switch.
pub const SWITCH_WIDTH: f64 = 30.;
pub const SWITCH_HEIGHT: f64 = 18.;
pub const SWITCH_KNOB_INSET: f64 = 2.;
/// The Wi-Fi switch slides both ways in 220 ms; its knob stretches 14 to 18 px while pressed.
pub const SWITCH_MS: u64 = 220;
pub const SWITCH_STRETCH: f64 = 4.;
/// A click or scroll on the volume eases the knob and fill.
pub const SLIDER_EASE_MS: u64 = 120;
/// New rows (Wi-Fi networks appearing) fade in; the menu's height eases.
pub const ROW_FADE_MS: u64 = 150;
pub const MENU_RESIZE_MS: u64 = 200;
/// The volume slider, Apple-style: a capsule that fills, its knob as tall as the capsule.
pub const SLIDER_HEIGHT: f64 = 24.;
/// The password field (8 px corners: the deck's "Buttons, search field").
pub const FIELD_HEIGHT: f64 = 30.;
pub const FIELD_RADIUS: f64 = 8.;
pub const FIELD_ROW_HEIGHT: f64 = 42.;
/// At most this many Wi-Fi networks are listed.
pub const MAX_NETWORKS: usize = 8;

// The dock, measured from the deck's Prototype Desktop 1.0 at 1920 x 1080 and put on the 6px
// grid: a compact glass bar centered at the bottom, as wide as what it holds: the launcher
// button, the search field, a thin line, then the apps' icons.

/// The dock's height.
pub const DOCK_HEIGHT: u32 = 60;
/// From the screen's bottom edge.
pub const DOCK_MARGIN: u32 = 12;
/// The deck: windows, dock and widget panel.
pub const DOCK_RADIUS: f64 = 16.;
/// Left and right of the launcher and the last icon.
pub const DOCK_PADDING: f64 = 6.;
/// Each icon's square (its click area); icons float in it, with no box behind.
pub const TILE_SIZE: f64 = 48.;
/// Tiles grow in and narrow away as apps open and close.
pub const TILE_GROW_MS: u64 = 220;
/// The search field.
pub const SEARCH_WIDTH: f64 = 216.;
/// Wider while you type in it, easing over 200 ms.
pub const SEARCH_WIDTH_FOCUSED: f64 = 264.;
pub const SEARCH_RESIZE_MS: u64 = 200;
/// The text caret: its height (it's 1px wide, in the accent color).
pub const CARET_HEIGHT: f64 = 16.;
pub const SEARCH_HEIGHT: f64 = 36.;
/// Its magnifier and text, from the left; the magnifier's size and the gap after it.
pub const SEARCH_INSET: f64 = 12.;
pub const SEARCH_ICON_SIZE: f64 = 14.;
pub const SEARCH_ICON_GAP: f64 = 8.;
/// Space on each side of the search field and the separator.
pub const DOCK_GAP: f64 = 6.;
/// The thin line between the search field and the apps.
pub const DOCK_SEPARATOR_HEIGHT: f64 = 28.;
/// Feather icons in the tiles.
pub const TILE_ICON_SIZE: f64 = 24.;
/// Apps' own (colored) icons.
pub const APP_ICON_SIZE: f64 = 32.;
pub const LOGO_SIZE: f64 = 28.;
/// The running dot under an icon: its size, and its bottom edge from the dock's.
pub const RUNNING_DOT: f64 = 4.;
pub const RUNNING_DOT_BOTTOM: f64 = 3.;
pub const SEARCH_FONT_SIZE: f64 = 14.;

use std::time::Instant;

use crate::motion::{GLIDE, Tween};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const fn hex(rgb: u32) -> Self {
        Self {
            r: ((rgb >> 16) & 0xff) as f32 / 255.,
            g: ((rgb >> 8) & 0xff) as f32 / 255.,
            b: (rgb & 0xff) as f32 / 255.,
            a: 1.,
        }
    }

    pub const fn white(a: f32) -> Self {
        Self {
            r: 1.,
            g: 1.,
            b: 1.,
            a,
        }
    }

    /// This color with its alpha multiplied by `factor`.
    pub fn fade(self, factor: f32) -> Self {
        Self {
            a: self.a * factor,
            ..self
        }
    }

    pub fn premultiplied(self) -> [f32; 4] {
        [self.r * self.a, self.g * self.a, self.b * self.a, self.a]
    }

    /// A stable key for caches.
    pub fn key(self) -> u32 {
        let c = |v: f32| (v.clamp(0., 1.) * 255.).round() as u32;
        (c(self.r) << 24) | (c(self.g) << 16) | (c(self.b) << 8) | c(self.a)
    }
}

/// The deck's colors for one mode.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    pub text: Color,
    pub secondary_text: Color,
    /// White tint over the blur.
    pub glass_tint: Color,
    /// Glass with Reduce transparency.
    pub solid: Color,
    /// Hover glow: the accent.
    pub glow: Color,
    pub accent: Color,
    /// Separators.
    pub line: Color,
    /// The empty part of the slider, the off switch and the password field.
    pub track: Color,
    /// The slider's filled part and knob, and the switch's knob.
    pub fill: Color,
    /// The speaker icon on the slider's fill.
    pub on_fill: Color,
}

pub const LIGHT: Palette = Palette {
    text: Color::hex(0x223149),
    secondary_text: Color::hex(0x516078),
    glass_tint: Color::white(0.55),
    solid: Color::hex(0xF7F9FC),
    // The accent #35577F, as on the title bars.
    glow: Color {
        a: 0.6 * GLOW_STRENGTH,
        ..Color::hex(0x35577F)
    },
    accent: Color::hex(0x35577F),
    line: Color {
        a: 0.10,
        ..Color::hex(0x223149)
    },
    track: Color {
        a: 0.16,
        ..Color::hex(0x223149)
    },
    fill: Color::white(1.),
    on_fill: Color::hex(0x516078),
};

pub const DARK: Palette = Palette {
    text: Color::white(1.),
    secondary_text: Color::white(0.85),
    glass_tint: Color::white(0.08),
    solid: Color::hex(0x2E2F34),
    // The dark accent is white 90%.
    glow: Color::white(0.9 * GLOW_STRENGTH),
    accent: Color::white(0.9),
    line: Color::white(0.10),
    track: Color::white(0.18),
    fill: Color::white(0.9),
    on_fill: Color::hex(0x2E2F34),
};

/// The appearance settings, from the `porcelain {}` section of niri's config.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Appearance {
    pub dark_mode: bool,
    pub reduce_transparency: bool,
    /// Slides, settles and stretches become a plain fade.
    pub reduce_motion: bool,
}

impl Appearance {
    pub fn palette(self) -> &'static Palette {
        if self.dark_mode { &DARK } else { &LIGHT }
    }

    /// The bar's background: glass tint over niri's blur, or solid with Reduce transparency.
    pub fn background(self) -> Color {
        let palette = self.palette();
        if self.reduce_transparency {
            palette.solid
        } else {
            palette.glass_tint
        }
    }
}

/// What the bar and menus draw with right now: the palette and background, mid-crossfade while
/// dark mode or Reduce transparency changes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    pub palette: Palette,
    pub background: Color,
}

impl Default for Look {
    fn default() -> Self {
        Self::of(Appearance::default())
    }
}

impl Look {
    pub fn of(appearance: Appearance) -> Self {
        Self {
            palette: *appearance.palette(),
            background: appearance.background(),
        }
    }
}

/// Light and dark crossfade in 250 ms; Reduce transparency's solid fades in or out in 150 ms.
pub const DARK_MODE_FADE_MS: u64 = 250;
pub const SOLID_FADE_MS: u64 = 150;

impl Color {
    fn mix(self, other: Self, t: f32) -> Self {
        let m = |a: f32, b: f32| a + (b - a) * t;
        Self {
            r: m(self.r, other.r),
            g: m(self.g, other.g),
            b: m(self.b, other.b),
            a: m(self.a, other.a),
        }
    }
}

impl Palette {
    fn mix(&self, other: &Self, t: f32) -> Self {
        Self {
            text: self.text.mix(other.text, t),
            secondary_text: self.secondary_text.mix(other.secondary_text, t),
            glass_tint: self.glass_tint.mix(other.glass_tint, t),
            solid: self.solid.mix(other.solid, t),
            glow: self.glow.mix(other.glow, t),
            accent: self.accent.mix(other.accent, t),
            line: self.line.mix(other.line, t),
            track: self.track.mix(other.track, t),
            fill: self.fill.mix(other.fill, t),
            on_fill: self.on_fill.mix(other.on_fill, t),
        }
    }
}

/// The look crossfading between appearances.
pub struct LookMotion {
    dark: Tween,
    solid: Tween,
}

impl LookMotion {
    pub fn new(appearance: Appearance) -> Self {
        let v = |on: bool| Tween::at(if on { 1. } else { 0. });
        Self {
            dark: v(appearance.dark_mode),
            solid: v(appearance.reduce_transparency),
        }
    }

    pub fn set(&mut self, appearance: Appearance, now: Instant) {
        let v = |on: bool| if on { 1. } else { 0. };
        if self.dark.target() != v(appearance.dark_mode) {
            self.dark
                .set(v(appearance.dark_mode), DARK_MODE_FADE_MS, GLIDE, now);
        }
        if self.solid.target() != v(appearance.reduce_transparency) {
            self.solid
                .set(v(appearance.reduce_transparency), SOLID_FADE_MS, GLIDE, now);
        }
    }

    pub fn look(&self, now: Instant) -> Look {
        let dark = self.dark.value(now).clamp(0., 1.) as f32;
        let solid = self.solid.value(now).clamp(0., 1.) as f32;
        let palette = LIGHT.mix(&DARK, dark);
        Look {
            background: palette.glass_tint.mix(palette.solid, solid),
            palette,
        }
    }

    pub fn animating(&self, now: Instant) -> bool {
        !(self.dark.done(now) && self.solid.done(now))
    }
}
