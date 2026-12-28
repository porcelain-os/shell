//! The open apps' tiles as files, for the window switcher, which the compositor draws:
//! `$XDG_RUNTIME_DIR/porcelain/tiles/<app ID>`. Each is a square of premultiplied pixels as cairo
//! has them, with the thin line around the tile on every side.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use cairo::{Context, Format, ImageSurface};
use porcelain_ui::paint::{self, px};
use porcelain_ui::theme::{APP_TILE_SMALL, Look};

use crate::dock::apps::Picture;
use crate::dock::tile::{self, Fits, Place};

fn folder() -> Option<PathBuf> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")?;
    Some(PathBuf::from(runtime).join("porcelain/tiles"))
}

/// Saves each app's tile. An app that has none is only without a picture there.
pub fn save<'a>(
    apps: impl Iterator<Item = (&'a str, &'a Picture)>,
    look: &Look,
    fits: &Fits,
    scale: f64,
) {
    let Some(folder) = folder() else {
        return;
    };
    for (app_id, picture) in apps {
        // Apps choose their ID themselves.
        if app_id.is_empty() || app_id.starts_with('.') || app_id.contains('/') {
            continue;
        }
        let saved = draw(picture, look, fits, scale)
            .and_then(|image| write(&folder, app_id, &image).context("can't write it"));
        if let Err(err) = saved {
            log::warn!("no tile for {app_id} in the window switcher: {err:#}");
        }
    }
}

fn draw(picture: &Picture, look: &Look, fits: &Fits, scale: f64) -> anyhow::Result<Vec<u8>> {
    let margin = paint::tile_margin(scale);
    let side = px(APP_TILE_SMALL.side, scale) + 2 * margin;
    let mut pieces = Vec::new();
    let place = Place {
        x: margin,
        y: margin,
        glow: 0.,
        alpha: 1.,
    };
    tile::put(
        &mut pieces,
        picture,
        APP_TILE_SMALL,
        look,
        fits,
        scale,
        place,
    );

    let mut image = ImageSurface::create(Format::ARgb32, side, side)?;
    let cr = Context::new(&image)?;
    for placed in pieces {
        let piece = placed.piece.paint(scale)?;
        cr.set_source_surface(piece.image, placed.x.into(), placed.y.into())?;
        cr.paint_with_alpha(placed.alpha.into())?;
    }
    drop(cr);
    image.flush();
    let pixels = image.data()?.to_vec();
    Ok(pixels)
}

fn write(folder: &Path, app_id: &str, image: &[u8]) -> io::Result<()> {
    fs::create_dir_all(folder)?;
    // The switcher never sees half a picture.
    let new = folder.join(".new");
    fs::write(&new, image)?;
    fs::rename(new, folder.join(app_id))
}

#[cfg(test)]
mod tests {
    use porcelain_ui::paint::Icon;

    use super::*;

    #[test]
    fn a_tile_is_a_square_with_something_in_it() {
        for scale in [1., 1.25, 2.] {
            let picture = Picture::Glyph(Icon::Square);
            let image = draw(&picture, &Look::default(), &Fits::default(), scale).unwrap();
            let side = (image.len() / 4).isqrt();
            assert_eq!(side * side * 4, image.len());
            assert_eq!(side as i32, px(24., scale) + 2 * paint::tile_margin(scale));
            assert!(image.iter().any(|&byte| byte > 0));
        }
    }
}
