//! What a video is, where its pictures are in the memory that both programs see, and what their
//! numbers mean as colors.

use std::io;
use std::os::fd::{AsFd, OwnedFd};

use rustix::fs::{MemfdFlags, SealFlags, fcntl_add_seals, ftruncate, memfd_create};
use rustix::mm::{MapFlags, ProtFlags, mmap, munmap};

/// As much memory as pictures ever take. Only what is written to is really used.
const AREA: usize = 768 << 20;
/// Usually no more than this is used, for so many pictures at least and at most.
const USUAL: usize = 128 << 20;
const FEWEST: usize = 4;
const LARGEST: usize = 8;

/// A side, and all of it, in pixels: 8K fits.
const LONGEST: u32 = 8192;
const MOST: u32 = 40_000_000;

/// What is known about a video once it is open.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Facts {
    /// Of a picture in memory, before it is turned.
    pub width: u32,
    pub height: u32,
    /// Ten bits for each number instead of eight, in two bytes.
    pub deep: bool,
    /// So many quarters to the right it is turned to be shown.
    pub turn: u8,
    /// How wide a pixel is for its height.
    pub stretch: f64,
    /// In seconds. 0 if it isn't known.
    pub long: f64,
    /// Pictures in a second, about.
    pub rate: f64,
    pub has_sound: bool,
}

impl Facts {
    pub fn is_fair(&self) -> bool {
        let sides = [self.width, self.height];
        sides.iter().all(|side| (1..=LONGEST).contains(side))
            && self.width * self.height <= MOST
            && self.turn < 4
            && (0.1..=10.).contains(&self.stretch)
            && (0. ..1e9).contains(&self.long)
            && (0.1..=1000.).contains(&self.rate)
    }

    /// The width and height of the colors, which are kept at half the size.
    pub fn half(&self) -> (u32, u32) {
        (self.width.div_ceil(2), self.height.div_ceil(2))
    }

    fn each(&self) -> usize {
        if self.deep { 2 } else { 1 }
    }

    /// The bytes of the brightness, then of each of the two colors. They follow each other without
    /// a gap, and so do their lines.
    pub fn planes(&self) -> [usize; 3] {
        let (wide, high) = self.half();
        let half = wide as usize * high as usize * self.each();
        let whole = self.width as usize * self.height as usize * self.each();
        [whole, half, half]
    }

    pub fn bytes(&self) -> usize {
        self.planes().iter().sum()
    }

    /// How many pictures there is room for.
    pub fn slots(&self) -> usize {
        // For the graphics chip's sake each starts at a round place.
        (USUAL / self.room()).clamp(FEWEST, LARGEST)
    }

    fn room(&self) -> usize {
        self.bytes().next_multiple_of(4096)
    }

    /// As it is shown: turned, and with square pixels.
    pub fn shown(&self) -> (f64, f64) {
        let (wide, high) = (f64::from(self.width) * self.stretch, f64::from(self.height));
        if self.turn % 2 == 1 {
            (high, wide)
        } else {
            (wide, high)
        }
    }
}

/// Memory that both programs see. The Viewer makes it, and nobody can make it smaller.
pub struct Area {
    at: *mut u8,
    pub fd: OwnedFd,
}

// SAFETY: a piece of memory. Who writes where is agreed on over the line.
unsafe impl Send for Area {}
// SAFETY: as above.
unsafe impl Sync for Area {}

impl Area {
    pub fn new() -> io::Result<Self> {
        let flags = MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING;
        let fd = memfd_create("porcelain-video", flags)?;
        ftruncate(&fd, AREA as u64)?;
        fcntl_add_seals(&fd, SealFlags::SHRINK | SealFlags::GROW | SealFlags::SEAL)?;
        Self::map(fd)
    }

    pub fn map(fd: OwnedFd) -> io::Result<Self> {
        // SAFETY: a new piece of memory.
        let at = unsafe {
            mmap(
                std::ptr::null_mut(),
                AREA,
                ProtFlags::READ | ProtFlags::WRITE,
                MapFlags::SHARED,
                fd.as_fd(),
                0,
            )?
        };
        Ok(Self { at: at.cast(), fd })
    }

    /// Where this picture begins. The other program may write to it at any time, so it is never
    /// more than bytes that mean nothing by themselves.
    pub fn slot(&self, facts: &Facts, slot: usize) -> *mut u8 {
        assert!(facts.is_fair() && slot < facts.slots());
        // SAFETY: all of them fit: 4 x 40 million pixels x 3 bytes are less than the area.
        unsafe { self.at.add(slot * facts.room()) }
    }
}

impl Drop for Area {
    fn drop(&mut self) {
        // SAFETY: nobody uses it anymore.
        let _ = unsafe { munmap(self.at.cast(), AREA) };
    }
}

/// How brightness and colors are mixed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Matrix {
    /// Old television.
    Bt601,
    /// Nearly everything since.
    #[default]
    Bt709,
    /// Ultra HD.
    Bt2020,
}

/// How numbers become light.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Light {
    #[default]
    Usual,
    /// Brighter than a screen usually is: HDR10 and most films.
    Pq,
    /// The same as television and iPhones do it.
    Hlg,
}

/// What a picture's numbers mean.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Look {
    pub matrix: Matrix,
    pub light: Light,
    /// All numbers are used, not only those that television does.
    pub full: bool,
    /// More colors than a usual screen has (BT.2020).
    pub wide: bool,
}

/// White on paper, and the brightest that is told apart, both in candela for a square meter.
const PAPER: f32 = 203.; // not a design value
const BRIGHTEST: f32 = 1000.; // not a design value
/// From here on, what is brighter is squeezed together so that it still fits on the screen.
const KNEE: f32 = 0.6; // not a design value

impl Look {
    /// From brightness and the two colors, each from 0 to 1, to red, green and blue: three rows of
    /// three factors and what is added.
    pub fn mix(&self, deep: bool) -> [[f32; 4]; 3] {
        let (red, blue) = match self.matrix {
            Matrix::Bt601 => (0.299, 0.114),
            Matrix::Bt709 => (0.2126, 0.0722),
            Matrix::Bt2020 => (0.2627, 0.0593),
        };
        let green = 1. - red - blue;
        // In the numbers of the file: the darkest, how far to the brightest, and the same for colors.
        let (most, step) = if deep { (1023., 4.) } else { (255., 1.) };
        let (low, far, wide) = match self.full {
            true => (0., most, most),
            false => (16. * step, 219. * step, 224. * step),
        };
        let y = most / far;
        let c = most / wide;
        let (dark, middle) = (low / most, 128. * step / most);
        let of = |u: f32, v: f32| {
            let (u, v) = (u * c, v * c);
            [y, u, v, -(y * dark + (u + v) * middle)]
        };
        [
            of(0., 2. * (1. - red)),
            of(
                -2. * blue * (1. - blue) / green,
                -2. * red * (1. - red) / green,
            ),
            of(2. * (1. - blue), 0.),
        ]
    }

    /// Brings light that is brighter, and colors that are stronger, onto a usual screen. The same as
    /// the graphics chip does it, see the Viewer's `canvas`.
    pub fn onto_screen(&self, color: [f32; 3]) -> [f32; 3] {
        if self.light == Light::Usual && !self.wide {
            return color.map(|v| v.clamp(0., 1.));
        }
        let color = color.map(|v| v.clamp(0., 1.));
        let mut light = match self.light {
            Light::Usual => color.map(|v| v.powf(2.2)),
            Light::Pq => color.map(|v| {
                let v = v.powf(1. / 78.843_75);
                let v = (v - 0.835_937_5).max(0.) / (18.851_563 - 18.6875 * v);
                v.powf(1. / 0.159_301_76) * 10_000. / PAPER
            }),
            Light::Hlg => {
                let scene = color.map(|v| {
                    if v <= 0.5 {
                        v * v / 3.
                    } else {
                        (((v - 0.559_910_7) / 0.178_832_77).exp() + 0.284_668_92) / 12.
                    }
                });
                let bright = 0.2627 * scene[0] + 0.678 * scene[1] + 0.0593 * scene[2];
                let by = BRIGHTEST * bright.max(1e-6).powf(0.2) / PAPER;
                scene.map(|v| v * by)
            }
        };
        if self.wide {
            let [r, g, b] = light;
            light = [
                1.6605 * r - 0.5876 * g - 0.0728 * b,
                -0.1246 * r + 1.1329 * g - 0.0083 * b,
                -0.0182 * r - 0.1006 * g + 1.1187 * b,
            ]
            .map(|v| v.max(0.));
        }
        if self.light != Light::Usual {
            let most = light[0].max(light[1]).max(light[2]);
            if most > KNEE {
                let end = BRIGHTEST / PAPER;
                let far = ((most - KNEE) / (end - KNEE)).min(1.);
                let soft = (1. - KNEE) / (end - 1.);
                let now = KNEE + (1. - KNEE) * far * (1. + soft) / (far + soft);
                light = light.map(|v| v * now / most);
            }
        }
        light.map(|v| v.clamp(0., 1.).powf(1. / 2.2))
    }

    /// The numbers the graphics chip needs for the same.
    pub fn numbers() -> (f32, f32, f32) {
        (PAPER, BRIGHTEST, KNEE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(look: Look, deep: bool, [y, u, v]: [f32; 3]) -> [u8; 3] {
        let most = if deep { 1023. } else { 255. };
        let mix = look.mix(deep);
        let color =
            mix.map(|row| row[0] * y / most + row[1] * u / most + row[2] * v / most + row[3]);
        look.onto_screen(color).map(|v| (v * 255.).round() as u8)
    }

    #[test]
    fn black_white_and_red_are_what_they_are() {
        let usual = Look::default();
        assert_eq!(seen(usual, false, [16., 128., 128.]), [0; 3]);
        assert_eq!(seen(usual, false, [235., 128., 128.]), [255; 3]);
        assert_eq!(seen(usual, true, [940., 512., 512.]), [255; 3]);
        // Red in the numbers of television.
        assert_eq!(seen(usual, false, [63., 102., 240.]), [255, 1, 0]);
        let full = Look {
            full: true,
            ..usual
        };
        assert_eq!(seen(full, false, [128., 128., 128.]), [128; 3]);
    }

    #[test]
    fn what_is_brighter_than_the_screen_is_neither_grey_nor_lost() {
        for light in [Light::Pq, Light::Hlg] {
            let look = Look {
                matrix: Matrix::Bt2020,
                light,
                full: false,
                wide: true,
            };
            assert_eq!(seen(look, true, [64., 512., 512.]), [0; 3]);
            // Paper: 58 % in one way, 75 % in the other. A little under white, so that there is
            // something left for the sun.
            let paper = if light == Light::Pq { 0.58 } else { 0.75 };
            let paper = seen(look, true, [64. + 876. * paper, 512., 512.]);
            assert!(
                paper.iter().all(|v| (220..245).contains(v)),
                "{light:?} {paper:?}"
            );
            let sun = seen(look, true, [940., 512., 512.]);
            assert!(sun.iter().all(|v| *v >= 254), "{light:?} {sun:?}");
            // Brighter is always brighter.
            let greys = (64..=940)
                .step_by(4)
                .map(|y| seen(look, true, [y as f32, 512., 512.])[0]);
            assert!(greys.collect::<Vec<_>>().is_sorted());
        }
    }

    #[test]
    fn every_fair_picture_fits() {
        let mut facts = Facts {
            width: 8192,
            height: 4882,
            deep: true,
            turn: 0,
            stretch: 1.,
            long: 1.,
            rate: 30.,
            has_sound: false,
        };
        assert!(facts.is_fair());
        assert!(facts.slots() * facts.room() <= AREA);
        facts.height = 4883;
        assert!(!facts.is_fair());
        (facts.width, facts.height) = (1919, 1079);
        assert_eq!(facts.half(), (960, 540));
        assert_eq!(facts.slots(), LARGEST);
    }
}
