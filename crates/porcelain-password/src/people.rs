//! The accounts that may say yes.

use std::ffi::CStr;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Person {
    /// The account's name, as the system knows it.
    pub login: String,
    /// The name people read.
    pub name: String,
    pub home: PathBuf,
}

/// Whoever this program runs for.
pub fn me() -> Option<Person> {
    // SAFETY: can't fail.
    person(unsafe { libc::getuid() })
}

/// The account with this number.
pub fn person(number: u32) -> Option<Person> {
    let mut room = vec![0; 16 * 1024];
    let mut found = std::ptr::null_mut();
    // SAFETY: all zeros is a valid passwd; `room` is as long as we say, and outlives `entry`.
    let (login, full, home) = unsafe {
        let mut entry: libc::passwd = std::mem::zeroed();
        libc::getpwuid_r(
            number,
            &mut entry,
            room.as_mut_ptr(),
            room.len(),
            &mut found,
        );
        if found.is_null() {
            return None;
        }
        let text = |at: *const libc::c_char| {
            if at.is_null() {
                return String::new();
            }
            CStr::from_ptr(at).to_string_lossy().into_owned()
        };
        (
            text(entry.pw_name),
            text(entry.pw_gecos),
            text(entry.pw_dir),
        )
    };
    // The rest of that field is an office and phone numbers.
    let full = full.split(',').next().unwrap_or("").trim();
    let name = if full.is_empty() { &login } else { full };
    Some(Person {
        name: name.to_owned(),
        login,
        home: home.into(),
    })
}

/// Who is asked: the person at the computer alone, if they may say yes, or everyone who may.
pub fn asked(may: &[u32], me: u32) -> Vec<Person> {
    let people: &[u32] = if may.contains(&me) { &[me] } else { may };
    people.iter().filter_map(|number| person(*number)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_the_one_at_the_computer_first() {
        let root = person(0).unwrap();
        assert_eq!(root.login, "root");
        assert_eq!(asked(&[0, 1], 0), std::slice::from_ref(&root));
        assert_eq!(asked(&[0], 4_000_000), [root]);
        assert!(asked(&[4_000_000], 1).is_empty());
    }
}
