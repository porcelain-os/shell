//! What opens under a status icon: a menu of rows (`menu`) or the control center (`control`).

use std::time::Instant;

use crate::bar::menu::{Action, Key, MenuKind};
use crate::bar::view::Model;
use porcelain_ui::render::{Gpu, Rect, Target};

pub trait PopupView {
    fn kind(&self) -> MenuKind;

    /// Its size in logical pixels for this model.
    fn size(&self, model: &Model) -> (u32, u32);

    /// The height to draw now, in logical pixels, on the way to `target` (from `size`).
    fn height(&mut self, target: u32, _reduce_motion: bool, _now: Instant) -> f64 {
        f64::from(target)
    }

    /// For separate pieces of glass: each piece's place, in logical pixels, and their corner
    /// radius. `None` when the popup is one piece, which niri's layer-rule blurs whole.
    fn glass(&self, _model: &Model) -> Option<(Vec<Rect>, f64)> {
        None
    }

    /// Draws and presents a frame. `before_present` is told whether something still moves.
    fn render(
        &mut self,
        gpu: &Gpu,
        target: &Target,
        model: &Model,
        scale: f64,
        before_present: &mut dyn FnMut(bool),
    ) -> anyhow::Result<()>;

    /// Draws the next frame in full.
    fn invalidate(&mut self);

    fn release_textures(&mut self, gpu: &Gpu);

    /// The pointer moved, in physical pixels. Returns whether to redraw, and what to do.
    fn pointer_at(&mut self, x: f64, y: f64) -> (bool, Option<Action>);

    fn pointer_left(&mut self) -> bool;

    /// The primary button went down.
    fn press(&mut self, x: f64, y: f64) -> (bool, Option<Action>);

    /// The primary button came up.
    fn release(&mut self) -> (bool, Option<Action>);

    /// A key was pressed (the popup has keyboard focus while open).
    fn key(&mut self, key: Key) -> (bool, Option<Action>) {
        (false, (key == Key::Escape).then_some(Action::Close))
    }

    /// Joining a network failed.
    fn join_failed(&mut self, _ssid: String, _model: &Model) {}

    fn model_changed(&mut self, _model: &Model) {}
}

/// Rectangles that cover a rounded rectangle, for a Wayland region (which has no curves). They
/// never reach outside it: at the corners they stop a little short, under the glass's edge.
pub fn rounded_region(rect: Rect, radius: f64) -> Vec<Rect> {
    let r = (radius as i32).min(rect.w / 2).min(rect.h / 2).max(0);
    let full = f64::from(r);
    let mut rects = vec![Rect {
        x: rect.x,
        y: rect.y + r,
        w: rect.w,
        h: rect.h - 2 * r,
    }];
    for row in 0..r {
        // The row's edge farther from the middle, so the whole row is inside.
        let up = full - f64::from(row);
        let inset = (full - (full * full - up * up).max(0.).sqrt()).ceil() as i32;
        let (x, w) = (rect.x + inset, rect.w - 2 * inset);
        if w <= 0 {
            continue;
        }
        for y in [rect.y + row, rect.y + rect.h - 1 - row] {
            rects.push(Rect { x, y, w, h: 1 });
        }
    }
    rects.retain(|r| r.w > 0 && r.h > 0);
    rects
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_region_stays_inside_the_rounded_corners() {
        let rect = Rect {
            x: 10,
            y: 20,
            w: 100,
            h: 48,
        };
        let rects = rounded_region(rect, 16.);
        let area: i32 = rects.iter().map(|r| r.w * r.h).sum();
        // The corners cut off (4 - pi) r² = 220 px; the steps cost a little more, never less.
        assert!((100 * 48 - 300..100 * 48 - 220).contains(&area), "{area}");
        for r in &rects {
            for (x, y) in [
                (r.x, r.y),
                (r.x + r.w, r.y),
                (r.x, r.y + r.h),
                (r.x + r.w, r.y + r.h),
            ] {
                let dx = f64::from((26 - x).max(x - 94).max(0));
                let dy = f64::from((36 - y).max(y - 52).max(0));
                assert!(dx.hypot(dy) <= 16.0001, "({x}, {y}) is outside");
            }
        }
        // One row once: niri would blur twice where they overlap.
        for (i, a) in rects.iter().enumerate() {
            for b in &rects[i + 1..] {
                assert!(a.y + a.h <= b.y || b.y + b.h <= a.y);
            }
        }
    }
}
