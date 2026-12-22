//! The window's pictures, drawn by the shell's own code so they match the bar and the dock:
//! Feather icons and their glow, and apps' icons. Each is drawn once per size and scale.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;

use cairo::ImageSurface;
use porcelain_ui::apps::{self, App, Picture};
use porcelain_ui::paint::{self, Icon};
use porcelain_ui::theme::LIGHT;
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

fn icon(name: &str) -> Icon {
    match name {
        "sun" => Icon::Sun,
        "monitor" => Icon::Monitor,
        "sidebar" => Icon::Sidebar,
        "info" => Icon::Info,
        "menu" => Icon::Menu,
        "plus" => Icon::Plus,
        "x" => Icon::X,
        "check" => Icon::Check,
        "chevron-down" => Icon::ChevronDown,
        "chevron-left" => Icon::ChevronLeft,
        "chevron-right" => Icon::ChevronRight,
        _ => Icon::Square,
    }
}

/// Drawn pictures by what they show and their size and scale, in thousandths.
#[derive(Default)]
pub struct Pictures {
    drawn: RefCell<HashMap<(String, [i64; 4]), Image>>,
}

impl Pictures {
    fn get(
        &self,
        what: String,
        size: [f64; 4],
        draw: impl FnOnce() -> anyhow::Result<ImageSurface>,
    ) -> Image {
        let key = (what, size.map(|v| (v * 1000.).round() as i64));
        if let Some(image) = self.drawn.borrow().get(&key) {
            return image.clone();
        }
        let picture = image(draw());
        self.drawn.borrow_mut().insert(key, picture.clone());
        picture
    }

    /// An icon as a mask: the window colors it. The same for the glows.
    pub fn icon(&self, name: &str, size: f64, scale: f64) -> Image {
        self.get(format!("icon {name}"), [size, scale, 0., 0.], || {
            paint::icon_sized(icon(name), size, scale, LIGHT.text, None)
        })
    }

    pub fn glow(&self, name: &str, size: f64, scale: f64) -> Image {
        self.get(format!("glow {name}"), [size, scale, 0., 0.], || {
            let shape = paint::icon_sized(icon(name), size, scale, LIGHT.text, None)?;
            paint::glow(&shape, 1., scale)
        })
    }

    pub fn shape_glow(&self, width: f64, height: f64, radius: f64, scale: f64) -> Image {
        self.get("shape".to_owned(), [width, height, radius, scale], || {
            let shape = paint::shape(width, height, radius, LIGHT.text, false, scale)?;
            paint::glow(&shape, 1., scale)
        })
    }

    pub fn app(&self, app: Option<&App>, id: &str, size: f64, scale: f64) -> Image {
        self.get(
            format!("app {id}"),
            [size, scale, 0., 0.],
            || match picture(app) {
                Picture::Glyph(icon) => paint::icon_sized(icon, size, scale, LIGHT.text, None),
                Picture::Image(path) => paint::image(&path, size, scale, None),
            },
        )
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
pub fn wallpaper(path: &str, width: f64) -> anyhow::Result<Pixels> {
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
        for file in ["parts", "dropdown", "pages", "settings"] {
            let path = format!("{}/ui/{file}.slint", env!("CARGO_MANIFEST_DIR"));
            let text = std::fs::read_to_string(path).unwrap();
            for part in text.split("Icon {").skip(1) {
                if let Some(name) = part
                    .split_once("name: \"")
                    .filter(|(before, _)| !before.contains('}'))
                    .and_then(|(_, rest)| rest.split('"').next())
                {
                    assert_ne!(icon(name), Icon::Square, "{name}");
                }
            }
        }
        for name in ["sun", "monitor", "sidebar", "info"] {
            assert_ne!(icon(name), Icon::Square, "{name}");
        }
    }
}
