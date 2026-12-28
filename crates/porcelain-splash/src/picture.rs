//! What it looks like: the kit's round loader, in the middle of the dark background.

use porcelain_theme::{Color, DARK, loading};

/// The kit's round loader.
const ROUND: i32 = 0;

fn mix(from: f32, to: f32, by: f32) -> u32 {
    ((from + (to - from) * by) * 255.).round() as u32
}

/// `over` with `alpha` on `under`, as the screen wants it.
fn pixel(under: Color, over: Color, alpha: f32) -> u32 {
    let alpha = alpha * over.a;
    mix(under.r, over.r, alpha) << 16
        | mix(under.g, over.g, alpha) << 8
        | mix(under.b, over.b, alpha)
}

/// One screen. All of it is drawn once, and then only the square with the dots.
pub struct Picture {
    pub width: usize,
    pub height: usize,
    side: usize,
}

impl Picture {
    pub fn new(width: usize, height: usize) -> Self {
        // As large as a whole window's loader on a 1080 screen, and the same share of others.
        let side = loading::WINDOW_SIZE * height as f64 / 1080.; // not a design value: the usual height
        let side = (side.round() as usize).clamp(24, width.min(height).max(24));
        Self {
            width,
            height,
            side,
        }
    }

    /// The square with the dots: left, top, right, bottom.
    pub fn dots(&self) -> [usize; 4] {
        let side = self.side.min(self.width).min(self.height);
        let (x, y) = ((self.width - side) / 2, (self.height - side) / 2);
        [x, y, x + side, y + side]
    }

    fn background(&self, y: usize) -> Color {
        let down = y as f32 / (self.height.max(2) - 1) as f32;
        DARK.desktop_top.mix(DARK.desktop_bottom, down)
    }

    /// All of the background, into a buffer whose lines are `pitch` bytes long.
    pub fn clear(&self, pixels: &mut [u8], pitch: usize) {
        for (y, line) in pixels.chunks_exact_mut(pitch).take(self.height).enumerate() {
            let color = pixel(self.background(y), DARK.text, 0.).to_le_bytes();
            for out in line.as_chunks_mut::<4>().0.iter_mut().take(self.width) {
                out.copy_from_slice(&color);
            }
        }
    }

    /// The dots at `time` (milliseconds), `strength` from 0 to 1.
    pub fn draw(&self, time: f64, strength: f32, pixels: &mut [u8], pitch: usize) {
        let (drops, reach) = porcelain_drops::loader(ROUND, time as f32, 0.);
        let scale = self.side as f32 / porcelain_drops::GRID;
        let [left, top, right, bottom] = self.dots();
        for y in top..bottom {
            let under = self.background(y);
            let line = &mut pixels[y * pitch..][left * 4..right * 4];
            for (x, out) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let at = |v: usize| (v as f32 + 0.5) / scale;
                let distance = porcelain_drops::field(&drops, reach, at(x), at(y - top)) * scale;
                let alpha = (0.5 - distance).clamp(0., 1.) * strength;
                out.copy_from_slice(&pixel(under, DARK.text, alpha).to_le_bytes());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawn(picture: &Picture, time: f64, strength: f32) -> Vec<u8> {
        // Lines are often longer than the screen is wide.
        let pitch = picture.width * 4 + 64;
        let mut all = vec![0; pitch * picture.height];
        picture.clear(&mut all, pitch);
        picture.draw(time, strength, &mut all, pitch);
        let lines = all.chunks_exact(pitch);
        lines
            .flat_map(|line| &line[..picture.width * 4])
            .copied()
            .collect()
    }

    fn bright(picture: &Picture, all: &[u8]) -> Vec<(usize, usize)> {
        let is = |p: &[u8; 4]| p[0] > 200 && p[1] > 200 && p[2] > 200;
        let all = all
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .filter(|(_, p)| is(p));
        all.map(|(i, _)| (i % picture.width, i / picture.width))
            .collect()
    }

    #[test]
    fn the_dots_are_in_the_middle_and_move() {
        let picture = Picture::new(1920, 1080);
        let [left, top, right, bottom] = picture.dots();
        assert_eq!((left + right, top + bottom), (1920, 1080));
        let dots = bright(&picture, &drawn(&picture, 0., 1.));
        assert!(dots.len() > 200, "{}", dots.len());
        let inside =
            |(x, y): &(usize, usize)| (left..right).contains(x) && (top..bottom).contains(y);
        assert!(dots.iter().all(inside));
        assert_ne!(dots, bright(&picture, &drawn(&picture, 500., 1.)));
    }

    #[test]
    fn faded_out_only_the_background_is_left() {
        let picture = Picture::new(1280, 800);
        assert!(bright(&picture, &drawn(&picture, 300., 0.)).is_empty());
    }

    #[test]
    fn tiny_and_odd_screens_are_fine() {
        for (width, height) in [(1, 1), (30, 700), (641, 481)] {
            drawn(&Picture::new(width, height), 100., 1.);
        }
    }
}
