//! Appearance settings: dark mode, Reduce transparency and Reduce motion.
//!
//! Until Porcelain has a settings app, they live in niri's config, which the compositor's own
//! title bars read too:
//!
//! ```kdl
//! porcelain {
//!     dark-mode
//!     reduce-transparency
//!     reduce-motion
//! }
//! ```
//!
//! The bar finds the config file the way niri does and watches it with inotify, so a change
//! applies at once, without polling.

use std::env;
use std::fs;
use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::path::PathBuf;

use rustix::fs::inotify::{self, CreateFlags, WatchFlags};

use crate::theme::Appearance;

/// niri's config file, found the way niri finds it.
pub fn config_path() -> PathBuf {
    if let Some(path) = env::var_os("NIRI_CONFIG").filter(|p| !p.is_empty()) {
        return PathBuf::from(path);
    }
    let user = user_config_dir().join("niri/config.kdl");
    if user.exists() {
        return user;
    }
    PathBuf::from("/etc/niri/config.kdl")
}

pub fn user_config_dir() -> PathBuf {
    env::var_os("XDG_CONFIG_HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .unwrap_or_else(|| PathBuf::from("/nonexistent"))
}

/// Reads the appearance settings. A missing or unreadable config means the defaults.
pub fn load() -> Appearance {
    let path = config_path();
    match fs::read_to_string(&path) {
        Ok(text) => parse(&text),
        Err(err) => {
            log::debug!("can't read {}: {err}", path.display());
            Appearance::default()
        }
    }
}

/// Watches the directories that can hold niri's config.
pub struct Watcher {
    fd: OwnedFd,
}

impl Watcher {
    pub fn new() -> io::Result<Self> {
        let fd = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK)?;
        let watcher = Self { fd };
        watcher.add_watches();
        Ok(watcher)
    }

    /// Watches every directory that exists now. Editors replace files, so this watches the
    /// directories, not the files.
    fn add_watches(&self) {
        let flags = WatchFlags::CLOSE_WRITE
            | WatchFlags::MOVED_TO
            | WatchFlags::MOVED_FROM
            | WatchFlags::CREATE
            | WatchFlags::DELETE
            | WatchFlags::ONLYDIR;
        let user = user_config_dir();
        let mut dirs = vec![user.join("niri"), user, PathBuf::from("/etc/niri")];
        if let Some(parent) = env::var_os("NIRI_CONFIG")
            .filter(|p| !p.is_empty())
            .and_then(|p| PathBuf::from(p).parent().map(PathBuf::from))
        {
            dirs.push(parent);
        }
        for dir in dirs {
            // Fails for directories that don't exist (yet); that's fine.
            let _ = inotify::add_watch(&self.fd, &dir, flags);
        }
    }

    /// Drains pending events. Call when the fd is readable, then reload the settings.
    pub fn drain(&self) {
        let mut buf = [0u8; 4096];
        while let Ok(n) = rustix::io::read(&self.fd, &mut buf) {
            if n == 0 {
                break;
            }
        }
        // ~/.config/niri may have just been created.
        self.add_watches();
    }
}

impl AsFd for Watcher {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }
}

/// Reads the `porcelain {}` section of a niri config.
///
/// This is a small KDL reader, enough for flags in one section: it skips strings, comments and
/// `/-` commented-out nodes, and later values win, as in niri.
pub fn parse(text: &str) -> Appearance {
    let tokens = tokenize(text);
    let mut pos = 0;
    let nodes = parse_nodes(&tokens, &mut pos, false);

    let mut appearance = Appearance::default();
    for node in nodes.iter().filter(|n| n.name == "porcelain") {
        for child in &node.children {
            let value = match child.args.first().map(String::as_str) {
                None | Some("true" | "#true") => true,
                Some("false" | "#false") => false,
                Some(_) => continue,
            };
            match child.name.as_str() {
                "dark-mode" => appearance.dark_mode = value,
                "reduce-transparency" => appearance.reduce_transparency = value,
                "reduce-motion" => appearance.reduce_motion = value,
                _ => {}
            }
        }
    }
    appearance
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Word(String),
    Str,
    Open,
    Close,
    End,
    SlashDash,
}

fn tokenize(text: &str) -> Vec<Token> {
    let chars: Vec<char> = text.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        match c {
            '\n' | ';' => {
                tokens.push(Token::End);
                i += 1;
            }
            '{' => {
                tokens.push(Token::Open);
                i += 1;
            }
            '}' => {
                tokens.push(Token::Close);
                i += 1;
            }
            '/' if next == Some('/') => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            }
            '/' if next == Some('*') => {
                let mut depth = 0;
                while i < chars.len() {
                    if chars[i] == '/' && chars.get(i + 1) == Some(&'*') {
                        depth += 1;
                        i += 2;
                    } else if chars[i] == '*' && chars.get(i + 1) == Some(&'/') {
                        depth -= 1;
                        i += 2;
                        if depth == 0 {
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
            }
            '/' if next == Some('-') => {
                tokens.push(Token::SlashDash);
                i += 2;
            }
            '\\' => {
                // Line continuation.
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
                i += 1;
            }
            '"' => {
                i = skip_string(&chars, i);
                tokens.push(Token::Str);
            }
            c if c.is_whitespace() => i += 1,
            _ => {
                let start = i;
                while i < chars.len() {
                    let c = chars[i];
                    if c.is_whitespace() || matches!(c, '{' | '}' | ';' | '"' | '\\') {
                        break;
                    }
                    // A raw string, as a value (r#"..."#) or a property (key=r#"..."#).
                    if c == 'r'
                        && matches!(chars.get(i + 1), Some('#' | '"'))
                        && (i == start || chars[i - 1] == '=')
                    {
                        i = skip_raw_string(&chars, i);
                        continue;
                    }
                    if c == '/' && matches!(chars.get(i + 1), Some('/' | '*' | '-')) {
                        break;
                    }
                    i += 1;
                }
                if chars.get(i) == Some(&'"') {
                    // key="value": the property's value is part of this word.
                    i = skip_string(&chars, i);
                }
                tokens.push(Token::Word(chars[start..i].iter().collect()));
            }
        }
    }
    tokens
}

/// Skips a quoted string starting at `start` (the opening quote). Returns the index after it.
fn skip_string(chars: &[char], start: usize) -> usize {
    let mut i = start + 1;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 2,
            '"' => return i + 1,
            _ => i += 1,
        }
    }
    i
}

/// Skips a raw string starting at `start` (the `r`). Returns the index after it.
fn skip_raw_string(chars: &[char], start: usize) -> usize {
    let mut i = start + 1;
    let mut hashes = 0;
    while chars.get(i) == Some(&'#') {
        hashes += 1;
        i += 1;
    }
    if chars.get(i) != Some(&'"') {
        return i;
    }
    i += 1;
    while i < chars.len() {
        if chars[i] == '"' && (1..=hashes).all(|k| chars.get(i + k) == Some(&'#')) {
            return i + 1 + hashes;
        }
        i += 1;
    }
    i
}

#[derive(Debug, Default)]
struct Node {
    name: String,
    args: Vec<String>,
    children: Vec<Node>,
}

/// Parses nodes until the end or, inside a block, its closing brace.
fn parse_nodes(tokens: &[Token], pos: &mut usize, in_block: bool) -> Vec<Node> {
    let mut nodes = Vec::new();
    while *pos < tokens.len() {
        match &tokens[*pos] {
            Token::End => *pos += 1,
            Token::Close => {
                *pos += 1;
                if in_block {
                    return nodes;
                }
            }
            Token::SlashDash => {
                *pos += 1;
                // Skip blank lines between /- and its node, then the node.
                while tokens.get(*pos) == Some(&Token::End) {
                    *pos += 1;
                }
                let _ = parse_node(tokens, pos);
            }
            _ => {
                if let Some(node) = parse_node(tokens, pos) {
                    nodes.push(node);
                }
            }
        }
    }
    nodes
}

/// Parses one node: its name, arguments and children block.
fn parse_node(tokens: &[Token], pos: &mut usize) -> Option<Node> {
    let mut node = Node::default();
    match tokens.get(*pos)? {
        Token::Word(name) => node.name = name.clone(),
        Token::Open => {
            // A block with no node name; parse and drop it.
            *pos += 1;
            parse_nodes(tokens, pos, true);
            return None;
        }
        _ => {}
    }
    *pos += 1;

    let mut skip_next = false;
    while let Some(token) = tokens.get(*pos) {
        match token {
            Token::End => {
                *pos += 1;
                break;
            }
            Token::Close => break,
            Token::SlashDash => {
                skip_next = true;
                *pos += 1;
            }
            Token::Open => {
                *pos += 1;
                let children = parse_nodes(tokens, pos, true);
                if !std::mem::take(&mut skip_next) {
                    node.children.extend(children);
                }
            }
            Token::Word(word) => {
                if !std::mem::take(&mut skip_next) && !word.contains('=') {
                    node.args.push(word.clone());
                }
                *pos += 1;
            }
            Token::Str => {
                skip_next = false;
                *pos += 1;
            }
        }
    }
    Some(node)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_without_a_section() {
        assert_eq!(parse("layout { gaps 16 }"), Appearance::default());
    }

    #[test]
    fn reads_flags() {
        let a = parse("porcelain {\n    dark-mode\n    reduce-transparency\n}\n");
        assert!(a.dark_mode && a.reduce_transparency && !a.reduce_motion);
        assert!(parse("porcelain { reduce-motion; }").reduce_motion);
    }

    #[test]
    fn reads_explicit_values_and_later_wins() {
        let a = parse("porcelain { dark-mode true; }\nporcelain { dark-mode false; }");
        assert!(!a.dark_mode);
        let a = parse("porcelain { dark-mode #true; }");
        assert!(a.dark_mode);
    }

    #[test]
    fn ignores_comments() {
        let a = parse(
            "// porcelain { dark-mode }\n\
             /* porcelain { dark-mode } */\n\
             /-porcelain { dark-mode }\n\
             porcelain {\n    // dark-mode\n    /-reduce-transparency\n}\n",
        );
        assert_eq!(a, Appearance::default());
    }

    #[test]
    fn ignores_strings_with_braces() {
        let a = parse(
            "spawn-sh-at-startup \"echo } {\"\n\
             window-rule { match app-id=r#\"^foo{\"$\"#; }\n\
             screenshot-path \"~/a // b\"\n\
             porcelain { dark-mode; }\n",
        );
        assert!(a.dark_mode);
        assert!(!a.reduce_transparency);
    }

    #[test]
    fn nested_porcelain_names_dont_count() {
        let a = parse("layout { porcelain { dark-mode; } }");
        assert!(!a.dark_mode);
    }

    #[test]
    fn reads_the_shipped_config() {
        // The image's config has no porcelain section yet: light mode, glass.
        let text = include_str!("../tests/data/niri-config.kdl");
        assert_eq!(parse(text), Appearance::default());
        let with = format!("{text}\nporcelain {{\n    dark-mode\n}}\n");
        assert!(parse(&with).dark_mode);
    }
}
