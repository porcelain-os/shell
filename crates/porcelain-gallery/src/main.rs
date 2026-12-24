//! The gallery: every element of Porcelain's design kit in one window.
//!
//! `porcelain-gallery` opens it. `porcelain-gallery --steps <file> <folder>` follows a list of
//! steps without a screen and leaves pictures in the folder (see `headless.rs`).
//! `porcelain-gallery --try <folder>` opens the real window, goes through every section by itself,
//! leaves pictures in the folder, says how smooth it was, and closes (see `real.rs`).
//! `porcelain-gallery --compare <folder> <folder>` says how far apart two sets of pictures are.

mod compare;
mod demo;
mod desktop;
mod headless;
mod real;

slint::include_modules!();

use desktop::Desktop;
use slint::{ComponentHandle, Image, PlatformError, Timer};
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

fn open() -> Result<Gallery, PlatformError> {
    let window = Gallery::new()?;
    porcelain_kit::connect!(&window);
    // The gallery's own font file calls its Medium this heavy.
    window.global::<Theme>().set_medium(596);
    demo::fill(&window);
    let today = chrono::Local::now().date_naive();
    window.global::<Demo>().set_today(day(today));
    if let Some(desktop) = Desktop::find() {
        put(&window, Rc::new(desktop));
    }
    Ok(window)
}

fn day(date: chrono::NaiveDate) -> Day {
    use chrono::Datelike as _;
    Day {
        year: date.year(),
        month: date.month() as i32,
        day: date.day() as i32,
    }
}

/// Puts the window on a desktop, and draws that again when the window's size or look changes.
fn put(window: &Gallery, desktop: Rc<Desktop>) {
    let demo = window.global::<Demo>();
    demo.set_light_picture(desktop.whole(false));
    demo.set_dark_picture(desktop.whole(true));
    demo.set_photos(slint::ModelRc::from(desktop.photos()));
    demo.set_has_pictures(true);
    demo.on_scene({
        let desktop = desktop.clone();
        move |width, height, dark, scale| {
            let [w, h] = [width, height].map(|v| (v * scale).round() as u32);
            if w == 0 || h == 0 {
                return Image::default();
            }
            Image::from_rgba8(desktop.through_glass(dark, w, h, scale))
        }
    });
    let draw = {
        let window = window.as_weak();
        move || {
            let Some(window) = window.upgrade() else {
                return;
            };
            let (size, scale) = (window.window().size(), window.window().scale_factor());
            if size.width == 0 || size.height == 0 || !window.get_own_desktop() {
                return;
            }
            let dark = window.global::<Theme>().get_dark();
            let glass = desktop.window_glass(dark, size.width, size.height, scale);
            window.set_glass(Image::from_rgba8(glass));
            window.set_has_pictures(true);
        }
    };
    let settled = Timer::default();
    window.on_look_changed({
        let window = window.as_weak();
        move || {
            let shown = window.upgrade().is_some_and(|w| w.get_has_pictures());
            // While the window is being resized the last picture stretches.
            let wait = if shown { 60 } else { 0 };
            let draw = draw.clone();
            settled.start(
                slint::TimerMode::SingleShot,
                Duration::from_millis(wait),
                draw,
            );
        }
    });
}

fn main() -> Result<(), PlatformError> {
    let mut given: Vec<String> = std::env::args().skip(1).collect();
    // On Porcelain, with a window rule that puts glass behind this name.
    let real_glass = given.last().is_some_and(|last| last == "--real-glass");
    if real_glass {
        given.pop();
    }
    if let [mode, steps, to] = &given[..]
        && mode == "--steps"
    {
        let steps = std::fs::read_to_string(steps).expect("the steps can be read");
        return headless::run(&steps, Path::new(to));
    }
    if let [mode, want, got] = &given[..]
        && mode == "--compare"
    {
        let fine = compare::run(Path::new(want), Path::new(got));
        std::process::exit(if fine { 0 } else { 1 });
    }
    // Drawn by the processor: light on memory. Not on a Mac, where it would have to draw the whole
    // window again for every small change, and not with real glass: its windows can't be
    // see-through. That is how Porcelain's own apps are drawn, too.
    let renderer = if cfg!(target_os = "macos") || real_glass {
        "femtovg"
    } else {
        "software"
    };
    slint::BackendSelector::new()
        .renderer_name(renderer.into())
        .select()?;
    slint::set_xdg_app_id("porcelain-gallery")?;
    let gallery = open()?;
    gallery.set_own_desktop(!real_glass);
    if let [mode, to] = &given[..]
        && mode == "--try"
    {
        return real::run(&gallery, Path::new(to));
    }
    gallery.run()
}
