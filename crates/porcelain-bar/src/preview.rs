//! `porcelain-bar --preview FILE.png`: draws the bar with sample content into a PNG, over the
//! desktop background, without a compositor. For reviewing the look; the real bar's glass is
//! also blurred by niri.

use std::fs::File;

use cairo::{Context, Format, ImageSurface, LinearGradient};

use crate::bar::{Model, Piece, Size, layout};
use crate::niri::Workspace;
use crate::paint::px;
use crate::sound::Sound;
use crate::system::{Battery, Network};
use crate::theme::{Appearance, BAR_HEIGHT};

pub struct Options {
    pub dark: bool,
    pub reduce_transparency: bool,
    pub scale: f64,
    pub width: u32,
    /// Show the hover glow on the second workspace.
    pub hover: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            dark: false,
            reduce_transparency: false,
            scale: 1.,
            width: 1920,
            hover: false,
        }
    }
}

const WALLPAPER: &str = "/usr/share/backgrounds/porcelain/porcelain-light.png";

pub fn write(path: &str, options: &Options) -> anyhow::Result<()> {
    let ws = |id, active| Workspace {
        id,
        idx: id as u8,
        output: None,
        is_active: active,
        is_focused: active,
    };
    let model = Model {
        date: "Tue 8 Dec".into(),
        time: "13:41".into(),
        workspaces: vec![ws(1, true), ws(2, false), ws(3, false)],
        network: Network::Wifi,
        sound: Some(Sound {
            volume: 0.6,
            muted: false,
        }),
        battery: Some(Battery {
            percent: 100.,
            charging: false,
        }),
        appearance: Appearance {
            dark_mode: options.dark,
            reduce_transparency: options.reduce_transparency,
        },
    };

    let scale = options.scale;
    let width = px(f64::from(options.width), scale);
    let bar_height = px(f64::from(BAR_HEIGHT), scale);
    // The bar and a strip of desktop under it.
    let height = bar_height * 3;
    let image = ImageSurface::create(Format::ARgb32, width, height)?;
    let cr = Context::new(&image)?;

    // Desktop: the wallpaper if it's installed, else the deck's background gradient.
    match File::open(WALLPAPER)
        .ok()
        .and_then(|mut f| ImageSurface::create_from_png(&mut f).ok())
    {
        Some(wallpaper) if !options.dark => {
            let s = f64::from(width) / f64::from(wallpaper.width());
            cr.save()?;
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

    let background = model.appearance.background();
    cr.set_source_rgba(
        background.r.into(),
        background.g.into(),
        background.b.into(),
        background.a.into(),
    );
    cr.rectangle(0., 0., f64::from(width), f64::from(bar_height));
    cr.fill()?;

    let size_of = |piece: &Piece| {
        let painted = piece.paint(scale).expect("draw");
        Size {
            width: painted.image.width(),
            height: painted.image.height(),
            digits: painted.digits,
        }
    };
    let hover = options.hover;
    let (placed, _) = layout(&model, None, scale, width, size_of, |id| {
        if hover && id == 2 { 1. } else { 0. }
    });
    for p in placed {
        let painted = p.piece.paint(scale)?;
        cr.set_source_surface(&painted.image, f64::from(p.x), f64::from(p.y))?;
        cr.paint_with_alpha(p.alpha.into())?;
    }
    drop(cr);

    image.write_to_png(&mut File::create(path)?)?;
    Ok(())
}
