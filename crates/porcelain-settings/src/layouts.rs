//! The keyboard layouts there are, with readable names, from xkeyboard-config (the data that
//! niri and every app turn key presses into letters with).

use std::fs;

use anyhow::Context as _;
use porcelain_ui::config::Layout;
use porcelain_ui::niri;
use serde_json::json;

const LIST: &str = "/usr/share/X11/xkb/rules/evdev.lst";

/// A layout to choose, such as "Czech (QWERTY)".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub layout: Layout,
    pub name: String,
}

/// Every layout and variant, by name. Reads the list from disk, so keep the result while a page
/// shows it.
pub fn all() -> anyhow::Result<Vec<Choice>> {
    let text = fs::read_to_string(LIST).with_context(|| format!("can't read {LIST}"))?;
    let mut choices = parse(&text);
    choices.sort_by_cached_key(|choice| choice.name.to_lowercase());
    Ok(choices)
}

/// The names of the layouts in use now, and which of them is on. With no layouts in the settings
/// file, this is the one chosen in the installer.
pub fn current() -> anyhow::Result<(Vec<String>, usize)> {
    let reply = niri::request(&json!("KeyboardLayouts"))?;
    let layouts = &reply["KeyboardLayouts"];
    let names = serde_json::from_value(layouts["names"].clone()).context("no layout names")?;
    let index = layouts["current_idx"].as_u64().unwrap_or(0) as usize;
    Ok((names, index))
}

/// The list has a section for each kind ("! layout", "! variant"), with lines like
/// "  cz              Czech" and "  qwerty          cz: Czech (QWERTY)".
fn parse(text: &str) -> Vec<Choice> {
    let mut section = "";
    let mut choices = Vec::new();
    for line in text.lines() {
        if let Some(name) = line.strip_prefix('!') {
            section = name.trim();
            continue;
        }
        let Some((code, rest)) = line.trim().split_once(char::is_whitespace) else {
            continue;
        };
        let rest = rest.trim();
        let (layout, variant, name) = match section {
            "layout" => (code, "", rest),
            "variant" => match rest.split_once(':') {
                Some((layout, name)) => (layout, code, name.trim()),
                None => continue,
            },
            _ => continue,
        };
        choices.push(Choice {
            layout: Layout {
                layout: layout.to_owned(),
                variant: variant.to_owned(),
            },
            name: name.to_owned(),
        });
    }
    choices
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_layouts_and_variants() {
        let choices = parse(
            "! model\n  pc105           Generic 105-key PC\n\n\
             ! layout\n  us              English (US)\n  cz              Czech\n  custom\n\n\
             ! variant\n  qwerty          cz: Czech (QWERTY)\n  euro            us: English (US, euro on 5)\n\n\
             ! option\n  grp             Switching to another layout\n",
        );
        let found: Vec<_> = choices
            .iter()
            .map(|c| (&*c.layout.layout, &*c.layout.variant, &*c.name))
            .collect();
        assert_eq!(
            found,
            [
                ("us", "", "English (US)"),
                ("cz", "", "Czech"),
                ("cz", "qwerty", "Czech (QWERTY)"),
                ("us", "euro", "English (US, euro on 5)"),
            ]
        );
    }
}
