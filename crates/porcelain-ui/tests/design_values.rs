//! Every color, size and timing the shell draws with comes from Porcelain's design tokens
//! (`crates/porcelain-theme`, through `porcelain_ui::theme`). This test reads the shell's source
//! and fails on a design value written into it: a hex color, a hand-made `Color`, a literal
//! duration, or a size, amount or time constant set to a number.
//!
//! A number that isn't design (a D-Bus timeout, frame pacing, a buffer size) says so with
//! `// not a design value` at the end of its line or on the line above. Tests (`#[cfg(test)]`
//! modules and `tests/`) are not checked.
//!
//! The apps' windows (`ui/*.slint`) are checked too: no hex color, and no size or time other than
//! zero, a hairline's one pixel and the unit `1ms`. The same marker works there. Two places differ:
//! `porcelain-theme` is the generated values themselves, and the gallery, which isn't part of the
//! desktop, may size its own samples; its colors still come from the tokens.

use std::path::{Path, PathBuf};

const MARKER: &str = "not a design value";

fn files(dir: &Path, extension: &str, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            files(&path, extension, out);
        } else if path.extension().is_some_and(|e| e == extension) {
            out.push(path);
        }
    }
}

/// The line without a trailing `//` comment (one outside a string).
fn code(line: &str) -> &str {
    let mut in_string = false;
    let bytes = line.as_bytes();
    for i in 0..bytes.len() {
        match bytes[i] {
            b'"' if i == 0 || bytes[i - 1] != b'\\' => in_string = !in_string,
            b'/' if !in_string && bytes.get(i + 1) == Some(&b'/') => return &line[..i],
            _ => {}
        }
    }
    line
}

fn starts_with_number(text: &str) -> bool {
    let text = text.trim_start().trim_start_matches('-');
    text.starts_with(|c: char| c.is_ascii_digit())
}

/// Why `code` holds a design value, if it does.
fn design_value(code: &str) -> Option<&'static str> {
    let bytes = code.as_bytes();
    for i in 0..bytes.len().saturating_sub(1) {
        if bytes[i] == b'0' && bytes[i + 1] == b'x' {
            let digits = code[i + 2..]
                .chars()
                .take_while(char::is_ascii_hexdigit)
                .count();
            if digits >= 6 {
                return Some("a hex color");
            }
        }
    }
    if code.contains("Color::hex(") || code.contains("Color::white(") {
        return Some("a color of its own");
    }
    // A `Color { r: .., .. }` literal, not `impl .. for Color {` or `-> Color {`.
    for (at, _) in code.match_indices("Color {") {
        let fields = code[at + "Color {".len()..].trim_start();
        if ["r:", "g:", "b:", "a:", ".."]
            .iter()
            .any(|f| fields.starts_with(f))
        {
            return Some("a color of its own");
        }
    }
    for call in [
        "from_millis(",
        "from_secs(",
        "from_secs_f64(",
        "from_secs_f32(",
    ] {
        if let Some(at) = code.find(call)
            && starts_with_number(&code[at + call.len()..])
        {
            return Some("a duration of its own");
        }
    }
    let declaration = code.trim_start().trim_start_matches("pub ").trim_start();
    if let Some(rest) = declaration.strip_prefix("const ")
        && let Some((name, rest)) = rest.split_once(':')
        && let Some((ty, value)) = rest.split_once('=')
    {
        let ty = ty.trim();
        let number = starts_with_number(value);
        if number && (ty == "f64" || ty == "f32") {
            return Some("a size or amount of its own");
        }
        if number && name.trim().ends_with("_MS") {
            return Some("a time of its own");
        }
    }
    None
}

#[test]
fn the_shell_draws_only_with_design_tokens() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut rust = Vec::new();
    for entry in std::fs::read_dir(&crates).unwrap().flatten() {
        if entry.file_name() != "porcelain-theme" {
            files(&entry.path().join("src"), "rs", &mut rust);
        }
    }
    rust.sort();
    assert!(rust.len() > 10, "found too few source files: {rust:?}");

    let mut found = Vec::new();
    for file in &rust {
        let text = std::fs::read_to_string(file).unwrap();
        let mut previous = "";
        for (n, line) in text.lines().enumerate() {
            if line.starts_with("#[cfg(test)]") {
                break;
            }
            let allowed = line.contains(MARKER)
                || (previous.trim_start().starts_with("//") && previous.contains(MARKER));
            previous = line;
            if allowed || line.trim_start().starts_with("//") {
                continue;
            }
            if let Some(why) = design_value(code(line)) {
                let path = file.strip_prefix(&crates).unwrap_or(file);
                found.push(format!(
                    "{}:{}: {why}: {}",
                    path.display(),
                    n + 1,
                    line.trim()
                ));
            }
        }
    }
    assert!(
        found.is_empty(),
        "Design values written into the shell; take them from porcelain_ui::theme (the design \
         tokens) instead, or mark a non-design number with `// {MARKER}`:\n{}",
        found.join("\n")
    );
}

/// Why a line of a `.slint` file holds a design value, if it does.
fn slint_design_value(code: &str) -> Option<&'static str> {
    if let Some(at) = code.find('#')
        && code[at + 1..].starts_with(|c: char| c.is_ascii_hexdigit())
    {
        return Some("a hex color");
    }
    let mut rest = code;
    while let Some(at) = rest.find(|c: char| c.is_ascii_digit()) {
        let part_of_a_name = rest[..at].ends_with(|c: char| c.is_alphanumeric() || c == '-')
            && !rest[..at].ends_with(" -");
        let number_end = rest[at..]
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .map_or(rest.len(), |end| at + end);
        let number = &rest[at..number_end];
        let unit: String = rest[number_end..]
            .chars()
            .take_while(char::is_ascii_alphabetic)
            .collect();
        if !part_of_a_name {
            let hairline = number == "1" && matches!(unit.as_str(), "px" | "phx");
            match unit.as_str() {
                "px" | "phx" | "pt" | "rem" | "cm" | "mm" | "in" if number != "0" && !hairline => {
                    return Some("a size of its own");
                }
                "ms" | "s" if number != "0" && (number, unit.as_str()) != ("1", "ms") => {
                    return Some("a time of its own");
                }
                _ => {}
            }
        }
        rest = &rest[number_end..];
    }
    None
}

#[test]
fn the_apps_windows_draw_only_with_design_tokens() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut windows = Vec::new();
    files(&crates, "slint", &mut windows);
    assert!(!windows.is_empty(), "found no windows");
    let mut found = Vec::new();
    for file in &windows {
        let path = file.strip_prefix(&crates).unwrap_or(file);
        if path.starts_with("porcelain-theme") {
            continue;
        }
        let samples = path.starts_with("porcelain-gallery");
        let text = std::fs::read_to_string(file).unwrap();
        for (n, line) in text.lines().enumerate() {
            if line.contains(MARKER) {
                continue;
            }
            if let Some(why) = slint_design_value(code(line))
                && !(samples && why == "a size of its own")
            {
                found.push(format!(
                    "{}:{}: {why}: {}",
                    path.display(),
                    n + 1,
                    line.trim()
                ));
            }
        }
    }
    assert!(
        found.is_empty(),
        "Design values written into a window; take them from Tokens (the design tokens):\n{}",
        found.join("\n")
    );
}

#[test]
fn the_check_catches_design_values_in_windows() {
    for (line, why) in [
        ("color: #223149;", "a hex color"),
        ("width: 12px;", "a size of its own"),
        ("x: -1.5px + 1px;", "a size of its own"),
        ("duration: 150ms;", "a time of its own"),
    ] {
        assert_eq!(slint_design_value(line), Some(why), "{line}");
    }
    for line in [
        "width: 100%;",
        "border-width: 1px;",
        "x: 0px;",
        "scale: 1px / 1phx;",
        "time: animation-tick() / 1ms;",
        "font-weight: 500;",
        "y: -1 * root.row;",
        "height: Tokens.h1px-name;",
    ] {
        assert_eq!(slint_design_value(line), None, "{line}");
    }
}

#[test]
fn the_check_catches_design_values() {
    assert_eq!(
        design_value("const GAP: f64 = 12.;"),
        Some("a size or amount of its own")
    );
    assert_eq!(
        design_value("pub const FADE_MS: u64 = 150;"),
        Some("a time of its own")
    );
    assert_eq!(
        design_value("let c = Color::hex(0x223149);"),
        Some("a hex color")
    );
    assert_eq!(
        design_value("x.fade(Color::white(0.5))"),
        Some("a color of its own")
    );
    assert_eq!(
        design_value("let c = Color { a: 0.5, ..text };"),
        Some("a color of its own")
    );
    assert_eq!(design_value("impl ColorKey for Color {"), None);
    assert_eq!(design_value("pub fn background(self) -> Color {"), None);
    assert_eq!(
        design_value("Duration::from_millis(220)"),
        Some("a duration of its own")
    );
    assert_eq!(design_value("const GAP: f64 = bar::GAP;"), None);
    assert_eq!(
        design_value("Duration::from_millis(token::MOVE_MS as u64)"),
        None
    );
    assert_eq!(design_value("const FLAGS: u32 = 0x100;"), None);
    assert_eq!(
        code("let url = \"https://x\"; // note"),
        "let url = \"https://x\"; "
    );
}
