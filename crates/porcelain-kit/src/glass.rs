//! Glass for windows that have nothing to blur behind them.
//!
//! On the desktop the compositor blurs what is behind a window. Inside one window it can't, so a
//! menu or dialog that opens over the window's own content takes a picture of it once, when it
//! opens: blurred, more colorful, and with its brightness evened out so words stay readable.

use porcelain_theme::{login, menu_glass, window_glass};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

/// Colors as numbers from 0 to 1, small enough to blur fast.
struct Small {
    width: usize,
    height: usize,
    pixels: Vec<[f32; 3]>,
}

impl Small {
    /// Shrinks a picture `by` times, by averaging.
    fn new(from: &SharedPixelBuffer<Rgba8Pixel>, by: usize, solid: [u8; 3]) -> Self {
        let (w, h) = (from.width() as usize, from.height() as usize);
        let (width, height) = (w.div_ceil(by), h.div_ceil(by));
        let source = from.as_slice();
        let mut pixels = Vec::with_capacity(width * height);
        for y in 0..height {
            for x in 0..width {
                let (mut sum, mut count) = ([0u32; 3], 0);
                for row in (y * by..((y + 1) * by).min(h)).map(|y| &source[y * w..(y + 1) * w]) {
                    for p in &row[x * by..((x + 1) * by).min(w)] {
                        let (a, clear) = (u32::from(p.a), 255 - u32::from(p.a));
                        for (sum, (v, s)) in sum.iter_mut().zip([p.r, p.g, p.b].iter().zip(solid)) {
                            *sum += (u32::from(*v) * a + u32::from(s) * clear) / 255;
                        }
                        count += 1;
                    }
                }
                pixels.push(sum.map(|v| v as f32 / (count * 255) as f32));
            }
        }
        Self {
            width,
            height,
            pixels,
        }
    }

    /// Blurs it, `sigma` of its own pixels soft. The edges count as going on forever.
    fn blur(&mut self, sigma: f32) {
        if sigma < 0.1 {
            return;
        }
        let reach = (sigma * 3.).ceil() as isize;
        let mut weights: Vec<f32> = (-reach..=reach)
            .map(|i| (-((i * i) as f32) / (2. * sigma * sigma)).exp())
            .collect();
        let sum: f32 = weights.iter().sum();
        weights.iter_mut().for_each(|w| *w /= sum);
        let (w, h) = (self.width, self.height);
        for (step, length, lines, next) in [(1, w, h, w), (w, h, w, 1)] {
            let mut line = vec![[0f32; 3]; length];
            for l in 0..lines {
                for (i, to) in line.iter_mut().enumerate() {
                    *to = [0.; 3];
                    for (k, weight) in weights.iter().enumerate() {
                        let at = (i as isize + k as isize - reach).clamp(0, length as isize - 1);
                        let from = &self.pixels[l * next + at as usize * step];
                        for c in 0..3 {
                            to[c] += from[c] * weight;
                        }
                    }
                }
                for (i, v) in line.iter().enumerate() {
                    self.pixels[l * next + i * step] = *v;
                }
            }
        }
    }

    fn saturate(&mut self, amount: f32) {
        // The weights browsers use, which the look was chosen with.
        const LUMA: [f32; 3] = [0.213, 0.715, 0.072];
        for p in &mut self.pixels {
            let grey: f32 = (0..3).map(|c| p[c] * LUMA[c]).sum();
            *p = p.map(|v| (grey + (v - grey) * amount).clamp(0., 1.));
        }
    }

    fn even_out(&mut self, contrast: f32, brightness: f32) {
        for p in &mut self.pixels {
            *p = p.map(|v| {
                let v = ((v - 0.5) * contrast + 0.5).clamp(0., 1.);
                (v * brightness).clamp(0., 1.)
            });
        }
    }

    /// Keeps it bright enough for dark words, or dark enough for white ones, whatever the picture.
    fn hold_back(&mut self, dark: bool) {
        let limit = linear(if dark {
            login::WALLPAPER_DARK_BRIGHTEST
        } else {
            login::WALLPAPER_LIGHT_DARKEST
        } as f32);
        for p in &mut self.pixels {
            let bright = luminance(*p);
            if dark && bright > limit {
                *p = p.map(|v| unlinear(linear(v) * limit / bright));
            } else if !dark && bright < limit {
                let white = (limit - bright) / (1. - bright);
                *p = p.map(|v| {
                    let v = linear(v);
                    unlinear(v + (1. - v) * white)
                });
            }
        }
    }

    /// More colorful, and even enough for words on it.
    fn as_menu(&mut self, dark: bool) {
        let (saturation, contrast, brightness) = if dark {
            (
                menu_glass::DARK_SATURATION,
                menu_glass::DARK_CONTRAST,
                menu_glass::DARK_BRIGHTNESS,
            )
        } else {
            (
                menu_glass::LIGHT_SATURATION,
                menu_glass::LIGHT_CONTRAST,
                menu_glass::LIGHT_BRIGHTNESS,
            )
        };
        self.saturate(saturation as f32);
        self.even_out(contrast as f32, brightness as f32);
    }

    /// The color at a place, blended from its four neighbors.
    fn at(&self, x: f32, y: f32) -> [f32; 3] {
        let place = |v: f32, size: usize| {
            let v = (v - 0.5).clamp(0., size as f32 - 1.);
            (v as usize, (v as usize + 1).min(size - 1), v.fract())
        };
        let ((x0, x1, fx), (y0, y1, fy)) = (place(x, self.width), place(y, self.height));
        let p = |x: usize, y: usize| self.pixels[y * self.width + x];
        let (a, b, c, d) = (p(x0, y0), p(x1, y0), p(x0, y1), p(x1, y1));
        std::array::from_fn(|i| {
            let top = a[i] + (b[i] - a[i]) * fx;
            let bottom = c[i] + (d[i] - c[i]) * fx;
            top + (bottom - top) * fy
        })
    }

    /// A part of it at full size again, with fine grain so soft colors don't show steps.
    fn grown(
        &self,
        (left, top): (f32, f32),
        (width, height): (u32, u32),
        by: f32,
        grain: Grain,
    ) -> SharedPixelBuffer<Rgba8Pixel> {
        let mut out = SharedPixelBuffer::<Rgba8Pixel>::new(width, height);
        let mut noise = Noise(0x9e37_79b9);
        for (y, row) in out
            .make_mut_slice()
            .chunks_exact_mut(width as usize)
            .enumerate()
        {
            for (x, to) in row.iter_mut().enumerate() {
                let color = self.at((left + x as f32 + 0.5) / by, (top + y as f32 + 0.5) / by);
                let speck = noise.next() - 0.5;
                let c = color.map(|v| (grain.on(v, speck).clamp(0., 1.) * 255. + 0.5) as u8);
                *to = Rgba8Pixel::new(c[0], c[1], c[2], 255);
            }
        }
        out
    }
}

/// A color's part as an amount of light, and back.
fn linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn unlinear(v: f32) -> f32 {
    if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1. / 2.4) - 0.055
    }
}

fn luminance(c: [f32; 3]) -> f32 {
    0.2126 * linear(c[0]) + 0.7152 * linear(c[1]) + 0.0722 * linear(c[2])
}

/// Cheap even noise (xorshift).
struct Noise(u32);

impl Noise {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 >> 8) as f32 / (1 << 24) as f32
    }
}

/// What `over_picture` needs to know about the window, all in screen pixels.
#[derive(Clone, Copy, Debug)]
pub struct Over {
    /// Where the picture is: its left, top, width and height.
    pub picture: [f32; 4],
    /// The same of the glass.
    pub glass: [f32; 4],
    /// The color around the picture, and behind it where it is see-through.
    pub around: slint::Color,
    pub dark: bool,
    pub scale: f32,
}

/// Where a picture is that fills the whole screen, as a wallpaper does: its left, top, width and
/// height.
pub fn fills((wide, high): (f32, f32), (width, height): (f32, f32)) -> [f32; 4] {
    let by = (width / wide).max(height / high);
    [
        (width - wide * by) / 2.,
        (height - high * by) / 2.,
        wide * by,
        high * by,
    ]
}

/// Glass over a picture that is moved and zoomed. Works out only the part under the glass, from a
/// small version of the picture, so it is quick enough to do for every step. It needs no more
/// pixels than one for each [`over_picture_step`] on the screen.
pub fn over_picture(picture: &SharedPixelBuffer<Rgba8Pixel>, over: Over) -> Image {
    let by = over_picture_step(over.scale);
    let sigma = menu_glass::BLUR as f32 * over.scale;
    let [x, y, w, h] = over.glass.map(f32::round);
    if w < 1. || h < 1. || w > 8192. || h > 8192. {
        return Image::default();
    }
    // The blur reaches this far to the sides.
    let edge = (sigma * 3. / by).ceil();
    let (width, height) = ((w / by).ceil() + 2. * edge, (h / by).ceil() + 2. * edge);
    let around = [over.around.red(), over.around.green(), over.around.blue()];
    let around = around.map(|v| f32::from(v) / 255.);
    let (wide, high) = (picture.width() as usize, picture.height() as usize);
    let source = picture.as_slice();
    let [left, top, right, bottom] = over.picture;
    let mut pixels = Vec::with_capacity(width as usize * height as usize);
    for row in 0..height as usize {
        let at_y = (y + (row as f32 - edge + 0.5) * by - top) / bottom;
        for column in 0..width as usize {
            let at_x = (x + (column as f32 - edge + 0.5) * by - left) / right;
            let inside = (0. ..1.).contains(&at_x) && (0. ..1.).contains(&at_y);
            pixels.push(if inside {
                let (px, py) = ((at_x * wide as f32) as usize, (at_y * high as f32) as usize);
                let p = source[py.min(high - 1) * wide + px.min(wide - 1)];
                let clear = 1. - f32::from(p.a) / 255.;
                let mut color = [p.r, p.g, p.b].map(|v| f32::from(v) / 255.);
                for (color, around) in color.iter_mut().zip(around) {
                    *color = (*color + around * clear).min(1.);
                }
                color
            } else {
                around
            });
        }
    }
    let mut small = Small {
        width: width as usize,
        height: height as usize,
        pixels,
    };
    small.blur(sigma / by);
    small.as_menu(over.dark);
    let from = (edge * by, edge * by);
    let grown = small.grown(from, (w as u32, h as u32), by, grain(over.dark));
    Image::from_rgba8(grown)
}

/// How many screen pixels one pixel stands for in such glass.
pub fn over_picture_step(scale: f32) -> f32 {
    (menu_glass::BLUR as f32 * scale / 4.).floor().max(1.)
}

/// The window as a menu sees it: blurred and evened out, kept small. One picture serves every
/// menu that opens until the next look.
pub struct Behind {
    small: Small,
    by: f32,
    grain: Grain,
}

impl Behind {
    /// Looks at a picture of the window (`Window::take_snapshot`) before a menu opens over it.
    /// Where the window itself is see-through, `solid` counts.
    pub fn new(
        window: &SharedPixelBuffer<Rgba8Pixel>,
        dark: bool,
        scale: f32,
        solid: slint::Color,
    ) -> Self {
        let sigma = menu_glass::BLUR as f32 * scale;
        // A blur this soft looks the same at a fraction of the size.
        let by = ((sigma / 4.) as usize).max(1);
        let mut small = Small::new(window, by, [solid.red(), solid.green(), solid.blue()]);
        small.blur(sigma / by as f32);
        small.as_menu(dark);
        Self {
            small,
            by: by as f32,
            grain: grain(dark),
        }
    }

    /// The part a menu covers, in logical pixels.
    pub fn part(&self, x: f32, y: f32, width: f32, height: f32, scale: f32) -> Image {
        let [x, y, w, h] = [x, y, width, height].map(|v| (v * scale).round());
        if w < 1. || h < 1. || w > 8192. || h > 8192. {
            return Image::default();
        }
        let size = (w as u32, h as u32);
        Image::from_rgba8(self.small.grown((x, y), size, self.by, self.grain))
    }
}

/// A wallpaper turned into soft color, for a screen that has something else to say, with a window's
/// glass over it.
pub struct Soft {
    small: Small,
    /// Where the picture is on the screen, and how many screen pixels one of the small ones is.
    left: f32,
    top: f32,
    by: f32,
    screen: (u32, u32),
    dark: bool,
}

impl Soft {
    /// The picture fills the screen (its size in screen pixels), as a wallpaper does.
    pub fn new(
        picture: &SharedPixelBuffer<Rgba8Pixel>,
        screen: (u32, u32),
        dark: bool,
        scale: f32,
    ) -> Self {
        let size = (picture.width() as f32, picture.height() as f32);
        let [left, top, wide, _] = fills(size, (screen.0 as f32, screen.1 as f32));
        // In pixels of the picture. A blur this soft looks the same at a fraction of the size.
        let grown = wide / size.0;
        let sigma = login::WALLPAPER_BLUR as f32 * scale / grown;
        let by = ((sigma / 4.) as usize).max(1);
        let mut small = Small::new(picture, by, [0; 3]);
        small.blur(sigma / by as f32);
        if dark {
            small.saturate(login::WALLPAPER_DARK_SATURATION as f32);
            small.even_out(1., login::WALLPAPER_DARK_BRIGHTNESS as f32);
        } else {
            small.saturate(login::WALLPAPER_LIGHT_SATURATION as f32);
        }
        small.hold_back(dark);
        Self {
            small,
            left,
            top,
            by: by as f32 * grown,
            screen,
            dark,
        }
    }

    fn part(&self, small: &Small, x: f32, y: f32, size: (u32, u32), grain: Grain) -> Image {
        let from = (x - self.left, y - self.top);
        Image::from_rgba8(small.grown(from, size, self.by, grain))
    }

    /// The whole screen. The grain is only there so that soft colors don't show steps.
    pub fn whole(&self) -> Image {
        let faint = Grain {
            amount: window_glass::DARK_NOISE as f32,
            ..grain(self.dark)
        };
        self.part(&self.small, 0., 0., self.screen, faint)
    }

    /// A window's glass over it, without the tint: its left, top, width and height in screen pixels.
    pub fn glass(&self, place: [f32; 4]) -> Image {
        let [x, y, w, h] = place.map(f32::round);
        if w < 1. || h < 1. || w > 8192. || h > 8192. {
            return Image::default();
        }
        let mut small = Small {
            width: self.small.width,
            height: self.small.height,
            pixels: self.small.pixels.clone(),
        };
        // Its own blur can't be seen on something this soft.
        small.saturate(if self.dark {
            window_glass::DARK_SATURATION
        } else {
            window_glass::LIGHT_SATURATION
        } as f32);
        small.hold_back(self.dark);
        self.part(&small, x, y, (w as u32, h as u32), grain(self.dark))
    }
}

/// A window's glass over a picture, without the tint: for the gallery, which draws its own
/// desktop. On the real one this is the compositor's work.
pub fn behind_window(
    picture: &SharedPixelBuffer<Rgba8Pixel>,
    dark: bool,
    scale: f32,
) -> SharedPixelBuffer<Rgba8Pixel> {
    let (blur, saturation) = if dark {
        (window_glass::DARK_BLUR, window_glass::DARK_SATURATION)
    } else {
        (window_glass::LIGHT_BLUR, window_glass::LIGHT_SATURATION)
    };
    let sigma = blur as f32 * scale;
    let by = ((sigma / 4.) as usize).max(1);
    let mut small = Small::new(picture, by, [0; 3]);
    small.blur(sigma / by as f32);
    small.saturate(saturation as f32);
    let size = (picture.width(), picture.height());
    small.grown((0., 0.), size, by as f32, grain(dark))
}

/// Grain as the look was chosen with: a little white where it is lighter, a little black where it
/// is darker, balanced for glass as bright as a window usually is.
#[derive(Clone, Copy)]
struct Grain {
    amount: f32,
    bright: f32,
}

impl Grain {
    /// `speck` runs from -0.5 to 0.5.
    fn on(self, v: f32, speck: f32) -> f32 {
        let by = speck * self.amount;
        if by > 0. {
            v + (1. - v) * by / (1. - self.bright)
        } else {
            v + v * by / self.bright
        }
    }
}

fn grain(dark: bool) -> Grain {
    if dark {
        Grain {
            amount: window_glass::DARK_NOISE as f32,
            bright: 0.16,
        }
    } else {
        Grain {
            amount: window_glass::LIGHT_NOISE as f32,
            bright: 0.86,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use porcelain_theme::{Color, DARK, LIGHT};

    fn contrast(a: [f32; 3], b: [f32; 3]) -> f32 {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    fn over(top: Color, below: [f32; 3]) -> [f32; 3] {
        let t = [top.r, top.g, top.b];
        std::array::from_fn(|i| t[i] * top.a + below[i] * (1. - top.a))
    }

    #[test]
    fn words_on_a_menu_can_be_read_over_anything() {
        let steps = [0u8, 85, 170, 255];
        for (dark, palette) in [(false, LIGHT), (true, DARK)] {
            for i in 0..64 {
                let [r, g, b] = [i / 16, i / 4 % 4, i % 4].map(|i| steps[i]);
                let mut window = SharedPixelBuffer::<Rgba8Pixel>::new(32, 32);
                window.make_mut_slice().fill(Rgba8Pixel::new(r, g, b, 255));
                let behind = Behind::new(&window, dark, 1., slint::Color::default());
                let picture = behind.part(0., 0., 32., 32., 1.).to_rgba8().unwrap();
                // Grain aside: what the eye sees is the average.
                let all = picture.as_slice();
                let mean = |f: fn(&Rgba8Pixel) -> u8| {
                    all.iter().map(|p| f32::from(f(p))).sum::<f32>() / all.len() as f32 / 255.
                };
                let glass = over(
                    palette.menu_tint,
                    [mean(|p| p.r), mean(|p| p.g), mean(|p| p.b)],
                );
                for (words, color) in [
                    ("text", palette.text),
                    ("quiet", palette.menu_secondary_text),
                ] {
                    let seen = contrast(over(color, glass), glass);
                    assert!(seen >= 4.4, "{words} over {r} {g} {b}, dark {dark}: {seen}");
                }
            }
        }
    }

    fn mean(picture: &Image) -> [f32; 3] {
        let picture = picture.to_rgba8().unwrap();
        let all = picture.as_slice();
        let mean = |f: fn(&Rgba8Pixel) -> u8| {
            all.iter().map(|p| f32::from(f(p))).sum::<f32>() / all.len() as f32 / 255.
        };
        [mean(|p| p.r), mean(|p| p.g), mean(|p| p.b)]
    }

    #[test]
    fn words_on_a_soft_wallpaper_can_be_read_whatever_it_is() {
        let steps = [0u8, 85, 170, 255];
        for (dark, palette) in [(false, LIGHT), (true, DARK)] {
            for i in 0..64 {
                let [r, g, b] = [i / 16, i / 4 % 4, i % 4].map(|i| steps[i]);
                let mut wallpaper = SharedPixelBuffer::<Rgba8Pixel>::new(48, 27);
                let color = Rgba8Pixel::new(r, g, b, 255);
                wallpaper.make_mut_slice().fill(color);
                let soft = Soft::new(&wallpaper, (96, 54), dark, 1.);
                let card = mean(&soft.glass([10., 10., 60., 30.]));
                let card = over(palette.window_tint, card);
                let field = over(palette.field, card);
                for (what, words, ground) in [
                    ("the time", palette.text, mean(&soft.whole())),
                    ("the name", palette.text, card),
                    ("the hint", palette.secondary_text, field),
                    ("wrong password", palette.red_words, field),
                ] {
                    let seen = contrast(over(words, ground), ground);
                    assert!(seen >= 4.4, "{what} over {r} {g} {b}, dark {dark}: {seen}");
                }
            }
        }
    }

    #[test]
    fn a_soft_wallpaper_lies_where_the_sharp_one_does() {
        // Twice as wide as the screen: the sides are cut off. Dark left, bright right.
        let mut wallpaper = SharedPixelBuffer::<Rgba8Pixel>::new(400, 100);
        for (i, pixel) in wallpaper.make_mut_slice().iter_mut().enumerate() {
            let v = if i % 400 < 200 { 0 } else { 80 };
            *pixel = Rgba8Pixel::new(v, v, v, 255);
        }
        let soft = Soft::new(&wallpaper, (1600, 800), true, 1.);
        let whole = soft.whole().to_rgba8().unwrap();
        assert_eq!((whole.width(), whole.height()), (1600, 800));
        let at = |x: usize| f32::from(whole.as_slice()[400 * 1600 + x].g);
        assert!(at(20) < 4. && at(1580) > 40., "{} {}", at(20), at(1580));
        let middle = (at(20) + at(1580)) / 2.;
        assert!((at(800) - middle).abs() < 6., "{} {middle}", at(800));
    }

    #[test]
    fn over_a_picture_it_looks_like_over_the_window() {
        let mut picture = SharedPixelBuffer::<Rgba8Pixel>::new(100, 80);
        for (i, pixel) in picture.make_mut_slice().iter_mut().enumerate() {
            *pixel = Rgba8Pixel::new((i % 100) as u8 * 2, (i / 100) as u8 * 3, 90, 255);
        }
        // The same picture, four times as large and in the middle of a window.
        let mut window = SharedPixelBuffer::<Rgba8Pixel>::new(500, 320);
        for (i, pixel) in window.make_mut_slice().iter_mut().enumerate() {
            let (x, y) = (i % 500, i / 500);
            *pixel = Rgba8Pixel::new(20, 40, 60, 255);
            if (50..450).contains(&x) {
                *pixel = picture.as_slice()[y / 4 * 100 + (x - 50) / 4];
            }
        }
        let around = slint::Color::from_rgb_u8(20, 40, 60);
        for (dark, x, y) in [(false, 100., 250.), (true, 20., 130.)] {
            let new = over_picture(
                &picture,
                Over {
                    picture: [50., 0., 400., 320.],
                    glass: [x, y, 300., 42.],
                    around,
                    dark,
                    scale: 1.,
                },
            );
            let old = Behind::new(&window, dark, 1., around).part(x, y, 300., 42., 1.);
            let (new, old) = (new.to_rgba8().unwrap(), old.to_rgba8().unwrap());
            assert_eq!((new.width(), new.height()), (300, 42));
            let off = new.as_slice().iter().zip(old.as_slice());
            let off = off.map(|(a, b)| {
                a.r.abs_diff(b.r)
                    .max(a.g.abs_diff(b.g))
                    .max(a.b.abs_diff(b.b))
            });
            // The grain alone is a few.
            assert!(off.max().unwrap() <= 14, "dark {dark}");
        }
    }

    #[test]
    fn a_blur_keeps_flat_colors() {
        let mut window = SharedPixelBuffer::<Rgba8Pixel>::new(64, 40);
        window
            .make_mut_slice()
            .fill(Rgba8Pixel::new(90, 120, 150, 255));
        let mut small = Small::new(&window, 4, [0; 3]);
        small.blur(3.);
        for p in &small.pixels {
            assert!((p[0] - 90. / 255.).abs() < 0.002 && (p[2] - 150. / 255.).abs() < 0.002);
        }
    }
}
