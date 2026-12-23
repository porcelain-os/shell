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
    /// Some renderers don't say when they draw.
    silent: Cell<bool>,
    /// When the last step ended, and how long each step had to wait since the one before. A step
    /// can't start while the window is being drawn, so the longest wait is the slowest picture.
    ended: Cell<Option<Instant>>,
    waits: RefCell<Vec<Duration>>,
    worked: Cell<Duration>,
}

impl Drawn {
    /// Says how the pictures since the last time went.
    fn say(&self, what: &str) {
        let (count, middle, slowest) = middle_and_slowest(self.times.take());
        let (steps, wait, longest) = middle_and_slowest(self.waits.take());
        print!("{what}: ");
        if !self.silent.get() {
            print!("{count} pictures, {middle:.1?} each, slowest {slowest:.1?}; ");
        }
        print!("{steps} steps, {wait:.1?} apart, longest wait {longest:.1?}");
        if let Some(worked) = worked() {
            let used = worked.saturating_sub(self.worked.get());
            print!("; processor {used:.0?}");
        }
        println!();
    }

    /// Starts counting again.
    fn clear(&self) {
        self.times.take();
        self.waits.take();
        self.worked.set(worked().unwrap_or_default());
    }
}

fn middle_and_slowest(mut times: Vec<Duration>) -> (usize, Duration, Duration) {
    times.sort();
    let slowest = times.last().copied().unwrap_or_default();
    let middle = times.get(times.len() / 2).copied().unwrap_or_default();
    (times.len(), middle, slowest)
}

/// How long the processor has worked for the window so far. Only Linux says.
fn worked() -> Option<Duration> {
    let said = std::fs::read_to_string("/proc/self/schedstat").ok()?;
    let nanoseconds = said.split_whitespace().next()?.parse().ok()?;
    Some(Duration::from_nanos(nanoseconds))
}

/// Says how much memory the gallery uses now, and used at most. Only Linux says.
fn say_memory(when: &str) {
    let Ok(said) = std::fs::read_to_string("/proc/self/status") else {
        return;
    };
    let megabytes = |name: &str| {
        let line = said.lines().find_map(|line| line.strip_prefix(name))?;
        let kilobytes: u64 = line.split_whitespace().next()?.parse().ok()?;
        Some(kilobytes / 1024)
    };
    if let (Some(now), Some(most)) = (megabytes("VmRSS:"), megabytes("VmHWM:")) {
        println!("memory {when}: {now} MB, at most {most} MB");
    }
}

/// Goes through every section in light and dark, with the mouse moving, then rests.
pub fn run(gallery: &Gallery, to: &Path) -> Result<(), PlatformError> {
    std::fs::create_dir_all(to).expect("the folder can be made");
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
        println!(
            "this renderer doesn't say when it draws: the longest wait is the slowest picture"
        );
        drawn.silent.set(true);
    }
    let (clock, to) = (Timer::default(), PathBuf::from(to));
    let tick = Cell::new(0u32);
    let window = gallery.as_weak();
    clock.start(TimerMode::Repeated, TICK, move || {
        let Some(window) = window.upgrade() else {
            return;
        };
        if let Some(ended) = drawn.ended.take() {
            drawn.waits.borrow_mut().push(ended.elapsed());
        }
        let now = tick.replace(tick.get() + 1);
        let (part, at) = ((now / PART) as i32, now % PART);
        let dark = part >= SECTIONS;
        let page = part % SECTIONS;
        let mode = if dark { "dark" } else { "light" };
        if part == 2 * SECTIONS {
            // The mouse is still now, and the last section has nothing that moves.
            match at {
                25 => drawn.clear(),
                a if a == PART - 1 => {
                    drawn.say("at rest");
                    say_memory("at the end, with the pictures it left");
                    slint::quit_event_loop().expect("the window can close");
                }
                _ => {}
            }
            drawn.ended.set(Some(Instant::now()));
            return;
        }
        if at == 0 {
            if part == 0 {
                let size = window.window().size();
                let scale = window.window().scale_factor();
                println!("{} x {} at {scale}", size.width, size.height);
            }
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
            if now + 1 == PART {
                say_memory("after the first section");
            }
            match window.window().take_snapshot() {
                Ok(picture) => save(&picture, &to.join(format!("{mode}{page}.png"))),
                Err(error) => println!("no picture: {error}"),
            }
            drawn.clear();
        }
        drawn.ended.set(Some(Instant::now()));
    });
    gallery.run()
}

fn save(picture: &crate::desktop::Picture, file: &Path) {
    let mut out = tiny_skia::Pixmap::new(picture.width(), picture.height()).expect("not empty");
    out.data_mut().copy_from_slice(picture.as_bytes());
    out.save_png(file).expect("the picture can be written");
}
