//! Night light, from the settings file to the displays' color tables. The daemon runs against a
//! small compositor made for this test, because niri only has color tables on real displays.
//! The time of day is chosen through the time zone.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read as _;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use wayland_protocols_wlr::gamma_control::v1::server::{
    zwlr_gamma_control_manager_v1::{self, ZwlrGammaControlManagerV1},
    zwlr_gamma_control_v1::{self, ZwlrGammaControlV1},
};
use wayland_server::backend::{ClientData, ClientId, GlobalId};
use wayland_server::protocol::wl_output::{self, WlOutput};
use wayland_server::{
    Client, DataInit, Dispatch, Display, DisplayHandle, GlobalDispatch, ListeningSocket, New,
    Resource,
};

const TABLE: usize = 256;

/// The brightest red, green and blue a display shows; `None` with its own colors.
type White = Option<[u16; 3]>;

#[derive(Clone)]
struct Screen {
    name: String,
    /// Whether it has a color table.
    table: bool,
}

/// Everything each display was told, in order.
type Shown = Arc<Mutex<BTreeMap<String, Vec<White>>>>;

struct Compositor {
    shown: Shown,
}

struct Quiet;
impl ClientData for Quiet {}

impl GlobalDispatch<WlOutput, Screen> for Compositor {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        output: New<WlOutput>,
        screen: &Screen,
        init: &mut DataInit<'_, Self>,
    ) {
        let output = init.init(output, screen.clone());
        output.name(screen.name.clone());
        output.done();
    }
}

impl Dispatch<WlOutput, Screen> for Compositor {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &WlOutput,
        _: wl_output::Request,
        _: &Screen,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }
}

impl GlobalDispatch<ZwlrGammaControlManagerV1, ()> for Compositor {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        manager: New<ZwlrGammaControlManagerV1>,
        (): &(),
        init: &mut DataInit<'_, Self>,
    ) {
        init.init(manager, ());
    }
}

impl Dispatch<ZwlrGammaControlManagerV1, ()> for Compositor {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &ZwlrGammaControlManagerV1,
        request: zwlr_gamma_control_manager_v1::Request,
        (): &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        if let zwlr_gamma_control_manager_v1::Request::GetGammaControl { id, output } = request {
            let screen = output.data::<Screen>().unwrap().clone();
            let control = init.init(id, screen.clone());
            if screen.table {
                control.gamma_size(TABLE as u32);
            } else {
                control.failed();
            }
        }
    }
}

impl Dispatch<ZwlrGammaControlV1, Screen> for Compositor {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &ZwlrGammaControlV1,
        request: zwlr_gamma_control_v1::Request,
        screen: &Screen,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        let white = match request {
            zwlr_gamma_control_v1::Request::SetGamma { fd } => {
                let mut bytes = Vec::new();
                fs::File::from(fd).read_to_end(&mut bytes).unwrap();
                assert_eq!(bytes.len(), 3 * TABLE * 2);
                let (steps, _) = bytes.as_chunks();
                let table: Vec<u16> = steps.iter().map(|b| u16::from_ne_bytes(*b)).collect();
                for channel in table.as_chunks::<TABLE>().0 {
                    assert_eq!(channel[0], 0, "black stays black");
                    assert!(channel.is_sorted());
                }
                Some([0, 1, 2].map(|i| table[(i + 1) * TABLE - 1]))
            }
            zwlr_gamma_control_v1::Request::Destroy => None,
            _ => return,
        };
        let mut shown = state.shown.lock().unwrap();
        shown.entry(screen.name.clone()).or_default().push(white);
    }

    fn destroyed(_: &mut Self, _: ClientId, _: &ZwlrGammaControlV1, _: &Screen) {}
}

enum Plug {
    In(Screen),
    Out(String),
}

/// A session with displays, a settings file and the daemon.
struct Session {
    dir: PathBuf,
    shown: Shown,
    plug: Sender<Plug>,
    daemon: Child,
}

impl Session {
    /// `screens`: names, and whether each has a color table. `zone` is the TZ variable.
    fn start(screens: &[(&str, bool)], night_light: &str, zone: Option<&str>) -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "porcelain-night-light-{}-{}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(dir.join("porcelain")).unwrap();
        fs::create_dir_all(dir.join("run")).unwrap();
        let shown = Shown::default();
        let (plug, plugged) = channel();
        for (name, table) in screens {
            plug.send(Plug::In(Screen {
                name: (*name).to_owned(),
                table: *table,
            }))
            .unwrap();
        }
        let socket = ListeningSocket::bind_absolute(dir.join("wayland")).unwrap();
        thread::spawn({
            let shown = shown.clone();
            move || serve(&socket, shown, &plugged)
        });
        write(&dir, night_light);
        let mut command = Command::new(env!("CARGO_BIN_EXE_porcelain-settings-daemon"));
        command
            .env("XDG_RUNTIME_DIR", dir.join("run"))
            .env("XDG_CONFIG_HOME", &dir)
            .env("HOME", &dir)
            .env("WAYLAND_DISPLAY", dir.join("wayland"))
            .env("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/nonexistent")
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
            .env_remove("NIRI_SOCKET")
            .env_remove("TZ");
        if let Some(zone) = zone {
            command.env("TZ", zone);
        }
        let daemon = command.spawn().unwrap();
        Self {
            dir,
            shown,
            plug,
            daemon,
        }
    }

    fn set(&self, night_light: &str) {
        write(&self.dir, night_light);
    }

    /// Everything a display was told so far.
    fn history(&self, screen: &str) -> Vec<White> {
        let shown = self.shown.lock().unwrap();
        shown.get(screen).cloned().unwrap_or_default()
    }

    fn now(&self, screen: &str) -> White {
        self.history(screen).last().copied().flatten()
    }

    /// Waits until a display has stopped changing, and returns what it shows.
    fn settled(&self, screen: &str) -> White {
        let mut before = self.history(screen).len();
        loop {
            // Much longer than a step, for computers that are busy with something else.
            thread::sleep(Duration::from_secs(1));
            let after = self.history(screen).len();
            if after == before {
                return self.now(screen);
            }
            before = after;
        }
    }

    fn status(&self) -> String {
        fs::read_to_string(self.dir.join("run/porcelain/status.json")).unwrap_or_default()
    }

    /// Nothing wakes the daemon for four seconds. Once is fine: it also wakes when the clock is
    /// set, which virtual machines do now and then. A few tries, in case something was still
    /// going on; a daemon that wakes by itself fails them all.
    fn assert_sleeps(&self) {
        let sleeps = (0..4).any(|_| {
            let before = self.naps();
            thread::sleep(Duration::from_secs(4));
            self.naps() - before <= 1
        });
        assert!(sleeps, "it keeps waking up");
    }

    /// How often the daemon has gone to sleep so far.
    fn naps(&self) -> u64 {
        let status = fs::read_to_string(format!("/proc/{}/status", self.daemon.id())).unwrap();
        let line = status
            .lines()
            .find_map(|l| l.strip_prefix("voluntary_ctxt_switches:"));
        line.unwrap().trim().parse().unwrap()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn write(dir: &std::path::Path, night_light: &str) {
    let text = format!(r#"{{"night_light":{night_light}}}"#);
    fs::write(dir.join("porcelain/.new"), text).unwrap();
    fs::rename(
        dir.join("porcelain/.new"),
        dir.join("porcelain/settings.json"),
    )
    .unwrap();
}

fn serve(socket: &ListeningSocket, shown: Shown, plugged: &Receiver<Plug>) {
    let mut display = Display::<Compositor>::new().unwrap();
    let mut handle = display.handle();
    handle.create_global::<Compositor, ZwlrGammaControlManagerV1, ()>(1, ());
    let mut screens: BTreeMap<String, GlobalId> = BTreeMap::new();
    let mut state = Compositor { shown };
    loop {
        for plug in plugged.try_iter() {
            match plug {
                Plug::In(screen) => {
                    let name = screen.name.clone();
                    let global = handle.create_global::<Compositor, WlOutput, Screen>(4, screen);
                    screens.insert(name, global);
                }
                Plug::Out(name) => {
                    handle.remove_global::<Compositor>(screens.remove(&name).unwrap());
                }
            }
        }
        if let Some(stream) = socket.accept().unwrap() {
            handle.insert_client(stream, Arc::new(Quiet)).unwrap();
        }
        display.dispatch_clients(&mut state).unwrap();
        display.flush_clients().unwrap();
        thread::sleep(Duration::from_millis(5));
    }
}

fn wait_for(what: &str, seconds: u64, mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    while !check() {
        assert!(Instant::now() < deadline, "no {what} after {seconds} s");
        thread::sleep(Duration::from_millis(10));
    }
}

/// A time zone in which it is this late now.
fn zone(hour: i64, minute: i64, second: i64) -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let wanted = hour * 3600 + minute * 60 + second;
    let ahead = (wanted - now.as_secs() as i64).rem_euclid(24 * 3600);
    // Written the other way round: minus is east of Greenwich.
    let (hours, minutes, seconds) = (ahead / 3600, ahead / 60 % 60, ahead % 60);
    format!("XXX-{hours}:{minutes:02}:{seconds:02}")
}

const NIGHT: &str = r#"{"enabled":true,"start":"20:00","end":"07:00","strength":50}"#;

#[test]
fn tints_at_night_and_lets_go_when_turned_off() {
    let session = Session::start(&[("eDP-1", true)], NIGHT, Some(&zone(23, 0, 0)));
    wait_for("tint", 10, || session.now("eDP-1").is_some());
    let [red, green, blue] = session.settled("eDP-1").unwrap();
    assert_eq!(red, u16::MAX);
    assert!(green < red && blue < green, "{red} {green} {blue}");

    // It came gently: many small steps, each a little warmer.
    let steps: Vec<u16> = session
        .history("eDP-1")
        .into_iter()
        .flatten()
        .map(|w| w[2])
        .collect();
    assert!(steps.len() >= 10, "{steps:?}");
    assert!(steps.is_sorted_by(|a, b| a >= b), "{steps:?}");

    // Stronger is warmer, weaker is colder, at once.
    session.set(r#"{"enabled":true,"start":"20:00","end":"07:00","strength":100}"#);
    wait_for("warmer tint", 15, || {
        session.now("eDP-1").unwrap()[2] < blue
    });
    let warmest = session.settled("eDP-1").unwrap()[2];
    session.set(r#"{"enabled":true,"start":"20:00","end":"07:00","strength":20}"#);
    wait_for("colder tint", 15, || {
        session.now("eDP-1").unwrap()[2] > blue
    });
    assert!(session.settled("eDP-1").unwrap()[2] > warmest);

    // Off gives the display its own colors back, gently too.
    session.set(r#"{"enabled":false}"#);
    wait_for("end of the tint", 15, || session.now("eDP-1").is_none());
}

#[test]
fn leaves_the_day_alone() {
    let session = Session::start(&[("eDP-1", true)], NIGHT, Some(&zone(12, 0, 0)));
    wait_for("status", 10, || session.status().contains("eDP-1"));
    thread::sleep(Duration::from_millis(500));
    assert_eq!(session.now("eDP-1"), None);
    // Another end of the night: now it is still on.
    session.set(r#"{"enabled":true,"start":"20:00","end":"13:00"}"#);
    wait_for("tint", 15, || session.now("eDP-1").is_some());
}

#[test]
fn a_new_strength_shows_by_day_for_a_moment() {
    let strength =
        |n: u8| format!(r#"{{"enabled":true,"start":"20:00","end":"07:00","strength":{n}}}"#);
    let session = Session::start(
        &[("eDP-1", true)],
        r#"{"enabled":false}"#,
        Some(&zone(12, 0, 0)),
    );
    wait_for("status", 10, || session.status().contains("eDP-1"));
    // Nothing shows while it's off, nor when it's only turned on.
    session.set(r#"{"enabled":false,"strength":90}"#);
    thread::sleep(Duration::from_millis(500));
    session.set(&strength(90));
    thread::sleep(Duration::from_millis(500));
    assert_eq!(session.history("eDP-1"), [None]);

    // A slider that moves for longer than the moment lasts: the display follows it all along.
    let mut last = Instant::now();
    for n in 10..=40 {
        session.set(&strength(2 * n));
        last = Instant::now();
        thread::sleep(Duration::from_millis(100));
    }
    let slide = session.history("eDP-1");
    assert!(slide.len() > 10, "{slide:?}");
    assert!(slide[1..].iter().all(Option::is_some), "{slide:?}");

    // Two seconds after the last change it goes back, gently.
    let warmest = || {
        let history = session.history("eDP-1").into_iter().flatten();
        history.map(|white| white[2]).min().unwrap()
    };
    wait_for("change back", 15, || {
        session
            .now("eDP-1")
            .is_none_or(|white| white[2] > warmest())
    });
    let after = last.elapsed();
    assert!(after > Duration::from_millis(1900), "{after:?}");
    let steps = session.history("eDP-1").len();
    wait_for("end of the tint", 15, || session.now("eDP-1").is_none());
    assert!(session.history("eDP-1").len() - steps > 10);
    let shown = warmest();

    // What it showed is what the night will bring at that strength.
    session.set(r#"{"enabled":true,"start":"20:00","end":"13:00","strength":80}"#);
    wait_for("tint", 15, || session.now("eDP-1").is_some());
    assert_eq!(session.settled("eDP-1").unwrap()[2], shown);

    // Turning it off ends it without waiting for the two seconds. Timed a few times, because
    // the computer may be busy.
    session.set(&strength(80));
    wait_for("end of the tint", 15, || session.now("eDP-1").is_none());
    let quick = (0..5).any(|n| {
        session.set(&strength(90 + n));
        wait_for("tint", 15, || session.now("eDP-1").is_some());
        session.set(r#"{"enabled":false}"#);
        let off = Instant::now();
        wait_for("end of the tint", 15, || session.now("eDP-1").is_none());
        let quick = off.elapsed() < Duration::from_millis(1500);
        session.set(&strength(80));
        thread::sleep(Duration::from_millis(500));
        quick
    });
    assert!(quick);

    // And then it's quiet again.
    session.assert_sleeps();
}

#[test]
fn comes_on_by_itself_at_the_start_time() {
    let session = Session::start(&[("eDP-1", true)], NIGHT, Some(&zone(19, 59, 52)));
    wait_for("status", 15, || session.status().contains("eDP-1"));
    assert_eq!(session.now("eDP-1"), None);
    // The slow fade: small steps, five seconds apart. One of the first few shows it, even if the
    // computer was busy during another.
    wait_for("first step", 20, || session.now("eDP-1").is_some());
    let mut blue = session.now("eDP-1").unwrap()[2];
    assert!(blue > u16::MAX / 100 * 95, "{blue}");
    let slow = (0..4).any(|_| {
        let (before, at) = (blue, Instant::now());
        wait_for("next step", 15, || {
            blue = session.now("eDP-1").unwrap()[2];
            blue < before
        });
        at.elapsed() > Duration::from_secs(3)
    });
    assert!(slow);
}

#[test]
fn goes_away_by_itself_at_the_end_time() {
    let session = Session::start(&[("eDP-1", true)], NIGHT, Some(&zone(6, 59, 54)));
    wait_for("tint", 15, || session.now("eDP-1").is_some());
    let night = session.settled("eDP-1").unwrap()[2];
    wait_for("first step back", 15, || {
        session.now("eDP-1").unwrap()[2] > night
    });
}

#[test]
fn a_display_plugged_in_later_is_tinted_too() {
    let session = Session::start(&[("eDP-1", true)], NIGHT, Some(&zone(23, 0, 0)));
    wait_for("tint", 10, || session.now("eDP-1").is_some());
    let laptop = session.settled("eDP-1");
    let plug = |name: &str, table| {
        let screen = Screen {
            name: name.to_owned(),
            table,
        };
        session.plug.send(Plug::In(screen)).unwrap();
    };
    plug("HDMI-A-1", true);
    wait_for("tint on the second display", 15, || {
        session.now("HDMI-A-1") == laptop
    });
    // Out and in again.
    session.plug.send(Plug::Out("HDMI-A-1".into())).unwrap();
    wait_for("display gone", 15, || {
        !session.status().contains("HDMI-A-1")
    });
    session.shown.lock().unwrap().remove("HDMI-A-1");
    plug("HDMI-A-1", true);
    wait_for("tint again", 15, || session.now("HDMI-A-1") == laptop);
}

#[test]
fn tells_which_displays_cant() {
    let session = Session::start(
        &[("eDP-1", true), ("USB-1", false)],
        r#"{"enabled":false}"#,
        None,
    );
    let says = |name: &str, works: bool| {
        let status = session.status();
        status.contains(&format!("\"{name}\": {works}"))
    };
    wait_for("status", 10, || says("eDP-1", true) && says("USB-1", false));
    // Finding out didn't change any colors.
    assert_eq!(session.history("eDP-1"), [None]);
}

#[test]
fn sleeps_while_nothing_changes() {
    let session = Session::start(&[("eDP-1", true)], NIGHT, Some(&zone(23, 0, 0)));
    wait_for("tint", 10, || session.now("eDP-1").is_some());
    session.assert_sleeps();
}

/// Changes the computer's time zone, so only in a container:
/// `cargo test --test night_light -- --ignored`.
#[test]
#[ignore = "changes /etc/localtime"]
fn follows_a_new_time_zone() {
    let link = |name: &str| {
        let _ = fs::remove_file("/etc/localtime.new");
        std::os::unix::fs::symlink(format!("/usr/share/zoneinfo/{name}"), "/etc/localtime.new")
            .unwrap();
        fs::rename("/etc/localtime.new", "/etc/localtime").unwrap();
    };
    link("Etc/UTC");
    // A window around the time in UTC, and one zone inside it and one outside.
    let hour = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        / 3600
        % 24;
    let window = format!(
        r#"{{"enabled":true,"start":"{:02}:00","end":"{:02}:59"}}"#,
        (hour + 22) % 24,
        (hour + 2) % 24
    );
    let session = Session::start(&[("eDP-1", true)], &window, None);
    wait_for("tint", 10, || session.now("eDP-1").is_some());
    session.settled("eDP-1");
    link("Etc/GMT-10");
    wait_for("end of the tint", 15, || session.now("eDP-1").is_none());
    link("Etc/UTC");
    wait_for("tint again", 15, || session.now("eDP-1").is_some());
}
