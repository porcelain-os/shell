//! Lengths of time and times of day as people type them.

use std::time::Duration;

use chrono::{DateTime, Days, Local, NaiveTime, TimeZone as _};

/// "2h", "90m", "1h30m", "45s", "1d". A bare number isn't one: it could be anything.
pub fn length(text: &str) -> Option<Duration> {
    let mut seconds: u64 = 0;
    let mut digits = String::new();
    for c in text.chars() {
        if c.is_ascii_digit() {
            digits.push(c);
            continue;
        }
        let unit = match c.to_ascii_lowercase() {
            'd' => 24 * 60 * 60,
            'h' => 60 * 60,
            'm' => 60,
            's' => 1,
            _ => return None,
        };
        let amount: u64 = std::mem::take(&mut digits).parse().ok()?;
        seconds = seconds.checked_add(amount.checked_mul(unit)?)?;
    }
    // A year is as good as forever, and longer ones overflow the clock.
    let year = 366 * 24 * 60 * 60;
    (digits.is_empty() && (1..=year).contains(&seconds)).then(|| Duration::from_secs(seconds))
}

/// The next time the clock shows "18:30" or "8".
pub fn next(text: &str, now: DateTime<Local>) -> Option<DateTime<Local>> {
    let (hour, minute) = text.split_once(':').unwrap_or((text, "0"));
    let time = NaiveTime::from_hms_opt(hour.parse().ok()?, minute.parse().ok()?, 0)?;
    let on = |days| {
        let day = now.date_naive().checked_add_days(Days::new(days))?;
        Local.from_local_datetime(&day.and_time(time)).earliest()
    };
    on(0).filter(|at| *at > now).or_else(|| on(1))
}

/// "19:20", or with the day if that isn't today.
pub fn show(at: DateTime<Local>, now: DateTime<Local>) -> String {
    let format = if at.date_naive() == now.date_naive() {
        "%H:%M"
    } else {
        "%a %-d %b %H:%M"
    };
    at.format(format).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths() {
        let of = |text| length(text).map(|length| length.as_secs());
        assert_eq!(of("2h"), Some(7200));
        assert_eq!(of("90m"), Some(5400));
        assert_eq!(of("1h30m"), Some(5400));
        assert_eq!(of("45s"), Some(45));
        assert_eq!(of("1D"), Some(86400));
        for wrong in [
            "",
            "2",
            "h",
            "0h",
            "2x",
            "make",
            "1h30",
            "99999999999999999999h",
            "9999d",
        ] {
            assert_eq!(of(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn times_of_day() {
        let now = Local.with_ymd_and_hms(2026, 12, 24, 17, 20, 0).unwrap();
        let of = |text| next(text, now).map(|at| at.format("%d %H:%M").to_string());
        assert_eq!(of("23:00").as_deref(), Some("24 23:00"));
        assert_eq!(of("8").as_deref(), Some("25 08:00"));
        assert_eq!(of("17:20").as_deref(), Some("25 17:20"));
        for wrong in ["", "24:00", "8:60", "noon", "-1"] {
            assert_eq!(of(wrong), None, "{wrong}");
        }
        assert_eq!(show(next("23", now).unwrap(), now), "23:00");
        assert_eq!(show(next("8", now).unwrap(), now), "Fri 25 Dec 08:00");
    }
}
