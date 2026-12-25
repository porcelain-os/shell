//! Network (NetworkManager) and battery (UPower) over D-Bus.
//!
//! Each runs on its own thread that sleeps in libdbus until a signal arrives, re-reads the
//! state and sends it to the bar only when it changed. Nothing polls. NetworkManager talks all
//! the time (speed, traffic, the networks around), so the icon's thread asks the bus only for
//! the signals that can change the icon. The Wi-Fi network list has a thread only while the
//! network menu is open. Commands (Wi-Fi on or off, joining a network) run on short-lived
//! threads of their own.

use std::collections::HashMap;
use std::os::fd::BorrowedFd;
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Context;
use dbus::arg::{PropMap, RefArg, Variant, prop_cast};
use dbus::blocking::Connection;
use dbus::blocking::stdintf::org_freedesktop_dbus::Properties;
use dbus::channel::{BusType, Channel};
use dbus::message::{MatchRule, MessageType};
use rustix::event::{PollFd, PollFlags, Timespec, poll};

use crate::bar::Message;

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

/// What the network menu shows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NetworkDetails {
    /// The machine has Wi-Fi.
    pub wifi_device: bool,
    pub wifi_enabled: bool,
    /// The connected network first, then by signal strength.
    pub networks: Vec<WifiNetwork>,
    /// The machine has an Ethernet port.
    pub ethernet_device: bool,
    pub ethernet_connected: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WifiNetwork {
    pub ssid: String,
    /// 0 to 100.
    pub strength: u8,
    /// Needs a password.
    pub secured: bool,
    pub connected: bool,
    /// Joined before; its password is saved.
    pub known: bool,
}

/// What the network menu asks for.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    SetWifi(bool),
    Join {
        ssid: String,
        password: Option<String>,
    },
}

/// The battery, if the machine has one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Battery {
    /// 0 to 100, whole numbers.
    pub percent: f64,
    pub charging: bool,
    /// Fully charged (and plugged in).
    pub full: bool,
    /// Until empty when discharging, until full when charging; None while UPower estimates.
    pub seconds_left: Option<i64>,
}

const NM: &str = "org.freedesktop.NetworkManager";
const NM_PATH: &str = "/org/freedesktop/NetworkManager";
const NM_SETTINGS_PATH: &str = "/org/freedesktop/NetworkManager/Settings";
const NM_SETTINGS: &str = "org.freedesktop.NetworkManager.Settings";
const NM_CONNECTION: &str = "org.freedesktop.NetworkManager.Settings.Connection";
const NM_ACTIVE: &str = "org.freedesktop.NetworkManager.Connection.Active";
const NM_DEVICE: &str = "org.freedesktop.NetworkManager.Device";
const NM_WIRELESS: &str = "org.freedesktop.NetworkManager.Device.Wireless";
const NM_AP: &str = "org.freedesktop.NetworkManager.AccessPoint";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const NM_DEVICE_TYPE_ETHERNET: u32 = 1;
const NM_DEVICE_TYPE_WIFI: u32 = 2;
const NM_DEVICE_STATE_ACTIVATED: u32 = 100;
const NM_ACTIVE_ACTIVATED: u32 = 2;
const NM_ACTIVE_DEACTIVATED: u32 = 4;
const AP_FLAGS_PRIVACY: u32 = 0x1;
const AP_SEC_KEY_MGMT_PSK: u32 = 0x100;
const AP_SEC_KEY_MGMT_802_1X: u32 = 0x200;
const AP_SEC_KEY_MGMT_SAE: u32 = 0x400;
const AP_SEC_KEY_MGMT_OWE: u32 = 0x800;

const UPOWER: &str = "org.freedesktop.UPower";
const UPOWER_DISPLAY_DEVICE: &str = "/org/freedesktop/UPower/devices/DisplayDevice";
const UPOWER_DEVICE: &str = "org.freedesktop.UPower.Device";
const UPOWER_TYPE_BATTERY: u32 = 2;
const UPOWER_STATE_CHARGING: u32 = 1;
const UPOWER_STATE_FULL: u32 = 4;

/// How long a D-Bus call may take.
const CALL_TIMEOUT: Duration = Duration::from_secs(5); // not a design value

/// How long to sleep waiting for signals; a signal wakes the thread at once.
const WAIT: Duration = Duration::from_secs(24 * 60 * 60); // not a design value

/// How long joining a network may take before it counts as failed.
const JOIN_TIMEOUT: Duration = Duration::from_secs(60); // not a design value

pub fn spawn(sender: calloop::channel::Sender<Message>) {
    let network_sender = sender.clone();
    thread::Builder::new()
        .name("network".into())
        .spawn(move || {
            let mut current = None;
            let result = follow(icon_signals(), |conn| {
                let network = read_network(conn);
                if current == Some(network) {
                    return true;
                }
                current = Some(network);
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
            let mut current = None;
            let result = follow_battery(|battery| {
                if current == Some(battery) {
                    return true;
                }
                current = Some(battery);
                sender.send(Message::Battery(battery)).is_ok()
            });
            if let Err(err) = result {
                log::warn!("battery status unavailable: {err:#}");
            }
        })
        .expect("can't start a thread");
}

/// Follows what the network menu shows until it's dropped.
pub struct Details {
    /// The thread ends when this end closes.
    _open: UnixStream,
}

/// The network menu opened: reads the Wi-Fi list now, asks for a fresh scan, and reads it again
/// whenever NetworkManager says something, on a thread of its own.
pub fn follow_details(sender: &calloop::channel::Sender<Message>) -> std::io::Result<Details> {
    let (open, closed) = UnixStream::pair()?;
    let sender = sender.clone();
    spawn_task("network-menu", move || {
        let conn = match Channel::get_private(BusType::System) {
            Ok(mut channel) => {
                channel.set_watch_enabled(true); // for `wait`
                Connection::from(channel)
            }
            Err(err) => {
                // The menu says "No network hardware" rather than "Loading…" forever.
                let _ = sender.send(Message::NetworkDetails(NetworkDetails::default()));
                return Err(err.into());
            }
        };
        let news = listen(&conn, vec![everything()])?;
        if let Some(device) = wifi_device(&conn)? {
            let proxy = conn.with_proxy(NM, device, CALL_TIMEOUT);
            let options: PropMap = HashMap::new();
            // Fails if a scan ran very recently; that one's results are fine.
            let _: Result<(), _> = proxy.method_call(NM_WIRELESS, "RequestScan", (options,));
        }
        news.store(true, Ordering::Relaxed);
        let mut current = None;
        loop {
            if news.swap(false, Ordering::Relaxed) {
                let details = read_details(&conn);
                if current.as_ref() != Some(&details) {
                    current = Some(details.clone());
                    if sender.send(Message::NetworkDetails(details)).is_err() {
                        return Ok(());
                    }
                }
            }
            while conn.process(Duration::ZERO)? {}
            if !wait(&conn, &closed, news.load(Ordering::Relaxed))? {
                return Ok(());
            }
        }
    });
    Ok(Details { _open: open })
}

/// Sleeps until the bus says something, or not at all if there is `news` already. Returns false
/// if `closed` was closed. The connection's channel must have its watch enabled.
fn wait(conn: &Connection, closed: &UnixStream, news: bool) -> anyhow::Result<bool> {
    // SAFETY: the connection outlives the borrow and keeps its socket open.
    let bus = unsafe { BorrowedFd::borrow_raw(conn.channel().watch().fd) };
    let mut fds = [
        PollFd::new(&bus, PollFlags::IN),
        PollFd::new(closed, PollFlags::IN),
    ];
    match poll(&mut fds, news.then_some(&Timespec::default())) {
        Ok(_) | Err(rustix::io::Errno::INTR) => Ok(fds[1].revents().is_empty()),
        Err(err) => Err(err.into()),
    }
}

/// Carries out a network menu command on its own thread.
pub fn run(sender: &calloop::channel::Sender<Message>, command: Command) {
    let sender = sender.clone();
    spawn_task("network-command", move || {
        let conn = Connection::new_system()?;
        match command {
            Command::SetWifi(enabled) => {
                let nm = conn.with_proxy(NM, NM_PATH, CALL_TIMEOUT);
                nm.set(NM, "WirelessEnabled", enabled)?;
            }
            Command::Join { ssid, password } => {
                let joined = join(&conn, &ssid, password)
                    .inspect_err(|err| log::warn!("can't join {ssid:?}: {err:#}"))
                    .unwrap_or(false);
                if !joined {
                    let _ = sender.send(Message::JoinFailed(ssid));
                }
            }
        }
        Ok(())
    });
}

fn spawn_task(name: &str, task: impl FnOnce() -> anyhow::Result<()> + Send + 'static) {
    thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            if let Err(err) = task() {
                log::warn!("network: {err:#}");
            }
        })
        .expect("can't start a thread");
}

/// The signals after which the network icon may look different: NetworkManager's own properties
/// (a device came or went) and a device that connects or disconnects. The bus filters them, so
/// everything else NetworkManager says doesn't even wake the thread.
fn icon_signals() -> Vec<MatchRule<'static>> {
    let mut manager = MatchRule::new_signal(PROPERTIES, "PropertiesChanged");
    manager.sender = Some(NM.into());
    manager.path = Some(NM_PATH.into());
    let mut device = MatchRule::new_signal(NM_DEVICE, "StateChanged");
    device.sender = Some(NM.into());
    vec![manager, device]
}

/// Every signal NetworkManager sends. Only for as long as the network menu is open.
fn everything() -> MatchRule<'static> {
    let mut rule = MatchRule::new();
    rule.msg_type = Some(MessageType::Signal);
    rule.sender = Some(NM.into());
    rule
}

/// Asks the bus for signals. The result turns true when one arrives.
fn listen(
    conn: &Connection,
    rules: Vec<MatchRule<'static>>,
) -> Result<Arc<AtomicBool>, dbus::Error> {
    let news = Arc::new(AtomicBool::new(false));
    // The bus follows the sender's name if the service restarts.
    for rule in rules {
        let news = news.clone();
        conn.add_match(rule, move |(): (), _, msg| {
            // Not for access points that only report their signal strength.
            let strength = msg.member().is_some_and(|m| &*m == "PropertiesChanged")
                && msg.read1::<&str>().is_ok_and(|iface| iface == NM_AP);
            if !strength {
                news.store(true, Ordering::Relaxed);
            }
            true
        })?;
    }
    Ok(news)
}

/// Calls `changed` now and after every one of the signals, while it returns true.
fn follow(
    signals: Vec<MatchRule<'static>>,
    mut changed: impl FnMut(&Connection) -> bool,
) -> anyhow::Result<()> {
    let conn = Connection::new_system().context("no system bus")?;
    let news = listen(&conn, signals)?;
    if !changed(&conn) {
        return Ok(());
    }
    loop {
        conn.process(WAIT)?;
        if news.swap(false, Ordering::Relaxed) && !changed(&conn) {
            return Ok(());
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

/// An access point as NetworkManager describes it.
struct AccessPoint {
    path: dbus::Path<'static>,
    ssid: String,
    strength: u8,
    flags: u32,
    wpa: u32,
    rsn: u32,
}

impl AccessPoint {
    fn secured(&self) -> bool {
        (self.wpa | self.rsn) & (AP_SEC_KEY_MGMT_PSK | AP_SEC_KEY_MGMT_SAE) != 0
    }

    /// Networks the menu can join: open (or OWE), WPA/WPA2 personal and WPA3 personal.
    /// Enterprise (802.1X) and WEP networks are left out.
    fn supported(&self) -> bool {
        let keys = self.wpa | self.rsn;
        if keys & AP_SEC_KEY_MGMT_802_1X != 0
            && keys & (AP_SEC_KEY_MGMT_PSK | AP_SEC_KEY_MGMT_SAE) == 0
        {
            return false;
        }
        let wep = self.flags & AP_FLAGS_PRIVACY != 0 && keys == 0;
        !wep
    }

    fn key_mgmt(&self) -> &'static str {
        let keys = self.wpa | self.rsn;
        if keys & AP_SEC_KEY_MGMT_SAE != 0 && keys & AP_SEC_KEY_MGMT_PSK == 0 {
            "sae"
        } else {
            "wpa-psk"
        }
    }

    fn open_owe(&self) -> bool {
        (self.wpa | self.rsn) & AP_SEC_KEY_MGMT_OWE != 0
    }
}

fn wifi_device(conn: &Connection) -> Result<Option<dbus::Path<'static>>, dbus::Error> {
    let nm = conn.with_proxy(NM, NM_PATH, CALL_TIMEOUT);
    let devices: Vec<dbus::Path<'static>> = nm.get(NM, "Devices")?;
    for path in devices {
        let device = conn.with_proxy(NM, path.clone(), CALL_TIMEOUT);
        if device.get::<u32>(NM_DEVICE, "DeviceType")? == NM_DEVICE_TYPE_WIFI {
            return Ok(Some(path));
        }
    }
    Ok(None)
}

/// The access points a Wi-Fi device sees, the strongest per network name, and the active one.
fn access_points(
    conn: &Connection,
    device: &dbus::Path<'static>,
) -> Result<(Vec<AccessPoint>, Option<String>), dbus::Error> {
    let proxy = conn.with_proxy(NM, device.clone(), CALL_TIMEOUT);
    let paths: Vec<dbus::Path<'static>> = proxy.get(NM_WIRELESS, "AccessPoints")?;
    let active: dbus::Path<'static> = proxy.get(NM_WIRELESS, "ActiveAccessPoint")?;
    let mut by_ssid: HashMap<String, AccessPoint> = HashMap::new();
    let mut active_ssid = None;
    for path in paths {
        let ap = conn.with_proxy(NM, path.clone(), CALL_TIMEOUT);
        // An access point can vanish while it's read.
        let Ok(ssid) = ap.get::<Vec<u8>>(NM_AP, "Ssid") else {
            continue;
        };
        let ssid = String::from_utf8_lossy(&ssid).trim().to_string();
        if ssid.is_empty() {
            // Hidden networks.
            continue;
        }
        let point = AccessPoint {
            ssid: ssid.clone(),
            strength: ap.get(NM_AP, "Strength").unwrap_or(0),
            flags: ap.get(NM_AP, "Flags").unwrap_or(0),
            wpa: ap.get(NM_AP, "WpaFlags").unwrap_or(0),
            rsn: ap.get(NM_AP, "RsnFlags").unwrap_or(0),
            path,
        };
        if point.path == active {
            active_ssid = Some(ssid.clone());
        }
        if !point.supported() {
            continue;
        }
        if by_ssid
            .get(&ssid)
            .is_none_or(|old| old.strength < point.strength)
        {
            by_ssid.insert(ssid, point);
        }
    }
    Ok((by_ssid.into_values().collect(), active_ssid))
}

/// Saved Wi-Fi connections, by network name.
fn saved_networks(conn: &Connection) -> Result<HashMap<String, dbus::Path<'static>>, dbus::Error> {
    let settings = conn.with_proxy(NM, NM_SETTINGS_PATH, CALL_TIMEOUT);
    let (paths,): (Vec<dbus::Path<'static>>,) =
        settings.method_call(NM_SETTINGS, "ListConnections", ())?;
    let mut saved = HashMap::new();
    for path in paths {
        let connection = conn.with_proxy(NM, path.clone(), CALL_TIMEOUT);
        let Ok((settings,)): Result<(HashMap<String, PropMap>,), _> =
            connection.method_call(NM_CONNECTION, "GetSettings", ())
        else {
            continue;
        };
        if let Some(ssid) = settings
            .get("802-11-wireless")
            .and_then(|wireless| prop_cast::<Vec<u8>>(wireless, "ssid"))
        {
            saved.insert(String::from_utf8_lossy(ssid).trim().to_string(), path);
        }
    }
    Ok(saved)
}

fn read_details(conn: &Connection) -> NetworkDetails {
    let result = (|| -> Result<NetworkDetails, dbus::Error> {
        let nm = conn.with_proxy(NM, NM_PATH, CALL_TIMEOUT);
        let mut details = NetworkDetails {
            wifi_enabled: nm.get(NM, "WirelessEnabled")?,
            ..NetworkDetails::default()
        };
        let devices: Vec<dbus::Path<'static>> = nm.get(NM, "Devices")?;
        for path in devices {
            let device = conn.with_proxy(NM, path.clone(), CALL_TIMEOUT);
            match device.get::<u32>(NM_DEVICE, "DeviceType")? {
                NM_DEVICE_TYPE_ETHERNET => {
                    details.ethernet_device = true;
                    details.ethernet_connected |=
                        device.get::<u32>(NM_DEVICE, "State")? == NM_DEVICE_STATE_ACTIVATED;
                }
                NM_DEVICE_TYPE_WIFI if !details.wifi_device => {
                    details.wifi_device = true;
                    if !details.wifi_enabled {
                        continue;
                    }
                    let connected =
                        device.get::<u32>(NM_DEVICE, "State")? == NM_DEVICE_STATE_ACTIVATED;
                    let (points, active) = access_points(conn, &path)?;
                    let saved = saved_networks(conn).unwrap_or_default();
                    details.networks = points
                        .into_iter()
                        .map(|p| WifiNetwork {
                            connected: connected && active.as_deref() == Some(p.ssid.as_str()),
                            known: saved.contains_key(&p.ssid),
                            secured: p.secured(),
                            strength: p.strength,
                            ssid: p.ssid,
                        })
                        .collect();
                    sort_networks(&mut details.networks);
                }
                _ => {}
            }
        }
        Ok(details)
    })();
    result.unwrap_or_else(|err| {
        log::debug!("can't read the network details: {err}");
        NetworkDetails::default()
    })
}

/// The connected network first, then known ones, then by strength, then by name.
fn sort_networks(networks: &mut [WifiNetwork]) {
    networks.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then(b.known.cmp(&a.known))
            .then(b.strength.cmp(&a.strength))
            .then(a.ssid.to_lowercase().cmp(&b.ssid.to_lowercase()))
    });
}

/// Joins a Wi-Fi network and waits until it is connected or failed. Returns whether it
/// connected.
///
/// A new network is added as a volatile connection and saved only once it connects, so a
/// wrong password leaves nothing behind.
fn join(conn: &Connection, ssid: &str, password: Option<String>) -> anyhow::Result<bool> {
    let device = wifi_device(conn)?.context("no Wi-Fi device")?;
    let (points, _) = access_points(conn, &device)?;
    let point = points
        .into_iter()
        .find(|p| p.ssid == ssid)
        .context("the network is gone")?;
    let saved = saved_networks(conn)?.remove(ssid);
    let nm = conn.with_proxy(NM, NM_PATH, CALL_TIMEOUT);

    // Watch the activation's state changes before starting it.
    let state = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let mut rule = MatchRule::new_signal(NM_ACTIVE, "StateChanged");
    rule.sender = Some(NM.into());
    let seen = state.clone();
    conn.add_match(rule, move |(new, _reason): (u32, u32), _, _| {
        seen.store(new, Ordering::Relaxed);
        true
    })?;

    let (new_connection, active) = match (&saved, &password) {
        (Some(saved), None) => {
            let (active,): (dbus::Path<'static>,) = nm.method_call(
                NM,
                "ActivateConnection",
                (saved.clone(), device.clone(), point.path.clone()),
            )?;
            (None, active)
        }
        _ => {
            let mut settings: HashMap<&str, PropMap> = HashMap::new();
            if let Some(password) = password {
                let mut security: PropMap = HashMap::new();
                security.insert(
                    "key-mgmt".into(),
                    Variant(Box::new(point.key_mgmt().to_string()) as Box<dyn RefArg>),
                );
                security.insert("psk".into(), Variant(Box::new(password) as Box<dyn RefArg>));
                settings.insert("802-11-wireless-security", security);
            } else if point.open_owe() {
                let mut security: PropMap = HashMap::new();
                security.insert(
                    "key-mgmt".into(),
                    Variant(Box::new("owe".to_string()) as Box<dyn RefArg>),
                );
                settings.insert("802-11-wireless-security", security);
            }
            let mut options: PropMap = HashMap::new();
            options.insert(
                "persist".into(),
                Variant(Box::new("volatile".to_string()) as Box<dyn RefArg>),
            );
            let (path, active, _result): (dbus::Path<'static>, dbus::Path<'static>, PropMap) = nm
                .method_call(
                NM,
                "AddAndActivateConnection2",
                (settings, device.clone(), point.path.clone(), options),
            )?;
            (Some(path), active)
        }
    };

    // It may already be done; otherwise wait for its state changes (bounded, not polling).
    let proxy = conn.with_proxy(NM, active.clone(), CALL_TIMEOUT);
    let deadline = Instant::now() + JOIN_TIMEOUT;
    let mut current: u32 = proxy
        .get(NM_ACTIVE, "State")
        .unwrap_or(NM_ACTIVE_DEACTIVATED);
    while current != NM_ACTIVE_ACTIVATED && current != NM_ACTIVE_DEACTIVATED {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        conn.process(left)?;
        let seen = state.swap(0, Ordering::Relaxed);
        if seen != 0 {
            // The signal may be for another activation; read ours.
            current = proxy
                .get(NM_ACTIVE, "State")
                .unwrap_or(NM_ACTIVE_DEACTIVATED);
        }
    }

    if current != NM_ACTIVE_ACTIVATED {
        return Ok(false);
    }
    if let Some(path) = new_connection {
        let connection = conn.with_proxy(NM, path, CALL_TIMEOUT);
        connection.method_call::<(), _, _, _>(NM_CONNECTION, "Save", ())?;
        // A saved connection with the old (wrong) password would be tried first next time.
        if let Some(old) = saved {
            let old = conn.with_proxy(NM, old, CALL_TIMEOUT);
            let _: Result<(), _> = old.method_call(NM_CONNECTION, "Delete", ());
        }
    }
    Ok(true)
}

/// Calls `changed` with the battery now and whenever UPower says something about it, while it
/// returns true. The signal carries the new values, so nothing is asked again: every answer
/// would wake the thread once more.
fn follow_battery(mut changed: impl FnMut(Option<Battery>) -> bool) -> anyhow::Result<()> {
    let conn = Connection::new_system().context("no system bus")?;
    let mut signal = MatchRule::new_signal(PROPERTIES, "PropertiesChanged");
    signal.sender = Some(UPOWER.into());
    signal.path = Some(UPOWER_DISPLAY_DEVICE.into());
    conn.add_match_no_cb(&signal.match_str())?;

    // This also starts UPower, through D-Bus activation.
    let read = || {
        conn.with_proxy(UPOWER, UPOWER_DISPLAY_DEVICE, CALL_TIMEOUT)
            .get_all(UPOWER_DEVICE)
            .inspect_err(|err| log::debug!("can't read the battery: {err}"))
            .unwrap_or_default()
    };
    let mut properties = read();
    while changed(battery(&properties)) {
        let Some(message) = conn.channel().blocking_pop_message(WAIT)? else {
            continue;
        };
        // Anything else is the bus itself, greeting.
        if let Ok((UPOWER_DEVICE, new, outdated)) = message.read3::<&str, PropMap, Vec<&str>>() {
            // Without the first answer there's nothing to add the new values to.
            if properties.is_empty() || !outdated.is_empty() {
                properties = read();
            } else {
                properties.extend(new);
            }
        }
    }
    Ok(())
}

/// The battery as UPower describes it; None without one.
fn battery(properties: &PropMap) -> Option<Battery> {
    let number = |name| prop_cast::<u32>(properties, name).copied();
    let seconds = |name| prop_cast::<i64>(properties, name).copied().unwrap_or(0);
    if !*prop_cast::<bool>(properties, "IsPresent")? || number("Type")? != UPOWER_TYPE_BATTERY {
        return None;
    }
    let state = number("State")?;
    let charging = state == UPOWER_STATE_CHARGING;
    let seconds = seconds(if charging {
        "TimeToFull"
    } else {
        "TimeToEmpty"
    });
    Some(Battery {
        percent: prop_cast::<f64>(properties, "Percentage")?
            .clamp(0., 100.)
            .round(),
        charging,
        full: state == UPOWER_STATE_FULL,
        // Rounded to minutes, so the bar isn't told about every second of an estimate.
        seconds_left: (seconds > 0).then_some(seconds / 60 * 60),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ap(wpa: u32, rsn: u32, flags: u32) -> AccessPoint {
        AccessPoint {
            path: dbus::Path::new("/ap").unwrap(),
            ssid: "x".into(),
            strength: 50,
            flags,
            wpa,
            rsn,
        }
    }

    #[test]
    fn security_kinds() {
        let open = ap(0, 0, 0);
        assert!(open.supported() && !open.secured());
        let wpa2 = ap(0, AP_SEC_KEY_MGMT_PSK, AP_FLAGS_PRIVACY);
        assert!(wpa2.supported() && wpa2.secured());
        assert_eq!(wpa2.key_mgmt(), "wpa-psk");
        let wpa3 = ap(0, AP_SEC_KEY_MGMT_SAE, AP_FLAGS_PRIVACY);
        assert_eq!(wpa3.key_mgmt(), "sae");
        // WPA2/WPA3 transition networks take a WPA2 key.
        let mixed = ap(
            0,
            AP_SEC_KEY_MGMT_PSK | AP_SEC_KEY_MGMT_SAE,
            AP_FLAGS_PRIVACY,
        );
        assert_eq!(mixed.key_mgmt(), "wpa-psk");
        let enterprise = ap(0, AP_SEC_KEY_MGMT_802_1X, AP_FLAGS_PRIVACY);
        assert!(!enterprise.supported());
        let wep = ap(0, 0, AP_FLAGS_PRIVACY);
        assert!(!wep.supported());
    }

    #[test]
    fn a_battery_in_one_answer() {
        let mut properties: PropMap = HashMap::new();
        assert_eq!(battery(&properties), None);
        let mut set = |name: &str, value: Box<dyn RefArg>| {
            properties.insert(name.into(), Variant(value));
        };
        set("IsPresent", Box::new(true));
        set("Type", Box::new(UPOWER_TYPE_BATTERY));
        set("State", Box::new(2u32));
        set("Percentage", Box::new(41.6));
        set("TimeToEmpty", Box::new(7850i64));
        set("TimeToFull", Box::new(0i64));
        let expected = Battery {
            percent: 42.,
            charging: false,
            full: false,
            seconds_left: Some(7800),
        };
        assert_eq!(battery(&properties), Some(expected));
        properties.insert("IsPresent".into(), Variant(Box::new(false)));
        assert_eq!(battery(&properties), None, "a desktop PC");
    }

    #[test]
    fn networks_sort_connected_known_strong() {
        let net = |ssid: &str, strength, connected, known| WifiNetwork {
            ssid: ssid.into(),
            strength,
            secured: true,
            connected,
            known,
        };
        let mut list = vec![
            net("weak", 20, false, false),
            net("strong", 90, false, false),
            net("home", 40, true, true),
            net("office", 30, false, true),
        ];
        sort_networks(&mut list);
        let names: Vec<_> = list.iter().map(|n| n.ssid.as_str()).collect();
        assert_eq!(names, ["home", "office", "strong", "weak"]);
    }
}
