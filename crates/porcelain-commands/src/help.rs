//! What each command does and how, for `help` in the Terminal (`data/profile/porcelain-help.sh`)
//! and each command's own `--help`. The texts are in the commands, next to what they tell about.

use std::fmt::Write as _;
use std::process::ExitCode;

use crate::{COMMANDS, ui};

pub struct Help {
    pub name: &'static str,
    /// A few words, for the list.
    pub short: &'static str,
    pub usage: &'static str,
    /// What the few words don't say.
    pub more: &'static str,
    /// Each with what it does.
    pub options: &'static [(&'static str, &'static str)],
    pub examples: &'static [(&'static str, &'static str)],
}

impl Help {
    pub fn page(&self) -> String {
        let mut page = format!(
            "{}: {}\n\n    {}\n",
            ui::bold(self.name),
            self.short,
            self.usage
        );
        let mut part = |text: &str| write!(page, "\n{text}").expect("a string takes everything");
        if !self.more.is_empty() {
            part(&format!("{}\n", self.more));
        }
        if !self.options.is_empty() {
            part(&columns(self.options, "    "));
        }
        if !self.examples.is_empty() {
            part(&format!("Examples\n{}", columns(self.examples, "    ")));
        }
        page
    }
}

fn columns(rows: &[(&str, &str)], indent: &str) -> String {
    let width = rows.iter().map(|(left, _)| left.chars().count()).max();
    let width = width.unwrap_or_default();
    let mut text = String::new();
    for (left, right) in rows {
        // Spaces outside of the style, which a column can't count.
        let gap = " ".repeat(width - left.chars().count() + 2);
        writeln!(text, "{indent}{}{gap}{right}", ui::bold(left))
            .expect("a string takes everything");
    }
    text
}

/// The part of bash's `help` that is ours. Fails without a word when there is something left for
/// bash's own.
pub fn run(args: &[String]) -> anyhow::Result<ExitCode> {
    if args.is_empty() {
        let list: Vec<_> = COMMANDS
            .iter()
            .map(|(help, _)| (help.name, help.short))
            .collect();
        print!("{}\n{}", ui::bold("Porcelain OS"), columns(&list, " "));
        return Ok(ExitCode::SUCCESS);
    }
    let Some((form, words)) = parse(args) else {
        return Ok(ExitCode::FAILURE);
    };
    let mut rest = words.is_empty();
    let mut first = true;
    for word in words {
        let Some((help, _)) = COMMANDS.iter().find(|(help, _)| help.name == word) else {
            rest = true;
            continue;
        };
        match form {
            Form::Short => println!("{} - {}", help.name, help.short),
            Form::Usage => println!("{}: {}", help.name, help.usage),
            Form::Page if first => print!("{}", help.page()),
            Form::Page => print!("\n{}", help.page()),
        }
        first = false;
    }
    Ok(if rest {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Form {
    Page,
    /// `-d`
    Short,
    /// `-s`
    Usage,
}

/// The options of bash's help. None for others, which it complains about itself.
fn parse(args: &[String]) -> Option<(Form, &[String])> {
    let mut form = Form::Page;
    let mut words = args;
    while let [first, rest @ ..] = words {
        let Some(flags) = first.strip_prefix('-').filter(|flags| !flags.is_empty()) else {
            break;
        };
        words = rest;
        if flags == "-" {
            break;
        }
        for flag in flags.chars() {
            form = match (flag, form) {
                ('d', _) | ('s', Form::Short) => Form::Short,
                ('s', _) => Form::Usage,
                ('m', form) => form,
                _ => return None,
            };
        }
    }
    Some((form, words))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_a_terminal() {
        for (help, _) in &COMMANDS {
            let page = help.page();
            for line in page.lines() {
                assert!(line.chars().count() <= 80, "{line}");
            }
            assert!(help.usage.starts_with(help.name), "{}", help.usage);
            assert!(help.short.len() < 60 && !help.short.ends_with('.'));
            for (example, _) in help.examples {
                assert!(example.contains(help.name), "{example}");
            }
        }
        assert!(COMMANDS.is_sorted_by_key(|(help, _)| help.name));
    }

    #[test]
    fn takes_bashs_options() {
        let of = |text: &str| {
            let args: Vec<String> = text.split(' ').map(str::to_owned).collect();
            parse(&args).map(|(form, words)| (form, words.join(" ")))
        };
        assert_eq!(of("open cd"), Some((Form::Page, "open cd".into())));
        assert_eq!(of("-d open"), Some((Form::Short, "open".into())));
        assert_eq!(of("-s open"), Some((Form::Usage, "open".into())));
        assert_eq!(of("-ds -m open"), Some((Form::Short, "open".into())));
        assert_eq!(of("-- open"), Some((Form::Page, "open".into())));
        assert_eq!(of("-x open"), None);
    }
}
