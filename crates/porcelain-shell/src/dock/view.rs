//! What the dock shows and where: a compact glass bar centered at the bottom, as wide as what it
//! holds. The launcher button and the search field, a thin line, then the pinned apps and other
//! open apps, each icon on a small tile of glass and a running dot under it when it has a window.
//! Icons grow in and narrow away as apps open and close, and the dock widens and narrows with
//! them. Hover glows around the tile's edge; launching pulses the glow. A tile can be dragged to
//! another place; the others make room for it.

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use porcelain_ui::canvas::{Canvas, Hit, Hover, Piece, Placed, Size};
use porcelain_ui::motion::{GLIDE, Tween};
use porcelain_ui::niri;
use porcelain_ui::paint::{self, Icon, TextStyle, px};
use porcelain_ui::render::{Gpu, Rect, Target as RenderTarget};
use porcelain_ui::theme::*;

use crate::dock::apps::{self, App, Picture};
use crate::dock::tile::{self, Fits, Place};

/// The app id of the window that opens and saves files, in porcelain-files.
const FILE_WINDOW: &str = "porcelain-file-window";
/// Installs and uninstalls apps. A part of Files, but nothing that people start by itself.
const INSTALL_WINDOW: &str = "porcelain-install";

/// A tile in the middle of the dock.
#[derive(Debug, Clone, PartialEq)]
pub struct Tile {
    /// A pinned app's desktop id, or `window:<app id>` for an open app that isn't pinned.
    pub key: String,
    /// The app's name (its desktop entry's Name), for the label over its icon.
    pub name: String,
    pub picture: Picture,
    /// Its windows, most recently reported first.
    pub windows: Vec<u64>,
    /// What starts it, for pinned apps.
    pub exec: Vec<String>,
    /// The desktop id it is pinned by, or would be. An unknown app has none and can't be moved.
    pub id: Option<String>,
    /// Which one it is of those that people installed: see `App::installed`.
    pub installed: Option<String>,
    /// It runs, without a window.
    pub in_background: bool,
}

impl Tile {
    fn is_pinned(&self) -> bool {
        !self.key.starts_with("window:")
    }

    /// An app that isn't in the dock.
    pub fn closed(app: &App) -> Self {
        Self {
            key: app.id.clone(),
            name: app.name.clone(),
            picture: apps::picture(app.icon.as_deref()),
            windows: Vec::new(),
            exec: app.exec.clone(),
            id: Some(app.id.clone()),
            installed: app.installed.clone(),
            in_background: false,
        }
    }

    /// The same app: an open one that was just pinned keeps its windows.
    fn is(&self, other: &Self) -> bool {
        self.key == other.key || self.windows.iter().any(|w| other.windows.contains(w))
    }
}

/// Everything the dock shows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Model {
    pub tiles: Vec<Tile>,
    pub look: Look,
    /// How other apps' icons sit on their tiles.
    pub fits: Rc<Fits>,
    pub logo: PathBuf,
    pub reduce_motion: bool,
    /// What's typed in the search field while search is open.
    pub query: Option<String>,
    /// The caret shows (it blinks while the field has the keyboard).
    pub caret: bool,
}

/// Builds the tiles: the pinned apps in order, then open apps that aren't pinned, in the
/// order their windows opened.
pub fn tiles(
    pinned: &[String],
    apps: &HashMap<String, App>,
    windows: &[niri::Window],
    running: &[String],
) -> Vec<Tile> {
    let mut tiles: Vec<Tile> = Vec::new();
    for id in pinned {
        let Some(app) = apps.get(id) else {
            log::debug!("pinned app {id} isn't installed");
            continue;
        };
        tiles.push(Tile::closed(app));
    }
    for window in windows.iter().rev() {
        let Some(app_id) = window.app_id.as_deref() else {
            continue;
        };
        // It belongs to the program that opens or saves a file.
        if app_id == FILE_WINDOW {
            continue;
        }
        let owner = apps.values().find(|a| a.owns(app_id));
        let pinned_tile = owner.and_then(|a| tiles.iter_mut().find(|t| t.key == a.id));
        if let Some(tile) = pinned_tile {
            tile.windows.push(window.id);
            continue;
        }
        let key = format!("window:{app_id}");
        let (name, icon) = match owner {
            Some(app) => (app.name.clone(), app.icon.as_deref()),
            None if app_id == INSTALL_WINDOW => ("Apps".to_owned(), Some("porcelain-files")),
            None => (app_id.to_owned(), None),
        };
        match tiles.iter_mut().find(|t| t.key == key) {
            Some(tile) => tile.windows.push(window.id),
            None => tiles.push(Tile {
                key,
                name,
                picture: apps::picture(icon),
                windows: vec![window.id],
                exec: owner.map(|a| a.exec.clone()).unwrap_or_default(),
                id: owner.map(|a| a.id.clone()),
                installed: owner.and_then(|a| a.installed.clone()),
                in_background: false,
            }),
        }
    }
    for one in running {
        let is_it = |installed: &Option<String>| installed.as_ref() == Some(one);
        let (mut open, mut any) = (false, false);
        for tile in tiles.iter_mut().filter(|t| is_it(&t.installed)) {
            (open, any) = (open || !tile.windows.is_empty(), true);
        }
        if open {
            continue;
        }
        if any {
            let mine = tiles.iter_mut().filter(|t| is_it(&t.installed));
            mine.for_each(|tile| tile.in_background = true);
            continue;
        }
        // Without a place in the dock nobody could close it. Of several entries, the plainest.
        let mine = apps.values().filter(|a| is_it(&a.installed));
        if let Some(app) = mine.min_by_key(|a| (a.id.len(), &a.id)) {
            tiles.push(Tile {
                key: format!("window:{}", app.wm_class.as_ref().unwrap_or(&app.id)),
                in_background: true,
                ..Tile::closed(app)
            });
        }
    }
    // Open apps that aren't pinned keep the order their first window opened in.
    let pinned_count = pinned_count(&tiles);
    tiles[pinned_count..].reverse();
    tiles
}

fn pinned_count(tiles: &[Tile]) -> usize {
    tiles.iter().filter(|t| t.is_pinned()).count()
}

/// Where a tile may go that is dragged to the place `to`: a pinned one stays among those. Another
/// one gets pinned there, or goes back to where it was.
fn place_for(tiles: &[Tile], from: usize, to: usize) -> usize {
    let pinned = pinned_count(tiles);
    if tiles[from].is_pinned() {
        to.min(pinned.saturating_sub(1))
    } else if to < pinned {
        to
    } else {
        from
    }
}

/// The pinned apps once the tile `from` is at `to`. Pinned apps that aren't installed have no tile
/// and stay behind the one they were behind.
fn pinned_after(pinned: &[String], tiles: &[Tile], from: usize, to: usize) -> Vec<String> {
    if from == to {
        return pinned.to_vec();
    }
    let mut tiles: Vec<&Tile> = tiles.iter().collect();
    let moved = tiles.remove(from);
    tiles.insert(to, moved);
    let mut after: Vec<String> = tiles
        .into_iter()
        .filter(|t| t.is_pinned() || t.key == moved.key)
        .filter_map(|t| t.id.clone())
        .collect();
    let mut before = None;
    for id in pinned {
        if !after.contains(id) {
            let place = before.and_then(|before| after.iter().position(|a| a == before));
            after.insert(place.map_or(0, |i| i + 1), id.clone());
        }
        before = Some(id);
    }
    after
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

/// A tile as drawn: how far it has grown in (0 to 1; it narrows away to 0 when its app goes).
#[derive(Debug, Clone)]
pub struct Shown {
    pub tile: Tile,
    pub grow: f64,
    /// How far it is from its place (logical pixels): dragged, or on the way there.
    pub off: f64,
    /// It is dragged, over the others.
    pub lifted: bool,
}

/// Where the search field starts, from the dock's left edge (logical pixels).
pub const SEARCH_X: f64 = DOCK_PADDING + TILE_SIZE + DOCK_GAP;

/// Where the apps start, after the thin line.
fn apps_x(search_width: f64) -> f64 {
    SEARCH_X + search_width + DOCK_GAP + DOCK_GAP + 1. + DOCK_GAP
}

/// The dock's width in logical pixels, for what it shows: it hugs its contents.
pub fn width(tiles: &[Shown], search_width: f64) -> f64 {
    let apps: f64 = tiles.iter().map(|t| TILE_SIZE * t.grow).sum();
    let separator = if tiles.is_empty() {
        0.
    } else {
        DOCK_GAP + 1. + DOCK_GAP
    };
    SEARCH_X + search_width + DOCK_GAP + separator + apps + DOCK_PADDING
}

/// Lays out the dock in a `width` x `DOCK_HEIGHT` surface (physical pixels).
pub fn layout(
    model: &Model,
    tiles: &[Shown],
    search_width: f64,
    scale: f64,
    width: i32,
    mut size_of: impl FnMut(&Piece) -> Size,
    glow: impl Fn(Target) -> f32,
) -> DockLayout {
    let palette = &model.look.palette;
    let height = px(f64::from(DOCK_HEIGHT), scale);
    let slot = px(TILE_SIZE, scale);
    let margin = paint::glow_margin(scale);
    let at = |x: f64| (x * scale).round() as i32;
    let mut placed = Vec::new();
    let mut hits = Vec::new();

    // The dock itself: a rounded glass bar (niri blurs behind it with the same radius), with
    // the faint edge the deck draws around it.
    let dock_w = f64::from(width) / scale;
    for piece in [
        Piece::Shape {
            width: dock_w,
            height: f64::from(DOCK_HEIGHT),
            radius: DOCK_RADIUS,
            color: model.look.background,
            shadow: false,
        },
        Piece::Frame {
            width: dock_w,
            height: f64::from(DOCK_HEIGHT),
            radius: DOCK_RADIUS,
            color: palette.line,
        },
    ] {
        placed.push(Placed {
            piece,
            x: 0,
            y: 0,
            alpha: 1.,
        });
    }

    let with_glow =
        |placed: &mut Vec<Placed>, piece: Piece, x: i32, y: i32, strength: f32, alpha: f32| {
            if strength > 0. {
                placed.push(Placed {
                    piece: piece.glow(palette.glow),
                    x: x - margin,
                    y: y - margin,
                    alpha: strength * alpha,
                });
            }
            placed.push(Placed { piece, x, y, alpha });
        };
    let centered = |outer: i32, inner: i32| (outer - inner) / 2;
    let slot_y = centered(height, slot);

    // The launcher button: the logo, faint, with no box. It opens app search.
    let mut x = DOCK_PADDING;
    let logo = Piece::Image {
        path: model.logo.clone(),
        size: LOGO_SIZE,
        tint: Some(palette.secondary_text.fade(0.6)),
    };
    let logo_px = px(LOGO_SIZE, scale);
    with_glow(
        &mut placed,
        logo,
        at(x) + centered(slot, logo_px),
        slot_y + centered(slot, logo_px),
        glow(Target::Launcher),
        1.,
    );
    hits.push(Hit {
        target: Target::Launcher,
        rect: Rect {
            x: at(x),
            y: slot_y,
            w: slot,
            h: slot,
        },
    });
    x += TILE_SIZE + DOCK_GAP;

    // The search field: a magnifier and "Search", or what's typed and the caret.
    let field_h = px(SEARCH_HEIGHT, scale);
    let field_y = centered(height, field_h);
    placed.push(Placed {
        piece: Piece::Shape {
            width: search_width,
            height: SEARCH_HEIGHT,
            radius: FIELD_RADIUS,
            color: model.look.field(),
            shadow: false,
        },
        x: at(x),
        y: field_y,
        alpha: 1.,
    });
    let search_glow = glow(Target::Search);
    let icon_px = px(SEARCH_ICON_SIZE, scale);
    with_glow(
        &mut placed,
        Piece::Glyph {
            icon: Icon::Search,
            size: SEARCH_ICON_SIZE,
            color: palette.secondary_text,
        },
        at(x + SEARCH_INSET),
        field_y + centered(field_h, icon_px),
        search_glow,
        1.,
    );
    let text_x = at(x + SEARCH_INSET + SEARCH_ICON_SIZE + SEARCH_ICON_GAP);
    let typed = model.query.as_deref().filter(|q| !q.is_empty());
    let room = search_width - SEARCH_INSET * 2. - SEARCH_ICON_SIZE - SEARCH_ICON_GAP;
    let label = match typed {
        Some(query) => Piece::Text {
            text: query.into(),
            size: SEARCH_FONT_SIZE,
            color: palette.text,
            style: TextStyle {
                max_width: Some(room),
                ..TextStyle::default()
            },
        },
        None => Piece::text("Search", SEARCH_FONT_SIZE, palette.secondary_text.fade(0.8)),
    };
    let s = size_of(&label);
    let text_y = field_y + centered(field_h, s.height);
    with_glow(
        &mut placed,
        label,
        text_x,
        text_y,
        if model.query.is_some() {
            0.
        } else {
            search_glow
        },
        1.,
    );
    if model.query.is_some() && model.caret {
        // The caret: after what's typed, or before the placeholder.
        let caret_x = if typed.is_some() {
            text_x + s.width
        } else {
            text_x
        };
        let caret_h = px(CARET_HEIGHT, scale);
        placed.push(Placed {
            piece: Piece::Shape {
                width: 1. / scale.max(1.),
                height: CARET_HEIGHT,
                radius: 0.,
                color: palette.accent,
                shadow: false,
            },
            x: caret_x,
            y: field_y + centered(field_h, caret_h),
            alpha: 1.,
        });
    }
    hits.push(Hit {
        target: Target::Search,
        rect: Rect {
            x: at(x),
            y: field_y,
            w: px(search_width, scale),
            h: field_h,
        },
    });
    x += search_width + DOCK_GAP;

    if tiles.is_empty() {
        return DockLayout { placed, hits };
    }

    // A thin line, then the apps.
    x += DOCK_GAP;
    let line_h = px(DOCK_SEPARATOR_HEIGHT, scale);
    placed.push(Placed {
        piece: Piece::Shape {
            width: 1. / scale.max(1.),
            height: DOCK_SEPARATOR_HEIGHT,
            radius: 0.,
            color: palette.line,
            shadow: false,
        },
        x: at(x),
        y: centered(height, line_h),
        alpha: 1.,
    });
    x += 1. + DOCK_GAP;

    let dot = px(RUNNING_DOT, scale).max(2);
    let mut places: Vec<(f64, &Shown)> = Vec::with_capacity(tiles.len());
    for shown in tiles {
        places.push((x + shown.off, shown));
        x += TILE_SIZE * shown.grow;
    }
    places.sort_by_key(|(_, shown)| shown.lifted);
    for (x, shown) in places {
        let t = &shown.tile;
        let w = TILE_SIZE * shown.grow;
        let alpha = seen(shown.grow);
        let target = Target::Tile(tile_id(&t.key));
        // Centered in its (growing) slot.
        let center = x + w / 2.;
        let side = px(APP_TILE.side, scale);
        let place = Place {
            x: at(center) - side / 2,
            y: centered(height, side),
            glow: glow(target),
            alpha,
        };
        tile::put(
            &mut placed,
            &t.picture,
            APP_TILE,
            &model.look,
            &model.fits,
            scale,
            place,
        );
        if !t.windows.is_empty() || t.in_background {
            let alpha = if t.windows.is_empty() {
                // As quiet as the dot of a desktop that isn't shown.
                alpha * token::workspaces::INACTIVE_DOT as f32
            } else {
                alpha
            };
            placed.push(Placed {
                piece: Piece::Shape {
                    width: f64::from(dot) / scale,
                    height: f64::from(dot) / scale,
                    radius: f64::from(dot) / scale / 2.,
                    color: palette.text,
                    shadow: false,
                },
                x: at(center) - dot / 2,
                y: height - px(RUNNING_DOT_BOTTOM, scale) - dot,
                alpha,
            });
        }
        if shown.grow > 0.5 {
            hits.push(Hit {
                target,
                rect: Rect {
                    x: at(x),
                    y: slot_y,
                    w: at(x + w) - at(x),
                    h: slot,
                },
            });
        }
    }

    DockLayout { placed, hits }
}

/// The name label over an icon the pointer rests on: a small glass pill above the dock.
pub const LABEL_HEIGHT: f64 = token::dock::LABEL_HEIGHT;
pub const LABEL_PADDING: f64 = token::dock::LABEL_PADDING;
pub const LABEL_FONT_SIZE: f64 = token::font::SMALL;
/// Above the dock's top edge.
pub const LABEL_GAP: f64 = token::dock::LABEL_GAP;
/// How long the pointer rests on an icon before its name shows.
pub const LABEL_DELAY_MS: u64 = token::dock::LABEL_DELAY_MS as u64;

/// The label's text piece.
pub fn label_text(name: &str, look: &Look) -> Piece {
    Piece::text(name, LABEL_FONT_SIZE, look.palette.text)
}

/// The label's width in logical pixels, for its text's measured width (physical).
pub fn label_width(text_width: i32, scale: f64) -> u32 {
    (f64::from(text_width) / scale + 2. * LABEL_PADDING).ceil() as u32
}

/// Lays out the label in a `width` x `height` surface (physical pixels).
pub fn label_layout(
    name: &str,
    look: &Look,
    scale: f64,
    width: i32,
    height: i32,
    mut size_of: impl FnMut(&Piece) -> Size,
) -> Vec<Placed> {
    let text = label_text(name, look);
    let s = size_of(&text);
    let y = match s.digits {
        Some((top, h)) if h > 0 => (height - h) / 2 - top,
        _ => (height - s.height) / 2,
    };
    vec![
        Placed {
            piece: Piece::Shape {
                width: f64::from(width) / scale,
                height: f64::from(height) / scale,
                // The deck's menu corners: niri blurs the dock's popups with them.
                radius: MENU_RADIUS,
                color: look.window,
                shadow: false,
            },
            x: 0,
            y: 0,
            alpha: 1.,
        },
        Placed {
            piece: text,
            x: (width - s.width) / 2,
            y,
            alpha: 1.,
        },
    ]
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
pub struct DockView {
    canvas: Canvas,
    hits: Vec<Hit<Target>>,
    hover: Hover<Target>,
    pulses: HashMap<Target, Instant>,
    /// The tiles on show, with how far each has grown in; ones whose app went narrow away.
    tiles: Vec<(Tile, Tween)>,
    started: bool,
    /// The search field's width: wider while search is open.
    search_width: Tween,
    /// What the pointer is over.
    under: Option<Target>,
    held: Option<Held>,
    /// Tiles on the way to their place, by `tile_id`: how far they still are from it.
    slides: HashMap<u64, Tween>,
}

/// A tile that the mouse button is held on.
struct Held {
    key: String,
    /// Where on the tile, and where on the dock that was (logical pixels).
    at: f64,
    start: f64,
    /// Where the pointer is now.
    x: f64,
    /// It moved far enough to be dragged, to this place among the tiles.
    to: Option<usize>,
}

/// How far a tile's place has opened when the tile starts to fade in.
const GROWN: f64 = 0.6; // not a design value

/// How much of a tile can be seen while its place opens. Only once there is nearly room for it:
/// before that it would lie over the ones next to it.
fn seen(grow: f64) -> f32 {
    ((grow - GROWN) / (1. - GROWN)).max(0.) as f32
}

/// How far the pointer moves before a click becomes a drag (logical pixels).
const DRAG_AFTER: f64 = 6.; // not a design value

impl Default for DockView {
    fn default() -> Self {
        Self {
            canvas: Canvas::default(),
            hits: Vec::new(),
            hover: Hover::default(),
            pulses: HashMap::new(),
            tiles: Vec::new(),
            started: false,
            search_width: Tween::at(SEARCH_WIDTH),
            under: None,
            held: None,
            slides: HashMap::new(),
        }
    }
}

impl DockView {
    /// Follows the model's tiles: new ones grow in, gone ones narrow away, in place.
    fn sync(&mut self, tiles: &[Tile], reduce_motion: bool, now: Instant) {
        let ms = if reduce_motion { 0 } else { TILE_GROW_MS };
        let mut next: Vec<(Tile, Tween)> = Vec::with_capacity(tiles.len());
        for t in tiles {
            let grow = match self.tiles.iter().find(|(old, _)| old.is(t)) {
                Some((_, grow)) => {
                    let mut grow = *grow;
                    if grow.target() != 1. {
                        grow.set(1., ms, GLIDE, now);
                    }
                    grow
                }
                None if self.started => {
                    let mut grow = Tween::at(0.);
                    grow.set(1., ms, GLIDE, now);
                    grow
                }
                None => Tween::at(1.),
            };
            next.push((t.clone(), grow));
        }
        if let Some(held) = &self.held {
            match next.iter().position(|(t, _)| t.key == held.key) {
                Some(from) => {
                    if let Some(to) = held.to {
                        let tile = next.remove(from);
                        next.insert(to.min(next.len()), tile);
                    }
                }
                // Its app closed.
                None => self.held = None,
            }
        }
        // Gone apps keep their place while they narrow away.
        for (i, (old, grow)) in self.tiles.iter().enumerate() {
            if tiles.iter().any(|t| t.is(old)) {
                continue;
            }
            let mut grow = *grow;
            if grow.target() != 0. {
                grow.set(0., ms, GLIDE, now);
            }
            if !grow.done(now) {
                next.insert(i.min(next.len()), (old.clone(), grow));
            }
        }
        self.tiles = next;
        self.started = true;
    }

    /// The tiles as they are at `now`.
    fn shown(&self, now: Instant) -> Vec<Shown> {
        let mut x = 0.;
        let lifted = self.lifted(now);
        self.tiles
            .iter()
            .map(|(tile, grow)| {
                let grow = grow.value(now).clamp(0., 1.);
                let held = lifted.filter(|(key, _)| *key == tile.key);
                let slide = self.slides.get(&tile_id(&tile.key));
                let off = match held {
                    Some((_, at)) => at - x,
                    None => slide.map_or(0., |slide| slide.value(now)),
                };
                x += TILE_SIZE * grow;
                Shown {
                    tile: tile.clone(),
                    grow,
                    off,
                    lifted: held.is_some(),
                }
            })
            .collect()
    }

    /// The dragged tile's key and where it is, from where the apps start. It stays among them.
    fn lifted(&self, now: Instant) -> Option<(&str, f64)> {
        let held = self.held.as_ref().filter(|held| held.to.is_some())?;
        let last = TILE_SIZE * self.tiles.len().saturating_sub(1) as f64;
        let x = held.x - held.at - apps_x(self.search_width.value(now));
        Some((&held.key, x.clamp(0., last)))
    }

    /// The button went down on this tile, at `x` (logical pixels).
    pub fn hold(&mut self, target: Target, x: f64, now: Instant) {
        let index = self
            .tiles
            .iter()
            .position(|(t, _)| Target::Tile(tile_id(&t.key)) == target && t.id.is_some());
        self.held = index.map(|i| {
            let before = self.tiles[..i].iter();
            let before: f64 = before.map(|(_, g)| TILE_SIZE * g.value(now)).sum();
            Held {
                key: self.tiles[i].0.key.clone(),
                at: x - apps_x(self.search_width.value(now)) - before,
                start: x,
                x,
                to: None,
            }
        });
    }

    /// The pointer moved with the button held. Returns whether a tile is dragged.
    pub fn drag(&mut self, model: &Model, x: f64, now: Instant) -> bool {
        let Some(held) = &mut self.held else {
            return false;
        };
        held.x = x;
        let Some(from) = model.tiles.iter().position(|t| t.key == held.key) else {
            return false;
        };
        if held.to.is_none() && (x - held.start).abs() < DRAG_AFTER {
            return false;
        }
        let was = held.to.unwrap_or(from);
        held.to = Some(was);
        let key = held.key.clone();
        let at = self.lifted(now).map_or(0., |(_, at)| at);
        let last = model.tiles.len().saturating_sub(1);
        let to = ((at / TILE_SIZE).round() as usize).min(last);
        let to = place_for(&model.tiles, from, to);
        if to != was {
            // The ones that it passed move over by one place, from where they are now.
            let mut order: Vec<&str> = model.tiles.iter().map(|t| t.key.as_str()).collect();
            order.remove(from);
            order.insert(was, &key);
            let passed = if to > was { was + 1..=to } else { to..=was - 1 };
            let by = if to > was { TILE_SIZE } else { -TILE_SIZE };
            for key in &order[passed] {
                self.slide(tile_id(key), by, model.reduce_motion, now);
            }
            if let Some(held) = &mut self.held {
                held.to = Some(to);
            }
        }
        true
    }

    fn slide(&mut self, id: u64, from: f64, reduce_motion: bool, now: Instant) {
        let ms = if reduce_motion { 0 } else { TILE_GROW_MS };
        let off = self.slides.get(&id).map_or(0., |slide| slide.value(now));
        let mut slide = Tween::at(off + from);
        slide.set(0., ms, GLIDE, now);
        self.slides.insert(id, slide);
    }

    pub fn is_dragging(&self) -> bool {
        self.held.as_ref().is_some_and(|held| held.to.is_some())
    }

    /// The button went up. If a tile was dragged: the pinned apps, in their new order.
    pub fn let_go(
        &mut self,
        model: &Model,
        pinned: &[String],
        now: Instant,
    ) -> Option<Vec<String>> {
        let shown = self.shown(now).into_iter().find(|shown| shown.lifted);
        let held = self.held.take()?;
        let (to, shown) = (held.to?, shown?);
        let from = model.tiles.iter().position(|t| t.key == held.key)?;
        let after = pinned_after(pinned, &model.tiles, from, to);
        // An open app that gets pinned has another key from now on.
        let tile = &model.tiles[from];
        let key = match &tile.id {
            Some(id) if from != to => id,
            _ => &tile.key,
        };
        self.slides.remove(&tile_id(key));
        self.slide(tile_id(key), shown.off, model.reduce_motion, now);
        Some(after)
    }

    /// The width (logical pixels) the dock needs now, following the model first.
    pub fn width(&mut self, model: &Model, now: Instant) -> f64 {
        self.sync(&model.tiles, model.reduce_motion, now);
        let field = if model.query.is_some() {
            SEARCH_WIDTH_FOCUSED
        } else {
            SEARCH_WIDTH
        };
        if self.search_width.target() != field {
            let ms = if model.reduce_motion {
                0
            } else {
                SEARCH_RESIZE_MS
            };
            self.search_width.set(field, ms, GLIDE, now);
        }
        width(&self.shown(now), self.search_width.value(now))
    }
}

impl DockView {
    /// Draws and presents a frame. Call [`DockView::width`] first, with the same `now`.
    pub fn render(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        model: &Model,
        scale: f64,
        now: Instant,
        before_present: impl FnOnce(bool),
    ) -> anyhow::Result<()> {
        self.canvas.begin(gpu, target, scale)?;
        self.hover.prune(now);
        self.pulses
            .retain(|_, start| now.saturating_duration_since(*start) < PULSE_IN + PULSE_OUT);
        self.slides.retain(|_, slide| !slide.done(now));
        let animating = self.animating();
        let (hover, pulses) = (&self.hover, &self.pulses);
        let glow = |t: Target| {
            let pulse = pulses
                .get(&t)
                .map_or(0., |start| pulse_strength(*start, now));
            hover.strength(t, now).max(pulse)
        };
        let shown = self.shown(now);
        let search_width = self.search_width.value(now);
        let canvas = &mut self.canvas;
        let laid = layout(
            model,
            &shown,
            search_width,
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
            None,
            animating,
            before_present,
        )
    }

    pub fn animating(&self) -> bool {
        let now = Instant::now();
        self.hover.animating(now)
            || !self.pulses.is_empty()
            || !self.slides.is_empty()
            || self.tiles.iter().any(|(_, grow)| !grow.done(now))
            || !self.search_width.done(now)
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
        self.under = target;
        self.hover.set(target)
    }

    pub fn pointer_left(&mut self) -> bool {
        self.under = None;
        let dragged = self.held.take().is_some_and(|held| held.to.is_some());
        self.hover.left() || dragged
    }

    /// The tile under the pointer and its box (physical pixels), for its name label.
    /// Where something is, in physical pixels.
    pub fn place_of(&self, target: Target) -> Option<Rect> {
        let mut hits = self.hits.iter();
        hits.find(|hit| hit.target == target).map(|hit| hit.rect)
    }

    pub fn tile_under(&self) -> Option<(u64, Rect)> {
        let Some(target @ Target::Tile(id)) = self.under else {
            return None;
        };
        self.hits
            .iter()
            .find(|h| h.target == target)
            .map(|h| (id, h.rect))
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

    fn app(id: &str, exec: &str) -> App {
        App {
            id: id.into(),
            name: id.into(),
            exec: vec![exec.into()],
            icon: None,
            wm_class: None,
            keywords: Vec::new(),
            installed: None,
        }
    }

    fn window(id: u64, app_id: &str) -> niri::Window {
        niri::Window {
            id,
            app_id: Some(app_id.into()),
            workspace_id: Some(1),
            is_focused: false,
            is_maximized: false,
            is_fullscreen: false,
        }
    }

    #[test]
    fn pinned_first_then_open_apps() {
        let apps: HashMap<_, _> = [app("foot", "foot"), app("porcelain-text-editor", "gte")]
            .into_iter()
            .map(|a| (a.id.clone(), a))
            .collect();
        let pinned = vec!["foot".to_owned(), "missing".to_owned()];
        let windows = [
            window(1, "porcelain-text-editor"),
            window(2, "foot"),
            window(3, "unknown.App"),
            window(4, "foot"),
            window(5, FILE_WINDOW),
        ];
        let tiles = tiles(&pinned, &apps, &windows, &[]);
        let keys: Vec<&str> = tiles.iter().map(|t| t.key.as_str()).collect();
        assert_eq!(
            keys,
            ["foot", "window:porcelain-text-editor", "window:unknown.App"]
        );
        assert_eq!(tiles[0].windows.len(), 2);
        assert_eq!(tiles[1].exec, ["gte"]);
        assert_eq!(tiles[2].picture, Picture::Glyph(Icon::Square));
    }

    #[test]
    fn the_install_window_has_a_name() {
        let open = window(1, INSTALL_WINDOW);
        let tiles = tiles(&[], &HashMap::new(), &[open], &[]);
        assert_eq!(tiles[0].name, "Apps");
        assert_eq!(tiles[0].picture, apps::picture(Some("porcelain-files")));
    }

    #[test]
    fn an_app_without_a_window_stays_until_it_ends() {
        let mine = |id: &str| App {
            installed: Some(format!("debian/{id}")),
            ..app(id, id)
        };
        let apps: HashMap<_, _> = ["discord", "steam"]
            .map(|id| (id.to_owned(), mine(id)))
            .into();
        let pinned = ["discord".to_owned()];
        let running = ["debian/discord", "debian/steam", "debian/gone"].map(str::to_owned);
        let shown = |windows: &[niri::Window], running: &[String]| {
            let tiles = tiles(&pinned, &apps, windows, running);
            let shown = tiles.into_iter();
            shown.map(|t| (t.key, t.in_background)).collect::<Vec<_>>()
        };
        let (discord, steam) = ("discord".to_owned(), "window:steam".to_owned());
        assert_eq!(
            shown(&[window(1, "steam")], &running),
            [(discord.clone(), true), (steam.clone(), false)]
        );
        // Its place is the same without the window.
        assert_eq!(
            shown(&[], &running),
            [(discord.clone(), true), (steam, true)]
        );
        assert_eq!(shown(&[], &[]), [(discord, false)]);
    }

    fn dock(pinned: &[&str], open: &[&str]) -> (Vec<String>, Model) {
        let apps: HashMap<_, _> = ["a", "b", "c", "d"]
            .map(|id| (id.to_owned(), app(id, id)))
            .into();
        let windows: Vec<_> = (1..).zip(open).map(|(i, id)| window(i, id)).collect();
        let pinned: Vec<String> = pinned.iter().map(|id| (*id).to_owned()).collect();
        let tiles = tiles(&pinned, &apps, &windows, &[]);
        let model = Model {
            tiles,
            ..Model::default()
        };
        (pinned, model)
    }

    #[test]
    fn moved_apps_keep_the_rest_in_order() {
        let (pinned, model) = dock(&["a", "gone", "b", "c"], &["d", "unknown"]);
        let moved = |from, to| pinned_after(&pinned, &model.tiles, from, to);
        assert_eq!(moved(0, 2), ["b", "c", "a", "gone"]);
        assert_eq!(moved(2, 0), ["c", "a", "gone", "b"]);
        assert_eq!(moved(1, 1), pinned);
        // Pinned ones stay among themselves. An open one is pinned there, or goes back.
        let place = |from, to| place_for(&model.tiles, from, to);
        assert_eq!(place(0, 4), 2);
        let open = model.tiles.iter().position(|t| t.key == "window:d");
        let open = open.unwrap();
        assert_eq!((place(open, 4), place(open, 1)), (open, 1));
        assert_eq!(moved(open, 1), ["a", "gone", "d", "b", "c"]);
    }

    #[test]
    fn dragging_a_tile() {
        let (pinned, model) = dock(&["a", "b", "c"], &["d", "unknown"]);
        let (mut view, now) = (DockView::default(), Instant::now());
        view.width(&model, now);
        let start = apps_x(SEARCH_WIDTH) + 10.;
        let tile = |key| Target::Tile(tile_id(key));
        let order = |view: &DockView| {
            let shown = view.shown(now).into_iter();
            shown.map(|t| t.tile.key).collect::<Vec<_>>()
        };
        // A click that trembles stays one.
        view.hold(tile("a"), start, now);
        assert!(!view.drag(&model, start + 3., now));
        assert_eq!(view.let_go(&model, &pinned, now), None);
        // Over the next one, which starts to move from where it was.
        view.hold(tile("a"), start, now);
        assert!(view.drag(&model, start + TILE_SIZE, now));
        view.width(&model, now);
        assert_eq!(order(&view)[..3], ["b", "a", "c"]);
        assert!(view.shown(now)[1].lifted);
        assert_eq!(view.shown(now)[0].off, TILE_SIZE);
        assert!(view.animating());
        let after = view.let_go(&model, &pinned, now);
        assert_eq!(after.unwrap(), ["b", "a", "c"]);
        assert!(!view.is_dragging());
        // Nobody knows what to pin for this one.
        view.hold(tile("window:unknown"), start + 3. * TILE_SIZE, now);
        assert!(!view.drag(&model, start, now));
    }

    #[test]
    fn a_pinned_app_keeps_its_tile() {
        let (_, model) = dock(&["a"], &["d"]);
        let (mut view, now) = (DockView::default(), Instant::now());
        view.width(&model, now);
        let (_, model) = dock(&["d", "a"], &["d"]);
        view.width(&model, now);
        let shown = view.shown(now);
        assert_eq!(shown.len(), 2);
        assert!(shown.iter().all(|t| t.grow == 1.));
    }

    #[test]
    fn a_new_tile_waits_for_its_place() {
        assert_eq!([0., 0.3, GROWN, 1.].map(seen), [0., 0., 0., 1.]);
        assert!(seen(0.8) > 0.4);
    }

    #[test]
    fn a_pulse_rises_and_falls() {
        let start = Instant::now();
        assert_eq!(pulse_strength(start, start), 0.);
        assert!(pulse_strength(start, start + PULSE_IN) > 0.99);
        assert_eq!(pulse_strength(start, start + PULSE_IN + PULSE_OUT), 0.);
    }
}
