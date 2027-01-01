//! The shell's own notifications.

use crate::bar::menu::duration;
use crate::bar::system::Battery;
use crate::notices::Incoming;

/// The battery is low from this many percent down, and again from the second.
const LOW: [f64; 2] = [10., 5.]; // not a design value

pub enum Change {
    Nothing,
    Low(Incoming),
    /// There's no need to worry anymore.
    Better,
}

/// How many of `LOW` a battery is at.
fn stage(battery: Option<Battery>) -> usize {
    match battery {
        Some(b) if !b.charging && !b.full => LOW.iter().filter(|low| b.percent <= **low).count(),
        _ => 0,
    }
}

pub fn battery(before: Option<Battery>, now: Option<Battery>) -> Change {
    let (was, is) = (stage(before), stage(now));
    match now {
        Some(now) if is > was => {
            let percent = format!("{:.0}% left", now.percent);
            Change::Low(Incoming {
                title: "Battery is low".into(),
                text: match now.seconds_left {
                    Some(seconds) => format!("{percent}, about {}", duration(seconds)),
                    None => percent,
                },
                urgent: true,
                ..Incoming::default()
            })
        }
        _ if is == 0 && was > 0 => Change::Better,
        _ => Change::Nothing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(percent: f64, charging: bool) -> Option<Battery> {
        Some(Battery {
            percent,
            charging,
            full: false,
            seconds_left: Some(900),
        })
    }

    fn text(before: Option<Battery>, now: Option<Battery>) -> Option<String> {
        match battery(before, now) {
            Change::Low(incoming) => Some(incoming.text),
            _ => None,
        }
    }

    #[test]
    fn a_low_battery_says_so_twice() {
        assert_eq!(
            text(at(11., false), at(10., false)).unwrap(),
            "10% left, about 15 min"
        );
        assert_eq!(text(at(10., false), at(9., false)), None);
        assert!(text(at(6., false), at(5., false)).is_some());
        // Started with an empty one, or unplugged.
        assert!(text(None, at(7., false)).is_some());
        assert!(text(at(7., true), at(7., false)).is_some());
        assert_eq!(text(at(7., false), at(7., true)), None);
        assert!(matches!(
            battery(at(7., false), at(7., true)),
            Change::Better
        ));
        assert!(matches!(
            battery(at(50., true), at(51., true)),
            Change::Nothing
        ));
    }
}
