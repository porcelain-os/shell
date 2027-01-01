//! `porcelain-shell --preview FILE.png`: draws the bar with sample content into a PNG, over the
//! desktop background, without a compositor. For reviewing the look; the real bar's glass is
//! also blurred by niri.

use std::fs::File;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use cairo::{Context, Format, ImageSurface, LinearGradient};

use crate::bar::control;
use crate::bar::dots::Dots;
use crate::bar::menu::{self, MenuKind};
use crate::bar::sound::{Output, Sound};
use crate::bar::system::{Battery, Network, NetworkDetails, WifiNetwork};
use crate::bar::view::{BarTarget, Model, layout, shown};
use crate::notices::{Face, Incoming, Notice, Notices};
use porcelain_ui::canvas::{Piece, Size};
use porcelain_ui::niri::Workspace;
use porcelain_ui::paint::{Icon, px};
use porcelain_ui::theme::{Appearance, BAR_HEIGHT, Look, MENU_GAP, MENU_WIDTH};

pub struct Options {
    pub dark: bool,
    pub reduce_transparency: bool,
    pub scale: f64,
    pub width: u32,
    /// Show the hover glow on the second workspace (and a menu's second row).
    pub hover: bool,
    /// Show this menu open under its icon.
    pub menu: Option<MenuKind>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            dark: false,
            reduce_transparency: false,
            scale: 1.,
            width: 1920,
            hover: false,
            menu: None,
        }
    }
}

const WALLPAPER: &str = "/usr/share/backgrounds/porcelain/porcelain-light.png";

/// `--preview FILE.png [options]`: parses the options and writes the PNG.
pub fn main(mut args: impl Iterator<Item = String>) -> anyhow::Result<()> {
    use anyhow::Context as _;

    let path = args
        .next()
        .context("usage: porcelain-shell --preview FILE.png [--dark] [--reduce-transparency] [--scale N] [--width N] [--hover] [--menu network|sound|battery|notifications|control]")?;
    let mut options = Options::default();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--dark" => options.dark = true,
            "--reduce-transparency" => options.reduce_transparency = true,
            "--scale" => options.scale = args.next().context("--scale needs a number")?.parse()?,
            "--width" => options.width = args.next().context("--width needs a number")?.parse()?,
            "--hover" => options.hover = true,
            "--menu" => {
                options.menu = Some(match args.next().as_deref() {
                    Some("network") => menu::MenuKind::Network,
                    Some("sound") => menu::MenuKind::Sound,
                    Some("battery") => menu::MenuKind::Battery,
                    Some("notifications") => menu::MenuKind::Notifications,
                    Some("control") => menu::MenuKind::Control,
                    _ => anyhow::bail!(
                        "--menu needs network, sound, battery, notifications or control"
                    ),
                })
            }
            other => anyhow::bail!("unknown option {other}"),
        }
    }
    write(&path, &options)
}

pub fn write(path: &str, options: &Options) -> anyhow::Result<()> {
    let ws = |id, active| Workspace {
        id,
        idx: id as u8,
        output: None,
        is_active: active,
        is_focused: active,
    };
    let appearance = Appearance {
        dark_mode: options.dark,
        reduce_transparency: options.reduce_transparency,
        reduce_motion: false,
        accent: None,
    };
    let model = Model {
        controls: porcelain_ui::config::ControlCenter::default().controls(),
        night_light: false,
        date: "Tue 8 Dec".into(),
        time: "13:41".into(),
        workspaces: vec![ws(1, true), ws(2, false), ws(3, false), ws(4, false)],
        occupied: vec![1, 2, 3],
        notices: sample_notices(),
        news: true,
        network: Network::Wifi,
        network_details: Some(sample_networks()),
        sound: Some(Sound {
            volume: 0.62,
            muted: false,
        }),
        outputs: vec![
            Output {
                name: "speakers".into(),
                label: "Speakers".into(),
                active: true,
            },
            Output {
                name: "headphones".into(),
                label: "Headphones".into(),
                active: false,
            },
        ],
        battery: Some(Battery {
            percent: 42.,
            charging: false,
            full: false,
            seconds_left: Some(7800),
        }),
        brightness: Some(0.8),
        appearance,
        look: Look::of(appearance),
    };

    let scale = options.scale;
    let width = px(f64::from(options.width), scale);
    let bar_height = px(f64::from(BAR_HEIGHT), scale);
    let size_of = |piece: &Piece| {
        let painted = piece.paint(scale).expect("draw");
        Size {
            width: painted.image.width(),
            height: painted.image.height(),
            digits: painted.digits,
        }
    };
    let hover = options.hover;
    let menu = options.menu.map(|kind| match kind {
        MenuKind::Control => {
            let (placed, height) = control::preview(&model, scale, size_of, hover);
            (placed, (px(MENU_WIDTH, scale), height))
        }
        _ => menu::preview(kind, &model, scale, size_of, hover.then_some(4)),
    });
    // The bar and a strip of desktop under it (and the menu).
    let height = match &menu {
        Some((_, (_, h))) => bar_height + px(MENU_GAP, scale) + h + bar_height,
        None => bar_height * 3,
    };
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

    let background = model.appearance.background();
    cr.set_source_rgba(
        background.r.into(),
        background.g.into(),
        background.b.into(),
        background.a.into(),
    );
    cr.rectangle(0., 0., f64::from(width), f64::from(bar_height));
    cr.fill()?;

    let open = options.menu;
    let now = std::time::Instant::now();
    let mut dots = Dots::default();
    let (visible, spare) = shown(&model, None);
    dots.sync(&visible, spare, false, now);
    let frame = dots.frame(now);
    let laid = layout(
        &model,
        scale,
        width,
        &frame,
        size_of,
        |target| match target {
            BarTarget::Workspace(2) if hover => 1.,
            BarTarget::Menu(kind) if Some(kind) == open => 1.,
            _ => 0.,
        },
    );
    for p in &laid.placed {
        let painted = p.piece.paint(scale)?;
        cr.set_source_surface(&painted.image, f64::from(p.x), f64::from(p.y))?;
        cr.paint_with_alpha(p.alpha.into())?;
    }
    if let Some(liquid) = &laid.liquid {
        let image = liquid.paint()?;
        cr.set_source_surface(&image, liquid.rect.x.into(), liquid.rect.y.into())?;
        cr.paint()?;
    }
    if let (Some((placed, (menu_width, _))), Some(kind)) = (menu, open) {
        // Hung under its icon, its right edge at the icon's, as the compositor places it.
        let anchor = laid
            .anchors
            .iter()
            .find(|(k, _)| *k == kind)
            .map(|(_, r)| *r)
            .expect("the icon is on the bar");
        let x = f64::from(anchor.x + anchor.w - menu_width);
        let y = f64::from(bar_height + px(MENU_GAP, scale));
        for p in placed {
            let painted = p.piece.paint(scale)?;
            cr.set_source_surface(&painted.image, x + f64::from(p.x), y + f64::from(p.y))?;
            cr.paint_with_alpha(p.alpha.into())?;
        }
    }
    drop(cr);

    image.write_to_png(&mut File::create(path)?)?;
    Ok(())
}

fn sample_notices() -> Vec<Rc<Notice>> {
    let mut notices = Notices::default();
    for (minutes, title, text) in [
        (190, "Backup finished", "412 files"),
        (
            4,
            "Ada Lovelace",
            "Are we still on for lunch? I found a place near the river.",
        ),
        (0, "Download finished", "holiday-pictures.zip"),
    ] {
        let incoming = Incoming {
            title: title.into(),
            text: text.into(),
            ..Incoming::default()
        };
        let at = SystemTime::now() - Duration::from_secs(minutes * 60);
        notices.add(incoming, None, Face::Sign(Icon::Bell), at);
    }
    notices.listed()
}

fn sample_networks() -> NetworkDetails {
    let net = |ssid: &str, strength, secured, connected| WifiNetwork {
        ssid: ssid.into(),
        strength,
        secured,
        connected,
        known: connected,
    };
    NetworkDetails {
        wifi_device: true,
        wifi_enabled: true,
        networks: vec![
            net("Home", 80, true, true),
            net("Office", 60, true, false),
            net("Café guest", 40, false, false),
        ],
        ethernet_device: true,
        ethernet_connected: false,
    }
}
