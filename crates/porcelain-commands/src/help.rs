//! What each command does and how, for `help` in the Terminal (`data/profile/porcelain-help.sh`)
//! and each command's own `--help`. The texts are in the commands, next to what they tell about.

use std::fmt::Write as _;
use std::process::ExitCode;

use crate::COMMANDS;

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
        let mut page = format!("{}: {}\n\n    {}\n", self.name, self.short, self.usage);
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
        writeln!(text, "{indent}{left:width$}  {right}").expect("a string takes everything");
    }
    text
}

/// bash's whole list with our commands in it, drawn exactly as bash draws it. `said` is what its own
/// `help` says, `usages` what `help -s '*'` does, `off` what `enable -n` does.
fn list(ours: &[&Help], columns: usize, said: &str, usages: &str, off: &str) -> Option<String> {
    let intro = &said[..said.rfind("\n\n")? + 2];
    let mut all: Vec<(&str, &str)> = usages
        .lines()
        .filter_map(|line| line.split_once(": "))
        .collect();
    for help in ours {
        let after = |(name, _): &(&str, &str)| *name > help.name;
        let at = all.iter().position(after).unwrap_or(all.len());
        all.insert(at, (help.name, help.usage));
    }
    // As in bash's `help.def`, with its limits.
    let width = match (columns / 2).min(128) {
        0..=3 => 40,
        width => width,
    };
    let cell = |(name, usage): &(&str, &str), room: usize| {
        let is_off = off
            .lines()
            .any(|line| line.strip_prefix("enable -n ") == Some(name));
        let mut cell = String::from(if is_off { "*" } else { " " });
        let length = usage.chars().count();
        // bash has this quirk where a text just about fits.
        let room = if length == width - 3 { room - 1 } else { room };
        cell.extend(usage.chars().take(room));
        if length > room {
            cell.push('>');
        }
        cell
    };
    let height = all.len().div_ceil(2);
    let mut text = String::from(intro);
    for row in 0..height {
        let left = cell(&all[row], width - 3);
        // bash cuts the right column a letter earlier.
        match all.get(row + height) {
            Some(right) => writeln!(text, "{left:width$}{}", cell(right, width - 4)),
            None => writeln!(text, "{left}"),
        }
        .expect("a string takes everything");
    }
    Some(text)
}

/// bash's `help` with our commands. Fails without a word when there is something left for bash's own.
pub fn run(args: &[String]) -> anyhow::Result<ExitCode> {
    if let [list_, columns, said, usages, off] = args
        && list_ == "--list"
    {
        let columns = columns.parse().unwrap_or(80); // not a design value
        let ours = COMMANDS.each_ref().map(|(help, _)| help);
        let Some(list) = list(&ours, columns, said, usages, off) else {
            return Ok(ExitCode::FAILURE);
        };
        print!("{list}");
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
    use std::process::Command;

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
    fn ours_are_in_bashs_list() {
        let said = "GNU bash\nA star (*) next to a name\n\n (( expression ))\n";
        let usages = "Shell commands matching keyword `*'\n\n((: (( expression ))\n.: . filename\n\
            alias: alias [-p] [name[=value] ... ]\ncd: cd [dir]\n{ ... }: { COMMANDS ; }";
        let ours = COMMANDS.each_ref().map(|(help, _)| help);
        let text = list(&ours, 50, said, usages, "enable -n cd\n").unwrap();
        assert!(text.starts_with("GNU bash\nA star (*) next to a name\n\n (( expression ))"));
        assert!(!text.contains("Porcelain") && !text.contains("matching"));
        let shown = &text[said.rfind("\n\n").unwrap() + 2..];
        let left = shown
            .lines()
            .map(|line| line.chars().take(25).collect::<String>());
        let right = shown
            .lines()
            .map(|line| line.chars().skip(25).collect::<String>());
        let all: Vec<_> = left.chain(right).collect();
        let at = |start: &str| all.iter().position(|cell| cell.starts_with(start)).unwrap();
        assert!(at(" . filename") < at(" about") && at(" about") < at(" alias"));
        assert!(at(" alias [-p]") < at(" brew") && at(" brew") < at("*cd"));
        assert!(at("*cd") < at(" ereset") && at(" update") < at(" { COMM"));
        assert!(all.iter().all(|cell| cell.chars().count() <= 25));
    }

    #[test]
    fn without_ours_it_is_bashs_own() {
        for columns in 16..=300 {
            let bash = |line: &str| {
                let line = format!("COLUMNS={columns}; enable -n cd ulimit; {line}");
                let bash = Command::new("bash")
                    .args(["--norc", "--noprofile", "-c", &line])
                    .env("LC_ALL", "C.UTF-8")
                    .output()
                    .unwrap();
                String::from_utf8(bash.stdout).unwrap()
            };
            // `$(...)` takes the last line's end away, as in porcelain-help.sh.
            let said = bash("help");
            let (usages, off) = (bash("help -s '*'"), bash("enable -n"));
            let ours = list(&[], columns, said.trim_end(), usages.trim_end(), &off);
            assert_eq!(ours.unwrap(), said, "{columns} columns");
        }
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
