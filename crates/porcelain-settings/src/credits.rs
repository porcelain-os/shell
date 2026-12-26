//! Who and what Porcelain is made with. It is a plain text file in the porcelain-os repository,
//! which comes with the system, so that it can be changed without touching this program.
//!
//! ```text
//! // A note, which nobody sees in Settings.
//! # Built on
//! niri: The window system ours grew from
//! ```

use std::fs;
use std::path::Path;

pub const FILE: &str = "/usr/share/porcelain/credits";
/// A longer line would be cut off on the page.
const LONGEST: usize = 60;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Group {
    pub name: String,
    /// Each with what it is, which can be empty.
    pub rows: Vec<(String, String)>,
}

/// What can be shown. A group with nothing in it is left out.
pub fn parse(text: &str) -> Vec<Group> {
    let mut groups = vec![Group::default()];
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with("//") {
            continue;
        }
        if let Some(name) = line.strip_prefix('#') {
            groups.push(Group {
                name: name.trim_matches(['#', ' ']).into(),
                rows: Vec::new(),
            });
            continue;
        }
        let (name, what) = line.split_once(": ").unwrap_or((line, ""));
        let row = (name.trim().trim_end_matches(':').into(), what.trim().into());
        if let Some(group) = groups.last_mut() {
            group.rows.push(row);
        }
    }
    groups.retain(|group| !group.rows.is_empty());
    groups
}

/// The credits of this system. Nothing if the file isn't there.
pub fn read() -> Vec<Group> {
    match fs::read_to_string(FILE) {
        Ok(text) => parse(&text),
        Err(err) => {
            log::warn!("no credits: {err}");
            Vec::new()
        }
    }
}

/// For the build of the system: says what is wrong with the file, before anyone gets it.
pub fn check(path: &Path) -> anyhow::Result<()> {
    let text = fs::read_to_string(path)?;
    let groups = parse(&text);
    anyhow::ensure!(!groups.is_empty(), "there is nothing in the credits");
    let mut wrong = Vec::new();
    for group in &groups {
        for (name, what) in &group.rows {
            let length = name.chars().count() + what.chars().count();
            if name.is_empty() {
                wrong.push(format!("“{what}” has no name in front"));
            } else if name.contains(':') {
                wrong.push(format!("“{name}” needs a space after the colon"));
            } else if length > LONGEST {
                wrong.push(format!(
                    "“{name}” is too long: {length} letters with what comes after it, and there is \
                     room for {LONGEST}"
                ));
            }
        }
    }
    anyhow::ensure!(wrong.is_empty(), "{}", wrong.join("\n"));
    let rows: usize = groups.iter().map(|group| group.rows.len()).sum();
    println!("{rows} credits in {} groups", groups.len());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(name: &str, rows: &[(&str, &str)]) -> Group {
        let rows = rows.iter().map(|&(name, what)| (name.into(), what.into()));
        Group {
            name: name.into(),
            rows: rows.collect(),
        }
    }

    #[test]
    fn reads_groups_and_rows() {
        let text = "// a note\n\n# Built on\nniri: The window system: ours\r\n  Slint:Apps\n\n\
                    #Empty\n## People ##\nAnna\nBen:\n";
        assert_eq!(
            parse(text),
            [
                group(
                    "Built on",
                    &[("niri", "The window system: ours"), ("Slint:Apps", "")]
                ),
                group("People", &[("Anna", ""), ("Ben", "")]),
            ]
        );
        assert_eq!(
            parse("Feather: Icons"),
            [group("", &[("Feather", "Icons")])]
        );
        assert!(parse("").is_empty());
    }

    #[test]
    fn finds_what_is_wrong() {
        let file = std::env::temp_dir().join(format!("credits-{}", std::process::id()));
        let check = |text: &str| {
            fs::write(&file, text).unwrap();
            check(&file).map_err(|err| err.to_string())
        };
        assert!(check("# People\nAnna: Logo\nBen\n").is_ok());
        assert!(check("# People\n").is_err());
        assert!(
            check("# People\nAnna:Logo\n")
                .unwrap_err()
                .contains("space")
        );
        assert!(check(": Logo\n").is_err());
        let long = format!("Anna: {}\n", "a".repeat(LONGEST));
        assert!(check(&long).unwrap_err().contains("too long"));
        fs::remove_file(&file).unwrap();
    }
}
