//! The text on the screen. Only the lines that can be seen are laid out, with the engine and the
//! fonts that Slint draws them with, and the place in the text is a line and a few pixels: so
//! nothing here ever takes longer because the text is long.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

use parley::editing::{Cursor, Selection};
use parley::layout::{Affinity, Alignment, AlignmentOptions, PositionedLayoutItem};
use parley::style::{
    FontFamily, FontFamilyName, GenericFamily, LineHeight, OverflowWrap, StyleProperty,
};
use parley::{FontContext, Layout, LayoutContext};
use porcelain_kit::emoji::{self, Emoji};
use porcelain_text::find::Wanted;
use porcelain_text::{Changed, Chosen, Rope};
use porcelain_theme::{font, space};
use slint::SharedString;

/// The letters that all have the same width.
pub const MONO: &str = "Red Hat Mono";
/// A longer line is laid out in pieces, so that one endless line doesn't hold everything up.
const PIECE: usize = 8 * 1024;
/// How far a tab goes, counted in spaces.
const TAB: f32 = 4.; // not a design value
/// Lines are this much higher than the letters.
const LINE: f32 = 1.5; // not a design value
/// So many pieces stay laid out.
const KEPT: usize = 600;
/// Up to this long, the scroll bar goes by how high the text really is.
const SHORT: usize = 32 * 1024;
/// Behind the last letter, so that a chosen line end can be seen.
const LINE_END: f32 = 6.; // not a design value

/// A line, and a piece of it.
type Key = (usize, usize);

/// A stretch of letters without a tab.
struct Part {
    x: f32,
    text: SharedString,
}

struct Row {
    range: Range<usize>,
    parts: Vec<Part>,
    emoji: Vec<(f32, f32, Emoji)>,
    end: f32,
}

struct Laid {
    layout: Layout<()>,
    rows: Vec<Row>,
}

/// Something with a color behind the letters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Chosen,
    Found,
    /// The one that was found last; its letters are drawn again on top.
    Here,
}

#[derive(Default)]
pub struct Seen {
    /// The letters, from the top left corner of the view.
    pub rows: Vec<(f32, f32, SharedString)>,
    pub marks: Vec<(f32, f32, f32, Mark)>,
    /// The letters over `Mark::Here`.
    pub over: Option<(f32, f32, SharedString)>,
    pub emoji: Vec<(f32, f32, Emoji)>,
    pub numbers: Vec<(f32, usize)>,
    pub caret: Option<(f32, f32)>,
}

/// How much is chosen at once: by a click, a double click or a third one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Grain {
    #[default]
    Letter,
    Word,
    Line,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Move {
    Left,
    Right,
    WordLeft,
    WordRight,
    Up,
    Down,
    PageUp,
    PageDown,
    RowStart,
    RowEnd,
    Start,
    End,
}

struct Shown {
    key: Key,
    row: usize,
    y: f32,
    laid: Rc<Laid>,
}

pub struct View {
    fonts: FontContext,
    layouts: LayoutContext<()>,
    pub mono: bool,
    pub size: f32,
    pub scale: f32,
    pub wrap: bool,
    width: f32,
    height: f32,
    /// The first piece on the screen, and how far its start is above the edge.
    top: Key,
    off: f32,
    /// How far it is scrolled sideways.
    left: f32,
    pub chosen: Chosen,
    /// The caret is at the end of a row, not at the start of the next one.
    at_end: bool,
    /// Where the caret wants to be while it goes up and down.
    goal: Option<f32>,
    grain: Grain,
    /// What was chosen first while the mouse goes on.
    held: Range<usize>,
    shown: Vec<Shown>,
    laid: HashMap<Key, Rc<Laid>>,
}

impl Default for View {
    fn default() -> Self {
        Self {
            fonts: FontContext {
                collection: slint::fontique_012::shared_collection(),
                source_cache: Default::default(),
            },
            layouts: LayoutContext::new(),
            mono: false,
            size: font::INTERFACE as f32,
            scale: 1.,
            wrap: true,
            width: 600.,
            height: 400.,
            top: (0, 0),
            off: -Self::PAD,
            left: 0.,
            chosen: Chosen::default(),
            at_end: false,
            goal: None,
            grain: Grain::Letter,
            held: 0..0,
            shown: Vec::new(),
            laid: HashMap::new(),
        }
    }
}

impl View {
    /// Above the first line and under the last one.
    const PAD: f32 = space::MEDIUM as f32;

    pub fn row_height(&self) -> f32 {
        let whole = (self.size * LINE * self.scale).round();
        whole / self.scale
    }

    fn whole(&self, length: f32) -> f32 {
        (length * self.scale).round() / self.scale
    }

    /// How much room the numbers of so many lines need.
    pub fn numbers_width(&mut self, lines: usize) -> f32 {
        let size = std::mem::replace(&mut self.size, font::SMALL as f32);
        // At least two, so that the text doesn't jump at the tenth line.
        let digits = lines.to_string().len().max(2);
        let mut layout = self.build(&"0".repeat(digits), &[]);
        self.size = size;
        layout.break_all_lines(None);
        layout.full_width().ceil()
    }

    // ---- Lines and pieces

    fn line(rope: &Rope, line: usize) -> Range<usize> {
        rope.line_to_byte(line)..rope.line_to_byte(line + 1)
    }

    fn pieces(rope: &Rope, line: usize) -> usize {
        Self::line(rope, line).len().max(1).div_ceil(PIECE)
    }

    fn range(rope: &Rope, (line, piece): Key) -> Range<usize> {
        let all = Self::line(rope, line);
        let at = |piece: usize| {
            let at = all.start + piece * PIECE;
            if piece == 0 || at >= all.end {
                return at.min(all.end);
            }
            rope.char_to_byte(rope.byte_to_char(at))
        };
        at(piece)..at(piece + 1)
    }

    fn after(rope: &Rope, (line, piece): Key) -> Option<Key> {
        if piece + 1 < Self::pieces(rope, line) {
            Some((line, piece + 1))
        } else {
            (line + 1 < rope.len_lines()).then_some((line + 1, 0))
        }
    }

    fn before(rope: &Rope, (line, piece): Key) -> Option<Key> {
        if piece > 0 {
            return Some((line, piece - 1));
        }
        let line = line.checked_sub(1)?;
        Some((line, Self::pieces(rope, line) - 1))
    }

    fn key_of(rope: &Rope, byte: usize) -> Key {
        let line = rope.byte_to_line(byte);
        let mut piece = (byte - rope.line_to_byte(line)) / PIECE;
        piece = piece.min(Self::pieces(rope, line) - 1);
        // A piece can start a little earlier, in front of a whole letter.
        while byte >= Self::range(rope, (line, piece)).end && piece + 1 < Self::pieces(rope, line) {
            piece += 1;
        }
        (line, piece)
    }

    // ---- Laying out

    fn laid(&mut self, rope: &Rope, key: Key) -> Rc<Laid> {
        if let Some(laid) = self.laid.get(&key) {
            return laid.clone();
        }
        let text: Cow<str> = rope.byte_slice(Self::range(rope, key)).into();
        let text = text.strip_suffix('\n').unwrap_or(&text);
        let text = text.strip_suffix('\r').unwrap_or(text);
        let laid = Rc::new(self.lay(text));
        self.laid.insert(key, laid.clone());
        laid
    }

    fn build(&mut self, text: &str, tabs: &[(usize, f32)]) -> Layout<()> {
        let mut builder = self
            .layouts
            .ranged_builder(&mut self.fonts, text, 1., false);
        let family = if self.mono { MONO } else { font::FAMILY };
        let families = [
            FontFamilyName::named(family),
            // Where Slint looks for what our font doesn't have.
            FontFamilyName::Generic(GenericFamily::SystemUi),
            FontFamilyName::Generic(GenericFamily::SansSerif),
        ];
        let height = (self.size * LINE * self.scale).round() / self.scale;
        builder.push_default(FontFamily::List(Cow::Borrowed(&families)));
        builder.push_default(StyleProperty::FontSize(self.size));
        builder.push_default(StyleProperty::LineHeight(LineHeight::Absolute(height)));
        builder.push_default(StyleProperty::OverflowWrap(OverflowWrap::Anywhere));
        for &(at, wide) in tabs {
            builder.push(StyleProperty::WordSpacing(wide), at..at + 1);
        }
        builder.build(text)
    }

    fn lay(&mut self, text: &str) -> Laid {
        let wide = self.wrap.then_some(self.width);
        let tabs: Vec<usize> = memchr::memchr_iter(b'\t', text.as_bytes()).collect();
        let mut layout;
        if tabs.is_empty() {
            layout = self.build(text, &[]);
        } else {
            // Each is a space as wide as it takes to get to the next stop.
            let spaced = text.replace('\t', " ");
            let mut plain = self.build(&spaced, &[]);
            plain.break_all_lines(None);
            let at = |index: usize| {
                let cursor = Cursor::from_byte_index(&plain, index, Affinity::Downstream);
                cursor.geometry(&plain, 0.).x0 as f32
            };
            let mut space = self.build(" ", &[]);
            space.break_all_lines(None);
            let space = space.full_width();
            let stop = space * TAB;
            let mut moved = 0.;
            let tabs: Vec<_> = tabs
                .iter()
                .map(|&index| {
                    let x = at(index) + moved;
                    let end = ((x + space / 2.) / stop).floor() * stop + stop;
                    let more = end - x - space;
                    moved += more;
                    (index, more)
                })
                .collect();
            layout = self.build(&spaced, &tabs);
        }
        layout.break_all_lines(wide);
        // Arabic and Hebrew start at the right.
        if layout.is_rtl() && wide.is_some() {
            layout.align(Alignment::Start, AlignmentOptions::default());
        }
        let mut rows: Vec<_> = layout
            .lines()
            .map(|line| {
                let range = line.text_range();
                let range = range.start.min(text.len())..range.end.min(text.len());
                let mut parts = Vec::new();
                let mut start = range.start;
                for part in text[range.clone()].split_inclusive('\t') {
                    let letters = part.trim_end_matches('\t');
                    if !letters.trim().is_empty() {
                        let x = if start == range.start && !line_is_mixed(&line) {
                            line.runs().next().map_or(0., |_| line.metrics().offset)
                        } else {
                            left_of(&layout, start..start + letters.len())
                        };
                        parts.push(Part {
                            x,
                            text: letters.into(),
                        });
                    }
                    start += part.len();
                }
                let mut emoji = Vec::new();
                for item in line.items() {
                    let PositionedLayoutItem::GlyphRun(glyphs) = item else {
                        continue;
                    };
                    let run = glyphs.run();
                    if !emoji::has(run.font()) {
                        continue;
                    }
                    for glyph in glyphs.positioned_glyphs() {
                        let size = run.font_size() * self.scale;
                        if let Some(one) = emoji::picture(run.font(), glyph.id, size) {
                            // Within the row, whose number only counts where it is shown.
                            let y = glyph.y - line.metrics().block_min_coord;
                            emoji.push((glyph.x, y, one));
                        }
                    }
                }
                Row {
                    end: line.metrics().offset + line.metrics().advance,
                    range,
                    parts,
                    emoji,
                }
            })
            .collect();
        if rows.is_empty() {
            rows.push(Row {
                range: 0..0,
                parts: Vec::new(),
                emoji: Vec::new(),
                end: 0.,
            });
        }
        Laid { layout, rows }
    }

    fn tall(&mut self, rope: &Rope, key: Key) -> f32 {
        self.laid(rope, key).rows.len() as f32 * self.row_height()
    }

    /// Everything is laid out again: another font, size or width.
    pub fn again(&mut self) {
        self.laid.clear();
        self.shown.clear();
    }

    pub fn resize(&mut self, width: f32, height: f32, scale: f32) {
        if (width != self.width && self.wrap) || scale != self.scale {
            self.again();
        }
        (self.width, self.height, self.scale) = (width.max(1.), height.max(1.), scale);
    }

    /// The text changed. What is laid out of the other lines stays.
    pub fn changed(&mut self, rope: &Rope, changed: Changed) {
        self.shown.clear();
        self.goal = None;
        self.at_end = false;
        match changed {
            Changed::All => self.laid.clear(),
            Changed::Lines { first, were, are } => {
                let old = std::mem::take(&mut self.laid);
                self.laid.reserve(old.len());
                for ((line, piece), laid) in old {
                    if line < first {
                        self.laid.insert((line, piece), laid);
                    } else if line >= first + were {
                        self.laid.insert((line - were + are, piece), laid);
                    }
                }
                // The lines on the screen stay where they are when something above them changes.
                if self.top.0 >= first + were {
                    self.top.0 = self.top.0 - were + are;
                } else if self.top.0 > first {
                    self.top = (self.top.0.min(first + are - 1), 0);
                }
            }
        }
        self.top.0 = self.top.0.min(rope.len_lines() - 1);
        self.top.1 = self.top.1.min(Self::pieces(rope, self.top.0) - 1);
    }

    // ---- What is on the screen

    /// Finds out what can be seen now. It costs what is on the screen, never what is in the text.
    fn look(&mut self, rope: &Rope) {
        let row = self.row_height();
        self.off = self.whole(self.off);
        while self.off < 0. {
            let Some(before) = Self::before(rope, self.top) else {
                self.off = self.off.max(-Self::PAD);
                break;
            };
            self.off += self.tall(rope, before);
            self.top = before;
        }
        loop {
            let tall = self.tall(rope, self.top);
            if self.off < tall {
                break;
            }
            let Some(after) = Self::after(rope, self.top) else {
                self.off = tall - row;
                break;
            };
            self.off -= tall;
            self.top = after;
        }
        self.not_past_the_end(rope);
        self.shown.clear();
        let (mut next, mut y) = (Some(self.top), -self.off);
        while let Some(key) = next
            && y < self.height
        {
            let laid = self.laid(rope, key);
            for index in 0..laid.rows.len() {
                let at = y + index as f32 * row;
                if at + row > 0. && at < self.height {
                    self.shown.push(Shown {
                        key,
                        row: index,
                        y: at,
                        laid: laid.clone(),
                    });
                }
            }
            y += laid.rows.len() as f32 * row;
            next = Self::after(rope, key);
        }
        if self.laid.len() > KEPT {
            let here: HashSet<_> = self.shown.iter().map(|shown| shown.key).collect();
            self.laid.retain(|key, _| here.contains(key));
        }
        let widest = self
            .shown
            .iter()
            .map(|shown| shown.laid.rows[shown.row].end);
        let widest = widest.fold(0., f32::max) + LINE_END;
        self.left = self.whole(self.left.clamp(0., (widest - self.width).max(0.)));
    }

    /// The last line stays at the bottom, unless all of the text fits.
    fn not_past_the_end(&mut self, rope: &Rope) {
        let last = rope.len_lines() - 1;
        // Not worth looking when so many lines are still to come.
        if (last - self.top.0) as f32 * self.row_height() > self.height {
            return;
        }
        let mut key = (last, Self::pieces(rope, last) - 1);
        let mut room = self.height - Self::PAD;
        loop {
            room -= self.tall(rope, key);
            if room <= 0. {
                if (self.top, self.off) > (key, -room) {
                    (self.top, self.off) = (key, self.whole(-room));
                }
                return;
            }
            let Some(before) = Self::before(rope, key) else {
                (self.top, self.off) = ((0, 0), -Self::PAD.min(room).max(0.));
                return;
            };
            key = before;
        }
    }

    pub fn see(&mut self, rope: &Rope, wanted: Option<&Wanted>) -> Seen {
        self.look(rope);
        let row_height = self.row_height();
        let mut seen = Seen::default();
        let chosen = self.chosen.range();
        // What was just found and is chosen.
        let here = wanted.filter(|_| !chosen.is_empty()).and_then(|wanted| {
            let line = Self::line(rope, rope.byte_to_line(chosen.start));
            if chosen.end > line.end || chosen.len() > PIECE {
                return None;
            }
            let text: Cow<str> = rope.byte_slice(chosen.clone()).into();
            (wanted.next_in(&text, 0)? == (0..text.len())).then_some(text)
        });
        let mut done = None;
        for shown in &self.shown {
            let laid = &shown.laid;
            let row = &laid.rows[shown.row];
            let parts = row.parts.iter();
            seen.rows
                .extend(parts.map(|part| (part.x - self.left, shown.y, part.text.clone())));
            let emoji = row.emoji.iter();
            seen.emoji.extend(emoji.map(|(x, y, one)| {
                (
                    self.whole(x - self.left) + one.left / self.scale,
                    self.whole(shown.y + y) - one.above / self.scale,
                    one.clone(),
                )
            }));
            if shown.row == 0 && shown.key.1 == 0 {
                seen.numbers.push((shown.y, shown.key.0 + 1));
            }
            // The rest is for all rows of a piece together.
            if done == Some(shown.key) {
                continue;
            }
            done = Some(shown.key);
            let y = shown.y - shown.row as f32 * row_height;
            let all = Self::range(rope, shown.key);
            let mut mark = |range: Range<usize>, mark: Mark| {
                for (x, row, wide) in boxes(laid, range) {
                    let y = y + row as f32 * row_height;
                    if y + row_height > 0. && y < self.height {
                        seen.marks.push((x - self.left, y, wide, mark));
                    }
                }
            };
            let inside = |range: &Range<usize>| {
                let start = range.start.clamp(all.start, all.end) - all.start;
                start..range.end.clamp(all.start, all.end) - all.start
            };
            if let Some(wanted) = wanted {
                let text: Cow<str> = rope.byte_slice(all.clone()).into();
                for found in wanted.all_in(&text) {
                    if here.is_none() || found.start + all.start != chosen.start {
                        mark(found, Mark::Found);
                    }
                }
            }
            if !chosen.is_empty() && chosen.start < all.end && chosen.end > all.start {
                let kind = if here.is_some() {
                    Mark::Here
                } else {
                    Mark::Chosen
                };
                mark(inside(&chosen), kind);
                let line = Self::line(rope, shown.key.0);
                let ends = all.end == line.end && shown.key.0 + 1 < rope.len_lines();
                if ends && chosen.end >= all.end && here.is_none() {
                    let last = laid.rows.len() - 1;
                    let y = y + last as f32 * row_height;
                    let end = laid.rows[last].end - self.left;
                    seen.marks.push((end, y, LINE_END, Mark::Chosen));
                }
                if let Some(text) = &here
                    && let [(x, row, _)] = boxes(laid, inside(&chosen))[..]
                {
                    let y = y + row as f32 * row_height;
                    seen.over = Some((x - self.left, y, text.as_ref().into()));
                }
            }
        }
        seen.caret = self.caret(rope);
        seen
    }

    fn affinity(&self) -> Affinity {
        match self.at_end {
            true => Affinity::Upstream,
            false => Affinity::Downstream,
        }
    }

    /// Where the caret is within its piece.
    fn place(&mut self, rope: &Rope) -> (Key, f32, usize) {
        let mut key = Self::key_of(rope, self.chosen.caret);
        let mut start = Self::range(rope, key).start;
        // The end of the piece before.
        if self.at_end && start == self.chosen.caret && key.1 > 0 {
            key.1 -= 1;
            start = Self::range(rope, key).start;
        }
        let laid = self.laid(rope, key);
        let index = self.chosen.caret - start;
        let cursor = Cursor::from_byte_index(&laid.layout, index, self.affinity());
        let at = cursor.geometry(&laid.layout, 0.);
        let row = (at.y0 as f32 / self.row_height()).round().max(0.) as usize;
        (key, at.x0 as f32, row.min(laid.rows.len() - 1))
    }

    /// From the top left corner of the view, if it can be seen.
    fn caret(&mut self, rope: &Rope) -> Option<(f32, f32)> {
        let (key, x, row) = self.place(rope);
        let shown = self.shown.iter();
        let shown = shown
            .clone()
            .find(|shown| (shown.key, shown.row) == (key, row))?;
        let y = shown.y;
        let x = self.whole(x - self.left);
        (-1. ..=self.width + 1.).contains(&x).then_some((x, y))
    }

    /// Scrolls as far as it takes to see the caret.
    pub fn reveal(&mut self, rope: &Rope) {
        self.look(rope);
        let row_height = self.row_height();
        let (key, x, row) = self.place(rope);
        let shown = self.shown.iter();
        let shown = shown
            .clone()
            .find(|shown| (shown.key, shown.row) == (key, row));
        match shown.map(|shown| shown.y) {
            Some(y) if y < 0. => self.off += y,
            Some(y) if y + row_height > self.height => self.off += y + row_height - self.height,
            Some(_) => {}
            None => {
                // From somewhere else it comes to the middle, from close by only just in.
                let (line, top) = (key.0 as f32, self.top.0 as f32);
                let y = row as f32 * row_height;
                let rows = self.height / row_height;
                self.top = key;
                self.off = match line - top {
                    away if away < 0. && away > -3. => y,
                    away if away > 0. && away < rows + 3. => y + row_height - self.height,
                    _ => y - (self.height - row_height) / 2.,
                };
            }
        }
        if !self.wrap {
            let room = (self.width / 4.).min(self.row_height() * 2.);
            if x - self.left < 0. {
                self.left = x - room;
            } else if x - self.left > self.width - LINE_END {
                self.left = x - self.width + room;
            }
        }
        self.look(rope);
    }

    pub fn scroll(&mut self, sideways: f32, down: f32) {
        self.off += down;
        if !self.wrap {
            self.left += sideways;
        }
    }

    // ---- The scroll bar

    /// How high everything is, about, how much of it can be seen, and where it is, in rows.
    pub fn bar(&mut self, rope: &Rope) -> (f32, f32, f32) {
        let (height, row) = (self.height, self.row_height());
        if let Some(rows) = self.rows(rope) {
            let above: usize = rows[..self.first(rope)].iter().sum();
            let all: usize = rows.iter().sum();
            let all = all as f32 * row + 2. * Self::PAD;
            return (all, height, above as f32 * row + self.off + Self::PAD);
        }
        if !self.wrap {
            let all = rope.len_lines() as f32 * row + 2. * Self::PAD;
            return (all, height, self.top.0 as f32 * row + self.off + Self::PAD);
        }
        // By how much of the text it is.
        let range = Self::range(rope, self.top);
        let part = self.off.max(0.) / self.tall(rope, self.top);
        let at = range.start as f32 + range.len() as f32 * part;
        let last = self.shown.last().map(|shown| {
            let end = &shown.laid.rows[shown.row].range.end;
            Self::range(rope, shown.key).start + end
        });
        let seen = (last.unwrap_or_default() as f32 - at).max(1.);
        let all = rope.len_bytes() as f32;
        (height * all / seen, height, height * at / seen)
    }

    /// How many rows each line has, if it isn't too much to find out.
    fn rows(&mut self, rope: &Rope) -> Option<Vec<usize>> {
        let lines = rope.len_lines();
        if rope.len_bytes() > SHORT || lines > KEPT {
            return None;
        }
        let mut rows = Vec::with_capacity(lines);
        let mut next = Some((0, 0));
        while let Some(key) = next {
            rows.push(self.laid(rope, key).rows.len());
            next = Self::after(rope, key);
        }
        Some(rows)
    }

    /// Which piece the first one on the screen is, counted from the start.
    fn first(&self, rope: &Rope) -> usize {
        let before: usize = (0..self.top.0).map(|line| Self::pieces(rope, line)).sum();
        before + self.top.1
    }

    /// The scroll bar was dragged: 0 is the start, 1 the end.
    pub fn go(&mut self, rope: &Rope, part: f32) {
        let part = part.clamp(0., 1.);
        let row = self.row_height();
        if let Some(rows) = self.rows(rope) {
            let all: usize = rows.iter().sum();
            let far = (all as f32 * row + 2. * Self::PAD - self.height).max(0.);
            (self.top, self.off) = ((0, 0), far * part - Self::PAD);
        } else if !self.wrap {
            let all = rope.len_lines() as f32 * row + 2. * Self::PAD;
            let at = (all - self.height).max(0.) * part - Self::PAD;
            let line = (at / row).max(0.) as usize;
            self.top = (line.min(rope.len_lines() - 1), 0);
            self.off = at - self.top.0 as f32 * row;
        } else if part == 1. {
            self.top = Self::key_of(rope, rope.len_bytes());
            self.off = self.tall(rope, self.top);
        } else {
            let byte = (rope.len_bytes() as f64 * f64::from(part)) as usize;
            self.top = Self::key_of(rope, byte);
            let range = Self::range(rope, self.top);
            let inside = (byte - range.start) as f32 / range.len().max(1) as f32;
            self.off = inside * self.tall(rope, self.top);
        }
    }

    // ---- The caret

    /// The letter at a place in the view.
    fn at(&mut self, rope: &Rope, x: f32, y: f32) -> (usize, bool) {
        if self.shown.is_empty() {
            self.look(rope);
        }
        let shown = self
            .shown
            .iter()
            .rposition(|shown| shown.y <= y)
            .unwrap_or(0);
        let Some(shown) = self.shown.get(shown) else {
            return (0, false);
        };
        let start = Self::range(rope, shown.key).start;
        let y = (shown.row as f32 + 0.5) * self.row_height();
        let cursor = Cursor::from_point(&shown.laid.layout, x + self.left, y);
        let at_end = cursor.affinity() == Affinity::Upstream && self.wraps_at(shown, cursor);
        (start + cursor.index(), at_end)
    }

    fn wraps_at(&self, shown: &Shown, cursor: Cursor) -> bool {
        let rows = &shown.laid.rows;
        shown.row + 1 < rows.len() && rows[shown.row].range.end == cursor.index()
    }

    fn around(&mut self, rope: &Rope, x: f32, y: f32, grain: Grain) -> Range<usize> {
        let (at, _) = self.at(rope, x, y);
        match grain {
            Grain::Letter => at..at,
            Grain::Line => Self::line(rope, rope.byte_to_line(at)),
            Grain::Word => {
                let shown = self
                    .shown
                    .iter()
                    .rposition(|shown| shown.y <= y)
                    .unwrap_or(0);
                let Some(shown) = self.shown.get(shown) else {
                    return at..at;
                };
                let start = Self::range(rope, shown.key).start;
                let y = (shown.row as f32 + 0.5) * self.row_height();
                let word = Selection::word_from_point(&shown.laid.layout, x + self.left, y);
                let word = word.text_range();
                start + word.start..start + word.end
            }
        }
    }

    pub fn press(&mut self, rope: &Rope, x: f32, y: f32, grain: Grain, more: bool) {
        self.goal = None;
        self.grain = grain;
        if more {
            let from = self.chosen.from;
            self.held = from..from;
            self.drag(rope, x, y);
            return;
        }
        self.held = self.around(rope, x, y, grain);
        self.chosen = Chosen {
            from: self.held.start,
            caret: self.held.end,
        };
        self.at_end = grain == Grain::Letter && self.at(rope, x, y).1;
    }

    pub fn drag(&mut self, rope: &Rope, x: f32, y: f32) {
        let to = self.around(rope, x, y, self.grain);
        self.chosen = if to.start < self.held.start {
            Chosen {
                from: self.held.end,
                caret: to.start,
            }
        } else {
            Chosen {
                from: self.held.start,
                caret: to.end.max(self.held.end),
            }
        };
        self.at_end = self.grain == Grain::Letter && self.at(rope, x, y).1;
    }

    /// Whether this place in the view is on something that is chosen.
    pub fn is_chosen(&mut self, rope: &Rope, x: f32, y: f32) -> bool {
        let (at, _) = self.at(rope, x, y);
        !self.chosen.is_empty() && self.chosen.range().contains(&at)
    }

    pub fn choose(&mut self, chosen: Chosen) {
        self.chosen = chosen;
        self.goal = None;
        self.at_end = false;
    }

    pub fn go_to(&mut self, rope: &Rope, how: Move, more: bool) {
        let before = self.chosen.range();
        let goal = self.goal.take();
        let mut at_end = false;
        let to = match how {
            // Without Shift, the arrows go to the ends of what is chosen first.
            Move::Left if !more && !before.is_empty() => before.start,
            Move::Right if !more && !before.is_empty() => before.end,
            Move::Left => self.step(rope, false, false),
            Move::Right => self.step(rope, true, false),
            Move::WordLeft => self.step(rope, false, true),
            Move::WordRight => self.step(rope, true, true),
            Move::Start => 0,
            Move::End => rope.len_bytes(),
            Move::RowStart | Move::RowEnd => {
                let (key, _, row) = self.place(rope);
                let start = Self::range(rope, key).start;
                let laid = self.laid(rope, key);
                let range = &laid.rows[row].range;
                if how == Move::RowStart {
                    start + range.start
                } else {
                    at_end = row + 1 < laid.rows.len();
                    start + range.end
                }
            }
            Move::Up | Move::Down | Move::PageUp | Move::PageDown => {
                let (_, x, _) = self.place(rope);
                let x = goal.unwrap_or(x);
                self.goal = Some(x);
                let page = (self.height / self.row_height()) as usize;
                let rows = match how {
                    Move::Up | Move::Down => 1,
                    _ => page.saturating_sub(1).max(1),
                };
                let down = matches!(how, Move::Down | Move::PageDown);
                if rows > 1 {
                    let by = rows as f32 * self.row_height();
                    self.off += if down { by } else { -by };
                }
                let (to, end) = self.rows_away(rope, x, rows, down);
                at_end = end;
                to
            }
        };
        self.chosen = Chosen {
            from: if more { self.chosen.from } else { to },
            caret: to,
        };
        self.at_end = at_end;
    }

    /// So many rows up or down from the caret.
    fn rows_away(&mut self, rope: &Rope, x: f32, rows: usize, down: bool) -> (usize, bool) {
        let (mut key, _, mut row) = self.place(rope);
        for _ in 0..rows {
            if down && row + 1 < self.laid(rope, key).rows.len() {
                row += 1;
            } else if !down && row > 0 {
                row -= 1;
            } else if down {
                match Self::after(rope, key) {
                    Some(after) => (key, row) = (after, 0),
                    None => return (rope.len_bytes(), false),
                }
            } else {
                match Self::before(rope, key) {
                    Some(before) => {
                        key = before;
                        row = self.laid(rope, key).rows.len() - 1;
                    }
                    None => return (0, false),
                }
            }
        }
        let laid = self.laid(rope, key);
        let y = (row as f32 + 0.5) * self.row_height();
        let cursor = Cursor::from_point(&laid.layout, x, y);
        let wraps = row + 1 < laid.rows.len() && laid.rows[row].range.end == cursor.index();
        let at_end = wraps && cursor.affinity() == Affinity::Upstream;
        (Self::range(rope, key).start + cursor.index(), at_end)
    }

    /// The next place for the caret, as it looks: in Arabic, right goes back.
    fn step(&mut self, rope: &Rope, right: bool, word: bool) -> usize {
        let key = Self::key_of(rope, self.chosen.caret);
        let start = Self::range(rope, key).start;
        let laid = self.laid(rope, key);
        let index = self.chosen.caret - start;
        let cursor = Cursor::from_byte_index(&laid.layout, index, self.affinity());
        let layout = &laid.layout;
        let mut next = match (right, word) {
            (true, false) => cursor.next_visual(layout),
            (false, false) => cursor.previous_visual(layout),
            (true, true) => cursor.next_visual_word(layout),
            (false, true) => cursor.previous_visual_word(layout),
        };
        // The end of a row and the start of the next one are the same place.
        if next.index() == index && !word {
            next = match right {
                true => next.next_visual(layout),
                false => next.previous_visual(layout),
            };
        }
        if next.index() != index {
            return start + next.index();
        }
        let forward = right != layout.is_rtl();
        match forward {
            true => self.after_letter(rope, self.chosen.caret),
            false => self.before_letter(rope, self.chosen.caret),
        }
    }

    /// Where the letter before this place starts, with all that belongs to it: the end of a line,
    /// an accent, the parts of an emoji.
    pub fn before_letter(&mut self, rope: &Rope, at: usize) -> usize {
        if at == 0 {
            return 0;
        }
        let key = Self::key_of(rope, at - 1);
        let start = Self::range(rope, key).start;
        let laid = self.laid(rope, key);
        let cursor = Cursor::from_byte_index(&laid.layout, at - start, Affinity::Downstream);
        let letter = cursor.logical_clusters(&laid.layout)[0].map(|letter| letter.text_range());
        match letter {
            Some(range) if range.end == at - start && !range.is_empty() => start + range.start,
            _ => rope.char_to_byte(rope.byte_to_char(at) - 1),
        }
    }

    pub fn after_letter(&mut self, rope: &Rope, at: usize) -> usize {
        if at >= rope.len_bytes() {
            return rope.len_bytes();
        }
        let key = Self::key_of(rope, at);
        let start = Self::range(rope, key).start;
        let laid = self.laid(rope, key);
        let cursor = Cursor::from_byte_index(&laid.layout, at - start, Affinity::Downstream);
        let letter = cursor.logical_clusters(&laid.layout)[1].map(|letter| letter.text_range());
        match letter {
            Some(range) if range.start == at - start && !range.is_empty() => start + range.end,
            _ => rope.char_to_byte(rope.byte_to_char(at) + 1),
        }
    }

    /// What Ctrl+Backspace or Ctrl+Delete takes.
    pub fn word_at(&mut self, rope: &Rope, forward: bool) -> Range<usize> {
        let caret = self.chosen.caret;
        let key = Self::key_of(rope, caret);
        let start = Self::range(rope, key).start;
        let laid = self.laid(rope, key);
        let cursor = Cursor::from_byte_index(&laid.layout, caret - start, Affinity::Downstream);
        let to = match forward {
            true => cursor.next_logical_word(&laid.layout),
            false => cursor.previous_logical_word(&laid.layout),
        };
        let to = start + to.index();
        match forward {
            true if to > caret => caret..to,
            true => caret..self.after_letter(rope, caret),
            false if to < caret => to..caret,
            false => self.before_letter(rope, caret)..caret,
        }
    }
}

/// Whether a row has something in it that goes from right to left.
fn line_is_mixed(line: &parley::Line<'_, ()>) -> bool {
    line.runs().any(|run| run.is_rtl())
}

/// Where these letters start on the screen, from left.
fn left_of(layout: &Layout<()>, range: Range<usize>) -> f32 {
    let from = Cursor::from_byte_index(layout, range.start, Affinity::Downstream);
    let to = Cursor::from_byte_index(layout, range.end, Affinity::Upstream);
    let boxes = Selection::new(from, to).geometry(layout);
    let left = boxes.iter().map(|(area, _)| area.x0 as f32);
    left.reduce(f32::min).unwrap_or_default()
}

/// The places of these letters: where from left, in which row, and how wide.
fn boxes(laid: &Laid, range: Range<usize>) -> Vec<(f32, usize, f32)> {
    let layout = &laid.layout;
    let from = Cursor::from_byte_index(layout, range.start, Affinity::Downstream);
    let to = Cursor::from_byte_index(layout, range.end, Affinity::Upstream);
    let boxes = Selection::new(from, to).geometry(layout);
    let boxes = boxes.into_iter().map(|(area, row)| {
        let wide = area.x1 - area.x0;
        (area.x0 as f32, row, wide as f32)
    });
    boxes.filter(|(_, _, wide)| *wide > 0.).collect()
}
