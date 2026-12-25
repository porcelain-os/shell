//! Names of files.

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};

use crate::Fault;

/// The longest name Linux's disks hold, in bytes.
pub(crate) const LONGEST: usize = 255;

/// Whether something can be called this.
pub fn check(name: &OsStr) -> Result<(), Fault> {
    let bytes = name.as_bytes();
    let bad = bytes.is_empty()
        || bytes.len() > LONGEST
        || bytes == b"."
        || bytes == b".."
        || bytes.contains(&b'/')
        || bytes.contains(&0);
    if bad { Err(Fault::BadName) } else { Ok(()) }
}

/// `name` first, then with a number: `photo.jpg`, `photo (2).jpg`, `photo (3).jpg`...
pub(crate) fn numbered(name: &OsStr, folder: bool) -> impl Iterator<Item = OsString> {
    let bytes = name.as_bytes().to_vec();
    let (stem, ending) = if folder {
        (bytes.len(), bytes.len())
    } else {
        (ending(&bytes), bytes.len())
    };
    let (start, from) = counted(&bytes[..stem]).unwrap_or((stem, 1));
    std::iter::once(OsString::from_vec(bytes.clone())).chain((from + 1..).map(move |n| {
        let after = [format!(" ({n})").as_bytes(), &bytes[stem..ending]].concat();
        let start = cut(&bytes[..start], LONGEST.saturating_sub(after.len()));
        let mut name = start.to_vec();
        name.extend_from_slice(&after);
        name.truncate(LONGEST);
        OsString::from_vec(name)
    }))
}

/// Where the ending starts: at the dot of `.jpg`, or of `.tar.gz`.
fn ending(name: &[u8]) -> usize {
    let dot = |name: &[u8]| {
        let at = name.iter().rposition(|&b| b == b'.')?;
        let short = (1..=8).contains(&(name.len() - at - 1));
        let plain = name[at + 1..].iter().all(u8::is_ascii_alphanumeric);
        (at > 0 && short && plain).then_some(at)
    };
    let Some(last) = dot(name) else {
        return name.len();
    };
    match dot(&name[..last]) {
        Some(first) if name[first..last].eq_ignore_ascii_case(b".tar") => first,
        _ => last,
    }
}

/// For `photo (2)`: where the number starts, and the number. A year isn't one.
fn counted(stem: &[u8]) -> Option<(usize, u32)> {
    let open = stem.strip_suffix(b")")?.iter().rposition(|&b| b == b'(')?;
    let digits = &stem[open + 1..stem.len() - 1];
    if open < 2 || stem[open - 1] != b' ' || digits.len() > 2 || digits.first() == Some(&b'0') {
        return None;
    }
    let number = std::str::from_utf8(digits).ok()?.parse().ok()?;
    Some((open - 1, number))
}

/// The start of a name, at most `most` bytes, without half a letter at the end.
pub(crate) fn cut(name: &[u8], most: usize) -> &[u8] {
    if name.len() <= most {
        return name;
    }
    let mut end = most;
    while end > 0 && name[end] & 0b1100_0000 == 0b1000_0000 {
        end -= 1;
    }
    &name[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn second(name: &str, folder: bool) -> String {
        let name = numbered(OsStr::new(name), folder).nth(1).unwrap();
        name.into_string().unwrap()
    }

    #[test]
    fn a_taken_name_gets_a_number() {
        assert_eq!(second("photo.jpg", false), "photo (2).jpg");
        assert_eq!(second("photo (2).jpg", false), "photo (3).jpg");
        assert_eq!(second("notes", false), "notes (2)");
        assert_eq!(second("site.tar.gz", false), "site (2).tar.gz");
        assert_eq!(second(".bashrc", false), ".bashrc (2)");
        assert_eq!(second("Trip v1.2", true), "Trip v1.2 (2)");
        assert_eq!(second("Taxes (2024).pdf", false), "Taxes (2024) (2).pdf");
        assert_eq!(
            second("Mr. Smith goes home", false),
            "Mr. Smith goes home (2)"
        );
        assert_eq!(second("(2).txt", false), "(2) (2).txt");
    }

    #[test]
    fn a_long_name_still_fits_with_its_number() {
        let long = format!("{}.jpg", "ř".repeat(125));
        assert_eq!(long.len(), 254);
        let name = second(&long, false);
        assert!(
            name.len() <= LONGEST && name.ends_with("ř (2).jpg"),
            "{name}"
        );
    }

    #[test]
    fn names_that_cannot_be() {
        for bad in ["", ".", "..", "a/b", "a\0b", &"x".repeat(256)] {
            assert!(check(OsStr::new(bad)).is_err(), "{bad:?}");
        }
        for good in ["a", ".hidden", "...", "ž:?", &"x".repeat(255)] {
            assert!(check(OsStr::new(good)).is_ok(), "{good:?}");
        }
    }
}
