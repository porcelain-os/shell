//! The gallery without a screen, for pictures and measurements. It follows a list of steps, one
//! per line, and its clock only moves with `wait`, so every run gives the same pictures:
//!
//! ```text
//! size 1180 900 2      width, height, screen pixels per pixel
//! page 3               the section, counted from 0
//! dark on              also: solid, calm (Reduce motion)
//! click 300 200        also: right, move, press, release, scroll <x> <y> <down> <right>
//! type hello           words, or: key Tab, and: hold Control, let Control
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
                        delta_x: if rest.len() > 3 { -number(3) } else { 0. },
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
            "key" | "hold" | "let" => {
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
                    "PageDown" => Key::PageDown,
                    "Home" => Key::Home,
                    "End" => Key::End,
                    "Control" => Key::Control,
                    "Shift" => Key::Shift,
                    other => panic!("no key “{other}”"),
                };
                let text = slint::SharedString::from(key);
                if step != "let" {
                    send(WindowEvent::KeyPressed { text: text.clone() });
                }
                if step != "hold" {
                    send(WindowEvent::KeyReleased { text });
                }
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

    /// An icon sits in the middle of the shape around it, on every screen and wherever that is. It
    /// can be half a pixel off, where lines of an odd width are in a shape with an even one.
    #[test]
    fn icons_sit_in_the_middle_at_every_scale() {
        const ACROSS: usize = 5;
        const COUNT: usize = 25;
        // Draws nothing, but takes its place.
        const BLANK: &str = " ";
        let apart = 291.3_f32;
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        let now = Rc::new(Cell::new(Duration::ZERO));
        slint::platform::set_platform(Box::new(Still {
            window: window.clone(),
            now: now.clone(),
        }))
        .expect("no other platform yet");
        let centers = crate::Centers::new().unwrap();
        porcelain_kit::connect!(&centers);
        centers.set_count(COUNT as i32);
        centers.set_across(ACROSS as i32);
        centers.set_apart(apart);
        centers.show().unwrap();
        // The first ones get their shape once they are chosen. Rows have their icon on the left.
        const SHAPED: usize = 8;
        const ROWS: [usize; 4] = [5, 6, 7, 12];
        let kinds = [
            "one joined",
            "three joined, first",
            "three joined, second",
            "three joined, third",
            "choices",
            "sidebar",
            "file",
            "tree",
            "icon button",
            "button",
            "tile",
            "round button",
            "row",
        ];
        let (mut wrong, mut worst) = (Vec::new(), vec![0; kinds.len()]);
        for scale in [1., 1.25, 1.5, 1.75, 2.] {
            let side = (apart * ACROSS as f32 * scale).ceil() as usize;
            window.dispatch_event(WindowEvent::ScaleFactorChanged {
                scale_factor: scale,
            });
            window.set_size(PhysicalSize::new(side as u32, side as u32));
            for (kind, name) in kinds.into_iter().enumerate() {
                centers.set_kind(kind as i32);
                let [off, blank, drawn] =
                    [(BLANK, false), (BLANK, true), ("info", true)].map(|(icon, on)| {
                        centers.set_shows(icon.into());
                        centers.set_on(on);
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
                    let shape = blank.find(from, cell, |x, y| {
                        let empty = if kind < SHAPED {
                            off.at(x, y)
                        } else {
                            [255; 3]
                        };
                        blank.at(x, y) != empty
                    });
                    // Three buttons have three icons: only the one in the shape counts.
                    let icon = drawn.find(from, cell, |x, y| {
                        (shape[0]..=shape[2]).contains(&x)
                            && drawn.at(x, y)[0].abs_diff(blank.at(x, y)[0]) > 24
                    });
                    // In halves of a pixel.
                    let off = |a: usize| (icon[a] + icon[a + 2]).abs_diff(shape[a] + shape[a + 2]);
                    let off = [if ROWS.contains(&kind) { 0 } else { off(0) }, off(1)];
                    worst[kind] = worst[kind].max(off[0]).max(off[1]);
                    if off.iter().any(|off| *off > 1) {
                        wrong.push(format!(
                            "at {scale}, {name} {i}: {} px sideways, {} px in height",
                            off[0] as f32 / 2.,
                            off[1] as f32 / 2.
                        ));
                    }
                }
            }
        }
        let worst: Vec<_> = kinds
            .iter()
            .zip(worst)
            .map(|(name, off)| format!("{name} {}", off as f32 / 2.))
            .collect();
        assert!(
            wrong.is_empty(),
            "{} icons off the middle, at most: {}. Such as\n{}",
            wrong.len(),
            worst.join(", "),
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

    /// A folder with very many files, which counts how often one is looked at.
    struct Many {
        count: usize,
        asked: Cell<usize>,
        news: slint::ModelNotify,
    }

    impl slint::Model for Many {
        type Data = crate::File;
        fn row_count(&self) -> usize {
            self.count
        }
        fn row_data(&self, row: usize) -> Option<crate::File> {
            self.asked.set(self.asked.get() + 1);
            (row < self.count).then(|| crate::File {
                name: format!("One of very many files, number {row}.txt").into(),
                facts: slint::ModelRc::from(["1 KB".into(), "Text".into()]),
                ..Default::default()
            })
        }
        fn model_tracker(&self) -> &dyn slint::ModelTracker {
            &self.news
        }
    }

    struct FolderTest {
        folders: crate::Folders,
        window: Rc<MinimalSoftwareWindow>,
        now: Rc<Cell<Duration>>,
        said: Rc<std::cell::RefCell<Vec<String>>>,
    }

    impl FolderTest {
        fn new(count: usize) -> (Self, Rc<Many>) {
            let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
            let now = Rc::new(Cell::new(Duration::ZERO));
            slint::platform::set_platform(Box::new(Still {
                window: window.clone(),
                now: now.clone(),
            }))
            .expect("no other platform yet");
            let folders = crate::Folders::new().unwrap();
            porcelain_kit::connect!(&folders);
            let said = Rc::new(std::cell::RefCell::new(Vec::new()));
            folders.on_say({
                let said = said.clone();
                move |what| said.borrow_mut().push(what.to_string())
            });
            let many = Rc::new(Many {
                count,
                asked: Cell::new(0),
                news: slint::ModelNotify::default(),
            });
            folders.set_many(many.clone().into());
            let shelf = |names: &[&str], start| crate::Shelf {
                files: Rc::new(slint::VecModel::from_iter(names.iter().map(|n| {
                    crate::File {
                        name: (*n).into(),
                        // Names in capitals are folders.
                        folder: n.chars().all(char::is_uppercase),
                        ..Default::default()
                    }
                })))
                .into(),
                start,
            };
            folders.set_shelves(slint::ModelRc::from([
                shelf(&["A", "B", "c"], 1),
                shelf(&["D", "e", "f"], -1),
                shelf(&["g"], -1),
            ]));
            folders.show().unwrap();
            window.set_size(PhysicalSize::new(960, 600));
            window.dispatch_event(WindowEvent::WindowActiveChanged(true));
            let test = Self {
                folders,
                window,
                now,
                said,
            };
            test.settle();
            (test, many)
        }

        fn settle(&self) {
            for _ in 0..4 {
                self.now.set(self.now.get() + Duration::from_millis(400));
                slint::platform::update_timers_and_animations();
                let mut pixels = vec![PremultipliedRgbaColor::default(); 960 * 600];
                self.window.draw_if_needed(|renderer| {
                    renderer.render(&mut pixels, 960);
                });
            }
        }

        /// As little as a program does before it hears the next key.
        fn turn(&self) {
            slint::platform::update_timers_and_animations();
            self.window.draw_if_needed(|renderer| {
                renderer.render(&mut vec![PremultipliedRgbaColor::default(); 960 * 600], 960);
            });
            slint::platform::update_timers_and_animations();
        }

        fn key(&self, key: Key, down: bool) {
            let text = slint::SharedString::from(key);
            self.window.dispatch_event(if down {
                WindowEvent::KeyPressed { text }
            } else {
                WindowEvent::KeyReleased { text }
            });
        }

        fn press(&self, key: Key) {
            self.key(key, true);
            self.key(key, false);
            self.settle();
        }

        fn mouse(&self, (x, y): (f32, f32), pressed: Option<bool>) {
            let position = LogicalPosition::new(x, y);
            let button = PointerEventButton::Left;
            self.window.dispatch_event(match pressed {
                None => WindowEvent::PointerMoved { position },
                Some(true) => WindowEvent::PointerPressed { position, button },
                Some(false) => WindowEvent::PointerReleased { position, button },
            });
            self.settle();
        }

        /// What was said since the last time.
        fn said(&self) -> String {
            self.said.take().join(", ")
        }

        fn drag(&self, from: (f32, f32), to: (f32, f32)) -> String {
            self.mouse(from, None);
            self.mouse(from, Some(true));
            self.said();
            self.mouse((from.0 + 12., from.1), None);
            self.mouse(to, None);
            self.mouse(to, Some(false));
            self.said()
        }
    }

    /// A size that comes later moves nothing, a long name is all there, and in a low window
    /// everything can still be reached.
    #[test]
    fn a_preview_fills_in() {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        let now = Rc::new(Cell::new(Duration::ZERO));
        slint::platform::set_platform(Box::new(Still {
            window: window.clone(),
            now: now.clone(),
        }))
        .expect("no other platform yet");
        let known = crate::Known::new().unwrap();
        porcelain_kit::connect!(&known);
        known.show().unwrap();
        let draw = |tall: u32| {
            window.set_size(PhysicalSize::new(240, tall));
            let mut pixels = vec![PremultipliedRgbaColor::default(); 240 * tall as usize];
            for _ in 0..3 {
                now.set(now.get() + Duration::from_millis(400));
                slint::platform::update_timers_and_animations();
                window.request_redraw();
                window.draw_if_needed(|renderer| {
                    renderer.render(&mut pixels, 240);
                });
            }
            pixels
        };
        // Which rows have words or lines in them, but not the fact that is filled in.
        let rows = |pixels: &[PremultipliedRgbaColor]| -> Vec<bool> {
            pixels
                .chunks(240)
                .map(|row| row[..100].iter().any(|pixel| pixel.alpha > 60))
                .collect()
        };
        let press = |y: f32| {
            let position = LogicalPosition::new(45., y);
            let button = PointerEventButton::Left;
            window.dispatch_event(WindowEvent::PointerMoved { position });
            window.dispatch_event(WindowEvent::PointerPressed { position, button });
            window.dispatch_event(WindowEvent::PointerReleased { position, button });
        };
        let before = draw(600);
        known.set_knows(true);
        let after = draw(600);
        let differs = before.iter().zip(&after).any(|(a, b)| a.alpha != b.alpha);
        assert!(differs, "the size is there");
        assert_eq!(rows(&before), rows(&after), "nothing moved");
        // The button is the last thing in it.
        let end = rows(&after).iter().rposition(|there| *there).unwrap();
        press(end as f32 - 12.);
        assert_eq!(known.get_acted(), 1);
        // A shorter name takes less room.
        known.set_of("Norway".into());
        let short = rows(&draw(600)).iter().rposition(|there| *there).unwrap();
        assert!(short + 40 < end, "{short} and {end}");
        // A low window: it scrolls, and another file starts at the top again.
        draw(200);
        window.dispatch_event(WindowEvent::PointerScrolled {
            position: LogicalPosition::new(120., 100.),
            delta_x: 0.,
            delta_y: -900.,
        });
        let low = rows(&draw(200)).iter().rposition(|there| *there).unwrap();
        press(low as f32 - 12.);
        assert_eq!(known.get_acted(), 2);
        assert!(known.get_at() < 0.);
        known.set_of("Sweden".into());
        draw(200);
        assert_eq!(known.get_at(), 0.);
        // What is in an archive takes the rest of the height.
        known.set_inside(slint::ModelRc::from([crate::TreeItem {
            text: "Prints".into(),
            ..Default::default()
        }]));
        let full = rows(&draw(600));
        assert!(full[short + 18..].iter().any(|there| *there), "the tree");
        assert_eq!(known.get_at(), 0.);
    }

    /// A question with its own content: who has the keyboard, what Tab, Enter and Escape do, and
    /// what happens when it is taken back.
    #[test]
    fn a_question_with_more_in_it() {
        use slint::Global as _;
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        let now = Rc::new(Cell::new(Duration::ZERO));
        slint::platform::set_platform(Box::new(Still {
            window: window.clone(),
            now: now.clone(),
        }))
        .expect("no other platform yet");
        let asks = crate::Formats::new().unwrap();
        porcelain_kit::connect!(&asks);
        asks.show().unwrap();
        window.set_size(PhysicalSize::new(480, 400));
        window.dispatch_event(WindowEvent::WindowActiveChanged(true));
        let wait = |ms: u64| {
            now.set(now.get() + Duration::from_millis(ms));
            slint::platform::update_timers_and_animations();
            let mut pixels = vec![PremultipliedRgbaColor::default(); 480 * 400];
            window.draw_if_needed(|renderer| {
                renderer.render(&mut pixels, 480);
            });
        };
        let press = |text: slint::SharedString| {
            window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
            window.dispatch_event(WindowEvent::KeyReleased { text });
            wait(0);
        };
        let letter = |text: &str| press(text.into());
        let key = |key: Key| press(key.into());
        let both = || (asks.get_text().to_string(), asks.get_name().to_string());
        let clear = || {
            asks.set_text("".into());
            asks.set_name("".into());
        };
        wait(400);
        asks.invoke_begin();
        // Taken back from outside, at once and later: no answer, and the keyboard is back.
        for ms in [0, 300] {
            clear();
            asks.set_open(true);
            wait(ms);
            letter("a");
            assert_eq!(both(), ("".into(), "a".into()), "it has the keyboard");
            asks.set_open(false);
            wait(ms);
            letter("b");
            assert_eq!(both(), ("b".into(), "a".into()), "it gave it back");
            assert_eq!(asks.get_answers(), 0);
        }
        // Tab: the switch, Cancel, Format, and the field again. Backwards the same.
        clear();
        asks.set_open(true);
        wait(300);
        for way in [Key::Tab, Key::Backtab] {
            for round in ["x", "y", "z"] {
                for _ in 0..4 {
                    key(way);
                }
                // Empty first: on Linux, Tab selects what is in a field, on a Mac it doesn't.
                asks.set_name("".into());
                letter(round);
                assert_eq!(both(), ("".into(), round.into()));
            }
        }
        key(Key::Tab);
        key(Key::Space);
        assert!(asks.get_on(), "Tab went to the switch");
        key(Key::Backtab);
        // A button that is off is skipped.
        asks.set_off(true);
        wait(0);
        clear();
        for _ in 0..3 {
            key(Key::Tab);
        }
        letter("y");
        assert_eq!(asks.get_name(), "y");
        asks.set_off(false);
        // Enter doesn't press what can't be undone.
        key(Key::Return);
        assert!(asks.get_open() && asks.get_answers() == 0);
        // Nor the main button while it is off.
        asks.set_main(true);
        asks.set_off(true);
        key(Key::Return);
        assert!(asks.get_open() && asks.get_answers() == 0);
        asks.set_off(false);
        key(Key::Return);
        assert_eq!((asks.get_open(), asks.get_answer()), (false, 1));
        // The Enter that opens it doesn't answer it, also right after one that did.
        clear();
        key(Key::Return);
        assert!(asks.get_open() && asks.get_answers() == 1);
        wait(300);
        assert!(asks.get_open() && asks.get_answers() == 1);
        key(Key::Escape);
        assert_eq!((asks.get_open(), asks.get_answer()), (false, -1));
        letter("c");
        assert_eq!(both(), ("c".into(), "".into()));
        // Asked again as soon as it was answered.
        asks.set_again(true);
        asks.set_open(true);
        wait(300);
        key(Key::Escape);
        assert!(asks.get_open());
        letter("d");
        assert_eq!(both(), ("c".into(), "d".into()));
        // A menu that was opened from it goes with it.
        asks.invoke_open_menu();
        wait(0);
        asks.set_open(false);
        wait(0);
        assert!(!asks.get_menu_open());
        letter("e");
        assert_eq!(both(), ("ce".into(), "d".into()));
        // One of `Dialogs` that comes while it goes away stays, and has the keyboard.
        asks.set_open(true);
        wait(300);
        asks.set_open(false);
        asks.invoke_ask();
        wait(0);
        letter("f");
        assert!(asks.get_asking());
        assert_eq!(asks.get_words(), "f");
        // Tab stays in that one too.
        for _ in 0..3 {
            key(Key::Tab);
        }
        letter("g");
        assert!(asks.get_words().ends_with('g'));
        key(Key::Return);
        assert!(!asks.get_asking());
        assert_eq!(crate::Dialogs::get(&asks).get_answer(), 1);
        letter("h");
        assert_eq!(both(), ("ceh".into(), "d".into()));
    }

    /// A text that is longer than its field stays inside it, and doesn't make the field wider.
    #[test]
    fn a_long_text_stays_in_its_field() {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Still {
            window: window.clone(),
            now: Rc::default(),
        }))
        .expect("no other platform yet");
        let typed = crate::Typed::new().unwrap();
        porcelain_kit::connect!(&typed);
        typed.show().unwrap();
        window.set_size(PhysicalSize::new(480, 200));
        let draw = |text: &str| {
            typed.set_text(text.into());
            slint::platform::update_timers_and_animations();
            let mut pixels = vec![PremultipliedRgbaColor::default(); 480 * 200];
            window.request_redraw();
            window.draw_if_needed(|renderer| {
                renderer.render(&mut pixels, 480);
            });
            pixels
                .iter()
                .map(|p| (p.red, p.green, p.blue))
                .collect::<Vec<_>>()
        };
        let long = "a name that is far too long for a field of this width ".repeat(4);
        for (clears, note) in [(false, ""), (true, ""), (false, "GB")] {
            typed.set_clears(clears);
            typed.set_note(note.into());
            let (short, shared) = (draw("a"), typed.get_shared());
            let full = draw(&long);
            let differ = |from: usize, to: usize| {
                (0..130 * 480)
                    .filter(|i| (from..to).contains(&(i % 480)) && short[*i] != full[*i])
                    .count()
            };
            assert!(differ(20, 220) > 0, "the text is there");
            assert_eq!(differ(222, 480), 0, "nothing beside the field");
            assert_eq!(typed.get_shared(), shared, "the field is as wide as before");
        }
    }

    /// Rows of a card: keys, clicks, and rows that come and go.
    #[test]
    fn one_of_a_few_rows() {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Still {
            window: window.clone(),
            now: Rc::new(Cell::new(Duration::ZERO)),
        }))
        .expect("no other platform yet");
        let test = crate::Partitions::new().unwrap();
        porcelain_kit::connect!(&test);
        let row = |name: &str| crate::CardPick {
            text: name.into(),
            under: "exFAT".into(),
            value: "20 GB".into(),
            ..Default::default()
        };
        let rows = Rc::new(slint::VecModel::from_iter(["a", "b", "c", "d"].map(row)));
        test.set_items(rows.clone().into());
        test.show().unwrap();
        window.set_size(PhysicalSize::new(480, 400));
        window.dispatch_event(WindowEvent::WindowActiveChanged(true));
        let draw = || {
            slint::platform::update_timers_and_animations();
            let mut pixels = vec![PremultipliedRgbaColor::default(); 480 * 400];
            window.draw_if_needed(|renderer| {
                renderer.render(&mut pixels, 480);
            });
        };
        let press = |key: Key| {
            let text = slint::SharedString::from(key);
            window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
            window.dispatch_event(WindowEvent::KeyReleased { text });
            draw();
            test.get_current()
        };
        let click = |y: f32| {
            let (position, button) = (LogicalPosition::new(200., y), PointerEventButton::Left);
            window.dispatch_event(WindowEvent::PointerMoved { position });
            window.dispatch_event(WindowEvent::PointerPressed { position, button });
            window.dispatch_event(WindowEvent::PointerReleased { position, button });
            draw();
            test.get_current()
        };
        draw();
        press(Key::Tab);
        for (key, want) in [
            (Key::DownArrow, 0),
            (Key::UpArrow, 0),
            (Key::DownArrow, 1),
            (Key::End, 3),
            (Key::DownArrow, 3),
            (Key::UpArrow, 2),
            (Key::Home, 0),
        ] {
            assert_eq!(press(key), want);
        }
        assert_eq!(test.get_picks(), 5);
        // Every row is as high as one with a line under its name; the keyboard is where the click was.
        assert_eq!(click(2.5 * 60.), 2);
        assert_eq!(press(Key::DownArrow), 3);
        // The last two go away: what was chosen is gone, and the arrows start from the end.
        rows.remove(3);
        rows.remove(2);
        draw();
        assert_eq!(press(Key::UpArrow), 1);
        rows.set_vec(vec![]);
        draw();
        assert_eq!(press(Key::UpArrow), 1, "nothing to choose");
        rows.push(row("e"));
        draw();
        assert_eq!(click(20.), 0);
    }

    /// The same under icons, where names take two lines: only what can be seen is asked for and
    /// measured.
    #[test]
    fn a_hundred_thousand_icons() {
        const COUNT: usize = 100_000;
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Still {
            window: window.clone(),
            now: Rc::new(Cell::new(Duration::ZERO)),
        }))
        .expect("no other platform yet");
        let shelf = crate::IconShelf::new().unwrap();
        porcelain_kit::connect!(&shelf);
        let many = Rc::new(Many {
            count: COUNT,
            asked: Cell::new(0),
            news: slint::ModelNotify::default(),
        });
        shelf.set_files(many.clone().into());
        shelf.show().unwrap();
        window.set_size(PhysicalSize::new(960, 600));
        let settle = || {
            let mut pixels = vec![PremultipliedRgbaColor::default(); 960 * 600];
            slint::platform::update_timers_and_animations();
            window.request_redraw();
            window.draw_if_needed(|renderer| {
                renderer.render(&mut pixels, 960);
            });
            many.asked.take()
        };
        let first = settle();
        assert!(first < 1000, "opening: {first}");
        for at in [-1000., -1040., -1_100_000., 0.] {
            shelf.set_at(at);
            let asked = settle();
            assert!(asked < 1000, "{at}: {asked}");
        }
    }

    /// Names with the fonts they are drawn in: every line fits, so Slint never cuts the ending off,
    /// and what is left are whole letters from the start and the end.
    #[test]
    fn long_names_keep_their_ending() {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Still {
            window: window.clone(),
            now: Rc::new(Cell::new(Duration::ZERO)),
        }))
        .expect("no other platform yet");
        let named = crate::Named::new().unwrap();
        porcelain_kit::connect!(&named);
        let family = "👨‍👩‍👧‍👦";
        let families = family.repeat(12) + ".jpg";
        let names = [
            ("Norway", ""),
            ("Holiday in Norway with the whole family 2026", "26"),
            ("Screenshot 2026-12-24 at 18.05.12.png", ".png"),
            (
                "Soundtrack_final_version_2_really_the_last_one.flac",
                ".flac",
            ),
            ("Donaudampfschifffahrtsgesellschaftskapitän.odt", ".odt"),
            ("backup-of-everything-2026-12-24.tar.gz", ".tar.gz"),
            ("WWWWWWWWWWWWWWWWWWWWWWWWWWWWWW.WWWW", ".WWWW"),
            (
                "日本の写真とても長い名前のファイルです二〇二六年.png",
                ".png",
            ),
            ("صورة من رحلتنا الطويلة إلى النرويج.jpg", ".jpg"),
            ("รูปถ่ายวันหยุดของครอบครัวที่นอร์เวย์.jpg", ".jpg"),
            // An accent that is a character of its own.
            (
                "Re\u{301}sume\u{301} re\u{301}sume\u{301} re\u{301}sume\u{301} re\u{301}.pdf",
                ".pdf",
            ),
            (families.as_str(), ".jpg"),
            ("two\nlines\tin the name of a file.txt", ".txt"),
        ];
        for size in [12., 14.] {
            named.set_size(size);
            for lines in [1, 2] {
                named.set_lines(lines);
                for (name, ending) in names {
                    named.set_name(name.into());
                    for room in (72..300).step_by(7) {
                        named.set_room(room as f32);
                        let fitted = named.get_fitted();
                        let what = format!("{size} px, {room} wide: {fitted:?}");
                        assert!(named.get_drawn() <= room as f32 + 0.01, "{what}");
                        assert!(fitted.lines().count() <= lines as usize, "{what}");
                        assert!(fitted.ends_with(ending), "{what}");
                        assert!(size > 12. || named.get_flat(), "too tall: {what}");
                        // An accent never comes first in a line.
                        for line in fitted.split(['\n', '…']) {
                            assert!(!line.starts_with(['\u{301}', '\u{200d}']), "{what}");
                        }
                        if name == families {
                            let left = fitted.replace(family, "").replace(['\n', '…'], "");
                            assert_eq!(left, ".jpg", "{what}");
                        }
                    }
                }
            }
        }
    }

    /// The button at the end of a sidebar's row works by itself, by mouse and by keyboard, and
    /// nothing moves when it is at work.
    #[test]
    fn a_stick_can_be_let_go() {
        use slint::Model as _;
        const SIDE: usize = 240;
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        let now = Rc::new(Cell::new(Duration::ZERO));
        slint::platform::set_platform(Box::new(Still {
            window: window.clone(),
            now: now.clone(),
        }))
        .expect("no other platform yet");
        let sticks = crate::Sticks::new().unwrap();
        porcelain_kit::connect!(&sticks);
        let said = Rc::new(std::cell::RefCell::new(Vec::new()));
        sticks.on_say({
            let said = said.clone();
            move |what| said.borrow_mut().push(what.to_string())
        });
        let place = |text: &str, action: &str| crate::Choice {
            icon: "folder".into(),
            text: text.into(),
            action: action.into(),
            action_name: "Eject".into(),
            ..Default::default()
        };
        let places = Rc::new(slint::VecModel::from_iter([
            place("Home", ""),
            place("Music", ""),
            place("Stick", "eject"),
        ]));
        sticks.set_places(places.clone().into());
        sticks.show().unwrap();
        window.set_size(PhysicalSize::new(SIDE as u32, SIDE as u32));
        window.dispatch_event(WindowEvent::WindowActiveChanged(true));
        let settle = || {
            let mut pixels = vec![PremultipliedRgbaColor::default(); SIDE * SIDE];
            for _ in 0..3 {
                now.set(now.get() + Duration::from_millis(400));
                slint::platform::update_timers_and_animations();
                window.request_redraw();
                window.draw_if_needed(|renderer| {
                    renderer.render(&mut pixels, SIDE);
                });
            }
            Shot { pixels, side: SIDE }
        };
        settle();
        let click = |(x, y): (f32, f32), button| {
            let position = LogicalPosition::new(x, y);
            window.dispatch_event(WindowEvent::PointerMoved { position });
            window.dispatch_event(WindowEvent::PointerPressed { position, button });
            window.dispatch_event(WindowEvent::PointerReleased { position, button });
            settle();
            said.take().join(", ")
        };
        let press = |key: Key| {
            let text = slint::SharedString::from(key);
            window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
            window.dispatch_event(WindowEvent::KeyReleased { text });
            settle();
            said.take().join(", ")
        };
        // Rows are 33 px tall, with 3 px between them.
        let row = |i: usize| 36. * i as f32 + 16.;
        let end = 161.;
        let left = PointerEventButton::Left;
        assert_eq!(click((60., row(1)), left), "pick 1");
        assert_eq!(click((end, row(2)), left), "act 2");
        assert_eq!(sticks.get_current(), 1, "the row isn't picked");
        assert_eq!(click((end, row(0)), left), "pick 0", "it has no button");
        assert_eq!(
            click((60., row(2)), PointerEventButton::Right),
            "menu 2 60 88"
        );
        assert_eq!(sticks.get_current(), 0, "nor by a right click");
        // With the keyboard, which is back with the rows after it.
        sticks.invoke_enter();
        press(Key::Tab);
        assert_eq!(press(Key::Space), "act 2");
        assert_eq!(press(Key::DownArrow), "pick 1");

        // At work: no button, and all in front of it stays where it was.
        window.dispatch_event(WindowEvent::PointerExited);
        let before = settle();
        let change = |change: fn(&mut crate::Choice)| {
            let mut stick = places.row_data(2).unwrap();
            change(&mut stick);
            places.set_row_data(2, stick);
            settle()
        };
        let waits = change(|stick| stick.waits = true);
        let changed = waits.find((0, 0), SIDE, |x, y| waits.at(x, y) != before.at(x, y));
        assert!(changed[0] >= 146 && changed[2] < 180, "{changed:?}");
        assert_eq!(click((end, row(2)), left), "pick 2", "the button is gone");
        // A name that is too long ends before the button.
        click((60., row(0)), left);
        window.dispatch_event(WindowEvent::PointerExited);
        let short = change(|stick| stick.waits = false);
        let long = change(|stick| stick.text = "The stick with all of our holiday photos".into());
        let changed = long.find((0, 0), SIDE, |x, y| long.at(x, y) != short.at(x, y));
        assert!(changed[2] < 146, "{changed:?}");
    }

    /// What opens over a window has the keyboard at once, and gives it back when it closes.
    #[test]
    fn the_keyboard_comes_back() {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        let now = Rc::new(Cell::new(Duration::ZERO));
        slint::platform::set_platform(Box::new(Still {
            window: window.clone(),
            now: now.clone(),
        }))
        .expect("no other platform yet");
        let asks = crate::Asks::new().unwrap();
        porcelain_kit::connect!(&asks);
        asks.show().unwrap();
        window.set_size(PhysicalSize::new(480, 400));
        window.dispatch_event(WindowEvent::WindowActiveChanged(true));
        let wait = |ms: u64| {
            now.set(now.get() + Duration::from_millis(ms));
            slint::platform::update_timers_and_animations();
            let mut pixels = vec![PremultipliedRgbaColor::default(); 480 * 400];
            window.draw_if_needed(|renderer| {
                renderer.render(&mut pixels, 480);
            });
        };
        let press = |text: slint::SharedString| {
            window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
            window.dispatch_event(WindowEvent::KeyReleased { text });
            wait(0);
        };
        let letter = |text: &str| press(text.into());
        let key = |key: Key| press(key.into());
        wait(400);
        asks.invoke_begin();
        letter("a");
        assert_eq!(asks.get_text(), "a");
        // A question with a field, typed in at once and after it has faded in.
        for (ms, all) in [(0, "ab"), (300, "abb")] {
            asks.invoke_ask("Name".into());
            wait(ms);
            letter("x");
            assert_eq!(asks.get_words(), "x", "after {ms} ms");
            key(Key::Escape);
            assert!(!asks.get_asking(), "after {ms} ms");
            letter("b");
            assert_eq!(asks.get_text(), all);
            wait(400);
        }
        // Everything else that opens, closed at once and later.
        type Open = fn(&crate::Asks);
        type Is = fn(&crate::Asks) -> bool;
        let all: [(&str, Open, Is); 4] = [
            (
                "question",
                |w| w.invoke_ask("".into()),
                crate::Asks::get_asking,
            ),
            (
                "menu",
                crate::Asks::invoke_open_menu,
                crate::Asks::get_menu_open,
            ),
            (
                "popover",
                crate::Asks::invoke_open_popover,
                crate::Asks::get_over_open,
            ),
            (
                "date",
                crate::Asks::invoke_open_date,
                crate::Asks::get_date_open,
            ),
        ];
        for (name, open, is_open) in all {
            for ms in [0, 300] {
                asks.set_text("".into());
                open(&asks);
                wait(ms);
                assert!(is_open(&asks), "{name}");
                letter("x");
                assert_eq!(asks.get_text(), "", "{name} has the keyboard");
                key(Key::Escape);
                assert!(!is_open(&asks), "{name}");
                letter("c");
                assert_eq!(asks.get_text(), "c", "{name} gave it back");
                wait(400);
            }
        }
        // The calendar moves with the arrows.
        asks.invoke_open_date();
        wait(0);
        key(Key::RightArrow);
        assert_eq!(asks.get_shown_day().day, 13);
        key(Key::Return);
        assert!(!asks.get_date_open());
        // A menu over a question: one after the other.
        asks.invoke_ask("Name".into());
        wait(0);
        asks.invoke_open_menu();
        wait(0);
        key(Key::Escape);
        assert!(asks.get_asking() && !asks.get_menu_open());
        letter("y");
        assert_eq!(asks.get_words(), "y");
        key(Key::Escape);
        letter("d");
        assert_eq!(asks.get_text(), "cd");
        // An app that moves the keyboard when it hears the answer has the last word.
        use slint::Global as _;
        crate::Dialogs::get(&asks).on_answered({
            let asks = asks.as_weak();
            move |_, _, _| asks.unwrap().invoke_move_on()
        });
        asks.invoke_ask("Name".into());
        wait(0);
        key(Key::Return);
        letter("e");
        assert_eq!(
            (asks.get_text(), asks.get_other()),
            ("cd".into(), "e".into())
        );
        // What had the keyboard is gone: nobody gets the letters.
        asks.invoke_begin();
        asks.invoke_open_menu();
        wait(0);
        asks.set_there(false);
        key(Key::Escape);
        letter("f");
        assert_eq!(
            (asks.get_text(), asks.get_other()),
            ("cd".into(), "e".into())
        );
    }

    /// Only the files that can be seen are looked at, wherever the list is scrolled to; and the
    /// keyboard scrolls no further than it has to.
    #[test]
    fn a_hundred_thousand_files() {
        const COUNT: usize = 100_000;
        let (test, many) = FolderTest::new(COUNT);
        // About eight rows fit, and each may be asked for a few times.
        assert!(many.asked.take() < 500, "opening");
        test.folders.invoke_enter_list();
        test.settle();
        assert_eq!(test.folders.get_current(), 0);
        test.press(Key::End);
        assert_eq!(test.folders.get_current(), COUNT as i32 - 1);
        assert!(many.asked.take() < 500, "going to the end");
        let end = test.folders.get_scrolled();
        assert!(end < -33. * (COUNT as f32 - 12.), "it is at the end: {end}");
        test.press(Key::UpArrow);
        assert_eq!(test.folders.get_scrolled(), end, "that one was in view");
        test.press(Key::PageUp);
        test.press(Key::PageUp);
        let up = test.folders.get_scrolled();
        assert!(up > end && up < end + 33. * 20., "two pages up: {up}");
        test.press(Key::Home);
        assert_eq!(test.folders.get_scrolled(), 0.);
        // Other files come in: it starts where the app says, and that can be seen.
        test.folders.set_start(500);
        let other = Rc::new(Many {
            count: 1000,
            asked: Cell::new(0),
            news: slint::ModelNotify::default(),
        });
        test.folders.set_many(other.into());
        test.settle();
        assert_eq!(test.folders.get_current(), 500);
        let at = -test.folders.get_scrolled();
        assert!(at < 33. * 500. && at > 33. * 485., "it shows 500: {at}");
        // Headings: a click sorts, a second one turns it around.
        let head = (900., 316.);
        for want in ["sort 2", "sort 2 down"] {
            test.mouse(head, Some(true));
            test.mouse(head, Some(false));
            assert_eq!(test.said(), want);
        }
    }

    /// The keyboard goes to the columns without choosing anything, and stays with them when they
    /// are replaced. The one it is in can always be seen.
    #[test]
    fn columns_hold_the_keyboard() {
        use slint::Model as _;
        let (test, _) = FolderTest::new(3);
        let all = test.folders.get_shelves();
        let some = |which: &[usize]| {
            slint::ModelRc::from(Rc::new(slint::VecModel::from_iter(
                which.iter().map(|i| all.row_data(*i).unwrap()),
            )))
        };
        // The first column starts at its second file.
        test.folders.invoke_hold_columns();
        test.settle();
        assert_eq!(test.said(), "", "nothing chosen");
        test.press(Key::DownArrow);
        assert_eq!(test.said(), "click 0 2");
        // Replaced in the same turn, from the list below: before or after asking for the keyboard.
        for before in [true, false] {
            test.folders.invoke_enter_list();
            test.settle();
            test.said();
            if before {
                test.folders.invoke_hold_columns();
            }
            test.folders.set_shelves(some(&[1, 2]));
            test.folders.invoke_go_to(0);
            if !before {
                test.folders.invoke_hold_columns();
            }
            test.turn();
            assert_eq!(test.said(), "", "nothing chosen, before: {before}");
            test.press(Key::DownArrow);
            assert_eq!(test.said(), "click 0 0", "before: {before}");
        }
        // Replaced while it is in one of them, it is in the new one.
        test.press(Key::RightArrow);
        assert_eq!(test.said(), "click 1 0");
        test.folders.set_shelves(some(&[0, 1, 2]));
        test.settle();
        assert_eq!(test.said(), "");
        test.press(Key::DownArrow);
        assert_eq!(test.said(), "click 1 0");
        // While another window is in front, too.
        test.window
            .dispatch_event(WindowEvent::WindowActiveChanged(false));
        test.folders.set_shelves(some(&[0, 1]));
        test.settle();
        test.window
            .dispatch_event(WindowEvent::WindowActiveChanged(true));
        test.settle();
        test.press(Key::DownArrow);
        assert_eq!(test.said(), "click 1 0");
        // But they never take it from something else.
        test.folders.invoke_enter_list();
        test.settle();
        let current = test.folders.get_current();
        test.folders.set_shelves(some(&[0, 1, 2]));
        test.settle();
        test.said();
        test.press(Key::DownArrow);
        assert_eq!(test.said(), "", "the list has it");
        assert_eq!(test.folders.get_current(), current + 1);

        // Three columns fit. With less room the last one, where the keyboard is, is whole.
        let taken = 960. - 120. - test.folders.get_panel() - 1.;
        assert!(taken >= 3. * 193., "{taken}");
        test.folders.invoke_go_to(2);
        test.folders.invoke_hold_columns();
        test.settle();
        let seen = |beside: f32| {
            test.folders.set_beside(beside);
            test.settle();
            let left = test.folders.get_columns_at() + 193. * test.folders.get_active() as f32;
            (left, left + 193., taken - beside)
        };
        assert_eq!(seen(0.).0, 386.);
        for beside in [240., 300., 100., 240.] {
            let (left, right, room) = seen(beside);
            assert!(left >= 0. && right <= room, "{left} to {right} in {room}");
        }
        // The first one comes back into view when the keyboard goes there.
        test.folders.invoke_go_to(0);
        test.folders.invoke_hold_columns();
        test.settle();
        assert_eq!(test.folders.get_columns_at(), 0.);
    }

    #[test]
    fn columns_and_dragging_between_things() {
        let (test, _) = FolderTest::new(3);
        // The keyboard: it starts at the folder that is open, and goes in and out.
        test.folders.invoke_enter_columns();
        test.settle();
        assert_eq!(test.said(), "click 0 1");
        test.press(Key::RightArrow);
        assert_eq!((test.folders.get_active(), &*test.said()), (1, "click 1 0"));
        test.press(Key::DownArrow);
        test.press(Key::LeftArrow);
        assert_eq!(test.folders.get_active(), 0);
        assert_eq!(test.said(), "click 1 1, click 0 1");
        test.press(Key::Return);
        assert_eq!(test.said(), "open 0 1");
        // Rows are 33 px tall and columns 192 px wide, the line between them 1 px.
        let row = |column: f32, row: f32| (120. + 193. * column + 60., 66. + 33. * row + 16.);
        let e = row(1., 1.);
        assert_eq!(
            test.drag(e, row(0., 0.)),
            "drop 0 0",
            "a folder further left"
        );
        assert_eq!(test.drag(e, row(0., 5.)), "drop 0 -1", "under its files");
        assert_eq!(test.drag(e, row(0., 2.)), "drop 0 -1", "on a file");
        assert_eq!(test.drag(e, row(2., 3.)), "drop 2 -1", "further right");
        assert_eq!(test.drag(e, row(1., 0.)), "drop 1 0", "a folder next to it");
        assert_eq!(test.drag(e, row(1., 5.)), "", "it is there already");
        assert_eq!(test.drag(e, (30., 15.)), "path 0");
        assert_eq!(test.drag(e, (90., 15.)), "", "the path says no");
        assert_eq!(test.drag(e, (60., 45.)), "tab 0");
        assert_eq!(test.drag(e, (60., 60. + 48.)), "side 1");
        assert_eq!(test.drag(e, (101., 60. + 48.)), "side 1", "on its button");
        assert_eq!(test.drag(e, (60., 60. + 10.)), "", "the sidebar says no");
        // With Ctrl it is a copy.
        test.key(Key::Control, true);
        assert_eq!(test.drag(e, row(0., 0.)), "drop 0 0 copy");
        test.key(Key::Control, false);
        // Its name goes along, and Escape lets go of it.
        test.mouse(e, Some(true));
        assert_eq!(test.said(), "click 1 1, grab 1 1");
        test.mouse((e.0 + 12., e.1), None);
        test.mouse(row(0., 0.), None);
        assert_eq!(test.folders.get_carried(), "e");
        test.press(Key::Escape);
        assert_eq!(test.folders.get_carried(), "");
        test.mouse(row(0., 0.), Some(false));
        assert_eq!(test.said(), "", "let go without moving on");
        // Used with the mouse, nothing keeps the keyboard's ring.
        test.press(Key::UpArrow);
        assert!(test.folders.get_rings());
        test.mouse(e, Some(true));
        test.mouse(e, Some(false));
        assert!(!test.folders.get_rings());
        // The next one works again, unless the app refuses.
        assert_eq!(test.drag(e, row(0., 0.)), "drop 0 0");
        test.folders.set_refuses(true);
        assert_eq!(test.drag(e, row(0., 0.)), "");
        // A box around two of them.
        assert!(test.drag(row(1., 4.), row(1., 1.)).ends_with("box 1 1 4"));
        // The column they came from can be gone once they are dropped, or even before.
        test.folders.set_refuses(false);
        let all = test.folders.get_shelves();
        let first = {
            use slint::Model as _;
            slint::ModelRc::from([all.row_data(0).unwrap()])
        };
        test.folders.on_say({
            let (folders, said, first) = (test.folders.as_weak(), test.said.clone(), first.clone());
            move |what| {
                if what.starts_with("drop") {
                    folders.unwrap().set_shelves(first.clone());
                }
                said.borrow_mut().push(what.to_string());
            }
        });
        for before in [false, true] {
            test.folders.set_shelves(all.clone());
            test.settle();
            test.mouse(e, Some(true));
            test.mouse((e.0 + 12., e.1), None);
            test.mouse(row(0., 0.), None);
            assert_eq!(test.folders.get_carried(), "e");
            test.said();
            if before {
                test.folders.set_shelves(first.clone());
                test.settle();
                test.mouse((90., 15.), None);
            }
            test.mouse(if before { (90., 15.) } else { row(0., 0.) }, Some(false));
            assert_eq!(test.said(), if before { "" } else { "drop 0 0" });
            test.mouse((700., 280.), None);
            assert_eq!(test.folders.get_carried(), "", "gone before: {before}");
        }
        // The line after a column can be taken from both of its sides.
        test.folders.set_shelves(all);
        test.settle();
        for side in [-4., 0.5, 4.] {
            let was = test.folders.get_columns_width();
            let line = 120. + 192. + side;
            test.drag((line, 200.), (line + 40., 200.));
            assert_eq!(test.folders.get_columns_width(), was + 40., "at {side}");
            test.drag((line + 40., 200.), (line, 200.));
        }
        // The line of a side on the right goes the other way.
        let was = test.folders.get_panel();
        let line = 960. - was - 0.5;
        test.drag((line, 200.), (line - 40., 200.));
        assert_eq!(test.folders.get_panel(), was + 40.);
    }
}
