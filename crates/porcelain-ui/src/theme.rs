//! The shell's names for Porcelain's design tokens.
//!
//! Every value comes from `porcelain-theme`, generated from the design tokens: nothing here is
//! a number of its own (`tests/design_values.rs` checks the whole shell for that). To change
//! how something looks, change the token, not this file.

use std::time::Instant;

/// The tokens themselves, for values that have no shell name here.
pub use porcelain_theme as token;
use porcelain_theme::{
    app_tile, bar, control_center, dock, font, glass, icon, menu, motion, notice, slider,
    workspaces,
};

pub use porcelain_theme::{Accent, Color, Palette};

use crate::motion::{GLIDE, Tween};

/// Height of the top bar in logical pixels.
pub const BAR_HEIGHT: u32 = bar::HEIGHT as u32;
/// Space between the screen edges and the outermost items.
pub const EDGE_PADDING: f64 = bar::EDGE_PADDING;
/// The interface font.
pub const FONT_FAMILY: &str = font::FAMILY;
/// Date and time.
pub const CLOCK_FONT_SIZE: f64 = font::INTERFACE;
/// Space between the date and the time.
pub const CLOCK_GAP: f64 = bar::CLOCK_GAP;
/// The battery percentage.
pub const PERCENT_FONT_SIZE: f64 = font::SMALL;
/// Space between the battery icon and its percentage.
pub const PERCENT_GAP: f64 = bar::PERCENT_GAP;
/// Size of the box each Feather icon (24-unit grid) is drawn into.
pub const ICON_SIZE: f64 = bar::ICON_SIZE;
/// Stroke width of Feather icons.
pub const ICON_STROKE: f64 = icon::STROKE;
/// Space between status icons on the right.
pub const ICON_GAP: f64 = bar::ICON_GAP;

/// The active workspace's pill and the other workspaces' dots.
pub const PILL_WIDTH: f64 = workspaces::PILL_WIDTH;
pub const DOT_SIZE: f64 = workspaces::DOT_SIZE;
pub const DOT_GAP: f64 = workspaces::DOT_GAP;
/// Inactive workspace dots: the text color at this opacity.
pub const INACTIVE_DOT_ALPHA: f32 = workspaces::INACTIVE_DOT as f32;

/// How far the hover glow spreads around a shape (its blur radius).
pub const GLOW_RADIUS: f64 = icon::GLOW_RADIUS;
/// Hover glow fade times.
pub const HOVER_FADE_IN_MS: u64 = motion::HOVER_IN_MS as u64;
pub const HOVER_FADE_OUT_MS: u64 = motion::HOVER_OUT_MS as u64;
/// How strong the hover glow is.
pub const GLOW_STRENGTH: f32 = icon::GLOW_STRENGTH as f32;
/// A pressed control's glow dims to this fraction.
pub const PRESSED_GLOW: f32 = icon::PRESSED_GLOW as f32;

/// The status menus.
pub const MENU_WIDTH: f64 = menu::WIDTH;
pub const MENU_RADIUS: f64 = token::radius::MENU;
/// The menus of the dock.
pub const DOCK_MENU_WIDTH: f64 = token::dock::MENU_WIDTH;
/// How strong something is that can't be chosen now.
pub const OFF_STRENGTH: f32 = token::control::DISABLED as f32;
/// Space between the bar and a menu.
pub const MENU_GAP: f64 = menu::GAP;
/// Space above the first row and below the last.
pub const MENU_PADDING: f64 = menu::PADDING;
/// Where row contents start and end, from the menu's sides.
pub const MENU_INSET: f64 = menu::INSET;
pub const ROW_HEIGHT: f64 = menu::ROW_HEIGHT;
/// A section label ("Output") row.
pub const LABEL_ROW_HEIGHT: f64 = menu::LABEL_ROW_HEIGHT;
/// A separator row; its line is inset this much less than the rows.
pub const SEPARATOR_HEIGHT: f64 = menu::SEPARATOR_HEIGHT;
pub const SEPARATOR_INSET: f64 = menu::SEPARATOR_INSET;
/// An empty menu's message ("No notifications").
pub const EMPTY_ROW_HEIGHT: f64 = menu::EMPTY_ROW_HEIGHT;
pub const MENU_FONT_SIZE: f64 = font::INTERFACE;
pub const LABEL_FONT_SIZE: f64 = font::SMALL;
/// Space between a row's icon and its text.
pub const ROW_ICON_GAP: f64 = menu::ROW_ICON_GAP;
/// The Wi-Fi switch.
pub const SWITCH_WIDTH: f64 = menu::SWITCH_WIDTH;
pub const SWITCH_HEIGHT: f64 = menu::SWITCH_HEIGHT;
pub const SWITCH_KNOB_INSET: f64 = menu::SWITCH_KNOB_INSET;
/// The switch's slide, and how far its knob stretches while pressed.
pub const SWITCH_MS: u64 = menu::SWITCH_TIME_MS as u64;
pub const SWITCH_STRETCH: f64 = menu::SWITCH_STRETCH;
/// New rows fade in; the menu's height eases.
pub const ROW_FADE_MS: u64 = menu::ROW_FADE_MS as u64;
pub const MENU_RESIZE_MS: u64 = menu::RESIZE_MS as u64;
/// The password field.
pub const FIELD_HEIGHT: f64 = menu::FIELD_HEIGHT;
/// Round at the ends, like every field.
pub const FIELD_RADIUS: f64 = token::radius::CONTROL;
pub const FIELD_ROW_HEIGHT: f64 = menu::FIELD_ROW_HEIGHT;
/// At most this many Wi-Fi networks are listed.
pub const MAX_NETWORKS: usize = menu::MAX_NETWORKS;

/// The thin slider: its line, the area that takes clicks and drags, and its glass knob.
pub const TRACK_HEIGHT: f64 = slider::TRACK_HEIGHT;
pub const SLIDER_HIT_HEIGHT: f64 = slider::HIT_HEIGHT;
pub const KNOB_WIDTH: f64 = slider::KNOB_WIDTH;
pub const KNOB_HEIGHT: f64 = slider::KNOB_HEIGHT;
/// The knob's shadow: blur, drop and reach.
pub const KNOB_SHADOW_BLUR: f64 = slider::KNOB_SHADOW_BLUR;
pub const KNOB_SHADOW_OFFSET: f64 = slider::KNOB_SHADOW_OFFSET;
pub const KNOB_SHADOW_REACH: f64 = slider::KNOB_SHADOW_REACH;
/// A click or scroll eases the knob and the filled part.
pub const SLIDER_EASE_MS: u64 = slider::EASE_MS as u64;

/// The light along clear glass's edge.
pub const EDGE_WIDTH: f64 = glass::EDGE_WIDTH;
pub const EDGE_ANGLE: f64 = glass::EDGE_ANGLE as f64;
pub const EDGE_MIDDLE: f64 = glass::EDGE_MIDDLE;

/// The control center: its width, the space between its pieces, and their corners.
pub const CONTROL_WIDTH: f64 = control_center::WIDTH;
pub const CONTROL_GAP: f64 = control_center::GAP;
pub const CONTROL_RADIUS: f64 = token::radius::WINDOW;
/// The Wi-Fi and Dark mode tiles, their round buttons and their two lines of text.
pub const CONTROL_TILE_HEIGHT: f64 = control_center::TILE_HEIGHT;
pub const CONTROL_TILE_PADDING: f64 = control_center::TILE_PADDING;
pub const CONTROL_BUTTON: f64 = control_center::BUTTON_SIZE;
pub const CONTROL_BUTTON_GAP: f64 = control_center::BUTTON_GAP;
pub const CONTROL_LINE_SPACING: f64 = control_center::LINE_SPACING;
/// A tile's button changes color as it turns on or off.
pub const CONTROL_BUTTON_FADE_MS: u64 = control_center::BUTTON_FADE_MS as u64;
/// The slider pieces and the battery and Settings piece.
pub const CONTROL_SLIDER_HEIGHT: f64 = control_center::SLIDER_HEIGHT;
pub const CONTROL_FOOTER_HEIGHT: f64 = control_center::FOOTER_HEIGHT;
pub const CONTROL_INSET: f64 = control_center::INSET;
pub const CONTROL_ITEM_GAP: f64 = control_center::ITEM_GAP;
/// Room for a slider's percentage.
pub const PERCENT_WIDTH: f64 = control_center::PERCENT_WIDTH;
/// The banner that shows what a key changed: one pill of the windows' glass.
pub const BANNER_WIDTH: f64 = notice::VOLUME_WIDTH;
pub const BANNER_HEIGHT: f64 = notice::VOLUME_HEIGHT;
pub const BANNER_RADIUS: f64 = token::radius::CONTROL;
/// From the screen's bottom edge, and over a full-screen window.
pub const BANNER_BOTTOM: f64 = notice::VOLUME_BOTTOM;
pub const BANNER_BOTTOM_FULL_SCREEN: f64 = notice::VOLUME_BOTTOM_FULL_SCREEN;
pub const BANNER_STAY_MS: u64 = notice::VOLUME_STAY_MS as u64;
/// From its ends to the icon and the line, and between those.
pub const BANNER_PADDING: f64 = token::space::LARGE;
pub const BANNER_GAP: f64 = token::space::MEDIUM;
pub const BANNER_LINE: f64 = token::line::THICKNESS;
/// The languages: around each name, and where the name is cut off.
pub const BANNER_NAME_INSET: f64 = token::space::SMALL;
pub const BANNER_NAME_PADDING: f64 = token::space::MEDIUM;
pub const BANNER_NAME_WIDEST: f64 = notice::LANGUAGE_WIDEST;
/// Its soft shadow: how far it spreads, and how far down it sits.
pub const BANNER_SHADOW_BLUR: f64 = token::menu_glass::SHADOW_BLUR;
pub const BANNER_SHADOW_DROP: f64 = token::menu_glass::SHADOW_DROP;

/// The spacing grid.
pub const GRID: f64 = token::space::GRID;

/// The dock's height.
pub const DOCK_HEIGHT: u32 = dock::HEIGHT as u32;
/// From the screen's bottom edge.
pub const DOCK_MARGIN: u32 = dock::MARGIN as u32;
pub const DOCK_RADIUS: f64 = token::radius::WINDOW;
/// Left and right of the launcher and the last icon.
pub const DOCK_PADDING: f64 = dock::PADDING;
/// Each icon's square (its click area).
pub const TILE_SIZE: f64 = dock::TILE;
/// Tiles grow in and narrow away as apps open and close.
pub const TILE_GROW_MS: u64 = dock::TILE_GROW_MS as u64;
/// The search field, and its width while you type in it.
pub const SEARCH_WIDTH: f64 = dock::SEARCH_WIDTH;
pub const SEARCH_WIDTH_FOCUSED: f64 = dock::SEARCH_WIDTH_FOCUSED;
pub const SEARCH_RESIZE_MS: u64 = dock::SEARCH_RESIZE_MS as u64;
/// The text caret's height.
pub const CARET_HEIGHT: f64 = dock::CARET_HEIGHT;
pub const SEARCH_HEIGHT: f64 = dock::SEARCH_HEIGHT;
/// The magnifier: from the field's left, its size and the gap after it.
pub const SEARCH_INSET: f64 = dock::SEARCH_INSET;
pub const SEARCH_ICON_SIZE: f64 = dock::SEARCH_ICON;
pub const SEARCH_ICON_GAP: f64 = dock::SEARCH_ICON_GAP;
/// Space on each side of the search field and the separator.
pub const DOCK_GAP: f64 = dock::GAP;
/// The thin line between the search field and the apps.
pub const DOCK_SEPARATOR_HEIGHT: f64 = dock::SEPARATOR_HEIGHT;
pub const LOGO_SIZE: f64 = dock::LOGO;
/// The running dot under an icon, and its bottom edge from the dock's.
pub const RUNNING_DOT: f64 = dock::RUNNING_DOT;
pub const RUNNING_DOT_BOTTOM: f64 = dock::RUNNING_DOT_BOTTOM;
pub const SEARCH_FONT_SIZE: f64 = font::INTERFACE;

/// An app's tile of glass: its side and corners, our symbol on it, and another app's own icon.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AppTile {
    pub side: f64,
    pub corner: f64,
    pub symbol: f64,
    pub guest: f64,
}

/// In the dock and at search's best match.
pub const APP_TILE: AppTile = AppTile {
    side: app_tile::SIZE,
    corner: app_tile::RADIUS,
    symbol: app_tile::SYMBOL,
    guest: app_tile::OTHER_ICON,
};
/// In a row of the search results.
pub const APP_TILE_SMALL: AppTile = AppTile {
    side: app_tile::SMALL_SIZE,
    corner: app_tile::SMALL_RADIUS,
    symbol: app_tile::SMALL_SYMBOL,
    guest: app_tile::SMALL_OTHER_ICON,
};
/// How far in the middle color of the light on a tile's edge sits.
pub const RIM_MIDDLE: f64 = glass::RIM_MIDDLE;

/// Light and dark crossfade; Reduce transparency's solid fades in or out.
pub const DARK_MODE_FADE_MS: u64 = motion::DARK_MODE_FADE_MS as u64;
pub const SOLID_FADE_MS: u64 = motion::SOLID_FADE_MS as u64;

/// The light and dark palettes of the bar, the dock and their menus. They keep colors of their own
/// for quiet text, the accent, lines and the glow until they are made of the kit's parts.
fn palette(dark: bool, accent: Option<Accent>) -> Palette {
    bar_colors(Palette::of(dark, accent))
}

const fn bar_colors(palette: Palette) -> Palette {
    Palette {
        secondary_text: palette.bar_secondary_text,
        accent: palette.bar_accent,
        line: palette.bar_line,
        glow: palette.bar_glow.fade(GLOW_STRENGTH),
        ..palette
    }
}

/// A stable key for caches.
pub trait ColorKey {
    fn key(self) -> u32;
}

impl ColorKey for Color {
    fn key(self) -> u32 {
        let c = |v: f32| (v.clamp(0., 1.) * 255.).round() as u32;
        (c(self.r) << 24) | (c(self.g) << 16) | (c(self.b) << 8) | c(self.a)
    }
}

/// The appearance settings, from the settings file (`config`), which niri gets too.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Appearance {
    pub dark_mode: bool,
    pub reduce_transparency: bool,
    /// Slides, settles and stretches become a plain fade.
    pub reduce_motion: bool,
    /// The user's own accent color, instead of Porcelain's. In the file it is `"#RRGGBB"`.
    #[serde(
        with = "porcelain_theme::accent_text",
        skip_serializing_if = "Option::is_none"
    )]
    pub accent: Option<Accent>,
}

impl Appearance {
    pub fn palette(self) -> Palette {
        palette(self.dark_mode, self.accent)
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

    /// The control center's pieces: a thinner tint, or solid with Reduce transparency.
    pub fn clear_background(self) -> Color {
        let palette = self.palette();
        if self.reduce_transparency {
            palette.solid
        } else {
            palette.clear_tint
        }
    }
}

/// What the bar and menus draw with right now: the palette and background, mid-crossfade while
/// dark mode or Reduce transparency changes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    pub palette: Palette,
    pub background: Color,
    /// Clear glass, for the control center.
    pub clear: Color,
    /// The glass of windows, for search and the dock's menus.
    pub window: Color,
    /// How dark it is: 0 in light mode, 1 in dark mode, between them while it changes.
    dark: f32,
    /// How solid it is: 1 with Reduce transparency.
    solid: f32,
    accent: Option<Accent>,
}

/// `top` laid over `under`, which is opaque.
fn over(top: Color, under: Color) -> Color {
    Color {
        a: under.a,
        ..under.mix(top, top.a)
    }
}

/// An app tile's tint, from its top left to its bottom right, and the light along its edge, in one
/// mode; `opposite` for an icon that can't be seen on the usual tile.
fn tile_glass(palette: &Palette, opposite: bool) -> ([Color; 2], [Color; 3]) {
    let p = palette;
    if opposite {
        (
            [p.app_tile_opposite_start, p.app_tile_opposite_end],
            [p.main_rim_start, p.main_rim_middle, p.main_rim_end],
        )
    } else {
        (
            [p.app_tile_start, p.app_tile_end],
            [
                p.app_tile_rim_start,
                p.app_tile_rim_middle,
                p.app_tile_rim_end,
            ],
        )
    }
}

impl Default for Look {
    fn default() -> Self {
        Self::of(Appearance::default())
    }
}

impl Look {
    pub fn of(appearance: Appearance) -> Self {
        Self {
            palette: appearance.palette(),
            background: appearance.background(),
            clear: appearance.clear_background(),
            window: if appearance.reduce_transparency {
                appearance.palette().solid
            } else {
                appearance.palette().window_tint
            },
            dark: f32::from(appearance.dark_mode),
            solid: f32::from(appearance.reduce_transparency),
            accent: appearance.accent,
        }
    }

    /// The dock's search field: glass on glass. On a solid color it is a well, or nobody would see it.
    pub fn field(&self) -> Color {
        let well = over(self.palette.well, self.palette.solid);
        self.background.mix(well, self.solid)
    }

    /// An app tile's glass: its face from the top left to the bottom right (the tint, or solid with
    /// Reduce transparency), and the light along its edge. `opposite` says in which modes, light
    /// and dark, it's the opposite tile.
    pub fn tile_glass(&self, opposite: [bool; 2]) -> ([Color; 2], [Color; 3]) {
        let (light_face, light_rim) = tile_glass(&palette(false, self.accent), opposite[0]);
        let (dark_face, dark_rim) = tile_glass(&palette(true, self.accent), opposite[1]);
        let face = std::array::from_fn(|end| {
            let tint = light_face[end].mix(dark_face[end], self.dark);
            tint.mix(over(tint, self.palette.solid), self.solid)
        });
        let rim = std::array::from_fn(|at| light_rim[at].mix(dark_rim[at], self.dark));
        (face, rim)
    }
}

/// The look crossfading between appearances.
pub struct LookMotion {
    dark: Tween,
    solid: Tween,
    accent: Option<Accent>,
}

impl LookMotion {
    pub fn new(appearance: Appearance) -> Self {
        let v = |on: bool| Tween::at(if on { 1. } else { 0. });
        Self {
            dark: v(appearance.dark_mode),
            solid: v(appearance.reduce_transparency),
            accent: appearance.accent,
        }
    }

    pub fn set(&mut self, appearance: Appearance, now: Instant) {
        self.accent = appearance.accent;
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
        let mode = |dark| palette(dark, self.accent);
        let palette = mode(false).mix(&mode(true), dark);
        Look {
            background: palette.glass_tint.mix(palette.solid, solid),
            clear: palette.clear_tint.mix(palette.solid, solid),
            window: palette.window_tint.mix(palette.solid, solid),
            palette,
            dark,
            solid,
            accent: self.accent,
        }
    }

    pub fn animating(&self, now: Instant) -> bool {
        !(self.dark.done(now) && self.solid.done(now))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On a solid bar, too, the search field can be told from what is around it.
    #[test]
    fn the_search_field_can_be_seen() {
        for dark_mode in [false, true] {
            let look = Look::of(Appearance {
                dark_mode,
                reduce_transparency: true,
                ..Appearance::default()
            });
            let (field, bar) = (look.field(), look.background);
            let apart = [field.r - bar.r, field.g - bar.g, field.b - bar.b].map(f32::abs);
            assert!(apart.iter().all(|by| *by > 0.03), "{dark_mode}: {apart:?}");
            assert_eq!(field.a, 1.);
        }
    }
}
