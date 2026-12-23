//! A check of the real window. Drawing without a screen can't show what goes wrong with a real
//! one: other renderers, sharp screens, or a window that draws too much.

use crate::{Gallery, Theme};
use slint::platform::{PointerEventButton, WindowEvent};
use slint::{
    ComponentHandle as _, LogicalPosition, PlatformError, RenderingState, Timer, TimerMode,
};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

const SECTIONS: i32 = 14;
/// The section with menus, and where its first button is.
const MENUS: i32 = 7;
const OPEN_BUTTON: LogicalPosition = LogicalPosition { x: 382., y: 155. };
/// One step of the clock. The mouse moves with every one.
const TICK: Duration = Duration::from_millis(8); // not a design value
/// How long each part of the check takes, in steps.
const PART: u32 = 75;

#[derive(Default)]
struct Drawn {
    start: Cell<Option<Instant>>,
    times: RefCell<Vec<Duration>>,
}

impl Drawn {
    /// Says how the pictures since the last time went.
    fn say(&self, what: &str) {
        let mut times = self.times.take();
        times.sort();
        let slowest = times.last().copied().unwrap_or_default();
        let middle = times.get(times.len() / 2).copied().unwrap_or_default();
        let each = PART * TICK.as_millis() as u32;
        let count = times.len();
        println!("{what}: {count} pictures in {each} ms, {middle:.1?} each, slowest {slowest:.1?}");
    }
}

/// Goes through every section in light and dark, with the mouse moving, then rests.
pub fn run(gallery: &Gallery, to: &Path) -> Result<(), PlatformError> {
    let drawn = Rc::new(Drawn::default());
    let told = gallery.window().set_rendering_notifier({
        let drawn = drawn.clone();
        move |state, _| match state {
            RenderingState::BeforeRendering => drawn.start.set(Some(Instant::now())),
            RenderingState::AfterRendering => {
                if let Some(start) = drawn.start.take() {
                    drawn.times.borrow_mut().push(start.elapsed());
                }
            }
            _ => {}
        }
    });
    if told.is_err() {
        println!("this renderer doesn't say when it draws");
    }
    let (clock, to) = (Timer::default(), PathBuf::from(to));
    let tick = Cell::new(0u32);
    let window = gallery.as_weak();
    clock.start(TimerMode::Repeated, TICK, move || {
        let Some(window) = window.upgrade() else {
            return;
        };
        let now = tick.replace(tick.get() + 1);
        let (part, at) = ((now / PART) as i32, now % PART);
        let dark = part >= SECTIONS;
        let page = part % SECTIONS;
        let mode = if dark { "dark" } else { "light" };
        if part == 2 * SECTIONS {
            // The mouse is still now, and the last section has nothing that moves.
            match at {
                0 => {}
                25 => drop(drawn.times.take()),
                a if a == PART - 1 => {
                    drawn.say("at rest");
                    slint::quit_event_loop().expect("the window can close");
                }
                _ => {}
            }
            return;
        }
        if at == 0 {
            window.global::<Theme>().set_dark(dark);
            window.invoke_look_changed();
            window.set_page(page);
        }
        let along = at as f32 / PART as f32;
        let mut position = LogicalPosition::new(260. + 800. * along, 120. + 420. * along);
        // A menu is glass over the window's own picture, so one is opened too.
        if page == MENUS && at >= PART / 3 {
            position = OPEN_BUTTON;
        }
        let _ = window
            .window()
            .dispatch_event_with_result(WindowEvent::PointerMoved { position });
        if page == MENUS && at == PART / 3 + 1 {
            let button = PointerEventButton::Left;
            for event in [
                WindowEvent::PointerPressed { position, button },
                WindowEvent::PointerReleased { position, button },
            ] {
                let _ = window.window().dispatch_event_with_result(event);
            }
        }
        if at == PART - 1 {
            drawn.say(&format!("{mode} {page}"));
            match window.window().take_snapshot() {
                Ok(picture) => save(&picture, &to.join(format!("{mode}{page}.png"))),
                Err(error) => println!("no picture: {error}"),
            }
            drawn.times.take();
        }
    });
    gallery.run()
}

fn save(picture: &crate::desktop::Picture, file: &Path) {
    let mut out = tiny_skia::Pixmap::new(picture.width(), picture.height()).expect("not empty");
    out.data_mut().copy_from_slice(picture.as_bytes());
    out.save_png(file).expect("the picture can be written");
}
