//! Liquid dots, from the deck's "Motion · Gooey" slide: small dotted elements (the workspace
//! dots) are drawn as one soft shape. Pills that come within a few pixels of each other flow
//! together, and pinch apart like drops as they separate.
//!
//! Every pill is a horizontal capsule. The capsules' distance fields are joined with a smooth
//! minimum, and each pixel takes its opacity from the capsules nearest to it. The GPU draws this
//! in a fragment shader (`render.rs`); [`Liquid::paint`] is the same math on the CPU, for
//! previews and tests.

#[cfg(any(test, feature = "preview"))]
use cairo::{Format, ImageSurface};

use crate::render::Rect;
use crate::theme::Color;

/// How far pills reach for each other, in logical pixels (the smooth minimum's width): they
/// bridge when closer than half of it, so dots at rest stay apart.
pub const REACH: f64 = porcelain_theme::workspaces::REACH;

/// The most pills drawn at once (the shader's array size).
pub const MAX_PILLS: usize = 16; // not a design value: the shader's array size

/// One horizontal pill, in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pill {
    /// Left edge.
    pub x: f32,
    /// Width; at least `2 * radius`.
    pub width: f32,
    pub radius: f32,
    /// Opacity of the pill's own color.
    pub alpha: f32,
    /// How strongly its color wins where it joins others (the active pill stays solid).
    pub weight: f32,
}

/// Pills drawn as one liquid shape: what the renderer needs.
#[derive(Debug, Clone, PartialEq)]
pub struct Liquid {
    /// Where it may draw (physical pixels); everything outside is left alone.
    pub rect: Rect,
    /// The pills' vertical center.
    pub center_y: f32,
    pub pills: Vec<Pill>,
    pub color: Color,
    /// [`REACH`] in physical pixels.
    pub reach: f32,
    /// Physical pixels per logical one.
    pub scale: f32,
}

/// The smooth minimum of two distances (polynomial, as in the shader).
fn smooth_min(a: f32, b: f32, k: f32) -> f32 {
    if k <= 0. {
        return a.min(b);
    }
    let h = (0.5 + 0.5 * (b - a) / k).clamp(0., 1.);
    b + (a - b) * h - k * h * (1. - h)
}

impl Pill {
    /// Signed distance from `(x, y)` to the pill's edge (negative inside).
    fn distance(&self, x: f32, y: f32, center_y: f32) -> f32 {
        let left = self.x + self.radius;
        let right = (self.x + self.width - self.radius).max(left);
        let cx = x.clamp(left, right);
        ((x - cx).powi(2) + (y - center_y).powi(2)).sqrt() - self.radius
    }
}

impl Liquid {
    /// Coverage and opacity at a pixel center: the premultiplied alpha to draw there.
    pub fn alpha_at(&self, x: f32, y: f32) -> f32 {
        let mut field = f32::MAX;
        let (mut weights, mut weighted_alpha) = (0f32, 0f32);
        for pill in self.pills.iter().take(MAX_PILLS) {
            let d = pill.distance(x, y, self.center_y);
            field = if field == f32::MAX {
                d
            } else {
                smooth_min(field, d, self.reach)
            };
            // Nearer pills decide the color; the scale keeps it the same at any resolution.
            let w = pill.weight * (-1.6 * (d / self.scale).max(-3.)).exp();
            weights += w;
            weighted_alpha += w * pill.alpha;
        }
        if field == f32::MAX || weights <= 0. {
            return 0.;
        }
        let coverage = (0.5 - field).clamp(0., 1.);
        coverage * weighted_alpha / weights
    }

    /// Draws the liquid on the CPU, into an image the size of `rect` (for previews).
    #[cfg(any(test, feature = "preview"))]
    pub fn paint(&self) -> anyhow::Result<ImageSurface> {
        let (w, h) = (self.rect.w.max(1), self.rect.h.max(1));
        let mut image = ImageSurface::create(Format::ARgb32, w, h)?;
        let stride = image.stride() as usize;
        {
            let mut data = image.data()?;
            for py in 0..h {
                for px in 0..w {
                    let x = (self.rect.x + px) as f32 + 0.5;
                    let y = (self.rect.y + py) as f32 + 0.5;
                    let a = self.alpha_at(x, y) * self.color.a;
                    if a <= 0. {
                        continue;
                    }
                    let i = py as usize * stride + px as usize * 4;
                    // Cairo: premultiplied BGRA in memory.
                    let byte = |v: f32| (v * a * 255.).round().clamp(0., 255.) as u8;
                    data[i] = byte(self.color.b);
                    data[i + 1] = byte(self.color.g);
                    data[i + 2] = byte(self.color.r);
                    data[i + 3] = (a * 255.).round().clamp(0., 255.) as u8;
                }
            }
        }
        Ok(image)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn liquid(pills: Vec<Pill>) -> Liquid {
        Liquid {
            rect: Rect {
                x: 0,
                y: 0,
                w: 120,
                h: 30,
            },
            center_y: 15.,
            pills,
            color: Color::hex(0x223149),
            reach: REACH as f32,
            scale: 1.,
        }
    }

    fn pill(x: f32, width: f32, alpha: f32) -> Pill {
        Pill {
            x,
            width,
            radius: 4.,
            alpha,
            weight: 1.,
        }
    }

    #[test]
    fn a_lone_pill_is_solid_inside_and_clear_outside() {
        let l = liquid(vec![pill(10., 24., 1.)]);
        assert!((l.alpha_at(22., 15.) - 1.).abs() < 1e-3);
        assert_eq!(l.alpha_at(22., 25.), 0.);
        assert_eq!(l.alpha_at(50., 15.), 0.);
    }

    #[test]
    fn close_pills_join_with_a_neck() {
        // 2 px apart: the gap between them fills.
        let near = liquid(vec![pill(10., 8., 1.), pill(20., 8., 1.)]);
        assert!(near.alpha_at(19., 15.) > 0.5);
        // 6 px apart, like dots at rest: they stay separate.
        let far = liquid(vec![pill(10., 8., 1.), pill(24., 8., 1.)]);
        assert_eq!(far.alpha_at(21., 15.), 0.);
    }

    #[test]
    fn a_faint_dot_stays_faint_and_the_pill_stays_solid() {
        let l = liquid(vec![pill(10., 24., 1.), pill(40., 8., 0.4)]);
        assert!((l.alpha_at(44., 15.) - 0.4).abs() < 0.05);
        assert!(l.alpha_at(20., 15.) > 0.95);
    }

    #[test]
    fn paints_on_the_cpu() {
        let image = liquid(vec![pill(10., 24., 1.)]).paint().unwrap();
        assert_eq!((image.width(), image.height()), (120, 30));
    }
}
