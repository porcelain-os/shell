//! Finding words in a document whose pages are read one after the other.

use std::collections::{BTreeMap, HashMap};
use std::ops::Range;

use porcelain_pdf::{Index, Wanted};

#[derive(Default)]
pub struct Find {
    pub open: bool,
    wanted: Option<Wanted>,
    /// Every page that was read, also from before.
    read: HashMap<usize, Index>,
    found: BTreeMap<usize, Vec<Range<usize>>>,
    /// The one that is shown: its page, and which one there.
    shown: Option<(usize, usize)>,
    /// From this page on, the first one is still to be shown.
    from: Option<usize>,
}

impl Find {
    /// Another document, or another version of it.
    pub fn clear(&mut self) {
        self.read.clear();
        (self.found, self.shown) = (BTreeMap::new(), None);
        self.from = self.wanted.as_ref().map(|_| 0);
    }

    pub fn search(&mut self, text: &str, from: usize) {
        self.wanted = Wanted::new(text);
        (self.found, self.shown) = (BTreeMap::new(), None);
        self.from = self.wanted.as_ref().map(|_| from);
        if let Some(wanted) = &self.wanted {
            let all = self
                .read
                .iter()
                .map(|(page, index)| (*page, index.find(wanted)));
            self.found = all.filter(|(_, found)| !found.is_empty()).collect();
        }
    }

    pub fn close(&mut self) {
        self.open = false;
        self.search("", 0);
    }

    pub fn has_read(&self, page: usize) -> bool {
        self.read.contains_key(&page)
    }

    pub fn add(&mut self, page: usize, index: Index) {
        if let Some(wanted) = &self.wanted {
            let found = index.find(wanted);
            if !found.is_empty() {
                self.found.insert(page, found);
            }
        }
        self.read.insert(page, index);
    }

    /// The next page to read for it, if there is one.
    pub fn next_page(&self, pages: usize, at: usize) -> Option<usize> {
        self.wanted.as_ref()?;
        let from = self.from.unwrap_or(at);
        (0..pages)
            .map(|i| (from + i) % pages)
            .find(|page| !self.has_read(*page))
    }

    /// Shows the first one, once it is sure which one that is.
    pub fn first(&mut self, pages: usize) -> bool {
        let Some(from) = self.from else { return false };
        for page in (0..pages).map(|i| (from + i) % pages) {
            if !self.has_read(page) {
                return false;
            }
            if self.found.contains_key(&page) {
                (self.shown, self.from) = (Some((page, 0)), None);
                return true;
            }
        }
        self.from = None;
        false
    }

    /// The next one, or the one before it; after the last comes the first.
    pub fn step(&mut self, forward: bool) -> bool {
        let Some((page, i)) = self.shown else {
            return false;
        };
        let here = self.found.get(&page).map_or(0, Vec::len);
        self.shown = if forward && i + 1 < here {
            Some((page, i + 1))
        } else if !forward && i > 0 {
            Some((page, i - 1))
        } else if forward {
            let mut after = self.found.range(page + 1..);
            let next = after.next().or_else(|| self.found.iter().next());
            next.map(|(page, _)| (*page, 0))
        } else {
            let mut before = self.found.range(..page);
            let next = before.next_back().or_else(|| self.found.iter().next_back());
            next.map(|(page, found)| (*page, found.len() - 1))
        };
        true
    }

    pub fn shown(&self) -> Option<(usize, Range<usize>)> {
        let (page, i) = self.shown?;
        Some((page, self.found.get(&page)?.get(i)?.clone()))
    }

    /// What was found on a page, and whether it is the one that is shown.
    pub fn on(&self, page: usize) -> impl Iterator<Item = (Range<usize>, bool)> {
        let found = self.found.get(&page).into_iter().flatten().enumerate();
        found.map(move |(i, range)| (range.clone(), self.shown == Some((page, i))))
    }

    pub fn is_empty(&self) -> bool {
        self.found.is_empty()
    }

    /// Like "2 of 5".
    pub fn note(&self, pages: usize) -> String {
        let all: usize = self.found.values().map(Vec::len).sum();
        match self.shown {
            Some((page, i)) => {
                let before: usize = self.found.range(..page).map(|(_, found)| found.len()).sum();
                format!("{} of {all}", before + i + 1)
            }
            None if self.wanted.is_some() && self.read.len() >= pages => "None".into(),
            None => String::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use porcelain_pdf::{Letters, Rect, Words};

    use super::*;

    fn index(text: &str) -> Index {
        let all = (1..=text.len()).map(|end| {
            let place = Rect {
                x: end as f32 * 5.,
                y: 0.,
                width: 5.,
                height: 10.,
            };
            (end as u32, place)
        });
        let letters = Letters {
            text: text.into(),
            all: all.collect(),
        };
        Words::new(&letters).index()
    }

    #[test]
    fn it_starts_from_the_page_that_is_read_and_goes_around() {
        let mut find = Find::default();
        find.search("sea", 2);
        let pages = ["sea sea", "hills", "nothing", "the sea"];
        let mut order = Vec::new();
        while let Some(page) = find.next_page(4, 0) {
            order.push(page);
            find.add(page, index(pages[page]));
            find.first(4);
        }
        assert_eq!(order[..2], [2, 3]);
        assert_eq!(find.note(4), "3 of 3");
        assert_eq!(find.shown().unwrap(), (3, 4..7));
        let mut notes = Vec::new();
        for forward in [true, true, true, false, false] {
            assert!(find.step(forward));
            notes.push(find.note(4));
        }
        assert_eq!(notes, ["1 of 3", "2 of 3", "3 of 3", "2 of 3", "1 of 3"]);
        find.step(false);
        assert_eq!(find.note(4), "3 of 3");
        assert_eq!(find.on(0).count(), 2);
        find.search("moon", 0);
        assert!(!find.first(4) && find.is_empty() && !find.step(true));
        assert_eq!(find.note(4), "None");
        find.close();
        assert_eq!((find.note(4), find.next_page(9, 0)), (String::new(), None));
    }
}
