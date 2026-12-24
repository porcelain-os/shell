//! Night light: how warm the screens are at any moment. Everything follows from the time and the
//! settings, so it is right again after sleep, a new time zone or a restart, with nothing to
//! remember.

use std::time::Duration;

use porcelain_ui::config::{NightLight, TimeOfDay};

use crate::clock::Moment;

/// How long it takes to come on and to go away, in seconds: too slow to notice.
const FADE: Moment = 5 * 60;
/// How often it changes meanwhile. One step is a sixtieth of the way, less than the eye sees.
const STEP: Moment = 5;

/// Turning it on or off by hand, or changing its strength, takes a second from one end to the
/// other, in steps this far apart.
pub const QUICK_STEP: Duration = Duration::from_millis(33); // not a design value
const QUICK_STEPS: f64 = 30.; // not a design value

/// How long a newly chosen strength is shown outside the hours of the night.
pub const PREVIEW: Duration = Duration::from_secs(2); // not a design value

/// The color temperatures at no and at full strength, in kelvin. 6500 K is what screens are
/// made for.
const NEUTRAL: f64 = 6500.; // not a design value
const WARMEST: f64 = 2500.; // not a design value

/// What the schedule asks for at a moment.
#[derive(Debug, PartialEq)]
pub struct Plan {
    /// 0 (off) to 1 (the strength set).
    pub level: f64,
    /// When to look again; never if it's off.
    pub next: Option<Moment>,
}

/// `local` tells when the clock shows a time, some days after the day of a moment.
pub fn plan(
    now: Moment,
    light: &NightLight,
    local: impl Fn(Moment, i32, TimeOfDay) -> Moment,
) -> Plan {
    if !light.enabled || light.strength == 0 {
        return Plan {
            level: 0.,
            next: None,
        };
    }
    let mut level: f64 = 0.;
    let mut next: Option<Moment> = None;
    let mut wake = |at: Moment| {
        if at > now {
            next = Some(next.map_or(at, |next| next.min(at)));
        }
    };
    // Last night may still be on, and with a short day the one before may still be fading.
    for day in -2..=1 {
        let start = local(now, day, light.start);
        let mut end = local(now, day, light.end);
        if end <= start {
            end = local(now, day + 1, light.end);
        }
        let share = |seconds: Moment| (seconds as f64 / FADE as f64).clamp(0., 1.);
        let here = if now < start {
            0.
        } else if now < end {
            share(now - start)
        } else {
            (share(end - start) - share(now - end)).max(0.)
        };
        level = level.max(here);
        wake(start);
        wake(end);
        // Fading in or out.
        if (start..start + FADE).contains(&now) || (end..end + FADE).contains(&now) {
            wake(now + STEP);
        }
    }
    // The same start and end is all day: one night begins as the other ends.
    if light.start == light.end {
        level = 1.;
        next = None;
    }
    Plan { level, next }
}

/// Moves what the screens show towards what they should: at once where the difference is one
/// slow step, or else gradually.
pub fn approach(shown: f64, target: f64) -> f64 {
    let slow = 1.5 * STEP as f64 / FADE as f64;
    let away = target - shown;
    if away.abs() <= slow.max(1. / QUICK_STEPS) {
        target
    } else {
        shown + away.signum() / QUICK_STEPS
    }
}

/// How much of red, green and blue is left at a warmth of 0 to 1.
pub fn white(warmth: f64) -> [f64; 3] {
    // Even steps of 1 / temperature look even.
    let kelvin = 1. / (1. / NEUTRAL + (1. / WARMEST - 1. / NEUTRAL) * warmth.clamp(0., 1.));
    let (white, now) = (black_body(NEUTRAL), black_body(kelvin));
    [0, 1, 2].map(|i| (now[i] / white[i]).clamp(0., 1.))
}

/// The color of something glowing at a temperature up to 6600 K, 0 to 1: Tanner Helland's fit to
/// Mitchell Charity's black body table.
fn black_body(kelvin: f64) -> [f64; 3] {
    let hundreds = kelvin / 100.;
    let green = 99.470_802_586_1 * hundreds.ln() - 161.119_568_166_1;
    let blue = 138.517_731_223_1 * (hundreds - 10.).ln() - 305.044_792_730_7;
    [1., green / 255., blue / 255.]
}

/// The table a display looks colors up in: `size` steps from dark to bright, for red, then
/// green, then blue.
pub fn ramp(size: usize, white: [f64; 3]) -> Vec<u8> {
    let last = size.saturating_sub(1).max(1) as f64;
    white
        .iter()
        .flat_map(|channel| {
            (0..size).map(move |i| (i as f64 / last * channel * f64::from(u16::MAX)).round() as u16)
        })
        .flat_map(u16::to_ne_bytes)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: Moment = 24 * 3600;

    /// A clock without time zones or summer time.
    fn utc(moment: Moment, days: i32, time: TimeOfDay) -> Moment {
        (moment.div_euclid(DAY) + Moment::from(days)) * DAY
            + Moment::from(time.hour()) * 3600
            + Moment::from(time.minute()) * 60
    }

    fn at(hour: u16, minute: u16) -> Moment {
        utc(100 * DAY, 0, TimeOfDay::new(hour, minute))
    }

    fn night(start: (u16, u16), end: (u16, u16)) -> NightLight {
        NightLight {
            enabled: true,
            start: TimeOfDay::new(start.0, start.1),
            end: TimeOfDay::new(end.0, end.1),
            strength: 50,
        }
    }

    #[test]
    fn off_never_wakes() {
        let mut light = night((20, 0), (7, 0));
        light.enabled = false;
        let off = Plan {
            level: 0.,
            next: None,
        };
        assert_eq!(plan(at(22, 0), &light, utc), off);
        light.enabled = true;
        light.strength = 0;
        assert_eq!(plan(at(22, 0), &light, utc), off);
    }

    #[test]
    fn wakes_only_at_the_ends_and_while_fading() {
        let light = night((20, 0), (7, 0));
        let check = |now, level, next| {
            assert_eq!(
                plan(now, &light, utc),
                Plan {
                    level,
                    next: Some(next)
                },
                "{now}"
            );
        };
        // By day, until it starts.
        check(at(12, 0), 0., at(20, 0));
        // It comes on in small steps.
        check(at(20, 0), 0., at(20, 0) + STEP);
        check(at(20, 0) + FADE / 2, 0.5, at(20, 0) + FADE / 2 + STEP);
        check(at(20, 0) + FADE, 1., at(7, 0) + DAY);
        // On both sides of midnight.
        check(at(23, 0), 1., at(7, 0) + DAY);
        check(at(3, 0), 1., at(7, 0));
        // It goes away the same way.
        check(at(7, 0), 1., at(7, 0) + STEP);
        check(at(7, 0) + FADE / 2, 0.5, at(7, 0) + FADE / 2 + STEP);
        check(at(7, 0) + FADE, 0., at(20, 0));
    }

    #[test]
    fn a_window_within_one_day() {
        let light = night((13, 0), (14, 0));
        assert_eq!(plan(at(12, 0), &light, utc).level, 0.);
        assert_eq!(plan(at(13, 30), &light, utc).level, 1.);
        assert_eq!(plan(at(15, 0), &light, utc).level, 0.);
        assert_eq!(plan(at(15, 0), &light, utc).next, Some(at(13, 0) + DAY));
    }

    #[test]
    fn the_same_time_is_all_day() {
        let light = night((8, 0), (8, 0));
        for hour in [0, 8, 12, 23] {
            assert_eq!(
                plan(at(hour, 1), &light, utc),
                Plan {
                    level: 1.,
                    next: None
                }
            );
        }
    }

    #[test]
    fn a_window_shorter_than_the_fade_turns_back() {
        let light = night((13, 0), (13, 1));
        let top = plan(at(13, 1), &light, utc).level;
        assert!((top - 0.2).abs() < 1e-9);
        assert!(plan(at(13, 1) + 30, &light, utc).level < top);
        assert_eq!(plan(at(13, 3), &light, utc).level, 0.);
    }

    #[test]
    fn a_change_by_hand_takes_a_second() {
        let (mut shown, mut steps) = (0., 0);
        while shown != 1. {
            shown = approach(shown, 1.);
            steps += 1;
        }
        assert!((25..=31).contains(&steps), "{steps}");
        // A slow step needs no help.
        assert_eq!(approach(0.5, 0.5 + 1. / 60.), 0.5 + 1. / 60.);
    }

    #[test]
    fn warmer_takes_away_blue_most() {
        assert_eq!(white(0.), [1., 1., 1.]);
        let mut before = white(0.);
        for step in 1..=10 {
            let now = white(f64::from(step) / 10.);
            assert_eq!(now[0], 1.);
            assert!(now[1] < before[1] && now[2] < before[2] && now[2] < now[1]);
            before = now;
        }
        assert!(before[2] > 0.2, "{before:?}");
    }

    #[test]
    fn ramps_go_from_dark_to_the_white() {
        let ramp = ramp(256, [1., 0.5, 0.25]);
        assert_eq!(ramp.len(), 256 * 3 * 2);
        let value = |i: usize| u16::from_ne_bytes([ramp[2 * i], ramp[2 * i + 1]]);
        assert_eq!((value(0), value(255)), (0, u16::MAX));
        assert_eq!((value(256), value(511)), (0, 32768));
        assert_eq!((value(512), value(767)), (0, 16384));
    }
}
