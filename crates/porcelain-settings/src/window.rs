//! The Settings window. It shows the settings file and writes every change to it at once; the
//! settings daemon, the bar and the dock follow the file. A change made elsewhere (the control
//! center, Text Editor) shows up here the same way.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::thread;

use anyhow::Context as _;
use porcelain_settings::displays::{self, Output};
use porcelain_ui::apps::{self, App, Picture};
use porcelain_ui::config::{self, Settings};
use porcelain_ui::paint;
use porcelain_ui::theme::token::settings as token;
use rustix::event::{PollFd, PollFlags, poll};
use slint::{ComponentHandle, Model as _, ModelRc, SharedString, VecModel, Weak};

use crate::pictures::{self, Pictures};
use crate::screens::{self, Screen};

/// What Slint makes of ui/settings.slint.
#[allow(clippy::all, clippy::pedantic)]
mod ui {
    slint::include_modules!();
}

/// The app id, which the dock and niri's rules know the window by.
const APP_ID: &str = "porcelain-settings";

struct State {
    settings: Settings,
    outputs: HashMap<String, Output>,
    apps: HashMap<String, App>,
    /// What each page shows now, to leave alone what didn't change.
    screens: Option<Vec<Screen>>,
    /// Pinned apps that are installed, with their place in the file's list.
    dock: Option<Vec<(usize, String)>>,
    /// The apps offered by "Add an app".
    more: Vec<String>,
    pictures: Rc<Pictures>,
    screen_rows: Rc<VecModel<ui::Screen>>,
    dock_rows: Rc<VecModel<ui::App>>,
}

type Shared = Rc<RefCell<State>>;

pub fn run() -> anyhow::Result<()> {
    let outputs = displays::outputs().unwrap_or_else(|err| {
        log::warn!("can't list the displays: {err:#}");
        HashMap::new()
    });
    let settings = config::load().unwrap_or_else(|err| {
        log::warn!("{err:#}");
        Settings::default()
    });

    let window = ui::SettingsWindow::new().context("can't open a window")?;
    slint::set_xdg_app_id(APP_ID)?;

    let state = Rc::new(RefCell::new(State {
        settings,
        outputs,
        apps: apps::load_all(),
        screens: None,
        dock: None,
        more: Vec::new(),
        pictures: Rc::default(),
        screen_rows: Rc::default(),
        dock_rows: Rc::default(),
    }));
    let page = window.global::<ui::Settings>();
    page.set_screens(state.borrow().screen_rows.clone().into());
    page.set_dock(state.borrow().dock_rows.clone().into());
    connect_pictures(&window, &state);
    connect_changes(&window, &state);
    show_about(&window, &state);
    show(&window, &state);
    // The first picture is dark or solid at once; only later changes fade.
    let appearance = state.borrow().settings.appearance;
    let theme = window.global::<ui::Theme>();
    theme.set_dark_amount(f32::from(u8::from(appearance.dark_mode)));
    theme.set_solid_amount(f32::from(u8::from(appearance.reduce_transparency)));

    // Keeps the file's list of displays complete, for whoever edits it by hand.
    change(&window, &state, |_| {});

    watch(&window, &state)?;
    load_wallpapers(&window);
    in_window(&window.as_weak(), |window| {
        window.global::<ui::Theme>().set_fades(true);
    })?;
    window.run().context("the window stopped")
}

fn connect_pictures(window: &ui::SettingsWindow, state: &Shared) {
    let art = window.global::<ui::Art>();
    let pictures = state.borrow().pictures.clone();
    let p = pictures.clone();
    art.on_icon(move |name, size, scale| p.icon(&name, size.into(), scale.into()));
    let p = pictures.clone();
    art.on_glow(move |name, size, scale| p.glow(&name, size.into(), scale.into()));
    let p = pictures.clone();
    art.on_shape_glow(move |width, height, radius, scale| {
        p.shape_glow(width.into(), height.into(), radius.into(), scale.into())
    });
    let s = state.clone();
    art.on_app(move |id, size, scale| {
        let app = s.borrow().apps.get(id.as_str()).cloned();
        pictures.app(app.as_ref(), &id, size.into(), scale.into())
    });
    let s = state.clone();
    art.on_app_is_icon(move |id| {
        matches!(
            pictures::picture(s.borrow().apps.get(id.as_str())),
            Picture::Glyph(_)
        )
    });
    art.on_glow_reach(|scale| paint::glow_margin(scale.into()) as f32);
}

fn connect_changes(window: &ui::SettingsWindow, state: &Shared) {
    /// Wraps what a callback does to the settings: write it, then show it.
    macro_rules! on {
        ($global:ident . $callback:ident, |$settings:ident, $state:ident $(, $arg:ident)*| $body:expr) => {{
            let (weak, shared) = (window.as_weak(), state.clone());
            window.global::<ui::$global>().$callback(move |$($arg),*| {
                let Some(window) = weak.upgrade() else { return };
                let snapshot = shared.borrow().shown();
                change(&window, &shared, |$settings| {
                    let $state = &snapshot;
                    $body
                });
            });
        }};
    }
    on!(Settings.on_set_dark, |settings, _state, on| {
        settings.appearance.dark_mode = on
    });
    on!(Settings.on_set_solid, |settings, _state, on| {
        settings.appearance.reduce_transparency = on
    });
    on!(Settings.on_set_reduce_motion, |settings, _state, on| {
        settings.appearance.reduce_motion = on
    });
    on!(Settings.on_set_size, |settings, state, id, index| {
        state.pick(settings, "size", &id, index as usize)
    });
    on!(Settings.on_move_app, |settings, state, from, to| {
        move_app(
            &mut settings.dock.pinned,
            &state.dock,
            from as usize,
            to as usize,
        )
    });
    on!(Settings.on_remove_app, |settings, state, index| {
        if let Some((_, id)) = state.dock.get(index as usize) {
            settings.dock.pinned.retain(|p| p != id);
        }
    });
    on!(Dropdown.on_picked, |settings, state, owner, index| {
        if owner == "add-app" {
            if let Some(id) = state.more.get(index as usize) {
                settings.dock.pinned.push(id.clone());
            }
        } else if let Some((what, id)) = owner.split_once(':') {
            state.pick(settings, what, id, index as usize);
        }
    });

    let weak = window.as_weak();
    window.global::<ui::Page>().on_reveal(move |y, height| {
        if let Some(window) = weak.upgrade() {
            window.invoke_reveal(y, height);
        }
    });

    // A display may have been plugged in, or an app installed, since the window opened.
    let (weak, shared) = (window.as_weak(), state.clone());
    window.on_page_opened(move |_| {
        let Some(window) = weak.upgrade() else { return };
        if let Ok(outputs) = displays::outputs() {
            shared.borrow_mut().outputs = outputs;
        }
        shared.borrow_mut().apps = apps::load_all();
        show(&window, &shared);
    });
}

/// What the pages showed when something was clicked, so an index means what was seen.
struct Shown {
    screens: Vec<Screen>,
    dock: Vec<(usize, String)>,
    more: Vec<String>,
}

impl State {
    fn shown(&self) -> Shown {
        Shown {
            screens: self.screens.clone().unwrap_or_default(),
            dock: self.dock.clone().unwrap_or_default(),
            more: self.more.clone(),
        }
    }
}

impl Shown {
    /// Applies a choice from the Displays page.
    fn pick(&self, settings: &mut Settings, what: &str, id: &str, index: usize) {
        let Some(screen) = self.screens.iter().find(|s| s.id == id) else {
            return;
        };
        let display = settings.displays.entry(id.to_owned()).or_default();
        match what {
            "resolution" => screen.pick_resolution(index, display),
            "rate" => screen.pick_rate(index, display),
            "size" => screen.pick_scale(index, display),
            _ => {}
        }
    }
}

/// Moves a pinned app. The page leaves out apps that aren't installed; they keep their place
/// between the others in the file.
fn move_app(pinned: &mut [String], shown: &[(usize, String)], from: usize, to: usize) {
    if from >= shown.len() || to >= shown.len() {
        return;
    }
    let mut ids: Vec<&String> = shown.iter().map(|(_, id)| id).collect();
    let id = ids.remove(from);
    ids.insert(to, id);
    for ((place, was), id) in shown.iter().zip(ids) {
        // The file changed since; the page shows the new list in a moment.
        if pinned.get(*place).is_none_or(|p| p != was) {
            return;
        }
        pinned[*place].clone_from(id);
    }
}

/// Changes the settings file, starting from what it says now, and shows the result.
fn change(window: &ui::SettingsWindow, state: &Shared, edit: impl FnOnce(&mut Settings)) {
    let mut settings = match config::load() {
        Ok(settings) => settings,
        Err(err) => {
            // Broken by hand. It's kept next to the new one, not lost.
            log::warn!("{err:#}");
            let broken = config::dir().join("settings.broken.json");
            if let Err(err) = std::fs::copy(config::path(), &broken) {
                log::warn!("can't keep the broken settings: {err}");
            }
            state.borrow().settings.clone()
        }
    };
    let before = settings.clone();
    displays::fill_in(&mut settings, &state.borrow().outputs);
    edit(&mut settings);
    if (settings != before || !config::path().exists())
        && let Err(err) = config::save(&settings)
    {
        log::error!("can't save the settings: {err:#}");
        settings = before;
    }
    state.borrow_mut().settings = settings;
    show(window, state);
}

fn list<T: Clone + 'static>(items: impl IntoIterator<Item = T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from_iter(items))
}

/// Updates the rows that changed. Replacing the whole list would take the keyboard away from the
/// row that has it.
fn update<T: Clone + PartialEq + 'static>(model: &VecModel<T>, items: Vec<T>) {
    while model.row_count() > items.len() {
        model.remove(model.row_count() - 1);
    }
    for (i, item) in items.into_iter().enumerate() {
        match model.row_data(i) {
            Some(old) if old == item => {}
            Some(_) => model.set_row_data(i, item),
            None => model.push(item),
        }
    }
}

fn choices(labels: &[String]) -> ModelRc<ui::Choice> {
    list(labels.iter().map(|label| ui::Choice {
        text: label.into(),
        app: SharedString::new(),
    }))
}

fn index(index: Option<usize>) -> i32 {
    index.map_or(-1, |i| i as i32)
}

/// Brings the window up to date with the settings.
fn show(window: &ui::SettingsWindow, state: &Shared) {
    let mut state = state.borrow_mut();
    let appearance = state.settings.appearance;
    let theme = window.global::<ui::Theme>();
    theme.set_reduce_motion(appearance.reduce_motion);
    theme.set_dark(appearance.dark_mode);
    theme.set_solid(appearance.reduce_transparency);

    let page = window.global::<ui::Settings>();
    let mut ids: Vec<String> = state.outputs.keys().cloned().collect();
    screens::order(&mut ids);
    let none = config::Display::default();
    let screens: Vec<Screen> = ids
        .iter()
        .map(|id| {
            let display = state.settings.displays.get(id).unwrap_or(&none);
            screens::screen(id, &state.outputs[id], display)
        })
        .collect();
    if state.screens.as_ref() != Some(&screens) {
        let rows = screens.iter().map(|s| ui::Screen {
            id: s.id.as_str().into(),
            name: s.name.as_str().into(),
            resolutions: choices(&s.resolution_labels),
            resolution: index(s.resolution),
            rates: choices(&s.rate_labels),
            rate: index(s.rate),
            sizes: list(s.scale_labels().iter().map(SharedString::from)),
            size: index(s.scale),
        });
        update(&state.screen_rows, rows.collect());
        state.screens = Some(screens);
    }

    let pinned = &state.settings.dock.pinned;
    let dock: Vec<(usize, String)> = pinned
        .iter()
        .enumerate()
        .filter(|(_, id)| state.apps.contains_key(*id))
        .map(|(i, id)| (i, id.clone()))
        .collect();
    let mut more: Vec<&App> = state
        .apps
        .values()
        .filter(|app| !pinned.contains(&app.id))
        .collect();
    more.sort_by_key(|app| (app.name.to_lowercase(), app.id.clone()));
    let more: Vec<String> = more.into_iter().map(|app| app.id.clone()).collect();
    if state.dock.as_ref() != Some(&dock) || state.more != more {
        let name = |id: &String| SharedString::from(&state.apps[id].name);
        let rows = dock.iter().map(|(_, id)| ui::App {
            id: id.into(),
            name: name(id),
        });
        update(&state.dock_rows, rows.collect());
        page.set_more_apps(list(more.iter().map(|id| ui::Choice {
            text: name(id),
            app: id.into(),
        })));
        state.dock = Some(dock);
        state.more = more;
    }
}

fn show_about(window: &ui::SettingsWindow, state: &Shared) {
    let about = crate::about::read();
    let page = window.global::<ui::Settings>();
    page.set_version(about.version.into());
    page.set_facts(list(about.facts.into_iter().map(|(name, value)| {
        ui::Fact {
            name: name.into(),
            value: value.into(),
        }
    })));
    let pictures = state.borrow().pictures.clone();
    page.on_logo(move |size, scale| pictures.logo(size.into(), scale.into()));
}

/// Follows the settings file. The thread sleeps on inotify; nothing polls.
fn watch(window: &ui::SettingsWindow, state: &Shared) -> anyhow::Result<()> {
    let watcher = config::Watcher::new().context("can't watch the settings folder")?;
    let (weak, shared) = (window.as_weak(), state.clone());
    window.on_file_changed(move || {
        let Some(window) = weak.upgrade() else { return };
        // A broken file is probably halfway through an edit; the next save brings a new try.
        if let Ok(settings) = config::load() {
            shared.borrow_mut().settings = settings;
            show(&window, &shared);
        }
    });
    let weak = window.as_weak();
    thread::Builder::new()
        .name("settings-file".into())
        .spawn(move || {
            loop {
                match poll(&mut [PollFd::new(&watcher, PollFlags::IN)], None) {
                    Ok(_) => {}
                    Err(rustix::io::Errno::INTR) => continue,
                    Err(err) => return log::warn!("can't wait for the settings file: {err}"),
                }
                watcher.drain();
                if in_window(&weak, |window| window.invoke_file_changed()).is_err() {
                    return;
                }
            }
        })?;
    Ok(())
}

/// The pictures of light and dark mode show the wallpapers, once they're read: the window
/// doesn't wait for them.
fn load_wallpapers(window: &ui::SettingsWindow) {
    let weak = window.as_weak();
    // Sharp up to 200%.
    let width = 2. * (token::WIDTH - token::SIDEBAR_WIDTH) / 2.;
    let spawned = thread::Builder::new()
        .name("wallpapers".into())
        .spawn(move || {
            for (path, dark) in [
                (config::LIGHT_WALLPAPER, false),
                (config::DARK_WALLPAPER, true),
            ] {
                let pixels = match pictures::wallpaper(path, width) {
                    Ok(pixels) => pixels,
                    Err(err) => {
                        log::warn!("can't show {path}: {err:#}");
                        continue;
                    }
                };
                let _ = in_window(&weak, move |window| {
                    let image = slint::Image::from_rgba8_premultiplied(pixels);
                    let page = window.global::<ui::Settings>();
                    if dark {
                        page.set_dark_wallpaper(image);
                    } else {
                        page.set_light_wallpaper(image);
                    }
                });
            }
            // The wallpapers are big before they're scaled down; without this the allocator
            // keeps that memory for as long as the window is open.
            // SAFETY: it only returns free memory to the system, and may run at any time.
            #[cfg(target_env = "gnu")]
            unsafe {
                libc::malloc_trim(0);
            }
        });
    if let Err(err) = spawned {
        log::warn!("can't read the wallpapers: {err}");
    }
}

fn in_window(
    window: &Weak<ui::SettingsWindow>,
    f: impl FnOnce(ui::SettingsWindow) + Send + 'static,
) -> Result<(), slint::EventLoopError> {
    window.upgrade_in_event_loop(f)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(ids: &[(usize, &str)]) -> Vec<(usize, String)> {
        ids.iter().map(|&(i, id)| (i, id.to_owned())).collect()
    }

    #[test]
    fn moving_an_app_leaves_missing_ones_in_place() {
        let mut pinned = ["foot", "gone", "settings", "editor"].map(str::to_owned);
        let page = shown(&[(0, "foot"), (2, "settings"), (3, "editor")]);
        move_app(&mut pinned, &page, 2, 0);
        assert_eq!(pinned, ["editor", "gone", "foot", "settings"]);
    }

    #[test]
    fn moving_an_app_that_isnt_there_changes_nothing() {
        let mut pinned = ["foot", "settings"].map(str::to_owned);
        let page = shown(&[(0, "foot"), (1, "settings")]);
        move_app(&mut pinned, &page, 0, 5);
        assert_eq!(pinned, ["foot", "settings"]);
        // The file was changed while the page still showed the old list.
        let mut changed = ["settings", "foot"].map(str::to_owned);
        move_app(&mut changed, &page, 0, 1);
        assert_eq!(changed, ["settings", "foot"]);
    }
}
