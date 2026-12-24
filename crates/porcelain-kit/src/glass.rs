//! Glass for windows that have nothing to blur behind them.
//!
//! On the desktop the compositor blurs what is behind a window. Inside one window it can't, so a
//! menu or dialog that opens over the window's own content takes a picture of it once, when it
//! opens: blurred, more colorful, and with its brightness evened out so words stay readable.

use porcelain_theme::{menu_glass, window_glass};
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
        small.saturate(saturation as f32);
        small.even_out(contrast as f32, brightness as f32);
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

    fn luminance(c: [f32; 3]) -> f32 {
        let f = |v: f32| {
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * f(c[0]) + 0.7152 * f(c[1]) + 0.0722 * f(c[2])
    }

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
