//! Pictures that Slint can't draw itself. They are drawn for the screen's own pixels and never
//! stretched (Slint makes the corners of stretchable pictures too big on sharp screens). Icons and
//! glows are kept once drawn.

use std::cell::RefCell;
use std::collections::HashMap;

use kurbo::{BezPath, PathEl, Point};
use porcelain_theme::{glass, icon as icon_tokens};
use slint::{Color, Image, Rgba8Pixel, SharedPixelBuffer};
use tiny_skia::{FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform};

const ICONS: &str = include_str!("../icons/icons.txt");

/// The CSS shadow the glow was designed with blurs by half its number: 1.16 x the token, halved.
const GLOW_SIGMA: f32 = icon_tokens::GLOW_RADIUS as f32 * 0.58;
/// The glow follows a shape one pixel wider.
const GLOW_SPREAD: f32 = icon_tokens::GLOW_SPREAD as f32;
/// How far a glow can be seen from its shape: three times its softness.
pub const GLOW_REACH: f32 = icon_tokens::GLOW_REACH as f32;

#[derive(Clone, PartialEq, Eq, Hash)]
enum Key {
    Icon(String, u32, u32),
    IconGlow(String, u32, u32),
    Around(u32, u32, u32, u32),
}

thread_local! {
    static DRAWN: RefCell<HashMap<Key, Image>> = RefCell::default();
}

/// The picture for `key`, drawn the first time it's asked for.
fn once(key: Key, draw: impl FnOnce() -> Image) -> Image {
    if let Some(image) = DRAWN.with_borrow(|all| all.get(&key).cloned()) {
        return image;
    }
    let image = draw();
    DRAWN.with_borrow_mut(|all| all.insert(key, image.clone()));
    image
}

/// Alpha values, one per pixel.
pub(crate) struct Mask {
    pub width: usize,
    pub height: usize,
    pub alpha: Vec<f32>,
}

impl Mask {
    /// Asks `alpha` for the middle of every pixel.
    pub fn new(width: usize, height: usize, mut alpha: impl FnMut(f32, f32) -> f32) -> Self {
        let mut all = Vec::with_capacity(width * height);
        for y in 0..height {
            for x in 0..width {
                all.push(alpha(x as f32 + 0.5, y as f32 + 0.5).clamp(0., 1.));
            }
        }
        Self {
            width,
            height,
            alpha: all,
        }
    }

    /// A white picture with these alphas. Slint gives it its color.
    pub fn image(&self) -> Image {
        let mut buffer =
            SharedPixelBuffer::<Rgba8Pixel>::new(self.width as u32, self.height as u32);
        for (to, alpha) in buffer.make_mut_slice().iter_mut().zip(&self.alpha) {
            let v = (alpha * 255.).round() as u8;
            *to = Rgba8Pixel::new(v, v, v, v);
        }
        Image::from_rgba8_premultiplied(buffer)
    }

    /// Blurs it, `sigma` pixels soft.
    pub fn blur(&mut self, sigma: f32) {
        let reach = (sigma * 3.).ceil() as isize;
        let mut weights: Vec<f32> = (-reach..=reach)
            .map(|i| (-((i * i) as f32) / (2. * sigma * sigma)).exp())
            .collect();
        let sum: f32 = weights.iter().sum();
        weights.iter_mut().for_each(|w| *w /= sum);
        let (w, h) = (self.width, self.height);
        let mut pass = |step: usize, length: usize, lines: usize, next: usize| {
            let mut line = vec![0.; length];
            for l in 0..lines {
                for (i, to) in line.iter_mut().enumerate() {
                    *to = weights
                        .iter()
                        .enumerate()
                        .map(|(k, weight)| {
                            let at = i as isize + k as isize - reach;
                            if at < 0 || at >= length as isize {
                                0.
                            } else {
                                weight * self.alpha[l * next + at as usize * step]
                            }
                        })
                        .sum();
                }
                for (i, v) in line.iter().enumerate() {
                    self.alpha[l * next + i * step] = *v;
                }
            }
        };
        pass(1, w, h, w);
        pass(w, h, w, 1);
    }
}

/// How far a point is from a rounded rectangle at (0, 0): below zero inside it.
pub(crate) fn distance(x: f32, y: f32, width: f32, height: f32, radius: f32) -> f32 {
    let qx = (x - width / 2.).abs() - (width / 2. - radius);
    let qy = (y - height / 2.).abs() - (height / 2. - radius);
    qx.max(0.).hypot(qy.max(0.)) + qx.max(qy).min(0.) - radius
}

/// How much of a pixel a shape covers when its edge is `distance` away.
pub(crate) fn cover(distance: f32) -> f32 {
    (0.5 - distance).clamp(0., 1.)
}

// ---- Icons

/// An icon's lines, as SVG path data on a 24 x 24 grid.
fn lines(name: &str) -> Option<&'static str> {
    ICONS
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .find_map(|(of, lines)| (of == name).then_some(lines))
}

/// The names of every icon there is.
pub fn icon_names() -> impl Iterator<Item = &'static str> {
    ICONS
        .lines()
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| line.split('\t').next())
        .filter(|name| !name.is_empty())
}

/// How wide an icon's picture and its lines are, in pixels.
fn icon_pixels(size: f32, scale: f32) -> (f32, f32) {
    let whole = |v: f32| (v * scale).round().max(1.);
    (whole(size), whole(icon_tokens::STROKE as f32))
}

/// The middle of an icon's lines, in pixels from the left and the top of its picture. Lines of an
/// odd width lie around the middle of a pixel, even where the picture's own middle is between two.
pub fn icon_middle(size: f32, scale: f32) -> f32 {
    let (pixels, stroke) = icon_pixels(size, scale);
    if stroke % 2. == 1. {
        (pixels / 2.).floor() + 0.5
    } else {
        (pixels / 2.).round()
    }
}

/// SVG path data in pixels. With `whole`, every corner sits on whole pixels, so thin lines stay
/// crisp; the curves between them move along.
fn outline(
    data: &str,
    size: f32,
    middle: f32,
    margin: f32,
    whole: bool,
) -> Option<tiny_skia::Path> {
    let path = BezPath::from_svg(data).ok()?;
    let place = |p: Point| {
        let at = |v: f64| middle + (v as f32 - 12.) * size / 24.;
        (at(p.x), at(p.y))
    };
    // Counted from the middle, so what lies as far to one side as to the other stays so.
    let snap = |v: f32| {
        if whole {
            middle + (v - middle).round()
        } else {
            v
        }
    };
    // A circle stays round: it is as wide as it is high, also where its ends round differently.
    let circle = |start: usize| {
        let ends: Vec<_> = path.elements()[start..]
            .iter()
            .enumerate()
            .take_while(|(i, part)| {
                *i == 0 || !matches!(part, PathEl::MoveTo(_) | PathEl::ClosePath)
            })
            .map(|(i, part)| match *part {
                PathEl::CurveTo(_, _, p) => Some(place(p)),
                PathEl::MoveTo(p) if i == 0 => Some(place(p)),
                _ => None,
            })
            .collect::<Option<_>>()?;
        let ends_of = |of: fn(&(f32, f32)) -> f32| {
            let all = ends.iter().map(of);
            (
                all.clone().fold(f32::MAX, f32::min),
                all.fold(f32::MIN, f32::max),
            )
        };
        let ((left, right), (top, bottom)) = (ends_of(|p| p.0), ends_of(|p| p.1));
        let wide = right - left;
        let closed = path.elements().get(start + ends.len()) == Some(&PathEl::ClosePath);
        if !whole || !closed || wide <= 0. || (wide - (bottom - top)).abs() > 0.01 {
            return None;
        }
        let across = (snap(right) - snap(left)).min(snap(bottom) - snap(top));
        let from = |low: f32, high: f32| {
            let (a, b) = (snap(low), snap(high) - across);
            let off = |v: f32| (v + across / 2. - (low + high) / 2.).abs();
            if off(a) <= off(b) { a } else { b }
        };
        let (x, y, larger) = (from(left, right), from(top, bottom), across / wide);
        Some(move |(px, py): (f32, f32)| (x + (px - left) * larger, y + (py - top) * larger))
    };
    let mut round = None;
    let mut out = PathBuilder::new();
    let (mut last, mut start) = (Point::ZERO, Point::ZERO);
    let m = margin;
    for (i, part) in path.elements().iter().enumerate() {
        if let PathEl::MoveTo(_) = part {
            round = circle(i);
        }
        let corner = |p: Point| {
            let (x, y) = place(p);
            round.map_or((snap(x), snap(y)), |round| round((x, y)))
        };
        // A curve's handle moves as far as the corner it belongs to.
        let handle = |c: Point, of: Point| {
            let ((x, y), (ox, oy), (sx, sy)) = (place(c), place(of), corner(of));
            round.map_or((x + sx - ox, y + sy - oy), |round| round((x, y)))
        };
        match *part {
            PathEl::MoveTo(p) => {
                let (x, y) = corner(p);
                out.move_to(x + m, y + m);
                (last, start) = (p, p);
            }
            PathEl::LineTo(p) => {
                // A dot is a line with almost no length: it needs some to be drawn, but not more.
                let (x, y) = if (p - last).hypot() < 0.1 {
                    let (x, y) = corner(last);
                    (x + 0.01, y)
                } else {
                    corner(p)
                };
                out.line_to(x + m, y + m);
                last = p;
            }
            PathEl::QuadTo(c, p) => {
                let ((cx, cy), (x, y)) = (handle(c, p), corner(p));
                out.quad_to(cx + m, cy + m, x + m, y + m);
                last = p;
            }
            PathEl::CurveTo(a, b, p) => {
                let ((ax, ay), (bx, by), (x, y)) = (handle(a, last), handle(b, p), corner(p));
                out.cubic_to(ax + m, ay + m, bx + m, by + m, x + m, y + m);
                last = p;
            }
            PathEl::ClosePath => {
                // tiny-skia starts thin lines a little earlier, for their round end. Closed from
                // there, the last side would lean.
                if last != start {
                    let (x, y) = corner(start);
                    out.line_to(x + m, y + m);
                }
                out.close();
                last = start;
            }
        }
    }
    out.finish()
}

/// Draws an icon in white with lines `stroke` wide, `margin` pixels from the picture's edge.
fn draw_icon(name: &str, size: f32, scale: f32, wider: f32, margin: usize) -> Option<Pixmap> {
    let lines = lines(name)?;
    let (pixels, stroke) = icon_pixels(size, scale);
    let middle = icon_middle(size, scale);
    let side = pixels as u32 + 2 * margin as u32;
    let mut map = Pixmap::new(side, side)?;
    let mut paint = Paint::default();
    paint.set_color(tiny_skia::Color::WHITE);
    paint.anti_alias = true;
    // The gear's teeth are smaller than a pixel: moved to whole ones, they would bend.
    let whole = name != "settings";
    if let Some(path) = outline(lines, pixels, middle, margin as f32, whole) {
        let stroke = Stroke {
            width: stroke + wider,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        map.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
    Some(map)
}

fn to_image(map: &Pixmap) -> Image {
    Image::from_rgba8_premultiplied(SharedPixelBuffer::clone_from_slice(
        map.data(),
        map.width(),
        map.height(),
    ))
}

/// An icon in white, `size` wide. An unknown name draws nothing and says so once.
pub fn icon(name: &str, size: f32, scale: f32) -> Image {
    once(
        Key::Icon(name.into(), size.to_bits(), scale.to_bits()),
        || match draw_icon(name, size, scale, 0., 0) {
            Some(map) => to_image(&map),
            None => {
                if !name.is_empty() {
                    eprintln!("porcelain-kit: there is no icon called \"{name}\"");
                }
                Image::default()
            }
        },
    )
}

/// The soft light around an icon's lines. It reaches [`GLOW_REACH`] past the icon on every side.
pub fn icon_glow(name: &str, size: f32, scale: f32) -> Image {
    once(
        Key::IconGlow(name.into(), size.to_bits(), scale.to_bits()),
        || {
            let margin = (GLOW_REACH * scale).round() as usize;
            let Some(map) = draw_icon(name, size, scale, 2. * GLOW_SPREAD * scale, margin) else {
                return Image::default();
            };
            let alphas = map
                .data()
                .as_chunks::<4>()
                .0
                .iter()
                .map(|p| f32::from(p[3]) / 255.);
            let mut mask = Mask {
                width: map.width() as usize,
                height: map.height() as usize,
                alpha: alphas.collect(),
            };
            mask.blur(GLOW_SIGMA * scale);
            mask.image()
        },
    )
}

// ---- Around things

/// The glow around something with round corners, with a hole where the thing is, so it never shows
/// through glass. It reaches [`GLOW_REACH`] past it.
pub fn around(width: f32, height: f32, radius: f32, scale: f32) -> Image {
    let (w, h) = ((width * scale).round(), (height * scale).round());
    let radius = (radius * scale).min(w / 2.).min(h / 2.);
    if w < 1. || h < 1. {
        return Image::default();
    }
    let (reach, spread) = ((GLOW_REACH * scale).round(), GLOW_SPREAD * scale);
    let sigma = GLOW_SIGMA * scale;
    let key = Key::Around(w as u32, h as u32, radius.to_bits(), scale.to_bits());
    once(key, || {
        let mut mask = Mask::new(
            (w + 2. * reach) as usize,
            (h + 2. * reach) as usize,
            |x, y| {
                cover(distance(
                    x - reach + spread,
                    y - reach + spread,
                    w + 2. * spread,
                    h + 2. * spread,
                    radius + spread,
                ))
            },
        );
        mask.blur(sigma);
        let across = mask.width;
        for (i, alpha) in mask.alpha.iter_mut().enumerate() {
            let (x, y) = ((i % across) as f32 + 0.5, (i / across) as f32 + 0.5);
            *alpha *= 1. - cover(distance(x - reach, y - reach, w, h, radius));
        }
        mask.image()
    })
}

/// The soft shadow of see-through glass that floats over the desktop: only around it, not under it.
/// The picture reaches `shadow_reach` past the glass on every side. Slint's own shadows need the
/// graphics chip.
pub fn shadow(width: f32, height: f32, radius: f32, scale: f32) -> Image {
    // As soft as it is, it can be drawn small and made bigger.
    const SMALLER: f32 = 8.; // not a design value
    let (w, h) = ((width * scale).round(), (height * scale).round());
    let (radius, reach) = (radius * scale, (shadow_reach() * scale).round());
    let drop = porcelain_theme::menu_glass::SHADOW_DROP as f32 * scale;
    // CSS shadows blur by half their number.
    let sigma = porcelain_theme::menu_glass::SHADOW_BLUR as f32 / 2. * scale;
    let across = |length: f32| ((length + 2. * reach) / SMALLER).ceil() as usize + 2;
    let mut soft = Mask::new(across(w), across(h), |x, y| {
        let (x, y) = (
            (x - 1.) * SMALLER - reach,
            (y - 1.) * SMALLER - reach - drop,
        );
        (0.5 - distance(x, y, w, h, radius) / SMALLER).clamp(0., 1.)
    });
    soft.blur(sigma / SMALLER);
    let at = |x: usize, y: usize| soft.alpha[y * soft.width + x];
    Mask::new(
        (w + 2. * reach) as usize,
        (h + 2. * reach) as usize,
        |x, y| {
            let (sx, sy) = (x / SMALLER + 0.5, y / SMALLER + 0.5);
            let (left, top) = (sx as usize, sy as usize);
            let (fx, fy) = (sx.fract(), sy.fract());
            let line = |y| at(left, y) * (1. - fx) + at(left + 1, y) * fx;
            let shade = line(top) * (1. - fy) + line(top + 1) * fy;
            shade * (1. - cover(distance(x - reach, y - reach, w, h, radius)))
        },
    )
    .image()
}

/// How far `shadow` can be seen from the glass.
pub fn shadow_reach() -> f32 {
    use porcelain_theme::menu_glass::{SHADOW_BLUR, SHADOW_DROP};
    (SHADOW_BLUR * 1.5 + SHADOW_DROP).ceil() as f32
}

/// Which piece of an edge to draw. A tall slab's edge comes in four strips, so nothing is drawn
/// over its empty middle; a low one's comes whole.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Strip {
    Whole,
    Top,
    Bottom,
    Left,
    Right,
}

/// The edge of a slab: one faint line, and a hairline of light inside it that fades from the top
/// left to the bottom right. The picture reaches one logical pixel past the slab on every side;
/// the line lies there if `outside` is 1, and just inside the slab if it's 0. `strip` is 0 for all
/// of it, or 1 to 4 for its top, bottom, left and right.
#[allow(clippy::too_many_arguments)]
pub fn edge(
    strip: i32,
    width: f32,
    height: f32,
    radius: f32,
    outside: f32,
    line: Color,
    rim: [Color; 3],
    scale: f32,
) -> Image {
    let strip = match strip {
        1 => Strip::Top,
        2 => Strip::Bottom,
        3 => Strip::Left,
        4 => Strip::Right,
        _ => Strip::Whole,
    };
    let thin = scale.floor().max(1.);
    let (w, h) = ((width * scale).round(), (height * scale).round());
    if w < 1. || h < 1. || w > 16384. || h > 16384. {
        return Image::default();
    }
    let radius = (radius * scale).min(w / 2.).min(h / 2.);
    let pad = scale.round().max(1.);
    // Everything that isn't straight, and how deep the straight parts are.
    let corner = (radius.ceil() + pad + 1.).min(((h + 2. * pad) / 2.).floor());
    let deep = pad + thin + 1.;
    let (all_w, all_h) = (w + 2. * pad, h + 2. * pad);
    // Where the strip starts in the whole picture, and its size.
    let (left, top, pw, ph) = match strip {
        Strip::Whole => (0., 0., all_w, all_h),
        Strip::Top => (0., 0., all_w, corner),
        Strip::Bottom => (0., all_h - corner, all_w, corner),
        Strip::Left => (0., corner, deep, all_h - 2. * corner),
        Strip::Right => (all_w - deep, corner, deep, all_h - 2. * corner),
    };
    if pw < 1. || ph < 1. {
        return Image::default();
    }
    let angle = (glass::EDGE_ANGLE as f32).to_radians();
    let (dx, dy) = (angle.sin(), -angle.cos());
    let along = (w * dx).abs() + (h * dy).abs();
    let color = |c: Color| {
        let c = c.to_argb_f32();
        [c.red, c.green, c.blue, c.alpha]
    };
    let (line, rim) = (color(line), rim.map(color));
    let middle = glass::RIM_MIDDLE as f32;
    let (line_out, line_in) = (outside * thin, (outside - 1.) * thin);
    let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(pw as u32, ph as u32);
    let across = pw as usize;
    for (i, to) in buffer.make_mut_slice().iter_mut().enumerate() {
        let x = (i % across) as f32 + 0.5 + left - pad;
        let y = (i / across) as f32 + 0.5 + top - pad;
        let d = distance(x, y, w, h, radius);
        if !(-thin - 1. ..=thin + 1.).contains(&d) {
            continue;
        }
        let on_line = cover(d - line_out) - cover(d - line_in);
        let on_rim = cover(d) - cover(d + thin);
        let t = (((x - w / 2.) * dx + (y - h / 2.) * dy) / along + 0.5).clamp(0., 1.);
        let (a, b, k) = if t < middle {
            (rim[0], rim[1], t / middle)
        } else {
            (rim[1], rim[2], (t - middle) / (1. - middle))
        };
        let light: [f32; 4] = std::array::from_fn(|i| a[i] + (b[i] - a[i]) * k);
        // The light over the line, with colors multiplied by alpha.
        let (la, ra) = (line[3] * on_line, light[3] * on_rim);
        let mix = |i: usize| light[i] * ra + line[i] * la * (1. - ra);
        let byte = |v: f32| (v * 255.).round() as u8;
        *to = Rgba8Pixel::new(
            byte(mix(0)),
            byte(mix(1)),
            byte(mix(2)),
            byte(ra + la * (1. - ra)),
        );
    }
    Image::from_rgba8_premultiplied(buffer)
}

/// A dashed line around a drop area.
pub fn dashes(width: f32, height: f32, radius: f32, scale: f32) -> Image {
    let (w, h) = ((width * scale).round(), (height * scale).round());
    let thin = scale.floor().max(1.);
    let Some(mut map) = Pixmap::new(w as u32, h as u32) else {
        return Image::default();
    };
    let inset = f64::from(thin) / 2.;
    let shape = kurbo::RoundedRect::new(
        inset,
        inset,
        f64::from(w) - inset,
        f64::from(h) - inset,
        f64::from(radius * scale),
    );
    let mut path = PathBuilder::new();
    for part in kurbo::Shape::path_elements(&shape, 0.05) {
        let f = |p: Point| (p.x as f32, p.y as f32);
        match part {
            PathEl::MoveTo(p) => path.move_to(f(p).0, f(p).1),
            PathEl::LineTo(p) => path.line_to(f(p).0, f(p).1),
            PathEl::QuadTo(a, p) => path.quad_to(f(a).0, f(a).1, f(p).0, f(p).1),
            PathEl::CurveTo(a, b, p) => {
                path.cubic_to(f(a).0, f(a).1, f(b).0, f(b).1, f(p).0, f(p).1);
            }
            PathEl::ClosePath => path.close(),
        }
    }
    let (Some(path), dash) = (path.finish(), 3. * scale) else {
        return Image::default();
    };
    let mut paint = Paint::default();
    paint.set_color(tiny_skia::Color::WHITE);
    let stroke = Stroke {
        width: thin,
        dash: tiny_skia::StrokeDash::new(vec![dash, dash], 0.),
        ..Stroke::default()
    };
    map.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    to_image(&map)
}

// ---- Graphs

/// Part of a ring, from the top, clockwise. `at` runs from 0 to 1.
pub fn arc(size: f32, stroke: f32, at: f32, scale: f32) -> Image {
    let (side, thick) = ((size * scale).round(), stroke * scale);
    let radius = (side - thick) / 2.;
    let turn = std::f32::consts::TAU * at.clamp(0., 1.);
    let cap = |angle: f32, x: f32, y: f32| {
        (x - radius * angle.sin()).hypot(y + radius * angle.cos()) - thick / 2.
    };
    Mask::new(side as usize, side as usize, |x, y| {
        if at <= 0. {
            return 0.;
        }
        let (x, y) = (x - side / 2., y - side / 2.);
        let ring = (x.hypot(y) - radius).abs() - thick / 2.;
        let mut angle = x.atan2(-y);
        if angle < 0. {
            angle += std::f32::consts::TAU;
        }
        cover(if at >= 1. || angle <= turn {
            ring
        } else {
            cap(0., x, y).min(cap(turn, x, y))
        })
    })
    .image()
}

/// A line over time from values between 0 and 1, or the area under it.
pub fn graph(
    values: &slint::ModelRc<f32>,
    width: f32,
    height: f32,
    filled: bool,
    scale: f32,
) -> Image {
    use slint::Model;
    let values: Vec<f32> = values.iter().collect();
    let (w, h) = ((width * scale).round(), (height * scale).round());
    let Some(mut map) = Pixmap::new(w.max(1.) as u32, h.max(1.) as u32) else {
        return Image::default();
    };
    if values.len() < 2 {
        return Image::default();
    }
    let line = porcelain_theme::graph::STROKE as f32 * scale;
    // Room for the line's own thickness at the ends.
    let (left, top) = (line / 2., line / 2.);
    let place = |i: usize| {
        (
            left + (w - line) * i as f32 / (values.len() - 1) as f32,
            top + (h - line) * (1. - values[i].clamp(0., 1.)),
        )
    };
    let mut path = PathBuilder::new();
    let (x, y) = place(0);
    path.move_to(x, y);
    for i in 1..values.len() {
        let (x, y) = place(i);
        path.line_to(x, y);
    }
    if filled {
        path.line_to(w - left, h);
        path.line_to(left, h);
        path.close();
    }
    let Some(path) = path.finish() else {
        return Image::default();
    };
    let mut paint = Paint::default();
    paint.set_color(tiny_skia::Color::WHITE);
    if filled {
        map.fill_path(
            &path,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    } else {
        let stroke = Stroke {
            width: line,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        map.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
    to_image(&map)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alpha(image: &Image, x: u32, y: u32) -> u8 {
        let pixels = image.to_rgba8_premultiplied().expect("a drawn picture");
        pixels.as_slice()[(y * pixels.width() + x) as usize].a
    }

    /// What is even in the original is even on every screen, around the middle that `Icon` uses.
    #[test]
    fn even_icons_stay_even() {
        for name in ["info", "square", "x", "plus", "grid", "columns"] {
            for size in 10..=24 {
                for scale in [1., 1.25, 1.5, 1.75, 2.] {
                    let size = size as f32;
                    let map = draw_icon(name, size, scale, 0., 0).expect(name);
                    let side = map.width();
                    let inked = |x: u32, y: u32| map.pixel(x, y).is_some_and(|p| p.alpha() > 24);
                    let twice = (2. * icon_middle(size, scale)) as u32;
                    let across: Vec<_> = (0..side)
                        .filter(|&x| (0..side).any(|y| inked(x, y)))
                        .collect();
                    let down: Vec<_> = (0..side)
                        .filter(|&y| (0..side).any(|x| inked(x, y)))
                        .collect();
                    for used in [across, down] {
                        let ends = used[0] + used[used.len() - 1] + 1;
                        assert_eq!(ends, twice, "{name} at {size}, {scale} times as large");
                    }
                }
            }
        }
    }

    /// Small circles don't become ovals, and dots don't become dashes.
    #[test]
    fn circles_and_dots_keep_their_shape() {
        let ends = |path: &tiny_skia::Path| {
            let b = path.bounds();
            (b.width(), b.height())
        };
        for size in 10..=40 {
            let (pixels, middle) = (size as f32, icon_middle(size as f32, 1.));
            for (x, y) in [(12., 12.), (16., 12.), (12., 13.), (12., 7.), (18., 5.)] {
                for r in [2., 3., 4.] {
                    let (left, right) = (x - r, x + r);
                    let data =
                        format!("M{left} {y}A{r} {r} 0 0 1 {right} {y}A{r} {r} 0 0 1 {left} {y}Z");
                    let (w, h) = ends(&outline(&data, pixels, middle, 0., true).unwrap());
                    assert!((w - h).abs() < 0.02, "{w} by {h}: {data} at {size}");
                }
                let dot = format!("M{x} {y}L{} {y}", x + 0.01);
                let (w, _) = ends(&outline(&dot, pixels, middle, 0., true).unwrap());
                assert!(w < 0.02, "a dot {w} wide at {size}");
            }
        }
    }

    #[test]
    fn every_icon_draws() {
        for name in icon_names() {
            for (size, scale) in [(16., 1.), (12., 1.), (24., 2.)] {
                let map = draw_icon(name, size, scale, 0., 0).expect(name);
                let ink: u32 = map
                    .data()
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|p| u32::from(p[3]))
                    .sum();
                assert!(ink > 255 * 3, "{name} at {size} is empty");
            }
        }
    }

    #[test]
    fn straight_lines_are_crisp() {
        // "minus" is one horizontal line: at every size it fills whole pixels only.
        for size in [12., 14., 16., 24.] {
            let map = draw_icon("minus", size, 1., 0., 0).unwrap();
            let middle = size as usize / 2;
            let column: Vec<u8> = (0..size as usize)
                .map(|y| map.data()[(y * size as usize + middle) * 4 + 3])
                .collect();
            assert_eq!(column.iter().filter(|a| **a > 0).count(), 1, "{column:?}");
        }
    }

    #[test]
    fn a_glow_leaves_its_shape_clear() {
        for (width, height, radius) in [(90., 30., 99.), (18., 18., 6.), (400., 300., 16.)] {
            let image = around(width, height, radius, 2.);
            let (w, h) = (image.size().width, image.size().height);
            let real = |v: f32| (v * 2. + 48.) as u32;
            assert_eq!((w, h), (real(width), real(height)), "pixel for pixel");
            assert_eq!(alpha(&image, w / 2, h / 2), 0);
            assert!(alpha(&image, w / 2, 22) > 60, "it glows at the edge");
            assert!(alpha(&image, w / 2, 0) < 4, "and is gone at its reach");
        }
    }

    #[test]
    fn the_light_comes_from_the_top_left() {
        let image = white_edge(0, 300., 30., 15., 1.);
        let size = image.size();
        assert_eq!((size.width, size.height), (302, 32));
        let (top_left, bottom_right) = (alpha(&image, 18, 1), alpha(&image, 283, 30));
        assert!(
            top_left > 150 && bottom_right < 60,
            "{top_left} {bottom_right}"
        );
    }

    fn white_edge(strip: i32, w: f32, h: f32, radius: f32, scale: f32) -> Image {
        let white = |a| Color::from_argb_u8(a, 255, 255, 255);
        let clear = Color::from_argb_u8(0, 0, 0, 0);
        let rim = [white(240), white(80), white(20)];
        edge(strip, w, h, radius, 1., clear, rim, scale)
    }

    /// Four strips make the same picture as the whole, on normal and on sharp screens.
    #[test]
    fn strips_fit_together() {
        for scale in [1., 1.25, 1.5, 2.] {
            let whole = white_edge(0, 200., 90., 16., scale);
            let strips = [1, 2, 3, 4].map(|s| white_edge(s, 200., 90., 16., scale));
            let (w, h) = (whole.size().width, whole.size().height);
            let (corner, deep) = (strips[0].size().height, strips[2].size().width);
            for y in 0..h {
                for x in 0..w {
                    let part = if y < corner {
                        alpha(&strips[0], x, y)
                    } else if y >= h - corner {
                        alpha(&strips[1], x, y + corner - h)
                    } else if x < deep {
                        alpha(&strips[2], x, y - corner)
                    } else if x >= w - deep {
                        alpha(&strips[3], x + deep - w, y - corner)
                    } else {
                        0
                    };
                    assert_eq!(alpha(&whole, x, y), part, "{x} {y} at {scale}");
                }
            }
        }
    }
}
