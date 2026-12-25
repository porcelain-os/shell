//! What the demos show and what happens in them.

use crate::{Bit, Demo, File, Gallery, News, Shelf, SortItem, TableRow, Toasts, TreeItem};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

fn list<T: Clone + 'static>(items: impl IntoIterator<Item = T>) -> Rc<VecModel<T>> {
    Rc::new(VecModel::from(items.into_iter().collect::<Vec<_>>()))
}

fn words(items: &[&str]) -> Rc<VecModel<SharedString>> {
    list(items.iter().map(|&s| s.into()))
}

pub fn fill(window: &Gallery) {
    let demo = window.global::<Demo>();
    sorting(&demo);
    table(&demo);
    tree(&demo);
    files(window);
    shelves(window);
    typing(&demo);
    finding(window);
    tabs(&demo);
    news(&demo);

    let all: Vec<SharedString> = porcelain_kit::art::icon_names().map(Into::into).collect();
    let shown = list(all.iter().cloned());
    demo.set_icons(shown.clone().into());
    demo.on_find_icon(move |text| {
        let text = text.trim().to_lowercase();
        let found = all.iter().filter(|n| n.contains(text.as_str())).cloned();
        shown.set_vec(found.collect::<Vec<_>>());
    });
}

fn sorting(demo: &Demo) {
    let item = |(icon, text): (&str, &str)| SortItem {
        icon: icon.into(),
        text: text.into(),
        app: SharedString::new(),
    };
    let apps = [
        ("folder", "Files"),
        ("terminal", "Terminal"),
        ("edit-3", "Text Editor"),
    ];
    let order = list(apps.map(item));
    demo.set_order(order.clone().into());
    demo.on_reorder({
        let order = order.clone();
        move |from, to| {
            let moved = order.remove(from as usize);
            order.insert(to as usize, moved);
        }
    });
    demo.on_take_out(move |at| {
        order.remove(at as usize);
    });
}

fn table(demo: &Demo) {
    let mut rows = [
        ("Morning.mp3", "Music", 8),
        ("Beach.jpg", "Picture", 3),
        ("Birthday.mp4", "Video", 412),
        ("Letter.txt", "Text", 1),
        ("Contract.pdf", "PDF", 2),
    ];
    let shown = Rc::new(VecModel::default());
    demo.set_table(shown.clone().into());
    let mut sort = move |column: i32, down: bool| {
        match column {
            0 => rows.sort_by_key(|r| r.0),
            1 => rows.sort_by_key(|r| r.1),
            _ => rows.sort_by_key(|r| r.2),
        }
        if down {
            rows.reverse();
        }
        let row = |(name, kind, size): (&str, &str, i32)| {
            let cells: [SharedString; 3] = [name.into(), kind.into(), format!("{size} MB").into()];
            TableRow {
                cells: ModelRc::new(VecModel::from(cells.to_vec())),
            }
        };
        shown.set_vec(rows.map(row).to_vec());
    };
    sort(0, false);
    let sort = RefCell::new(sort);
    demo.on_sort(move |column, down| (sort.borrow_mut())(column, down));
}

fn tree(demo: &Demo) {
    // Depth, icon, name. What is deeper than the one above it is inside it.
    const ALL: [(i32, &str, &str); 9] = [
        (0, "folder", "Documents"),
        (1, "folder", "Letters"),
        (2, "file-text", "Thank you.txt"),
        (1, "file-text", "Recipes.txt"),
        (0, "folder", "Pictures"),
        (1, "image", "Beach.jpg"),
        (0, "folder", "Music"),
        (1, "music", "Morning.mp3"),
        (0, "folder", "Videos"),
    ];
    let shown = Rc::new(VecModel::default());
    demo.set_tree(shown.clone().into());
    let mut open = BTreeSet::from(["Documents"]);
    let draw = move |open: &BTreeSet<&str>| {
        let mut closed_at = i32::MAX;
        let mut rows = Vec::new();
        for (depth, icon, name) in ALL {
            if depth > closed_at {
                continue;
            }
            let folder = icon == "folder";
            let is_open = open.contains(name);
            closed_at = if folder && !is_open { depth } else { i32::MAX };
            rows.push(TreeItem {
                icon: icon.into(),
                text: name.into(),
                depth,
                folder,
                open: is_open,
            });
        }
        shown.set_vec(rows);
        shown.clone()
    };
    let shown = draw(&open);
    let turn = move |index: i32, opens: bool| {
        let Some(row) = shown.row_data(index as usize) else {
            return;
        };
        let Some(name) = ALL.iter().map(|r| r.2).find(|n| *n == row.text.as_str()) else {
            return;
        };
        if opens {
            open.insert(name);
        } else {
            open.remove(name);
        }
        draw(&open);
    };
    let turn = RefCell::new(turn);
    demo.on_turn(move |index, opens| (turn.borrow_mut())(index, opens));
}

/// The files, which are chosen, and where a row of them started.
struct Chosen {
    files: Rc<VecModel<File>>,
    first: Cell<usize>,
    before: RefCell<Vec<File>>,
    undo: Cell<i32>,
}

impl Chosen {
    fn choose(&self, chosen: impl Fn(usize, &File) -> bool) -> i32 {
        let mut count = 0;
        for i in 0..self.files.row_count() {
            let mut file = self.files.row_data(i).expect("counted");
            let now = chosen(i, &file);
            count += i32::from(now);
            // Only what changed is drawn again.
            if file.chosen != now {
                file.chosen = now;
                self.files.set_row_data(i, file);
            }
        }
        count
    }
}

fn files(window: &Gallery) {
    let demo = window.global::<Demo>();
    let file = |(name, icon, note, changed, kind): (&str, &str, &str, &str, &str)| File {
        name: name.into(),
        icon: icon.into(),
        folder: icon.is_empty(),
        note: note.into(),
        facts: ModelRc::from([changed.into(), note.into(), kind.into()]),
        ..Default::default()
    };
    let all = [
        ("Documents", "", "12 items", "12 Dec 2026", "Folder"),
        ("Pictures", "", "240 items", "18 Dec 2026", "Folder"),
        ("Music", "", "86 items", "3 Dec 2026", "Folder"),
        ("Beach.jpg", "image", "3 MB", "12 Jul 2026", "JPEG picture"),
        ("Recipes.txt", "file-text", "12 KB", "2 Dec 2026", "Text"),
        ("Morning.mp3", "music", "8 MB", "21 Nov 2026", "MP3 music"),
        ("Birthday.mp4", "film", "412 MB", "9 Oct 2026", "MP4 video"),
        (
            "Screenshot 2026-12-24 at 18.05.12.png",
            "image",
            "2 MB",
            "24 Dec 2026",
            "PNG picture",
        ),
        (
            "Soundtrack_final_version_2.flac",
            "music",
            "31 MB",
            "5 Dec 2026",
            "FLAC music",
        ),
        (
            "Tax return December 2026.pdf",
            "file-text",
            "1 MB",
            "22 Dec 2026",
            "PDF document",
        ),
    ];
    // Days and kilobytes in the order above, to sort by.
    const DAYS: [i32; 10] = [1212, 1218, 1203, 712, 1202, 1121, 1009, 1224, 1205, 1222];
    const SIZES: [i32; 10] = [12, 240, 86, 3_000, 12, 8_000, 412_000, 2_000, 31_000, 1_000];
    let place = move |file: &File| all.iter().position(|f| f.0 == file.name.as_str()).unwrap();
    let shelf = Rc::new(Chosen {
        files: list(all.map(file)),
        first: Cell::new(0),
        before: RefCell::default(),
        undo: Cell::new(-1),
    });
    demo.set_files(shelf.files.clone().into());

    // Every answer says how many are chosen now.
    let tell = {
        let window = window.as_weak();
        move |count| {
            if let Some(window) = window.upgrade() {
                window.global::<Demo>().set_chosen_files(count);
            }
        }
    };
    demo.on_choose({
        let (shelf, tell) = (shelf.clone(), tell.clone());
        move |index, more, range| {
            let index = index as usize;
            tell(if range {
                let first = shelf.first.get();
                shelf.choose(|i, _| (first.min(index)..=first.max(index)).contains(&i))
            } else {
                shelf.first.set(index);
                shelf.choose(|i, f| {
                    if more {
                        f.chosen != (i == index)
                    } else {
                        i == index
                    }
                })
            });
        }
    });
    demo.on_box({
        let (shelf, tell) = (shelf.clone(), tell.clone());
        move |left, right, top, bottom, across, more| {
            tell(shelf.choose(|i, f| {
                let (x, y) = (i as i32 % across, i as i32 / across);
                let inside = (left..=right).contains(&x) && (top..=bottom).contains(&y);
                inside || (more && f.chosen)
            }));
        }
    });
    demo.on_sort_files({
        let shelf = shelf.clone();
        move |column, down| {
            let mut files: Vec<File> = shelf.files.iter().collect();
            files.sort_by(|a, b| {
                let (x, y) = (place(a), place(b));
                let order = match column {
                    1 => DAYS[x].cmp(&DAYS[y]),
                    2 => SIZES[x].cmp(&SIZES[y]),
                    3 => all[x].4.cmp(all[y].4),
                    _ => a.name.cmp(&b.name),
                };
                // Folders stay together at the top.
                let order = if down { order.reverse() } else { order };
                b.folder.cmp(&a.folder).then(order)
            });
            for (i, file) in files.into_iter().enumerate() {
                shelf.files.set_row_data(i, file);
            }
        }
    });
    demo.on_choose_none({
        let (shelf, tell) = (shelf.clone(), tell.clone());
        move || tell(shelf.choose(|_, _| false))
    });
    demo.on_choose_all({
        let (shelf, tell) = (shelf.clone(), tell.clone());
        move || tell(shelf.choose(|_, _| true))
    });
    demo.on_drop({
        let (shelf, weak) = (shelf.clone(), window.as_weak());
        move |folder| {
            let Some(window) = weak.upgrade() else { return };
            let before: Vec<File> = shelf.files.iter().collect();
            let into = before[folder as usize].name.clone();
            let (gone, stay): (Vec<File>, Vec<File>) =
                before.iter().cloned().partition(|f| f.chosen);
            let what = match &gone[..] {
                [one] => format!("“{}” is in “{into}” now", one.name),
                many => format!("{} items are in “{into}” now", many.len()),
            };
            *shelf.before.borrow_mut() = before;
            shelf.files.set_vec(stay);
            window.global::<Demo>().set_chosen_files(0);
            let ticket = window
                .global::<Toasts>()
                .invoke_say(what.into(), "Undo".into());
            shelf.undo.set(ticket);
        }
    });
    window.global::<Toasts>().on_acted({
        let weak = window.as_weak();
        move |ticket| {
            let Some(window) = weak.upgrade() else { return };
            if shelf.undo.get() == ticket {
                shelf.files.set_vec(shelf.before.take());
            } else {
                let toasts = window.global::<Toasts>();
                toasts.invoke_say("“Beach.jpg” is back".into(), "".into());
            }
        }
    });
}

/// Folders side by side: what is in each, and which ones are open.
struct Folders {
    all: BTreeMap<String, Vec<(String, &'static str)>>,
    shown: Rc<VecModel<Shelf>>,
    // The names of the open ones, and the column that is dragged from.
    open: Vec<String>,
    from: usize,
    first: usize,
}

impl Folders {
    /// `open` is the folder in it that is chosen already.
    fn shelf(&self, name: &str, open: Option<&str>) -> Shelf {
        let files = self.all.get(name).into_iter().flatten();
        let files: Vec<File> = files
            .map(|(name, icon)| File {
                name: name.into(),
                icon: (*icon).into(),
                folder: icon.is_empty(),
                chosen: Some(name.as_str()) == open,
                ..Default::default()
            })
            .collect();
        let start = files.iter().position(|f| f.chosen);
        Shelf {
            files: Rc::new(VecModel::from(files)).into(),
            start: start.map_or(-1, |at| at as i32),
        }
    }

    fn files(&self, column: usize) -> ModelRc<File> {
        self.shown.row_data(column).expect("it is shown").files
    }

    /// Chooses in a column. One chosen folder opens in the next one. Says how many are chosen.
    fn choose(&mut self, column: usize, chosen: &dyn Fn(usize, &File) -> bool) -> i32 {
        let files = self.files(column);
        let mut all = Vec::new();
        for (i, mut file) in files.iter().enumerate() {
            let now = chosen(i, &file);
            if now {
                all.push(file.clone());
            }
            if file.chosen != now {
                file.chosen = now;
                files.set_row_data(i, file);
            }
        }
        let next = match &all[..] {
            [one] if one.folder => Some(one.name.to_string()),
            _ => None,
        };
        // An open one stays as it is, but nothing in it is chosen, and nothing after it is open.
        if next.is_none() || self.open.get(column + 1) != next.as_ref() {
            self.open.truncate(column + 1);
            while self.shown.row_count() > column + 1 {
                self.shown.remove(self.shown.row_count() - 1);
            }
            if let Some(name) = next {
                self.shown.push(self.shelf(&name, None));
                self.open.push(name);
            }
        } else if self.shown.row_count() > column + 1 {
            self.choose(column + 1, &|_, _| false);
        }
        all.len() as i32
    }

    fn chosen(&self, column: usize) -> Vec<String> {
        let files = self.files(column);
        let chosen = files.iter().filter(|f| f.chosen);
        chosen.map(|f| f.name.to_string()).collect()
    }

    /// The folder in a column, or the one it shows.
    fn target(&self, column: usize, folder: i32) -> String {
        match usize::try_from(folder) {
            Ok(i) => self.files(column).row_data(i).unwrap().name.to_string(),
            Err(_) => self.open[column].clone(),
        }
    }

    /// Not where they already are, and no folder into itself.
    fn takes(&self, column: usize, folder: i32) -> bool {
        let (to, moved) = (self.target(column, folder), self.chosen(self.from));
        to != self.open[self.from]
            && !moved.contains(&to)
            && !self.open[..=column].iter().any(|o| moved.contains(o))
    }

    fn drop(&mut self, column: usize, folder: i32, copy: bool) -> (usize, String) {
        let (to, moved) = (self.target(column, folder), self.chosen(self.from));
        let source = self.all.get_mut(&self.open[self.from]).unwrap();
        let gone: Vec<_> = source
            .iter()
            .filter(|f| moved.contains(&f.0))
            .cloned()
            .collect();
        if !copy {
            source.retain(|f| !moved.contains(&f.0));
        }
        let into = self.all.entry(to.clone()).or_default();
        for file in &gone {
            if !into.contains(file) {
                into.push(file.clone());
            }
        }
        // Draws the open ones again, up to one that isn't there anymore.
        let open = std::mem::take(&mut self.open);
        self.shown.set_vec(Vec::new());
        for (i, name) in open.iter().enumerate() {
            let shelf = self.shelf(name, open.get(i + 1).map(String::as_str));
            let goes_on = shelf.start >= 0;
            self.shown.push(shelf);
            self.open.push(name.clone());
            if !goes_on {
                break;
            }
        }
        (gone.len(), to)
    }
}

fn shelves(window: &Gallery) {
    let inside = |files: &[(&str, &'static str)]| -> Vec<(String, &'static str)> {
        files.iter().map(|(n, i)| ((*n).to_owned(), *i)).collect()
    };
    let all = BTreeMap::from([
        (
            "Home".to_owned(),
            inside(&[
                ("Documents", ""),
                ("Downloads", ""),
                ("Music", ""),
                ("Pictures", ""),
                ("Videos", ""),
            ]),
        ),
        (
            "Pictures".to_owned(),
            inside(&[
                ("Norway", ""),
                ("Wallpapers", ""),
                ("Dunes.jpg", "image"),
                ("Harbour.jpg", "image"),
                ("Haze.jpg", "image"),
                ("Night.jpg", "image"),
                ("Contact sheet.pdf", "file-text"),
                ("Notes.txt", "file-text"),
                ("Sunset over the old harbour.jpg", "image"),
            ]),
        ),
        (
            "Norway".to_owned(),
            inside(&[
                ("Day 1", ""),
                ("Day 2", ""),
                ("Fjord.jpg", "image"),
                ("Route.txt", "file-text"),
            ]),
        ),
        ("Day 1".to_owned(), inside(&[("Ferry.jpg", "image")])),
        ("Music".to_owned(), inside(&[("Morning.mp3", "music")])),
    ]);
    let folders = Folders {
        all,
        shown: Rc::default(),
        open: vec!["Home".into(), "Pictures".into()],
        from: 0,
        first: 0,
    };
    for (name, open) in [("Home", Some("Pictures")), ("Pictures", None)] {
        folders.shown.push(folders.shelf(name, open));
    }
    let demo = window.global::<Demo>();
    demo.set_shelves(folders.shown.clone().into());
    demo.set_shelf_chosen(1);
    let folders = Rc::new(RefCell::new(folders));
    let tell = {
        let window = window.as_weak();
        move |count| {
            if let Some(window) = window.upgrade() {
                window.global::<Demo>().set_shelf_chosen(count);
            }
        }
    };
    demo.on_shelf_choose({
        let (folders, tell) = (folders.clone(), tell.clone());
        move |column, index, more, range| {
            let (mut folders, index) = (folders.borrow_mut(), index as usize);
            if !range {
                folders.first = index;
            }
            let (from, to) = (folders.first.min(index), folders.first.max(index));
            tell(folders.choose(column as usize, &|i, f| {
                if range {
                    (from..=to).contains(&i)
                } else if more {
                    f.chosen != (i == index)
                } else {
                    i == index
                }
            }));
        }
    });
    demo.on_shelf_box({
        let (folders, tell) = (folders.clone(), tell.clone());
        move |column, from, to, more| {
            tell(folders.borrow_mut().choose(column as usize, &|i, f| {
                (from..=to).contains(&(i as i32)) || (more && f.chosen)
            }));
        }
    });
    demo.on_shelf_all({
        let folders = folders.clone();
        move |column, on| tell(folders.borrow_mut().choose(column as usize, &|_, _| on))
    });
    demo.on_shelf_grab({
        let folders = folders.clone();
        move |column| folders.borrow_mut().from = column as usize
    });
    demo.on_shelf_takes({
        let folders = folders.clone();
        move |column, folder| folders.borrow().takes(column as usize, folder)
    });
    demo.on_shelf_drop({
        let weak = window.as_weak();
        move |column, folder, copy| {
            let Some(window) = weak.upgrade() else { return };
            let (count, to) = folders.borrow_mut().drop(column as usize, folder, copy);
            let word = if count == 1 { "item is" } else { "items are" };
            window
                .global::<Toasts>()
                .invoke_say(format!("{count} {word} in “{to}” now").into(), "".into());
        }
    });
}

fn typing(demo: &Demo) {
    const CITIES: [&str; 10] = [
        "Prague",
        "Presov",
        "Berlin",
        "Bratislava",
        "Brno",
        "London",
        "Madrid",
        "Paris",
        "Vienna",
        "Warsaw",
    ];
    let cities = words(&[]);
    demo.set_cities(cities.clone().into());
    demo.on_look_up(move |text| {
        let text = text.trim().to_lowercase();
        let found = CITIES
            .iter()
            .filter(|c| !text.is_empty() && c.to_lowercase().starts_with(&text));
        cities.set_vec(found.map(|&c| c.into()).collect::<Vec<_>>());
    });

    let tags = words(&["Holiday", "Family"]);
    demo.set_tags(tags.clone().into());
    demo.on_add_tag({
        let tags = tags.clone();
        move |tag| {
            if !tags.iter().any(|t| t == tag) {
                tags.push(tag);
            }
        }
    });
    demo.on_remove_tag(move |index| {
        tags.remove(index as usize);
    });
}

fn finding(window: &Gallery) {
    const TEXT: &str = "Porcelain is thin, and porcelain is strong. Hold a porcelain cup to the light and it glows.";
    struct State {
        text: String,
        wanted: String,
        at: usize,
    }
    impl State {
        fn places(&self) -> Vec<usize> {
            if self.wanted.is_empty() {
                return Vec::new();
            }
            let text = self.text.to_ascii_lowercase();
            let wanted = self.wanted.to_ascii_lowercase();
            text.match_indices(&wanted).map(|m| m.0).collect()
        }
    }
    let state = Rc::new(RefCell::new(State {
        text: TEXT.into(),
        wanted: "porcelain".into(),
        at: 0,
    }));
    let bits = Rc::new(VecModel::default());
    let demo = window.global::<Demo>();
    demo.set_bits(bits.clone().into());
    let weak = window.as_weak();
    let draw = move |state: &mut State| {
        let places = state.places();
        state.at = state.at.min(places.len().saturating_sub(1));
        let mut all = Vec::new();
        let mut end = 0;
        for (i, place) in places.iter().copied().enumerate() {
            let next = place + state.wanted.len();
            all.push((&state.text[end..place], 0));
            all.push((&state.text[place..next], 1 + i32::from(i == state.at)));
            end = next;
        }
        all.push((&state.text[end..], 0));
        let bit = |(text, mark): (&str, i32)| Bit {
            text: text.into(),
            mark,
        };
        bits.set_vec(all.into_iter().map(bit).collect::<Vec<_>>());
        if let Some(window) = weak.upgrade() {
            let demo = window.global::<Demo>();
            demo.set_found(places.len() as i32);
            demo.set_found_at(state.at as i32);
        }
    };
    draw(&mut state.borrow_mut());
    demo.on_find({
        let (state, draw) = (state.clone(), draw.clone());
        move |text| {
            let mut state = state.borrow_mut();
            (state.wanted, state.at) = (text.into(), 0);
            draw(&mut state);
        }
    });
    demo.on_find_step({
        let (state, draw) = (state.clone(), draw.clone());
        move |way| {
            let mut state = state.borrow_mut();
            let count = state.places().len();
            if count > 0 {
                state.at = (state.at + count).wrapping_add_signed(way as isize) % count;
            }
            draw(&mut state);
        }
    });
    demo.on_replace(move |with, all| {
        let mut state = state.borrow_mut();
        let places = state.places();
        for (i, place) in places.iter().copied().enumerate().rev() {
            if all || i == state.at {
                let end = place + state.wanted.len();
                state.text.replace_range(place..end, &with);
            }
        }
        draw(&mut state);
    });
}

fn tabs(demo: &Demo) {
    let tabs = words(&["Home", "Pictures", "Notes.txt"]);
    demo.set_tabs(tabs.clone().into());
    demo.on_add_tab({
        let tabs = tabs.clone();
        move || tabs.push("New tab".into())
    });
    demo.on_close_tab(move |index| {
        tabs.remove(index as usize);
    });
}

fn news(demo: &Demo) {
    let news = Rc::new(VecModel::<News>::default());
    demo.set_news(news.clone().into());
    let next = Cell::new(0);
    demo.on_tell({
        let news = news.clone();
        move |icon, title, text, action| {
            next.set(next.get() + 1);
            news.push(News {
                id: next.get(),
                icon,
                title,
                text,
                action,
            });
        }
    });
    demo.on_told(move |id| {
        if let Some(index) = news.iter().position(|n| n.id == id) {
            news.remove(index);
        }
    });
}
