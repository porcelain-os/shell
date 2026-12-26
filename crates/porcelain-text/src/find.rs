//! Finding. What is looked for is always inside of one line.

use std::borrow::Cow;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};

use memchr::memmem;
use ropey::{Rope, RopeSlice};

/// More aren't counted.
pub const MOST: usize = 1_000_000;

/// What is looked for.
#[derive(Clone, Debug)]
pub struct Wanted {
    text: String,
    /// "A" isn't "a".
    exact: bool,
    /// All small, when that makes no difference.
    small: Vec<char>,
    finder: memmem::Finder<'static>,
}

/// The small letter, if it is one letter.
fn small(letter: char) -> char {
    let mut small = letter.to_lowercase();
    match (small.next(), small.next()) {
        (Some(small), None) => small,
        _ => letter,
    }
}

impl Wanted {
    /// `None` if there is nothing to look for.
    pub fn new(text: &str, exact: bool) -> Option<Self> {
        (!text.is_empty()).then(|| Self {
            text: text.to_owned(),
            exact,
            small: text.chars().map(small).collect(),
            finder: memmem::Finder::new(text).into_owned(),
        })
    }

    /// The first one that starts here or later.
    pub fn next_in(&self, line: &str, from: usize) -> Option<Range<usize>> {
        let rest = line.get(from..)?;
        if self.exact {
            let at = from + self.finder.find(rest.as_bytes())?;
            return Some(at..at + self.text.len());
        }
        if self.text.is_ascii() {
            let (bytes, wanted) = (rest.as_bytes(), self.text.as_bytes());
            let first = wanted[0];
            let mut firsts = memchr::memchr2_iter(
                first.to_ascii_lowercase(),
                first.to_ascii_uppercase(),
                bytes,
            );
            let at = firsts.find(|&at| {
                let there = bytes.get(at..at + wanted.len());
                there.is_some_and(|there| there.eq_ignore_ascii_case(wanted))
            })?;
            return Some(from + at..from + at + wanted.len());
        }
        rest.char_indices().find_map(|(at, letter)| {
            if small(letter) != self.small[0] {
                return None;
            }
            let mut letters = rest[at..].chars();
            let mut length = 0;
            for wanted in &self.small {
                let letter = letters.next()?;
                if small(letter) != *wanted {
                    return None;
                }
                length += letter.len_utf8();
            }
            Some(from + at..from + at + length)
        })
    }

    /// All in this line, one after the other.
    pub fn all_in<'a>(&'a self, line: &'a str) -> impl Iterator<Item = Range<usize>> + 'a {
        let mut from = 0;
        std::iter::from_fn(move || {
            let found = self.next_in(line, from)?;
            from = found.end;
            Some(found)
        })
    }
}

fn whole(line: RopeSlice) -> Cow<str> {
    line.into()
}

/// Where all of them start, up to [`MOST`]. `None` if it was stopped.
pub fn all(rope: &Rope, wanted: &Wanted, stop: &AtomicBool) -> Option<Vec<usize>> {
    let mut found = Vec::new();
    let mut start = 0;
    for (i, line) in rope.lines().enumerate() {
        if i % 1024 == 0 && stop.load(Ordering::Relaxed) {
            return None;
        }
        let text = whole(line);
        found.extend(wanted.all_in(&text).map(|range| start + range.start));
        if found.len() >= MOST {
            found.truncate(MOST);
            break;
        }
        start += text.len();
    }
    Some(found)
}

/// The next one that starts at `from` or later, and after the end the first one.
pub fn next(rope: &Rope, wanted: &Wanted, from: usize) -> Option<Range<usize>> {
    let first = rope.byte_to_line(from);
    let start = rope.line_to_byte(first);
    let look = |line: usize, after: usize| {
        let text = whole(rope.get_line(line)?);
        let start = rope.line_to_byte(line);
        let found = wanted.next_in(&text, after)?;
        Some(start + found.start..start + found.end)
    };
    look(first, from - start)
        .or_else(|| (first + 1..rope.len_lines()).find_map(|line| look(line, 0)))
        .or_else(|| (0..=first).find_map(|line| look(line, 0)))
}

/// The last one that ends at `until` or earlier, and before the start the very last one.
pub fn last(rope: &Rope, wanted: &Wanted, until: usize) -> Option<Range<usize>> {
    let first = rope.byte_to_line(until);
    let look = |line: usize, until: usize| {
        let text = whole(rope.get_line(line)?);
        let start = rope.line_to_byte(line);
        let found = wanted.all_in(&text);
        let found = found
            .take_while(|found| start + found.end <= until)
            .last()?;
        Some(start + found.start..start + found.end)
    };
    look(first, until)
        .or_else(|| (0..first).rev().find_map(|line| look(line, usize::MAX)))
        .or_else(|| {
            let lines = first..rope.len_lines();
            lines.rev().find_map(|line| look(line, usize::MAX))
        })
}

/// The text with `with` for each of them, from the first to the end of the last, and how many
/// there were.
pub fn replaced(rope: &Rope, wanted: &Wanted, with: &str) -> Option<(Range<usize>, Rope, usize)> {
    let mut new = ropey::RopeBuilder::new();
    let (mut count, mut first, mut end) = (0, 0, 0);
    // What came since the last one belongs to it only if there is another.
    let mut waits: Vec<Cow<str>> = Vec::new();
    let mut start = 0;
    for line in rope.lines() {
        let text = whole(line);
        let mut at = 0;
        for found in wanted.all_in(&text) {
            if count == 0 {
                first = start + found.start;
            } else {
                waits.drain(..).for_each(|text| new.append(&text));
                new.append(&text[at..found.start]);
            }
            new.append(with);
            at = found.end;
            end = start + found.end;
            count += 1;
        }
        start += text.len();
        if count > 0 {
            waits.push(match text {
                Cow::Borrowed(text) => Cow::Borrowed(&text[at..]),
                Cow::Owned(text) => Cow::Owned(text[at..].to_owned()),
            });
        }
    }
    (count > 0).then(|| (first..end, new.finish(), count))
}

/// How many words there are. A dash alone is none.
pub fn words(rope: &Rope, stop: &AtomicBool) -> Option<usize> {
    let (mut count, mut inside) = (0, false);
    for chunk in rope.chunks() {
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        for letter in chunk.chars() {
            if letter.is_whitespace() {
                inside = false;
            } else if !inside && letter.is_alphanumeric() {
                inside = true;
                count += 1;
            }
        }
    }
    Some(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str, wanted: &str, exact: bool) -> Vec<String> {
        let rope = Rope::from_str(text);
        let wanted = Wanted::new(wanted, exact).unwrap();
        let all = all(&rope, &wanted, &AtomicBool::new(false)).unwrap();
        let all = all.into_iter().map(|at| next(&rope, &wanted, at).unwrap());
        all.map(|range| rope.byte_slice(range).to_string())
            .collect()
    }

    #[test]
    fn finds_what_is_there() {
        let text = "Ferry, ferry\nFERRY žába ŽÁBA";
        assert_eq!(found(text, "ferry", false), ["Ferry", "ferry", "FERRY"]);
        assert_eq!(found(text, "ferry", true), ["ferry"]);
        assert_eq!(found(text, "Žába", false), ["žába", "ŽÁBA"]);
        assert_eq!(found("aaaa", "aa", false).len(), 2);
        assert_eq!(found("İstanbul", "i", false).len(), 0);
        assert!(Wanted::new("", true).is_none());
    }

    #[test]
    fn goes_around_both_ways() {
        let rope = Rope::from_str("x a\nb x x\nc");
        let wanted = Wanted::new("X", false).unwrap();
        let nexts: Vec<_> = [0, 1, 7, 9, 10]
            .map(|from| next(&rope, &wanted, from).unwrap().start)
            .into();
        assert_eq!(nexts, [0, 6, 8, 0, 0]);
        let lasts: Vec<_> = [11, 8, 6, 1, 0]
            .map(|until| last(&rope, &wanted, until).unwrap().start)
            .into();
        assert_eq!(lasts, [8, 6, 0, 0, 8]);
    }

    #[test]
    fn replaces_all() {
        let text = "one ferry\n\nFerry two\nferry\nend";
        let mut rope = Rope::from_str(text);
        let wanted = Wanted::new("ferry", false).unwrap();
        let (range, new, count) = replaced(&rope, &wanted, "boat").unwrap();
        assert_eq!(count, 3);
        rope.remove(rope.byte_to_char(range.start)..rope.byte_to_char(range.end));
        rope.insert(range.start, &new.to_string());
        assert_eq!(rope.to_string(), "one boat\n\nboat two\nboat\nend");
        assert!(replaced(&rope, &wanted, "x").is_none());
    }

    #[test]
    fn counts_words() {
        let text = Rope::from_str("Norway, first week\n\n– Walk at 08:41 – don't\n");
        assert_eq!(words(&text, &AtomicBool::new(false)), Some(7));
    }
}
