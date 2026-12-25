//! What is typed, and where the caret is.

use porcelain_password::secret::Secret;

/// What a key does in the field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edit {
    Back,
    Delete,
    Left,
    Right,
    Start,
    End,
    All,
    Clear,
}

#[derive(Default)]
pub struct Typed {
    secret: Secret,
    /// How many letters are before the caret.
    caret: usize,
    all: bool,
}

impl Typed {
    pub fn is_empty(&self) -> bool {
        self.secret.is_empty()
    }

    pub fn all_chosen(&self) -> bool {
        self.all
    }

    /// Takes the password out. Nothing of it stays.
    pub fn take(&mut self) -> Secret {
        std::mem::take(self).secret
    }

    pub fn insert(&mut self, text: &str) {
        let (from, to) = self.chosen();
        if self.secret.replace(from, to, text) {
            self.caret = from + text.chars().count();
            self.all = false;
        }
    }

    fn chosen(&self) -> (usize, usize) {
        if self.all {
            (0, self.secret.letters())
        } else {
            (self.caret, self.caret)
        }
    }

    pub fn edit(&mut self, edit: Edit) {
        let letters = self.secret.letters();
        match edit {
            Edit::Clear => drop(self.take()),
            Edit::Back | Edit::Delete if self.all => drop(self.take()),
            Edit::Back if self.caret > 0 => {
                self.secret.replace(self.caret - 1, self.caret, "");
                self.caret -= 1;
            }
            Edit::Delete => {
                self.secret.replace(self.caret, self.caret + 1, "");
            }
            Edit::Back => {}
            Edit::Left if self.all => self.caret = 0,
            Edit::Left => self.caret = self.caret.saturating_sub(1),
            Edit::Right if self.all => self.caret = letters,
            Edit::Right => self.caret = (self.caret + 1).min(letters),
            Edit::Start => self.caret = 0,
            Edit::End => self.caret = letters,
            Edit::All => self.caret = letters,
        }
        self.all = edit == Edit::All && letters > 0;
    }

    /// What may be seen before and after the caret: dots, or the letters if the person wants to.
    pub fn seen(&self, shows: bool) -> (String, String) {
        let letters = self.secret.letters();
        if !shows {
            return ("●".repeat(self.caret), "●".repeat(letters - self.caret));
        }
        let text = self.secret.text();
        let at = text
            .char_indices()
            .nth(self.caret)
            .map_or(text.len(), |(at, _)| at);
        (text[..at].to_owned(), text[at..].to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_like_any_field() {
        let mut typed = Typed::default();
        typed.insert("ab");
        typed.edit(Edit::Left);
        typed.insert("ž");
        assert_eq!(typed.seen(true), ("až".into(), "b".into()));
        assert_eq!(typed.seen(false), ("●●".into(), "●".into()));
        typed.edit(Edit::Back);
        typed.edit(Edit::Delete);
        typed.edit(Edit::Delete);
        assert_eq!(typed.seen(true), ("a".into(), "".into()));
        typed.edit(Edit::Start);
        typed.edit(Edit::Back);
        assert_eq!(typed.seen(true), ("".into(), "a".into()));
        typed.edit(Edit::All);
        assert!(typed.all_chosen());
        typed.insert("new");
        assert_eq!(typed.seen(true), ("new".into(), "".into()));
        typed.edit(Edit::All);
        typed.edit(Edit::Back);
        assert!(typed.is_empty() && !typed.all_chosen());
        typed.edit(Edit::All);
        assert!(!typed.all_chosen());
    }
}
