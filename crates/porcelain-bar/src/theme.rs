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
};

pub const DARK: Palette = Palette {
    text: Color::white(1.),
    secondary_text: Color::white(0.85),
    glass_tint: Color::white(0.08),
    solid: Color::hex(0x2E2F34),
    // The dark accent is white 90%.
    glow: Color::white(0.9 * GLOW_STRENGTH),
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
