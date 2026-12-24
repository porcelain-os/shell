//! What the demos show and what happens in them.

use crate::{Bit, Demo, File, Gallery, News, SortItem, TableRow, Toasts, TreeItem};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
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
struct Shelf {
    files: Rc<VecModel<File>>,
    first: Cell<usize>,
    before: RefCell<Vec<File>>,
    undo: Cell<i32>,
}

impl Shelf {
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
    let file = |(name, icon, note): (&str, &str, &str)| File {
        name: name.into(),
        icon: icon.into(),
        folder: icon.is_empty(),
        note: note.into(),
        ..Default::default()
    };
    let all = [
        ("Documents", "", "12 items"),
        ("Pictures", "", "240 items"),
        ("Music", "", "86 items"),
        ("Beach.jpg", "image", "3 MB"),
        ("Recipes.txt", "file-text", "12 KB"),
        ("Morning.mp3", "music", "8 MB"),
        ("Birthday.mp4", "film", "412 MB"),
    ];
    let shelf = Rc::new(Shelf {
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
        move |left, right, top, bottom, across| {
            tell(shelf.choose(|i, _| {
                let (x, y) = (i as i32 % across, i as i32 / across);
                (left..=right).contains(&x) && (top..=bottom).contains(&y)
            }));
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
