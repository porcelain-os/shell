//! A picture in several sizes, each half of the one before: whatever size it is shown in, there is
//! one that is barely larger. Shrinking a big photo while drawing it would make it flicker.

use slint::{Image, Rgba8Pixel};

use super::loader::Pixels;

/// Graphics chips take no picture that is longer on a side.
const LONGEST: u32 = 16_384;
/// Smaller ones aren't made.
const SMALLEST: u32 = 256;

#[derive(Clone)]
pub struct Levels {
    /// How large the picture really is.
    pub size: (u32, u32),
    /// The largest first.
    all: Vec<Pixels>,
    /// The largest one is as large as the picture, or as large as it can be.
    pub whole: bool,
}

impl Levels {
    pub fn new(pixels: Pixels) -> Self {
        let size = (pixels.width(), pixels.height());
        let mut all = vec![pixels];
        loop {
            let last = &all[all.len() - 1];
            if last.width().max(last.height()) <= SMALLEST {
                break;
            }
            let next = halved(last);
            all.push(next);
        }
        all.retain(|level| level.width().max(level.height()) <= LONGEST);
        Self {
            size,
            all,
            whole: true,
        }
    }

    /// The smallest one that is still sharp when the picture is shown so much larger.
    pub fn get(&self, scale: f32) -> &Pixels {
        let wanted = self.size.0.max(self.size.1) as f32 * scale;
        let sharp = |level: &&Pixels| level.width().max(level.height()) as f32 >= wanted - 1.;
        let found = self.all.iter().rev().find(sharp);
        found.unwrap_or(&self.all[0])
    }

    /// Whether a larger one than there is would be sharper.
    pub fn lacks(&self, scale: f32) -> bool {
        let largest = self.all[0].width().max(self.all[0].height()) as f32;
        !self.whole && self.size.0.max(self.size.1) as f32 * scale > largest + 1.
    }

    /// Lets go of those that are larger than needed at this scale.
    pub fn shrink(&mut self, scale: f32) {
        let needed = self.get(scale).width();
        if let Some(first) = self.all.iter().position(|level| level.width() <= needed)
            && first > 0
        {
            self.all.drain(..first);
            self.whole = false;
        }
    }

    pub fn bytes(&self) -> usize {
        self.all.iter().map(|level| level.as_bytes().len()).sum()
    }

    /// Turned a quarter to the right, so many times.
    pub fn turned(&self, times: u32) -> Self {
        let odd = times % 2 == 1;
        Self {
            size: if odd {
                (self.size.1, self.size.0)
            } else {
                self.size
            },
            all: self.all.iter().map(|level| turned(level, times)).collect(),
            whole: self.whole,
        }
    }
}

pub fn image(pixels: &Pixels) -> Image {
    Image::from_rgba8_premultiplied(pixels.clone())
}

/// Half as wide and high; every pixel is the middle of four.
fn halved(from: &Pixels) -> Pixels {
    let (wide, high) = (from.width() as usize, from.height() as usize);
    let (to_wide, to_high) = (wide.div_ceil(2), high.div_ceil(2));
    let mut to = Pixels::new(to_wide as u32, to_high as u32);
    let source = from.as_slice();
    let threads = std::thread::available_parallelism().map_or(1, |all| all.get().min(4));
    let share = to_high.div_ceil(threads).max(64);
    std::thread::scope(|scope| {
        for (part, rows) in to.make_mut_slice().chunks_mut(share * to_wide).enumerate() {
            scope.spawn(move || {
                for (y, row) in rows.chunks_exact_mut(to_wide).enumerate() {
                    let y = (part * share + y) * 2;
                    let above = &source[y * wide..(y + 1) * wide];
                    let y = (y + 1).min(high - 1);
                    let below = &source[y * wide..(y + 1) * wide];
                    for (x, to) in row.iter_mut().enumerate() {
                        let (x, right) = (x * 2, (x * 2 + 1).min(wide - 1));
                        let four = [above[x], above[right], below[x], below[right]];
                        let middle = |part: fn(&Rgba8Pixel) -> u8| {
                            let sum: u32 = four.iter().map(|one| u32::from(part(one))).sum();
                            ((sum + 2) / 4) as u8
                        };
                        *to = Rgba8Pixel::new(
                            middle(|p| p.r),
                            middle(|p| p.g),
                            middle(|p| p.b),
                            middle(|p| p.a),
                        );
                    }
                }
            });
        }
    });
    to
}

fn turned(from: &Pixels, times: u32) -> Pixels {
    let (wide, high) = (from.width() as usize, from.height() as usize);
    let source = from.as_slice();
    let odd = times % 2 == 1;
    let (to_wide, to_high) = if odd { (high, wide) } else { (wide, high) };
    let mut to = Pixels::new(to_wide as u32, to_high as u32);
    for (y, row) in to.make_mut_slice().chunks_exact_mut(to_wide).enumerate() {
        for (x, to) in row.iter_mut().enumerate() {
            let (from_x, from_y) = match times % 4 {
                0 => (x, y),
                1 => (y, high - 1 - x),
                2 => (wide - 1 - x, high - 1 - y),
                _ => (wide - 1 - y, x),
            };
            *to = source[from_y * wide + from_x];
        }
    }
    to
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbered(wide: u32, high: u32) -> Pixels {
        let mut pixels = Pixels::new(wide, high);
        for (i, pixel) in pixels.make_mut_slice().iter_mut().enumerate() {
            *pixel = Rgba8Pixel::new(i as u8, 0, 0, 255);
        }
        pixels
    }

    fn reds(pixels: &Pixels) -> Vec<u8> {
        pixels.as_slice().iter().map(|pixel| pixel.r).collect()
    }

    #[test]
    fn a_quarter_turn_to_the_right() {
        // 0 1 2      3 0
        // 3 4 5  ->  4 1
        //            5 2
        let picture = numbered(3, 2);
        assert_eq!(reds(&turned(&picture, 1)), [3, 0, 4, 1, 5, 2]);
        assert_eq!(reds(&turned(&picture, 2)), [5, 4, 3, 2, 1, 0]);
        assert_eq!(reds(&turned(&picture, 3)), [2, 5, 1, 4, 0, 3]);
        let around = turned(&turned(&picture, 3), 1);
        assert_eq!(reds(&around), reds(&picture));
        assert_eq!(Levels::new(numbered(3, 2)).turned(1).size, (2, 3));
    }

    #[test]
    fn the_size_that_is_barely_larger() {
        let levels = Levels::new(Pixels::new(4000, 3000));
        assert_eq!(levels.get(1.).width(), 4000);
        assert_eq!(levels.get(8.).width(), 4000);
        assert_eq!(levels.get(0.5).width(), 2000);
        assert_eq!(levels.get(0.3).width(), 2000);
        assert_eq!(levels.get(0.2).width(), 1000);
        assert_eq!(levels.get(0.001).width(), 250);
        assert!(!levels.lacks(8.));
    }

    #[test]
    fn what_is_not_needed_goes() {
        let mut levels = Levels::new(Pixels::new(4000, 3000));
        let before = levels.bytes();
        levels.shrink(0.2);
        assert!(levels.bytes() * 12 < before);
        assert!(levels.lacks(1.) && levels.lacks(0.3) && !levels.lacks(0.25));
        assert_eq!((levels.size, levels.get(1.).width()), ((4000, 3000), 1000));
        let mut small = Levels::new(Pixels::new(40, 30));
        small.shrink(1.);
        assert!(small.whole);
    }

    #[test]
    fn a_very_wide_one_stays_within_what_chips_can_do() {
        let levels = Levels::new(Pixels::new(40_000, 10));
        assert_eq!(levels.get(1.).width(), 10_000);
        assert!(!levels.lacks(1.), "there is no larger one to wait for");
        assert_eq!(levels.size, (40_000, 10));
    }

    #[test]
    fn halves_of_odd_sizes() {
        let half = halved(&numbered(3, 3));
        assert_eq!((half.width(), half.height()), (2, 2));
        assert_eq!(reds(&half), [2, 4, 7, 8]);
    }
}
