//! From loose letters to lines and words. A PDF only says where each letter is; the spaces between
//! words and the ends of lines are often left out.

use std::ops::Range;

use unicode_normalization::UnicodeNormalization as _;
use unicode_normalization::char::is_combining_mark;

use crate::{Letters, Rect};

/// Compared with the height of the letters: a gap that is a space.
const GAP: f32 = 0.17; // not a design value
/// So far back on the same line is another line.
const BACK: f32 = 0.6; // not a design value

#[derive(Clone, Copy, Debug)]
struct Letter {
    /// Where it ends in the text.
    end: u32,
    place: Rect,
    line: u32,
}

/// The text of a page. Places in it are counted in letters, from 0 to `len`.
#[derive(Clone, Debug, Default)]
pub struct Words {
    text: String,
    all: Vec<Letter>,
}

impl Words {
    pub fn new(letters: &Letters) -> Self {
        let mut words = Self::default();
        let mut line = 0;
        let mut start = 0;
        for &(end, place) in &letters.all {
            let one = &letters.text[start as usize..end as usize];
            start = end;
            let empty = one.trim().is_empty();
            if one.is_empty() || one.chars().all(char::is_control) || words.twice(one, place) {
                continue;
            }
            if let Some(last) = words.all.last().copied() {
                let high = last.place.height.min(place.height).max(1.);
                let shared = last.place.bottom().min(place.bottom()) - last.place.y.max(place.y);
                let same = shared > high / 2. && place.x > last.place.x - high * BACK;
                let gap = place.x - last.place.right();
                let spaced = words.text.ends_with(char::is_whitespace);
                if !same {
                    let at = Rect {
                        x: last.place.right(),
                        width: 0.,
                        ..last.place
                    };
                    words.push("\n", at, line);
                    line += 1;
                } else if gap > high * GAP && !spaced && !empty {
                    let between = Rect {
                        x: last.place.right(),
                        width: gap,
                        ..last.place
                    };
                    words.push(" ", between, line);
                }
            }
            words.push(if empty { " " } else { one }, place, line);
        }
        words
    }

    /// Bold is sometimes written by drawing the letters again, a little to the side.
    fn twice(&self, one: &str, place: Rect) -> bool {
        let near = place.height * 0.06;
        (self.all.len().saturating_sub(100)..self.all.len()).any(|i| {
            let other = self.all[i].place;
            (other.x - place.x).abs() < near
                && (other.y - place.y).abs() < near
                && self.letter(i) == one
        })
    }

    fn push(&mut self, one: &str, place: Rect, line: u32) {
        self.text.push_str(one);
        let end = self.text.len() as u32;
        self.all.push(Letter { end, place, line });
    }

    fn start(&self, at: usize) -> usize {
        match at.min(self.all.len()) {
            0 => 0,
            at => self.all[at - 1].end as usize,
        }
    }

    fn letter(&self, at: usize) -> &str {
        &self.text[self.start(at)..self.start(at + 1)]
    }

    pub fn len(&self) -> usize {
        self.all.len()
    }

    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }

    pub fn text(&self, range: Range<usize>) -> String {
        let text = &self.text[self.start(range.start)..self.start(range.end)];
        let lines: Vec<_> = text.split('\n').map(str::trim_end).collect();
        lines.join("\n")
    }

    /// Whether there is one this close to the side, so that a line can be chosen from its margin.
    pub fn is_near(&self, x: f32, y: f32, reach: f32) -> bool {
        self.all.iter().any(|letter| {
            let place = letter.place;
            (place.x - reach..place.right() + reach).contains(&x)
                && (place.y..place.bottom()).contains(&y)
        })
    }

    /// The letter that is nearest. Its line counts for more than how far along it is.
    fn nearest(&self, x: f32, y: f32) -> Option<usize> {
        let far = |place: Rect| {
            let across = (place.x - x).max(x - place.right()).max(0.);
            let down = (place.y - y).max(y - place.bottom()).max(0.);
            across + down * 4.
        };
        let all = self.all.iter().enumerate();
        let near = all.min_by(|a, b| far(a.1.place).total_cmp(&far(b.1.place)));
        near.map(|(i, _)| i)
    }

    /// Between which letters a mouse here puts the start or the end of what is chosen.
    pub fn between(&self, x: f32, y: f32) -> usize {
        let Some(near) = self.nearest(x, y) else {
            return 0;
        };
        let place = self.all[near].place;
        near + usize::from(x > place.x + place.width / 2. && self.letter(near) != "\n")
    }

    pub fn word(&self, x: f32, y: f32) -> Range<usize> {
        let Some(near) = self.nearest(x, y) else {
            return 0..0;
        };
        let part = |i: usize| {
            self.letter(i)
                .chars()
                .all(|c| c.is_alphanumeric() || c == '_')
        };
        if !part(near) {
            return near..near + usize::from(self.letter(near) != "\n");
        }
        let start = (0..near).rev().find(|&i| !part(i)).map_or(0, |i| i + 1);
        let end = (near..self.len()).find(|&i| !part(i));
        start..end.unwrap_or(self.len())
    }

    pub fn line(&self, x: f32, y: f32) -> Range<usize> {
        let Some(near) = self.nearest(x, y) else {
            return 0..0;
        };
        let line = self.all[near].line;
        let start = self.all.partition_point(|letter| letter.line < line);
        let end = self.all.partition_point(|letter| letter.line <= line);
        start..end - usize::from(end > start && self.letter(end - 1) == "\n")
    }

    /// What to color: one for each line, or more where a line has a wide gap.
    pub fn areas(&self, range: Range<usize>) -> Vec<Rect> {
        let range = range.start.min(self.len())..range.end.min(self.len());
        let mut areas: Vec<Rect> = Vec::new();
        let mut line = None;
        for letter in &self.all[range] {
            match areas.last_mut() {
                Some(last) if line == Some(letter.line) => *last = last.with(letter.place),
                _ => areas.push(letter.place),
            }
            line = Some(letter.line);
        }
        areas.retain(|area| area.width > 0.);
        areas
    }

    /// What finding looks through. Small enough to keep for every page.
    pub fn index(&self) -> Index {
        let mut index = Index::default();
        for i in 0..self.len() {
            let one = self.letter(i);
            // A word that goes on in the next line.
            let broken = one == "-" && i > 0 && i + 1 < self.len() && self.letter(i + 1) == "\n";
            let after = i > 1 && one == "\n" && self.letter(i - 1) == "-";
            if (broken && self.letter(i - 1).chars().all(char::is_alphabetic)) || after {
                continue;
            }
            let before = index.text.len();
            fold(one, &mut index.text);
            let added = index.text.len() - before;
            index.of.extend(std::iter::repeat_n(i as u32, added));
        }
        index
    }
}

/// Without what makes no difference: large letters, accents, joined letters, kinds of spaces.
fn fold(text: &str, to: &mut String) {
    for one in text.nfkd().filter(|one| !is_combining_mark(*one)) {
        if one.is_whitespace() {
            if !to.ends_with(' ') {
                to.push(' ');
            }
        } else if one != '\u{ad}' {
            to.extend(one.to_lowercase());
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Index {
    text: String,
    /// For each byte, which letter it is from.
    of: Vec<u32>,
}

/// What is looked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wanted(String);

impl Wanted {
    pub fn new(text: &str) -> Option<Self> {
        let mut wanted = String::new();
        fold(text.trim(), &mut wanted);
        (!wanted.is_empty()).then_some(Self(wanted))
    }
}

impl Index {
    pub fn find(&self, wanted: &Wanted) -> Vec<Range<usize>> {
        let all = self.text.match_indices(&wanted.0);
        let of = |i: usize| self.of[i] as usize;
        all.map(|(at, found)| of(at)..of(at + found.len() - 1) + 1)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ten points high, six wide, and each line fifteen under the one before.
    fn page(lines: &[&str]) -> Words {
        let mut letters = Letters::default();
        for (y, line) in lines.iter().enumerate() {
            for (x, one) in line.chars().enumerate() {
                // An underscore is a gap that the file says nothing about.
                if one == '_' {
                    continue;
                }
                letters.text.push(one);
                let place = Rect {
                    x: x as f32 * 6.,
                    y: y as f32 * 15.,
                    width: 6.,
                    height: 10.,
                };
                letters.all.push((letters.text.len() as u32, place));
            }
        }
        Words::new(&letters)
    }

    fn found(page: &Words, wanted: &str) -> Vec<String> {
        let all = page.index().find(&Wanted::new(wanted).unwrap());
        all.into_iter().map(|range| page.text(range)).collect()
    }

    #[test]
    fn letters_become_lines_and_words() {
        let page = page(&["Hello_there", "you all"]);
        assert_eq!(page.text(0..page.len()), "Hello there\nyou all");
        assert_eq!(page.text(page.word(8. * 6., 5.)), "there");
        assert_eq!(page.text(page.word(1., 20.)), "you");
        assert_eq!(page.text(page.line(1., 20.)), "you all");
        assert_eq!(page.text(page.line(1., 5.)), "Hello there");
        // From the middle of a line to far under the last one.
        let range = page.between(6. * 6. + 1., 5.)..page.between(500., 900.);
        assert_eq!(page.text(range.clone()), "there\nyou all");
        let areas = page.areas(range);
        assert_eq!(areas.len(), 2);
        assert_eq!((areas[0].x, areas[0].width), (36., 30.));
        assert!(page.is_near(-5., 1., 6.) && !page.is_near(1., 12., 6.));
        assert!(!page.is_near(-5., 1., 0.));
    }

    #[test]
    fn nothing_on_a_page_is_fine() {
        let page = page(&[]);
        assert_eq!(page.between(5., 5.), 0);
        assert_eq!(page.word(5., 5.), 0..0);
        assert!(page.areas(0..0).is_empty() && page.is_empty());
        assert!(page.index().find(&Wanted::new("a").unwrap()).is_empty());
    }

    #[test]
    fn finds_whatever_way_it_is_written() {
        let page = page(&[
            "Příliš žluťoučký",
            "ﬁnd a long-",
            "er word and find",
            "it here",
        ]);
        assert_eq!(found(&page, "prilis"), ["Příliš"]);
        assert_eq!(found(&page, "ŽLUŤ"), ["žluť"]);
        // Joined letters, a word in two lines, words over the end of a line.
        assert_eq!(found(&page, "find"), ["ﬁnd", "find"]);
        assert_eq!(found(&page, "longer"), ["long-\ner"]);
        assert_eq!(found(&page, "find  it"), ["find\nit"]);
        assert_eq!(Wanted::new("  "), None);
    }

    #[test]
    fn bold_by_drawing_twice_is_read_once() {
        let mut letters = Letters::default();
        for shift in [0., 0.4] {
            for (x, one) in "Bold".chars().enumerate() {
                letters.text.push(one);
                let place = Rect {
                    x: x as f32 * 6. + shift,
                    y: 0.,
                    width: 6.,
                    height: 10.,
                };
                letters.all.push((letters.text.len() as u32, place));
            }
        }
        let page = Words::new(&letters);
        assert_eq!(page.text(0..page.len()), "Bold");
    }
}
