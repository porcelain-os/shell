//! What each key does.

use std::rc::Rc;

use chrono::Local;
use porcelain_text::{Chosen, How, Rope};
use slint::platform::Key;

use super::view::Move;
use super::{Act, App};

impl App {
    /// Whether there is something for this key here.
    pub(super) fn key(self: &Rc<Self>, text: &str, control: bool, shift: bool, alt: bool) -> bool {
        let is = |key: Key| text == slint::SharedString::from(key).as_str();
        let moves = [
            (Key::LeftArrow, Move::Left, Move::WordLeft),
            (Key::RightArrow, Move::Right, Move::WordRight),
            (Key::UpArrow, Move::Up, Move::Up),
            (Key::DownArrow, Move::Down, Move::Down),
            (Key::PageUp, Move::PageUp, Move::PageUp),
            (Key::PageDown, Move::PageDown, Move::PageDown),
            (Key::Home, Move::RowStart, Move::Start),
            (Key::End, Move::RowEnd, Move::End),
        ];
        if alt && !control && (is(Key::UpArrow) || is(Key::DownArrow)) {
            self.edit(|doc| {
                let rope = doc.text.rope();
                if let Some((all, chosen)) = moved(rope, doc.view.chosen, is(Key::DownArrow)) {
                    doc.change_all(all, |_| chosen);
                }
            });
            return true;
        }
        if alt {
            return false;
        }
        if let Some((_, plain, far)) = moves.into_iter().find(|(key, ..)| is(*key)) {
            let how = if control { far } else { plain };
            self.view(|view, rope| {
                view.go_to(rope, how, shift);
                view.reveal(rope);
            });
            if shift {
                self.share();
            }
            return true;
        }
        if is(Key::Backspace) || is(Key::Delete) {
            let forward = is(Key::Delete);
            self.edit(|doc| {
                let chosen = doc.view.chosen;
                let rope = doc.text.rope();
                let range = if !chosen.is_empty() {
                    chosen.range()
                } else if control {
                    doc.view.word_at(rope, forward)
                } else if forward {
                    chosen.caret..doc.view.after_letter(rope, chosen.caret)
                } else {
                    doc.view.before_letter(rope, chosen.caret)..chosen.caret
                };
                if !range.is_empty() {
                    doc.change(range, "", How::Erased);
                }
            });
            return true;
        }
        if is(Key::Return) && !control {
            self.edit(|doc| {
                // Code goes on under the line above.
                let start = doc.view.chosen.range().start;
                let space = match doc.is_mono() {
                    true => indent(doc.text.rope(), start),
                    false => String::new(),
                };
                doc.put(&format!("\n{space}"), How::Typed);
            });
            return true;
        }
        if (is(Key::Tab) || is(Key::Backtab)) && !control {
            let back = shift || is(Key::Backtab);
            self.edit(|doc| {
                let rope = doc.text.rope();
                let chosen = doc.view.chosen;
                let range = chosen.range();
                let lines = rope.byte_to_line(range.start) != rope.byte_to_line(range.end);
                if !lines && !back {
                    return doc.put("\t", How::Typed);
                }
                let all = indented(rope, &range, back);
                if !all.is_empty() {
                    let lines = lines_of(rope, &range);
                    doc.change_all(all, |rope| whole_lines(rope, lines, chosen));
                }
            });
            return true;
        }
        if is(Key::Escape) {
            let open = self.state.borrow().find.open;
            if open {
                self.close_find();
            }
            return open;
        }
        if is(Key::F3) {
            self.step(!shift);
            return true;
        }
        if is(Key::F5) {
            let now = Local::now().format("%-d.%-m.%Y %H:%M").to_string();
            self.put(&now, How::Other);
            return true;
        }
        if !control {
            return false;
        }
        if is(Key::Tab) || is(Key::Backtab) {
            let (at, count) = {
                let state = self.state.borrow();
                (state.at, state.docs.len())
            };
            let back = shift || is(Key::Backtab);
            self.go_to_tab((at + if back { count - 1 } else { 1 }) % count);
            return true;
        }
        // With Caps Lock on they come as capital letters.
        let letter = text.to_lowercase();
        match letter.as_str() {
            "z" if shift => self.act(Act::Redo),
            "z" => self.act(Act::Undo),
            "y" => self.act(Act::Redo),
            "x" => self.act(Act::Cut),
            "c" => self.act(Act::Copy),
            "v" => self.act(Act::Paste),
            "a" => self.act(Act::All),
            "n" if shift => self.act(Act::NewWindow),
            "n" => self.act(Act::New),
            "o" => self.act(Act::Open),
            "s" if shift => self.act(Act::SaveAs),
            "s" => self.act(Act::Save),
            "w" => {
                let at = self.state.borrow().at;
                let several = self.state.borrow().docs.len() > 1;
                match several {
                    true => self.close_tab(at),
                    false => self.close_or_ask(true),
                }
            }
            "t" if shift => {
                let path = self.state.borrow_mut().closed.pop();
                self.open_all(path.into_iter().collect());
            }
            "t" => self.act(Act::New),
            "f" | "h" => self.open_find(),
            "+" | "=" => self.resize_letters(1.),
            "-" => self.resize_letters(-1.),
            "0" => self.resize_letters(0.),
            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" => {
                let at: usize = letter.parse().unwrap_or(1);
                self.go_to_tab(at - 1);
            }
            _ => return false,
        }
        true
    }
}

/// The spaces and tabs in front of the line that this is in.
fn indent(rope: &Rope, at: usize) -> String {
    let start = rope.line_to_byte(rope.byte_to_line(at));
    let line = rope.byte_slice(start..at);
    let space = line.chars().take_while(|letter| " \t".contains(*letter));
    space.collect()
}

/// The lines that something chosen is in. One where only the start is chosen doesn't count.
fn lines_of(rope: &Rope, range: &std::ops::Range<usize>) -> std::ops::Range<usize> {
    let first = rope.byte_to_line(range.start);
    let last = rope.byte_to_line(range.end);
    let starts = last > first && rope.line_to_byte(last) == range.end;
    first..if starts { last } else { last + 1 }
}

fn whole_lines(rope: &Rope, lines: std::ops::Range<usize>, was: Chosen) -> Chosen {
    let (start, mut end) = (rope.line_to_byte(lines.start), rope.line_to_byte(lines.end));
    if was.is_empty() {
        return Chosen::at(was.caret.clamp(start, end));
    }
    // Without the last line's end, so that the next line doesn't look chosen.
    if end > start && rope.byte(end - 1) == b'\n' {
        end -= 1;
    }
    Chosen {
        from: start,
        caret: end,
    }
}

type Changes = Vec<(std::ops::Range<usize>, String)>;

/// Every line one tab further in or out.
fn indented(rope: &Rope, range: &std::ops::Range<usize>, back: bool) -> Changes {
    let lines = lines_of(rope, range).filter_map(|line| {
        let start = rope.line_to_byte(line);
        let text = rope.line(line);
        if !back {
            let empty = text.chars().all(|letter| "\r\n".contains(letter));
            return (!empty).then(|| (start..start, "\t".into()));
        }
        let mut letters = text.chars();
        let less = match letters.next() {
            Some('\t') => 1,
            Some(' ') => 1 + letters.take(3).take_while(|letter| *letter == ' ').count(),
            _ => return None,
        };
        Some((start..start + less, String::new()))
    });
    lines.collect()
}

/// The chosen lines change places with the one below or above.
fn moved(rope: &Rope, chosen: Chosen, down: bool) -> Option<(Changes, Chosen)> {
    let lines = lines_of(rope, &chosen.range());
    let other = if down {
        lines.end
    } else {
        lines.start.checked_sub(1)?
    };
    if other >= rope.len_lines() {
        return None;
    }
    let text = |line: usize| {
        let text = rope.line(line).to_string();
        text.strip_suffix('\n').map(str::to_owned).unwrap_or(text)
    };
    let (first, last) = (lines.start.min(other), (lines.end - 1).max(other));
    let mine = lines.clone().map(text);
    let mut new: Vec<_> = match down {
        true => std::iter::once(text(other)).chain(mine).collect(),
        false => mine.chain([text(other)]).collect(),
    };
    let start = rope.line_to_byte(first);
    let mut end = rope.line_to_byte(last + 1);
    // The line end after them stays where it is.
    if rope.byte_slice(start..end).chars().last() == Some('\n') {
        end -= 1;
    } else if new.last().is_some_and(String::is_empty) && last + 1 == rope.len_lines() {
        new.shrink_to_fit();
    }
    let by = text(other).len() + 1;
    let by = |at: usize| if down { at + by } else { at - by };
    let after = Chosen {
        from: by(chosen.from),
        caret: by(chosen.caret),
    };
    Some((vec![(start..end, new.join("\n"))], after))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(text: &str, all: Changes) -> String {
        let mut text = text.to_owned();
        for (range, new) in all.into_iter().rev() {
            text.replace_range(range, &new);
        }
        text
    }

    #[test]
    fn lines_move() {
        let text = "one\ntwo\nthree";
        let rope = Rope::from_str(text);
        let (all, chosen) = moved(&rope, Chosen::at(5), true).unwrap();
        assert_eq!(after(text, all), "one\nthree\ntwo");
        assert_eq!(chosen, Chosen::at(11));
        let (all, chosen) = moved(&rope, Chosen::at(13), false).unwrap();
        assert_eq!(after(text, all), "one\nthree\ntwo");
        assert_eq!(chosen, Chosen::at(9));
        assert!(moved(&rope, Chosen::at(0), false).is_none());
        assert!(moved(&rope, Chosen::at(13), true).is_none());
        let both = Chosen { from: 0, caret: 8 };
        let (all, chosen) = moved(&rope, both, true).unwrap();
        assert_eq!(after(text, all), "three\none\ntwo");
        assert_eq!(chosen, Chosen { from: 6, caret: 14 });
    }

    #[test]
    fn lines_go_in_and_out() {
        let text = "a\n\n  b\n\tc\nd";
        let rope = Rope::from_str(text);
        let inside = after(text, indented(&rope, &(0..10), false));
        assert_eq!(inside, "\ta\n\n\t  b\n\t\tc\nd");
        let out = after(text, indented(&rope, &(0..10), true));
        assert_eq!(out, "a\n\nb\nc\nd");
    }

    #[test]
    fn code_goes_on_under_the_line_above() {
        let rope = Rope::from_str("a\n \t b");
        assert_eq!(indent(&rope, 5), " \t ");
        assert_eq!(indent(&rope, 3), " ");
        assert_eq!(indent(&rope, 1), "");
    }
}
