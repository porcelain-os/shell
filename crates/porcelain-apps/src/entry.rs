//! Entries: the small `.desktop` files that say which apps there are.

/// The lines of one, as they are, so that nothing gets lost when some of them change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    lines: Vec<String>,
}

const MAIN: &str = "[Desktop Entry]";

impl Entry {
    /// None if it's no entry.
    pub fn read(text: &str) -> Option<Self> {
        let lines: Vec<String> = text.lines().map(|line| line.trim().to_owned()).collect();
        lines
            .iter()
            .any(|line| line == MAIN)
            .then_some(Self { lines })
    }

    /// What it says in its main part.
    pub fn get(&self, key: &str) -> Option<&str> {
        let main = self.lines.iter().skip_while(|line| *line != MAIN).skip(1);
        let mut main = main.take_while(|line| !line.starts_with('['));
        main.find_map(|line| {
            let (name, value) = line.split_once('=')?;
            (name.trim() == key).then_some(value.trim())
        })
    }

    /// Whether people see it as an app.
    pub fn is_shown(&self) -> bool {
        let is = |key| self.get(key) == Some("true");
        self.get("Type") == Some("Application")
            && self.get("Exec").is_some_and(|exec| !exec.is_empty())
            && !is("NoDisplay")
            && !is("Hidden")
    }

    /// Changes every line with this key, in all parts. None takes it out.
    pub fn change(&mut self, key: &str, mut change: impl FnMut(&str) -> Option<String>) {
        self.lines = std::mem::take(&mut self.lines)
            .into_iter()
            .filter_map(|line| match line.split_once('=') {
                Some((name, value)) if name.trim() == key => {
                    change(value.trim()).map(|value| format!("{key}={value}"))
                }
                _ => Some(line),
            })
            .collect();
    }

    /// Sets it in the main part, whether it was there or not.
    pub fn set(&mut self, key: &str, value: &str) {
        let is_part = |line: &String| line.starts_with('[');
        let Some(start) = self.lines.iter().position(|line| line == MAIN) else {
            return;
        };
        let rest = &self.lines[start + 1..];
        let end = start + 1 + rest.iter().position(is_part).unwrap_or(rest.len());
        let is_it = |line: &str| {
            line.split_once('=')
                .is_some_and(|(name, _)| name.trim() == key)
        };
        let old = self.lines[start..end].iter().position(|line| is_it(line));
        let line = format!("{key}={value}");
        match old {
            Some(at) => self.lines[start + at] = line,
            None => self.lines.insert(start + 1, line),
        }
    }

    pub fn text(&self) -> String {
        self.lines.join("\n") + "\n"
    }
}

/// One word of an Exec line, quoted if it has to be.
pub fn quoted(word: &str) -> String {
    let plain = |letter: char| letter.is_ascii_alphanumeric() || "-_./:@+,=".contains(letter);
    if !word.is_empty() && word.chars().all(plain) {
        return word.to_owned();
    }
    let mut out = String::from("\"");
    for letter in word.chars() {
        // Twice: the file's own rules take one away, and the Exec line's the other.
        match letter {
            '"' | '`' | '$' | '\\' => out.push_str("\\\\"),
            '%' => out.push('%'),
            _ => {}
        }
        out.push(letter);
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "[Desktop Entry]\nType=Application\nName=Discord\nExec=/usr/bin/discord %U\nIcon=discord\n\n[Desktop Action mute]\nName=Mute\nExec=/usr/bin/discord --mute\n";

    #[test]
    fn reads_and_changes() {
        let mut entry = Entry::read(TEXT).unwrap();
        assert!(entry.is_shown());
        assert_eq!(entry.get("Name"), Some("Discord"));
        entry.change("Exec", |exec| Some(format!("run -- {exec}")));
        entry.set("X-Porcelain-App", "debian/discord");
        entry.set("Icon", "x");
        let text = entry.text();
        assert_eq!(text.matches("run -- /usr/bin/discord").count(), 2);
        assert_eq!(entry.get("Icon"), Some("x"));
        assert!(text.find("X-Porcelain-App").unwrap() < text.find("[Desktop Action").unwrap());
        entry.change("Icon", |_| None);
        assert_eq!(entry.get("Icon"), None);
        assert!(Entry::read("nothing").is_none());
    }

    #[test]
    fn quotes_only_what_needs_it() {
        assert_eq!(quoted("debian/discord"), "debian/discord");
        assert_eq!(quoted("a b"), "\"a b\"");
    }
}
