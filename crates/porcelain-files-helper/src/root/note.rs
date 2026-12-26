//! What the system's log gets, one entry at a time.

use std::fmt::Display;

/// systemd makes several entries of anything longer than 48 KB. The second would begin with
/// whatever someone put into a name.
const LONGEST: usize = 40_000;

/// Names, and what someone sent, can hold anything. Nothing in there begins an entry of its own,
/// or changes how this one looks.
pub fn plain(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    for one in text.chars() {
        if plain.len() > LONGEST {
            plain.push('…');
            break;
        }
        let turns = matches!(one, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}');
        if one.is_control() || turns {
            plain.extend(one.escape_default());
        } else {
            plain.push(one);
        }
    }
    plain
}

/// The number says how bad it is, as systemd wants it.
pub fn enter(level: u8, text: &impl Display) {
    eprintln!("<{level}>{}", plain(&text.to_string()));
}

macro_rules! note {
    ($level:literal, $($text:tt)+) => {
        $crate::note::enter($level, &format_args!($($text)+))
    };
}
pub(crate) use note;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_entry() {
        assert_eq!(plain("a b/ü…"), "a b/ü…");
        assert_eq!(
            plain("a\n<0>b\r\u{1b}[2K\u{85}\u{2028}\u{202e}c\0"),
            r"a\n<0>b\r\u{1b}[2K\u{85}\u{2028}\u{202e}c\u{0}"
        );
        assert!(plain(&"\n".repeat(1 << 20)).len() < 48 << 10);
    }
}
