//! Where things are on the desktop: in the cells of a grid that is counted down its columns. They
//! follow the order until someone moves one. From then on everything stays where it is.

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::Path;

use anyhow::Context as _;
use serde::{Deserialize, Serialize};

/// Column and row.
type Cell = (u32, u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Grid {
    pub down: u32,
    pub across: u32,
}

impl Grid {
    fn number(self, (column, row): Cell) -> usize {
        (column * self.down + row) as usize
    }

    fn cell(self, number: usize) -> Cell {
        let number = number as u32;
        (number / self.down, number % self.down)
    }

    fn has(self, (column, row): Cell) -> bool {
        column < self.across && row < self.down
    }

    /// The free cell that is the nearest.
    fn near(self, (column, row): Cell, taken: &HashSet<Cell>) -> Option<Cell> {
        let all = (0..self.across).flat_map(|column| (0..self.down).map(move |row| (column, row)));
        all.filter(|cell| !taken.contains(cell))
            .min_by_key(|cell| cell.0.abs_diff(column).pow(2) + cell.1.abs_diff(row).pow(2))
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Cells {
    places: HashMap<OsString, Cell>,
    /// Those that were dropped here and are on their way.
    coming: HashMap<OsString, Cell>,
    /// Something isn't in the file yet.
    pub news: bool,
}

#[derive(Serialize, Deserialize)]
struct Kept {
    // Names can be anything, not only words.
    places: Vec<(OsString, Cell)>,
}

impl Cells {
    pub fn load(file: &Path) -> Self {
        let kept = fs::read(file).ok();
        let kept = kept.and_then(|text| serde_json::from_slice::<Kept>(&text).ok());
        let places = kept.map(|kept| kept.places.into_iter().collect());
        Self {
            places: places.unwrap_or_default(),
            ..Self::default()
        }
    }

    pub fn save(&mut self, file: &Path) -> anyhow::Result<()> {
        self.news = false;
        let mut places: Vec<_> = self.places.clone().into_iter().collect();
        places.sort_unstable();
        fs::create_dir_all(file.parent().context("a folder")?)?;
        let new = file.with_extension("json.new");
        fs::write(&new, serde_json::to_vec(&Kept { places })?)?;
        Ok(fs::rename(&new, file)?)
    }

    /// Someone moved one.
    pub fn is_arranged(&self) -> bool {
        !self.places.is_empty()
    }

    /// The order decides again.
    pub fn forget(&mut self) {
        self.places.clear();
        self.news = true;
    }

    pub fn renamed(&mut self, old: &OsStr, new: &OsStr) {
        if let Some(cell) = self.places.remove(old) {
            self.places.insert(new.to_owned(), cell);
            self.news = true;
        }
    }

    /// The number of the cell for each of these. Those without a place of their own get the first
    /// free ones. `whole` says that there are no others.
    pub fn lay(&mut self, names: &[OsString], grid: Grid, whole: bool) -> Vec<usize> {
        for name in names {
            if let Some(cell) = self.coming.remove(name) {
                self.places.insert(name.clone(), cell);
                self.news = true;
            }
        }
        if whole && self.is_arranged() {
            let here: HashSet<_> = names.iter().collect();
            let before = self.places.len();
            self.places.retain(|name, _| here.contains(name));
            self.news |= self.places.len() != before;
        }
        let mut taken = HashSet::new();
        let own: Vec<_> = names
            .iter()
            .map(|name| {
                let cell = self.places.get(name).copied();
                cell.filter(|&cell| grid.has(cell) && taken.insert(cell))
            })
            .collect();
        // The others may only not be read yet.
        taken.extend(self.places.values().chain(self.coming.values()));
        let mut free = (0..)
            .map(|number| grid.cell(number))
            .filter(|cell| !taken.contains(cell));
        let arranged = self.is_arranged();
        let mut cells = Vec::with_capacity(names.len());
        for (name, own) in names.iter().zip(own) {
            let cell = own.unwrap_or_else(|| free.next().expect("columns never end"));
            if arranged && !self.places.contains_key(name) {
                self.places.insert(name.clone(), cell);
                self.news = true;
            }
            cells.push(grid.number(cell));
        }
        cells
    }

    /// Moves these so that the one that was grabbed gets to this cell. The others go with it. `at` is
    /// where everything is now.
    pub fn put(
        &mut self,
        names: &[OsString],
        at: &[usize],
        moved: &[usize],
        grabbed: usize,
        to: usize,
        grid: Grid,
    ) {
        self.places = names
            .iter()
            .cloned()
            .zip(at.iter().map(|&number| grid.cell(number)))
            .collect();
        self.news = true;
        let of = |i: usize| grid.cell(at[i]);
        let stay = (0..names.len()).filter(|i| !moved.contains(i));
        let mut taken: HashSet<Cell> = stay.map(of).collect();
        let (from, to) = (of(grabbed), grid.cell(to));
        let first = std::iter::once(grabbed);
        for i in first.chain(moved.iter().copied().filter(|&i| i != grabbed)) {
            let (column, row) = of(i);
            let by = |v: u32, from: u32, to: u32, most: u32| {
                (i64::from(v) + i64::from(to) - i64::from(from)).clamp(0, i64::from(most) - 1)
                    as u32
            };
            let wish = (
                by(column, from.0, to.0, grid.across),
                by(row, from.1, to.1, grid.down),
            );
            // A full desktop: it stays.
            let cell = grid.near(wish, &taken).unwrap_or((column, row));
            taken.insert(cell);
            self.places.insert(names[i].clone(), cell);
        }
    }

    /// These come soon, to this cell and around it.
    pub fn expect(
        &mut self,
        names: &[OsString],
        at: &[usize],
        coming: Vec<OsString>,
        to: usize,
        grid: Grid,
    ) {
        self.places = names
            .iter()
            .cloned()
            .zip(at.iter().map(|&number| grid.cell(number)))
            .collect();
        self.news = true;
        self.coming.clear();
        let mut taken: HashSet<Cell> = self.places.values().copied().collect();
        for name in coming {
            if let Some(cell) = grid.near(grid.cell(to), &taken) {
                taken.insert(cell);
                self.coming.insert(name, cell);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GRID: Grid = Grid { down: 3, across: 4 };

    fn names(all: &[&str]) -> Vec<OsString> {
        all.iter().map(|&name| name.into()).collect()
    }

    #[test]
    fn they_follow_the_order_until_one_is_moved() {
        let mut cells = Cells::default();
        let four = names(&["a", "b", "c", "d"]);
        assert_eq!(cells.lay(&four, GRID, true), [0, 1, 2, 3]);
        assert_eq!(cells.lay(&four[1..], GRID, true), [0, 1, 2]);

        // b to the last column: the others stay, and so does the hole.
        let at = cells.lay(&four, GRID, true);
        cells.put(&four, &at, &[1], 1, 10, GRID);
        assert_eq!(cells.lay(&four, GRID, true), [0, 10, 2, 3]);
        assert_eq!(cells.lay(&four[1..], GRID, false), [10, 2, 3]);
        // A new one takes the first free cell, and stays there when a goes.
        assert_eq!(
            cells.lay(&names(&["0", "a", "b", "c", "d"]), GRID, true),
            [1, 0, 10, 2, 3]
        );
        assert_eq!(cells.lay(&names(&["0", "b"]), GRID, true), [1, 10]);

        cells.forget();
        assert_eq!(cells.lay(&four, GRID, true), [0, 1, 2, 3]);
    }

    #[test]
    fn several_keep_their_shape_and_nothing_lies_on_another() {
        let mut cells = Cells::default();
        let five = names(&["a", "b", "c", "d", "e"]);
        let at = cells.lay(&five, GRID, true);
        cells.put(&five, &at, &[0, 1], 1, 7, GRID);
        assert_eq!(cells.lay(&five, GRID, true), [6, 7, 2, 3, 4]);
        // Onto d: next to it.
        let at = cells.lay(&five, GRID, true);
        cells.put(&five, &at, &[2], 2, 3, GRID);
        let now = cells.lay(&five, GRID, true);
        assert_eq!(now[3], 3);
        assert_ne!(now[2], 3);
        assert_eq!(now.iter().collect::<HashSet<_>>().len(), 5);
    }

    #[test]
    fn a_smaller_screen_forgets_nothing() {
        let mut cells = Cells::default();
        let two = names(&["a", "b"]);
        let at = cells.lay(&two, GRID, true);
        cells.put(&two, &at, &[1], 1, 11, GRID);
        let small = Grid { down: 2, across: 2 };
        assert_eq!(cells.lay(&two, small, true), [0, 1]);
        assert_eq!(cells.lay(&two, GRID, true), [0, 11]);
    }

    #[test]
    fn what_was_dropped_comes_to_its_cell() {
        let mut cells = Cells::default();
        let one = names(&["a"]);
        let at = cells.lay(&one, GRID, true);
        cells.expect(&one, &at, names(&["x", "y"]), 5, GRID);
        let now = cells.lay(&names(&["a", "x", "y"]), GRID, true);
        assert_eq!(now[..2], [0, 5]);
        // Half of the folder is read: nobody gets the place of one that comes later.
        let half = cells.lay(&names(&["0", "x"]), GRID, false);
        assert_eq!(half, [1, 5]);
        assert_eq!(
            cells.lay(&names(&["0", "a", "x", "y"]), GRID, true)[..3],
            [1, 0, 5]
        );
        assert!([2, 4, 8].contains(&now[2]));
    }

    #[test]
    fn places_and_odd_names_survive_the_file() {
        use std::os::unix::ffi::OsStringExt as _;
        let folder = std::env::temp_dir().join(format!("cells-{}", std::process::id()));
        let file = folder.join("places.json");
        let odd = [OsString::from_vec(b"\xff \n".to_vec())];
        let mut cells = Cells::default();
        cells.put(&odd, &[0], &[0], 0, 4, GRID);
        cells.renamed(&odd[0], OsStr::new("b"));
        cells.renamed(OsStr::new("b"), &odd[0]);
        cells.save(&file).unwrap();
        assert_eq!(Cells::load(&file), cells);
        assert_eq!(Cells::load(&folder.join("none")), Cells::default());
        fs::remove_dir_all(folder).unwrap();
    }
}
