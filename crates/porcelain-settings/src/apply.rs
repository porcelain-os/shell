//! Brings settings to niri: from the settings daemon, and on the login screen.

use porcelain_ui::config::{self, Input, Settings};
use porcelain_ui::niri;
use serde_json::{Value, json};

use crate::{displays, layouts};

/// The mouse, touchpad and keyboard. Layouts that don't exist are left out.
pub fn input(mut input: Input) -> anyhow::Result<Value> {
    if !input.keyboard.layouts.is_empty() {
        match layouts::all() {
            Ok(all) => input.keyboard.layouts.retain(|layout| {
                let known = all.iter().any(|choice| choice.layout == *layout);
                if !known {
                    log::warn!("there is no keyboard layout {layout:?}");
                }
                known
            }),
            Err(err) => log::warn!("can't check the keyboard layouts: {err:#}"),
        }
        input.keyboard.layouts.truncate(config::MAX_LAYOUTS);
    }
    // The installer's layouts keep the installer's shortcut, until another one is picked.
    if !input.keyboard.layouts.is_empty() {
        input.keyboard.switch_shortcut.get_or_insert_default();
    }
    niri::request(&json!({ "SetInput": input }))
}

/// The display settings, where they differ from what niri shows now.
pub fn displays(settings: &Settings) {
    let outputs = match displays::outputs() {
        Ok(outputs) => outputs,
        Err(err) => {
            log::warn!("can't list the displays: {err:#}");
            return;
        }
    };
    for (name, display) in &settings.displays {
        let Some(output) = outputs.get(name) else {
            continue;
        };
        for change in displays::changes(output, display) {
            log::info!("{name}: {change:?}");
            let request = json!({
                "Output": { "output": name, "action": change.action() }
            });
            if let Err(err) = niri::request(&request) {
                log::warn!("can't change {name}: {err:#}");
            }
        }
    }
}
