//! App search: Windows 10's behavior with Porcelain's look. Clicking the search field (or the
//! launcher, or Super+D) puts the caret in it and opens a glass panel above it listing the
//! apps; typing narrows the list to a best match and the other apps that match. Arrow keys
//! move the selection (it glows), Enter opens it, Esc closes search; so does a click elsewhere.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use porcelain_ui::canvas::{Canvas, Hit, Hover, Piece, Placed, Size};
use porcelain_ui::motion::{GLIDE, Tween};
use porcelain_ui::paint::{self, TextStyle, px};
use porcelain_ui::render::{Gpu, Rect, Target as RenderTarget};
use porcelain_ui::theme::*;

use crate::apps::{self, App, Picture};

/// The panel's width, and its insets.
pub const PANEL_WIDTH: f64 = 380.;
const PANEL_PADDING: f64 = 6.;
const INSET: f64 = 18.;
/// A section's label ("APPS"): small capitals, with room above and below.
const LABEL_SIZE: f64 = 11.;
const LABEL_SPACING: f64 = 0.6;
const LABEL_TOP: f64 = 10.;
const LABEL_BOTTOM: f64 = 6.;
const LABEL_HEIGHT: f64 = 14.;
/// A row: an icon and the app's name.
const ROW_HEIGHT: f64 = 36.;
const ROW_ICON: f64 = 16.;
const ROW_GAP: f64 = 12.;
const NAME_SIZE: f64 = 14.;
/// The best match: taller, a bigger icon and name, and "App" under it.
const BEST_HEIGHT: f64 = 60.;
const BEST_ICON: f64 = 24.;
const BEST_NAME_SIZE: f64 = 16.;
const KIND_SIZE: f64 = 12.;
/// "No apps match": its padding.
const EMPTY_PADDING: f64 = 14.;
/// At most this many apps are listed (the rest are a few letters away).
const MAX_ROWS: usize = 8;
/// New rows fade in; the panel's height eases.
const ROW_FADE_MS: u64 = 150;
const HEIGHT_MS: u64 = 200;

/// How well an app matches `query` (lower case); 0 for no match. As in the approved demo:
/// the name's start, a word's start, anywhere in the name, then a keyword's start.
pub fn score(app: &App, query: &str) -> u32 {
    if query.is_empty() {
        return 1;
    }
    let name = app.name.to_lowercase();
    if name.starts_with(query) {
        return 100u32.saturating_sub(name.chars().count() as u32).max(81);
    }
    if name.split_whitespace().any(|w| w.starts_with(query)) {
        return 80;
    }
    if name.contains(query) {
        return 60;
    }
    if app.keywords.iter().any(|k| k.starts_with(query)) {
        return 40;
    }
    0
}

/// The apps that match `query`, best first; with no query, all of them by name.
pub fn results<'a>(apps: &'a HashMap<String, App>, query: &str) -> Vec<&'a App> {
    let query = query.trim().to_lowercase();
    let mut found: Vec<(&App, u32)> = apps
        .values()
        .map(|a| (a, score(a, &query)))
        .filter(|(_, s)| *s > 0)
        .collect();
    found.sort_by(|(a, sa), (b, sb)| {
        sb.cmp(sa)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.id.cmp(&b.id))
    });
    found.into_iter().map(|(a, _)| a).take(MAX_ROWS).collect()
}

/// One listed app.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub picture: Picture,
    pub exec: Vec<String>,
}

/// What the panel lists.
#[derive(Debug, Clone, PartialEq)]
pub struct Listing {
    pub query: String,
    pub entries: Vec<Entry>,
}

impl Listing {
    pub fn new(apps: &HashMap<String, App>, query: &str) -> Self {
        Self {
            query: query.to_owned(),
            entries: results(apps, query)
                .into_iter()
                .map(|a| Entry {
                    id: a.id.clone(),
                    name: a.name.clone(),
                    picture: apps::picture(a.icon.as_deref()),
                    exec: a.exec.clone(),
                })
                .collect(),
        }
    }

    fn searching(&self) -> bool {
        !self.query.trim().is_empty()
    }

    /// The panel's height for this listing, in logical pixels.
    pub fn height(&self) -> f64 {
        let label = LABEL_TOP + LABEL_HEIGHT + LABEL_BOTTOM;
        let body = match self.entries.len() {
            0 => EMPTY_PADDING * 2. + LABEL_HEIGHT + 4.,
            n if !self.searching() => label + ROW_HEIGHT * n as f64,
            1 => label + BEST_HEIGHT,
            n => label * 2. + BEST_HEIGHT + ROW_HEIGHT * (n - 1) as f64,
        };
        PANEL_PADDING * 2. + body
    }
}

pub struct PanelLayout {
    pub placed: Vec<Placed>,
    pub hits: Vec<Hit<usize>>,
}

/// Lays out the panel, `height` physical pixels tall. `glow` is a row's selection glow;
/// `fade` how far a row has faded in.
pub fn layout(
    listing: &Listing,
    look: &Look,
    scale: f64,
    height: i32,
    mut size_of: impl FnMut(&Piece) -> Size,
    glow: impl Fn(usize) -> f32,
    fade: impl Fn(&str) -> f32,
) -> PanelLayout {
    let palette = &look.palette;
    let p = |v: f64| px(v, scale);
    let margin = paint::glow_margin(scale);
    let mut placed = vec![Placed {
        piece: Piece::Shape {
            width: PANEL_WIDTH,
            height: f64::from(height) / scale,
            radius: MENU_RADIUS,
            color: look.background,
            shadow: false,
        },
        x: 0,
        y: 0,
        alpha: 1.,
    }];
    let mut hits = Vec::new();
    let put =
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
    let text =
        |t: &str, size: f64, color: Color, max: Option<f64>, spacing: f64, medium| Piece::Text {
            text: t.into(),
            size,
            color,
            style: TextStyle {
                medium,
                max_width: max,
                letter_spacing: spacing,
            },
        };
    let mut y = PANEL_PADDING;
    let label = |placed: &mut Vec<Placed>, y: &mut f64, t: &str| {
        let piece = text(
            t,
            LABEL_SIZE,
            palette.secondary_text,
            None,
            LABEL_SPACING,
            true,
        );
        placed.push(Placed {
            piece,
            x: p(INSET),
            y: p(*y + LABEL_TOP),
            alpha: 1.,
        });
        *y += LABEL_TOP + LABEL_HEIGHT + LABEL_BOTTOM;
    };

    if listing.entries.is_empty() {
        let piece = text(
            &format!("No apps match \u{201c}{}\u{201d}", listing.query.trim()),
            NAME_SIZE,
            palette.secondary_text,
            Some(PANEL_WIDTH - 2. * INSET),
            0.,
            false,
        );
        placed.push(Placed {
            piece,
            x: p(INSET),
            y: p(y + EMPTY_PADDING),
            alpha: 1.,
        });
        return PanelLayout { placed, hits };
    }

    let searching = listing.searching();
    for (i, entry) in listing.entries.iter().enumerate() {
        let best = searching && i == 0;
        if i == 0 {
            label(
                &mut placed,
                &mut y,
                if best { "BEST MATCH" } else { "APPS" },
            );
        } else if searching && i == 1 {
            label(&mut placed, &mut y, "APPS");
        }
        let row_h = if best { BEST_HEIGHT } else { ROW_HEIGHT };
        let strength = glow(i);
        let alpha = fade(&entry.id);
        // Selected: the text color and a glow; otherwise the secondary color.
        let color = if strength > 0.5 {
            palette.text
        } else {
            palette.secondary_text
        };
        let icon_size = if best { BEST_ICON } else { ROW_ICON };
        let icon = match &entry.picture {
            Picture::Glyph(icon) => Piece::Glyph {
                icon: *icon,
                size: icon_size,
                color,
            },
            Picture::Image(path) => Piece::Image {
                path: path.clone(),
                size: icon_size,
                tint: None,
            },
        };
        let top = p(y);
        let band = p(row_h);
        let icon_px = p(icon_size);
        put(
            &mut placed,
            icon,
            p(INSET),
            top + (band - icon_px) / 2,
            strength,
            alpha,
        );
        let x = p(INSET + icon_size + ROW_GAP);
        let max = Some(PANEL_WIDTH - INSET * 2. - icon_size - ROW_GAP);
        if best {
            let name = text(&entry.name, BEST_NAME_SIZE, color, max, 0., false);
            let kind = text("App", KIND_SIZE, palette.secondary_text, None, 0., false);
            let (ns, ks) = (size_of(&name), size_of(&kind));
            let block = ns.height + p(1.) + ks.height;
            let ny = top + (band - block) / 2;
            put(&mut placed, name, x, ny, strength, alpha);
            put(&mut placed, kind, x, ny + ns.height + p(1.), 0., alpha);
        } else {
            let name = text(&entry.name, NAME_SIZE, color, max, 0., false);
            let s = size_of(&name);
            let ny = match s.digits {
                Some((dt, dh)) if dh > 0 => top + (band - dh) / 2 - dt,
                _ => top + (band - s.height) / 2,
            };
            put(&mut placed, name, x, ny, strength, alpha);
        }
        hits.push(Hit {
            target: i,
            rect: Rect {
                x: 0,
                y: top,
                w: p(PANEL_WIDTH),
                h: band,
            },
        });
        y += row_h;
    }
    PanelLayout { placed, hits }
}

/// The open search: what was typed, the listing, the selection, and the panel's drawing.
pub struct Search {
    pub listing: Listing,
    pub selected: usize,
    canvas: Canvas,
    hits: Vec<Hit<usize>>,
    /// The selection glow (keyboard or pointer).
    glow: Hover<usize>,
    /// When each listed app appeared, for its fade.
    appeared: HashMap<String, Instant>,
    height: Tween,
}

impl Search {
    pub fn new(apps: &HashMap<String, App>) -> Self {
        let listing = Listing::new(apps, "");
        let mut search = Self {
            height: Tween::at(listing.height()),
            listing,
            selected: 0,
            canvas: Canvas::default(),
            hits: Vec::new(),
            glow: Hover::default(),
            appeared: HashMap::new(),
        };
        search.glow.set(Some(0));
        search
    }

    pub fn query(&self) -> &str {
        &self.listing.query
    }

    /// The query changed: list again, select the first, ease the height.
    pub fn set_query(
        &mut self,
        apps: &HashMap<String, App>,
        query: String,
        reduce_motion: bool,
        now: Instant,
    ) {
        let listing = Listing::new(apps, &query);
        for entry in &listing.entries {
            if !self.listing.entries.iter().any(|e| e.id == entry.id) {
                let at = if reduce_motion {
                    now - Duration::from_secs(1)
                } else {
                    now
                };
                self.appeared.insert(entry.id.clone(), at);
            }
        }
        self.appeared
            .retain(|id, _| listing.entries.iter().any(|e| &e.id == id));
        let height = listing.height();
        if height != self.height.target() {
            let ms = if reduce_motion { 0 } else { HEIGHT_MS };
            self.height.set(height, ms, GLIDE, now);
        }
        self.listing = listing;
        self.select(0);
    }

    /// Moves the selection by `step`, staying in the list. Returns whether it moved.
    pub fn step(&mut self, step: isize) -> bool {
        let last = self.listing.entries.len().saturating_sub(1) as isize;
        let next = (self.selected as isize + step).clamp(0, last) as usize;
        if next == self.selected {
            return false;
        }
        self.select(next);
        true
    }

    fn select(&mut self, index: usize) {
        self.selected = index;
        self.glow.set(Some(index));
    }

    pub fn selected_entry(&self) -> Option<&Entry> {
        self.listing.entries.get(self.selected)
    }

    /// The panel's height now (logical pixels), easing to the listing's.
    pub fn height(&self, now: Instant) -> f64 {
        self.height.value(now).round()
    }

    pub fn target_height(&self) -> f64 {
        self.height.target()
    }

    pub fn animating(&self, now: Instant) -> bool {
        !self.height.done(now)
            || self.glow.animating(now)
            || self
                .appeared
                .values()
                .any(|at| now.saturating_duration_since(*at) < Duration::from_millis(ROW_FADE_MS))
    }

    /// The pointer moved over the panel: it selects the row under it.
    pub fn pointer_at(&mut self, x: f64, y: f64) -> bool {
        match Hit::find(&self.hits, x, y) {
            Some(i) if i != self.selected => {
                self.select(i);
                true
            }
            _ => false,
        }
    }

    /// The row at `(x, y)`, for a click.
    pub fn row_at(&self, x: f64, y: f64) -> Option<usize> {
        Hit::find(&self.hits, x, y)
    }

    pub fn render(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        look: &Look,
        scale: f64,
        now: Instant,
        before_present: impl FnOnce(bool),
    ) -> anyhow::Result<()> {
        self.canvas.begin(gpu, target, scale)?;
        self.glow.prune(now);
        let animating = self.animating(now);
        let (glow, appeared) = (&self.glow, &self.appeared);
        let canvas = &mut self.canvas;
        let laid = layout(
            &self.listing,
            look,
            scale,
            target.height,
            |piece| canvas.size_of(gpu, piece),
            |i| glow.strength(i, now),
            |id| {
                appeared.get(id).map_or(1., |at| {
                    let t = now.saturating_duration_since(*at).as_secs_f64()
                        / (ROW_FADE_MS as f64 / 1000.);
                    GLIDE.y(t.min(1.)) as f32
                })
            },
        );
        self.hits = laid.hits;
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

    pub fn release_textures(&mut self, gpu: &Gpu) {
        self.canvas.release_textures(gpu);
    }
}

/// A key, as search uses it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Enter,
    Escape,
    Backspace,
    Text(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(id: &str, name: &str, keywords: &[&str]) -> App {
        App {
            id: id.into(),
            name: name.into(),
            exec: vec![id.into()],
            icon: None,
            wm_class: None,
            keywords: keywords.iter().map(|k| (*k).to_owned()).collect(),
        }
    }

    fn apps() -> HashMap<String, App> {
        [
            app("foot", "Terminal", &["shell", "prompt", "command"]),
            app("porcelain-settings", "Settings", &["display", "resolution"]),
            app("org.gnome.TextEditor", "Text Editor", &["notes", "txt"]),
        ]
        .into_iter()
        .map(|a| (a.id.clone(), a))
        .collect()
    }

    fn names(apps: &HashMap<String, App>, q: &str) -> Vec<String> {
        results(apps, q).iter().map(|a| a.name.clone()).collect()
    }

    #[test]
    fn no_query_lists_everything_by_name() {
        assert_eq!(names(&apps(), ""), ["Settings", "Terminal", "Text Editor"]);
    }

    #[test]
    fn the_name_wins_over_keywords() {
        let a = apps();
        assert_eq!(names(&a, "te"), ["Terminal", "Text Editor"]);
        assert_eq!(names(&a, "ed"), ["Text Editor"]);
        assert_eq!(names(&a, "shell"), ["Terminal"]);
        assert_eq!(names(&a, "RES"), ["Settings"]);
        assert!(names(&a, "zzz").is_empty());
    }

    #[test]
    fn heights_follow_the_demo() {
        let a = apps();
        // Label 30, three rows of 36, padding 6 and 6.
        assert_eq!(Listing::new(&a, "").height(), 12. + 30. + 108.);
        // Best match, then the other apps.
        assert_eq!(Listing::new(&a, "te").height(), 12. + 60. + 60. + 36.);
        assert_eq!(Listing::new(&a, "zzz").height(), 12. + 46.);
    }

    #[test]
    fn arrows_stay_in_the_list() {
        let a = apps();
        let mut s = Search::new(&a);
        assert!(!s.step(-1));
        assert!(s.step(1));
        assert!(s.step(5));
        assert_eq!(s.selected, 2);
        s.set_query(&a, "te".into(), false, Instant::now());
        assert_eq!(s.selected, 0);
        assert_eq!(s.selected_entry().unwrap().name, "Terminal");
    }

    #[test]
    fn rows_lay_out_with_a_best_match() {
        let a = apps();
        let listing = Listing::new(&a, "te");
        let measure = |piece: &Piece| {
            let painted = piece.paint(1.).unwrap();
            Size {
                width: painted.image.width(),
                height: painted.image.height(),
                digits: painted.digits,
            }
        };
        let laid = layout(
            &listing,
            &Look::of(Appearance::default()),
            1.,
            listing.height() as i32,
            measure,
            |i| if i == 0 { 1. } else { 0. },
            |_| 1.,
        );
        assert_eq!(laid.hits.len(), 2);
        // The best match's row starts under its label; the next under the second label.
        assert_eq!(laid.hits[0].rect.y, 6 + 30);
        assert_eq!(laid.hits[0].rect.h, 60);
        assert_eq!(laid.hits[1].rect.y, 6 + 30 + 60 + 30);
    }
}
