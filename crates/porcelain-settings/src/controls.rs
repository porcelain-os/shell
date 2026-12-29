//! What the sliders, switches and times of the pages are set to, and what that means in the
//! settings file.

use porcelain_kit::porcelain_theme::{Accent, swatch};
use porcelain_ui::config::{RightClick, Settings, TimeOfDay};

use crate::pages::{POINTER, REPEAT_SPEED, REPEAT_WAIT, STRENGTH, scroll_slider, scroll_value};

/// A mouse or a touchpad. Sliders go from 0 to 1.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Pointer {
    pub speed: f32,
    pub scroll_speed: f32,
    /// Against what's usual: for a mouse that is rolling down to go down the page, for a
    /// touchpad sliding up, as if the page were under the fingers.
    pub reversed: bool,
    pub left_handed: bool,
    /// Only a touchpad has these.
    pub tap: bool,
    /// A right click is a press with two fingers, not one in the corner.
    pub two_fingers: bool,
    pub ignore_while_typing: bool,
}

/// The colors that are offered for the accent. The first is Porcelain's own.
pub fn swatches() -> [(&'static str, Accent); 6] {
    [
        ("Porcelain", swatch::PORCELAIN),
        ("Rose", swatch::ROSE),
        ("Amber", swatch::AMBER),
        ("Sage", swatch::SAGE),
        ("Violet", swatch::VIOLET),
        ("Graphite", swatch::GRAPHITE),
    ]
    .map(|(name, color)| {
        let byte = |v: f32| (v * 255.).round() as u8;
        let (r, g, b) = (byte(color.r), byte(color.g), byte(color.b));
        (name, Accent { r, g, b })
    })
}

/// A color as it's mixed: the hue from 0 to 1, like the others.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Mix {
    pub hue: f32,
    pub saturation: f32,
    pub brightness: f32,
}

impl Mix {
    pub fn of(color: Accent) -> Self {
        let [r, g, b] = [color.r, color.g, color.b].map(f32::from);
        let (most, least) = (r.max(g).max(b), r.min(g).min(b));
        let range = most - least;
        let sixth = if range == 0. {
            0.
        } else if most == r {
            ((g - b) / range).rem_euclid(6.)
        } else if most == g {
            (b - r) / range + 2.
        } else {
            (r - g) / range + 4.
        };
        Self {
            hue: sixth / 6.,
            saturation: if most == 0. { 0. } else { range / most },
            brightness: most / 255.,
        }
    }

    pub fn color(self) -> Accent {
        let part = |n: f32| {
            let k = (n + self.hue * 6.).rem_euclid(6.);
            let down = self.saturation * k.min(4. - k).clamp(0., 1.);
            (self.brightness * (1. - down) * 255.).round() as u8
        };
        Accent {
            r: part(5.),
            g: part(3.),
            b: part(1.),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Controls {
    /// `None` is Porcelain's own.
    pub accent: Option<Accent>,
    pub mouse: Pointer,
    pub touchpad: Pointer,
    pub repeat_wait: f32,
    pub repeat_speed: f32,
    pub night: bool,
    pub night_start: TimeOfDay,
    pub night_end: TimeOfDay,
    pub night_strength: f32,
}

impl Default for Controls {
    fn default() -> Self {
        Self::of(&Settings::default())
    }
}

impl Controls {
    pub fn of(settings: &Settings) -> Self {
        let mouse = &settings.input.mouse;
        let touchpad = &settings.input.touchpad;
        let keyboard = &settings.input.keyboard;
        let night = &settings.night_light;
        Self {
            accent: settings.appearance.accent,
            mouse: Pointer {
                speed: POINTER.slider(mouse.speed),
                scroll_speed: scroll_slider(mouse.scroll_speed),
                reversed: mouse.natural_scroll,
                left_handed: mouse.left_handed,
                tap: false,
                two_fingers: false,
                ignore_while_typing: false,
            },
            touchpad: Pointer {
                speed: POINTER.slider(touchpad.speed),
                scroll_speed: scroll_slider(touchpad.scroll_speed),
                reversed: !touchpad.natural_scroll,
                left_handed: touchpad.left_handed,
                tap: touchpad.tap_to_click,
                two_fingers: touchpad.right_click == RightClick::TwoFingers,
                ignore_while_typing: touchpad.ignore_while_typing,
            },
            repeat_wait: REPEAT_WAIT.slider(keyboard.repeat_delay.into()),
            repeat_speed: REPEAT_SPEED.slider(keyboard.repeat_rate.into()),
            night: night.enabled,
            night_start: night.start,
            night_end: night.end,
            night_strength: STRENGTH.slider(night.strength.into()),
        }
    }

    /// Writes what is different from `before` into the settings. The rest stays as it is in the
    /// file, where numbers may be finer than a slider, or past its ends.
    pub fn apply(&self, before: &Self, settings: &mut Settings) {
        fn put<T: PartialEq, V>(now: &T, before: &T, to: &mut V, value: V) {
            if now != before {
                *to = value;
            }
        }
        put(
            &self.accent,
            &before.accent,
            &mut settings.appearance.accent,
            self.accent,
        );
        let input = &mut settings.input;
        let (now, was, to) = (&self.mouse, &before.mouse, &mut input.mouse);
        put(
            &now.speed,
            &was.speed,
            &mut to.speed,
            POINTER.value(now.speed),
        );
        put(
            &now.scroll_speed,
            &was.scroll_speed,
            &mut to.scroll_speed,
            scroll_value(now.scroll_speed),
        );
        put(
            &now.reversed,
            &was.reversed,
            &mut to.natural_scroll,
            now.reversed,
        );
        put(
            &now.left_handed,
            &was.left_handed,
            &mut to.left_handed,
            now.left_handed,
        );

        let (now, was, to) = (&self.touchpad, &before.touchpad, &mut input.touchpad);
        put(
            &now.speed,
            &was.speed,
            &mut to.speed,
            POINTER.value(now.speed),
        );
        put(
            &now.scroll_speed,
            &was.scroll_speed,
            &mut to.scroll_speed,
            scroll_value(now.scroll_speed),
        );
        put(
            &now.reversed,
            &was.reversed,
            &mut to.natural_scroll,
            !now.reversed,
        );
        put(
            &now.left_handed,
            &was.left_handed,
            &mut to.left_handed,
            now.left_handed,
        );
        put(&now.tap, &was.tap, &mut to.tap_to_click, now.tap);
        put(
            &now.two_fingers,
            &was.two_fingers,
            &mut to.right_click,
            if now.two_fingers {
                RightClick::TwoFingers
            } else {
                RightClick::Corner
            },
        );
        put(
            &now.ignore_while_typing,
            &was.ignore_while_typing,
            &mut to.ignore_while_typing,
            now.ignore_while_typing,
        );

        let (now, was, to) = (self, before, &mut input.keyboard);
        let wait = REPEAT_WAIT.value(now.repeat_wait).round() as u16;
        put(
            &now.repeat_wait,
            &was.repeat_wait,
            &mut to.repeat_delay,
            wait,
        );
        let speed = REPEAT_SPEED.value(now.repeat_speed).round() as u16;
        put(
            &now.repeat_speed,
            &was.repeat_speed,
            &mut to.repeat_rate,
            speed,
        );

        let to = &mut settings.night_light;
        put(&now.night, &was.night, &mut to.enabled, now.night);
        put(
            &now.night_start,
            &was.night_start,
            &mut to.start,
            now.night_start,
        );
        put(&now.night_end, &was.night_end, &mut to.end, now.night_end);
        let strength = STRENGTH.value(now.night_strength).round() as u8;
        put(
            &now.night_strength,
            &was.night_strength,
            &mut to.strength,
            strength,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_color_can_be_mixed() {
        let odd = [
            "#000000", "#FFFFFF", "#808080", "#FF0000", "#00FF7F", "#12AB9F", "#FE01FD",
        ];
        let odd = odd.map(|text| Accent::parse(text).unwrap());
        for color in odd.into_iter().chain(swatches().map(|(_, color)| color)) {
            assert_eq!(Mix::of(color).color(), color, "{color}");
        }
        assert_eq!(swatches()[0].1.to_string(), "#30525F");
        // Both ends of the line are red.
        let red = |hue| Mix {
            hue,
            saturation: 1.,
            brightness: 1.,
        };
        assert_eq!(red(0.).color(), red(1.).color());
    }

    /// What changes in the settings when one control does.
    fn changed(edit: impl FnOnce(&mut Controls)) -> Settings {
        let mut settings = Settings::default();
        let before = Controls::of(&settings);
        let mut now = before.clone();
        edit(&mut now);
        now.apply(&before, &mut settings);
        settings
    }

    #[test]
    fn each_control_changes_its_own_setting() {
        let usual = Settings::default();
        let check = |edit: fn(&mut Controls), expected: fn(&mut Settings)| {
            let mut settings = usual.clone();
            expected(&mut settings);
            assert_ne!(settings, usual);
            assert_eq!(changed(edit), settings);
        };
        check(|c| c.mouse.speed = 1., |s| s.input.mouse.speed = 1.);
        check(
            |c| c.mouse.scroll_speed = 0.,
            |s| s.input.mouse.scroll_speed = 0.25,
        );
        check(
            |c| c.mouse.reversed = true,
            |s| s.input.mouse.natural_scroll = true,
        );
        check(
            |c| c.mouse.left_handed = true,
            |s| s.input.mouse.left_handed = true,
        );
        check(
            |c| c.touchpad.speed = 0.25,
            |s| s.input.touchpad.speed = -0.5,
        );
        check(
            |c| c.touchpad.scroll_speed = 1.,
            |s| s.input.touchpad.scroll_speed = 4.,
        );
        check(
            |c| c.touchpad.reversed = true,
            |s| s.input.touchpad.natural_scroll = false,
        );
        check(
            |c| c.touchpad.left_handed = true,
            |s| s.input.touchpad.left_handed = true,
        );
        check(
            |c| c.touchpad.tap = false,
            |s| s.input.touchpad.tap_to_click = false,
        );
        check(
            |c| c.touchpad.two_fingers = true,
            |s| s.input.touchpad.right_click = RightClick::TwoFingers,
        );
        check(
            |c| c.touchpad.ignore_while_typing = false,
            |s| s.input.touchpad.ignore_while_typing = false,
        );
        check(
            |c| c.repeat_wait = 0.,
            |s| s.input.keyboard.repeat_delay = 200,
        );
        check(
            |c| c.repeat_speed = 1.,
            |s| s.input.keyboard.repeat_rate = 45,
        );
        check(|c| c.night = true, |s| s.night_light.enabled = true);
        check(
            |c| c.night_start = TimeOfDay::new(21, 30),
            |s| s.night_light.start = TimeOfDay::new(21, 30),
        );
        check(
            |c| c.night_end = TimeOfDay::new(6, 15),
            |s| s.night_light.end = TimeOfDay::new(6, 15),
        );
        check(|c| c.night_strength = 1., |s| s.night_light.strength = 100);
    }

    #[test]
    fn leaves_alone_what_was_written_by_hand() {
        let mut settings = Settings::default();
        settings.input.mouse.scroll_speed = 9.123;
        settings.input.keyboard.repeat_rate = 0;
        let before = Controls::of(&settings);
        let mut now = before.clone();
        now.mouse.left_handed = true;
        now.apply(&before, &mut settings);
        assert_eq!(settings.input.mouse.scroll_speed, 9.123);
        assert_eq!(settings.input.keyboard.repeat_rate, 0);
        assert!(settings.input.mouse.left_handed);
    }
}
