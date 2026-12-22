//! The thin slider, for the volume and the screen's brightness: an icon, a thin line that fills
//! up to a small glass knob, and the percentage.

use std::time::Instant;

use porcelain_ui::canvas::{Piece, Placed, Size, put};
use porcelain_ui::motion::{GLIDE, Tween};
use porcelain_ui::paint::{self, Icon, px};
use porcelain_ui::render::Rect;
use porcelain_ui::theme::*;

/// Where a slider was drawn, in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    /// The icon's click area.
    pub icon: Rect,
    /// The line's click area, as wide as the line.
    pub line: Rect,
    /// From the line's ends to the knob's center at 0% and at 100%.
    inset: f64,
}

/// A slider's value as shown, and its drag.
#[derive(Default)]
pub struct Slider {
    /// The value while it's dragged (what it controls catches up).
    dragging: Option<f64>,
    shown: Option<Tween>,
    pub place: Option<Place>,
}

impl Slider {
    /// The value to draw now: follows a drag exactly, and eases to a clicked or changed value.
    pub fn shown(&mut self, value: f64, reduce_motion: bool, now: Instant) -> f64 {
        let target = self.dragging.unwrap_or(value).clamp(0., 1.);
        let shown = self.shown.get_or_insert_with(|| Tween::at(target));
        if shown.target() != target {
            if self.dragging.is_some() || reduce_motion {
                shown.jump(target);
            } else {
                shown.set(target, SLIDER_EASE_MS, GLIDE, now);
            }
        }
        shown.value(now).clamp(0., 1.)
    }

    pub fn moving(&self, now: Instant) -> bool {
        self.shown.as_ref().is_some_and(|s| !s.done(now))
    }

    fn value_at(&self, x: f64) -> Option<f64> {
        let place = self.place?;
        let travel = (f64::from(place.line.w) - 2. * place.inset).max(1.);
        Some(((x - f64::from(place.line.x) - place.inset) / travel).clamp(0., 1.))
    }

    /// The button went down on the line: the value there. The knob eases to it.
    pub fn press(&mut self, x: f64, reduce_motion: bool) -> Option<f64> {
        let value = self.value_at(x)?;
        self.dragging = Some(value);
        if let Some(shown) = &mut self.shown {
            if reduce_motion {
                shown.jump(value);
            } else {
                shown.set(value, SLIDER_EASE_MS, GLIDE, Instant::now());
            }
        }
        Some(value)
    }

    /// The pointer moved: the new value, while dragging.
    pub fn drag(&mut self, x: f64) -> Option<f64> {
        self.dragging?;
        self.dragging = self.value_at(x);
        self.dragging
    }

    /// The button came up. Returns whether the slider was being dragged.
    pub fn release(&mut self) -> bool {
        self.dragging.take().is_some()
    }
}

/// Draws a slider showing `value` between `x0` and `x1`, centered in the band of height `h` at
/// `top`. `glow` is the icon's hover glow.
#[allow(clippy::too_many_arguments)]
pub fn draw(
    placed: &mut Vec<Placed>,
    size_of: &mut impl FnMut(&Piece) -> Size,
    palette: &Palette,
    scale: f64,
    (x0, x1): (i32, i32),
    (top, h): (i32, i32),
    icon: Icon,
    value: f64,
    glow: f32,
) -> Place {
    let p = |v: f64| px(v, scale);
    let middle = |height: i32| top + (h - height) / 2;
    let gap = p(CONTROL_ITEM_GAP);
    let icon_px = p(ICON_SIZE);
    let piece = Piece::Icon {
        icon,
        color: palette.text,
        fill: None,
    };
    put(placed, piece, x0, middle(icon_px), palette, glow, scale);

    let percent = Piece::text(
        format!("{:.0}%", value * 100.),
        PERCENT_FONT_SIZE,
        palette.secondary_text,
    );
    let size = size_of(&percent);
    let y = size.centered(top, h);
    put(placed, percent, x1 - size.width, y, palette, 0., scale);

    let start = x0 + icon_px + gap;
    let end = x1 - p(PERCENT_WIDTH) - gap;
    let (knob_w, knob_h) = (p(KNOB_WIDTH), p(KNOB_HEIGHT));
    let knob_x = start + (f64::from((end - start - knob_w).max(0)) * value).round() as i32;
    let knob_y = middle(knob_h);

    // The line runs on under the glass knob, which lets a little of it through.
    let middle_x = knob_x + knob_w / 2;
    let line = |from: i32, to: i32, color: Color| Placed {
        piece: Piece::Shape {
            width: f64::from(to - from) / scale,
            height: TRACK_HEIGHT,
            radius: TRACK_HEIGHT / 2.,
            color,
            shadow: false,
        },
        x: from,
        y: middle(p(TRACK_HEIGHT)),
        alpha: 1.,
    };
    placed.push(line(start, end, palette.thin_track));
    placed.push(line(start, middle_x, palette.thin_fill));

    let shadow = paint::shadow_margin(scale);
    placed.push(Placed {
        piece: Piece::Shape {
            width: KNOB_WIDTH,
            height: KNOB_HEIGHT,
            radius: KNOB_HEIGHT / 2.,
            color: palette.glass_knob,
            shadow: true,
        },
        x: knob_x - shadow,
        y: knob_y - shadow,
        alpha: 1.,
    });
    placed.push(Placed {
        piece: Piece::edge(KNOB_WIDTH, KNOB_HEIGHT, KNOB_HEIGHT / 2., palette),
        x: knob_x,
        y: knob_y,
        alpha: 1.,
    });

    let hit_h = p(SLIDER_HIT_HEIGHT);
    Place {
        icon: Rect {
            x: x0 - gap / 2,
            y: middle(hit_h),
            w: icon_px + gap,
            h: hit_h,
        },
        line: Rect {
            x: start,
            y: middle(hit_h),
            w: end - start,
            h: hit_h,
        },
        inset: f64::from(knob_w) / 2.,
    }
}
