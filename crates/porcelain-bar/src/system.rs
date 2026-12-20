//! Network (NetworkManager) and battery (UPower) over D-Bus.
//!
//! Each runs on its own thread that sleeps in libdbus until a signal arrives, re-reads the
//! state and sends it to the bar only when it changed. Nothing polls.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use anyhow::Context;
use dbus::blocking::Connection;
use dbus::blocking::stdintf::org_freedesktop_dbus::Properties;
use dbus::message::{MatchRule, MessageType};

use crate::Message;

/// What the network icon shows. It is always shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Network {
    /// Not connected (or NetworkManager isn't running): Wi-Fi off.
    #[default]
    Disconnected,
    /// Connected by cable.
    Ethernet,
    /// Connected over Wi-Fi (shown even if a cable is connected too).
    Wifi,
}

/// The battery, if the machine has one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Battery {
    /// 0 to 100, whole numbers.
    pub percent: f64,
    pub charging: bool,
}

const NM: &str = "org.freedesktop.NetworkManager";
const NM_PATH: &str = "/org/freedesktop/NetworkManager";
const NM_DEVICE: &str = "org.freedesktop.NetworkManager.Device";
const NM_DEVICE_TYPE_ETHERNET: u32 = 1;
const NM_DEVICE_TYPE_WIFI: u32 = 2;
const NM_DEVICE_STATE_ACTIVATED: u32 = 100;

const UPOWER: &str = "org.freedesktop.UPower";
const UPOWER_DISPLAY_DEVICE: &str = "/org/freedesktop/UPower/devices/DisplayDevice";
const UPOWER_DEVICE: &str = "org.freedesktop.UPower.Device";
const UPOWER_TYPE_BATTERY: u32 = 2;
const UPOWER_STATE_CHARGING: u32 = 1;

/// How long a D-Bus call may take.
const CALL_TIMEOUT: Duration = Duration::from_secs(5);

/// How long to sleep waiting for signals; a signal wakes the thread at once.
const WAIT: Duration = Duration::from_secs(24 * 60 * 60);

pub fn spawn(sender: calloop::channel::Sender<Message>) {
    let network_sender = sender.clone();
    thread::Builder::new()
        .name("network".into())
        .spawn(move || {
            let result = follow(NM_RULE, read_network, |network| {
                network_sender.send(Message::Network(network)).is_ok()
            });
            if let Err(err) = result {
                log::warn!("network status unavailable: {err:#}");
            }
        })
        .expect("can't start a thread");

    thread::Builder::new()
        .name("battery".into())
        .spawn(move || {
            let result = follow(UPOWER_RULE, read_battery, |battery| {
                sender.send(Message::Battery(battery)).is_ok()
            });
            if let Err(err) = result {
                log::warn!("battery status unavailable: {err:#}");
            }
        })
        .expect("can't start a thread");
}

/// Which signals mean "read again".
struct Rule {
    sender: &'static str,
    path: Option<&'static str>,
    /// Interfaces whose PropertiesChanged signals don't matter.
    ignore: &'static [&'static str],
}

/// Every signal NetworkManager sends, except access points reporting their signal strength
/// (the icon doesn't show it).
const NM_RULE: Rule = Rule {
    sender: NM,
    path: None,
    ignore: &["org.freedesktop.NetworkManager.AccessPoint"],
};

const UPOWER_RULE: Rule = Rule {
    sender: UPOWER,
    path: Some(UPOWER_DISPLAY_DEVICE),
    ignore: &[],
};

/// Sends the state now and after every relevant signal, while `send` returns true.
fn follow<T: PartialEq + Copy>(
    rule: Rule,
    read: fn(&Connection) -> T,
    send: impl Fn(T) -> bool,
) -> anyhow::Result<()> {
    let conn = Connection::new_system().context("no system bus")?;

    let mut match_rule = MatchRule::new();
    match_rule.msg_type = Some(MessageType::Signal);
    // The bus follows the name if the service restarts.
    match_rule.sender = Some(rule.sender.into());
    match_rule.path = rule.path.map(Into::into);

    let changed = Arc::new(AtomicBool::new(false));
    let flag = changed.clone();
    let ignore = rule.ignore;
    conn.add_match(match_rule, move |(): (), _, msg| {
        let unimportant = msg.member().is_some_and(|m| &*m == "PropertiesChanged")
            && msg
                .read1::<&str>()
                .is_ok_and(|iface| ignore.contains(&iface));
        if !unimportant {
            flag.store(true, Ordering::Relaxed);
        }
        true
    })?;

    // The first read also starts UPower through D-Bus activation.
    let mut current = read(&conn);
    if !send(current) {
        return Ok(());
    }
    loop {
        conn.process(WAIT)?;
        if changed.swap(false, Ordering::Relaxed) {
            let new = read(&conn);
            if new != current {
                current = new;
                if !send(current) {
                    return Ok(());
                }
            }
        }
    }
}

fn read_network(conn: &Connection) -> Network {
    let result = (|| -> Result<Network, dbus::Error> {
        let nm = conn.with_proxy(NM, NM_PATH, CALL_TIMEOUT);
        let devices: Vec<dbus::Path<'static>> = nm.get(NM, "Devices")?;
        let mut network = Network::Disconnected;
        for path in devices {
            let device = conn.with_proxy(NM, path, CALL_TIMEOUT);
            if device.get::<u32>(NM_DEVICE, "State")? != NM_DEVICE_STATE_ACTIVATED {
                continue;
            }
            match device.get::<u32>(NM_DEVICE, "DeviceType")? {
                NM_DEVICE_TYPE_WIFI => return Ok(Network::Wifi),
                NM_DEVICE_TYPE_ETHERNET => network = Network::Ethernet,
                _ => {}
            }
        }
        Ok(network)
    })();
    result.unwrap_or_else(|err| {
        log::debug!("can't read the network state: {err}");
        Network::Disconnected
    })
}

fn read_battery(conn: &Connection) -> Option<Battery> {
    let result = (|| -> Result<Option<Battery>, dbus::Error> {
        let device = conn.with_proxy(UPOWER, UPOWER_DISPLAY_DEVICE, CALL_TIMEOUT);
        if !device.get::<bool>(UPOWER_DEVICE, "IsPresent")?
            || device.get::<u32>(UPOWER_DEVICE, "Type")? != UPOWER_TYPE_BATTERY
        {
            return Ok(None);
        }
        Ok(Some(Battery {
            percent: device
                .get::<f64>(UPOWER_DEVICE, "Percentage")?
                .clamp(0., 100.)
                .round(),
            charging: device.get::<u32>(UPOWER_DEVICE, "State")? == UPOWER_STATE_CHARGING,
        }))
    })();
    result.unwrap_or_else(|err| {
        log::debug!("can't read the battery: {err}");
        None
    })
}
