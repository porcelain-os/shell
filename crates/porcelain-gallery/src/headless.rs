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
}
