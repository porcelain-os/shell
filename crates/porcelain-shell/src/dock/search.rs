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
use unicode_normalization::UnicodeNormalization as _;
use unicode_normalization::char::is_combining_mark;

use crate::dock::apps::{self, App, Picture};
use crate::dock::tile::{self, Fits, Place};
use crate::dock::used::{self, Used};

/// The panel's width, and its insets.
pub const PANEL_WIDTH: f64 = token::search::WIDTH;
const PANEL_PADDING: f64 = token::search::PADDING;
const INSET: f64 = token::search::INSET;
/// A section's label ("APPS"): small capitals, with room above and below.
const LABEL_SIZE: f64 = token::font::CAPTION;
const LABEL_SPACING: f64 = token::font::CAPTION_SPACING;
const LABEL_TOP: f64 = token::search::LABEL_TOP;
const LABEL_BOTTOM: f64 = token::search::LABEL_BOTTOM;
const LABEL_HEIGHT: f64 = token::search::LABEL_HEIGHT;
/// A row: an icon on its tile and the app's name.
const ROW_HEIGHT: f64 = token::search::ROW_HEIGHT;
const ROW_GAP: f64 = token::search::ROW_GAP;
const NAME_SIZE: f64 = token::font::INTERFACE;
/// The best match: taller, a bigger tile and name, and "App" under it.
const BEST_HEIGHT: f64 = token::search::BEST_HEIGHT;
const BEST_NAME_SIZE: f64 = token::font::LARGE;
const KIND_SIZE: f64 = token::font::SMALL;
/// "No apps match": its padding.
const EMPTY_PADDING: f64 = token::search::EMPTY_PADDING;
/// The panel is at most this tall: a label and `search.max-rows` rows. Longer lists scroll.
const MAX_HEIGHT: f64 = PANEL_PADDING * 2.
    + LABEL_TOP
    + LABEL_HEIGHT
    + LABEL_BOTTOM
    + token::search::MAX_ROWS as f64 * ROW_HEIGHT;
/// New rows fade in; the panel's height eases.
const ROW_FADE_MS: u64 = token::search::ROW_FADE_MS as u64;
const HEIGHT_MS: u64 = token::search::RESIZE_MS as u64;

/// Text as search compares it: lower case and without accents, so that "kalkulacka" finds
/// "Kalkulačka".
fn plain(text: &str) -> String {
    text.nfd()
        .filter(|&letter| !is_combining_mark(letter))
        .flat_map(char::to_lowercase)
        .collect()
}

/// How well an app matches `query` (made [`plain`]); 0 for no match. As in the approved demo:
/// the name's start, a word's start, anywhere in the name, then a keyword's start. Words in
/// another order than the name's count too, just before the keywords.
pub fn score(app: &App, query: &str) -> u32 {
    if query.is_empty() {
        return 1;
    }
    let name = plain(&app.name);
    if name.starts_with(query) {
        return 100u32.saturating_sub(name.chars().count() as u32).max(81);
    }
    if name.split_whitespace().any(|w| w.starts_with(query)) {
        return 80;
    }
    if name.contains(query) {
        return 60;
    }
    let mut words = query.split_whitespace();
    if words.all(|word| name.split_whitespace().any(|w| w.starts_with(word))) {
        return 50;
    }
    if app.keywords.iter().any(|k| plain(k).starts_with(query)) {
        return 40;
    }
    0
}

/// The apps that match `query`, best first: an app that people use a lot, and lately, comes before
/// one that they don't. The text still counts more: a name that starts with `query` stays above
/// one that only has it as a keyword. With no query, the used apps come first and the rest by name.
pub fn results<'a>(
    apps: &'a HashMap<String, App>,
    query: &str,
    used: &Used,
    now: u64,
) -> Vec<&'a App> {
    let query = plain(query.trim());
    let mut found: Vec<(&App, u32, f64)> = apps
        .values()
        .map(|a| (a, score(a, &query), used.points(&a.id, now)))
        .filter(|(_, s, _)| *s > 0)
        .collect();
    // Names that start with the query, or have a word that does, are equally good matches.
    let group = |s: u32| if s >= 80 { 80 } else { s };
    found.sort_by(|(a, sa, ua), (b, sb, ub)| {
        group(*sb)
            .cmp(&group(*sa))
            .then_with(|| ub.total_cmp(ua))
            .then_with(|| sb.cmp(sa))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.id.cmp(&b.id))
    });
    found.into_iter().map(|(a, _, _)| a).collect()
}

/// Where `query` first appears in `name`, ignoring case and accents: a byte range of `name`, for drawing
/// the matched letters in medium weight.
pub fn matched(name: &str, query: &str) -> Option<(usize, usize)> {
    let query = plain(query.trim());
    if query.is_empty() {
        return None;
    }
    let bounds: Vec<usize> = name
        .char_indices()
        .map(|(i, _)| i)
        .chain([name.len()])
        .collect();
    for (a, &start) in bounds.iter().enumerate() {
        for &end in &bounds[a + 1..] {
            let part = plain(&name[start..end]);
            if part == query {
                return Some((start, end));
            }
            if part.len() >= query.len() {
                break;
            }
        }
    }
    None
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
    pub fn new(apps: &HashMap<String, App>, query: &str, used: &Used) -> Self {
        Self {
            query: query.to_owned(),
            entries: results(apps, query, used, used::now())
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

    /// The panel's height for this listing, in logical pixels: all of it, up to `MAX_HEIGHT`.
    pub fn height(&self) -> f64 {
        self.content_height().min(MAX_HEIGHT)
    }

    /// Each entry's row: its top and height, in logical pixels from the top of the content.
    pub fn rows(&self) -> Vec<(f64, f64)> {
        let label = LABEL_TOP + LABEL_HEIGHT + LABEL_BOTTOM;
        let searching = self.searching();
        let mut y = PANEL_PADDING;
        let mut rows = Vec::with_capacity(self.entries.len());
        for i in 0..self.entries.len() {
            if i == 0 || (searching && i == 1) {
                y += label;
            }
            let h = if searching && i == 0 {
                BEST_HEIGHT
            } else {
                ROW_HEIGHT
            };
            rows.push((y, h));
            y += h;
        }
        rows
    }

    /// The whole listing's height, scrolled or not.
    pub fn content_height(&self) -> f64 {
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

/// Lays out the panel, `height` physical pixels tall, its content scrolled up by `scroll`
/// logical pixels. `glow` is a row's selection glow; `fade` how far a row has faded in.
#[allow(clippy::too_many_arguments)]
pub fn layout(
    listing: &Listing,
    look: &Look,
    fits: &Fits,
    scale: f64,
    height: i32,
    scroll: f64,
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
            color: look.window,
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
                bold: None,
                lines: 1,
            },
        };
    // Content scrolls under the panel; pieces wholly outside it aren't drawn.
    let content = placed.len();
    let mut y = PANEL_PADDING - scroll;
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
        let size = if best { APP_TILE } else { APP_TILE_SMALL };
        let top = p(y);
        let band = p(row_h);
        let side = p(size.side);
        let tile_y = top + (band - side) / 2;
        // An icon out of view isn't even read, and no edge of its tile peeks in by a pixel.
        let edge = paint::tile_margin(scale);
        if tile_y + edge < height && tile_y + side - edge > 0 {
            let place = Place {
                x: p(INSET),
                y: tile_y,
                glow: strength,
                alpha,
            };
            tile::put(&mut placed, &entry.picture, size, look, fits, scale, place);
        }
        let x = p(INSET + size.side + ROW_GAP);
        let max = Some(PANEL_WIDTH - INSET * 2. - size.side - ROW_GAP);
        let bold = matched(&entry.name, &listing.query);
        let with_bold = |piece: Piece| match piece {
            Piece::Text {
                text,
                size,
                color,
                style,
            } => Piece::Text {
                text,
                size,
                color,
                style: TextStyle { bold, ..style },
            },
            other => other,
        };
        if best {
            let name = with_bold(text(&entry.name, BEST_NAME_SIZE, color, max, 0., false));
            let kind = text("App", KIND_SIZE, palette.secondary_text, None, 0., false);
            let (ns, ks) = (size_of(&name), size_of(&kind));
            let block = ns.height + p(1.) + ks.height;
            let ny = top + (band - block) / 2;
            put(&mut placed, name, x, ny, strength, alpha);
            put(&mut placed, kind, x, ny + ns.height + p(1.), 0., alpha);
        } else {
            let name = with_bold(text(&entry.name, NAME_SIZE, color, max, 0., false));
            let s = size_of(&name);
            let ny = match s.digits {
                Some((dt, dh)) if dh > 0 => top + (band - dh) / 2 - dt,
                _ => top + (band - s.height) / 2,
            };
            put(&mut placed, name, x, ny, strength, alpha);
        }
        // Only the part of the row inside the panel can be clicked.
        let (from, to) = (top.max(0), (top + band).min(height));
        if to > from {
            hits.push(Hit {
                target: i,
                rect: Rect {
                    x: 0,
                    y: from,
                    w: p(PANEL_WIDTH),
                    h: to - from,
                },
            });
        }
        y += row_h;
    }
    // Skip what's scrolled out of view (a glow reaches a little past its piece).
    let mut kept = placed.split_off(content);
    kept.retain(|p| {
        let reach = margin + paint::glow_margin(scale) + px(BEST_HEIGHT, scale);
        p.y < height + reach && p.y > -reach
    });
    placed.extend(kept);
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
    /// How far the list is scrolled, in logical pixels.
    scroll: f64,
}

impl Search {
    pub fn new(apps: &HashMap<String, App>, used: &Used) -> Self {
        let listing = Listing::new(apps, "", used);
        let mut search = Self {
            height: Tween::at(listing.height()),
            listing,
            selected: 0,
            canvas: Canvas::default(),
            hits: Vec::new(),
            glow: Hover::default(),
            appeared: HashMap::new(),
            scroll: 0.,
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
        used: &Used,
        query: String,
        reduce_motion: bool,
        now: Instant,
    ) {
        let listing = Listing::new(apps, &query, used);
        for entry in &listing.entries {
            if !self.listing.entries.iter().any(|e| e.id == entry.id) {
                let at = if reduce_motion {
                    // not a design value: "long ago", so the row's fade is already over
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
        self.scroll = 0.;
        self.select(0);
    }

    /// Scrolls the list by `dy` logical pixels, staying within it. Returns whether it moved.
    pub fn scroll_by(&mut self, dy: f64) -> bool {
        let max = (self.listing.content_height() - self.height.target()).max(0.);
        let scroll = (self.scroll + dy).clamp(0., max);
        let moved = scroll != self.scroll;
        self.scroll = scroll;
        moved
    }

    /// Scrolls just enough to show the selected row whole.
    fn reveal_selected(&mut self) {
        let Some(&(top, h)) = self.listing.rows().get(self.selected) else {
            return;
        };
        let view = self.height.target() - PANEL_PADDING;
        if top - PANEL_PADDING < self.scroll {
            self.scroll = (top - PANEL_PADDING).max(0.);
        } else if top + h > self.scroll + view {
            self.scroll = top + h - view;
        }
        // The first row brings its label back into view too.
        if self.selected == 0 {
            self.scroll = 0.;
        }
    }

    /// Moves the selection by `step`, staying in the list. Returns whether it moved.
    pub fn step(&mut self, step: isize) -> bool {
        let last = self.listing.entries.len().saturating_sub(1) as isize;
        let next = (self.selected as isize + step).clamp(0, last) as usize;
        if next == self.selected {
            return false;
        }
        self.select(next);
        self.reveal_selected();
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

    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        look: &Look,
        fits: &Fits,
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
            fits,
            scale,
            target.height,
            self.scroll,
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
            installed: None,
        }
    }

    fn apps() -> HashMap<String, App> {
        [
            app("foot", "Terminal", &["shell", "prompt", "command"]),
            app("porcelain-settings", "Settings", &["display", "resolution"]),
            app("porcelain-text-editor", "Text Editor", &["notes", "txt"]),
        ]
        .into_iter()
        .map(|a| (a.id.clone(), a))
        .collect()
    }

    fn names(apps: &HashMap<String, App>, q: &str) -> Vec<String> {
        results(apps, q, &Used::default(), 0)
            .iter()
            .map(|a| a.name.clone())
            .collect()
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
    fn accents_and_the_order_of_words_dont_matter() {
        let mut a = apps();
        let calculator = app("kalk", "Kalkulačka", &["počítání"]);
        a.insert(calculator.id.clone(), calculator);
        assert_eq!(names(&a, "kalkulacka"), ["Kalkulačka"]);
        assert_eq!(names(&a, "KALKULAČ"), ["Kalkulačka"]);
        assert_eq!(names(&a, "poci"), ["Kalkulačka"]);
        assert_eq!(names(&a, "éd"), ["Text Editor"]);
        assert_eq!(names(&a, "editor te"), ["Text Editor"]);
        assert!(names(&a, "editor kalk").is_empty());
    }

    #[test]
    fn used_apps_come_first() {
        let a = apps();
        let mut used = Used::default();
        used.opened("porcelain-text-editor", 0);
        let names = |q: &str| -> Vec<String> {
            let found = results(&a, q, &used, 0);
            found.iter().map(|a| a.name.clone()).collect()
        };
        assert_eq!(names(""), ["Text Editor", "Settings", "Terminal"]);
        assert_eq!(names("te"), ["Text Editor", "Terminal"]);
        // Used or not, a name that starts with the text beats one that only contains it.
        used.opened("porcelain-settings", 0);
        used.opened("porcelain-settings", 0);
        let found = results(&a, "t", &used, 0);
        assert_eq!(found.last().unwrap().name, "Settings");
    }

    #[test]
    fn heights_follow_the_demo() {
        let a = apps();
        // Label 30, three rows of 36, padding 6 and 6.
        assert_eq!(
            Listing::new(&a, "", &Used::default()).height(),
            12. + 30. + 108.
        );
        // Best match, then the other apps.
        assert_eq!(
            Listing::new(&a, "te", &Used::default()).height(),
            12. + 60. + 60. + 36.
        );
        assert_eq!(
            Listing::new(&a, "zzz", &Used::default()).height(),
            12. + 46.
        );
    }

    #[test]
    fn matched_letters_ignore_case() {
        assert_eq!(matched("Text Editor", "ed"), Some((5, 7)));
        assert_eq!(matched("Text Editor", "TE"), Some((0, 2)));
        assert_eq!(matched("Café", "fé"), Some((2, 5)));
        assert_eq!(matched("Kalkulačka", "lacka"), Some((5, 11)));
        assert_eq!(matched("Terminal", "shell"), None);
        assert_eq!(matched("Terminal", ""), None);
    }

    #[test]
    fn long_lists_scroll_and_arrows_follow() {
        let many: HashMap<String, App> = (0..20)
            .map(|i| app(&format!("app{i:02}"), &format!("App {i:02}"), &[]))
            .map(|a| (a.id.clone(), a))
            .collect();
        let mut s = Search::new(&many, &Used::default());
        assert_eq!(s.listing.entries.len(), 20);
        assert_eq!(s.target_height(), MAX_HEIGHT);
        // Down to the ninth row: the list scrolls one row.
        for _ in 0..8 {
            s.step(1);
        }
        assert_eq!(s.scroll, ROW_HEIGHT);
        // The wheel stops at the end.
        assert!(s.scroll_by(10_000.));
        assert_eq!(s.scroll, s.listing.content_height() - MAX_HEIGHT);
        assert!(!s.scroll_by(10.));
        // Back to the first row: the label shows again.
        for _ in 0..8 {
            s.step(-1);
        }
        assert_eq!(s.scroll, 0.);
    }

    #[test]
    fn arrows_stay_in_the_list() {
        let a = apps();
        let mut s = Search::new(&a, &Used::default());
        assert!(!s.step(-1));
        assert!(s.step(1));
        assert!(s.step(5));
        assert_eq!(s.selected, 2);
        s.set_query(&a, &Used::default(), "te".into(), false, Instant::now());
        assert_eq!(s.selected, 0);
        assert_eq!(s.selected_entry().unwrap().name, "Terminal");
    }

    #[test]
    fn rows_lay_out_with_a_best_match() {
        let a = apps();
        let listing = Listing::new(&a, "te", &Used::default());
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
            &Fits::default(),
            1.,
            listing.height() as i32,
            0.,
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

    #[test]
    fn only_rows_in_view_have_a_tile() {
        let many: HashMap<String, App> = (0..20)
            .map(|i| app(&format!("app{i:02}"), &format!("App {i:02}"), &[]))
            .map(|a| (a.id.clone(), a))
            .collect();
        let listing = Listing::new(&many, "", &Used::default());
        for scale in [1., 1.25, 2.] {
            let tiles = |scroll: f64| {
                let laid = layout(
                    &listing,
                    &Look::default(),
                    &Fits::default(),
                    scale,
                    px(listing.height(), scale),
                    scroll,
                    |_| Size::default(),
                    |_| 0.,
                    |_| 1.,
                );
                let tile = |p: &&Placed| matches!(p.piece, Piece::Tile { .. });
                laid.placed.iter().filter(tile).count()
            };
            assert_eq!(tiles(0.), token::search::MAX_ROWS);
            // The heading is gone, and its room shows two rows more in part.
            assert_eq!(tiles(ROW_HEIGHT * 3.5), token::search::MAX_ROWS + 2);
        }
    }
}
