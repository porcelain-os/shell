//! The text, and the way back to what it was.

use std::ops::Range;

use ropey::Rope;

/// What is selected, in bytes: from where it began to where the caret is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Chosen {
    pub from: usize,
    pub caret: usize,
}

impl Chosen {
    /// Only the caret.
    pub fn at(caret: usize) -> Self {
        Self { from: caret, caret }
    }

    pub fn range(self) -> Range<usize> {
        self.from.min(self.caret)..self.from.max(self.caret)
    }

    pub fn is_empty(self) -> bool {
        self.from == self.caret
    }
}

/// How something was changed. Letters that are typed one after the other are taken back together,
/// a word at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    Typed,
    Erased,
    Other,
}

/// What a change did to the lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Changed {
    /// From this line on: so many were touched, and are so many now.
    Lines {
        first: usize,
        were: usize,
        are: usize,
    },
    All,
}

/// A long piece shares its memory with the text it came from.
#[derive(Clone, Debug)]
enum Piece {
    Short(Box<str>),
    Long(Rope),
}

impl Piece {
    const SHORT: usize = 4096;

    fn new(text: &str) -> Self {
        if text.len() <= Self::SHORT {
            Self::Short(text.into())
        } else {
            Self::Long(Rope::from_str(text))
        }
    }

    fn of(rope: &Rope, range: Range<usize>) -> Self {
        let part = rope.byte_slice(range);
        if part.len_bytes() <= Self::SHORT {
            Self::Short(part.to_string().into())
        } else {
            Self::Long(part.into())
        }
    }

    fn len(&self) -> usize {
        match self {
            Self::Short(text) => text.len(),
            Self::Long(rope) => rope.len_bytes(),
        }
    }

    fn add(&mut self, text: &str, front: bool) {
        *self = match self {
            Self::Short(own) if front => Self::new(&[text, own].concat()),
            Self::Short(own) => Self::new(&[own, text].concat()),
            Self::Long(rope) => {
                let mut rope = rope.clone();
                let at = if front { 0 } else { rope.len_chars() };
                rope.insert(at, text);
                Self::Long(rope)
            }
        };
    }
}

/// `new` is where `old` was.
#[derive(Clone, Debug)]
struct Change {
    at: usize,
    old: Piece,
    new: Piece,
}

#[derive(Debug)]
struct Step {
    id: u64,
    how: How,
    changes: Vec<Change>,
    before: Chosen,
    after: Chosen,
}

#[derive(Debug, Default)]
pub struct Text {
    rope: Rope,
    past: Vec<Step>,
    future: Vec<Step>,
    ids: u64,
    /// The last step that is in the file. `None` when nothing leads to what is in there.
    saved: Option<u64>,
    /// The next letter may belong to the last step.
    goes_on: bool,
}

fn put(rope: &mut Rope, at: usize, old: usize, new: &Piece) {
    let (start, end) = (rope.byte_to_char(at), rope.byte_to_char(at + old));
    if start != end {
        rope.remove(start..end);
    }
    match new {
        Piece::Short(text) if text.is_empty() => {}
        Piece::Short(text) => rope.insert(start, text),
        Piece::Long(long) => {
            let rest = rope.split_off(start);
            rope.append(long.clone());
            rope.append(rest);
        }
    }
}

impl Text {
    /// As it is in the file.
    pub fn new(rope: Rope) -> Self {
        Self {
            rope,
            saved: Some(0),
            ..Self::default()
        }
    }

    /// What was kept, but isn't in a file.
    pub fn unsaved(rope: Rope) -> Self {
        Self {
            saved: None,
            ..Self::new(rope)
        }
    }

    pub fn rope(&self) -> &Rope {
        &self.rope
    }

    /// Another number after every change, and the same one again when it is taken back.
    pub fn version(&self) -> u64 {
        self.past.last().map_or(0, |step| step.id)
    }

    pub fn is_saved(&self) -> bool {
        self.saved == Some(self.version())
    }

    /// This version is in the file now. Meanwhile there can be a newer one.
    pub fn was_saved(&mut self, version: u64) {
        self.saved = Some(version);
        self.goes_on = false;
    }

    /// The file has gone, or has something else in it.
    pub fn is_nowhere(&mut self) {
        self.saved = None;
    }

    /// The caret went somewhere else: what is typed there is another step.
    pub fn pause(&mut self) {
        self.goes_on = false;
    }

    pub fn change(
        &mut self,
        range: Range<usize>,
        new: &str,
        how: How,
        before: Chosen,
    ) -> (Changed, Chosen) {
        let after = Chosen::at(range.start + new.len());
        let first = self.rope.byte_to_line(range.start);
        let were = self.rope.byte_to_line(range.end) - first + 1;
        let old = Piece::of(&self.rope, range.clone());
        let piece = Piece::new(new);
        put(&mut self.rope, range.start, range.len(), &piece);
        let are = self.rope.byte_to_line(after.caret) - first + 1;
        self.future.clear();
        if !self.joins(&range, &old, new, how, after) {
            let change = Change {
                at: range.start,
                old,
                new: piece,
            };
            self.add(how, vec![change], before, after);
        }
        self.goes_on = how != How::Other;
        (Changed::Lines { first, were, are }, after)
    }

    /// Adds it to the last step, if it belongs there.
    fn joins(
        &mut self,
        range: &Range<usize>,
        old: &Piece,
        new: &str,
        how: How,
        after: Chosen,
    ) -> bool {
        let saved = self.saved;
        let Some(last) = self.past.last_mut() else {
            return false;
        };
        if !self.goes_on || last.how != how || saved == Some(last.id) {
            return false;
        }
        let [change] = last.changes.as_mut_slice() else {
            return false;
        };
        let joined = match how {
            How::Typed => {
                let Piece::Short(typed) = &change.new else {
                    return false;
                };
                let space = |c: Option<char>| c.is_some_and(char::is_whitespace);
                let new_word = space(typed.chars().last()) && !space(new.chars().next());
                let goes_on = range.is_empty() && range.start == change.at + typed.len();
                if goes_on && !new_word && !new.contains('\n') {
                    change.new.add(new, false);
                    true
                } else {
                    false
                }
            }
            How::Erased => match old {
                // Backspace, then Delete.
                Piece::Short(old) if range.end == change.at => {
                    change.old.add(old, true);
                    change.at = range.start;
                    true
                }
                Piece::Short(old) if range.start == change.at => {
                    change.old.add(old, false);
                    true
                }
                _ => false,
            },
            How::Other => false,
        };
        if joined {
            last.after = after;
            // It isn't the version anymore that someone may be saving right now.
            self.ids += 1;
            last.id = self.ids;
        }
        joined
    }

    fn add(&mut self, how: How, changes: Vec<Change>, before: Chosen, after: Chosen) {
        self.ids += 1;
        self.past.push(Step {
            id: self.ids,
            how,
            changes,
            before,
            after,
        });
    }

    /// Several changes that are taken back together. They are in order and don't touch each other,
    /// and their places are those before any of them.
    pub fn change_all(
        &mut self,
        all: Vec<(Range<usize>, String)>,
        before: Chosen,
        after: impl FnOnce(&Rope) -> Chosen,
    ) {
        if all.is_empty() {
            return;
        }
        self.future.clear();
        self.goes_on = false;
        let mut changes = Vec::with_capacity(all.len());
        // Those before moved the rest.
        let mut moved = 0isize;
        for (range, new) in all {
            let at = range.start.wrapping_add_signed(moved);
            let old = Piece::of(&self.rope, at..at + range.len());
            let new = Piece::new(&new);
            put(&mut self.rope, at, range.len(), &new);
            moved += new.len() as isize - range.len() as isize;
            changes.push(Change { at, old, new });
        }
        let after = after(&self.rope);
        self.add(How::Other, changes, before, after);
    }

    /// One long piece for another, like all of the text with other words in it.
    pub fn change_long(&mut self, range: Range<usize>, new: Rope, before: Chosen, after: Chosen) {
        self.future.clear();
        self.goes_on = false;
        let change = Change {
            at: range.start,
            old: Piece::of(&self.rope, range.clone()),
            new: Piece::Long(new),
        };
        put(&mut self.rope, range.start, range.len(), &change.new);
        self.add(How::Other, vec![change], before, after);
    }

    pub fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }

    pub fn undo(&mut self) -> Option<(Changed, Chosen)> {
        let step = self.past.pop()?;
        let mut changed = Changed::All;
        for change in step.changes.iter().rev() {
            changed = self.swap(change.at, change.new.len(), &change.old);
        }
        if step.changes.len() > 1 {
            changed = Changed::All;
        }
        let chosen = step.before;
        self.future.push(step);
        self.goes_on = false;
        Some((changed, chosen))
    }

    pub fn redo(&mut self) -> Option<(Changed, Chosen)> {
        let step = self.future.pop()?;
        let mut changed = Changed::All;
        for change in &step.changes {
            changed = self.swap(change.at, change.old.len(), &change.new);
        }
        if step.changes.len() > 1 {
            changed = Changed::All;
        }
        let chosen = step.after;
        self.past.push(step);
        self.goes_on = false;
        Some((changed, chosen))
    }

    fn swap(&mut self, at: usize, old: usize, new: &Piece) -> Changed {
        let first = self.rope.byte_to_line(at);
        let were = self.rope.byte_to_line(at + old) - first + 1;
        put(&mut self.rope, at, old, new);
        let are = self.rope.byte_to_line(at + new.len()) - first + 1;
        Changed::Lines { first, were, are }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(text: &mut Text, at: usize, what: &str) -> usize {
        let mut at = at;
        for letter in what.chars() {
            let letter = letter.to_string();
            at = text
                .change(at..at, &letter, How::Typed, Chosen::at(at))
                .1
                .caret;
        }
        at
    }

    #[test]
    fn words_are_taken_back_one_at_a_time() {
        let mut text = Text::new(Rope::from_str("."));
        typed(&mut text, 0, "one two  třída");
        for left in ["one two  .", "one .", "."] {
            text.undo().unwrap();
            assert_eq!(text.rope().to_string(), left);
        }
        assert!(text.undo().is_none() && text.is_saved());
        text.redo();
        text.redo();
        assert_eq!(text.rope().to_string(), "one two  .");
        typed(&mut text, 9, "x");
        assert!(text.redo().is_none(), "there is another future now");
    }

    #[test]
    fn it_knows_when_it_is_as_saved() {
        let mut text = Text::new(Rope::new());
        let at = typed(&mut text, 0, "ab");
        let version = text.version();
        let at = typed(&mut text, at, "c");
        text.was_saved(version);
        assert!(!text.is_saved(), "c came while it was being saved");
        text.was_saved(text.version());
        typed(&mut text, at, "d");
        assert!(!text.is_saved());
        text.undo();
        assert!(text.is_saved());
        assert_eq!(
            text.rope().to_string(),
            "abc",
            "only what came after saving"
        );
        text.is_nowhere();
        assert!(!text.is_saved());
    }

    #[test]
    fn erasing_comes_back_at_once() {
        let mut text = Text::new(Rope::from_str("one two"));
        for at in [7, 6, 5] {
            text.change(at - 1..at, "", How::Erased, Chosen::at(at));
        }
        text.change(0..1, "", How::Erased, Chosen::at(0));
        text.change(0..1, "", How::Erased, Chosen::at(0));
        assert_eq!(text.rope().to_string(), "e ");
        text.undo();
        assert_eq!(text.rope().to_string(), "one ");
        let (_, chosen) = text.undo().unwrap();
        assert_eq!(text.rope().to_string(), "one two");
        assert_eq!(chosen, Chosen::at(7));
    }

    /// Whatever is done, undo leads all the way back, redo to the end, and the lines are right.
    #[test]
    fn all_the_way_back_and_forth() {
        let mut seed = 7u64;
        let mut next = move |most: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % most as u64) as usize
        };
        let start = "Příliš žluťoučký kůň\núpěl ďábelské ódy\n\n🙂 konec".repeat(200);
        let mut text = Text::new(Rope::from_str(&start));
        let long = "dlouhý kus\n".repeat(900);
        for _ in 0..600 {
            let chars = text.rope().len_chars();
            let from = next(chars + 1);
            let to = (from + next(40)).min(chars);
            let (from, to) = (text.rope().char_to_byte(from), text.rope().char_to_byte(to));
            let new = ["", "a", "\n", "ř\nž", " ", &long][next(6)];
            let how = [How::Typed, How::Erased, How::Other][next(3)];
            let lines = text.rope().len_lines();
            let (changed, _) = text.change(from..to, new, how, Chosen { from, caret: to });
            let Changed::Lines { were, are, .. } = changed else {
                panic!()
            };
            assert_eq!(text.rope().len_lines() + were, lines + are);
            if next(5) == 0 {
                let end = text.rope().len_bytes();
                let words = vec![(0..0, "x".into()), (end..end, "yy".into())];
                text.change_all(words, Chosen::at(0), |_| Chosen::at(0));
            }
        }
        let end = text.rope().to_string();
        while text.undo().is_some() {}
        assert_eq!(text.rope().to_string(), start);
        while text.redo().is_some() {}
        assert_eq!(text.rope().to_string(), end);
    }
}
