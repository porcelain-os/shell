//! What the dock shows and where: the launcher button and search field on the left, the
//! pinned apps and then other open apps in the middle, each with a running dot when it has a
//! window. Hover glows around the icon, as everywhere; launching pulses the glow.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use porcelain_ui::canvas::{Canvas, Hit, Hover, Piece, Placed, Size};
use porcelain_ui::motion::GLIDE;
use porcelain_ui::niri;
use porcelain_ui::paint::{self, px};
use porcelain_ui::render::{Gpu, Rect, Target as RenderTarget};
use porcelain_ui::theme::*;

use crate::apps::{self, App, Picture};

/// A tile in the middle of the dock.
#[derive(Debug, Clone, PartialEq)]
pub struct Tile {
    /// A pinned app's desktop id, or `window:<app id>` for an open app that isn't pinned.
    pub key: String,
    pub picture: Picture,
    /// Its windows, most recently reported first.
    pub windows: Vec<u64>,
    /// What starts it, for pinned apps.
    pub exec: Vec<String>,
}

/// Everything the dock shows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Model {
    pub tiles: Vec<Tile>,
    pub look: Look,
    pub logo: PathBuf,
}

/// Builds the tiles: the pinned apps in order, then open apps that aren't pinned, in the
/// order their windows opened.
pub fn tiles(
    pinned: &[String],
    apps: &HashMap<String, App>,
    windows: &[niri::Window],
) -> Vec<Tile> {
    let mut tiles: Vec<Tile> = Vec::new();
    for id in pinned {
        let Some(app) = apps.get(id) else {
            log::debug!("pinned app {id} isn't installed");
            continue;
        };
        tiles.push(Tile {
            key: app.id.clone(),
            picture: apps::picture(app.icon.as_deref()),
            windows: Vec::new(),
            exec: app.exec.clone(),
        });
    }
    for window in windows.iter().rev() {
        let Some(app_id) = window.app_id.as_deref() else {
            continue;
        };
        let owner = apps.values().find(|a| a.owns(app_id));
        let pinned_tile = owner.and_then(|a| tiles.iter_mut().find(|t| t.key == a.id));
        if let Some(tile) = pinned_tile {
            tile.windows.push(window.id);
            continue;
        }
        let key = format!("window:{app_id}");
        match tiles.iter_mut().find(|t| t.key == key) {
            Some(tile) => tile.windows.push(window.id),
            None => tiles.push(Tile {
                key,
                picture: apps::picture(owner.and_then(|a| a.icon.as_deref())),
                windows: vec![window.id],
                exec: owner.map(|a| a.exec.clone()).unwrap_or_default(),
            }),
        }
    }
    // Open apps that aren't pinned keep the order their first window opened in.
    let pinned_count = tiles
        .iter()
        .filter(|t| !t.key.starts_with("window:"))
        .count();
    tiles[pinned_count..].reverse();
    tiles
}

/// What can be clicked on the dock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Target {
    Launcher,
    Search,
    /// A tile, by `tile_id` of its key.
    Tile(u64),
}

/// A tile's id for hover and clicks: stable while its key is.
pub fn tile_id(key: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::hash::DefaultHasher::new();
    key.hash(&mut hasher);
    hasher.finish()
}

pub struct DockLayout {
    pub placed: Vec<Placed>,
    pub hits: Vec<Hit<Target>>,
}

/// Lays out the dock in a `width` x `DOCK_HEIGHT` surface (physical pixels).
pub fn layout(
    model: &Model,
    scale: f64,
    width: i32,
    mut size_of: impl FnMut(&Piece) -> Size,
    glow: impl Fn(Target) -> f32,
) -> DockLayout {
    let palette = &model.look.palette;
    let height = px(f64::from(DOCK_HEIGHT), scale);
    let pad = px(DOCK_PADDING, scale);
    let tile = px(TILE_SIZE, scale);
    let gap = px(TILE_GAP, scale);
    let margin = paint::glow_margin(scale);
    // The tiles: the glass again over the dock's glass, a shade lighter.
    let tile_color = model.look.background;
    let mut placed = Vec::new();
    let mut hits = Vec::new();

    // The dock itself: a rounded glass bar (niri blurs behind it with the same radius), with
    // the faint edge the deck draws around it and its tiles.
    let dock_w = f64::from(width) / scale;
    placed.push(Placed {
        piece: Piece::Shape {
            width: dock_w,
            height: f64::from(DOCK_HEIGHT),
            radius: DOCK_RADIUS,
            color: model.look.background,
            shadow: false,
        },
        x: 0,
        y: 0,
        alpha: 1.,
    });
    placed.push(Placed {
        piece: Piece::Frame {
            width: dock_w,
            height: f64::from(DOCK_HEIGHT),
            radius: DOCK_RADIUS,
            color: palette.line,
        },
        x: 0,
        y: 0,
        alpha: 1.,
    });
    let edge = |w: f64| Piece::Frame {
        width: w,
        height: TILE_SIZE,
        radius: TILE_RADIUS,
        color: palette.line,
    };

    let add_hit = |hits: &mut Vec<Hit<Target>>, target: Target, rect: Rect| {
        hits.push(Hit { target, rect });
    };
    let square = Piece::Shape {
        width: TILE_SIZE,
        height: TILE_SIZE,
        radius: TILE_RADIUS,
        color: tile_color,
        shadow: false,
    };
    let with_glow = |placed: &mut Vec<Placed>, piece: Piece, x: i32, y: i32, strength: f32| {
        if strength > 0. {
            placed.push(Placed {
                piece: piece.glow(palette.glow),
                x: x - margin,
                y: y - margin,
                alpha: strength,
            });
        }
        placed.push(Placed {
            piece,
            x,
            y,
            alpha: 1.,
        });
    };
    let centered = |outer: i32, inner: i32| (outer - inner) / 2;

    // Left: the launcher button with the logo, then the search field. Both open app search.
    let mut x = pad;
    for piece in [square.clone(), edge(TILE_SIZE)] {
        placed.push(Placed {
            piece,
            x,
            y: pad,
            alpha: 1.,
        });
    }
    let logo = Piece::Image {
        path: model.logo.clone(),
        size: LOGO_SIZE,
        // Faint, as in the deck.
        tint: Some(palette.secondary_text.fade(0.6)),
    };
    let logo_px = px(LOGO_SIZE, scale);
    with_glow(
        &mut placed,
        logo,
        x + centered(tile, logo_px),
        pad + centered(tile, logo_px),
        glow(Target::Launcher),
    );
    add_hit(
        &mut hits,
        Target::Launcher,
        Rect {
            x,
            y: pad,
            w: tile,
            h: tile,
        },
    );
    x += tile + gap;

    let search_w = px(SEARCH_WIDTH, scale);
    let field = Piece::Shape {
        width: SEARCH_WIDTH,
        height: TILE_SIZE,
        radius: TILE_RADIUS,
        color: tile_color,
        shadow: false,
    };
    for piece in [field, edge(SEARCH_WIDTH)] {
        placed.push(Placed {
            piece,
            x,
            y: pad,
            alpha: 1.,
        });
    }
    let search_glow = glow(Target::Search);
    // The deck's placeholder: a slash, as in a command line.
    let label = Piece::text("/\u{2026}", SEARCH_FONT_SIZE, palette.secondary_text);
    let s = size_of(&label);
    let text_y = pad
        + match s.digits {
            Some((top, h)) => centered(tile, h) - top,
            None => centered(tile, s.height),
        };
    with_glow(
        &mut placed,
        label,
        x + px(SEARCH_INSET, scale),
        text_y,
        search_glow,
    );
    add_hit(
        &mut hits,
        Target::Search,
        Rect {
            x,
            y: pad,
            w: search_w,
            h: tile,
        },
    );
    let left_end = x + search_w + gap;

    // Middle: the app tiles, centered on the dock (never over the search field).
    let count = model.tiles.len() as i32;
    let row = count * tile + (count - 1).max(0) * gap;
    let mut x = centered(width, row).max(left_end);
    let dot = px(RUNNING_DOT, scale).max(2);
    for t in &model.tiles {
        for piece in [square.clone(), edge(TILE_SIZE)] {
            placed.push(Placed {
                piece,
                x,
                y: pad,
                alpha: 1.,
            });
        }
        let target = Target::Tile(tile_id(&t.key));
        let strength = glow(target);
        let (piece, size) = match &t.picture {
            Picture::Glyph(icon) => (
                Piece::Glyph {
                    icon: *icon,
                    size: TILE_ICON_SIZE,
                    color: palette.text,
                },
                TILE_ICON_SIZE,
            ),
            Picture::Image(path) => (
                Piece::Image {
                    path: path.clone(),
                    size: APP_ICON_SIZE,
                    tint: None,
                },
                APP_ICON_SIZE,
            ),
        };
        let size = px(size, scale);
        with_glow(
            &mut placed,
            piece,
            x + centered(tile, size),
            pad + centered(tile, size),
            strength,
        );
        if !t.windows.is_empty() {
            // Centered in the padding under the tile.
            placed.push(Placed {
                piece: Piece::Shape {
                    width: f64::from(dot) / scale,
                    height: f64::from(dot) / scale,
                    radius: f64::from(dot) / scale / 2.,
                    color: palette.text,
                    shadow: false,
                },
                x: x + centered(tile, dot),
                y: pad + tile + centered(height - pad - tile, dot),
                alpha: 1.,
            });
        }
        add_hit(
            &mut hits,
            target,
            Rect {
                x,
                y: pad,
                w: tile,
                h: tile,
            },
        );
        x += tile + gap;
    }

    DockLayout { placed, hits }
}

/// Launching pulses the icon's glow: in like a hover, then out.
const PULSE_IN: Duration = Duration::from_millis(HOVER_FADE_IN_MS);
const PULSE_OUT: Duration = Duration::from_millis(HOVER_FADE_OUT_MS);

fn pulse_strength(start: Instant, now: Instant) -> f32 {
    let t = now.saturating_duration_since(start);
    if t < PULSE_IN {
        GLIDE.y(t.as_secs_f64() / PULSE_IN.as_secs_f64()) as f32
    } else if t < PULSE_IN + PULSE_OUT {
        1. - GLIDE.y((t - PULSE_IN).as_secs_f64() / PULSE_OUT.as_secs_f64()) as f32
    } else {
        0.
    }
}

/// One output's dock: its textures, hover state and last frame.
#[derive(Default)]
pub struct DockView {
    canvas: Canvas,
    hits: Vec<Hit<Target>>,
    hover: Hover<Target>,
    pulses: HashMap<Target, Instant>,
}

impl DockView {
    pub fn render(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        model: &Model,
        scale: f64,
        before_present: impl FnOnce(bool),
    ) -> anyhow::Result<()> {
        self.canvas.begin(gpu, target, scale)?;
        let now = Instant::now();
        self.hover.prune(now);
        self.pulses
            .retain(|_, start| now.saturating_duration_since(*start) < PULSE_IN + PULSE_OUT);
        let animating = self.animating();
        let (hover, pulses) = (&self.hover, &self.pulses);
        let glow = |t: Target| {
            let pulse = pulses
                .get(&t)
                .map_or(0., |start| pulse_strength(*start, now));
            hover.strength(t, now).max(pulse)
        };
        let canvas = &mut self.canvas;
        let laid = layout(
            model,
            scale,
            target.width,
            |piece| canvas.size_of(gpu, piece),
            glow,
        );
        self.hits = laid.hits;
        // Transparent around the rounded dock.
        self.canvas.present(
            gpu,
            target,
            [0.; 4],
            &laid.placed,
            animating,
            before_present,
        )
    }

    pub fn animating(&self) -> bool {
        let now = Instant::now();
        self.hover.animating(now) || !self.pulses.is_empty()
    }

    pub fn invalidate(&mut self) {
        self.canvas.invalidate();
    }

    pub fn release_textures(&mut self, gpu: &Gpu) {
        self.canvas.release_textures(gpu);
    }

    pub fn target_at(&self, x: f64, y: f64) -> Option<Target> {
        Hit::find(&self.hits, x, y)
    }

    /// The pointer moved; returns whether to redraw.
    pub fn pointer_at(&mut self, x: f64, y: f64) -> bool {
        let target = self.target_at(x, y);
        self.hover.set(target)
    }

    pub fn pointer_left(&mut self) -> bool {
        self.hover.left()
    }

    pub fn press(&mut self) -> bool {
        self.hover.press().is_some()
    }

    /// Returns whether to redraw, and what was clicked.
    pub fn release(&mut self) -> (bool, Option<Target>) {
        self.hover.release()
    }

    /// Pulses a tile's glow (it's launching).
    pub fn pulse(&mut self, target: Target) {
        self.pulses.insert(target, Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use porcelain_ui::paint::Icon;

    fn app(id: &str, exec: &str) -> App {
        App {
            id: id.into(),
            name: id.into(),
            exec: vec![exec.into()],
            icon: None,
            wm_class: None,
        }
    }

    fn window(id: u64, app_id: &str) -> niri::Window {
        niri::Window {
            id,
            app_id: Some(app_id.into()),
            workspace_id: Some(1),
            is_focused: false,
            is_maximized: false,
        }
    }

    #[test]
    fn pinned_first_then_open_apps() {
        let apps: HashMap<_, _> = [app("foot", "foot"), app("org.gnome.TextEditor", "gte")]
            .into_iter()
            .map(|a| (a.id.clone(), a))
            .collect();
        let pinned = vec!["foot".to_owned(), "missing".to_owned()];
        let windows = [
            window(1, "org.gnome.TextEditor"),
            window(2, "foot"),
            window(3, "unknown.App"),
            window(4, "foot"),
        ];
        let tiles = tiles(&pinned, &apps, &windows);
        let keys: Vec<&str> = tiles.iter().map(|t| t.key.as_str()).collect();
        assert_eq!(
            keys,
            ["foot", "window:org.gnome.TextEditor", "window:unknown.App"]
        );
        assert_eq!(tiles[0].windows.len(), 2);
        assert_eq!(tiles[1].exec, ["gte"]);
        assert_eq!(tiles[2].picture, Picture::Glyph(Icon::Square));
    }

    #[test]
    fn a_pulse_rises_and_falls() {
        let start = Instant::now();
        assert_eq!(pulse_strength(start, start), 0.);
        assert!(pulse_strength(start, start + PULSE_IN) > 0.99);
        assert_eq!(pulse_strength(start, start + PULSE_IN + PULSE_OUT), 0.);
    }
}
