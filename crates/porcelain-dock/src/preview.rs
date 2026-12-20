//! `porcelain-dock --preview FILE.png`: draws the dock with sample apps into a PNG, over the
//! desktop background, without a compositor. For reviewing the look; the real dock's glass is
//! also blurred by niri.

use std::fs::File;

use cairo::{Context, Format, ImageSurface, LinearGradient};
use porcelain_ui::canvas::Size;
use porcelain_ui::paint::{Icon, px};
use porcelain_ui::theme::{Appearance, DOCK_HEIGHT, DOCK_MARGIN, DOCK_SIDE_MARGIN, Look};

use crate::apps::Picture;
use crate::dock::{Model, Target, Tile, layout, tile_id};

pub struct Options {
    pub dark: bool,
    pub reduce_transparency: bool,
    pub scale: f64,
    /// Show the hover glow on the Terminal tile.
    pub hover: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            dark: false,
            reduce_transparency: false,
            scale: 1.,
            hover: false,
        }
    }
}

const WALLPAPER: &str = "/usr/share/backgrounds/porcelain/porcelain-light.png";
const SCREEN_WIDTH: u32 = 1920;

pub fn write(path: &str, options: &Options) -> anyhow::Result<()> {
    let appearance = Appearance {
        dark_mode: options.dark,
        reduce_transparency: options.reduce_transparency,
        reduce_motion: false,
    };
    let tile = |key: &str, icon, open: bool| Tile {
        key: key.into(),
        picture: Picture::Glyph(icon),
        windows: if open { vec![1] } else { Vec::new() },
        exec: Vec::new(),
    };
    let model = Model {
        tiles: vec![
            tile("foot", Icon::Terminal, true),
            tile("porcelain-settings", Icon::Sliders, false),
            tile("window:unknown", Icon::Square, true),
        ],
        look: Look::of(appearance),
        logo: concat!(env!("CARGO_MANIFEST_DIR"), "/../../data/logo.png").into(),
    };
    let scale = options.scale;
    let dock_width = px(f64::from(SCREEN_WIDTH - 2 * DOCK_SIDE_MARGIN), scale);
    let dock_height = px(f64::from(DOCK_HEIGHT), scale);
    let width = px(f64::from(SCREEN_WIDTH), scale);
    let margin = px(f64::from(DOCK_MARGIN), scale);
    let height = dock_height + 2 * margin + px(60., scale);

    let image = ImageSurface::create(Format::ARgb32, width, height)?;
    let cr = Context::new(&image)?;
    match File::open(WALLPAPER)
        .ok()
        .and_then(|mut f| ImageSurface::create_from_png(&mut f).ok())
    {
        Some(wallpaper) if !options.dark => {
            let s = f64::from(width) / f64::from(wallpaper.width());
            cr.save()?;
            cr.translate(0., f64::from(height) - f64::from(wallpaper.height()) * s);
            cr.scale(s, s);
            cr.set_source_surface(&wallpaper, 0., 0.)?;
            cr.paint()?;
            cr.restore()?;
        }
        _ => {
            let (top, bottom) = if options.dark {
                (0x1C1D22, 0x08080A)
            } else {
                (0xFBFCFD, 0xEEF2F8)
            };
            let gradient = LinearGradient::new(0., 0., 0., f64::from(height));
            let rgb = |c: u32| {
                (
                    f64::from((c >> 16) & 255) / 255.,
                    f64::from((c >> 8) & 255) / 255.,
                    f64::from(c & 255) / 255.,
                )
            };
            let (r, g, b) = rgb(top);
            gradient.add_color_stop_rgb(0., r, g, b);
            let (r, g, b) = rgb(bottom);
            gradient.add_color_stop_rgb(1., r, g, b);
            cr.set_source(&gradient)?;
            cr.paint()?;
        }
    }

    let size_of = |piece: &porcelain_ui::canvas::Piece| {
        let painted = piece.paint(scale).expect("draws");
        Size {
            width: painted.image.width(),
            height: painted.image.height(),
            digits: painted.digits,
        }
    };
    let hover = options.hover;
    let terminal = tile_id("foot");
    let laid = layout(&model, scale, dock_width, size_of, |t| match t {
        Target::Tile(id) if hover && id == terminal => 1.,
        _ => 0.,
    });
    let (x0, y0) = (
        px(f64::from(DOCK_SIDE_MARGIN), scale),
        height - margin - dock_height,
    );
    for p in &laid.placed {
        let painted = p.piece.paint(scale)?;
        cr.set_source_surface(&painted.image, f64::from(x0 + p.x), f64::from(y0 + p.y))?;
        cr.paint_with_alpha(p.alpha.into())?;
    }
    drop(cr);
    image.write_to_png(&mut File::create(path)?)?;
    Ok(())
}
