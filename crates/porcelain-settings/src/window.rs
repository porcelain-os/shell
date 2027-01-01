//! The Settings window. It shows the settings file and writes every change to it at once; the
//! settings daemon, the bar and the dock follow the file. A change made elsewhere (the control
//! center, Text Editor) shows up here the same way.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use anyhow::Context as _;
use porcelain_files_helper::{self as helper, Refusal, State as Sudo, Trouble};
use porcelain_kit::porcelain_theme::Accent;
use porcelain_settings::displays::{self, Output};
use porcelain_settings::layouts::{self, Choice};
use porcelain_settings::status::{self, Status};
use porcelain_ui::apps::{self, App, Picture};
use porcelain_ui::config::{self, Control, Layout, Settings, SwitchShortcut, TimeOfDay};
use porcelain_ui::theme::token::settings as token;
use porcelain_ui::{about, niri, update as updates};
use rustix::event::{PollFd, PollFlags, poll};
use slint::{ComponentHandle, Model as _, ModelRc, SharedString, Timer, TimerMode, VecModel, Weak};

use crate::controls::{Controls, Mix, Pointer, swatches};
use crate::credits;
use crate::hints;
use crate::pages::{self, Page, Times};
use crate::pictures::{self, Pictures};
use crate::screens::{self, Screen};
use crate::storage::{self, Folder};
use crate::wallpaper;

/// What Slint makes of ui/settings.slint.
#[allow(clippy::all, clippy::pedantic)]
mod ui {
    slint::include_modules!();
}

/// The app id, which the dock and niri's rules know the window by.
const APP_ID: &str = "porcelain-settings";

/// While a slider moves, the file is written this often: soon enough to feel what it does.
const MOVING: Duration = Duration::from_millis(80); // not a design value
/// A time is typed digit by digit; it's written after the last one.
const TYPING: Duration = Duration::from_millis(600); // not a design value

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
    /// What the computer can do; `None` without the daemon.
    status: Option<Status>,
    pages: Vec<Page>,
    /// What the control center has.
    controls_shown: Option<Vec<Control>>,
    /// The folders of the Storage page.
    folders: Vec<Folder>,
    /// Held while the Storage page counts. The thread that does it stops once this is gone.
    counting: Option<Arc<()>>,
    /// Whether the person may allow the sudo mode of Files, and whether it is allowed.
    may_sudo: bool,
    sudo: bool,
    /// What the sliders, switches and times were set to.
    controls: Option<Controls>,
    /// The display that has a new resolution or refresh rate that nobody kept yet, and what it was
    /// like before.
    screen_before: Option<(String, config::Display)>,
    /// They were changed in the window, and the file doesn't say so yet.
    unsaved: Timer,
    /// Rewrites the line that says when night light changes next.
    night: Timer,
    /// Every language there is, once the Keyboard page needs them.
    all_languages: Vec<Choice>,
    keyboard: Option<Keyboard>,
    /// Whether this window explains the Engine key, once the Keyboard page showed it.
    explains: Option<bool>,
    /// The languages that the search found.
    found: Vec<Layout>,
    /// Each with its times for the screen and for sleep: on battery, plugged in.
    power: Option<[[Times; 2]; 2]>,
    /// The own wallpaper that the pictures of light and dark mode show, once they do.
    wallpaper: Option<Option<PathBuf>>,
    pictures: Rc<Pictures>,
    page_rows: Rc<VecModel<ui::Choice>>,
    language_rows: Rc<VecModel<ui::SortItem>>,
    screen_rows: Rc<VecModel<ui::Screen>>,
    dock_rows: Rc<VecModel<ui::SortItem>>,
    control_rows: Rc<VecModel<ui::SortItem>>,
}

type Shared = Rc<RefCell<State>>;

/// What the Keyboard page shows.
#[derive(Debug, Clone, Default, PartialEq)]
struct Keyboard {
    languages: Vec<Layout>,
    /// `None` for one that was chosen in the installer and that we don't offer.
    shortcut: Option<SwitchShortcut>,
}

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
    connect_kit(&window);

    let state = Rc::new(RefCell::new(State {
        settings,
        outputs,
        apps: apps::load_all(),
        screens: None,
        dock: None,
        more: Vec::new(),
        status: status::load(),
        pages: Vec::new(),
        controls_shown: None,
        folders: Vec::new(),
        counting: None,
        may_sudo: helper::may_offer(),
        sudo: false,
        controls: None,
        screen_before: None,
        unsaved: Timer::default(),
        night: Timer::default(),
        all_languages: Vec::new(),
        keyboard: None,
        explains: None,
        found: Vec::new(),
        power: None,
        wallpaper: None,
        pictures: Rc::default(),
        page_rows: Rc::default(),
        language_rows: Rc::default(),
        screen_rows: Rc::default(),
        dock_rows: Rc::default(),
        control_rows: Rc::default(),
    }));
    let page = window.global::<ui::Settings>();
    page.set_screens(state.borrow().screen_rows.clone().into());
    page.set_dock(state.borrow().dock_rows.clone().into());
    page.set_controls(state.borrow().control_rows.clone().into());
    let colors = swatches().map(|(name, color)| ui::Swatch {
        name: name.into(),
        value: porcelain_kit::color(color.color()),
    });
    page.set_swatches(list(colors));
    page.set_languages(state.borrow().language_rows.clone().into());
    page.set_most_languages(config::MAX_LAYOUTS as i32);
    window.set_pages(state.borrow().page_rows.clone().into());
    connect_pictures(&window, &state);
    connect_changes(&window, &state);
    connect_controls(&window, &state);
    connect_languages(&window, &state);
    connect_sudo(&window, &state);
    connect_wallpaper(&window, &state);
    connect_system(&window, &state);
    show(&window, &state);

    // Keeps the file's list of displays complete, for whoever edits it by hand.
    change(&window, &state, |_| {});

    watch(&window, &state)?;
    window.run().context("the window stopped")?;
    // Closed without an answer.
    undo_mode(&window, &state);
    // Closed right after a change.
    if state.borrow().unsaved.running() {
        save_controls(&window, &state);
    }
    Ok(())
}

/// What the design kit draws by itself: icons, glows, edges, menus' glass.
fn connect_kit(window: &ui::SettingsWindow) {
    use ui::{Art, Theme};
    porcelain_kit::connect!(window);
}

/// Porcelain's logo, and the pictures of other apps.
fn connect_pictures(window: &ui::SettingsWindow, state: &Shared) {
    let art = window.global::<ui::Art>();
    let pictures = state.borrow().pictures.clone();
    let logo = pictures.clone();
    window
        .global::<ui::Settings>()
        .on_logo(move |size, scale| logo.logo(size.into(), scale.into()));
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
}

fn connect_changes(window: &ui::SettingsWindow, state: &Shared) {
    /// Wraps what a callback does to the settings: write it, then show it.
    macro_rules! on {
        ($callback:ident, |$settings:ident, $state:ident $(, $arg:ident)*| $body:expr) => {{
            let (weak, shared) = (window.as_weak(), state.clone());
            window.global::<ui::Settings>().$callback(move |$($arg),*| {
                let Some(window) = weak.upgrade() else { return };
                let snapshot = shared.borrow().shown();
                change(&window, &shared, |$settings| {
                    let $state = &snapshot;
                    $body
                });
            });
        }};
    }
    on!(on_set_dark, |settings, _state, on| {
        settings.appearance.dark_mode = on
    });
    on!(on_set_solid, |settings, _state, on| {
        settings.appearance.reduce_transparency = on
    });
    on!(on_set_reduce_motion, |settings, _state, on| {
        settings.appearance.reduce_motion = on
    });
    on!(on_set_text_tabs, |settings, _state, on| {
        settings.text_editor.tabs = on
    });
    on!(on_set_save_time, |settings, _state, index| {
        let times = Times::save(settings.text_editor.save_after).times;
        if let Some(time) = times.get(index as usize) {
            settings.text_editor.save_after = *time;
        }
    });
    let page = window.global::<ui::Settings>();
    let (weak, shared) = (window.as_weak(), state.clone());
    page.on_set_resolution(move |id, index| {
        if let Some(window) = weak.upgrade() {
            change_mode(&window, &shared, &id, |screen, display| {
                screen.pick_resolution(index as usize, display);
            });
        }
    });
    let (weak, shared) = (window.as_weak(), state.clone());
    page.on_set_rate(move |id, index| {
        if let Some(window) = weak.upgrade() {
            change_mode(&window, &shared, &id, |screen, display| {
                screen.pick_rate(index as usize, display);
            });
        }
    });
    let shared = state.clone();
    page.on_screen_kept(move || shared.borrow_mut().screen_before = None);
    let (weak, shared) = (window.as_weak(), state.clone());
    page.on_screen_undone(move || {
        if let Some(window) = weak.upgrade() {
            undo_mode(&window, &shared);
        }
    });
    on!(on_set_size, |settings, state, id, index| {
        state.pick(settings, &id, |screen, display| {
            screen.pick_scale(index as usize, display);
        })
    });
    on!(on_move_app, |settings, state, from, to| {
        move_app(
            &mut settings.dock.pinned,
            &state.dock,
            from as usize,
            to as usize,
        )
    });
    on!(on_remove_app, |settings, state, index| {
        if let Some((_, id)) = state.dock.get(index as usize) {
            settings.dock.pinned.retain(|p| p != id);
        }
    });
    on!(on_add_app, |settings, state, index| {
        if let Some(id) = state.more.get(index as usize) {
            settings.dock.pinned.push(id.clone());
        }
    });
    on!(on_move_control, |settings, state, from, to| {
        let mut controls = state.controls.clone();
        let (from, to) = (from as usize, to as usize);
        if from < controls.len() && to < controls.len() {
            let control = controls.remove(from);
            controls.insert(to, control);
            settings.control_center.items = keys(&controls);
        }
    });
    on!(on_remove_control, |settings, state, index| {
        let mut controls = state.controls.clone();
        if (index as usize) < controls.len() {
            controls.remove(index as usize);
            settings.control_center.items = keys(&controls);
        }
    });
    on!(on_add_control, |settings, state, index| {
        if let Some(control) = without(&state.controls).get(index as usize) {
            let controls = state.controls.iter().chain([control]);
            settings.control_center.items = controls.map(|c| c.key().to_owned()).collect();
        }
    });

    on!(on_set_screen_off, |settings, state, battery, index| {
        let [screen, _] = &state.power[usize::from(!battery)];
        if let Some(time) = screen.times.get(index as usize) {
            pages::screen_off(idle(settings, battery), *time);
        }
    });
    on!(on_set_sleep, |settings, state, battery, index| {
        let [_, sleep] = &state.power[usize::from(!battery)];
        if let Some(time) = sleep.times.get(index as usize) {
            idle(settings, battery).sleep = *time;
        }
    });
    on!(on_add_language, |settings, state, index| {
        if let Some(layout) = state.found.get(index as usize)
            && state.languages.len() < config::MAX_LAYOUTS
        {
            let languages = state.languages.iter().chain([layout]);
            settings.input.keyboard.layouts = languages.cloned().collect();
        }
    });
    on!(on_move_language, |settings, state, from, to| {
        if let Some(moved) = pages::moved(&state.languages, from as usize, to as usize) {
            settings.input.keyboard.layouts = moved;
        }
    });
    on!(on_remove_language, |settings, state, index| {
        if let Some(rest) = pages::without(&state.languages, index as usize) {
            settings.input.keyboard.layouts = rest;
        }
    });
    on!(on_set_shortcut, |settings, _state, index| {
        if let Some((shortcut, _)) = pages::SHORTCUTS.get(index as usize) {
            settings.input.keyboard.switch_shortcut = Some(*shortcut);
        }
    });

    // A display may have been plugged in, or an app installed, since the window opened.
    let (weak, shared) = (window.as_weak(), state.clone());
    window.on_page_opened(move || {
        let Some(window) = weak.upgrade() else { return };
        if let Ok(outputs) = displays::outputs() {
            shared.borrow_mut().outputs = outputs;
        }
        shared.borrow_mut().apps = apps::load_all();
        shared.borrow_mut().counting = None;
        show(&window, &shared);
        if window.get_open() == "About" {
            read_about(&window);
        }
        if window.get_open() == "Storage" {
            read_storage(&window, &shared);
        }
        if window.get_open() == "Update" {
            show_update(&window);
        }
        if window.get_open() == "Files" {
            ask_helper(&window, &shared, false, helper::state);
        }
    });
}

fn keys(controls: &[Control]) -> Vec<String> {
    controls.iter().map(|c| c.key().to_owned()).collect()
}

/// The controls that aren't among these.
fn without(controls: &[Control]) -> Vec<Control> {
    let all = Control::ALL.into_iter().map(|(control, _)| control);
    all.filter(|control| !controls.contains(control)).collect()
}

/// What people see of a control: its icon and name.
fn control(control: Control) -> (&'static str, &'static str) {
    match control {
        Control::Network => ("wifi", "Wi-Fi"),
        Control::DarkMode => ("moon", "Dark mode"),
        Control::NightLight => ("sunset", "Night light"),
        Control::Brightness => ("sun", "Brightness"),
        Control::Volume => ("volume-2", "Volume"),
        Control::Battery => ("battery", "Battery"),
    }
}

/// The times of a computer on battery, or on the charger.
fn idle(settings: &mut Settings, battery: bool) -> &mut config::Idle {
    if battery {
        &mut settings.power.battery
    } else {
        &mut settings.power.charger
    }
}

/// Sliders, switches and times change what they show by themselves, many times a second while
/// they move. The file follows a moment later, with all of it at once.
fn connect_controls(window: &ui::SettingsWindow, state: &Shared) {
    let page = window.global::<ui::Settings>();
    let save_in = |wait: Duration, again: bool| {
        let (weak, shared) = (window.as_weak(), state.clone());
        move || {
            let state = shared.borrow();
            if state.unsaved.running() && !again {
                return;
            }
            let (weak, shared) = (weak.clone(), shared.clone());
            state.unsaved.start(TimerMode::SingleShot, wait, move || {
                if let Some(window) = weak.upgrade() {
                    save_controls(&window, &shared);
                }
            });
        }
    };
    page.on_changed(save_in(MOVING, false));
    page.on_typed(save_in(TYPING, true));
    let weak = window.as_weak();
    page.on_set_tint_code(move |code| {
        let code = code.trim().trim_start_matches('#');
        let color = Accent::parse(&format!("#{code}"));
        if let (Some(color), Some(window)) = (color, weak.upgrade()) {
            let page = window.global::<ui::Settings>();
            page.set_tint(tint(page.get_tint(), color, true));
            page.invoke_typed();
        }
        color.is_some()
    });
}

/// The accent as the page shows it. An own color stays an own one, also where it looks like one of
/// the others, and a grey keeps the hue it was mixed from.
fn tint(before: ui::Tint, color: Accent, own: bool) -> ui::Tint {
    let swatches = swatches();
    let same = swatches.iter().position(|(_, swatch)| *swatch == color);
    let swatch = same.filter(|_| !own).unwrap_or(swatches.len()) as i32;
    if mix(&before).color() == color {
        return ui::Tint { swatch, ..before };
    }
    let mix = Mix::of(color);
    let grey = mix.saturation == 0.;
    ui::Tint {
        swatch,
        hue: if grey { before.hue } else { mix.hue },
        saturation: mix.saturation,
        brightness: mix.brightness,
    }
}

fn mix(tint: &ui::Tint) -> Mix {
    Mix {
        hue: tint.hue,
        saturation: tint.saturation,
        brightness: tint.brightness,
    }
}

/// Writes what was changed in the window since it last showed the file.
fn save_controls(window: &ui::SettingsWindow, state: &Shared) {
    state.borrow().unsaved.stop();
    let before = state.borrow().controls.clone().unwrap_or_default();
    let now = read_controls(window);
    change(window, state, |settings| now.apply(&before, settings));
}

fn read_controls(window: &ui::SettingsWindow) -> Controls {
    let page = window.global::<ui::Settings>();
    let pointer = |p: ui::Pointer| Pointer {
        speed: p.speed,
        scroll_speed: p.scroll_speed,
        reversed: p.direction == 1,
        left_handed: p.left_handed,
        tap: p.tap,
        two_fingers: p.right_click == 1,
        ignore_while_typing: p.ignore_while_typing,
    };
    let time = |hours: i32, minutes: i32| TimeOfDay::new(hours as u16, minutes as u16);
    let night = page.get_night();
    let repeat = page.get_repeat();
    let tint = page.get_tint();
    let accent = match swatches().get(tint.swatch as usize) {
        Some((_, color)) => *color,
        None => mix(&tint).color(),
    };
    Controls {
        accent: (tint.swatch != 0).then_some(accent),
        mouse: pointer(page.get_mouse()),
        touchpad: pointer(page.get_touchpad()),
        repeat_wait: repeat.wait,
        repeat_speed: repeat.speed,
        night: night.on,
        night_start: time(night.from_hours, night.from_minutes),
        night_end: time(night.to_hours, night.to_minutes),
        night_strength: night.strength,
    }
}

fn show_controls(window: &ui::SettingsWindow, controls: &Controls) {
    let page = window.global::<ui::Settings>();
    let pointer = |p: &Pointer| ui::Pointer {
        speed: p.speed,
        scroll_speed: p.scroll_speed,
        direction: p.reversed.into(),
        left_handed: p.left_handed,
        tap: p.tap,
        right_click: p.two_fingers.into(),
        ignore_while_typing: p.ignore_while_typing,
    };
    let (before, porcelain) = (page.get_tint(), swatches()[0].1);
    let own = before.swatch as usize == swatches().len()
        && controls
            .accent
            .is_some_and(|accent| accent == mix(&before).color());
    let accent = controls.accent.unwrap_or(porcelain);
    page.set_tint(tint(before, accent, own));
    page.set_tint_code(accent.to_string().into());
    page.set_mouse(pointer(&controls.mouse));
    page.set_touchpad(pointer(&controls.touchpad));
    page.set_repeat(ui::Repeat {
        wait: controls.repeat_wait,
        speed: controls.repeat_speed,
    });
    page.set_night(ui::Night {
        on: controls.night,
        from_hours: controls.night_start.hour().into(),
        from_minutes: controls.night_start.minute().into(),
        to_hours: controls.night_end.hour().into(),
        to_minutes: controls.night_end.minute().into(),
        strength: controls.night_strength,
    });
}

fn connect_languages(window: &ui::SettingsWindow, state: &Shared) {
    let (weak, shared) = (window.as_weak(), state.clone());
    window
        .global::<ui::Settings>()
        .on_find_language(move |search| {
            let Some(window) = weak.upgrade() else { return };
            let mut state = shared.borrow_mut();
            let in_use = state.keyboard.as_ref().map_or(&[][..], |k| &k.languages);
            let found = pages::find(&state.all_languages, in_use, &search);
            let names = found.iter().map(|choice| &choice.name);
            window
                .global::<ui::Settings>()
                .set_found_languages(words(names));
            state.found = found.into_iter().map(|c| c.layout.clone()).collect();
        });
}

/// What the pages showed when something was clicked, so an index means what was seen.
struct Shown {
    controls: Vec<Control>,
    screens: Vec<Screen>,
    dock: Vec<(usize, String)>,
    more: Vec<String>,
    languages: Vec<Layout>,
    found: Vec<Layout>,
    power: [[Times; 2]; 2],
}

impl State {
    fn shown(&self) -> Shown {
        Shown {
            controls: self.controls_shown.clone().unwrap_or_default(),
            screens: self.screens.clone().unwrap_or_default(),
            dock: self.dock.clone().unwrap_or_default(),
            more: self.more.clone(),
            languages: self
                .keyboard
                .as_ref()
                .map_or_else(Vec::new, |k| k.languages.clone()),
            found: self.found.clone(),
            power: self.power.clone().unwrap_or_default(),
        }
    }

    /// The languages in use. Until some are chosen here, those are the installer's, and niri
    /// says which.
    fn keyboard(&mut self) -> Keyboard {
        if self.all_languages.is_empty() {
            self.all_languages = layouts::all().unwrap_or_else(|err| {
                log::warn!("can't list the languages: {err:#}");
                Vec::new()
            });
            // An empty place for a layout of one's own: chosen, it would do nothing.
            self.all_languages.retain(|c| c.layout.layout != "custom");
        }
        let chosen = &self.settings.input.keyboard;
        if !chosen.layouts.is_empty() {
            return Keyboard {
                languages: chosen.layouts.clone(),
                shortcut: Some(chosen.switch_shortcut.unwrap_or_default()),
            };
        }
        let names = match layouts::current() {
            Ok((names, _)) => names,
            Err(err) => {
                log::warn!("can't ask for the languages in use: {err:#}");
                Vec::new()
            }
        };
        let languages: Vec<Layout> = names
            .iter()
            .filter_map(|name| self.all_languages.iter().find(|c| c.name == *name))
            .map(|choice| choice.layout.clone())
            .collect();
        let shortcut = chosen.switch_shortcut.or_else(|| {
            // With one there is nothing to switch, and nothing to ask.
            if languages.len() > 1 {
                pages::installed_shortcut(&installed_options()?)
            } else {
                None
            }
        });
        Keyboard {
            languages,
            shortcut,
        }
    }
}

impl Shown {
    /// Applies a choice from the Displays page.
    fn pick(
        &self,
        settings: &mut Settings,
        id: &str,
        choose: impl FnOnce(&Screen, &mut config::Display),
    ) {
        if let Some(screen) = self.screens.iter().find(|s| s.id == id) {
            choose(screen, settings.displays.entry(id.to_owned()).or_default());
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
        // The window already shows the choice that didn't work out.
        let mut state = state.borrow_mut();
        state.screens = None;
        state.controls = None;
        state.keyboard = None;
        state.power = None;
    }
    state.borrow_mut().settings = settings;
    show(window, state);
}

/// Changes a display's resolution or refresh rate, and asks whether to keep it: nobody could
/// change it back on a screen that stays black.
fn change_mode(
    window: &ui::SettingsWindow,
    state: &Shared,
    id: &str,
    choose: impl FnOnce(&Screen, &mut config::Display),
) {
    let snapshot = state.borrow().shown();
    let mut before = None;
    change(window, state, |settings| {
        snapshot.pick(settings, id, |screen, display| {
            let now = screen.as_now(display);
            choose(screen, display);
            if now != *display {
                before = Some(now);
            }
        });
    });
    if let Some(before) = before {
        state.borrow_mut().screen_before = Some((id.to_owned(), before));
        window.global::<ui::Settings>().set_asks_to_keep(true);
    }
}

/// Brings back the resolution and refresh rate from before a change that nobody kept.
fn undo_mode(window: &ui::SettingsWindow, state: &Shared) {
    let before = state.borrow_mut().screen_before.take();
    if let Some((id, before)) = before {
        change(window, state, |settings| {
            settings.displays.insert(id, before);
        });
    }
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

fn words<'a>(words: impl IntoIterator<Item = &'a String>) -> ModelRc<SharedString> {
    list(words.into_iter().map(SharedString::from))
}

fn index(index: Option<usize>) -> i32 {
    index.map_or(-1, |i| i as i32)
}

/// Brings the window up to date with the settings, and with what the computer can do.
fn show(window: &ui::SettingsWindow, state: &Shared) {
    show_pages(window, state);
    show_settings(window, &mut state.borrow_mut());
    if window.get_open() == "Night light" {
        show_night(window, state);
    } else {
        state.borrow().night.stop();
    }
}

fn show_settings(window: &ui::SettingsWindow, state: &mut State) {
    let appearance = state.settings.appearance;
    {
        use ui::{Colors, Shades, Theme};
        porcelain_kit::dress!(window, appearance);
    }

    let page = window.global::<ui::Settings>();
    let own = &state.settings.wallpaper;
    if state.wallpaper.as_ref() != Some(own) {
        state.wallpaper = Some(own.clone());
        page.set_own_wallpaper(own.is_some());
        load_wallpapers(window, own.clone());
    }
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
            resolutions: words(&s.resolution_labels),
            resolution: index(s.resolution),
            rates: words(&s.rate_labels),
            rate: index(s.rate),
            sizes: list(s.scale_labels().iter().map(|label| ui::Segment {
                text: label.into(),
                ..Default::default()
            })),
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
        let name = |id: &String| &state.apps[id].name;
        let rows = dock.iter().map(|(_, id)| ui::SortItem {
            app: id.into(),
            text: name(id).into(),
            ..Default::default()
        });
        update(&state.dock_rows, rows.collect());
        page.set_more_names(words(more.iter().map(name)));
        page.set_more_apps(words(&more));
        state.dock = Some(dock);
        state.more = more;
    }

    let controls = state.settings.control_center.controls();
    if state.controls_shown.as_ref() != Some(&controls) {
        let rows = controls.iter().map(|&c| ui::SortItem {
            icon: control(c).0.into(),
            text: control(c).1.into(),
            ..Default::default()
        });
        update(&state.control_rows, rows.collect());
        let more = without(&controls).into_iter().map(|c| control(c).1.into());
        page.set_more_controls(list(more));
        state.controls_shown = Some(controls);
    }

    // What was just changed in the window is newer than the file.
    let controls = Controls::of(&state.settings);
    if !state.unsaved.running() && state.controls.as_ref() != Some(&controls) {
        show_controls(window, &controls);
        state.controls = Some(controls);
    }

    if window.get_open() == "Keyboard" {
        let keyboard = state.keyboard();
        if state.keyboard.as_ref() != Some(&keyboard) {
            let rows = keyboard.languages.iter().map(|layout| ui::SortItem {
                text: pages::layout_name(&state.all_languages, layout).into(),
                ..Default::default()
            });
            update(&state.language_rows, rows.collect());
            let mut shortcuts = pages::SHORTCUTS.map(|(_, name)| name).to_vec();
            let chosen = pages::SHORTCUTS
                .iter()
                .position(|(shortcut, _)| Some(*shortcut) == keyboard.shortcut);
            if chosen.is_none() {
                shortcuts.push("As installed");
            }
            page.set_shortcuts(list(shortcuts.into_iter().map(SharedString::from)));
            page.set_shortcut(chosen.unwrap_or(pages::SHORTCUTS.len()) as i32);
            // It's only there to see with two languages.
            let named = keyboard.shortcut == Some(SwitchShortcut::SuperSpace)
                && keyboard.languages.len() > 1;
            let explains = named && *state.explains.get_or_insert_with(hints::engine_key);
            page.set_engine_key(if explains {
                pages::ENGINE_KEY.into()
            } else {
                SharedString::new()
            });
            state.keyboard = Some(keyboard);
        }
    }

    let can = state.status.clone().unwrap_or_default();
    page.set_text_tabs(state.settings.text_editor.tabs);
    let save = Times::save(state.settings.text_editor.save_after);
    page.set_save_times(words(&save.words()));
    page.set_save_time(save.chosen as i32);
    page.set_sudo_offered(state.may_sudo);
    page.set_sudo_allowed(state.sudo);
    page.set_sudo_always(state.sudo && state.settings.files.always_sudo);
    page.set_has_battery(can.battery);
    page.set_can_sleep(can.sleep);
    page.set_has_right_click(can.right_click);
    page.set_has_touchpad_buttons(can.touchpad_buttons);
    let power = &state.settings.power;
    let power =
        [power.battery, power.charger].map(|idle| [Times::screen(idle), Times::sleep(idle)]);
    if state.power.as_ref() != Some(&power) {
        let rest = |[screen, sleep]: &[Times; 2]| ui::Rest {
            screens: words(&screen.words()),
            screen: screen.chosen as i32,
            sleeps: words(&sleep.words()),
            sleep: sleep.chosen as i32,
        };
        page.set_on_battery(rest(&power[0]));
        page.set_plugged_in(rest(&power[1]));
        state.power = Some(power);
    }
}

/// The keyboard options chosen in the installer, which systemd keeps.
fn installed_options() -> Option<String> {
    use dbus::blocking::{Connection, stdintf::org_freedesktop_dbus::Properties as _};
    let system = Connection::new_system().ok()?;
    let localed = system.with_proxy(
        "org.freedesktop.locale1",
        "/org/freedesktop/locale1",
        Duration::from_secs(1), // not a design value
    );
    localed
        .get("org.freedesktop.locale1", "X11Options")
        .inspect_err(|err| log::warn!("can't ask for the keyboard's options: {err}"))
        .ok()
}

/// The pages that work here. If the open one is gone, like Touchpad when it's unplugged, the
/// one before it opens.
fn show_pages(window: &ui::SettingsWindow, state: &Shared) {
    let (old, new) = {
        let mut state = state.borrow_mut();
        let new = pages::list(state.status.as_ref());
        if state.pages == new {
            return;
        }
        let rows = new.iter().map(|page| ui::Choice {
            icon: page.icon.into(),
            text: page.name.into(),
            heading: page.is_heading(),
            unfinished: page.unfinished,
            ..Default::default()
        });
        update(&state.page_rows, rows.collect());
        (std::mem::replace(&mut state.pages, new.clone()), new)
    };
    let at = window.get_page() as usize;
    let Some(open) = old.get(at) else { return };
    let place = |page: &Page| new.iter().position(|new| new.name == page.name);
    match place(open) {
        Some(at) => window.set_page(at as i32),
        None => {
            let before = old[..at].iter().rev().filter(|page| !page.is_heading());
            let mut left = before.filter_map(place);
            window.invoke_leave(left.next().unwrap_or(1) as i32);
        }
    }
}

/// Night light: the displays that can't do it, and when it changes next.
fn show_night(window: &ui::SettingsWindow, state: &Shared) {
    let borrowed = state.borrow();
    let page = window.global::<ui::Settings>();
    let can = borrowed.status.as_ref().map(|status| &status.night_light);
    let without: Vec<&str> = borrowed
        .screens
        .iter()
        .flatten()
        .filter(|screen| can.is_some_and(|can| can.get(&screen.id) == Some(&false)))
        .map(|screen| screen.name.as_str())
        .collect();
    page.set_night_not_on(if without.is_empty() {
        SharedString::new()
    } else {
        format!("It doesn't work on {}.", without.join(" and ")).into()
    });

    let (words, minutes) = pages::night_next(&borrowed.settings.night_light, local_time());
    page.set_night_next(words.into());
    match minutes {
        Some(minutes) if borrowed.settings.night_light.enabled => {
            let (weak, shared) = (window.as_weak(), state.clone());
            let wait = Duration::from_secs(u64::from(minutes) * 60); // not a design value
            borrowed.night.start(TimerMode::SingleShot, wait, move || {
                if let Some(window) = weak.upgrade() {
                    show_night(&window, &shared);
                }
            });
        }
        _ => borrowed.night.stop(),
    }
}

fn local_time() -> TimeOfDay {
    // SAFETY: `tm` is plain numbers and a pointer that may be null, and both calls only write to
    // what is passed to them.
    let tm = unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut tm);
        tm
    };
    TimeOfDay::new(tm.tm_hour as u16, tm.tm_min as u16)
}

/// Reads about the computer again: the free space changes. The page is there at once, and what
/// it says a moment later.
fn read_about(window: &ui::SettingsWindow) {
    let weak = window.as_weak();
    let spawned = thread::Builder::new().name("about".into()).spawn(move || {
        let (about, credits) = (porcelain_ui::about::read(), credits::read());
        let _ = in_window(&weak, move |window| {
            let page = window.global::<ui::Settings>();
            page.set_version(about.version.into());
            page.set_details(list(about.details.into_iter().map(|(name, values)| {
                ui::Detail {
                    name: name.into(),
                    values: words(&values),
                }
            })));
            page.set_credits(list(credits.into_iter().map(|group| {
                let rows = group.rows.into_iter().map(|(name, what)| ui::Detail {
                    name: name.into(),
                    values: words(&[what]),
                });
                ui::Credits {
                    name: group.name.into(),
                    rows: list(rows.collect::<Vec<_>>()),
                }
            })));
        });
    });
    if let Err(err) = spawned {
        log::warn!("can't read about the computer: {err}");
    }
}

/// Storage and Update.
fn connect_system(window: &ui::SettingsWindow, state: &Shared) {
    let page = window.global::<ui::Settings>();
    let files = |args: &[&str]| {
        let command = std::iter::once("porcelain-files").chain(args.iter().copied());
        niri::spawn_command(command.map(str::to_owned).collect());
    };
    let shared = state.clone();
    page.on_open_folder(move |index| {
        if let Some(folder) = shared.borrow().folders.get(index as usize) {
            files(&[&folder.path.to_string_lossy()]);
        }
    });
    page.on_open_disks(move || files(&["--disks"]));

    let weak = window.as_weak();
    page.on_update(move || {
        let Some(window) = weak.upgrade() else { return };
        let page = window.global::<ui::Settings>();
        page.set_updating(ui::Updating::Works);
        page.set_update_title("Looking for updates".into());
        page.set_update_under(SharedString::new());
        page.set_update_problem(SharedString::new());
        let weak = weak.clone();
        // Comes back when the service is done; its file says how far it is until then.
        let spawned = thread::Builder::new().name("update".into()).spawn(move || {
            let started = system("start", updates::SERVICE);
            let _ = in_window(&weak, move |window| {
                show_update(&window);
                let page = window.global::<ui::Settings>();
                let failed = matches!(updates::load(), Some(updates::State::Failed { .. }));
                if let Err(err) = started
                    && !failed
                {
                    log::warn!("can't look for updates: {err:#}");
                    page.set_updating(ui::Updating::Rests);
                    page.set_update_problem("The update didn't start".into());
                }
            });
        });
        if let Err(err) = spawned {
            log::warn!("can't look for updates: {err}");
        }
    });
    page.on_restart(|| {
        let restarted = std::process::Command::new("systemctl")
            .arg("reboot")
            .spawn();
        if let Err(err) = restarted {
            log::error!("can't restart: {err}");
        }
    });
}

fn system(verb: &str, unit: &str) -> anyhow::Result<()> {
    let out = std::process::Command::new("systemctl")
        .args(["--no-ask-password", verb, unit])
        .output()
        .context("can't run systemctl")?;
    anyhow::ensure!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr).trim()
    );
    Ok(())
}

/// What the update service wrote down, or that there is nothing going on.
fn show_update(window: &ui::SettingsWindow) {
    use ui::Updating;
    use updates::State;
    let page = window.global::<ui::Settings>();
    page.set_updates_held(Path::new(updates::HELD).exists());
    let (mut problem, mut under, mut share) = (String::new(), String::new(), 0.);
    let (updating, title) = match updates::load() {
        _ if updates::is_ready() => (Updating::Ready, "An update is ready".to_owned()),
        Some(State::Looking) => (Updating::Works, "Looking for updates".to_owned()),
        Some(State::Downloading { bytes, total }) if total > 0 => {
            under = format!("{} of {}", about::size(bytes), about::size(total));
            share = bytes as f32 / total as f32;
            (Updating::Downloads, "Downloading".to_owned())
        }
        Some(State::Downloading { .. }) => (Updating::Works, "Downloading".to_owned()),
        Some(State::Installing) => (Updating::Works, "Installing".to_owned()),
        Some(State::Ready { name }) => {
            under = name;
            (Updating::Ready, "An update is ready".to_owned())
        }
        Some(State::UpToDate { name }) => {
            under = name;
            (Updating::Rests, "Porcelain is up to date".to_owned())
        }
        Some(State::Failed { problem: said }) => {
            problem = said;
            (Updating::Rests, about::now())
        }
        None => (Updating::Rests, about::now()),
    };
    page.set_updating(updating);
    page.set_update_title(title.into());
    page.set_update_under(under.into());
    page.set_update_problem(problem.into());
    page.set_update_share(share);
}

/// Counts what is on the disk. A big folder takes a while, so each number comes when it's there.
fn read_storage(window: &ui::SettingsWindow, state: &Shared) {
    let page = window.global::<ui::Settings>();
    let folders = storage::folders();
    let row = |folder: &Folder| ui::Choice {
        icon: folder.icon.into(),
        text: folder.name.into(),
        waits: true,
        ..Default::default()
    };
    page.set_folders(list(folders.iter().map(row)));
    state.borrow_mut().folders.clone_from(&folders);
    let disk = storage::disk();
    page.set_disk_name(format!("Porcelain, {}", about::size(disk.total)).into());
    page.set_disk_free(disk.free as f32 / disk.total.max(1) as f32);
    page.set_disk_free_text(about::size(disk.free).into());

    let weak = window.as_weak();
    let counting = Arc::new(());
    let still = Arc::downgrade(&counting);
    state.borrow_mut().counting = Some(counting);
    let spawned = thread::Builder::new()
        .name("storage".into())
        .spawn(move || {
            let taken = |of: &[PathBuf]| storage::taken(of, || still.strong_count() > 0);
            let used = disk.total.saturating_sub(disk.free);
            let show = move |files: u64, trash: u64, apps: Option<u64>| {
                let rest = used.saturating_sub(files + trash + apps.unwrap_or(0));
                let mut parts = vec![("Files", files), ("Trash", trash)];
                // What isn't counted yet would look like a part of the system.
                if let Some(apps) = apps {
                    parts.insert(0, ("Apps", apps));
                    parts.push(("System", rest));
                }
                parts.retain(|(_, size)| *size > 0);
                move |window: ui::SettingsWindow| {
                    let bars = parts.into_iter().map(|(name, size)| ui::Bar {
                        name: name.into(),
                        value: size as f32 / disk.total.max(1) as f32,
                        text: about::size(size).into(),
                    });
                    let page = window.global::<ui::Settings>();
                    page.set_disk_parts(list(bars));
                }
            };
            let (mut files, mut trash) = (0, 0);
            for (i, folder) in folders.iter().enumerate() {
                let Some(size) = taken(std::slice::from_ref(&folder.path)) else {
                    return;
                };
                match folder.name {
                    "Trash" => trash = size,
                    _ => files += size,
                }
                let row = ui::Choice {
                    icon: folder.icon.into(),
                    text: folder.name.into(),
                    note: about::size(size).into(),
                    ..Default::default()
                };
                let show = show(files, trash, None);
                let told = in_window(&weak, move |window| {
                    let rows = window.global::<ui::Settings>().get_folders();
                    // Another reading may have begun since.
                    if rows.row_data(i).is_some_and(|old| old.text == row.text) {
                        rows.set_row_data(i, row);
                    }
                    show(window);
                });
                if told.is_err() {
                    return;
                }
            }
            if let Some(apps) = taken(&storage::apps()) {
                let _ = in_window(&weak, show(files, trash, Some(apps)));
            }
        });
    if let Err(err) = spawned {
        log::warn!("can't count what is on the disk: {err}");
    }
}

/// The sudo mode of Files. Whether it's allowed isn't in the settings: only the helper changes that,
/// after the password.
fn connect_sudo(window: &ui::SettingsWindow, state: &Shared) {
    let page = window.global::<ui::Settings>();
    let (weak, shared) = (window.as_weak(), state.clone());
    page.on_allow_sudo(move |on| {
        let Some(window) = weak.upgrade() else { return };
        // It shows what is, not what was asked for.
        show(&window, &shared);
        ask_helper(&window, &shared, true, move || match on {
            // Closing this window takes the question back.
            true => helper::allow(&helper::Control::new()),
            false => helper::take_back(),
        });
    });
    let (weak, shared) = (window.as_weak(), state.clone());
    page.on_always_sudo(move |on| {
        let Some(window) = weak.upgrade() else { return };
        change(&window, &shared, |settings| settings.files.always_sudo = on);
    });
    let (weak, shared) = (window.as_weak(), state.clone());
    page.on_sudo_is(move |allowed, failed, waited| {
        let Some(window) = weak.upgrade() else { return };
        let page = window.global::<ui::Settings>();
        if waited {
            page.set_sudo_asks(false);
            page.set_sudo_failed(failed);
        } else if page.get_sudo_asks() {
            // A newer answer is on its way.
            return;
        }
        if !failed {
            shared.borrow_mut().sudo = allowed;
        }
        show(&window, &shared);
    });
}

/// The helper answers when the person did, so this never waits for it. `waited`: they switched
/// something, and can't switch more until the answer is here.
fn ask_helper(
    window: &ui::SettingsWindow,
    state: &Shared,
    waited: bool,
    ask: impl FnOnce() -> Result<Sudo, Trouble> + Send + 'static,
) {
    let page = window.global::<ui::Settings>();
    if page.get_sudo_asks() {
        return;
    }
    page.set_sudo_asks(waited);
    page.set_sudo_failed(false);
    let (weak, before) = (window.as_weak(), state.borrow().sudo);
    let spawned = thread::Builder::new().name("sudo".into()).spawn(move || {
        let (allowed, failed) = match ask() {
            Ok(state) => (state.allowed, false),
            // They said no, which is fine.
            Err(Trouble::Refused(Refusal::Dismissed)) => (before, false),
            Err(trouble) => {
                log::warn!("no answer about sudo mode: {trouble:?}");
                (before, true)
            }
        };
        let _ = in_window(&weak, move |window| {
            window
                .global::<ui::Settings>()
                .invoke_sudo_is(allowed, failed, waited);
        });
    });
    if let Err(err) = spawned {
        log::warn!("can't ask about sudo mode: {err}");
        page.set_sudo_asks(false);
        page.set_sudo_failed(waited);
    }
}

fn connect_wallpaper(window: &ui::SettingsWindow, state: &Shared) {
    let page = window.global::<ui::Settings>();
    let weak = window.as_weak();
    page.on_choose_wallpaper(move || {
        let Some(window) = weak.upgrade() else { return };
        let page = window.global::<ui::Settings>();
        page.set_wallpaper_asks(true);
        page.set_wallpaper_failed(false);
        let weak = weak.clone();
        // It takes as long as the person needs to find one.
        let spawned = thread::Builder::new()
            .name("wallpaper".into())
            .spawn(move || {
                let chosen = porcelain_portal::picture(&wallpaper::TYPES)
                    .and_then(|picture| picture.map(|p| wallpaper::copy(&p)).transpose());
                let failed = chosen
                    .as_ref()
                    .inspect_err(|err| log::warn!("can't use this wallpaper: {err:#}"))
                    .is_err();
                let copy = chosen.ok().flatten().unwrap_or_default();
                let copy = SharedString::from(copy.to_string_lossy().as_ref());
                let _ = in_window(&weak, move |window| {
                    window
                        .global::<ui::Settings>()
                        .invoke_wallpaper_is(copy, failed);
                });
            });
        if let Err(err) = spawned {
            log::warn!("can't ask for a wallpaper: {err}");
            page.set_wallpaper_asks(false);
        }
    });
    let (weak, shared) = (window.as_weak(), state.clone());
    page.on_wallpaper_is(move |copy, failed| {
        let Some(window) = weak.upgrade() else { return };
        let page = window.global::<ui::Settings>();
        page.set_wallpaper_asks(false);
        page.set_wallpaper_failed(failed);
        if !copy.is_empty() {
            set_wallpaper(&window, &shared, Some(PathBuf::from(copy.as_str())));
        }
    });
    let (weak, shared) = (window.as_weak(), state.clone());
    page.on_reset_wallpaper(move || {
        let Some(window) = weak.upgrade() else { return };
        window.global::<ui::Settings>().set_wallpaper_failed(false);
        set_wallpaper(&window, &shared, None);
    });
}

fn set_wallpaper(window: &ui::SettingsWindow, state: &Shared, to: Option<PathBuf>) {
    let before = state.borrow().settings.wallpaper.clone();
    change(window, state, |settings| settings.wallpaper.clone_from(&to));
    let now = state.borrow().settings.wallpaper.clone();
    // The one that isn't used: the old one, or the new one if the settings couldn't be saved.
    for copy in [before, to].into_iter().flatten() {
        if Some(&copy) != now.as_ref() {
            wallpaper::forget(&copy);
        }
    }
}

/// Follows the settings file, and what the computer can do. The thread sleeps on inotify;
/// nothing polls.
fn watch(window: &ui::SettingsWindow, state: &Shared) -> anyhow::Result<()> {
    let mut files = vec![
        config::Watcher::new().context("can't watch the settings folder")?,
        status::watcher().context("can't watch the daemon's status")?,
    ];
    // Where the update service writes. Only an installed system has that.
    let updates = Path::new(updates::STATE).parent().context("a folder")?;
    files.extend(config::Watcher::of(updates).ok());
    let (weak, shared) = (window.as_weak(), state.clone());
    window.on_file_changed(move || {
        let Some(window) = weak.upgrade() else { return };
        // A broken file is probably halfway through an edit; the next save brings a new try.
        if let Ok(settings) = config::load() {
            shared.borrow_mut().settings = settings;
        }
        if let Some(status) = status::load() {
            shared.borrow_mut().status = Some(status);
        }
        show(&window, &shared);
        if window.get_open() == "Update" {
            show_update(&window);
        }
    });
    let weak = window.as_weak();
    thread::Builder::new()
        .name("settings-file".into())
        .spawn(move || {
            loop {
                let polled = files.iter().map(|file| PollFd::new(file, PollFlags::IN));
                let mut changed: Vec<_> = polled.collect();
                match poll(&mut changed, None) {
                    Ok(_) => {}
                    Err(rustix::io::Errno::INTR) => continue,
                    Err(err) => return log::warn!("can't wait for the settings file: {err}"),
                }
                for file in &files {
                    file.drain();
                }
                if in_window(&weak, |window| window.invoke_file_changed()).is_err() {
                    return;
                }
            }
        })?;
    Ok(())
}

/// The pictures of light and dark mode show the wallpapers, once they're read: the window
/// doesn't wait for them.
fn load_wallpapers(window: &ui::SettingsWindow, own: Option<PathBuf>) {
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
                let own = own.as_deref().map(|own| pictures::wallpaper(own, width));
                let own = own.and_then(Result::ok);
                let read = own.map_or_else(|| pictures::wallpaper(Path::new(path), width), Ok);
                let pixels = match read {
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
