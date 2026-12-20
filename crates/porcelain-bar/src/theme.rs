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
/// The volume slider, Apple-style: a capsule that fills, its knob as tall as the capsule.
pub const SLIDER_HEIGHT: f64 = 24.;
/// The password field (8 px corners: the deck's "Buttons, search field").
pub const FIELD_HEIGHT: f64 = 30.;
pub const FIELD_RADIUS: f64 = 8.;
pub const FIELD_ROW_HEIGHT: f64 = 42.;
/// At most this many Wi-Fi networks are listed.
pub const MAX_NETWORKS: usize = 8;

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
