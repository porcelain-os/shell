//! What is done with a page's pixels after it is drawn.

use porcelain_theme::{Color, LIGHT};
use slint::Rgba8Pixel;

use crate::viewer::Pixels;

/// How much of the yellow is on what was found, and on the one that is shown.
const FOUND: f32 = 0.55; // not a design value
const SHOWN: f32 = 1.; // not a design value

/// As if it was marked with a pen on paper: white takes the color, black stays black.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pen {
    Found,
    Shown,
    Chosen,
}

impl Pen {
    /// A page is white in dark mode, too, so its marks are always those of light mode.
    fn color(self) -> [u32; 3] {
        let color = match self {
            Self::Found => LIGHT.status_yellow.fade(FOUND),
            Self::Shown => LIGHT.status_yellow.fade(SHOWN),
            Self::Chosen => LIGHT.selection,
        };
        let on_white = Color::hex(0xffffff).mix(color.with_alpha(1.), color.a); // not a design value
        [on_white.r, on_white.g, on_white.b].map(|v| (v * 255.).round() as u32)
    }
}

/// A piece of the picture, marked. Left, top, width and height are in its pixels.
pub fn marked(from: &Pixels, [x, y, width, height]: [u32; 4], pen: Pen) -> Option<Pixels> {
    let (wide, high) = (from.width(), from.height());
    let (width, height) = (
        width.min(wide.checked_sub(x)?),
        height.min(high.checked_sub(y)?),
    );
    if width == 0 || height == 0 {
        return None;
    }
    let color = pen.color();
    let mut to = Pixels::new(width, height);
    let rows = to.make_mut_slice().chunks_exact_mut(width as usize);
    let source = from.as_slice();
    for (row, y) in rows.zip(y as usize..) {
        let start = y * wide as usize + x as usize;
        let line = &source[start..start + width as usize];
        for (to, from) in row.iter_mut().zip(line) {
            let times = |v: u8, by: u32| ((u32::from(v) * by + 127) / 255) as u8;
            *to = Rgba8Pixel {
                r: times(from.r, color[0]),
                g: times(from.g, color[1]),
                b: times(from.b, color[2]),
                a: from.a,
            };
        }
    }
    Some(to)
}

/// Rounds those corners of a page that are in this part of it.
pub fn round(pixels: &mut Pixels, (left, top): (u32, u32), (wide, high): (u32, u32), radius: f32) {
    let (width, height) = (pixels.width(), pixels.height());
    let reach = radius.ceil() as u32;
    if reach == 0 || wide < 2 * reach || high < 2 * reach {
        return;
    }
    let rows = (0..reach).chain(high - reach..high);
    let all = pixels.make_mut_slice();
    for y in rows {
        for x in (0..reach).chain(wide - reach..wide) {
            let (Some(in_x), Some(in_y)) = (x.checked_sub(left), y.checked_sub(top)) else {
                continue;
            };
            if in_x >= width || in_y >= height {
                continue;
            }
            // From the middle of the corner's circle to the middle of the pixel.
            let from = |at: u32, size: u32| {
                let at = at as f32 + 0.5;
                (radius - at).max(at - (size as f32 - radius)).max(0.)
            };
            let far = from(x, wide).hypot(from(y, high));
            let covers = (radius - far + 0.5).clamp(0., 1.);
            let pixel = &mut all[(in_y * width + in_x) as usize];
            let times = |v: u8| (f32::from(v) * covers).round() as u8;
            *pixel = Rgba8Pixel {
                r: times(pixel.r),
                g: times(pixel.g),
                b: times(pixel.b),
                a: times(pixel.a),
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paper(wide: u32, high: u32) -> Pixels {
        let mut paper = Pixels::new(wide, high);
        paper.make_mut_bytes().fill(255);
        paper
    }

    #[test]
    fn a_pen_colors_the_paper_and_not_the_letters() {
        let mut page = paper(40, 40);
        page.make_mut_slice()[5 * 40 + 5] = Rgba8Pixel::new(0, 0, 0, 255);
        let marked = marked(&page, [4, 4, 100, 10], Pen::Shown).unwrap();
        assert_eq!((marked.width(), marked.height()), (36, 10));
        let pixels = marked.as_slice();
        assert_eq!(pixels[37], Rgba8Pixel::new(0, 0, 0, 255));
        assert!(pixels[0].b < 160 && pixels[0].r > 200);
        assert!(super::marked(&page, [40, 0, 5, 5], Pen::Found).is_none());
        assert!(super::marked(&page, [50, 0, 5, 5], Pen::Found).is_none());
    }

    #[test]
    fn only_the_corners_of_the_page_are_round() {
        let mut page = paper(50, 60);
        round(&mut page, (0, 0), (50, 60), 6.);
        let alpha = |page: &Pixels, x: usize, y: usize| page.as_slice()[y * 50 + x].a;
        for (x, y) in [(0, 0), (49, 0), (0, 59), (49, 59)] {
            assert_eq!(alpha(&page, x, y), 0);
        }
        assert_eq!((alpha(&page, 25, 0), alpha(&page, 0, 30)), (255, 255));
        // A part from the middle of a larger page.
        let mut part = paper(50, 60);
        round(&mut part, (100, 100), (900, 900), 6.);
        assert!(part.as_bytes().iter().all(|v| *v == 255));
        round(&mut part, (850, 100), (900, 900), 6.);
        assert!(part.as_bytes().iter().all(|v| *v == 255));
        round(&mut part, (850, 840), (900, 900), 6.);
        assert_eq!((alpha(&part, 49, 59), alpha(&part, 0, 59)), (0, 255));
    }
}
