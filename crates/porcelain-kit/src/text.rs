//! Small answers about words and dates that Slint can't work out itself.

use slint::SharedString;

/// "Anna Berg" is "AB", for a person without a picture.
pub fn initials(name: &str) -> SharedString {
    let mut words = name.split_whitespace().filter_map(|w| w.chars().next());
    let first = words.next();
    let last = words.next_back();
    first
        .into_iter()
        .chain(last)
        .flat_map(char::to_uppercase)
        .collect::<String>()
        .into()
}

/// Seconds as minutes and seconds, like "3:34", and with hours like "1:03:34".
pub fn clock(seconds: f32) -> SharedString {
    let seconds = seconds.max(0.) as u32;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    match hours {
        0 => format!("{minutes}:{seconds:02}"),
        _ => format!("{hours}:{minutes:02}:{seconds:02}"),
    }
    .into()
}

/// How many days a month has. Months run from 1 to 12.
pub fn days_in(year: i32, month: i32) -> i32 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// The day of the week: 0 is Monday, 6 is Sunday.
pub fn weekday(year: i32, month: i32, day: i32) -> i32 {
    // Sakamoto's method, which counts from Sunday.
    const SHIFT: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let year = if month < 3 { year - 1 } else { year };
    let shift = SHIFT[(month - 1).rem_euclid(12) as usize];
    (year + year / 4 - year / 100 + year / 400 + shift + day + 6).rem_euclid(7)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(weekday(2026, 12, 23), 2, "a Wednesday");
        assert_eq!(weekday(2024, 2, 29), 3, "a Thursday");
        assert_eq!(weekday(2000, 1, 1), 5, "a Saturday");
        assert_eq!(days_in(2024, 2), 29);
        assert_eq!(days_in(1900, 2), 28);
        assert_eq!(days_in(2026, 11), 30);
    }

    #[test]
    fn names() {
        assert_eq!(initials("Anna Berg"), "AB");
        assert_eq!(initials("tom de novak"), "TN");
        assert_eq!(initials("Cher"), "C");
        assert_eq!(initials(""), "");
    }
}
