//! `lockdown`: at once no network, camera, microphone or location, until `lockdown off`.
//!
//! `porcelain-lockdown.service` does it, as root (see `porcelain_ui::lockdown`):
//!
//! - Network: a firewall that drops everything in and out, on every device there is or will be,
//!   for open connections too. Only the computer's talk with itself stays. Then NetworkManager
//!   lets go of every device, and every radio is turned off. Only an administrator can turn
//!   those on again.
//! - Camera and microphone, and the switch of the radios: their device files move out of reach,
//!   and a udev rule does the same with those plugged in later before anyone can open them. What
//!   is recording is cut off.
//!   (Only taking away the right to open a microphone would silence the speakers as well:
//!   PipeWire drops a sound card with any file it may not open.)
//! - Location: the location service can't start.
//!
//! What was on before is kept in a file, so that turning it off brings back just that, also
//! after a restart. Programs with administrator rights could undo all of this.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt as _, FileTypeExt as _, MetadataExt as _};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail};
use porcelain_ui::lockdown::{self, Lockdown, SERVICE};
use rustix::process::{Pid, Signal, kill_process};
use serde::{Deserialize, Serialize};

use crate::help::Help;
use crate::update::replace;
use crate::{system, ui};

pub const HELP: Help = Help {
    name: "lockdown",
    short: "Turns off network, camera, microphone and location",
    usage: "lockdown [on | off | status]",
    more: "Wi-Fi, Bluetooth and every other radio go off too, and so do Bluetooth keyboards\nand mice. It stays on after a restart.",
    options: &[
        ("on", "The same as without it"),
        ("off", "Brings back what was on before. Needs the password."),
        ("status", "Whether it's on"),
    ],
    examples: &[],
};
/// What was on before, and the mark that lockdown is on, which outlives a restart.
const BEFORE: &str = "/var/lib/porcelain/lockdown.json";
const RULES: &str = "/run/udev/rules.d/72-porcelain-lockdown.rules";
/// NetworkManager lets everyone at the computer switch the network and Wi-Fi. Not now.
const PERMISSIONS: &str = "/run/polkit-1/rules.d/10-porcelain-lockdown.rules";
const PERMISSIONS_TEXT: &str = r#"// While lockdown is on.
polkit.addRule(function (action) {
    if (action.id.indexOf("org.freedesktop.NetworkManager.enable-disable-") == 0) {
        return polkit.Result.NO;
    }
});
"#;
/// Where the device files wait. On the same file system, so that they are moved, not copied: the
/// kernel then still knows them as its own.
const AWAY: &str = "/dev/.porcelain-lockdown";
const FIREWALL: &str = "porcelain_lockdown";
const RADIOS: &str = "/dev/rfkill";
/// Would turn a radio that is plugged in back on, as it was the last time.
const RADIO_MEMORY: [&str; 2] = ["systemd-rfkill.socket", "systemd-rfkill.service"];
const LOCATION: &str = "geoclue.service";
/// How long cut-off programs have to end.
const PATIENCE: Duration = Duration::from_secs(3); // not a design value
const STEP: Duration = Duration::from_millis(20); // not a design value

pub fn run(args: &[String]) -> anyhow::Result<ExitCode> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        [] | ["on"] => turn_on(),
        ["off"] => turn_off(),
        ["status"] => status(),
        ["--service", "on"] => serve_on(),
        ["--service", "off"] => serve_off(),
        ["--hide", device] => hide(Path::new(device)).map(|()| ExitCode::SUCCESS),
        _ => ui::usage(args, &HELP).map_or_else(|| ui::wrong(&HELP), Ok),
    }
}

fn turn_on() -> anyhow::Result<ExitCode> {
    if lockdown::load().is_none() {
        // Without them, some computers couldn't turn it off again.
        let cut = bluetooth_input();
        if !cut.is_empty() {
            let question = format!("{} will stop working. Continue?", cut.join(" and "));
            if !ui::ask(&question)? {
                return Ok(ExitCode::FAILURE);
            }
        }
        system::output("systemctl", &["--no-ask-password", "start", SERVICE])?;
    }
    status()
}

fn turn_off() -> anyhow::Result<ExitCode> {
    if lockdown::load().is_some() || system::exists(BEFORE) {
        if !system::is_admin() {
            return Err(system::as_admin("lockdown", &["off".to_owned()]));
        }
        // The service only tries once.
        if system::output("systemctl", &["stop", SERVICE]).is_err() || lockdown::load().is_some() {
            let _ = serve_off()?;
        }
    }
    if lockdown::load().is_some() {
        bail!("couldn't turn everything back on, try again");
    }
    status()
}

fn status() -> anyhow::Result<ExitCode> {
    let Some(state) = lockdown::load() else {
        println!("Lockdown is off");
        return Ok(ExitCode::SUCCESS);
    };
    println!("Lockdown is on");
    let gaps = state.gaps();
    for gap in &gaps {
        println!("{} is still on", ui::bold(gap));
    }
    Ok(if gaps.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// Keyboards and mice connected over Bluetooth, by name.
fn bluetooth_input() -> Vec<String> {
    let text = |path: PathBuf| fs::read_to_string(path).unwrap_or_default();
    let mut names = BTreeSet::new();
    for entry in fs::read_dir("/sys/class/input")
        .into_iter()
        .flatten()
        .flatten()
    {
        if !entry.file_name().to_string_lossy().starts_with("event") {
            continue;
        }
        let device = entry.path().join("device");
        // 0005 is Bluetooth. Headphones have a few keys as well, so look for what types or
        // points: the letter Q, or a mouse's button.
        if text(device.join("id/bustype")).trim() != "0005" {
            continue;
        }
        let keys = text(device.join("capabilities/key"));
        if has_key(&keys, 16) || has_key(&keys, 0x110) {
            names.insert(text(device.join("name")).trim().to_owned());
        }
    }
    names.into_iter().collect()
}

/// The kernel writes the keys a device has as words of bits, the highest first.
fn has_key(keys: &str, key: usize) -> bool {
    let word = keys.split_whitespace().rev().nth(key / 64);
    let word = word.and_then(|word| u64::from_str_radix(word, 16).ok());
    word.is_some_and(|word| word >> (key % 64) & 1 == 1)
}

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Before {
    networking: bool,
    wifi: bool,
    radios: Vec<Radio>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Radio {
    name: String,
    kind: String,
    off: bool,
}

/// The service, turning on. A step that fails doesn't keep the others from happening.
fn serve_on() -> anyhow::Result<ExitCode> {
    // First, and at once: from here on nothing gets in or out.
    report("the firewall", firewall_on());
    if !system::exists(BEFORE) {
        let before = Before {
            networking: is_enabled("networking"),
            wifi: is_enabled("radio wifi"),
            radios: radios().into_iter().map(|(_, radio)| radio).collect(),
        };
        replace(Path::new(BEFORE), &serde_json::to_string(&before)?)?;
    }
    // Known from here on, even if a step below takes its time.
    let mut state = Lockdown {
        network: firewall_is_on(),
        ..Lockdown::default()
    };
    let write =
        |state: &Lockdown| replace(Path::new(lockdown::FILE), &serde_json::to_string(state)?);
    write(&state)?;

    report("the permissions", permissions_off());
    report("the radios' memory", units("mask", &RADIO_MEMORY));
    report("the radios", all_radios(true));
    // Before NetworkManager runs, at startup, it remembers that it's off.
    if network_manager("networking").is_ok() {
        report(
            "NetworkManager",
            network_manager("networking off").map(drop),
        );
    }
    report("the location service", units("mask", &[LOCATION]));
    report("cameras and microphones", devices_off());

    state = Lockdown {
        network: firewall_is_on() && !is_enabled("networking"),
        radios: radios().iter().all(|(_, radio)| radio.off),
        camera: is_cut_off(Kind::Camera),
        microphone: is_cut_off(Kind::Microphone),
        location: !is_running(LOCATION),
    };
    write(&state)?;
    Ok(ExitCode::SUCCESS)
}

/// The service, turning off: the other way round, the firewall last.
fn serve_off() -> anyhow::Result<ExitCode> {
    let before = fs::read_to_string(BEFORE).unwrap_or_default();
    // Without a word of what was on, everything is.
    let before: Before = serde_json::from_str(&before).unwrap_or_else(|_| Before {
        networking: true,
        wifi: true,
        radios: Vec::new(),
    });
    report(
        "the permissions",
        fs::remove_file(PERMISSIONS)
            .or_else(missing)
            .map_err(Into::into),
    );
    report("cameras and microphones", devices_on());
    report("the location service", units("unmask", &[LOCATION]));
    report("the radios", all_radios(false));
    for (number, radio) in radios() {
        let was_off = before
            .radios
            .iter()
            .any(|old| old.name == radio.name && old.kind == radio.kind && old.off);
        if was_off {
            report("a radio", set_radio(number, true));
        }
        report(
            "the radios' memory",
            remember_radio(number, &radio.kind, was_off),
        );
    }
    report("the radios' memory", units("unmask", &RADIO_MEMORY));
    // Without a radio, systemd would wait a minute and a half for one.
    if system::exists(RADIOS) {
        let start = ["start", "--no-block", RADIO_MEMORY[0]];
        report(
            "the radios' memory",
            system::output("systemctl", &start).map(drop),
        );
    }
    report("the firewall", firewall_off());
    if before.networking {
        report("NetworkManager", network_manager("networking on").map(drop));
    }
    if before.wifi {
        report("Wi-Fi", network_manager("radio wifi on").map(drop));
    }
    if firewall_is_on() || system::exists(AWAY) {
        // Still on, then: the state stays.
        bail!("not everything is back");
    }
    fs::remove_file(BEFORE).or_else(missing)?;
    fs::remove_file(lockdown::FILE).or_else(missing)?;
    Ok(ExitCode::SUCCESS)
}

fn missing(err: std::io::Error) -> std::io::Result<()> {
    match err.kind() {
        std::io::ErrorKind::NotFound => Ok(()),
        _ => Err(err),
    }
}

/// For the log.
fn report(what: &str, result: anyhow::Result<()>) {
    if let Err(err) = result {
        eprintln!("{what}: {err:#}");
    }
}

fn network_manager(command: &str) -> anyhow::Result<String> {
    let words: Vec<&str> = command.split(' ').collect();
    system::output("nmcli", &words)
}

fn is_enabled(what: &str) -> bool {
    network_manager(what).is_ok_and(|said| said == "enabled")
}

fn is_running(unit: &str) -> bool {
    system::output("systemctl", &["is-active", unit]).is_ok()
}

/// Until the next restart; the service does it again then.
fn units(verb: &str, units: &[&str]) -> anyhow::Result<()> {
    let options: &[&str] = match verb {
        "mask" => &["mask", "--runtime", "--now"],
        _ => &["unmask", "--runtime"],
    };
    system::output("systemctl", &[options, units].concat()).map(drop)
}

/// Before every other rule and before connections are tracked. Loaded as a whole or not at all.
fn firewall() -> String {
    let chain = |hook: &str, own: &str| {
        format!(
            "  chain {hook} {{\n    type filter hook {hook} priority -500; policy drop;\n{own}  }}\n"
        )
    };
    let input = chain("prerouting", "    iif \"lo\" accept\n");
    let output = chain("output", "    oif \"lo\" accept\n");
    format!(
        "{clear}table inet {FIREWALL} {{\n{input}{output}}}\n\
         table arp {FIREWALL} {{\n{arp_in}{arp_out}}}\n",
        clear = firewall_cleared(),
        arp_in = chain("input", ""),
        arp_out = chain("output", ""),
    )
}

/// Naming a table first makes sure there is one to delete.
fn firewall_cleared() -> String {
    ["inet", "arp"]
        .iter()
        .map(|family| format!("table {family} {FIREWALL} {{}}\ndelete table {family} {FIREWALL}\n"))
        .collect()
}

fn firewall_on() -> anyhow::Result<()> {
    nft(&firewall())
}

fn firewall_off() -> anyhow::Result<()> {
    nft(&firewall_cleared())
}

fn firewall_is_on() -> bool {
    ["inet", "arp"].iter().all(|family| {
        system::output("nft", &["list", "table", family, FIREWALL])
            .is_ok_and(|table| table.matches("policy drop").count() == 2)
    })
}

fn nft(rules: &str) -> anyhow::Result<()> {
    let mut nft = Command::new("nft")
        .args(["-f", "-"])
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("can't run nft")?;
    if let Some(mut stdin) = nft.stdin.take() {
        stdin.write_all(rules.as_bytes())?;
    }
    let out = nft.wait_with_output()?;
    if !out.status.success() {
        bail!("nft: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

/// polkit reads the rule again by itself.
fn permissions_off() -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    replace(Path::new(PERMISSIONS), PERMISSIONS_TEXT)?;
    // polkit has its own user, who must be able to read it.
    let folder = Path::new(PERMISSIONS).parent().context("no folder")?;
    fs::set_permissions(folder, fs::Permissions::from_mode(0o755))?;
    Ok(())
}

/// Every radio, by its number in the kernel.
fn radios() -> Vec<(u32, Radio)> {
    let folders = fs::read_dir("/sys/class/rfkill")
        .into_iter()
        .flatten()
        .flatten();
    folders
        .filter_map(|folder| {
            let text = |file: &str| {
                let text = fs::read_to_string(folder.path().join(file)).ok()?;
                Some(text.trim().to_owned())
            };
            let radio = Radio {
                name: text("name")?,
                kind: text("type")?,
                off: text("soft")? == "1",
            };
            Some((text("index")?.parse().ok()?, radio))
        })
        .collect()
}

/// All radios, and those plugged in later: the kernel keeps this as their first state.
fn all_radios(off: bool) -> anyhow::Result<()> {
    const CHANGE_ALL: u8 = 3;
    tell_radios(0, CHANGE_ALL, off)
}

fn set_radio(number: u32, off: bool) -> anyhow::Result<()> {
    const CHANGE: u8 = 2;
    tell_radios(number, CHANGE, off)
}

/// systemd saves a change only after a few seconds, so what it would bring back can be older than
/// what was on before.
fn remember_radio(number: u32, kind: &str, off: bool) -> anyhow::Result<()> {
    let device = format!("/sys/class/rfkill/rfkill{number}");
    let about = system::output("udevadm", &["info", "--query=property", &device])?;
    let place = about.lines().find_map(|line| line.strip_prefix("ID_PATH="));
    let name = place.map_or(kind.to_owned(), |place| format!("{place}:{kind}"));
    let file = Path::new("/var/lib/systemd/rfkill").join(name);
    // One it never saved stays as it is.
    if file.exists() {
        fs::write(file, if off { "1\n" } else { "0\n" })?;
    }
    Ok(())
}

/// `struct rfkill_event`: number, kind (0 is every kind), what to do, soft and hard block.
fn tell_radios(number: u32, what: u8, off: bool) -> anyhow::Result<()> {
    // Without a radio, the kernel's part for them isn't even loaded.
    let open = |path: &str| File::options().write(true).open(path);
    let mut radios = match open(RADIOS).or_else(|_| open(&format!("{AWAY}/rfkill"))) {
        Ok(radios) => radios,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err.into()),
    };
    let mut event = [0; 8];
    event[..4].copy_from_slice(&number.to_ne_bytes());
    event[5] = what;
    event[6] = off.into();
    radios.write_all(&event)?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Camera,
    Microphone,
    /// The switch of all radios, which whoever sits at the computer may use.
    Radios,
}

/// What a device file is, by its name: "video0", "pcmC0D0c" (c is for capture), "rfkill".
fn kind(name: &str) -> Option<Kind> {
    if name == "rfkill" {
        return Some(Kind::Radios);
    }
    let number = |text: &str| !text.is_empty() && text.chars().all(|c| c.is_ascii_digit());
    if name.strip_prefix("video").is_some_and(number) {
        return Some(Kind::Camera);
    }
    let (card, device) = name
        .strip_prefix("pcmC")?
        .strip_suffix('c')?
        .split_once('D')?;
    (number(card) && number(device)).then_some(Kind::Microphone)
}

fn class(kind: Kind) -> &'static str {
    match kind {
        Kind::Camera => "/sys/class/video4linux",
        Kind::Microphone => "/sys/class/sound",
        Kind::Radios => "/sys/class/misc",
    }
}

fn home(kind: Kind) -> &'static str {
    match kind {
        Kind::Camera | Kind::Radios => "/dev",
        Kind::Microphone => "/dev/snd",
    }
}

fn files(folder: &str) -> Vec<(Kind, PathBuf)> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    entries
        .filter_map(|entry| Some((kind(entry.file_name().to_str()?)?, entry.path())))
        .collect()
}

/// Some video devices only turn one video into another, for players. Those stay.
fn records(name: &str) -> bool {
    let said = system::output("/usr/lib/udev/v4l_id", &[&format!("/dev/{name}")]);
    // One that doesn't say counts as a camera.
    said.map_or(true, |said| {
        said.lines()
            .find_map(|line| line.strip_prefix("ID_V4L_CAPABILITIES="))
            .is_none_or(|abilities| abilities.contains(":capture:"))
    })
}

/// Moves a device file out of reach. udev runs this for new ones.
fn hide(path: &Path) -> anyhow::Result<()> {
    let name = path.file_name().and_then(|name| name.to_str());
    let name = name.context("not a device")?;
    let kind = kind(name).with_context(|| format!("{name} isn't one to hide"))?;
    if kind == Kind::Camera && !records(name) {
        return Ok(());
    }
    let away = Path::new(AWAY);
    match fs::DirBuilder::new().mode(0o700).create(away) {
        Err(err) if err.kind() != std::io::ErrorKind::AlreadyExists => return Err(err.into()),
        _ => {}
    }
    fs::rename(path, away.join(name)).or_else(missing)?;
    Ok(())
}

fn devices_off() -> anyhow::Result<()> {
    // New ones: nobody may open them, and then they are gone. The kernel makes them for root
    // only, so there is no moment in which someone else could.
    let rule = |matches: &str| {
        format!(
            "ACTION!=\"remove\", {matches}, OWNER=\"root\", GROUP=\"root\", MODE=\"0000\", \
             TAG-=\"uaccess\", RUN+=\"/usr/libexec/porcelain-commands lockdown --hide $devnode\"\n"
        )
    };
    let camera = rule("SUBSYSTEM==\"video4linux\", KERNEL==\"video[0-9]*\"");
    let microphone = rule("SUBSYSTEM==\"sound\", KERNEL==\"pcmC*D*c\"");
    let radios = rule("KERNEL==\"rfkill\"");
    replace(Path::new(RULES), &format!("{camera}{microphone}{radios}"))?;
    report(
        "udev",
        system::output("udevadm", &["control", "--reload"]).map(drop),
    );

    // Those that are there.
    let mut hidden = Vec::new();
    for (kind, path) in files("/dev").into_iter().chain(files("/dev/snd")) {
        let numbers = fs::metadata(&path).map(|meta| meta.rdev());
        report("a device", hide(&path));
        if !path.exists()
            && let Ok(numbers) = numbers
        {
            hidden.push((kind, path, numbers));
        }
    }
    // Those recording: a camera is plugged out and in again, which its program survives.
    for (kind, path, numbers) in &hidden {
        if *kind == Kind::Camera && !users(&BTreeSet::from([*numbers])).is_empty() {
            report("a camera", replug(path));
        }
    }
    let (radios, recorders): (Vec<_>, Vec<_>) =
        hidden.iter().partition(|(kind, ..)| *kind == Kind::Radios);
    let numbers =
        |list: Vec<&(Kind, PathBuf, u64)>| list.iter().map(|(.., number)| *number).collect();
    // The system's own programs only follow the radios.
    report(
        "the radios",
        cut_off(&numbers(radios), |pid| !is_admins(pid)),
    );
    cut_off(&numbers(recorders), |_| true)
}

/// Whoever still has one of these open is ended. For microphones that is the sound server,
/// which starts again by itself, without them.
fn cut_off(numbers: &BTreeSet<u64>, counts: impl Fn(i32) -> bool) -> anyhow::Result<()> {
    let start = Instant::now();
    loop {
        let mut users = users(numbers);
        users.retain(|pid| counts(*pid));
        if users.is_empty() {
            return Ok(());
        }
        if start.elapsed() > PATIENCE {
            bail!("still in use by {users:?}");
        }
        for pid in users {
            if let Some(pid) = Pid::from_raw(pid) {
                let _ = kill_process(pid, Signal::KILL);
            }
        }
        thread::sleep(STEP);
    }
}

fn is_admins(pid: i32) -> bool {
    fs::metadata(format!("/proc/{pid}")).is_ok_and(|meta| meta.uid() == 0)
}

/// The processes with one of these devices open, or its memory mapped.
fn users(numbers: &BTreeSet<u64>) -> Vec<i32> {
    // Whoever holds a camera from before it was plugged out holds nothing: the kernel has
    // forgotten it, and the camera has another number now.
    let is_there = |number: &&u64| {
        let (major, minor) = (rustix::fs::major(**number), rustix::fs::minor(**number));
        system::exists(&format!("/sys/dev/char/{major}:{minor}"))
    };
    let numbers: BTreeSet<u64> = numbers.iter().filter(is_there).copied().collect();
    if numbers.is_empty() {
        return Vec::new();
    }
    system::processes()
        .filter(|pid| {
            let files = fs::read_dir(format!("/proc/{pid}/fd"));
            let open = files.into_iter().flatten().flatten().any(|file| {
                fs::metadata(file.path()).is_ok_and(|meta| {
                    meta.file_type().is_char_device() && numbers.contains(&meta.rdev())
                })
            });
            let mapped = || {
                let maps = fs::read_to_string(format!("/proc/{pid}/maps"));
                maps.is_ok_and(|maps| maps.contains(&format!("{AWAY}/pcm")))
            };
            open || mapped()
        })
        .collect()
}

fn replug(path: &Path) -> anyhow::Result<()> {
    let name = path.file_name().unwrap_or_default();
    let device = Path::new(class(Kind::Camera)).join(name).join("device");
    let device = fs::canonicalize(device)?;
    let driver = fs::canonicalize(device.join("driver"))?;
    // Only for USB cameras: others don't all survive it.
    if driver.file_name().is_none_or(|driver| driver != "uvcvideo") {
        return Ok(());
    }
    let address = device
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    fs::write(driver.join("unbind"), &address)?;
    fs::write(driver.join("bind"), &address)?;
    system::output("udevadm", &["settle", "--timeout=5"]).map(drop)
}

fn devices_on() -> anyhow::Result<()> {
    fs::remove_file(RULES).or_else(missing)?;
    report(
        "udev",
        system::output("udevadm", &["control", "--reload"]).map(drop),
    );
    // One that was being hidden just now is waited for.
    let _ = system::output("udevadm", &["settle", "--timeout=5"]);
    let hidden = files(AWAY);
    for (kind, path) in &hidden {
        let name = path.file_name().unwrap_or_default();
        // One that was pulled out meanwhile is only a file.
        if Path::new(class(*kind)).join(name).exists() {
            fs::rename(path, Path::new(home(*kind)).join(name))?;
        } else {
            fs::remove_file(path)?;
        }
    }
    fs::remove_dir(AWAY).or_else(missing)?;
    if !hidden.is_empty() {
        report("the radios", update_radio_file());
        // udev gives the rights back, and tells the sound server.
        let subsystems = ["--subsystem-match=video4linux", "--subsystem-match=sound"];
        let trigger = [&["trigger", "--action=change", "--settle"], &subsystems[..]].concat();
        system::output("udevadm", &trigger)?;
        restart_sound();
    }
    Ok(())
}

/// A sound server that started without the microphones wouldn't look for them again. systemd
/// starts it anew.
fn restart_sound() {
    let on = fs::metadata(lockdown::FILE).and_then(|meta| meta.modified());
    let Some(on) = on.ok().and_then(|at| at.elapsed().ok()) else {
        return;
    };
    for pid in system::processes() {
        if system::program(pid).is_some_and(|program| program == "pipewire")
            && age(pid).is_none_or(|age| age <= on)
            && let Some(pid) = Pid::from_raw(pid)
        {
            let _ = kill_process(pid, Signal::KILL);
        }
    }
}

/// How long a process has been running.
fn age(pid: i32) -> Option<Duration> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // After the name, which can hold anything: the 20th word, in ticks since the start.
    let start: f64 = stat
        .rsplit_once(')')?
        .1
        .split_whitespace()
        .nth(19)?
        .parse()
        .ok()?;
    let start = start / rustix::param::clock_ticks_per_second() as f64;
    let uptime = fs::read_to_string("/proc/uptime").ok()?;
    let uptime: f64 = uptime.split_whitespace().next()?.parse().ok()?;
    Some(Duration::from_secs_f64((uptime - start).max(0.)))
}

/// Lets udev set the rights of the radios' file again.
fn update_radio_file() -> anyhow::Result<()> {
    if !system::exists(RADIOS) {
        return Ok(());
    }
    let trigger = [
        "trigger",
        "--action=change",
        "--settle",
        "/sys/class/misc/rfkill",
    ];
    system::output("udevadm", &trigger).map(drop)
}

fn is_cut_off(kind: Kind) -> bool {
    let seen = files(home(kind))
        .into_iter()
        .filter(|(found, _)| *found == kind)
        .any(|(_, path)| {
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            kind == Kind::Microphone || records(&name)
        });
    let hidden = files(AWAY).into_iter().filter(|(found, _)| *found == kind);
    let numbers = hidden
        .filter_map(|(_, path)| Some(fs::metadata(path).ok()?.rdev()))
        .collect();
    !seen && users(&numbers).is_empty() && system::exists(RULES)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_cameras_and_microphones() {
        assert_eq!(kind("video0"), Some(Kind::Camera));
        assert_eq!(kind("video12"), Some(Kind::Camera));
        assert_eq!(kind("rfkill"), Some(Kind::Radios));
        assert_eq!(kind("pcmC0D0c"), Some(Kind::Microphone));
        assert_eq!(kind("pcmC1D13c"), Some(Kind::Microphone));
        for other in [
            "video",
            "videoX",
            "pcmC0D0p",
            "controlC0",
            "pcmCD0c",
            "timer",
        ] {
            assert_eq!(kind(other), None, "{other}");
        }
    }

    #[test]
    fn knows_how_long_a_process_runs() {
        let age = age(std::process::id().cast_signed()).unwrap();
        assert!(age < Duration::from_secs(600), "{age:?}");
        assert!(super::age(1).unwrap() >= age);
    }

    #[test]
    fn finds_keys() {
        // A mouse: its buttons are keys 0x110 and up. A keyboard: Q is key 16.
        assert!(has_key("ff0000 0 0 0 0", 0x110));
        assert!(!has_key("ff0000 0 0 0 0", 16));
        assert!(has_key("fffffffffffffffe", 16));
        assert!(!has_key("", 16));
    }

    #[test]
    fn the_firewall_drops_everything_but_the_computers_own_talk() {
        let rules = firewall();
        assert_eq!(rules.matches("policy drop").count(), 4);
        assert_eq!(rules.matches("accept").count(), 2);
        assert!(rules.contains("iif \"lo\" accept") && rules.contains("oif \"lo\" accept"));
    }
}
