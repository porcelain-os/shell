//! The volume, microphone and brightness keys. niri sends them here (its `shell-key` binds) and
//! the shell makes the change itself, so what the banner shows is what was set, also at 0% and
//! 100%, where nothing changes.

use std::time::{Duration, Instant};

use crate::banner::Content;
use crate::bar::backlight::Backlight;
use crate::bar::sound::{Command, Sound};
use crate::bar::view::sound_icon;
use porcelain_ui::paint::Icon;

/// How much one press changes the volume or the brightness.
const STEP: f64 = 0.1; // not a design value: a tenth, as these keys always did

/// Presses closer together than this go on from the last one's result. The real value arrives a
/// little later, so a held key would otherwise lose steps.
const STREAK: Duration = Duration::from_millis(500); // not a design value

#[derive(Default)]
pub struct Keys {
    volume: Option<(Sound, Instant)>,
    brightness: Option<(Backlight, f64, Instant)>,
}

fn recent<T: Copy>(last: Option<(T, Instant)>, now: Instant) -> Option<T> {
    last.filter(|(_, at)| now.duration_since(*at) < STREAK)
        .map(|(value, _)| value)
}

/// One press louder or quieter. Louder also turns the sound on.
fn louder(from: Sound, step: f64) -> Sound {
    Sound {
        volume: (from.volume + step).clamp(0., 1.),
        muted: from.muted && step < 0.,
    }
}

/// One press brighter or darker. The lowest brightness isn't quite 0, but counts as 0, so the
/// steps up are the steps down.
fn brighter(from: f64, step: f64) -> f64 {
    let from = if from <= STEP / 2. { 0. } else { from };
    (from + step).clamp(0., 1.)
}

fn sound_banner(sound: Sound) -> Content {
    Content::Level {
        icon: sound_icon(Some(sound)),
        level: if sound.muted { 0. } else { sound.volume },
    }
}

impl Keys {
    /// Does what the key called `name` does. Returns the banner to show for it: none without a
    /// sound output or a backlight, and the microphone's comes when it has changed.
    pub fn press(
        &mut self,
        name: &str,
        sound: Option<Sound>,
        send: impl Fn(Command),
    ) -> Option<Content> {
        let now = Instant::now();
        match name {
            "volume-up" | "volume-down" => {
                let from = recent(self.volume, now).or(sound)?;
                let step = if name == "volume-up" { STEP } else { -STEP };
                let to = louder(from, step);
                send(Command::SetVolume(to.volume));
                if from.muted && !to.muted {
                    send(Command::SetMuted(false));
                }
                self.volume = Some((to, now));
                Some(sound_banner(to))
            }
            "mute" => {
                let from = recent(self.volume, now).or(sound)?;
                let to = Sound {
                    muted: !from.muted,
                    ..from
                };
                send(Command::SetMuted(to.muted));
                self.volume = Some((to, now));
                Some(sound_banner(to))
            }
            "microphone-mute" => {
                send(Command::ToggleMicrophone);
                None
            }
            "brightness-up" | "brightness-down" => {
                let step = if name == "brightness-up" { STEP } else { -STEP };
                let (backlight, from) = match self.brightness.take() {
                    Some((backlight, last, at)) if now.duration_since(at) < STREAK => {
                        (backlight, last)
                    }
                    Some((backlight, ..)) => {
                        let from = backlight.read()?;
                        (backlight, from)
                    }
                    None => {
                        let backlight = Backlight::open()?;
                        let from = backlight.read()?;
                        (backlight, from)
                    }
                };
                let level = backlight.set(brighter(from, step));
                self.brightness = Some((backlight, level, now));
                Some(Content::Level {
                    icon: Icon::Sun,
                    level,
                })
            }
            other => {
                log::warn!("unknown key {other}");
                None
            }
        }
    }

    /// The banner is gone: lets go of the backlight (and the thread that sets it).
    pub fn rest(&mut self) {
        self.volume = None;
        self.brightness = None;
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    const HALF: Sound = Sound {
        volume: 0.5,
        muted: false,
    };

    fn press(keys: &mut Keys, name: &str, sound: Sound) -> (Option<Content>, Vec<Command>) {
        let sent = RefCell::new(Vec::new());
        let shown = keys.press(name, Some(sound), |c| sent.borrow_mut().push(c));
        (shown, sent.into_inner())
    }

    fn level(content: Option<Content>) -> (Icon, i32) {
        match content {
            Some(Content::Level { icon, level }) => (icon, (level * 100.).round() as i32),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_held_key_loses_no_steps() {
        // The sound server hasn't answered yet: it still says 50%.
        let mut keys = Keys::default();
        for expected in [60, 70, 80, 90, 100, 100] {
            let (shown, sent) = press(&mut keys, "volume-up", HALF);
            assert_eq!(level(shown), (Icon::Volume2, expected));
            let [Command::SetVolume(v)] = sent[..] else {
                panic!("{sent:?}");
            };
            assert_eq!((v * 100.).round() as i32, expected);
        }
    }

    /// The user's choice: a banner that stayed away at the end of the line would leave them
    /// wondering whether the key works.
    #[test]
    fn a_key_that_changes_nothing_still_shows_its_banner() {
        for (name, volume) in [("volume-up", 1.), ("volume-down", 0.)] {
            let sound = Sound {
                volume,
                muted: false,
            };
            let mut keys = Keys::default();
            // Held: a press every 40 ms or so, all from the same value.
            for _ in 0..5 {
                let (shown, _) = press(&mut keys, name, sound);
                assert_eq!(level(shown).1, (volume * 100.) as i32, "{name}, held");
            }
            // Pressed again later.
            keys.rest();
            let (shown, _) = press(&mut keys, name, sound);
            assert_eq!(level(shown).1, (volume * 100.) as i32, "{name}, again");
        }

        let root = std::env::temp_dir().join(format!("ends-{}", std::process::id()));
        std::fs::create_dir_all(root.join("panel")).unwrap();
        let write = |name: &str, value: &str| {
            std::fs::write(root.join("panel").join(name), value).unwrap();
        };
        write("type", "raw");
        write("max_brightness", "1000");
        // 1% is the lowest: at 0 the screen would be black.
        for (name, raw, percent) in [("brightness-up", "1000", 100), ("brightness-down", "10", 1)] {
            write("brightness", raw);
            let long_ago = Instant::now() - STREAK;
            let backlight = Backlight::open_in(&root).unwrap();
            let mut keys = Keys {
                brightness: Some((backlight, 0.5, long_ago)),
                ..Keys::default()
            };
            for _ in 0..5 {
                let (shown, _) = press(&mut keys, name, HALF);
                assert_eq!(level(shown), (Icon::Sun, percent), "{name}");
            }
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn after_a_pause_it_goes_on_from_the_real_volume() {
        let mut keys = Keys {
            volume: Some((HALF, Instant::now() - STREAK)),
            ..Keys::default()
        };
        let real = Sound {
            volume: 0.2,
            muted: false,
        };
        let (shown, _) = press(&mut keys, "volume-down", real);
        assert_eq!(level(shown), (Icon::Volume1, 10));
    }

    #[test]
    fn mute_shows_an_empty_line_and_louder_turns_the_sound_on() {
        let mut keys = Keys::default();
        let (shown, sent) = press(&mut keys, "mute", HALF);
        assert_eq!(level(shown), (Icon::VolumeX, 0));
        assert_eq!(sent, [Command::SetMuted(true)]);
        let (shown, _) = press(&mut keys, "volume-down", HALF);
        assert_eq!(level(shown), (Icon::VolumeX, 0), "quieter stays off");
        let (shown, sent) = press(&mut keys, "volume-up", HALF);
        assert_eq!(level(shown), (Icon::Volume2, 50));
        assert_eq!(sent[1], Command::SetMuted(false));
    }

    #[test]
    fn nothing_to_show_without_a_sound_output() {
        let mut keys = Keys::default();
        assert_eq!(keys.press("mute", None, |c| panic!("{c:?}")), None);
    }

    #[test]
    fn the_microphone_answers_later() {
        let (shown, sent) = press(&mut Keys::default(), "microphone-mute", HALF);
        assert_eq!((shown, sent), (None, vec![Command::ToggleMicrophone]));
    }

    #[test]
    fn brightness_goes_up_the_steps_it_came_down() {
        assert_eq!(brighter(0.1, -STEP), 0.);
        // The backlight's lowest, 1%.
        assert_eq!(brighter(0.01, STEP), 0.1);
        assert_eq!(brighter(0.95, STEP), 1.);
    }
}
