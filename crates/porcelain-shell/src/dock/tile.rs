//! An app's icon on its tile of glass, in the dock and in the search results.
//!
//! Our apps' symbols all stand on the same tile. Another app's icon stands on it too, smaller than
//! the tile, unless it fills its square: then it is the tile, with its corners cut. One with little
//! color that would vanish (pale in light mode, dark in dark mode) gets the opposite tile. How an
//! icon sits is found out once, the first time it's shown.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use cairo::ImageSurface;
use porcelain_ui::canvas::{Piece, Placed};
use porcelain_ui::paint::{self, Icon, Part, px};
use porcelain_ui::theme::token::app_tile;
use porcelain_ui::theme::*;

use crate::dock::apps::Picture;

/// How another app's icon sits.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Fit {
    /// It fills its square: this part of it, without an empty edge, becomes the tile.
    Whole(Part),
    /// It stands on a tile: the opposite one in light mode, in dark mode, or in neither.
    OnTile { opposite: [bool; 2] },
}

/// How other apps' icons sit, by their file. Only the answers are kept, not the pictures.
#[derive(Debug, Default, PartialEq)]
pub struct Fits(RefCell<HashMap<PathBuf, Option<Fit>>>);

impl Fits {
    /// How the icon in this file sits; `None` for a file with nothing to see in it.
    fn of(&self, path: &Path) -> Option<Fit> {
        if let Some(fit) = self.0.borrow().get(path) {
            return *fit;
        }
        let fit = paint::image(path, MEASURED_AT, 1., None)
            .and_then(fit)
            .inspect_err(|err| log::debug!("can't read {}: {err:#}", path.display()))
            .unwrap_or_default();
        self.0.borrow_mut().insert(path.to_owned(), fit);
        fit
    }

    /// Forgets every answer: apps, and their icons, may have changed.
    pub fn clear(&self) {
        self.0.borrow_mut().clear();
    }
}

/// How large an icon is drawn to be measured: fine enough to find its edges.
const MEASURED_AT: f64 = 128.; // not a design value
/// A pixel more see-through than this belongs to the empty edge, like a soft shadow.
const EMPTY: f64 = 0.5; // not a design value

/// How a drawn icon sits.
fn fit(mut icon: ImageSurface) -> anyhow::Result<Option<Fit>> {
    let width = icon.width() as usize;
    let icon = pixels(&mut icon)?;
    let amount: f64 = icon.iter().map(|p| p[3]).sum();
    if amount < 1. {
        return Ok(None);
    }
    if let Some(part) = whole(&icon, width) {
        return Ok(Some(Fit::Whole(part)));
    }

    // Its brightness (as WCAG counts it) and how much color it has, on average.
    let average = |of: fn([f64; 3]) -> f64| {
        let seen = icon.iter().filter(|p| p[3] > 0.);
        let sum: f64 = seen
            .map(|&[r, g, b, a]| of([r, g, b].map(|v| v / a)) * a)
            .sum();
        sum / amount
    };
    let light = average(brightness);
    let color = average(|[r, g, b]| r.max(g).max(b) - r.min(g).min(b));
    let colorless = color < app_tile::COLORLESS;
    Ok(Some(Fit::OnTile {
        opposite: [
            colorless && light > app_tile::PALE_FROM,
            colorless && light < app_tile::DARK_TO,
        ],
    }))
}

/// The part of an icon that becomes the tile, if it fills its square once the empty edge around it
/// is gone.
fn whole(icon: &[[f64; 4]], width: usize) -> Option<Part> {
    let filled = || (0..icon.len()).filter(|&i| icon[i][3] > EMPTY);
    let (left, right) = (
        filled().map(|i| i % width).min()?,
        filled().map(|i| i % width).max()? + 1,
    );
    let (top, bottom) = (filled().min()? / width, filled().max()? / width + 1);
    let (w, h) = (right - left, bottom - top);
    let covered: f64 = (top..bottom)
        .flat_map(|y| &icon[y * width + left..y * width + right])
        .map(|p| p[3])
        .sum();
    if covered < app_tile::FILLS_FROM * w.max(h).pow(2) as f64 {
        return None;
    }
    // Its shorter side fills the tile, so that no edge stays empty.
    let side = w.min(h);
    let share = |pixels: f64| pixels / width as f64;
    Some(Part {
        left: share(left as f64 + (w - side) as f64 / 2.),
        top: share(top as f64 + (h - side) as f64 / 2.),
        side: share(side as f64),
    })
}

/// A picture's pixels: red, green and blue multiplied by alpha, then alpha, each 0 to 1.
fn pixels(image: &mut ImageSurface) -> anyhow::Result<Vec<[f64; 4]>> {
    image.flush();
    // Its rows have no padding: a pixel is as large as the alignment cairo asks for.
    let data = image.data()?;
    Ok(data
        .as_chunks::<4>()
        .0
        .iter()
        .map(|pixel| {
            let [a, r, g, b] = u32::from_ne_bytes(*pixel).to_be_bytes();
            [r, g, b, a].map(|v| f64::from(v) / f64::from(u8::MAX))
        })
        .collect())
}

/// A color's relative luminance, as WCAG defines it.
fn brightness(color: [f64; 3]) -> f64 {
    let [r, g, b] = color.map(|v| {
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// Where an app's tile goes and how it shows.
pub struct Place {
    /// The tile's top left corner, in physical pixels.
    pub x: i32,
    pub y: i32,
    /// The hover glow's strength, and how far the whole has faded in.
    pub glow: f32,
    pub alpha: f32,
}

/// Places an app's icon on its tile.
pub fn put(
    placed: &mut Vec<Placed>,
    picture: &Picture,
    size: AppTile,
    look: &Look,
    fits: &Fits,
    scale: f64,
    at: Place,
) {
    let palette = &look.palette;
    let AppTile { side, corner, .. } = size;
    let mut add = |piece: Piece, inset: i32, alpha: f32| {
        placed.push(Placed {
            piece,
            x: at.x + inset,
            y: at.y + inset,
            alpha: alpha * at.alpha,
        });
    };
    let tile = |(face, rim): ([Color; 2], [Color; 3])| Piece::Tile {
        width: side,
        height: side,
        corner,
        face,
        edge: palette.app_tile_edge,
        rim,
    };
    let margin = -paint::tile_margin(scale);
    let centered = |inner: f64| (px(side, scale) - px(inner, scale)) / 2;
    let symbol = |icon: Icon| Piece::Glyph {
        icon,
        size: size.symbol,
        color: palette.text,
    };

    if at.glow > 0. {
        let halo = Piece::Halo {
            width: side,
            height: side,
            corner,
            color: palette.app_tile_glow,
        };
        add(halo, -paint::halo_margin(scale), at.glow);
    }
    let guest = match picture {
        Picture::Glyph(icon) => Err(*icon),
        // A broken icon is like none.
        Picture::Image(path) => fits.of(path).map(|fit| (path, fit)).ok_or(Icon::Square),
    };
    match guest {
        Err(icon) => {
            add(tile(look.tile_glass([false; 2])), margin, 1.);
            add(symbol(icon), centered(size.symbol), 1.);
        }
        Ok((path, Fit::OnTile { opposite })) => {
            let image = Piece::Image {
                path: path.clone(),
                size: size.guest,
                tint: None,
            };
            add(tile(look.tile_glass(opposite)), margin, 1.);
            add(image, centered(size.guest), 1.);
        }
        Ok((path, Fit::Whole(part))) => {
            let image = Piece::ImagePart {
                path: path.clone(),
                size: side,
                part,
                corner,
            };
            add(image, 0, 1.);
            // Only the tile's edge, over the icon.
            let (face, rim) = look.tile_glass([false; 2]);
            add(tile((face.map(|c| c.fade(0.)), rim)), margin, 1.);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    /// A made-up icon's file, 64 units large, that is gone again after the test.
    struct File(PathBuf);

    impl File {
        fn new(shapes: &str) -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let name = format!(
                "porcelain-tile-{}-{}.svg",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            );
            let file = Self(std::env::temp_dir().join(name));
            file.write(shapes);
            file
        }

        fn write(&self, shapes: &str) {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64">{shapes}</svg>"#
            );
            std::fs::write(&self.0, svg).unwrap();
        }
    }

    impl Drop for File {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn drawn(shapes: &str) -> Option<Fit> {
        Fits::default().of(&File::new(shapes).0)
    }

    fn circle(color: &str) -> Option<Fit> {
        drawn(&format!(
            r#"<circle cx="32" cy="32" r="32" fill="{color}"/>"#
        ))
    }

    const NEITHER: Option<Fit> = Some(Fit::OnTile {
        opposite: [false; 2],
    });
    const IN_LIGHT: Option<Fit> = Some(Fit::OnTile {
        opposite: [true, false],
    });
    const IN_DARK: Option<Fit> = Some(Fit::OnTile {
        opposite: [false, true],
    });

    #[test]
    fn an_icon_that_fills_its_square_becomes_the_tile() {
        let rect = |x: u32, y: u32, w: u32, h: u32, corner: u32| {
            drawn(&format!(
                r##"<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="{corner}" fill="#321E8C"/>"##
            ))
        };
        let part = |left: f64, top: f64, side: f64| {
            Some(Fit::Whole(Part {
                left: left / 64.,
                top: top / 64.,
                side: side / 64.,
            }))
        };
        assert_eq!(rect(0, 0, 64, 64, 0), part(0., 0., 64.));
        assert_eq!(rect(0, 0, 64, 64, 14), part(0., 0., 64.));
        // The empty edge around it is cut away.
        assert_eq!(rect(6, 4, 52, 52, 12), part(6., 4., 52.));
        // Not quite square: the shorter side fills the tile.
        assert_eq!(rect(2, 4, 60, 56, 0), part(4., 4., 56.));
        for on_tile in [
            rect(0, 0, 64, 64, 32),
            rect(6, 6, 52, 52, 26),
            rect(0, 16, 64, 32, 0),
        ] {
            assert_eq!(on_tile, NEITHER);
        }
        // A pale one needs no other tile: it brings its own ground.
        let white = r#"<path d="M0 0h64v64H0z" fill="white"/>"#;
        assert_eq!(drawn(white), part(0., 0., 64.));
        // A soft shadow around it is part of the empty edge, and see-through isn't filled.
        let shadow =
            r#"<path d="M0 0h64v64H0z" opacity=".3"/><path d="M8 8h48v48H8z" fill="red"/>"#;
        assert_eq!(drawn(shadow), part(8., 8., 48.));
        let faint = r#"<path d="M0 0h64v64H0z" fill="red" opacity=".6"/>"#;
        assert_eq!(drawn(faint), NEITHER);
    }

    #[test]
    fn an_icon_that_would_vanish_gets_the_opposite_tile() {
        // The colors the design session measured, on both sides of the limits.
        for color in ["white", "#F2F2F2", "#B3B3B3", "#FFF0C8", "#D6ECFF"] {
            assert_eq!(circle(color), IN_LIGHT, "{color}");
        }
        for color in ["black", "#17181C", "#666666", "#141E3C", "#3A0F1C"] {
            assert_eq!(circle(color), IN_DARK, "{color}");
        }
        for color in [
            "#E0508C", "#F0732D", "#20B07C", "#FFC83D", "#FFF36B", "#1B2FA0", "#808080",
        ] {
            assert_eq!(circle(color), NEITHER, "{color}");
        }
    }

    #[test]
    fn a_whole_icon_counts_not_one_of_its_parts() {
        let dot =
            r##"<circle cx="32" cy="32" r="32"/><circle cx="50" cy="14" r="6" fill="#FFC83D"/>"##;
        assert_eq!(drawn(dot), IN_DARK);
        let half = r##"<circle cx="32" cy="32" r="32"/><path d="M6 20h52v24H6z" fill="#FFC83D"/>"##;
        assert_eq!(drawn(half), NEITHER);
        // See-through black is still black.
        let faint = r#"<circle cx="32" cy="32" r="32" opacity=".4"/>"#;
        assert_eq!(drawn(faint), IN_DARK);
    }

    #[test]
    fn a_broken_or_empty_icon_is_like_none() {
        assert_eq!(drawn(""), None);
        assert_eq!(drawn("<circle"), None);
        assert_eq!(Fits::default().of(Path::new("/nowhere.png")), None);
        let mut placed = Vec::new();
        put(
            &mut placed,
            &Picture::Image("/nowhere.png".into()),
            APP_TILE,
            &Look::default(),
            &Fits::default(),
            1.,
            Place {
                x: 0,
                y: 0,
                glow: 0.,
                alpha: 1.,
            },
        );
        assert!(placed.iter().any(|p| matches!(
            p.piece,
            Piece::Glyph {
                icon: Icon::Square,
                ..
            }
        )));
    }

    #[test]
    fn an_answer_is_kept_until_the_apps_are_read_again() {
        let circle = |color: &str| format!(r#"<circle cx="32" cy="32" r="32" fill="{color}"/>"#);
        let file = File::new(&circle("white"));
        let fits = Fits::default();
        assert_eq!(fits.of(&file.0), IN_LIGHT);
        file.write(&circle("black"));
        assert_eq!(fits.of(&file.0), IN_LIGHT);
        fits.clear();
        assert_eq!(fits.of(&file.0), IN_DARK);
    }

    #[test]
    fn reduce_transparency_makes_every_tile_solid() {
        for dark_mode in [false, true] {
            let look = |reduce_transparency| {
                Look::of(Appearance {
                    dark_mode,
                    reduce_transparency,
                    ..Appearance::default()
                })
            };
            for opposite in [[false; 2], [true; 2]] {
                assert!(look(false).tile_glass(opposite).0.iter().all(|c| c.a < 1.));
                let (solid, _) = look(true).tile_glass(opposite);
                assert!(solid.iter().all(|c| c.a == 1.));
                assert_ne!(solid[0], look(true).background, "it stands out");
            }
        }
    }
}
