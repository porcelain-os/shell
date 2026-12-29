//! The window's pictures that aren't the design kit's: other apps' icons, drawn by the shell's own
//! code so they match the dock, the logo and the wallpapers.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;

use cairo::ImageSurface;
use porcelain_ui::apps::{self, App, Picture};
use porcelain_ui::paint;
use porcelain_ui::theme::token::LIGHT;
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

pub type Pixels = SharedPixelBuffer<Rgba8Pixel>;

/// Cairo's premultiplied ARGB as Slint's premultiplied RGBA.
pub fn pixels(mut surface: ImageSurface) -> anyhow::Result<Pixels> {
    surface.flush();
    let (width, height) = (surface.width() as usize, surface.height() as usize);
    let stride = surface.stride() as usize;
    let mut out = Pixels::new(width as u32, height as u32);
    let data = surface.data()?;
    for (row, line) in out
        .make_mut_slice()
        .chunks_exact_mut(width)
        .zip(data.chunks_exact(stride))
    {
        for (to, from) in row.iter_mut().zip(line.as_chunks::<4>().0) {
            let argb = u32::from_ne_bytes(*from);
            let [a, r, g, b] = argb.to_be_bytes();
            *to = Rgba8Pixel { r, g, b, a };
        }
    }
    Ok(out)
}

fn image(surface: anyhow::Result<ImageSurface>) -> Image {
    match surface.and_then(pixels) {
        Ok(pixels) => Image::from_rgba8_premultiplied(pixels),
        Err(err) => {
            log::warn!("can't draw a picture: {err:#}");
            Image::default()
        }
    }
}

/// Apps' pictures, each drawn once per size and scale.
#[derive(Default)]
pub struct Pictures {
    drawn: RefCell<HashMap<(String, [u64; 2]), Image>>,
}

impl Pictures {
    pub fn app(&self, app: Option<&App>, id: &str, size: f64, scale: f64) -> Image {
        let key = (id.to_owned(), [size.to_bits(), scale.to_bits()]);
        if let Some(image) = self.drawn.borrow().get(&key) {
            return image.clone();
        }
        let picture = image(match picture(app) {
            Picture::Glyph(icon) => paint::icon_sized(icon, size, scale, LIGHT.text, None),
            Picture::Image(path) => paint::image(&path, size, scale, None),
        });
        self.drawn.borrow_mut().insert(key, picture.clone());
        picture
    }

    /// Porcelain's logo, as a mask.
    pub fn logo(&self, size: f64, scale: f64) -> Image {
        image(paint::image(
            Path::new(porcelain_ui::config::LOGO),
            size,
            scale,
            None,
        ))
    }
}

pub fn picture(app: Option<&App>) -> Picture {
    apps::picture(app.and_then(|a| a.icon.as_deref()))
}

/// A wallpaper, scaled down to `width` pixels.
pub fn wallpaper(path: &Path, width: f64) -> anyhow::Result<Pixels> {
    let png = ImageSurface::create_from_png(&mut std::fs::File::open(path)?)?;
    let fit = width / f64::from(png.width());
    let height = (f64::from(png.height()) * fit).round();
    let small = ImageSurface::create(cairo::Format::Rgb24, width.round() as i32, height as i32)?;
    let cr = cairo::Context::new(&small)?;
    cr.scale(fit, fit);
    cr.set_source_surface(&png, 0., 0.)?;
    cr.source().set_filter(cairo::Filter::Good);
    cr.paint()?;
    drop(cr);
    let mut pixels = pixels(small)?;
    // Rgb24 leaves the alpha byte undefined.
    for pixel in pixels.make_mut_slice() {
        pixel.a = u8::MAX;
    }
    Ok(pixels)
}

#[cfg(test)]
mod tests {
    use super::*;
    use porcelain_ui::paint::Icon;

    #[test]
    fn icons_become_masks_with_transparent_corners() {
        let surface = paint::icon_sized(Icon::Plus, 16., 1., LIGHT.text, None).unwrap();
        let pixels = pixels(surface).unwrap();
        assert_eq!((pixels.width(), pixels.height()), (16, 16));
        assert_eq!(pixels.as_slice()[0].a, 0);
        assert!(pixels.as_slice().iter().any(|p| p.a == u8::MAX));
    }

    #[test]
    fn every_icon_the_window_names_exists() {
        let ui = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui");
        let known: Vec<_> = porcelain_kit::art::icon_names().collect();
        let mut seen = 0;
        for file in std::fs::read_dir(ui).unwrap() {
            let text = std::fs::read_to_string(file.unwrap().path()).unwrap();
            for part in text.split("icon: \"").skip(1) {
                let name = part.split('"').next().unwrap();
                assert!(known.contains(&name), "{name}");
                seen += 1;
            }
        }
        assert!(seen > 3);
    }
}
