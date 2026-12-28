//! The window: what it shows, and what its buttons do.

use std::cell::{Cell, RefCell};
use std::fs;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::Duration;

use anyhow::Context as _;
use chrono::{Local, Timelike as _};
use porcelain_kit::glass::{self, Over};
use porcelain_settings::apply;
use porcelain_theme::login as tokens;
use porcelain_ui::config::{DARK_WALLPAPER, LIGHT_WALLPAPER, Settings};
use porcelain_ui::{login, niri};
use serde_json::json;
use slint::{ComponentHandle as _, Image, ModelRc, Rgba8Pixel, SharedPixelBuffer, Timer, VecModel};

use crate::greetd::{self, End};
use crate::people::{self, Person};

mod ui {
    #![allow(clippy::all)]
    slint::include_modules!();
}

use ui::{Art, LoginWindow, Theme};

/// Who logged in last. The login screen's own user may write here.
const LAST: &str = "/var/lib/porcelain-login/last";
/// systemd waits for this file: from here on the start counts as one that worked.
const SHOWN: &str = "/run/porcelain-login/shown";

type Pixels = SharedPixelBuffer<Rgba8Pixel>;

struct State {
    people: Vec<Person>,
    settings: Settings,
    /// The wallpaper, no larger than the glass needs it, and its real size.
    small: Option<(Pixels, (f32, f32))>,
    /// Goes to the conversation with greetd: an answer to what it asked.
    answers: Option<Sender<Option<String>>>,
    done: PathBuf,
}

struct Login {
    window: LoginWindow,
    state: RefCell<State>,
    clock: Timer,
    shown: Cell<bool>,
}

fn capslock() -> bool {
    let lights = fs::read_dir("/sys/class/leds").into_iter().flatten();
    lights.flatten().any(|light| {
        light.file_name().to_string_lossy().ends_with("::capslock")
            && fs::read_to_string(light.path().join("brightness"))
                .is_ok_and(|text| text.trim() != "0")
    })
}

/// "English (US)" is "English", if no other one is.
fn short(names: &[String], current: usize) -> String {
    let short = |name: &str| name.split(" (").next().unwrap_or(name).to_owned();
    let Some(name) = names.get(current) else {
        return String::new();
    };
    let same = names.iter().filter(|other| short(other) == short(name));
    if same.count() > 1 {
        name.clone()
    } else {
        short(name)
    }
}

fn picture(person: Option<&Person>, settings: &Settings) -> anyhow::Result<image::RgbaImage> {
    if let (Some(person), Some(_)) = (person, &settings.wallpaper) {
        let own = login::wallpaper(person.uid).and_then(|png| {
            Ok(image::load_from_memory_with_format(
                &png,
                image::ImageFormat::Png,
            )?)
        });
        match own {
            Ok(own) => return Ok(own.into_rgba8()),
            Err(err) => log::warn!("can't show their wallpaper: {err:#}"),
        }
    }
    let path = match settings.appearance.dark_mode {
        true => DARK_WALLPAPER,
        false => LIGHT_WALLPAPER,
    };
    Ok(image::open(path)
        .with_context(|| format!("can't show {path}"))?
        .into_rgba8())
}

fn pixels(picture: &image::RgbaImage) -> Pixels {
    Pixels::clone_from_slice(picture.as_raw(), picture.width(), picture.height())
}

/// systemd does what the button says, unless it can't.
fn systemctl(what: &'static str) {
    thread::spawn(move || {
        let ended = Command::new("systemctl").arg(what).status();
        if !ended.as_ref().is_ok_and(|ended| ended.success()) {
            log::error!("can't {what}: {ended:?}");
        }
    });
}

/// What PAM says goes to the window, and the answers come back.
struct Asked {
    window: slint::Weak<LoginWindow>,
    answers: Receiver<Option<String>>,
}

impl greetd::Person for Asked {
    fn asks(&mut self, what: &str, secret: bool) -> Option<String> {
        let what = what.trim_end_matches(':').to_owned();
        let shown = self.window.upgrade_in_event_loop(move |window| {
            window.set_checking(false);
            window.set_hint(what.into());
            window.set_secret(secret);
            window.set_typed("".into());
            window.invoke_type();
        });
        shown.ok()?;
        self.answers.recv().ok()?
    }

    fn says(&mut self, what: &str) {
        let what = what.to_owned();
        let _ = self.window.upgrade_in_event_loop(move |window| {
            window.set_say(what.into());
        });
    }
}

impl Login {
    fn person(&self) -> Option<Person> {
        let at = self.window.get_person() as usize;
        self.state.borrow().people.get(at).cloned()
    }

    /// Everything as this person has it: colors, wallpaper, keyboard and display.
    fn dress(&self) {
        let person = self.person();
        let settings = person
            .as_ref()
            .map_or_else(Settings::default, |person| login::look(person.uid));
        let theme = self.window.global::<Theme>();
        let look = settings.appearance;
        theme.set_dark(look.dark_mode);
        theme.set_solid(look.reduce_transparency);
        theme.set_reduce_motion(look.reduce_motion);
        if let Err(err) = apply::input(settings.input.clamped()) {
            log::warn!("can't set the keyboard and the mouse: {err:#}");
        }
        apply::displays(&settings);
        let small = match picture(person.as_ref(), &settings) {
            Ok(picture) => {
                self.window
                    .set_wallpaper(Image::from_rgba8(pixels(&picture)));
                let size = (picture.width() as f32, picture.height() as f32);
                // Enough for any screen: the glass blurs much more than this.
                let by = (picture.width() / 480).max(1); // not a design value
                let small = image::imageops::thumbnail(
                    &picture,
                    (picture.width() / by).max(1),
                    (picture.height() / by).max(1),
                );
                Some((pixels(&small), size))
            }
            Err(err) => {
                log::error!("{err:#}");
                None
            }
        };
        let mut state = self.state.borrow_mut();
        state.settings = settings;
        state.small = small;
        drop(state);
        self.glass();
    }

    /// Works out what the glass in the corner shows.
    fn glass(&self) {
        let state = self.state.borrow();
        let Some((small, (wide, high))) = &state.small else {
            return;
        };
        let window = &self.window;
        let scale = window.window().scale_factor();
        let screen = window.window().size();
        let (width, height) = (screen.width as f32, screen.height as f32);
        // Fills the screen, as the window shows it.
        let by = (width / wide).max(height / high);
        let place = [
            (width - wide * by) / 2.,
            (height - high * by) / 2.,
            wide * by,
            high * by,
        ];
        let glass = [
            window.get_corner_x(),
            window.get_corner_y(),
            window.get_corner_width(),
            window.get_corner_height(),
        ];
        window.set_look(glass::over_picture(
            small,
            Over {
                picture: place,
                glass: glass.map(|v| v * scale),
                around: window.global::<Theme>().get_solid_color(),
                dark: state.settings.appearance.dark_mode,
                scale,
            },
        ));
    }

    /// Shows the time, and waits for the next minute.
    fn tick(self: &Rc<Self>) {
        let now = Local::now();
        self.window
            .set_clock(now.format("%H:%M").to_string().into());
        self.window
            .set_day(now.format("%A, %B %-d").to_string().into());
        let left = 60 - u64::from(now.second().min(59));
        let login = Rc::downgrade(self);
        self.clock.start(
            slint::TimerMode::SingleShot,
            Duration::from_secs(left),
            move || {
                if let Some(login) = login.upgrade() {
                    login.tick();
                }
            },
        );
    }

    fn accepted(&self) {
        let typed = String::from(self.window.get_typed());
        if self.window.get_checking() || typed.is_empty() {
            return;
        }
        let Some(person) = self.person() else {
            return;
        };
        self.window.set_checking(true);
        self.window.set_wrong(false);
        self.window.set_say("".into());
        // greetd waits for an answer already.
        if let Some(answers) = &self.state.borrow().answers
            && self.window.get_hint() != "Password"
            && answers.send(Some(typed.clone())).is_ok()
        {
            return;
        }
        let (answers, answered) = channel();
        self.state.borrow_mut().answers = Some(answers);
        let window = self.window.as_weak();
        thread::spawn(move || {
            let mut asked = Asked {
                window: window.clone(),
                answers: answered,
            };
            let end = || {
                let greetd = std::env::var_os("GREETD_SOCK").context("greetd didn't start this")?;
                let mut line = UnixStream::connect(greetd)?;
                greetd::log_in(&mut line, &person.login, typed, &mut asked)
            };
            let end = end();
            let _ = window.upgrade_in_event_loop(move |window| {
                window.invoke_ended(
                    match end {
                        Ok(End::In) => "",
                        Ok(End::Wrong) => "Wrong password",
                        Err(err) => {
                            log::error!("{err:#}");
                            "This didn't work. Try again."
                        }
                    }
                    .into(),
                );
            });
        });
    }

    /// The conversation is over, with these words if nobody is logged in.
    fn ended(&self, trouble: &str) {
        self.state.borrow_mut().answers = None;
        if !trouble.is_empty() {
            self.window.set_checking(false);
            self.window.set_wrong(true);
            self.window.set_hint("Password".into());
            self.window.set_secret(true);
            // What the system said is more exact.
            if self.window.get_say().is_empty() {
                self.window.set_say(trouble.into());
            }
            self.window.set_typed("".into());
            self.window.invoke_type();
            return;
        }
        if let Some(person) = self.person()
            && let Err(err) = fs::write(LAST, person.login)
        {
            log::warn!("can't remember who logged in: {err}");
        }
        if let Err(err) = fs::write(&self.state.borrow().done, "") {
            log::error!("can't say that someone is logged in: {err}");
        }
        self.window.set_leaves(true);
        let fade = Duration::from_millis(tokens::FADE_OUT_TIME_MS.into());
        Timer::single_shot(fade, || {
            let _ = slint::quit_event_loop();
        });
    }
}

pub fn run(done: &Path) -> anyhow::Result<()> {
    let window = LoginWindow::new()?;
    slint::set_xdg_app_id("porcelain-login")?;
    porcelain_kit::connect!(&window);
    let people = people::all();
    let last = fs::read_to_string(LAST).unwrap_or_default();
    let at = people.iter().position(|p| p.login == last.trim());
    let names: Vec<slint::SharedString> = people.iter().map(|p| p.name.as_str().into()).collect();
    window.set_people(ModelRc::new(VecModel::from(names)));
    window.set_person(at.unwrap_or(0) as i32);
    let login = Rc::new(Login {
        window: window.clone_strong(),
        state: RefCell::new(State {
            people,
            settings: Settings::default(),
            small: None,
            answers: None,
            done: done.to_owned(),
        }),
        clock: Timer::default(),
        shown: Cell::new(false),
    });

    let with = |what: fn(&Rc<Login>)| {
        let login = Rc::downgrade(&login);
        move || {
            if let Some(login) = login.upgrade() {
                what(&login);
            }
        }
    };
    window.on_moved(with(|login| login.glass()));
    window.on_accepted(with(|login| login.accepted()));
    window.on_person_picked(with(|login| {
        login.window.set_typed("".into());
        login.window.set_wrong(false);
        login.window.set_say("".into());
        login.dress();
        login.window.invoke_type();
    }));
    window.on_key(with(|login| {
        login.window.set_caps(capslock());
        login.window.set_wrong(false);
        login.window.set_say("".into());
        // The light follows the key.
        let login = Rc::downgrade(login);
        Timer::single_shot(Duration::from_millis(50), move || {
            if let Some(login) = login.upgrade() {
                login.window.set_caps(capslock());
            }
        });
    }));
    window.on_ended({
        let login = Rc::downgrade(&login);
        move |trouble| {
            if let Some(login) = login.upgrade() {
                login.ended(&trouble);
            }
        }
    });
    window.on_next_language(|| niri::action(json!({ "SwitchLayout": { "layout": "Next" } })));
    window.on_sleep(|| systemctl("suspend"));
    window.on_restart(|| systemctl("reboot"));
    window.on_turn_off(|| systemctl("poweroff"));

    let weak = window.as_weak();
    niri::spawn(move |state| {
        let layouts = &state.layouts;
        let language = match layouts.names.len() {
            0 | 1 => String::new(),
            _ => short(&layouts.names, layouts.current),
        };
        weak.upgrade_in_event_loop(move |window| window.set_language(language.into()))
            .is_ok()
    });

    login.dress();
    login.tick();
    window.window().set_fullscreen(true);
    window.window().set_rendering_notifier({
        let login = Rc::downgrade(&login);
        move |state, _| {
            let Some(login) = login.upgrade() else {
                return;
            };
            if matches!(state, slint::RenderingState::AfterRendering) && !login.shown.replace(true)
            {
                // The first picture took its time: the fade starts after it.
                let login = Rc::downgrade(&login);
                Timer::single_shot(Duration::ZERO, move || {
                    let Some(login) = login.upgrade() else {
                        return;
                    };
                    login.window.set_there(true);
                    login.window.invoke_type();
                    login.glass();
                    if let Err(err) = fs::write(SHOWN, "") {
                        log::warn!("can't say that the login screen is there: {err}");
                    }
                });
            }
        }
    })?;
    window.run()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_are_short_unless_two_are_alike() {
        let names = ["English (US)", "Czech (QWERTY)", "German"].map(str::to_owned);
        assert_eq!(short(&names, 0), "English");
        assert_eq!(short(&names, 1), "Czech");
        assert_eq!(short(&names, 2), "German");
        let names = ["English (US)", "English (UK)"].map(str::to_owned);
        assert_eq!(short(&names, 1), "English (UK)");
        assert_eq!(short(&names, 5), "");
    }
}
