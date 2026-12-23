//! A desktop to put the gallery's glass on. On Porcelain the real one is behind it; a Mac has
//! none, so the gallery draws the wallpaper itself. The wallpapers are art and not in this
//! repository: without them a plain gradient shows.

use porcelain_kit::glass;
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Transform};

pub type Picture = SharedPixelBuffer<Rgba8Pixel>;

/// A window's size, and its glass in light and in dark.
type Drawn = ((u32, u32), [Picture; 2]);

pub struct Desktop {
    light: Pixmap,
    dark: Pixmap,
    /// The last size the glass was drawn for, in light and in dark.
    drawn: RefCell<Option<Drawn>>,
}

impl Desktop {
    /// Looks for the wallpapers in `PORCELAIN_WALLPAPERS`, then inside the Mac app, then where
    /// Porcelain keeps its own.
    pub fn find() -> Option<Self> {
        let named = std::env::var_os("PORCELAIN_WALLPAPERS").map(PathBuf::from);
        let folder = named.or_else(|| {
            let app = std::env::current_exe().ok()?;
            let beside = app.parent()?.parent()?.join("Resources/wallpapers");
            // Porcelain's own.
            let installed = Path::new("/usr/share/backgrounds/porcelain");
            Some(if beside.exists() {
                beside
            } else {
                installed.into()
            })
        })?;
        let load = |name| Pixmap::load_png(folder.join(name)).ok();
        let mut light = load("porcelain-light.png")?;
        wash(&mut light);
        let dark = load("porcelain-dark.png")?;
        Some(Self {
            light,
            dark,
            drawn: RefCell::default(),
        })
    }

    pub fn whole(&self, dark: bool) -> Image {
        Image::from_rgba8(picture(if dark { &self.dark } else { &self.light }))
    }

    /// Six pieces of the wallpapers, to stand in for photos.
    pub fn photos(&self) -> [Image; 6] {
        std::array::from_fn(|i| {
            let from = if i < 3 { &self.light } else { &self.dark };
            let (w, h) = (from.width() / 4, from.height() / 4);
            let part = tiny_skia::IntRect::from_xywh(
                i as i32 % 3 * (from.width() - w) as i32 / 2,
                (from.height() - h) as i32 / 2,
                w,
                h,
            );
            let part = part.and_then(|part| from.clone_rect(part));
            part.map_or_else(Image::default, |p| Image::from_rgba8(picture(&p)))
        })
    }

    /// The wallpaper filling a place, in screen pixels.
    fn fill(from: &Pixmap, width: u32, height: u32) -> Picture {
        let (w, h) = (from.width() as f32, from.height() as f32);
        let by = (width as f32 / w).max(height as f32 / h);
        let place = Transform::from_row(
            by,
            0.,
            0.,
            by,
            (width as f32 - w * by) / 2.,
            (height as f32 - h * by) / 2.,
        );
        let mut to = Pixmap::new(width.max(1), height.max(1)).expect("a size above zero");
        let paint = PixmapPaint {
            quality: FilterQuality::Bilinear,
            ..Default::default()
        };
        to.draw_pixmap(0, 0, from.as_ref(), &paint, place, None);
        picture(&to)
    }

    /// The same as a window's glass shows it.
    pub fn through_glass(&self, dark: bool, width: u32, height: u32, scale: f32) -> Picture {
        let from = if dark { &self.dark } else { &self.light };
        Self::glass(from, dark, width, height, scale)
    }

    /// The glass of the whole window. Light and dark are drawn together, so going from one to the
    /// other never waits.
    pub fn window_glass(&self, dark: bool, width: u32, height: u32, scale: f32) -> Picture {
        let mut drawn = self.drawn.borrow_mut();
        if !matches!(&*drawn, Some((size, _)) if *size == (width, height)) {
            let (from_light, from_dark) = (&self.light, &self.dark);
            let draw = |from: &Pixmap, dark| Self::glass(from, dark, width, height, scale);
            let both = std::thread::scope(|threads| {
                let light = threads.spawn(|| draw(from_light, false));
                let dark = draw(from_dark, true);
                [light.join().expect("the light glass is drawn"), dark]
            });
            *drawn = Some(((width, height), both));
        }
        let (_, both) = drawn.as_ref().expect("just drawn");
        both[usize::from(dark)].clone()
    }

    fn glass(from: &Pixmap, dark: bool, width: u32, height: u32, scale: f32) -> Picture {
        let mut from = Self::fill(from, width, height);
        if dark {
            // Bright spots behind dark glass are held back, so white words stay readable.
            for p in from.make_mut_slice() {
                (p.r, p.g, p.b) = (p.r.min(77), p.g.min(77), p.b.min(77));
            }
        }
        glass::behind_window(&from, dark, scale)
    }
}

/// The light wallpaper is a little grey next to the approved page, which lightens it like this.
fn wash(picture: &mut Pixmap) {
    let (w, h) = (picture.width() as usize, picture.height() as f32);
    for (i, p) in picture.pixels_mut().iter_mut().enumerate() {
        let down = (i / w) as f32 / h;
        let mix = |v: u8, top: f32, bottom: f32| {
            (f32::from(v) * 0.52 + (top + (bottom - top) * down) * 0.48).round() as u8
        };
        let (r, g, b) = (p.red(), p.green(), p.blue());
        *p = tiny_skia::PremultipliedColorU8::from_rgba(
            mix(r, 238., 225.),
            mix(g, 243., 232.),
            mix(b, 248., 239.),
            255,
        )
        .expect("opaque");
    }
}

fn picture(from: &Pixmap) -> Picture {
    let mut to = Picture::new(from.width(), from.height());
    to.make_mut_bytes().copy_from_slice(from.data());
    to
}
