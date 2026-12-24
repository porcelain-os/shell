//! The gallery without a screen, for pictures and measurements. It follows a list of steps, one
//! per line, and its clock only moves with `wait`, so every run gives the same pictures:
//!
//! ```text
//! size 1180 900 2      width, height, screen pixels per pixel
//! page 3               the section, counted from 0
//! dark on              also: solid, calm (Reduce motion)
//! click 300 200        also: right, move, press, release, scroll <x> <y> <down>
//! type hello           words, or: key Tab
//! wait 300             milliseconds; says how many pictures were drawn
//! still 1000           the same, and stops with an error when anything was drawn
//! shot buttons         writes buttons.png
//! ```

use crate::Theme;
use slint::platform::software_renderer::{
    MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType,
};
use slint::platform::{Key, Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, PhysicalSize, PlatformError};
use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

struct Still {
    window: Rc<MinimalSoftwareWindow>,
    now: Rc<Cell<Duration>>,
}

impl Platform for Still {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.window.clone())
    }
    fn duration_since_start(&self) -> Duration {
        self.now.get()
    }
}

struct Screen {
    window: Rc<MinimalSoftwareWindow>,
    now: Rc<Cell<Duration>>,
    pixels: Vec<PremultipliedRgbaColor>,
    width: usize,
    height: usize,
}

impl Screen {
    fn draw(&mut self) -> bool {
        slint::platform::update_timers_and_animations();
        self.window.draw_if_needed(|renderer| {
            renderer.render(&mut self.pixels, self.width);
        })
    }

    /// Lets time pass, in the steps of a 60 Hz screen. Says how many pictures were drawn, and
    /// how long the slowest took.
    fn wait(&mut self, time: Duration) -> (usize, Duration) {
        let end = self.now.get() + time;
        let (mut drawn, mut slowest) = (0, Duration::ZERO);
        while self.now.get() < end {
            let step = Duration::from_micros(16_667).min(end - self.now.get());
            self.now.set(self.now.get() + step);
            let start = Instant::now();
            if self.draw() {
                drawn += 1;
                slowest = slowest.max(start.elapsed());
            }
        }
        (drawn, slowest)
    }

    fn save(&self, file: &Path) {
        let size = (self.width as u32, self.height as u32);
        let mut out = tiny_skia::Pixmap::new(size.0, size.1).expect("a size above zero");
        for (to, p) in out
            .data_mut()
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(&self.pixels)
        {
            to.copy_from_slice(&[p.red, p.green, p.blue, p.alpha]);
        }
        out.save_png(file).expect("the picture can be written");
    }
}

pub fn run(steps: &str, to: &Path) -> Result<(), PlatformError> {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
    let now = Rc::new(Cell::new(Duration::ZERO));
    slint::platform::set_platform(Box::new(Still {
        window: window.clone(),
        now: now.clone(),
    }))
    .expect("no other platform yet");
    let start = Instant::now();
    let gallery = crate::open()?;
    let mut screen = Screen {
        window,
        now,
        pixels: Vec::new(),
        width: 0,
        height: 0,
    };
    let mut mouse = LogicalPosition::new(0., 0.);
    let mut first = true;
    for line in steps.lines().map(str::trim) {
        let mut parts = line.split_whitespace();
        let Some(step) = parts.next() else { continue };
        let rest: Vec<&str> = parts.collect();
        let number = |i: usize| -> f32 {
            let word = rest.get(i).unwrap_or_else(|| panic!("“{line}” needs more"));
            word.parse().unwrap_or_else(|_| panic!("“{line}”: {word}"))
        };
        let on = rest.first() == Some(&"on");
        let send = |event| gallery.window().dispatch_event(event);
        match step {
            "size" => {
                let scale = number(2);
                let (w, h) = (number(0) * scale, number(1) * scale);
                (screen.width, screen.height) = (w as usize, h as usize);
                let clear = PremultipliedRgbaColor::default();
                screen.pixels = vec![clear; screen.width * screen.height];
                send(WindowEvent::ScaleFactorChanged {
                    scale_factor: scale,
                });
                let size = PhysicalSize::new(w as u32, h as u32);
                gallery.window().set_size(size);
                gallery.show()?;
                send(WindowEvent::WindowActiveChanged(true));
                screen.draw();
                if first {
                    println!("first picture after {:.0?}", start.elapsed());
                    first = false;
                }
            }
            "page" => gallery.set_page(number(0) as i32),
            "dark" => {
                gallery.global::<Theme>().set_dark(on);
                gallery.invoke_look_changed();
            }
            "solid" => gallery.global::<Theme>().set_solid(on),
            "calm" => gallery.global::<Theme>().set_reduce_motion(on),
            "move" | "click" | "right" | "press" | "release" | "scroll" => {
                if rest.len() > 1 {
                    mouse = LogicalPosition::new(number(0), number(1));
                }
                let position = mouse;
                let button = if step == "right" {
                    PointerEventButton::Right
                } else {
                    PointerEventButton::Left
                };
                if matches!(step, "scroll") {
                    send(WindowEvent::PointerScrolled {
                        position,
                        delta_x: 0.,
                        delta_y: -number(2),
                    });
                    continue;
                }
                send(WindowEvent::PointerMoved { position });
                if matches!(step, "click" | "right" | "press") {
                    send(WindowEvent::PointerPressed { position, button });
                }
                if matches!(step, "click" | "right" | "release") {
                    send(WindowEvent::PointerReleased { position, button });
                }
            }
            "type" => {
                for letter in line["type".len()..].trim_start().chars() {
                    let text = slint::SharedString::from(letter);
                    send(WindowEvent::KeyPressed { text: text.clone() });
                    send(WindowEvent::KeyReleased { text });
                }
            }
            "key" => {
                let key = match rest[0] {
                    "Tab" => Key::Tab,
                    "Enter" => Key::Return,
                    "Escape" => Key::Escape,
                    "Space" => Key::Space,
                    "Backspace" => Key::Backspace,
                    "Up" => Key::UpArrow,
                    "Down" => Key::DownArrow,
                    "Left" => Key::LeftArrow,
                    "Right" => Key::RightArrow,
                    other => panic!("no key “{other}”"),
                };
                let text = slint::SharedString::from(key);
                send(WindowEvent::KeyPressed { text: text.clone() });
                send(WindowEvent::KeyReleased { text });
            }
            "wait" => {
                let (drawn, slowest) = screen.wait(Duration::from_millis(number(0) as u64));
                println!("{line}: {drawn} pictures, slowest {slowest:.1?}");
            }
            "still" => {
                let (drawn, _) = screen.wait(Duration::from_millis(number(0) as u64));
                assert_eq!(drawn, 0, "“{line}”: something still moves");
            }
            "shot" => {
                screen.draw();
                screen.save(&to.join(format!("{}.png", rest[0])));
            }
            "#" => {}
            other => panic!("no step “{other}”"),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Art, Theme};

    /// Screens at 125% put most slabs between two pixels. The line around them must still be there
    /// on every side.
    #[test]
    fn edges_are_whole_at_every_scale() {
        const ACROSS: usize = 13;
        const COUNT: usize = 104;
        let (apart, wide, low, tall) = (43.1_f32, 28.7_f32, 21.3_f32, 33.9_f32);
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Still {
            window: window.clone(),
            now: Rc::default(),
        }))
        .expect("no other platform yet");
        let edges = crate::Edges::new().unwrap();
        porcelain_kit::connect!(&edges);
        edges.set_count(COUNT as i32);
        edges.set_across(ACROSS as i32);
        edges.set_apart(apart);
        edges.set_wide(wide);
        edges.set_low(low);
        edges.set_tall(tall);
        edges.set_round_corner(8.);
        edges.show().unwrap();
        for scale in [1., 1.25, 1.5, 1.75, 2.] {
            let side = (apart * ACROSS as f32 * scale).ceil() as usize;
            window.dispatch_event(WindowEvent::ScaleFactorChanged {
                scale_factor: scale,
            });
            window.set_size(PhysicalSize::new(side as u32, side as u32));
            let mut pixels = vec![PremultipliedRgbaColor::default(); side * side];
            window.request_redraw();
            assert!(window.draw_if_needed(|renderer| {
                renderer.render(&mut pixels, side);
            }));
            for i in 0..COUNT {
                let high = if i % 2 == 1 { tall } else { low };
                let on = |v: f32| (v * scale).round() as usize;
                let x = ((i % ACROSS) as f32 + 0.2) * apart;
                let y = ((i / ACROSS) as f32 + 0.2) * apart;
                let (left, right) = (on(x), on(x + wide));
                let (top, bottom) = (on(y), on(y + high));
                let (middle_x, middle_y) = (left.midpoint(right), top.midpoint(bottom));
                for (name, x, y) in [
                    ("left", left - 1, middle_y),
                    ("right", right, middle_y),
                    ("top", middle_x, top - 1),
                    ("bottom", middle_x, bottom),
                ] {
                    let dark = pixels[y * side + x].red;
                    assert!(dark < 64, "at {scale}, slab {i}: its {name} edge is gone");
                }
            }
        }
    }

    struct Shot {
        pixels: Vec<PremultipliedRgbaColor>,
        side: usize,
    }

    impl Shot {
        fn at(&self, x: usize, y: usize) -> [u8; 3] {
            let p = self.pixels[y * self.side + x];
            [p.red, p.green, p.blue]
        }

        /// Left, top, right and bottom of what `hit` finds in a square.
        fn find(
            &self,
            from: (usize, usize),
            size: usize,
            hit: impl Fn(usize, usize) -> bool,
        ) -> [usize; 4] {
            let mut out = [usize::MAX, usize::MAX, 0, 0];
            for y in from.1..(from.1 + size).min(self.side) {
                for x in from.0..(from.0 + size).min(self.side) {
                    if hit(x, y) {
                        out = [out[0].min(x), out[1].min(y), out[2].max(x), out[3].max(y)];
                    }
                }
            }
            assert!(out[0] <= out[2], "nothing drawn at {from:?}");
            out
        }

        /// How many dark pixels there are from here on, before the first bright one.
        fn dark(&self, x: usize, y: usize, step: (isize, isize)) -> usize {
            (0..self.side)
                .take_while(|&i| {
                    let (dx, dy) = (step.0 * i as isize, step.1 * i as isize);
                    self.at(x.strict_add_signed(dx), y.strict_add_signed(dy))[0] < 180
                })
                .count()
        }
    }

    /// What slides or sits in a track is just as far from its ends as from its top and bottom, on
    /// every screen and wherever it is. At 125% a gap of 2 pixels used to be 3 on one side and 2
    /// on the other.
    #[test]
    fn insides_sit_in_the_middle_at_every_scale() {
        const ACROSS: usize = 5;
        const COUNT: usize = 25;
        let apart = 291.3_f32;
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        let now = Rc::new(Cell::new(Duration::ZERO));
        slint::platform::set_platform(Box::new(Still {
            window: window.clone(),
            now: now.clone(),
        }))
        .expect("no other platform yet");
        let insides = crate::Insides::new().unwrap();
        porcelain_kit::connect!(&insides);
        insides.set_count(COUNT as i32);
        insides.set_across(ACROSS as i32);
        insides.set_apart(apart);
        insides.show().unwrap();
        let mut wrong = Vec::new();
        for scale in [1., 1.25, 1.5, 1.75, 2.] {
            let side = (apart * ACROSS as f32 * scale).ceil() as usize;
            window.dispatch_event(WindowEvent::ScaleFactorChanged {
                scale_factor: scale,
            });
            window.set_size(PhysicalSize::new(side as u32, side as u32));
            for (kind, name) in [
                "two choices",
                "three choices",
                "joined",
                "switch",
                "round choice",
                "tabs",
            ]
            .into_iter()
            .enumerate()
            {
                insides.set_kind(kind as i32);
                let [off, on] = [0, 1].map(|state| {
                    insides.set_state(state);
                    // Until nothing moves any more.
                    for _ in 0..3 {
                        now.set(now.get() + Duration::from_secs(2));
                        slint::platform::update_timers_and_animations();
                    }
                    let mut pixels = vec![PremultipliedRgbaColor::default(); side * side];
                    window.request_redraw();
                    assert!(window.draw_if_needed(|renderer| {
                        renderer.render(&mut pixels, side);
                    }));
                    Shot { pixels, side }
                });
                let cell = (apart * scale) as usize;
                for i in 0..COUNT {
                    let corner = |i: usize| (i as f32 * apart * scale) as usize;
                    let from = (corner(i % ACROSS), corner(i / ACROSS));
                    let around = on.find(from, cell, |x, y| on.at(x, y) != [255; 3]);
                    let [left, top, right, bottom] = around;
                    let middle = top.midpoint(bottom);
                    let gaps = if kind < 3 || kind == 5 {
                        let moved = on.find(from, cell, |x, y| on.at(x, y) != off.at(x, y));
                        let mut gaps = vec![moved[0] - left, moved[1] - top, bottom - moved[3]];
                        // After the last tab comes the button for a new one.
                        if kind != 5 {
                            gaps.push(right - moved[2]);
                        }
                        gaps
                    } else {
                        let x = right - (bottom - top) / 2;
                        let mut gaps = vec![
                            on.dark(x, top, (0, 1)),
                            on.dark(right, middle, (-1, 0)),
                            on.dark(x, bottom, (0, -1)),
                        ];
                        if kind == 4 {
                            gaps.push(on.dark(left, middle, (1, 0)));
                        }
                        gaps
                    };
                    if gaps.iter().any(|gap| *gap != gaps[0]) {
                        wrong.push(format!("at {scale}, {name} {i}: {gaps:?}"));
                    }
                }
            }
        }
        assert!(
            wrong.is_empty(),
            "{} uneven gaps, such as\n{}",
            wrong.len(),
            wrong[..wrong.len().min(12)].join("\n")
        );
    }

    /// The keyboard reaches everything, stays with what it moved, comes back when a list closes,
    /// and brings what it goes to into view.
    #[test]
    fn the_keyboard_can_do_all_of_it() {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        let now = Rc::new(Cell::new(Duration::ZERO));
        slint::platform::set_platform(Box::new(Still {
            window: window.clone(),
            now: now.clone(),
        }))
        .expect("no other platform yet");
        let keys = crate::Keys::new().unwrap();
        porcelain_kit::connect!(&keys);
        let item = |name: &str| crate::SortItem {
            text: name.into(),
            ..Default::default()
        };
        let rows = Rc::new(slint::VecModel::from_iter(["a", "b", "c", "d"].map(item)));
        keys.set_items(rows.clone().into());
        keys.on_moved({
            let rows = rows.clone();
            move |from, to| {
                let row = rows.remove(from as usize);
                rows.insert(to as usize, row);
            }
        });
        keys.on_removed({
            let rows = rows.clone();
            move |at| {
                rows.remove(at as usize);
            }
        });
        let (added, last) = (Rc::new(Cell::new(-1)), Rc::new(Cell::new(0)));
        keys.on_added({
            let added = added.clone();
            move |at| added.set(at)
        });
        keys.on_last({
            let last = last.clone();
            move || last.set(last.get() + 1)
        });
        keys.show().unwrap();
        window.set_size(PhysicalSize::new(480, 150));
        window.dispatch_event(WindowEvent::WindowActiveChanged(true));
        let settle = || {
            for _ in 0..4 {
                now.set(now.get() + Duration::from_millis(400));
                slint::platform::update_timers_and_animations();
                let mut pixels = vec![PremultipliedRgbaColor::default(); 480 * 150];
                window.draw_if_needed(|renderer| {
                    renderer.render(&mut pixels, 480);
                });
            }
        };
        let press = |held: Option<Key>, key: Key| {
            let held = held.map(slint::SharedString::from);
            let key = slint::SharedString::from(key);
            if let Some(text) = held.clone() {
                window.dispatch_event(WindowEvent::KeyPressed { text });
            }
            window.dispatch_event(WindowEvent::KeyPressed { text: key.clone() });
            window.dispatch_event(WindowEvent::KeyReleased { text: key });
            if let Some(text) = held {
                window.dispatch_event(WindowEvent::KeyReleased { text });
            }
            settle();
        };
        let order = || {
            use slint::Model as _;
            rows.iter()
                .map(|row| row.text.to_string())
                .collect::<String>()
        };
        settle();
        // The drop-down list, twice: the keyboard is back at it after the first time.
        for want in [1, 2] {
            for key in [Key::Tab, Key::Return, Key::DownArrow, Key::Return]
                .into_iter()
                .skip(want as usize - 1)
            {
                press(None, key);
            }
            assert_eq!(keys.get_value(), want);
        }
        press(None, Key::Return);
        press(None, Key::Escape);
        assert_eq!(keys.get_value(), 2);
        // The mouse takes the first row by its handle and puts it third, then back.
        let mouse = |x: f32, y: f32, pressed: Option<bool>| {
            let position = LogicalPosition::new(x, y);
            let button = PointerEventButton::Left;
            window.dispatch_event(match pressed {
                None => WindowEvent::PointerMoved { position },
                Some(true) => WindowEvent::PointerPressed { position, button },
                Some(false) => WindowEvent::PointerReleased { position, button },
            });
            settle();
        };
        for (from, to, want) in [(58., 154., "bcad"), (144., 48., "abcd")] {
            mouse(24., from, None);
            mouse(24., from, Some(true));
            mouse(24., f32::midpoint(from, to), None);
            mouse(24., to, None);
            assert_eq!(order(), if want == "bcad" { "abcd" } else { "bcad" });
            mouse(24., to, Some(false));
            assert_eq!(order(), want);
        }
        // The first row goes down twice, and the keyboard with it.
        press(None, Key::Tab);
        press(Some(Key::Alt), Key::DownArrow);
        assert_eq!(order(), "bacd");
        press(Some(Key::Alt), Key::DownArrow);
        assert_eq!(order(), "bcad");
        // Without Alt only the keyboard moves on; then the row after a removed one has it.
        press(None, Key::UpArrow);
        press(None, Key::Delete);
        assert_eq!(order(), "bad");
        press(None, Key::Delete);
        assert_eq!(order(), "bd");
        press(None, Key::DownArrow);
        press(None, Key::Backspace);
        assert_eq!(order(), "b");
        press(None, Key::Tab);
        press(None, Key::Return);
        press(None, Key::DownArrow);
        press(None, Key::Return);
        assert_eq!(added.get(), 1);
        // The last thing is out of sight until the keyboard gets there.
        press(None, Key::Tab);
        press(None, Key::Return);
        assert_eq!(last.get(), 1);
        let down = keys.get_scrolled();
        assert!(down < 0., "it didn't scroll down: {down}");
        for _ in 0..3 {
            press(None, Key::Backtab);
        }
        assert_eq!(keys.get_scrolled(), 0.);
        // An explanation opens and closes with the keyboard, and closes when the keyboard leaves.
        for _ in 0..4 {
            press(None, Key::Tab);
        }
        assert!(!keys.get_explains());
        for (key, want) in [
            (Key::Return, true),
            (Key::Return, false),
            (Key::Space, true),
            (Key::Escape, false),
            (Key::Return, true),
            (Key::Backtab, false),
        ] {
            press(None, key);
            assert_eq!(keys.get_explains(), want);
        }
        // With the mouse: by resting on it, and by a click, which doesn't take it away again.
        press(None, Key::Tab);
        mouse(15., 130., None);
        assert!(keys.get_explains());
        mouse(300., 20., None);
        assert!(!keys.get_explains());
        for pressed in [None, Some(true), Some(false)] {
            mouse(15., 130., pressed);
        }
        assert!(keys.get_explains());
    }
}
