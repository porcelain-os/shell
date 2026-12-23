//! Compares two folders of pictures with the same names, like the kit's page and the parts drawn
//! here. Letters never come out the same in two programs, so both pictures are first averaged
//! over small squares: what counts is the color of a face, and where things are. The first
//! folder's pictures may be kept small, at a quarter of the size.

use std::path::Path;
use tiny_skia::Pixmap;

/// The side of a square, in pixels.
const SQUARE: usize = 12;
/// A square is off when it differs by more than this, out of 255.
const OFF: f32 = 12.; // not a design value
/// How much of a picture may be off. The samples in the gallery sit a few pixels elsewhere than on
/// the page; broken or missing elements are far more than this.
const ALLOWED: f32 = 0.11; // not a design value

/// Says how each pair compares. True when all of them are close enough.
pub fn run(want: &Path, got: &Path) -> bool {
    let mut names: Vec<_> = std::fs::read_dir(want)
        .expect("the first folder can be read")
        .filter_map(|file| Some(file.ok()?.file_name()))
        .filter(|name| Path::new(name).extension().is_some_and(|e| e == "png"))
        .collect();
    names.sort();
    let mut fine = !names.is_empty();
    for name in names {
        let load = |folder: &Path| Pixmap::load_png(folder.join(&name)).ok();
        let shown = name.to_string_lossy();
        let (Some(want), Some(got)) = (load(want), load(got)) else {
            println!("{shown}: missing");
            fine = false;
            continue;
        };
        let by = got.width() / want.width().max(1);
        if (want.width() * by, want.height() * by) != (got.width(), got.height())
            || by == 0
            || !SQUARE.is_multiple_of(by as usize)
        {
            println!("{shown}: not the same size");
            fine = false;
            continue;
        }
        let (mean, off) = differ(&want, &got, by as usize);
        let close = off <= ALLOWED;
        fine &= close;
        let word = if close { "fine" } else { "OFF" };
        println!(
            "{shown}: {word}, {mean:.1} of 255 apart, {:.1}% off",
            off * 100.
        );
    }
    fine
}

/// The mean difference, and the part of the squares that is off. `a` is `by` times smaller.
fn differ(a: &Pixmap, b: &Pixmap, by: usize) -> (f32, f32) {
    let (a, b) = (squares(a, SQUARE / by), squares(b, SQUARE));
    let each: Vec<f32> = a
        .iter()
        .zip(&b)
        .map(|(a, b)| (0..3).map(|i| (a[i] - b[i]).abs()).fold(0., f32::max))
        .collect();
    let count = each.len().max(1) as f32;
    let off = each.iter().filter(|d| **d > OFF).count() as f32;
    (each.iter().sum::<f32>() / count, off / count)
}

fn squares(picture: &Pixmap, side: usize) -> Vec<[f32; 3]> {
    let (w, h) = (picture.width() as usize, picture.height() as usize);
    let across = w / side;
    let mut sums = vec![[0.; 3]; across * (h / side)];
    for (i, pixel) in picture.data().as_chunks::<4>().0.iter().enumerate() {
        let (x, y) = (i % w / side, i / w / side);
        if x < across
            && let Some(sum) = sums.get_mut(y * across + x)
        {
            for (sum, v) in sum.iter_mut().zip(pixel) {
                *sum += f32::from(*v) / (side * side) as f32;
            }
        }
    }
    sums
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_moved_button_is_noticed() {
        let draw = |x: usize| {
            let mut picture = Pixmap::new(240, 240).unwrap();
            for (i, p) in picture
                .data_mut()
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .enumerate()
            {
                let inside = (x..x + 120).contains(&(i % 240)) && (90..160).contains(&(i / 240));
                p.copy_from_slice(&if inside {
                    [200, 220, 230, 255]
                } else {
                    [240; 4]
                });
            }
            picture
        };
        assert_eq!(differ(&draw(30), &draw(30), 1), (0., 0.));
        assert!(differ(&draw(30), &draw(110), 1).1 > ALLOWED);
    }
}
