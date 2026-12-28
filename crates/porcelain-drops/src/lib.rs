//! Shapes that flow together like drops, as distances: the kit's loaders, dots and round button, and
//! the dots while the computer starts, which can't bring the kit along.
//!
//! Sizes are logical pixels, times are milliseconds.

use std::f32::consts::TAU;

/// A round piece: a dot, or a pill when `width` is more than twice its radius.
#[derive(Clone, Copy, Debug)]
pub struct Drop {
    /// The left end of a pill, or a dot's.
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub radius: f32,
}

impl Drop {
    pub fn pill(x: f32, width: f32, radius: f32, y: f32) -> Self {
        Self {
            x,
            y,
            width,
            radius,
        }
    }

    pub fn ball(x: f32, y: f32, radius: f32) -> Self {
        Self::pill(x - radius, 2. * radius, radius, y)
    }

    /// Signed distance to its edge, negative inside.
    pub fn distance(&self, x: f32, y: f32) -> f32 {
        let left = self.x + self.radius;
        let right = left.max(self.x + self.width - self.radius);
        (x - x.clamp(left, right)).hypot(y - self.y) - self.radius
    }
}

/// Joins two distances softly. `k` is how far shapes reach for each other.
fn soft_min(a: f32, b: f32, k: f32) -> f32 {
    let t = (0.5 + 0.5 * (b - a) / k).clamp(0., 1.);
    b + (a - b) * t - k * t * (1. - t)
}

/// The distance to all drops together.
pub fn field(drops: &[Drop], reach: f32, x: f32, y: f32) -> f32 {
    drops
        .iter()
        .filter(|d| d.radius > 0.1)
        .map(|d| d.distance(x, y))
        .reduce(|a, b| soft_min(a, b, reach))
        .unwrap_or(f32::MAX)
}

/// The grid the big loaders are designed on.
pub const GRID: f32 = 48.; // not a design value: they are drawn at any size

fn loader_drops(kind: i32, t: f32) -> (Vec<Drop>, f32) {
    let ball = |x, y, r| Drop::ball(x, y, r);
    match kind {
        // One drop pulls apart into four while it turns, and comes together again.
        1 => {
            let out = (1. - (t / 420.).cos()) / 2.;
            let s = out * out * (3. - 2. * out);
            let place = |i: i32| {
                let a = t / 900. + i as f32 * TAU / 4.;
                ball(
                    24. + 13.5 * s * a.cos(),
                    24. + 13.5 * s * a.sin(),
                    6.6 - 1.8 * s,
                )
            };
            ((0..4).map(place).collect(), 7.)
        }
        // Five drops in a row, passing a wave along.
        2 => {
            let place = |i: i32| {
                let s = (t / 300. - i as f32 * 0.85).sin();
                ball(5. + i as f32 * 9.5, 24. - 6. * s, 3.1 + 1.1 * s.max(0.))
            };
            ((0..5).map(place).collect(), 4.5)
        }
        // Small drops fall into a big one, which swells a little each time.
        3 => {
            let mut all = vec![ball(24., 24., 8. + 0.9 * (t / 233.).sin())];
            all.extend((0..4).map(|i| {
                let turns = t / 1800. + i as f32 / 4.;
                let p = turns.fract();
                let a = i as f32 * 2.4 + turns.floor() * 1.7 + p * 1.6;
                let far = 20.5 * (1. - p * p);
                let r = 2.7 * (p * 4.).min(1.);
                ball(24. + far * a.cos(), 24. + far * a.sin(), r)
            }));
            (all, 5.)
        }
        // Three drops run round. Each speeds up and slows down, so they catch each other and part.
        _ => {
            let place = |i: i32| {
                let start = t / 620. + i as f32 * TAU / 3.;
                let a = start + 0.95 * start.sin();
                ball(
                    24. + 13. * a.cos(),
                    24. + 13. * a.sin(),
                    5.2 - i as f32 * 0.7,
                )
            };
            ((0..3).map(place).collect(), 7.)
        }
    }
}

/// The big loaders: 0 round, 1 splitting, 2 wave, 3 gathering, on [`GRID`], and how far their drops
/// reach for each other. As `done` goes from 0 to 1, the drops pull together into one.
pub fn loader(kind: i32, time: f32, done: f32) -> (Vec<Drop>, f32) {
    let (mut drops, pull) = loader_drops(kind, time);
    for (i, d) in drops.iter_mut().enumerate() {
        let (x, r) = (d.x + d.radius, d.radius);
        let radius = r + (if i == 0 { 16. } else { 11. } - r) * done;
        *d = Drop::ball(x + (24. - x) * done, d.y + (24. - d.y) * done, radius);
    }
    (drops, pull * (1. - done) + 0.5)
}
