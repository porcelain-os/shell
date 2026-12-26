//! Which files a program asks for: by their names, or by the kind that the system knows them by,
//! like "image/png".

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use porcelain_files_engine::Entry;
use serde::{Deserialize, Serialize};

const TEXT: &str = "text/plain";
const ANY: &str = "application/octet-stream";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Rule {
    /// Like "*.png".
    Name(String),
    /// Like "image/png", or "image/*".
    Kind(String),
}

/// What a program calls "Pictures".
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Type {
    pub name: String,
    pub rules: Vec<Rule>,
}

/// What the system knows about kinds of files.
#[derive(Default)]
struct Known {
    /// By endings, like "tar.gz".
    endings: HashMap<String, String>,
    /// By whole names, like "makefile".
    names: HashMap<String, String>,
    /// What each is as well: an SVG is also XML.
    parents: HashMap<String, Vec<String>>,
    /// Other words for the same.
    aliases: HashMap<String, String>,
}

impl Known {
    fn get() -> &'static Self {
        static KNOWN: OnceLock<Known> = OnceLock::new();
        KNOWN.get_or_init(|| {
            let data = std::env::var_os("XDG_DATA_DIRS").unwrap_or_default();
            let mut folders: Vec<PathBuf> = std::env::split_paths(&data).collect();
            if folders.iter().all(|folder| folder.as_os_str().is_empty()) {
                folders = vec!["/usr/local/share".into(), "/usr/share".into()];
            }
            let own = porcelain_files_engine::xdg("XDG_DATA_HOME", ".local/share");
            folders.splice(0..0, own);
            let mut known = Self::default();
            // What comes first counts.
            for folder in folders {
                let read = |name| fs::read_to_string(folder.join("mime").join(name));
                known.add(
                    &read("globs2").unwrap_or_default(),
                    &read("subclasses").unwrap_or_default(),
                    &read("aliases").unwrap_or_default(),
                );
            }
            known
        })
    }

    fn add(&mut self, names: &str, parents: &str, aliases: &str) {
        for line in names.lines().filter(|line| !line.starts_with('#')) {
            // Like "50:image/png:*.png". The first one of a name has the most weight.
            let mut parts = line.splitn(3, ':').skip(1);
            let (Some(kind), Some(name)) = (parts.next(), parts.next()) else {
                continue;
            };
            let name = name.split(':').next().unwrap_or_default().to_lowercase();
            let (list, name) = match name.strip_prefix("*.") {
                Some(ending) => (&mut self.endings, ending),
                None => (&mut self.names, name.as_str()),
            };
            if !name.contains(['*', '?', '[']) {
                list.entry(name.into()).or_insert_with(|| kind.into());
            }
        }
        let pairs = |text: &str| -> Vec<(String, String)> {
            let pairs = text.lines().filter_map(|line| line.split_once(' '));
            pairs.map(|(a, b)| (a.into(), b.into())).collect()
        };
        for (kind, parent) in pairs(parents) {
            self.parents.entry(kind).or_default().push(parent);
        }
        self.aliases.extend(pairs(aliases));
    }

    /// What a file is, as far as its name says.
    fn by_name(&self, name: &str) -> Option<&str> {
        let name = name.to_lowercase();
        if let Some(kind) = self.names.get(&name) {
            return Some(kind);
        }
        // The longest ending first: "tar.gz" and then "gz".
        let mut dots = name.match_indices('.');
        dots.find_map(|(at, _)| self.endings.get(&name[at + 1..]))
            .map(String::as_str)
    }

    fn plain<'a>(&'a self, kind: &'a str) -> &'a str {
        self.aliases.get(kind).map_or(kind, String::as_str)
    }

    /// Whether what is a `kind` is also a `wanted`.
    fn is(&self, kind: &str, wanted: &str) -> bool {
        if wanted == ANY || wanted == "*/*" || wanted == "*" {
            return true;
        }
        let group = wanted.strip_suffix("/*");
        let wanted = self.plain(wanted);
        let mut seen = HashSet::new();
        let mut next = vec![self.plain(kind)];
        while let Some(kind) = next.pop() {
            let same = match group {
                Some(group) => kind.split('/').next() == Some(group),
                None => kind == wanted || (wanted == TEXT && kind.starts_with("text/")),
            };
            if same {
                return true;
            }
            if seen.insert(kind) {
                let parents = self.parents.get(kind).into_iter().flatten();
                next.extend(parents.map(|kind| self.plain(kind)));
            }
        }
        false
    }
}

impl Type {
    /// Whether a file is meant. None if its name doesn't say.
    fn takes(&self, name: &str, kind: Option<&str>) -> Option<bool> {
        let known = Known::get();
        let kind = known.by_name(name).or(kind);
        let mut sure = true;
        for rule in &self.rules {
            match rule {
                Rule::Name(pattern) if fits(pattern, name) => return Some(true),
                Rule::Name(_) => {}
                // Every file is one of these.
                Rule::Kind(wanted) if known.is(ANY, wanted) => return Some(true),
                Rule::Kind(wanted) => match kind {
                    Some(kind) if known.is(kind, wanted) => return Some(true),
                    Some(_) => {}
                    None => sure = false,
                },
            }
        }
        sure.then_some(false)
    }
}

/// Whether a name is like "*.png". Large and small letters are the same: cameras write "JPG".
fn fits(pattern: &str, name: &str) -> bool {
    let pattern: Vec<char> = pattern.to_lowercase().chars().collect();
    let name: Vec<char> = name.to_lowercase().chars().collect();
    // Where to go on if it doesn't fit: the last star, and one letter more for it.
    let mut again: Option<(usize, usize)> = None;
    let (mut p, mut n) = (0, 0);
    while n < name.len() {
        let next = match pattern.get(p) {
            Some('*') => {
                again = Some((p, n));
                p += 1;
                continue;
            }
            Some('?') => Some(p + 1),
            Some('[') => one_of(&pattern, p, name[n]),
            Some(&letter) => (letter == name[n]).then_some(p + 1),
            None => None,
        };
        match (next, again) {
            (Some(next), _) => (p, n) = (next, n + 1),
            (None, Some((star, from))) => {
                again = Some((star, from + 1));
                (p, n) = (star + 1, from + 1);
            }
            (None, None) => return false,
        }
    }
    pattern[p..].iter().all(|&letter| letter == '*')
}

/// "[pP]" or "[a-z]": where the pattern goes on, if the letter is one of them.
fn one_of(pattern: &[char], start: usize, letter: char) -> Option<usize> {
    let not = matches!(pattern.get(start + 1), Some('!' | '^'));
    let first = start + 1 + usize::from(not);
    // A "]" right at the start is one of them.
    let end = (first + 1..pattern.len()).find(|&at| pattern[at] == ']');
    let Some(end) = end else {
        // It's only that letter then.
        return (letter == '[').then_some(start + 1);
    };
    let all = &pattern[first..end];
    let mut at = 0;
    let mut found = false;
    while at < all.len() {
        if all.get(at + 1) == Some(&'-') && at + 2 < all.len() {
            found |= (all[at]..=all[at + 2]).contains(&letter);
            at += 3;
        } else {
            found |= all[at] == letter;
            at += 1;
        }
    }
    (found != not).then_some(end + 1)
}

/// Tells for the files of a folder whether they are of a type. Those whose names don't say are
/// looked into by a thread of its own. Until then they count as meant.
pub struct Sorter {
    looked: RefCell<HashMap<(PathBuf, i64), Option<&'static str>>>,
    to_look: Sender<(PathBuf, i64)>,
    found: Receiver<((PathBuf, i64), &'static str)>,
}

impl Sorter {
    /// `tell` is called from another thread when there is something to `take`.
    pub fn new(tell: impl Fn() + Send + 'static) -> Self {
        let (to_look, waiting) = channel::<(PathBuf, i64)>();
        let (say, found) = channel();
        thread::Builder::new()
            .name("pick-kinds".into())
            .spawn(move || {
                for file in waiting {
                    let kind = look(&file.0);
                    if say.send((file, kind)).is_err() {
                        return;
                    }
                    tell();
                }
            })
            .expect("there is room for a thread");
        Self {
            looked: RefCell::default(),
            to_look,
            found,
        }
    }

    /// Whether something new is known.
    pub fn take(&self) -> bool {
        let mut looked = self.looked.borrow_mut();
        let found = self.found.try_iter();
        let new = found.map(|(file, kind)| looked.insert(file, Some(kind)));
        new.count() > 0
    }

    pub fn is_meant(&self, only: &Type, folder: &Path, entry: &Entry) -> bool {
        let name = entry.name.to_string_lossy();
        if let Some(sure) = only.takes(&name, None) {
            return sure;
        }
        let file = (folder.join(&*entry.name), entry.modified);
        let mut looked = self.looked.borrow_mut();
        let kind = looked.entry(file).or_insert_with_key(|file| {
            let _ = self.to_look.send(file.clone());
            None
        });
        kind.is_none_or(|kind| only.takes(&name, Some(kind)).unwrap_or(false))
    }
}

/// Only whether it's text, which is what files without an ending mostly are.
fn look(path: &Path) -> &'static str {
    let mut start = Vec::new();
    // Not a pipe, which would never end.
    let is_file = fs::metadata(path).is_ok_and(|meta| meta.is_file());
    let read = is_file && {
        let file = File::open(path);
        file.and_then(|file| file.take(1024).read_to_end(&mut start)) // not a design value
            .is_ok()
    };
    match read && !start.contains(&0) {
        true => TEXT,
        false => ANY,
    }
}

/// Where the ending of a name starts, in bytes. It is what a program made of it, and stays.
pub fn stem(name: &str) -> usize {
    let whole = OsStr::new(name);
    let kind = porcelain_files_engine::Kind::File;
    let short = crate::words::without_ending(whole, kind);
    let end = short.len();
    if end < name.len() {
        return end;
    }
    let stem = Path::new(name).file_stem().map_or(name.len(), OsStr::len);
    if stem == 0 { name.len() } else { stem }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_fit_their_patterns() {
        for (pattern, name) in [
            ("*.png", "a.png"),
            ("*.png", "IMG_1.PNG"),
            ("*.[pP][nN][gG]", "a.pNg"),
            ("*", "anything"),
            ("*.tar.*", "a.b.tar.gz"),
            ("a?c", "abc"),
            ("[!a]b", "cb"),
            ("[a-c]", "b"),
            ("[]]", "]"),
            ("[", "["),
            ("*ž*", "Žena"),
        ] {
            assert!(fits(pattern, name), "{pattern} {name}");
        }
        for (pattern, name) in [
            ("*.png", "a.png.txt"),
            ("*.png", "png"),
            ("a?c", "ac"),
            ("[!a]b", "ab"),
            ("[a-c]", "d"),
            ("", "a"),
        ] {
            assert!(!fits(pattern, name), "{pattern} {name}");
        }
    }

    #[test]
    fn a_long_pattern_takes_no_time() {
        assert!(!fits(&"*a".repeat(200), &"a".repeat(199)));
    }

    #[test]
    fn what_is_what() {
        let mut known = Known::default();
        known.add(
            "# comment\n80:application/x-compressed-tar:*.tar.gz\n50:application/gzip:*.gz\n\
             50:image/svg+xml:*.svg\n50:text/x-rust:*.rs\n50:text/x-makefile:makefile\n\
             50:text/x-c++src:*.C:cs\n",
            "image/svg+xml application/xml\napplication/xml text/plain\na/a b/b\nb/b a/a\n",
            "image/svg image/svg+xml\n",
        );
        assert_eq!(
            known.by_name("A.Tar.GZ"),
            Some("application/x-compressed-tar")
        );
        assert_eq!(known.by_name("a.b.gz"), Some("application/gzip"));
        assert_eq!(known.by_name("Makefile"), Some("text/x-makefile"));
        assert_eq!(known.by_name("README"), None);
        assert!(known.is("image/svg+xml", "image/*"));
        assert!(known.is("image/svg+xml", "image/svg"));
        assert!(known.is("image/svg+xml", TEXT));
        assert!(known.is("text/x-rust", TEXT));
        assert!(known.is("image/png", ANY));
        assert!(!known.is("image/png", TEXT));
        assert!(!known.is("a/a", TEXT));
    }

    #[test]
    fn what_a_name_starts_with() {
        assert_eq!(stem("Norway.txt"), 6);
        assert_eq!(stem("a.tar.gz"), 1);
        assert_eq!(stem("report.xyz"), 6);
        assert_eq!(stem(".bashrc"), 7);
        assert_eq!(stem("README"), 6);
        assert_eq!(stem("čaj.txt"), "čaj".len());
    }
}
