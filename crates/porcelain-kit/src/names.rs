//! File names that are too long: a second line where there is room for one, and otherwise a cut in
//! the middle, so that the ending can always be read.
//!
//! Slint can only cut the end. So names are measured here, with the engine and the fonts that
//! Slint draws them with. It is only asked for the files that can be seen.

use parley::fontique;
use parley::style::{FontFamily, FontFamilyName, GenericFamily, StyleProperty};
use slint::SharedString;
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;

/// What stands for the part that was cut out.
const CUT: &str = "…";

/// How many names are remembered. More than fit on a screen: while scrolling, Slint asks for all of
/// them again at every row.
const KEPT: usize = 2000;

/// A name, the size of its letters, its room and its lines.
type Asked = (SharedString, u32, u32, i32);

struct Ruler {
    fonts: parley::FontContext,
    layouts: parley::LayoutContext<()>,
    known: HashMap<Asked, SharedString>,
}

thread_local! {
    static RULER: RefCell<Option<Ruler>> = const { RefCell::new(None) };
}

/// Shares Slint's fonts. `connect!` calls it, because they can't be asked for while Slint is
/// drawing.
pub fn ready() {
    RULER.with_borrow_mut(|ruler| {
        ruler.get_or_insert_with(|| Ruler {
            fonts: parley::FontContext {
                collection: slint::fontique_012::shared_collection(),
                source_cache: fontique::SourceCache::default(),
            },
            layouts: parley::LayoutContext::new(),
            known: HashMap::new(),
        });
    });
}

/// A character as people see it, like "é" or a flag, and how wide it is.
#[derive(Clone, Copy)]
struct Letter<'a> {
    text: &'a str,
    wide: f32,
}

impl Ruler {
    fn letters<'a>(&mut self, text: &'a str, size: f32) -> Vec<Letter<'a>> {
        let mut builder = self
            .layouts
            .ranged_builder(&mut self.fonts, text, 1., false);
        let families = [
            FontFamilyName::named(porcelain_theme::font::FAMILY),
            // Where Slint looks for what our font doesn't have.
            FontFamilyName::Generic(GenericFamily::SystemUi),
            FontFamilyName::Generic(GenericFamily::SansSerif),
        ];
        builder.push_default(FontFamily::List(Cow::Borrowed(&families)));
        builder.push_default(StyleProperty::FontSize(size));
        let mut layout = builder.build(text);
        layout.break_all_lines(None);
        let mut letters: Vec<_> = layout
            .lines()
            .flat_map(|line| line.runs())
            .flat_map(|run| run.clusters())
            .map(|letter| (letter.text_range(), letter.advance()))
            .collect();
        // Runs come in the order they are drawn in, which is another one in Arabic.
        letters.sort_by_key(|(range, _)| range.start);
        letters
            .into_iter()
            .map(|(range, wide)| Letter {
                text: &text[range],
                wide,
            })
            .collect()
    }

    fn wide(&mut self, text: &str, size: f32) -> f32 {
        self.letters(text, size).iter().map(|l| l.wide).sum()
    }

    fn fit(&mut self, name: &str, size: f32, room: f32, two: bool) -> SharedString {
        // A name can hold line breaks and other things that can't be shown.
        let name = if name.contains(|c: char| c.is_control()) {
            Cow::Owned(name.replace(|c: char| c.is_control(), " "))
        } else {
            Cow::Borrowed(name)
        };
        let letters = self.letters(&name, size);
        if letters.iter().map(|l| l.wide).sum::<f32>() <= room {
            return name.as_ref().into();
        }
        let dots = self.wide(CUT, size);
        // Letters look a little different next to a cut, in Arabic a lot: measure what came out.
        let mut fitted = String::new();
        for less in [0., 1., 2., 4., 8., 16.] {
            fitted = split(&letters, dots, room - less, two);
            if fitted.lines().all(|line| self.wide(line, size) <= room) {
                break;
            }
        }
        fitted.into()
    }
}

/// `name` in at most `lines` lines (one or two) that fit into `room`, in letters of `size`.
pub fn fit(name: &SharedString, size: f32, room: f32, lines: i32) -> SharedString {
    if room <= 0. {
        return name.clone();
    }
    RULER.with_borrow_mut(|ruler| {
        let Some(ruler) = ruler else {
            return name.clone();
        };
        let asked = (name.clone(), size.to_bits(), room.to_bits(), lines);
        if let Some(known) = ruler.known.get(&asked) {
            return known.clone();
        }
        let fitted = ruler.fit(name, size, room, lines > 1);
        if ruler.known.len() >= KEPT {
            ruler.known.clear();
        }
        ruler.known.insert(asked, fitted.clone());
        fitted
    })
}

/// How many letters at the end say what kind of file it is, with the dot: 4 for ".jpg", 0 for none.
fn ending(letters: &[Letter]) -> usize {
    let after = |letters: &[Letter]| {
        let kind = letters.iter().rev().take_while(|l| l.text != ".").count();
        let dot = letters.len().checked_sub(kind + 1)?;
        let real =
            (1..=10).contains(&kind) && dot > 0 && letters[dot - 1..].iter().all(|l| l.text != " ");
        real.then_some(kind + 1)
    };
    let last = after(letters).unwrap_or(0);
    // ".tar.gz" is one ending.
    let before = &letters[..letters.len() - last];
    let tar = last > 0 && before.len() > 4 && {
        let four: String = before[before.len() - 4..].iter().map(|l| l.text).collect();
        four == ".tar"
    };
    if tar { last + 4 } else { last }
}

/// May a line end before each letter? After a space, a hyphen or a dot, and on both sides of an
/// underscore; not inside a date or a number, and not in
/// the ending.
fn line_ends(letters: &[Letter], ending: usize) -> Vec<bool> {
    let text = |i: usize| letters.get(i).map_or("", |l| l.text);
    let digit = |i: usize| text(i).starts_with(|c: char| c.is_ascii_digit());
    let body = letters.len() - ending;
    (0..letters.len())
        .map(|i| {
            let kept = i == 0 || i >= body;
            !kept
                && match text(i - 1) {
                    " " | "_" => true,
                    "-" | "." => !(digit(i) && i > 1 && digit(i - 2)),
                    _ => text(i) == "_",
                }
        })
        .collect()
}

/// The start of a name, perhaps a cut, and its end.
struct Pieces<'a> {
    letters: Vec<Letter<'a>>,
    ends: Vec<bool>,
    ending: usize,
}

impl Pieces<'_> {
    fn line(&self, from: usize, to: usize) -> &[Letter<'_>] {
        let mut line = &self.letters[from..to];
        while let [rest @ .., last] = line
            && last.text == " "
        {
            line = rest;
        }
        while let [first, rest @ ..] = line
            && first.text == " "
        {
            line = rest;
        }
        line
    }

    /// In one line, or two if there may be two and that is enough.
    fn lines(&self, room: f32, two: bool) -> Option<String> {
        let all = self.letters.len();
        let fits = |from, to| {
            let mut wide = 0.;
            self.line(from, to).iter().all(|l| {
                wide += l.wide;
                wide <= room
            })
        };
        let text = |from, to| {
            self.line(from, to)
                .iter()
                .map(|l| l.text)
                .collect::<String>()
        };
        if fits(0, all) {
            return Some(text(0, all));
        }
        if !two {
            return None;
        }
        // As far as whole words go. A word that is too long by itself breaks anywhere before its
        // ending, which takes two letters along.
        let most = (1..all).take_while(|to| fits(0, *to)).last()?;
        let at = (1..=most)
            .rev()
            .find(|at| self.ends[*at])
            .unwrap_or(most.min(all.saturating_sub(self.ending + 2)).max(1));
        fits(at, all).then(|| text(0, at) + "\n" + &text(at, all))
    }
}

fn split(letters: &[Letter], dots: f32, room: f32, two: bool) -> String {
    let all = letters.len();
    let ending = ending(letters);
    let ends = line_ends(letters, ending);
    let whole = Pieces {
        letters: letters.to_vec(),
        ends: ends.clone(),
        ending,
    };
    if let Some(lines) = whole.lines(room, two) {
        return lines;
    }
    let cut = Letter {
        text: CUT,
        wide: dots,
    };
    let most = room * if two { 2. } else { 1. };
    // A little more of the start than of the end.
    let share = if two { 0.4 } else { 0.45 };
    for keep in (ending + 1..all).rev() {
        // The ending never stands alone.
        let least = (ending + 2).min(keep - 1);
        let tail = least.max((keep as f32 * share) as usize);
        let (mut head, mut from) = (keep - tail, all - tail);
        // Rather a whole word after the cut than the last letters of one.
        if !ends.get(from).is_none_or(|end| *end)
            && let Some(word) =
                (from + 1..=from + 3).find(|i| all - i.min(&all) >= least && ends[*i])
        {
            head += word - from;
            from = word;
        }
        // What stands between words goes with the cut.
        let between = |i: usize| matches!(letters[i].text, " " | "." | "-" | "_");
        while head > 1 && between(head - 1) {
            head -= 1;
        }
        while from + 1 < all - ending && between(from) {
            from += 1;
        }
        let kept = letters[..head].iter().chain(&letters[from..]);
        // Far too long: no need to try.
        if kept.map(|l| l.wide).sum::<f32>() > most {
            continue;
        }
        let mut pieces = Pieces {
            letters: letters[..head].to_vec(),
            ends: ends[..head].to_vec(),
            ending,
        };
        pieces.letters.push(cut);
        pieces.ends.push(false);
        pieces.letters.extend(&letters[from..]);
        pieces.ends.extend(&ends[from..]);
        // Also right after the cut.
        if let Some(end) = pieces.ends.get_mut(head + 1) {
            *end = true;
        }
        if let Some(lines) = pieces.lines(room, two) {
            return lines;
        }
    }
    // Hardly any room: only what kind of file it is, or as much of the start as Slint can show.
    let kind = &letters[all - ending..];
    if ending > 0 && dots + kind.iter().map(|l| l.wide).sum::<f32>() <= room {
        std::iter::once(CUT)
            .chain(kind.iter().map(|l| l.text))
            .collect()
    } else {
        letters.iter().map(|l| l.text).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every letter is one wide, so the rules can be seen by counting.
    fn cut(name: &str, room: usize, two: bool) -> String {
        let letters: Vec<_> = name
            .char_indices()
            .map(|(i, c)| Letter {
                text: &name[i..i + c.len_utf8()],
                wide: 1.,
            })
            .collect();
        split(&letters, 1., room as f32, two)
    }

    #[test]
    fn two_lines_before_a_cut() {
        for (name, lines) in [
            ("Holiday in Norway 2026", "Holiday in\nNorway 2026"),
            ("Contact sheet.pdf", "Contact\nsheet.pdf"),
            (
                "Soundtrack_final_version_2.flac",
                "Soundtrack_final\n_version_2.flac",
            ),
            ("Donaudampfschifffahrt.odt", "Donaudampfschiff\nfahrt.odt"),
            ("Dampfschifffahrt.odt", "Dampfschifffah\nrt.odt"),
            // Not inside a date, nor right before the ending.
            ("Screenshot 2026-12-24.png", "Screenshot\n2026-12-24.png"),
            ("northern-lights1.jpg", "northern-\nlights1.jpg"),
        ] {
            assert_eq!(cut(name, 16, true), lines);
        }
        assert_eq!(
            cut("Screenshot 2026-12-24 at 18.05.12.png", 15, true),
            "Screenshot\n2026…05.12.png"
        );
        assert_eq!(
            cut("Invoice December 2026.pdf", 14, true),
            "Invoice Decem…\n2026.pdf"
        );
    }

    #[test]
    fn one_line_keeps_the_ending() {
        for (name, line) in [
            ("northern-lights-over-iceland.jpg", "northern-li…land.jpg"),
            ("backup of everything.tar.gz", "backup of…ng.tar.gz"),
            // Not an ending: a folder's name with a dot in it.
            (
                "Mr. Smith and the very long evening",
                "Mr. Smith an…evening",
            ),
        ] {
            assert_eq!(cut(name, 20, false), line);
        }
    }

    #[test]
    fn hardly_any_room() {
        assert_eq!(cut("Holiday.jpeg", 6, false), "….jpeg");
        // Slint makes "Hol…" of it.
        assert_eq!(cut("Holiday.jpeg", 4, false), "Holiday.jpeg");
        assert_eq!(cut("Holiday.jpeg", 4, true), "Holiday.jpeg");
    }

    #[test]
    fn the_ending_stays_at_any_width() {
        let name = "A rather long name_with-all.sorts of 2026-12-24 things.jpeg";
        for two in [false, true] {
            for room in 6..60 {
                let lines = cut(name, room, two);
                assert!(lines.ends_with(".jpeg"), "{room}: {lines}");
                assert!(
                    lines.lines().count() <= 1 + usize::from(two),
                    "{room}: {lines}"
                );
                for line in lines.lines() {
                    assert!(line.chars().count() <= room, "{room}: {lines}");
                    assert_eq!(line.trim(), line, "{room}: {lines}");
                }
                // Nothing is made up: a start and an end of the name.
                let joined = lines.replace(['\n', ' '], "");
                let (start, end) = joined.split_once(CUT).unwrap_or((&joined, ""));
                let name = name.replace(' ', "");
                assert!(
                    name.starts_with(start) && name.ends_with(end),
                    "{room}: {lines}"
                );
            }
        }
    }
}
