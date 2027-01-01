//! What a notification's card looks like.

use std::time::Instant;

use crate::dock::tile::{self, Fits};
use crate::notices::{Face, Notice};
use porcelain_ui::canvas::{Canvas, Hit, Hover, Piece, Placed, Size, put};
use porcelain_ui::paint::{self, Icon, TextStyle, px};
use porcelain_ui::render::{Gpu, Rect, Target};
use porcelain_ui::theme::token::{button, control, font, menu_glass, notice, radius, space};
use porcelain_ui::theme::*;

/// What can be clicked on a card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Part {
    Close,
    Button(usize),
    /// Everything else.
    Card,
}

/// Room for the shadow on every side, in logical pixels.
pub fn margin() -> i32 {
    paint::soft_shadow_margin(menu_glass::SHADOW_BLUR, menu_glass::SHADOW_DROP, 1.)
}

/// Where a card's words start, and how wide they can be.
fn words() -> (f64, f64) {
    let left = space::LARGE + FACE_WIDTH + space::MEDIUM;
    let right = space::LARGE + button::ICON + space::MEDIUM;
    (left, notice::WIDTH - left - right)
}

/// The room for an app's tile; a sign is in the middle of it, so all titles start in one line.
pub const FACE_WIDTH: f64 = APP_TILE_SMALL.side;

pub fn face_height(face: &Face) -> f64 {
    match face {
        Face::App(_) => APP_TILE_SMALL.side,
        Face::Sign(_) => ICON_SIZE,
    }
}

/// A notification's title, and its text.
pub fn title(notice: &Notice, width: f64, color: Color) -> Piece {
    Piece::Text {
        text: notice.title.clone(),
        size: font::INTERFACE,
        color,
        style: TextStyle {
            medium: true,
            max_width: Some(width),
            ..TextStyle::default()
        },
    }
}

pub fn text(notice: &Notice, width: f64, lines: usize, color: Color) -> Option<Piece> {
    (!notice.text.is_empty()).then(|| Piece::Text {
        text: notice.text.clone(),
        size: font::SMALL,
        color,
        style: TextStyle {
            max_width: Some(width),
            lines,
            ..TextStyle::default()
        },
    })
}

/// How high its title and text are together, in logical pixels.
pub fn words_height(notice: &Notice, width: f64, lines: usize, scale: f64) -> f64 {
    // The color doesn't matter for the height.
    let text = text(notice, width, lines, token::LIGHT.text)
        .and_then(|piece| piece.paint(scale).ok())
        .map_or(0., |text| {
            space::TIGHT + f64::from(text.image.height()) / scale
        });
    control::TEXT_HEIGHT + text
}

/// The card's size in logical pixels, without the shadow.
pub fn size(notice: &Notice, scale: f64) -> (u32, u32) {
    let (_, width) = words();
    let words = words_height(notice, width, notice::LINES, scale);
    let buttons = if notice.buttons.is_empty() {
        0.
    } else {
        space::SNUG + button::HEIGHT
    };
    let height = 2. * space::MEDIUM + words.max(face_height(&notice.face)) + buttons;
    (notice::WIDTH as u32, height.ceil() as u32)
}

#[derive(Default)]
pub struct View {
    canvas: Canvas,
    hover: Hover<Part>,
    hits: Vec<Hit<Part>>,
    fits: Fits,
}

impl View {
    /// Draws and presents a frame. `before_present` is told whether something still moves.
    pub fn render(
        &mut self,
        gpu: &Gpu,
        target: &Target,
        notice: &Notice,
        appearance: Appearance,
        scale: f64,
        before_present: impl FnOnce(bool),
    ) -> anyhow::Result<()> {
        let now = Instant::now();
        self.hover.prune(now);
        let moving = self.hover.animating(now);
        self.canvas.begin(gpu, target, scale)?;
        let (canvas, hover) = (&mut self.canvas, &self.hover);
        let (placed, hits) = layout(
            notice,
            appearance,
            &self.fits,
            scale,
            |piece| canvas.size_of(gpu, piece),
            |part| hover.strength(part, now),
        );
        self.hits = hits;
        self.canvas
            .present(gpu, target, [0.; 4], &placed, None, moving, before_present)
    }

    pub fn moving(&self) -> bool {
        self.hover.animating(Instant::now())
    }

    pub fn invalidate(&mut self) {
        self.canvas.invalidate();
    }

    pub fn release_textures(&mut self, gpu: &Gpu) {
        self.canvas.release_textures(gpu);
    }

    /// The pointer moved, in physical pixels of the surface. Returns whether to redraw.
    pub fn pointer_at(&mut self, x: f64, y: f64) -> bool {
        self.hover.set(Hit::find(&self.hits, x, y))
    }

    pub fn pointer_left(&mut self) -> bool {
        self.hover.left()
    }

    pub fn press(&mut self) -> bool {
        self.hover.press().is_some()
    }

    pub fn release(&mut self) -> (bool, Option<Part>) {
        self.hover.release()
    }
}

pub fn layout(
    notice: &Notice,
    appearance: Appearance,
    fits: &Fits,
    scale: f64,
    mut size_of: impl FnMut(&Piece) -> Size,
    glow: impl Fn(Part) -> f32,
) -> (Vec<Placed>, Vec<Hit<Part>>) {
    let palette = &token::Palette::of(appearance.dark_mode, appearance.accent);
    let look = &Look::of(appearance);
    let p = |v: f64| px(v, scale);
    let (width, height) = size(notice, scale);
    let (width, height) = (f64::from(width), f64::from(height));
    let at = p(margin().into());
    let mut placed = Vec::new();
    let mut hits = Vec::new();
    let add = |placed: &mut Vec<Placed>, piece, x, y, alpha| {
        placed.push(Placed { piece, x, y, alpha });
    };

    // The glass: niri blurs what is behind it.
    let shadow = Piece::SoftShadow {
        width,
        height,
        radius: radius::CARD,
        blur: menu_glass::SHADOW_BLUR,
        drop: menu_glass::SHADOW_DROP,
        color: palette.menu_shadow,
    };
    let reach = paint::soft_shadow_margin(menu_glass::SHADOW_BLUR, menu_glass::SHADOW_DROP, scale);
    add(&mut placed, shadow, at - reach, at - reach, 1.);
    let face = if appearance.reduce_transparency {
        palette.solid
    } else {
        palette.menu_tint
    };
    let glass = Piece::Tile {
        width,
        height,
        corner: radius::CARD,
        face: [face; 2],
        edge: palette.menu_edge,
        rim: [
            palette.menu_rim_start,
            palette.menu_rim_middle,
            palette.menu_rim_end,
        ],
    };
    let line = paint::tile_margin(scale);
    add(&mut placed, glass, at - line, at - line, 1.);

    let (left, text_width) = words();
    let face_side = face_height(&notice.face);
    let top = at + p(space::MEDIUM);
    let words_h = words_height(notice, text_width, notice::LINES, scale);
    // Next to an app's tile, a single line sits in its middle.
    let words_top = top + p((face_side - words_h).max(0.) / 2.);
    let band = p(control::TEXT_HEIGHT);
    let here = glow(Part::Card);

    match &notice.face {
        Face::App(picture) => {
            let place = tile::Place {
                x: at + p(space::LARGE),
                y: top,
                glow: 0.,
                alpha: 1.,
            };
            tile::put(
                &mut placed,
                picture,
                APP_TILE_SMALL,
                look,
                fits,
                scale,
                place,
            );
        }
        Face::Sign(icon) => {
            let icon = Piece::Icon {
                icon: *icon,
                color: palette.text,
                fill: None,
            };
            let y = words_top + (band - p(ICON_SIZE)) / 2;
            put(
                &mut placed,
                icon,
                at + p(space::LARGE) + (p(FACE_WIDTH) - p(ICON_SIZE)) / 2,
                y,
                palette,
                here,
                scale,
            );
        }
    }

    let x = at + p(left);
    let title = title(notice, text_width, palette.text);
    let y = size_of(&title).centered(words_top, band);
    put(&mut placed, title, x, y, palette, here, scale);
    if let Some(text) = text(
        notice,
        text_width,
        notice::LINES,
        palette.menu_secondary_text,
    ) {
        let y = words_top + band + p(space::TIGHT);
        add(&mut placed, text, x, y, 1.);
    }

    // What is on top comes first: a click finds the first that it's in.
    let close = Piece::Glyph {
        icon: Icon::X,
        size: button::ICON,
        color: palette.text,
    };
    let close_x = at + p(width - space::LARGE - button::ICON);
    let close_y = top + (band - p(button::ICON)) / 2;
    let strength = glow(Part::Close);
    put(
        &mut placed,
        close,
        close_x,
        close_y,
        palette,
        strength,
        scale,
    );
    let reach = p(space::MEDIUM);
    hits.push(Hit {
        target: Part::Close,
        rect: Rect {
            x: close_x - reach,
            y: close_y - reach,
            w: p(button::ICON) + 2 * reach,
            h: p(button::ICON) + 2 * reach,
        },
    });

    let mut x = x;
    let button_y = at + p(height - space::MEDIUM - button::HEIGHT);
    let room = at + p(width - space::LARGE) - x;
    let count = notice.buttons.len() as i32;
    let widest = (room - p(space::SMALL) * (count - 1).max(0)) / count.max(1);
    for (i, (_, label)) in notice.buttons.iter().enumerate() {
        let words = Piece::Text {
            text: label.clone(),
            size: font::INTERFACE,
            color: palette.text,
            style: TextStyle {
                medium: true,
                max_width: Some(f64::from(widest) / scale - 2. * button::PADDING),
                ..TextStyle::default()
            },
        };
        let s = size_of(&words);
        let w = s.width + 2 * p(button::PADDING);
        let (wide, high) = (f64::from(w) / scale, button::HEIGHT);
        let strength = glow(Part::Button(i));
        if strength > 0. {
            let halo = Piece::Halo {
                width: wide,
                height: high,
                corner: radius::CONTROL,
                color: palette.app_tile_glow,
            };
            let reach = paint::halo_margin(scale);
            add(&mut placed, halo, x - reach, button_y - reach, strength);
        }
        let slab = Piece::Tile {
            width: wide,
            height: high,
            corner: radius::CONTROL,
            face: [palette.slab_start, palette.slab_end],
            edge: palette.slab_edge,
            rim: [palette.rim_start, palette.rim_middle, palette.rim_end],
        };
        add(&mut placed, slab, x - line, button_y - line, 1.);
        let text_y = s.centered(button_y, p(high));
        add(&mut placed, words, x + p(button::PADDING), text_y, 1.);
        hits.push(Hit {
            target: Part::Button(i),
            rect: Rect {
                x,
                y: button_y,
                w,
                h: p(high),
            },
        });
        x += w + p(space::SMALL);
    }

    if notice.can_open() {
        hits.push(Hit {
            target: Part::Card,
            rect: Rect {
                x: at,
                y: at,
                w: p(width),
                h: p(height),
            },
        });
    }
    (placed, hits)
}

#[cfg(test)]
pub mod tests {
    use std::time::SystemTime;

    use super::*;

    pub fn notice(text: &str, buttons: &[&str]) -> Notice {
        Notice {
            id: 1,
            sender: None,
            app_name: String::new(),
            app: None,
            face: Face::Sign(Icon::Bell),
            title: "A title that is much longer than a card could ever be wide".into(),
            text: text.into(),
            opens: true,
            buttons: buttons
                .iter()
                .map(|b| (b.to_string(), b.to_string()))
                .collect(),
            urgent: false,
            fleeting: false,
            stays: false,
            resident: false,
            at: SystemTime::UNIX_EPOCH,
        }
    }

    fn laid(notice: &Notice, scale: f64) -> (Vec<Placed>, Vec<Hit<Part>>) {
        let measure = |piece: &Piece| {
            let painted = piece.paint(scale).unwrap();
            Size {
                width: painted.image.width(),
                height: painted.image.height(),
                digits: painted.digits,
            }
        };
        let look = Appearance::default();
        layout(notice, look, &Fits::default(), scale, measure, |_| 0.)
    }

    #[test]
    fn a_long_text_stops() {
        let height = |words: usize| size(&notice(&"word ".repeat(words), &[]), 1.).1;
        assert!(height(1) < height(12));
        assert!(height(12) < height(60));
        assert_eq!(height(60), height(900));
        // Lines of its own count too.
        let lines = |n: usize| size(&notice(&["a"; 9][..n].join("\u{2028}"), &[]), 1.).1;
        let heights: Vec<u32> = (1..=9).map(lines).collect();
        assert!(lines(1) < lines(2) && lines(2) < lines(3), "{heights:?}");
        assert_eq!(lines(3), lines(9));
        // And what is left of it doesn't show as a sign.
        let image = |t: &str| {
            let piece = text(&notice(t, &[]), 200., 3, token::LIGHT.text).unwrap();
            piece.paint(1.).unwrap().image.width()
        };
        assert_eq!(
            image("a\u{2028}b\u{2028}c\u{2028}d"),
            image("a\u{2028}b\u{2028}c d")
        );
    }

    #[test]
    fn everything_is_inside_the_card() {
        for scale in [1., 1.25, 2.] {
            let long = "a label far too long for any button";
            let notice = notice("Words", &[long, long]);
            let (w, h) = size(&notice, scale);
            let at = px(margin().into(), scale);
            let (right, bottom) = (at + px(w.into(), scale), at + px(h.into(), scale));
            let (placed, hits) = laid(&notice, scale);
            for p in &placed {
                if let Piece::Text { .. } = p.piece {
                    let image = p.piece.paint(scale).unwrap().image;
                    assert!(p.x >= at && p.x + image.width() <= right, "{p:?}");
                    assert!(p.y >= at && p.y + image.height() <= bottom, "{p:?}");
                }
            }
            let parts: Vec<Part> = hits.iter().map(|hit| hit.target).collect();
            assert_eq!(
                parts,
                [Part::Close, Part::Button(0), Part::Button(1), Part::Card]
            );
            for hit in &hits {
                let r = hit.rect;
                assert!(r.x >= at && r.x + r.w <= right && r.y >= at && r.y + r.h <= bottom);
            }
            // The two buttons don't touch.
            assert!(hits[1].rect.x + hits[1].rect.w < hits[2].rect.x);
        }
    }
}
