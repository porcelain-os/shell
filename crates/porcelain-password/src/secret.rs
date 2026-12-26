//! What is typed. It stays in one place in memory, which never goes to the disk and is wiped.

use std::sync::atomic::{Ordering, compiler_fence};

/// PAM takes at most this much.
const MOST: usize = 512;

/// A password. It has no `Debug`, so it can't end up in a message by accident.
pub struct Secret {
    bytes: Box<[u8; MOST]>,
    length: usize,
}

impl Default for Secret {
    fn default() -> Self {
        let bytes = Box::new([0; MOST]);
        // SAFETY: the box is that big, and keeps its place until it's dropped. Without the lock
        // it still works; memory that is full could then write it to the disk.
        unsafe {
            libc::mlock(bytes.as_ptr().cast(), MOST);
            libc::madvise(bytes.as_ptr().cast_mut().cast(), MOST, libc::MADV_DONTDUMP);
        }
        Self { bytes, length: 0 }
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        self.clear();
        // SAFETY: as above.
        unsafe { libc::munlock(self.bytes.as_ptr().cast(), MOST) };
    }
}

/// Overwrites it, in a way the compiler can't leave out.
pub fn wipe(bytes: &mut [u8]) {
    for byte in bytes {
        // SAFETY: a valid place, as it comes from a reference.
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
    compiler_fence(Ordering::SeqCst);
}

/// Wipes a piece of text that had a part of it.
pub fn wipe_text(mut text: String) {
    // SAFETY: zeros are text, too.
    wipe(unsafe { text.as_bytes_mut() });
}

impl Secret {
    pub fn clear(&mut self) {
        wipe(&mut self.bytes[..]);
        self.length = 0;
    }

    pub fn is_empty(&self) -> bool {
        self.length == 0
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes[..self.length]
    }

    /// Only for showing it, when the person asks for that.
    pub fn text(&self) -> &str {
        std::str::from_utf8(self.bytes()).expect("only whole letters go in")
    }

    /// How many letters it has.
    pub fn letters(&self) -> usize {
        self.text().chars().count()
    }

    /// Where a letter starts, in bytes.
    fn place(&self, letter: usize) -> usize {
        let mut places = self.text().char_indices().map(|(at, _)| at);
        places.nth(letter).unwrap_or(self.length)
    }

    /// Puts `new` in the place of the letters from `from` to `to`. Says whether there was room.
    pub fn replace(&mut self, from: usize, to: usize, new: &str) -> bool {
        let (from, to) = (self.place(from.min(to)), self.place(from.max(to)));
        let length = self.length - (to - from) + new.len();
        if length > MOST {
            return false;
        }
        self.bytes.copy_within(to..self.length, from + new.len());
        self.bytes[from..from + new.len()].copy_from_slice(new.as_bytes());
        if length < self.length {
            wipe(&mut self.bytes[length..self.length]);
        }
        self.length = length;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_go_in_and_out_anywhere() {
        let mut secret = Secret::default();
        assert!(secret.is_empty());
        assert!(secret.replace(0, 0, "heslo"));
        assert!(secret.replace(0, 1, "č"));
        assert!(secret.replace(5, 5, "ů!"));
        assert_eq!(secret.text(), "česloů!");
        assert_eq!(secret.letters(), 7);
        // Backwards too, as a selection can be.
        assert!(secret.replace(6, 1, ""));
        assert_eq!(secret.text(), "č!");
        assert!(secret.replace(9, 9, "x"));
        assert_eq!(secret.text(), "č!x");
    }

    #[test]
    fn nothing_stays_behind() {
        let mut secret = Secret::default();
        assert!(secret.replace(0, 0, "password"));
        assert!(secret.replace(2, 8, ""));
        assert_eq!(&secret.bytes[..8], b"pa\0\0\0\0\0\0");
        secret.clear();
        assert!(secret.bytes.iter().all(|b| *b == 0));
        assert_eq!(secret.letters(), 0);
    }

    #[test]
    fn too_much_is_left_out_whole() {
        let mut secret = Secret::default();
        assert!(secret.replace(0, 0, &"a".repeat(MOST)));
        assert!(!secret.replace(0, 0, "b"));
        assert_eq!(secret.letters(), MOST);
        assert!(secret.replace(0, 1, "b"));
    }
}
