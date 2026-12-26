//! The files of one folder as the kit's lists want them, and which of them are chosen. Only the
//! rows that can be seen are ever made.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;

use porcelain_files_engine::Entry;
use slint::{Model, ModelNotify, ModelRc, ModelTracker, SharedString, VecModel};

use crate::looks::Looks;
use crate::pane::{Place, Shown};
use crate::{ui, words};

/// Whether something can't be chosen.
type Off = Rc<dyn Fn(&Entry) -> bool>;
type Counts = Arc<Mutex<Vec<(OsString, u64)>>>;

pub struct Rows {
    place: Place,
    shown: RefCell<Shown>,
    chosen: RefCell<HashSet<OsString>>,
    /// All were chosen while the folder was still being read: those that come belong to them.
    all: Cell<bool>,
    /// Where a range starts that Shift chooses.
    anchor: RefCell<Option<OsString>>,
    /// How many things are in each folder, as far as it is known, and whether that is still so.
    counts: RefCell<HashMap<OsString, (Option<u64>, bool)>>,
    to_count: Sender<(OsString, PathBuf)>,
    counted: Counts,
    looks: Rc<Looks>,
    off: RefCell<Option<Off>>,
    notify: ModelNotify,
}

impl Rows {
    /// `tell` is called from another thread when folders were counted.
    pub fn new(place: Place, looks: Rc<Looks>, tell: impl Fn() + Send + 'static) -> Self {
        let (to_count, waiting) = channel::<(OsString, PathBuf)>();
        let counted = Counts::default();
        // Nobody waits for them once the rows are gone.
        let theirs = Arc::downgrade(&counted);
        thread::Builder::new()
            .name("files-count".into())
            .spawn(move || {
                for (key, folder) in waiting {
                    let Some(counted) = theirs.upgrade() else {
                        return;
                    };
                    if let Ok(inside) = std::fs::read_dir(folder) {
                        let count = inside
                            .flatten()
                            .filter(|one| !one.file_name().as_encoded_bytes().starts_with(b"."))
                            .count();
                        counted.lock().unwrap().push((key, count as u64));
                        tell();
                    }
                }
            })
            .expect("there is room for a thread");
        Self {
            place,
            // Not empty: nobody knows yet what is in there.
            shown: RefCell::new(Shown {
                reading: true,
                ..Default::default()
            }),
            chosen: RefCell::default(),
            all: Cell::new(false),
            anchor: RefCell::default(),
            counts: RefCell::default(),
            to_count,
            counted,
            looks,
            off: RefCell::default(),
            notify: ModelNotify::default(),
        }
    }

    pub fn shown(&self) -> std::cell::Ref<'_, Shown> {
        self.shown.borrow()
    }

    /// The folder as it is now. What is gone isn't chosen anymore.
    pub fn show(&self, shown: Shown) {
        let mut chosen = self.chosen.borrow_mut();
        if !chosen.is_empty() && !shown.reading {
            let keys = (0..shown.len()).map(|row| shown.key(row));
            *chosen = keys
                .filter(|&key| chosen.contains(key))
                .map(OsStr::to_owned)
                .collect();
        }
        if self.all.get() {
            let keys = (0..shown.len()).map(|row| shown.key(row));
            *chosen = keys.map(OsStr::to_owned).collect();
            self.all.set(shown.reading);
        }
        drop(chosen);
        // They may have changed as well. Until they are counted again, the old number stays.
        for count in self.counts.borrow_mut().values_mut() {
            count.1 = false;
        }
        self.shown.replace(shown);
        self.notify.reset();
    }

    /// Fills in the folders that were counted.
    pub fn take_counts(&self) {
        let counted = std::mem::take(&mut *self.counted.lock().unwrap());
        for (key, count) in counted {
            let row = self.shown.borrow().find(&key);
            self.counts.borrow_mut().insert(key, (Some(count), true));
            if let Some(row) = row {
                self.notify.row_changed(row);
            }
        }
    }

    /// The pictures of these files are there now.
    pub fn pictures_came(&self, paths: &HashSet<PathBuf>) {
        let count = self.shown.borrow().len();
        let came = (0..count).filter(|&row| self.path(row).is_some_and(|it| paths.contains(&it)));
        for row in came.collect::<Vec<_>>() {
            self.notify.row_changed(row);
        }
    }

    /// Fades those that can't be chosen, and lets go of them.
    pub fn fade(&self, off: Option<Off>) {
        self.off.replace(off);
        self.keep(|entry| !self.is_off(entry));
        self.notify.reset();
    }

    pub fn is_off(&self, entry: &Entry) -> bool {
        self.off.borrow().as_ref().is_some_and(|off| off(entry))
    }

    /// Lets go of the chosen ones that aren't so.
    pub fn keep(&self, so: impl Fn(&Entry) -> bool) {
        let rows = self.chosen_rows();
        let shown = self.shown.borrow();
        let mut chosen = self.chosen.borrow_mut();
        let mut fewer = false;
        for row in rows.into_iter().filter(|&row| !so(shown.entry(row))) {
            fewer |= chosen.remove(shown.key(row));
        }
        drop((shown, chosen));
        if fewer {
            self.notify.reset();
        }
    }

    /// They are shown in another way.
    pub fn look_again(&self) {
        self.notify.reset();
    }

    /// Where something is.
    pub fn path(&self, row: usize) -> Option<PathBuf> {
        let shown = self.shown.borrow();
        (row < shown.len()).then(|| self.path_of(shown.key(row)))
    }

    fn path_of(&self, key: &OsStr) -> PathBuf {
        match &self.place {
            Place::Folder(folder) => folder.join(key),
            // It has the whole path there.
            Place::Trash => key.into(),
        }
    }

    pub fn chosen_count(&self) -> usize {
        self.chosen.borrow().len()
    }

    pub fn is_chosen(&self, row: usize) -> bool {
        let shown = self.shown.borrow();
        row < shown.len() && self.chosen.borrow().contains(shown.key(row))
    }

    /// The chosen ones, from the top.
    pub fn chosen_rows(&self) -> Vec<usize> {
        let (shown, chosen) = (self.shown.borrow(), self.chosen.borrow());
        if chosen.is_empty() {
            return Vec::new();
        }
        (0..shown.len())
            .filter(|&row| chosen.contains(shown.key(row)))
            .collect()
    }

    pub fn chosen_paths(&self) -> Vec<PathBuf> {
        let rows = self.chosen_rows();
        rows.into_iter().filter_map(|row| self.path(row)).collect()
    }

    /// Chooses only these.
    pub fn choose(&self, keys: impl IntoIterator<Item = OsString>) {
        *self.chosen.borrow_mut() = keys.into_iter().collect();
        self.all.set(false);
        self.notify.reset();
    }

    pub fn choose_all(&self) {
        let shown = self.shown.borrow();
        let keys: Vec<_> = (0..shown.len())
            .map(|row| shown.key(row).to_owned())
            .collect();
        let reading = shown.reading;
        drop(shown);
        self.choose(keys);
        self.all.set(reading);
    }

    /// A click, with Ctrl (`more`) or Shift (`range`).
    pub fn click(&self, row: usize, more: bool, range: bool) {
        let shown = self.shown.borrow();
        if row >= shown.len() {
            return;
        }
        let key = shown.key(row).to_owned();
        self.all.set(false);
        let mut chosen = self.chosen.borrow_mut();
        if range {
            let anchor = self.anchor.borrow();
            let from = anchor.as_deref().and_then(|key| shown.find(key));
            let from = from.unwrap_or(row);
            if !more {
                chosen.clear();
            }
            chosen.extend((from.min(row)..=from.max(row)).map(|row| shown.key(row).to_owned()));
        } else {
            if !more {
                chosen.clear();
                chosen.insert(key.clone());
            } else if !chosen.remove(&key) {
                chosen.insert(key.clone());
            }
            *self.anchor.borrow_mut() = Some(key);
        }
        drop((shown, chosen));
        self.notify.reset();
    }

    /// A box was drawn around these. With Ctrl they join the ones from before.
    pub fn boxed(&self, rows: impl Iterator<Item = usize>, more: bool) {
        let shown = self.shown.borrow();
        self.all.set(false);
        let mut chosen = self.chosen.borrow_mut();
        if !more {
            chosen.clear();
        }
        chosen.extend(
            rows.filter(|&row| row < shown.len())
                .map(|row| shown.key(row).to_owned()),
        );
        drop((shown, chosen));
        self.notify.reset();
    }

    /// The first one that starts like this.
    pub fn starting_with(&self, text: &str) -> Option<usize> {
        let text = text.to_lowercase();
        let shown = self.shown.borrow();
        (0..shown.len()).find(|&row| {
            let name = shown.entry(row).name.to_string_lossy();
            name.to_lowercase().starts_with(&text)
        })
    }

    /// Its name as it is shown.
    pub fn name<'a>(&self, entry: &'a Entry) -> &'a OsStr {
        match self.looks.endings.get() {
            true => &entry.name,
            false => words::without_ending(&entry.name, entry.kind),
        }
    }

    pub fn count(&self, key: &OsStr) -> Option<u64> {
        let known = self.counts.borrow().get(key).copied();
        let (count, still) = known.unwrap_or_default();
        if !still {
            self.counts
                .borrow_mut()
                .insert(key.to_owned(), (count, true));
            let _ = self.to_count.send((key.to_owned(), self.path_of(key)));
        }
        count
    }
}

impl Model for Rows {
    type Data = ui::File;

    fn row_count(&self) -> usize {
        self.shown.borrow().len()
    }

    fn row_data(&self, row: usize) -> Option<ui::File> {
        let shown = self.shown.borrow();
        if row >= shown.len() {
            return None;
        }
        let entry = shown.entry(row);
        let key = shown.key(row);
        let (icon, kind) = words::kind(&entry.name, entry.kind);
        let folder = entry.kind.is_folder();
        let size = if folder {
            self.count(key).map(words::items).unwrap_or_default()
        } else {
            words::size(entry.size)
        };
        let facts = [words::day(entry.modified), size.clone(), kind];
        let facts: Vec<SharedString> = facts.into_iter().map(Into::into).collect();
        let picture = (icon == "image")
            .then(|| {
                self.looks
                    .get(self.path_of(key), entry.modified, entry.size)
            })
            .flatten();
        Some(ui::File {
            has_picture: picture.is_some(),
            picture: picture.unwrap_or_default(),
            name: self.name(entry).to_string_lossy().as_ref().into(),
            icon: icon.into(),
            folder,
            note: size.into(),
            facts: ModelRc::new(VecModel::from(facts)),
            chosen: self.chosen.borrow().contains(key),
            off: self.is_off(entry),
        })
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use porcelain_files_engine::Kind;

    use super::*;

    fn folder(files: u32, reading: bool) -> Shown {
        let entry = |i| Entry {
            name: OsString::from(format!("{i}.txt")).into(),
            kind: Kind::File,
            size: 1,
            modified: 0,
            hidden: false,
        };
        Shown {
            entries: Arc::new((0..files).map(entry).collect()),
            order: (0..files).collect(),
            reading,
            ..Default::default()
        }
    }

    #[test]
    fn all_of_a_folder_that_is_still_read() {
        let rows = Rows::new(Place::Trash, Rc::new(Looks::new(|| {})), || {});
        rows.show(folder(2, true));
        rows.choose_all();
        assert_eq!(rows.chosen_rows().len(), 2);
        rows.show(folder(3, true));
        assert_eq!(rows.chosen_rows().len(), 3);
        rows.show(folder(5, false));
        assert_eq!(rows.chosen_rows().len(), 5);
        // What is new after that wasn't meant.
        rows.show(folder(6, false));
        assert_eq!(rows.chosen_rows().len(), 5);

        // Nor is what comes after something else was chosen.
        rows.show(folder(2, true));
        rows.choose_all();
        rows.click(1, true, false);
        rows.show(folder(5, false));
        assert_eq!(rows.chosen_rows(), [0]);
        rows.show(folder(2, true));
        rows.choose_all();
        rows.choose([]);
        rows.show(folder(5, false));
        assert!(rows.chosen_rows().is_empty());
    }
}
