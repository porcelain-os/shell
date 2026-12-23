//! Shapes that flow together like drops: loading, page dots, the round button. Each is drawn as
//! white with alpha, for Slint to color, and only while something moves.
//!
//! Sizes are logical pixels, times are milliseconds.

use std::f32::consts::{PI, TAU};

use porcelain_theme::{button, line, loading, pages as pages_tokens, workspaces};
use slint::{Image, Model, ModelExt, ModelRc};

use crate::art::{Mask, cover};

/// A round piece: a dot, or a pill when `width` is more than twice its radius.
#[derive(Clone, Copy, Debug)]
struct Drop {
    /// The left end of a pill, or a dot's.
    x: f32,
    y: f32,
    width: f32,
    radius: f32,
}

impl Drop {
    fn pill(x: f32, width: f32, radius: f32, y: f32) -> Self {
        Self {
            x,
            y,
            width,
            radius,
        }
    }

    fn ball(x: f32, y: f32, radius: f32) -> Self {
        Self::pill(x - radius, 2. * radius, radius, y)
    }

    fn distance(&self, x: f32, y: f32) -> f32 {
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
fn field(drops: &[Drop], reach: f32, x: f32, y: f32) -> f32 {
    drops
        .iter()
        .filter(|d| d.radius > 0.1)
        .map(|d| d.distance(x, y))
        .reduce(|a, b| soft_min(a, b, reach))
        .unwrap_or(f32::MAX)
}

fn draw(drops: &[Drop], reach: f32, width: f32, height: f32, scale: f32) -> Image {
    let size = |v: f32| (v * scale).round().max(1.) as usize;
    Mask::new(size(width), size(height), |x, y| {
        cover(field(drops, reach.max(0.01), x / scale, y / scale) * scale)
    })
    .image()
}

/// The dots next to words: one drop travels through three.
pub fn dots(time: f32, scale: f32) -> Image {
    let y = loading::DOTS_HEIGHT as f32 / 2.;
    let still = [5., 15., 25.].map(|x| Drop::ball(x, y, 2.4));
    let [a, b, c] = still;
    let moving = Drop::ball(15. - 10. * (time / 520.).cos(), y, 3.2);
    let (w, h) = (loading::DOTS_WIDTH as f32, loading::DOTS_HEIGHT as f32);
    draw(&[a, b, c, moving], 5., w, h, scale)
}

/// The grid the big loaders are designed on.
const GRID: f32 = 48.; // not a design value: they are drawn at any size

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

/// The big loaders: 0 round, 1 splitting, 2 wave, 3 gathering. As `done` goes from 0 to 1, the
/// drops pull together into one.
pub fn loader(kind: i32, time: f32, done: f32, size: f32, scale: f32) -> Image {
    let (mut drops, pull) = loader_drops(kind, time);
    for (i, d) in drops.iter_mut().enumerate() {
        let (x, r) = (d.x + d.radius, d.radius);
        let radius = r + (if i == 0 { 16. } else { 11. } - r) * done;
        *d = Drop::ball(x + (24. - x) * done, d.y + (24. - d.y) * done, radius);
    }
    draw(
        &drops,
        pull * (1. - done) + 0.5,
        GRID,
        GRID,
        scale * size / GRID,
    )
}

/// How tall the pictures of the lines are.
const LINE_HEIGHT: f32 = loading::INCOMING_HEIGHT as f32;

/// How long it takes isn't known: a drop runs up and down the line.
pub fn busy(width: f32, time: f32, scale: f32) -> Image {
    let end = |t: f32| {
        let p = (t / 1300.).rem_euclid(2.);
        let q = if p < 1. { p } else { 2. - p };
        q * q * (3. - 2. * q)
    };
    let (a, b) = (end(time), end(time - 230.));
    let x = 5. + a.min(b) * (width - 10.);
    let y = 5. + a.max(b) * (width - 10.);
    let thin = ((y - x) / 90.).clamp(0., 1.);
    let r = 5. - thin * (5. - line::THICKNESS as f32 / 2.);
    let drop = Drop::pill(x - 5., y - x + 10., r, LINE_HEIGHT / 2.);
    draw(&[drop], 1., width, LINE_HEIGHT, scale)
}

/// Something coming in: drops run along the line and join what is already there. `on` fades the
/// drops when it's paused or done.
pub fn incoming(width: f32, at: f32, on: f32, time: f32, scale: f32) -> Image {
    let y = LINE_HEIGHT / 2.;
    let x = 4. + at.clamp(0., 1.) * (width - 8.);
    let swell = 1.4 * on * (time / 500. * TAU).cos().max(0.);
    let mut drops = vec![
        Drop::pill(0., x, line::THICKNESS as f32 / 2., y),
        Drop::pill(x - 8., 8., 3.4 + swell * 0.5, y),
    ];
    drops.extend((0..3).map(|i| {
        let p = (time / 1500. + i as f32 / 3.).fract();
        let r = 2.6 * on * (p * 5.).min(1.);
        Drop::pill(width - 4. - p * p * (width - 4. - x) - r, 2. * r, r, y)
    }));
    draw(&drops, 9., width, LINE_HEIGHT, scale)
}

/// The values of a list that moves: Slint draws again when one of them changes.
fn tracked(list: &ModelRc<f32>) -> impl Iterator<Item = f32> + '_ {
    (0..list.row_count()).filter_map(|i| list.row_data_tracked(i))
}

/// How tall the page dots' picture is, and where the first dot starts.
pub const PAGES_HEIGHT: f32 = pages_tokens::HEIGHT as f32;
const PAGES_LEFT: f32 = pages_tokens::START as f32;

/// The dots for pages or desktops. `wide` says for each how much of the pill's width it holds
/// open (0 or 1, or between while it moves), `there` how far it has grown in, and `bud` how far
/// the faint new one at the end is out.
pub fn pages(wide: &ModelRc<f32>, there: &ModelRc<f32>, bud: f32, scale: f32) -> Image {
    let (dot, gap) = (workspaces::DOT_SIZE as f32, workspaces::DOT_GAP as f32);
    let pill = workspaces::PILL_WIDTH as f32;
    let y = PAGES_HEIGHT / 2.;
    let mut x = PAGES_LEFT;
    let mut drops = Vec::new();
    for (wide, there) in tracked(wide).zip(tracked(there)) {
        let width = (dot + wide * (pill - dot)) * there;
        drops.push(Drop::pill(x, width, width.min(dot) / 2., y));
        x += width + gap * there;
    }
    if bud > 0.01 {
        let width = (dot * bud).max(bud * workspaces::BUD_WIDTH as f32);
        let from = x - gap - dot + bud * (gap + dot);
        drops.push(Drop::pill(from, width, dot / 2. * bud, y));
    }
    let width = x + workspaces::BUD_WIDTH as f32 + gap;
    let reach = workspaces::REACH as f32;
    draw(&drops, reach, width, PAGES_HEIGHT, scale)
}

/// The round button opening into more: a drop at 0 and one at each place, pinching apart. With
/// `line`, only the thin line along their edge.
pub fn buds(places: &ModelRc<f32>, line: bool, scale: f32) -> Image {
    let size = button::ROUND as f32;
    let step = size + button::ROUND_GAP as f32;
    let places: Vec<f32> = tracked(places).collect();
    let all = places.len() as f32 * step;
    let far = places.last().copied().unwrap_or_default();
    let r = size / 2.;
    let drops: Vec<Drop> = std::iter::once(0.)
        .chain(places)
        .map(|x| Drop::pill(x, size, r, r))
        .collect();
    let reach = 18. * (PI * (far / all.max(1.)).clamp(0., 1.)).sin();
    if !line {
        return draw(&drops, reach, size + all, size, scale);
    }
    let thin = scale.floor().max(1.);
    let pixels = |v: f32| (v * scale).round().max(1.) as usize;
    Mask::new(pixels(size + all), pixels(size), |x, y| {
        let d = field(&drops, reach.max(0.01), x / scale, y / scale) * scale;
        cover(d) - cover(d + thin)
    })
    .image()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How many separate pieces the row through the middle shows.
    fn pieces(image: &Image) -> usize {
        let pixels = image.to_rgba8_premultiplied().expect("a drawn picture");
        let (w, h) = (pixels.width() as usize, pixels.height() as usize);
        let row = &pixels.as_slice()[h / 2 * w..(h / 2 + 1) * w];
        let on: Vec<bool> = row.iter().map(|p| p.a > 127).collect();
        on.windows(2).filter(|p| !p[0] && p[1]).count() + usize::from(on[0])
    }

    fn model(values: &[f32]) -> ModelRc<f32> {
        ModelRc::from(values)
    }

    #[test]
    fn dots_at_rest_stay_apart() {
        let image = pages(&model(&[0., 1., 0., 0.]), &model(&[1.; 4]), 0., 2.);
        assert_eq!(pieces(&image), 4);
    }

    #[test]
    fn the_round_button_opens_like_a_drop() {
        assert_eq!(pieces(&buds(&model(&[0., 0., 0.]), false, 2.)), 1);
        assert_eq!(pieces(&buds(&model(&[20., 22., 24.]), false, 2.)), 1);
        assert_eq!(pieces(&buds(&model(&[46., 92., 138.]), false, 2.)), 4);
    }

    #[test]
    fn a_finished_loader_is_one_round_drop() {
        for kind in 0..4 {
            let image = loader(kind, 777., 1., 48., 1.);
            let pixels = image.to_rgba8_premultiplied().unwrap();
            let ink: u32 = pixels.as_slice().iter().map(|p| u32::from(p.a)).sum();
            let area = ink as f32 / 255.;
            let round = PI * 16. * 16.;
            assert!((area / round - 1.).abs() < 0.06, "{kind}: {area} {round}");
        }
    }

    #[test]
    fn lines_stay_inside_their_picture() {
        for t in [0., 400., 1300., 2222.] {
            assert_eq!(busy(200., t, 1.).size().width, 200);
            assert_eq!(incoming(200., 0.4, 1., t, 1.).size().width, 200);
        }
    }
}
