//! What a banner looks like.

use std::time::Instant;

use crate::banner::Content;
use porcelain_ui::canvas::{Canvas, Piece, Placed, put};
use porcelain_ui::motion::{GLIDE, Tween};
use porcelain_ui::paint::{self, Icon, TextStyle, px};
use porcelain_ui::render::{Gpu, Target};
use porcelain_ui::theme::*;

const NAME_STYLE: TextStyle = TextStyle {
    medium: true,
    max_width: Some(BANNER_NAME_WIDEST),
    letter_spacing: 0., // not a design value: as the font has it
    bold: None,
};

/// Room for the shadow on every side, in logical pixels.
pub fn margin() -> i32 {
    paint::soft_shadow_margin(BANNER_SHADOW_BLUR, BANNER_SHADOW_DROP, 1.)
}

fn name_width(name: &str, scale: f64) -> f64 {
    // The color doesn't matter for the width.
    match paint::text(name, SEARCH_FONT_SIZE, scale, token::LIGHT.text, NAME_STYLE) {
        Ok(text) => f64::from(text.image.width()) / scale,
        Err(_) => 0.,
    }
}

/// The pill's size in logical pixels, without the shadow. Even, so it sits in the exact middle.
pub fn size(content: &Content, scale: f64) -> (u32, u32) {
    let width = match content {
        Content::Level { .. } => BANNER_WIDTH,
        Content::Icon(_) => BANNER_HEIGHT,
        Content::Languages { names, .. } => {
            let names: f64 = names
                .iter()
                .map(|n| name_width(n, scale) + 2. * BANNER_NAME_PADDING)
                .sum();
            BANNER_PADDING + ICON_SIZE + BANNER_GAP + names + BANNER_NAME_INSET
        }
    };
    ((width / 2.).ceil() as u32 * 2, BANNER_HEIGHT as u32)
}

#[derive(Default)]
pub struct View {
    canvas: Canvas,
    level: Option<Tween>,
}

impl View {
    /// Draws and presents a frame. `before_present` is told whether something still moves.
    pub fn render(
        &mut self,
        gpu: &Gpu,
        target: &Target,
        content: &Content,
        appearance: Appearance,
        scale: f64,
        before_present: impl FnOnce(bool),
    ) -> anyhow::Result<()> {
        let now = Instant::now();
        let level = match content {
            Content::Level { level, .. } => {
                let shown = self.level.get_or_insert_with(|| Tween::at(*level));
                if shown.target() != *level {
                    if appearance.reduce_motion {
                        shown.jump(*level);
                    } else {
                        // From where it is, at the speed it has.
                        shown.set(*level, SLIDER_EASE_MS, GLIDE, now);
                    }
                }
                shown.value(now).clamp(0., 1.)
            }
            _ => {
                self.level = None;
                0.
            }
        };
        let moving = self.level.as_ref().is_some_and(|l| !l.done(now));
        self.canvas.begin(gpu, target, scale)?;
        let placed = layout(content, level, appearance, scale, |piece| {
            self.canvas.size_of(gpu, piece)
        });
        self.canvas
            .present(gpu, target, [0.; 4], &placed, None, moving, before_present)
    }

    pub fn invalidate(&mut self) {
        self.canvas.invalidate();
    }

    pub fn release_textures(&mut self, gpu: &Gpu) {
        self.canvas.release_textures(gpu);
    }
}

fn layout(
    content: &Content,
    level: f64,
    appearance: Appearance,
    scale: f64,
    mut size_of: impl FnMut(&Piece) -> porcelain_ui::canvas::Size,
) -> Vec<Placed> {
    // The design's own colors: the bar and the dock still have some of their own.
    let palette = if appearance.dark_mode {
        &token::DARK
    } else {
        &token::LIGHT
    };
    let solid = appearance.reduce_transparency;
    let p = |v: f64| px(v, scale);
    let (width, height) = size(content, scale);
    let (width, height) = (f64::from(width), f64::from(height));
    let at = p(margin().into());
    let mut placed = Vec::new();
    let mut add = |piece, x, y| {
        placed.push(Placed {
            piece,
            x,
            y,
            alpha: 1.,
        });
    };

    let shadow_reach = paint::soft_shadow_margin(BANNER_SHADOW_BLUR, BANNER_SHADOW_DROP, scale);
    let shadow = Piece::SoftShadow {
        width,
        height,
        radius: BANNER_RADIUS,
        blur: BANNER_SHADOW_BLUR,
        drop: BANNER_SHADOW_DROP,
        color: palette.menu_shadow,
    };
    add(shadow, at - shadow_reach, at - shadow_reach);
    // A faint line just outside the glass.
    let line = scale.round().max(1.) / scale;
    let outline = Piece::Frame {
        width: width + 2. * line,
        height: height + 2. * line,
        radius: BANNER_RADIUS,
        color: if solid {
            palette.line
        } else {
            palette.menu_edge
        },
    };
    add(outline, at - p(line), at - p(line));
    let glass = Piece::Shape {
        width,
        height,
        radius: BANNER_RADIUS,
        color: if solid {
            palette.solid
        } else {
            palette.window_tint
        },
        shadow: false,
    };
    add(glass, at, at);
    if appearance.dark_mode {
        add(Piece::edge(width, height, BANNER_RADIUS, palette), at, at);
    }

    let icon_y = at + (p(height) - p(ICON_SIZE)) / 2;
    let icon = |icon: Icon| Piece::Icon {
        icon,
        color: palette.text,
        fill: None,
    };
    let after_icon = at + p(BANNER_PADDING + ICON_SIZE + BANNER_GAP);
    match content {
        Content::Icon(only) => {
            let x = at + (p(width) - p(ICON_SIZE)) / 2;
            add(icon(*only), x, icon_y);
        }
        Content::Level { icon: kind, .. } => {
            add(icon(*kind), at + p(BANNER_PADDING), icon_y);
            let end = at + p(width - BANNER_PADDING);
            let y = at + (p(height) - p(BANNER_LINE)) / 2;
            let full = end - after_icon;
            let mut bar = |pixels: i32, color| {
                let piece = Piece::Shape {
                    width: f64::from(pixels) / scale,
                    height: BANNER_LINE,
                    radius: BANNER_RADIUS,
                    color,
                    shadow: false,
                };
                add(piece, after_icon, y);
            };
            bar(full, palette.groove);
            let filled = (f64::from(full) * level).round() as i32;
            if filled > 0 {
                // Never shorter than its round ends.
                bar(filled.max(p(BANNER_LINE)), palette.ink);
            }
        }
        Content::Languages { names, current } => {
            add(icon(Icon::Keyboard), at + p(BANNER_PADDING), icon_y);
            let mut x = after_icon;
            let chip_h = p(height - 2. * BANNER_NAME_INSET);
            let chip_y = at + (p(height) - chip_h) / 2;
            for (i, name) in names.iter().enumerate() {
                let chosen = i == *current;
                let text = Piece::Text {
                    text: name.clone(),
                    size: SEARCH_FONT_SIZE,
                    color: if chosen {
                        palette.ink_text
                    } else {
                        palette.secondary_text
                    },
                    style: NAME_STYLE,
                };
                let size = size_of(&text);
                let chip_w = size.width + 2 * p(BANNER_NAME_PADDING);
                if chosen {
                    let chip = Piece::Shape {
                        width: f64::from(chip_w) / scale,
                        height: f64::from(chip_h) / scale,
                        radius: BANNER_RADIUS,
                        color: palette.ink,
                        shadow: false,
                    };
                    placed.push(Placed {
                        piece: chip,
                        x,
                        y: chip_y,
                        alpha: 1.,
                    });
                }
                let text_x = x + p(BANNER_NAME_PADDING);
                let text_y = size.centered(at, p(height));
                put(&mut placed, text, text_x, text_y, palette, 0., scale);
                x += chip_w;
            }
        }
    }
    placed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn languages(names: &[&str]) -> Content {
        Content::Languages {
            names: names.iter().map(|n| (*n).to_owned()).collect(),
            current: 1,
        }
    }

    #[test]
    fn sizes() {
        let level = Content::Level {
            icon: Icon::Sun,
            level: 0.5,
        };
        assert_eq!(size(&level, 1.), (216, 42));
        assert_eq!(size(&Content::Icon(Icon::Mic), 1.25), (42, 42));
        let two = size(&languages(&["English (US)", "Czech"]), 1.).0;
        assert!((150..280).contains(&two), "{two}");
        assert_eq!(two % 2, 0);
        // A long name is cut off.
        let long = languages(&["English (US)", &"Czech ".repeat(20)]);
        assert!(size(&long, 1.).0 < 420, "{:?}", size(&long, 1.));
    }

    #[test]
    fn an_empty_line_has_no_fill() {
        let filled = |level: f64| {
            let content = Content::Level {
                icon: Icon::Sun,
                level,
            };
            let ink = token::LIGHT.ink;
            layout(&content, level, Appearance::default(), 1., |_| {
                Default::default()
            })
            .into_iter()
            .find_map(|p| match p.piece {
                Piece::Shape { width, color, .. } if color == ink => Some(width),
                _ => None,
            })
        };
        assert_eq!(filled(0.), None);
        assert_eq!(filled(0.01), Some(BANNER_LINE));
        assert_eq!(filled(1.), Some(152.));
    }
}
