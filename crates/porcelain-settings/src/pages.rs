//! What the pages say and offer, worked out from the settings and from what the computer can do.

use porcelain_settings::layouts::Choice;
use porcelain_settings::status::Status;
use porcelain_ui::config::{
    After, Idle, Layout, NightLight, POINTER_SPEED, SwitchShortcut, TimeOfDay,
};

/// A line in the list of pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Page {
    pub name: &'static str,
    /// None for the name over a group.
    pub icon: &'static str,
    /// It does nothing yet. Only until anyone else uses Porcelain: these are there to be seen, so
    /// that they get finished.
    pub unfinished: bool,
}

impl Page {
    pub fn is_heading(&self) -> bool {
        self.icon.is_empty()
    }
}

/// The pages that do something on this computer, in groups, and those that will. Without a daemon
/// (`None`) nothing would follow the ones that depend on it.
pub fn list(status: Option<&Status>) -> Vec<Page> {
    let input = status.is_some_and(|s| s.input);
    let touchpad = input && status.is_some_and(|s| s.touchpad);
    let night = status.is_some_and(|s| s.night_light.values().any(|can| *can));
    let power = match status.is_some_and(|s| s.battery) {
        true => "battery",
        false => "power",
    };
    let page = |icon, name| Page {
        name,
        icon,
        unfinished: false,
    };
    let works = |icon, name, works: bool| works.then(|| page(icon, name));
    let later = |icon, name| {
        Some(Page {
            unfinished: true,
            ..page(icon, name)
        })
    };
    let heading = |name| Some(page("", name));
    let pages = [
        heading("Look"),
        works("sun", "Appearance", true),
        works("sidebar", "Dock", true),
        works("toggle-right", "Control Center", true),
        later("bell", "Notifications"),
        heading("Network"),
        later("wifi", "Wi-Fi"),
        later("bluetooth", "Bluetooth"),
        later("key", "VPN"),
        heading("Screen and sound"),
        works("monitor", "Displays", true),
        works("sunset", "Night light", night),
        later("volume-2", "Sound"),
        heading("Devices"),
        works("keyboard", "Keyboard", input),
        works("mouse", "Mouse", input),
        works("touchpad", "Touchpad", touchpad),
        later("zap", "Shortcuts"),
        later("printer", "Printers"),
        heading("Apps"),
        works("folder", "Files", true),
        later("package", "Default apps"),
        later("play", "Startup apps"),
        heading("People"),
        later("users", "Users"),
        later("lock", "Lock screen"),
        later("eye-off", "Privacy"),
        later("eye", "Accessibility"),
        heading("System"),
        works("hard-drive", "Storage", true),
        works(power, "Power", status.is_some()),
        works("download", "Update", true),
        later("clock", "Date and time"),
        later("globe", "Language"),
        works("info", "About", true),
    ];
    pages.into_iter().flatten().collect()
}

/// A slider goes from 0 to 1; what it sets has two decimals at most, to read well in the file.
fn rounded(value: f64) -> f64 {
    (value * 100.).round() / 100.
}

/// Between the first and the last value, evenly.
#[derive(Clone, Copy)]
pub struct Range(pub f64, pub f64);

impl Range {
    pub fn slider(self, value: f64) -> f32 {
        ((value - self.0) / (self.1 - self.0)).clamp(0., 1.) as f32
    }

    pub fn value(self, slider: f32) -> f64 {
        rounded(self.0 + f64::from(slider) * (self.1 - self.0))
    }
}

pub const POINTER: Range = Range(POINTER_SPEED.0, POINTER_SPEED.1);
/// Milliseconds; niri's usual 600 is in the middle.
pub const REPEAT_WAIT: Range = Range(200., 1000.);
/// Letters per second; the usual 25 is in the middle.
pub const REPEAT_SPEED: Range = Range(5., 45.);
/// Strength 0 would do nothing at all, although night light is on.
pub const STRENGTH: Range = Range(10., 100.);

/// Scrolling at the ends is this many times slower and faster than normal, which is in the
/// middle. More is of no use: the page would hardly move, or fly by.
const SCROLL_TIMES: f64 = 4.; // not a design value

pub fn scroll_slider(speed: f64) -> f32 {
    ((speed.log(SCROLL_TIMES) + 1.) / 2.).clamp(0., 1.) as f32
}

pub fn scroll_value(slider: f32) -> f64 {
    rounded(SCROLL_TIMES.powf(f64::from(slider) * 2. - 1.))
}

/// When night light changes next, in words, and in how many minutes. `now` is the local time.
pub fn night_next(night: &NightLight, now: TimeOfDay) -> (String, Option<u32>) {
    let minutes = |time: TimeOfDay| u32::from(time.hour() * 60 + time.minute());
    let until = |time| (minutes(time) + 24 * 60 - minutes(now)) % (24 * 60);
    let whole_day = 24 * 60;
    if night.start == night.end {
        return ("On all day".to_owned(), None);
    }
    // Zero minutes to go means that it just happened.
    let (start, end) = (until(night.start), until(night.end));
    let (start, end) = (
        if start == 0 { whole_day } else { start },
        if end == 0 { whole_day } else { end },
    );
    if end < start {
        (format!("On until {}", night.end), Some(end))
    } else {
        (format!("Comes on at {}", night.start), Some(start))
    }
}

/// A list of times and which of them is chosen.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Times {
    pub times: Vec<After>,
    pub chosen: usize,
}

const SCREEN_MINUTES: [f64; 7] = [1., 2., 5., 10., 15., 30., 60.];
const SLEEP_MINUTES: [f64; 6] = [5., 10., 15., 30., 60., 120.];
const SAVE_MINUTES: [f64; 4] = [0.25, 0.5, 1., 5.];

impl Times {
    /// A time written into the file by hand is offered too.
    fn new(minutes: impl IntoIterator<Item = f64>, chosen: After) -> Self {
        let mut minutes: Vec<f64> = minutes.into_iter().chain(chosen.as_minutes()).collect();
        minutes.sort_by(f64::total_cmp);
        minutes.dedup();
        let mut times: Vec<After> = minutes.into_iter().map(After::minutes).collect();
        times.push(After::NEVER);
        let place = times.iter().position(|time| *time == chosen);
        Self {
            chosen: place.unwrap_or(times.len() - 1),
            times,
        }
    }

    /// When the Text Editor saves by itself.
    pub fn save(after: After) -> Self {
        Self::new(SAVE_MINUTES, after)
    }

    pub fn screen(idle: Idle) -> Self {
        Self::new(SCREEN_MINUTES, idle.screen_off)
    }

    /// Only times from the screen's own up: with an earlier one, the screen's would do nothing.
    pub fn sleep(idle: Idle) -> Self {
        let from = idle.screen_off.as_minutes().unwrap_or(f64::INFINITY);
        Self::new(SLEEP_MINUTES.into_iter().filter(|m| *m >= from), idle.sleep)
    }

    pub fn words(&self) -> Vec<String> {
        self.times.iter().map(|time| words(*time)).collect()
    }
}

fn words(time: After) -> String {
    let count = |many: f64, name: &str| {
        let many = rounded(many);
        format!("{many} {name}{}", if many == 1. { "" } else { "s" })
    };
    match time.as_minutes() {
        None => "Never".to_owned(),
        Some(minutes) if minutes < 1. => count(minutes * 60., "second"),
        Some(minutes) if minutes % 60. == 0. => count(minutes / 60., "hour"),
        Some(minutes) => count(minutes, "minute"),
    }
}

/// Another time for the screen. Sleep moves along if it would come first.
pub fn screen_off(idle: &mut Idle, time: After) {
    let minutes = |time: After| time.as_minutes().unwrap_or(f64::INFINITY);
    idle.screen_off = time;
    if minutes(idle.sleep) < minutes(time) {
        let later = SLEEP_MINUTES.into_iter().find(|m| *m >= minutes(time));
        idle.sleep = later.map_or(After::NEVER, After::minutes);
    }
}

pub const SHORTCUTS: [(SwitchShortcut, &str); 4] = [
    (SwitchShortcut::SuperSpace, "Engine key + Space"),
    (SwitchShortcut::AltShift, "Alt + Shift"),
    (SwitchShortcut::CapsLock, "Caps Lock"),
    (SwitchShortcut::None, "No shortcut"),
];

/// Nobody knows this name yet. The key is left of Alt on every PC keyboard; Fn is on its other
/// side, or left of Ctrl.
pub const ENGINE_KEY: &str = "Porcelain's name for the key just left of Alt.\n\
    Many keyboards have a small window on it.";

/// The shortcut chosen in the installer, from xkb's options; `None` for one we don't offer.
pub fn installed_shortcut(options: &str) -> Option<SwitchShortcut> {
    let mut switch = options
        .split(',')
        .filter_map(|option| option.trim().strip_prefix("grp:"));
    match switch.next() {
        None => Some(SwitchShortcut::None),
        Some("win_space_toggle") => Some(SwitchShortcut::SuperSpace),
        Some("alt_shift_toggle" | "lalt_lshift_toggle") => Some(SwitchShortcut::AltShift),
        Some("caps_toggle") => Some(SwitchShortcut::CapsLock),
        Some(_) => None,
    }
}

/// The layout's readable name, or its short one if the system doesn't know it.
pub fn layout_name(all: &[Choice], layout: &Layout) -> String {
    match all.iter().find(|choice| choice.layout == *layout) {
        Some(choice) => choice.name.clone(),
        None if layout.variant.is_empty() => layout.layout.clone(),
        None => format!("{} ({})", layout.layout, layout.variant),
    }
}

/// The languages to add that match a search, best first: names that start with it, then those
/// with a word that does, then the rest. Those in use are left out.
pub fn find<'a>(all: &'a [Choice], in_use: &[Layout], search: &str) -> Vec<&'a Choice> {
    let search = search.trim().to_lowercase();
    let mut found: Vec<(u8, &Choice)> = all
        .iter()
        .filter(|choice| !in_use.contains(&choice.layout))
        .filter_map(|choice| {
            let name = choice.name.to_lowercase();
            let starts = |word: &str| {
                name.split(|c: char| !c.is_alphanumeric())
                    .any(|part| part.starts_with(word))
            };
            let rank = if name.starts_with(&search) {
                0
            } else if search.split_whitespace().all(starts) {
                1
            } else if name.contains(&search) || choice.layout.layout == search {
                2
            } else {
                return None;
            };
            Some((rank, choice))
        })
        .collect();
    // Keeps the order by name within each.
    found.sort_by_key(|(rank, _)| *rank);
    found.into_iter().map(|(_, choice)| choice).collect()
}

/// The languages with one of them in another place.
pub fn moved(languages: &[Layout], from: usize, to: usize) -> Option<Vec<Layout>> {
    let mut languages = languages.to_vec();
    if from >= languages.len() || to >= languages.len() {
        return None;
    }
    let layout = languages.remove(from);
    languages.insert(to, layout);
    Some(languages)
}

/// The languages without one of them. The last one stays: something has to be typed with.
pub fn without(languages: &[Layout], index: usize) -> Option<Vec<Layout>> {
    let mut languages = languages.to_vec();
    if languages.len() < 2 || index >= languages.len() {
        return None;
    }
    languages.remove(index);
    Some(languages)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Those that work.
    fn names(status: Option<&Status>) -> Vec<&'static str> {
        let pages = list(status).into_iter();
        let work = pages.filter(|page| !page.is_heading() && !page.unfinished);
        work.map(|page| page.name).collect()
    }

    #[test]
    fn only_pages_that_work_here() {
        let laptop = Status {
            night_light: [("eDP-1".to_owned(), true), ("DP-1".to_owned(), false)].into(),
            input: true,
            battery: true,
            touchpad: true,
            right_click: true,
            touchpad_buttons: false,
            sleep: true,
        };
        assert_eq!(
            names(Some(&laptop)),
            [
                "Appearance",
                "Dock",
                "Control Center",
                "Displays",
                "Night light",
                "Keyboard",
                "Mouse",
                "Touchpad",
                "Files",
                "Storage",
                "Power",
                "Update",
                "About"
            ]
        );
        let pc = Status {
            touchpad: false,
            battery: false,
            ..laptop.clone()
        };
        assert!(!names(Some(&pc)).contains(&"Touchpad"));
        // An older niri, in a virtual machine.
        let vm = Status {
            night_light: [("Virtual-1".to_owned(), false)].into(),
            input: false,
            ..laptop
        };
        let vm = names(Some(&vm));
        assert!(!vm.contains(&"Night light") && !vm.contains(&"Mouse"));
        assert!(vm.contains(&"Power") && !names(None).contains(&"Power"));
        // Every group has something in it, always.
        let pages = list(None);
        assert!(pages[0].is_heading() && !pages.last().unwrap().is_heading());
        let two = |two: &[Page]| two[0].is_heading() && two[1].is_heading();
        assert!(!pages.windows(2).any(two));
    }

    #[test]
    fn sliders_have_the_usual_in_the_middle_and_come_back() {
        assert_eq!(POINTER.slider(0.), 0.5);
        assert_eq!(scroll_slider(1.), 0.5);
        assert_eq!(REPEAT_WAIT.slider(600.), 0.5);
        assert_eq!(REPEAT_SPEED.slider(25.), 0.5);
        assert_eq!(POINTER.value(0.5), 0.);
        assert_eq!(scroll_value(0.5), 1.);
        assert_eq!((POINTER.value(0.), POINTER.value(1.)), (-1., 1.));
        assert_eq!((scroll_value(0.), scroll_value(1.)), (0.25, 4.));
        assert_eq!(STRENGTH.value(0.), 10.);
        for step in 0..=20 {
            let at = step as f32 / 20.;
            for back in [
                POINTER.slider(POINTER.value(at)),
                scroll_slider(scroll_value(at)),
                REPEAT_WAIT.slider(REPEAT_WAIT.value(at)),
                STRENGTH.slider(STRENGTH.value(at)),
            ] {
                assert!((back - at).abs() < 0.01, "{at} came back as {back}");
            }
        }
        // Written by hand, past the slider's end.
        assert_eq!(scroll_slider(10.), 1.);
    }

    #[test]
    fn says_when_night_light_changes_next() {
        let at = |hour, minute| TimeOfDay::new(hour, minute);
        let mut night = NightLight::default();
        let next = |night: &NightLight, now| {
            let (words, minutes) = night_next(night, now);
            (words, minutes.unwrap_or(0))
        };
        assert_eq!(next(&night, at(13, 0)), ("Comes on at 20:00".into(), 420));
        assert_eq!(next(&night, at(20, 0)), ("On until 07:00".into(), 660));
        assert_eq!(next(&night, at(23, 30)), ("On until 07:00".into(), 450));
        assert_eq!(next(&night, at(6, 59)), ("On until 07:00".into(), 1));
        assert_eq!(next(&night, at(7, 0)), ("Comes on at 20:00".into(), 780));
        night.start = at(9, 0);
        night.end = at(17, 30);
        assert_eq!(next(&night, at(12, 0)), ("On until 17:30".into(), 330));
        assert_eq!(next(&night, at(18, 0)), ("Comes on at 09:00".into(), 900));
        night.end = night.start;
        assert_eq!(next(&night, at(12, 0)), ("On all day".into(), 0));
    }

    #[test]
    fn sleep_never_comes_before_the_screen_turns_off() {
        let mut idle = Idle {
            screen_off: After::minutes(5.),
            sleep: After::minutes(15.),
        };
        assert_eq!(
            Times::screen(idle).words(),
            [
                "1 minute",
                "2 minutes",
                "5 minutes",
                "10 minutes",
                "15 minutes",
                "30 minutes",
                "1 hour",
                "Never"
            ]
        );
        let sleep = Times::sleep(idle);
        assert_eq!(
            sleep.words(),
            [
                "5 minutes",
                "10 minutes",
                "15 minutes",
                "30 minutes",
                "1 hour",
                "2 hours",
                "Never"
            ]
        );
        assert_eq!(sleep.chosen, 2);

        screen_off(&mut idle, After::minutes(10.));
        assert_eq!(idle.sleep, After::minutes(15.));
        screen_off(&mut idle, After::minutes(30.));
        assert_eq!(idle.sleep, After::minutes(30.));
        screen_off(&mut idle, After::NEVER);
        assert_eq!(idle.sleep, After::NEVER);
        assert_eq!(Times::sleep(idle).words(), ["Never"]);
    }

    #[test]
    fn times_written_by_hand_are_offered() {
        let idle = Idle {
            screen_off: After::minutes(7.),
            sleep: After::minutes(0.5),
        };
        let screen = Times::screen(idle);
        assert_eq!(screen.words()[screen.chosen], "7 minutes");
        let sleep = Times::sleep(idle);
        assert_eq!(sleep.words()[..2], ["30 seconds", "10 minutes"]);
        assert_eq!(sleep.chosen, 0);
    }

    #[test]
    fn times_to_save() {
        let save = Times::save(After::minutes(0.5));
        let words = ["15 seconds", "30 seconds", "1 minute", "5 minutes", "Never"];
        assert_eq!(save.words(), words);
        assert_eq!(save.chosen, 1);
        assert_eq!(Times::save(After::NEVER).chosen, 4);
    }

    #[test]
    fn the_installers_shortcut() {
        let of = installed_shortcut;
        assert_eq!(of(""), Some(SwitchShortcut::None));
        assert_eq!(
            of("ctrl:nocaps,grp:win_space_toggle"),
            Some(SwitchShortcut::SuperSpace)
        );
        assert_eq!(of("grp:alt_shift_toggle"), Some(SwitchShortcut::AltShift));
        assert_eq!(of("grp:ctrl_shift_toggle"), None);
    }

    fn choice(layout: &str, variant: &str, name: &str) -> Choice {
        Choice {
            layout: Layout {
                layout: layout.to_owned(),
                variant: variant.to_owned(),
            },
            name: name.to_owned(),
        }
    }

    #[test]
    fn finds_languages() {
        let all = [
            choice("cz", "", "Czech"),
            choice("cz", "qwerty", "Czech (QWERTY)"),
            choice("gb", "", "English (UK)"),
            choice("us", "", "English (US)"),
            choice("us", "euro", "English (US, euro on 5)"),
            choice("de", "", "German"),
            choice("at", "", "German (Austria)"),
            choice("lv", "", "Latvian"),
            choice("ch", "", "Swiss (German)"),
        ];
        let find = |words| -> Vec<&str> {
            find(&all, &[all[0].layout.clone()], words)
                .iter()
                .map(|c| &*c.name)
                .collect()
        };
        assert_eq!(find("").len(), all.len() - 1);
        assert_eq!(
            find(" german"),
            ["German", "German (Austria)", "Swiss (German)"]
        );
        assert_eq!(find("us eng"), ["English (US)", "English (US, euro on 5)"]);
        // In use already, so only the other one.
        assert_eq!(find("CZ"), ["Czech (QWERTY)"]);
        assert!(find("klingon").is_empty());
        assert_eq!(layout_name(&all, &all[1].layout), "Czech (QWERTY)");
        assert_eq!(layout_name(&all, &choice("xx", "yy", "").layout), "xx (yy)");
    }

    #[test]
    fn languages_change_places_and_go() {
        let three = ["us", "cz", "de"].map(|name| choice(name, "", "").layout);
        let names = |languages: Option<Vec<Layout>>| -> Vec<String> {
            let languages = languages.unwrap_or_default();
            languages.into_iter().map(|l| l.layout).collect()
        };
        assert_eq!(names(moved(&three, 0, 2)), ["cz", "de", "us"]);
        assert_eq!(names(moved(&three, 2, 0)), ["de", "us", "cz"]);
        assert_eq!(moved(&three, 0, 3), None);
        assert_eq!(names(without(&three, 1)), ["us", "de"]);
        assert_eq!(without(&three[..1], 0), None);
        assert_eq!(without(&three, 3), None);
    }
}
