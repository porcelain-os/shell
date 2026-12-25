//! Whether the computer has a touchpad now: built in, or on a keyboard or a trackpad that was
//! plugged in. The kernel describes its input devices in files anyone may read, and devices that
//! come and go change a folder, so this needs neither udev's library nor access to the devices.
//!
//! What a touchpad can do is for niri to say: libinput knows many whose description is wrong.

use std::fs;
use std::io;
use std::os::fd::{AsFd, BorrowedFd};
use std::path::PathBuf;
use std::time::Duration;

use anyhow::Context as _;
use porcelain_ui::config::{RightClick, Watcher};
use porcelain_ui::niri;
use serde::Deserialize;
use serde_json::json;

/// Tests put a folder here, with a `dev/input` and a `sys/class/input` of their own.
const ROOT: &str = "PORCELAIN_DEVICES";

// From the kernel's input-event-codes.h.
const PROP_DIRECT: usize = 0x01;
const ABS_X: usize = 0x00;
const ABS_Y: usize = 0x01;
const TOOL_PEN: usize = 0x140;
const TOOL_FINGER: usize = 0x145;
const STYLUS: usize = 0x14b;

/// niri only learns of a new device once udev is done with it, a moment after its file is there.
pub const SETTLING: Duration = Duration::from_secs(1); // not a design value

/// A touchpad as niri knows it.
#[derive(Deserialize)]
struct Known {
    /// The right clicks it can be set to. None on one with real buttons.
    right_click: Vec<RightClick>,
}

/// What the touchpads can do, all of them together.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Clicks {
    /// One can have its right click in a corner or with two fingers.
    pub both: bool,
    /// One can't have it with two fingers.
    pub buttons: bool,
}

/// Asks niri. An older one doesn't know the question.
pub fn clicks() -> anyhow::Result<Clicks> {
    let reply = niri::request(&json!("Touchpads"))?;
    let known =
        Vec::<Known>::deserialize(&reply["Touchpads"]).context("not a list of touchpads")?;
    let can = |touchpad: &Known, click| touchpad.right_click.contains(&click);
    Ok(Clicks {
        both: known
            .iter()
            .any(|t| can(t, RightClick::Corner) && can(t, RightClick::TwoFingers)),
        buttons: known.iter().any(|t| !can(t, RightClick::TwoFingers)),
    })
}

pub struct Touchpads {
    root: PathBuf,
    watcher: Watcher,
}

impl Touchpads {
    pub fn new() -> io::Result<Self> {
        let root = std::env::var_os(ROOT).map_or_else(|| PathBuf::from("/"), PathBuf::from);
        let watcher = Watcher::of(&root.join("dev/input"))?;
        Ok(Self { root, watcher })
    }

    /// Whether there is one now. A device's description is there before its file in `/dev`, and
    /// goes after it.
    pub fn any(&self) -> bool {
        let Ok(devices) = fs::read_dir(self.root.join("dev/input")) else {
            return false;
        };
        devices.flatten().any(|device| {
            let about = self
                .root
                .join("sys/class/input")
                .join(device.file_name())
                .join("device");
            // What isn't an input device, such as the folder `by-path`, has no description.
            let read = |file: &str| fs::read_to_string(about.join(file)).unwrap_or_default();
            is_touchpad(
                &read("properties"),
                &read("capabilities/abs"),
                &read("capabilities/key"),
            )
        })
    }

    pub fn drain(&self) {
        self.watcher.drain();
    }
}

impl AsFd for Touchpads {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.watcher.as_fd()
    }
}

/// The rule by which udev tells libinput, and so niri, what a touchpad is (udev's input_id):
/// something that knows where a finger is, but isn't a screen or a pen tablet.
fn is_touchpad(properties: &str, abs: &str, key: &str) -> bool {
    has(abs, ABS_X)
        && has(abs, ABS_Y)
        && has(key, TOOL_FINGER)
        && !has(key, TOOL_PEN)
        && !has(key, STYLUS)
        && !has(properties, PROP_DIRECT)
}

/// The kernel writes its sets of bits as hexadecimal numbers of 64 bits, the highest first.
fn has(bits: &str, bit: usize) -> bool {
    bits.split_whitespace()
        .rev()
        .nth(bit / 64)
        .and_then(|word| u64::from_str_radix(word, 16).ok())
        .is_some_and(|word| word >> (bit % 64) & 1 == 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_a_touchpad_from_other_devices() {
        // As the kernel shows them: properties, abs, key.
        let touchpad = ("5", "2e0800000000003", "e520 10000 0 0 0 0");
        let touchscreen = ("2", "260800000000003", "400 0 0 0 0 0");
        let tablet = ("1", "1000d000003", "1c03 0 0 0 0 0");
        let mouse = ("0", "0", "1f0000 0 0 0 0");
        let keyboard = (
            "0",
            "0",
            "402000000 3803078f800d001 feffffdfffefffff fffffffffffffffe",
        );
        let check = |(properties, abs, key)| is_touchpad(properties, abs, key);
        assert!(check(touchpad));
        for other in [touchscreen, tablet, mouse, keyboard, ("", "", "")] {
            assert!(!check(other), "{other:?}");
        }
    }
}
