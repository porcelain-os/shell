//! One open file: its text, how it is shown, and what is known about it.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use porcelain_text::file::{self, Encoding, Ending, Opened, Stamp};
use porcelain_text::kept::{Note, Place};
use porcelain_text::{Changed, Chosen, How, Rope, Text};

use super::Then;
use super::view::View;

/// Where its unsaved text is kept. Whoever writes there holds it.
type Keeps = Arc<Mutex<Kept>>;

#[derive(Default)]
enum Kept {
    #[default]
    Nowhere,
    In(Place),
    /// It is saved, or nobody wants it. Who comes later with an older text writes nothing.
    GivenUp,
}

pub struct Doc {
    pub id: u64,
    pub text: Text,
    pub view: View,
    pub path: Option<PathBuf>,
    pub encoding: Encoding,
    pub ending: Ending,
    pub stamp: Option<Stamp>,
    pub read_only: bool,
    /// Chosen by hand for this file.
    pub mono: Option<bool>,
    /// The file is still being read.
    pub opening: bool,
    /// Someone else changed the file, and this one has changes, too.
    pub changed_outside: bool,
    /// The line at the top was closed.
    pub note_closed: bool,
    pub saving: bool,
    /// Saving it by itself went wrong. It waits for someone to save it.
    pub by_hand: bool,
    /// Asked for while it was being saved: it is saved once more, there.
    pub(super) again: Option<(PathBuf, Then)>,
    place: Keeps,
    /// The version that is kept, and whether another is being written.
    kept: Option<u64>,
    keeping: bool,
    /// Long texts are kept less often.
    pub pause: Duration,
}

/// After the last change, at least.
const PAUSE: Duration = Duration::from_secs(2); // not a design value

/// What a thread gets to keep a text.
pub struct Keep {
    pub doc: u64,
    pub version: u64,
    place: Keeps,
    note: Note,
    rope: Rope,
}

/// Whoever is on the way there writes nothing anymore. What changes from now on gets a new place.
fn give_up(place: &mut Keeps) {
    let old = std::mem::take(place);
    let mut old = old.lock().unwrap_or_else(PoisonError::into_inner);
    if let Kept::In(place) = std::mem::replace(&mut *old, Kept::GivenUp) {
        place.forget();
    }
}

impl Keep {
    /// Writes it. Says how long that took, or nothing if nobody wants it anymore.
    pub fn run(self) -> std::io::Result<Option<Duration>> {
        let start = Instant::now();
        let mut place = self.place.lock().unwrap_or_else(PoisonError::into_inner);
        if let Kept::Nowhere = *place {
            *place = Kept::In(Place::new()?);
        }
        let Kept::In(place) = &*place else {
            return Ok(None);
        };
        place.keep(&self.note, &self.rope)?;
        Ok(Some(start.elapsed()))
    }
}

impl Doc {
    pub fn new(id: u64) -> Self {
        Self {
            id,
            text: Text::new(Rope::new()),
            view: View::default(),
            path: None,
            encoding: Encoding::default(),
            ending: Ending::default(),
            stamp: None,
            read_only: false,
            mono: None,
            opening: false,
            changed_outside: false,
            note_closed: false,
            saving: false,
            by_hand: false,
            again: None,
            place: Keeps::default(),
            kept: None,
            keeping: false,
            pause: PAUSE,
        }
    }

    /// What was left behind when the editor went away without being closed.
    pub fn left(id: u64, place: Place) -> Option<Self> {
        let (note, rope) = place.read().ok()?;
        let mut doc = Self::new(id);
        let chosen = note.chosen(&rope);
        doc.text = Text::unsaved(rope);
        doc.view.choose(chosen);
        doc.path = note.path();
        (doc.encoding, doc.ending, doc.stamp) = (note.encoding, note.ending, note.stamp);
        doc.kept = Some(doc.text.version());
        doc.place = Arc::new(Mutex::new(Kept::In(place)));
        if let Some(path) = &doc.path {
            doc.read_only = file::is_read_only(path);
            let now = Stamp::at(path);
            doc.changed_outside = now.is_some() && now != doc.stamp;
        }
        Some(doc)
    }

    /// The file is read: this is what is in it.
    pub fn opened(&mut self, opened: Opened) {
        self.opening = false;
        self.text = Text::new(opened.rope);
        self.path = Some(opened.path);
        self.encoding = opened.encoding;
        self.ending = opened.ending;
        self.stamp = Some(opened.stamp);
        self.read_only = opened.read_only;
        self.changed_outside = false;
        self.note_closed = false;
        let chosen = self.inside(self.view.chosen);
        self.view.choose(chosen);
        self.view.changed(self.text.rope(), Changed::All);
        self.forget();
    }

    fn inside(&self, chosen: Chosen) -> Chosen {
        let rope = self.text.rope();
        let inside = |at: usize| rope.char_to_byte(rope.byte_to_char(at.min(rope.len_bytes())));
        Chosen {
            from: inside(chosen.from),
            caret: inside(chosen.caret),
        }
    }

    /// Nobody would miss it: there is nothing in it, and no file.
    pub fn is_empty(&self) -> bool {
        self.path.is_none() && self.text.rope().len_bytes() == 0
    }

    /// Closing it would lose something.
    pub fn is_unsaved(&self) -> bool {
        !self.opening && !self.is_empty() && !self.text.is_saved()
    }

    /// It can be saved without asking anything: it has a file, and nobody else changed that.
    pub fn saves_itself(&self) -> bool {
        let free = !self.read_only && !self.changed_outside && !self.saving && !self.by_hand;
        self.is_unsaved() && self.path.is_some() && self.stamp.is_some() && free
    }

    pub fn is_mono(&self) -> bool {
        self.mono
            .unwrap_or_else(|| self.path.as_deref().is_some_and(file::is_code))
    }

    /// The file's name, or what a new one is called.
    pub fn file_name(&self) -> String {
        let name = self.path.as_deref().and_then(Path::file_name);
        name.map_or("Untitled".into(), |name| name.to_string_lossy().into())
    }

    /// As it reads in the title. Everybody knows what is behind ".txt".
    pub fn name(&self) -> String {
        let name = self.file_name();
        match name.strip_suffix(".txt") {
            Some(short) if !short.is_empty() => short.into(),
            _ => name,
        }
    }

    pub fn title(&self) -> String {
        match self.is_unsaved() {
            true => format!("{} •", self.name()),
            false => self.name(),
        }
    }

    // ---- Changing the text

    pub fn change(&mut self, range: std::ops::Range<usize>, new: &str, how: How) {
        let (changed, chosen) = self.text.change(range, new, how, self.view.chosen);
        self.view.changed(self.text.rope(), changed);
        self.view.choose(chosen);
        self.view.reveal(self.text.rope());
    }

    /// For what is chosen, or where the caret is.
    pub fn put(&mut self, new: &str, how: How) {
        let chosen = self.view.chosen;
        if !chosen.is_empty() || !new.is_empty() {
            // Over something chosen it is a step of its own, and what comes next belongs to it.
            self.change(chosen.range(), new, how);
        }
    }

    pub fn undo(&mut self, redo: bool) {
        let done = match redo {
            true => self.text.redo(),
            false => self.text.undo(),
        };
        if let Some((changed, chosen)) = done {
            self.view.changed(self.text.rope(), changed);
            self.view.choose(chosen);
            self.view.reveal(self.text.rope());
        }
    }

    /// Other text, that can be taken back.
    pub fn change_long(&mut self, range: std::ops::Range<usize>, new: Rope, after: Chosen) {
        let before = self.view.chosen;
        self.text.change_long(range, new, before, after);
        self.view.changed(self.text.rope(), Changed::All);
        self.view.choose(after);
        self.view.reveal(self.text.rope());
    }

    pub fn change_all(
        &mut self,
        all: Vec<(std::ops::Range<usize>, String)>,
        after: impl FnOnce(&Rope) -> Chosen,
    ) {
        let mut chosen = self.view.chosen;
        self.text.change_all(all, chosen, |rope| {
            chosen = after(rope);
            chosen
        });
        self.view.changed(self.text.rope(), Changed::All);
        self.view.choose(chosen);
        self.view.reveal(self.text.rope());
    }

    // ---- Keeping what isn't saved

    /// Something is unsaved that isn't kept yet.
    pub fn wants_keeping(&self) -> bool {
        self.is_unsaved() && !self.keeping && self.kept != Some(self.text.version())
    }

    pub fn keep(&mut self) -> Keep {
        self.keeping = true;
        Keep {
            doc: self.id,
            version: self.text.version(),
            place: self.place.clone(),
            note: Note::new(
                self.path.as_deref(),
                self.encoding,
                self.ending,
                self.stamp,
                self.view.chosen,
            ),
            rope: self.text.rope().clone(),
        }
    }

    pub fn was_kept(&mut self, version: u64, took: Option<Duration>) {
        self.keeping = false;
        if let Some(took) = took {
            self.kept = Some(version);
            self.pause = PAUSE.max(took * 20);
        }
        if !self.is_unsaved() {
            self.forget();
        }
    }

    /// It is in the file, or nobody wants it.
    pub fn forget(&mut self) {
        self.kept = None;
        give_up(&mut self.place);
    }
}

#[cfg(test)]
mod tests {
    use porcelain_text::kept;

    use super::*;

    #[test]
    fn what_is_given_up_does_not_come_back() {
        let state = std::env::temp_dir().join(format!("text-doc-{}", std::process::id()));
        // SAFETY: no other test here reads it.
        unsafe { std::env::set_var("XDG_STATE_HOME", &state) };
        let keep = |place: &Keeps| Keep {
            doc: 0,
            version: 0,
            place: place.clone(),
            note: Note::default(),
            rope: Rope::from_str("secret"),
        };
        let mut place = Keeps::default();
        // These two were on their way: one before there was a file, one after.
        let first = keep(&place);
        give_up(&mut place);
        assert!(first.run().unwrap().is_none());
        assert!(keep(&place).run().unwrap().is_some());
        let second = keep(&place);
        give_up(&mut place);
        assert!(second.run().unwrap().is_none());
        assert!(kept::left().is_empty());
        // What is written after that is kept again.
        assert!(keep(&place).run().unwrap().is_some());
        drop(place);
        assert_eq!(kept::left().len(), 1);
        std::fs::remove_dir_all(state).unwrap();
    }
}
