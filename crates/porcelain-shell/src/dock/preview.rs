//! `porcelain-shell --preview-dock FILE.png`: draws the dock with sample apps into a PNG, over the
//! desktop background, without a compositor. For reviewing the look; the real dock's glass is
//! also blurred by niri.

use std::fs::File;

use cairo::{Context, Format, ImageSurface, LinearGradient};
use porcelain_ui::canvas::Size;
use porcelain_ui::paint::{Icon, px};
use porcelain_ui::theme::{Appearance, DOCK_HEIGHT, DOCK_MARGIN, Look};

use crate::dock::apps::Picture;
use crate::dock::view::{Model, Shown, Target, Tile, layout, tile_id, width as dock_width_for};

pub struct Options {
    pub dark: bool,
    pub reduce_transparency: bool,
    pub scale: f64,
    /// Show the hover glow on the Terminal tile.
    pub hover: bool,
    /// How far the last icon has grown in (0 to 1), to see the dock widen.
    pub grow: f64,
    /// Search open with this typed, with its results panel.
    pub search: Option<String>,
    /// Icon files of other apps, to see how they sit on their tiles.
    pub icons: Vec<std::path::PathBuf>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            dark: false,
            reduce_transparency: false,
            scale: 1.,
            hover: false,
            grow: 1.,
            search: None,
            icons: Vec::new(),
        }
    }
}

const WALLPAPER: &str = "/usr/share/backgrounds/porcelain/porcelain-light.png";
const SCREEN_WIDTH: u32 = 1920;

/// `--preview FILE.png [options]`: parses the options and writes the PNG.
pub fn main(mut args: impl Iterator<Item = String>) -> anyhow::Result<()> {
    use anyhow::Context as _;

    let path = args.next().context(
        "usage: porcelain-shell --preview-dock FILE.png [--dark] [--scale N] [--hover] [--grow 0..1] [--search QUERY] [--icon FILE]...",
    )?;
    let mut options = Options::default();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--dark" => options.dark = true,
            "--reduce-transparency" => options.reduce_transparency = true,
            "--scale" => options.scale = args.next().context("--scale needs a number")?.parse()?,
            "--hover" => options.hover = true,
            "--search" => {
                options.search = Some(
                    args.next()
                        .context("--search needs a query (may be empty)")?,
                )
            }
            "--icon" => {
                let file = args.next().context("--icon needs a file")?;
                options.icons.push(std::path::absolute(file)?);
            }
            "--grow" => options.grow = args.next().context("--grow needs a number")?.parse()?,
            other => anyhow::bail!("unknown option {other}"),
        }
    }
    write(&path, &options)
}

/// An app's name for an icon file.
fn name_of(icon: &std::path::Path) -> String {
    let name = icon.file_stem().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

pub fn write(path: &str, options: &Options) -> anyhow::Result<()> {
    let appearance = Appearance {
        dark_mode: options.dark,
        reduce_transparency: options.reduce_transparency,
        reduce_motion: false,
        accent: None,
    };
    let tile = |key: &str, icon, open: bool| Tile {
        key: key.into(),
        name: match key {
            "foot" => "Terminal",
            "porcelain-settings" => "Settings",
            "porcelain-text-editor" => "Text Editor",
            "porcelain-viewer" => "Viewer",
            "porcelain-browser" => "Liteweb",
            _ => "Unknown app",
        }
        .into(),
        picture: Picture::Glyph(icon),
        windows: if open { vec![1] } else { Vec::new() },
        exec: Vec::new(),
        id: Some(key.into()),
        installed: None,
        in_background: false,
    };
    let model = Model {
        tiles: vec![
            tile("foot", Icon::Terminal, true),
            tile("porcelain-settings", Icon::Settings, false),
            tile("porcelain-text-editor", Icon::Edit3, false),
            tile("porcelain-viewer", Icon::Eye, false),
            tile("porcelain-browser", Icon::Globe, false),
        ]
        .into_iter()
        .chain(options.icons.iter().map(|file| Tile {
            key: file.display().to_string(),
            name: name_of(file),
            picture: Picture::Image(file.clone()),
            windows: Vec::new(),
            exec: Vec::new(),
            id: None,
            installed: None,
            in_background: false,
        }))
        .chain([tile("window:unknown", Icon::Square, true)])
        .collect(),
        look: Look::of(appearance),
        fits: Default::default(),
        reduce_motion: false,
        query: options.search.clone(),
        caret: options.search.is_some(),
        logo: concat!(env!("CARGO_MANIFEST_DIR"), "/../../data/logo.png").into(),
    };
    let scale = options.scale;
    let count = model.tiles.len();
    let shown: Vec<Shown> = model
        .tiles
        .iter()
        .enumerate()
        .map(|(i, t)| Shown {
            tile: t.clone(),
            grow: if i + 1 == count { options.grow } else { 1. },
            off: 0.,
            lifted: false,
        })
        .collect();
    let search_width = if options.search.is_some() {
        porcelain_ui::theme::SEARCH_WIDTH_FOCUSED
    } else {
        porcelain_ui::theme::SEARCH_WIDTH
    };
    let logical_width = dock_width_for(&shown, search_width).ceil();
    let dock_width = px(logical_width, scale);
    let dock_height = px(f64::from(DOCK_HEIGHT), scale);
    let width = px(f64::from(SCREEN_WIDTH), scale);
    let margin = px(f64::from(DOCK_MARGIN), scale);
    // Room for the search panel above the dock.
    let height = dock_height + 2 * margin + px(300., scale);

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
            let palette = if options.dark {
                &porcelain_ui::theme::token::DARK
            } else {
                &porcelain_ui::theme::token::LIGHT
            };
            let (top, bottom) = (palette.desktop_top, palette.desktop_bottom);
            let gradient = LinearGradient::new(0., 0., 0., f64::from(height));
            for (offset, c) in [(0., top), (1., bottom)] {
                gradient.add_color_stop_rgb(offset, c.r.into(), c.g.into(), c.b.into());
            }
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
    let laid = layout(
        &model,
        &shown,
        search_width,
        scale,
        dock_width,
        size_of,
        |t| match t {
            Target::Tile(id) if hover && id == terminal => 1.,
            _ => 0.,
        },
    );
    // Centered, as niri places it.
    let (x0, y0) = ((width - dock_width) / 2, height - margin - dock_height);
    // The dock's surface, then onto the screen (as niri composites it).
    let surface = ImageSurface::create(Format::ARgb32, dock_width, dock_height)?;
    let dc = Context::new(&surface)?;
    for p in &laid.placed {
        let painted = p.piece.paint(scale)?;
        dc.set_source_surface(&painted.image, f64::from(p.x), f64::from(p.y))?;
        dc.paint_with_alpha(p.alpha.into())?;
    }
    drop(dc);
    cr.set_source_surface(&surface, f64::from(x0), f64::from(y0))?;
    cr.paint()?;

    // Hovering the Terminal: its name label, centered over it, above the dock.
    if hover
        && let Some(hit) = laid
            .hits
            .iter()
            .find(|h| h.target == Target::Tile(terminal))
    {
        let text = crate::dock::view::label_text("Terminal", &model.look);
        let w = px(
            f64::from(crate::dock::view::label_width(size_of(&text).width, scale)),
            scale,
        );
        let h = px(crate::dock::view::LABEL_HEIGHT, scale);
        let placed = crate::dock::view::label_layout("Terminal", &model.look, scale, w, h, size_of);
        let lx = x0 + hit.rect.x + hit.rect.w / 2 - w / 2;
        let ly = y0 - px(crate::dock::view::LABEL_GAP, scale) - h;
        for p in &placed {
            let painted = p.piece.paint(scale)?;
            cr.set_source_surface(&painted.image, f64::from(lx + p.x), f64::from(ly + p.y))?;
            cr.paint_with_alpha(p.alpha.into())?;
        }
    }

    if let Some(query) = &options.search {
        let sample = |id: &str, name: &str, icon: &str, words: &[&str]| crate::dock::apps::App {
            id: id.into(),
            name: name.into(),
            exec: vec![id.into()],
            icon: Some(icon.into()),
            wm_class: None,
            keywords: words.iter().map(|w| (*w).to_owned()).collect(),
            installed: None,
        };
        let apps: std::collections::HashMap<String, crate::dock::apps::App> = [
            sample(
                "foot",
                "Terminal",
                "porcelain-terminal",
                &["shell", "prompt"],
            ),
            sample(
                "porcelain-settings",
                "Settings",
                "porcelain-settings",
                &["display"],
            ),
            sample(
                "porcelain-text-editor",
                "Text Editor",
                "porcelain-text-editor",
                &["notes", "txt"],
            ),
        ]
        .into_iter()
        .chain(options.icons.iter().map(|file| {
            let (id, name) = (file.display().to_string(), name_of(file));
            sample(&id, &name, &id, &[])
        }))
        .map(|a| (a.id.clone(), a))
        .collect();
        let listing = crate::dock::search::Listing::new(&apps, query, &Default::default());
        let panel_h = px(listing.height(), scale);
        let laid = crate::dock::search::layout(
            &listing,
            &model.look,
            &model.fits,
            scale,
            panel_h,
            0.,
            size_of,
            |i| if i == 0 { 1. } else { 0. },
            |_| 1.,
        );
        // 6 px above the dock, its left edge 6 px left of the search field's.
        let px0 = x0 + px(crate::dock::view::SEARCH_X - 6., scale);
        let py0 = y0 - px(porcelain_ui::theme::MENU_GAP, scale) - panel_h;
        for p in &laid.placed {
            let painted = p.piece.paint(scale)?;
            cr.set_source_surface(&painted.image, f64::from(px0 + p.x), f64::from(py0 + p.y))?;
            cr.paint_with_alpha(p.alpha.into())?;
        }
    }
    drop(cr);
    image.write_to_png(&mut File::create(path)?)?;
    Ok(())
}
