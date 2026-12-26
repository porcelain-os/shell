//! Whether there is a touchpad and what it can do, from the kernel's descriptions of its devices
//! and niri's answer to the status file that the Settings pages read. The devices are files in a
//! folder of the test's own.

use std::fs;
use std::io::{BufRead as _, BufReader, Write as _};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use porcelain_settings::status::Status;
use serde_json::{Value, json};

struct Computer {
    dir: PathBuf,
    /// The touchpads as niri knows them; `None` for a niri that doesn't know the question.
    known: Arc<Mutex<Option<Value>>>,
    daemon: Option<Child>,
}

impl Computer {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("porcelain-{name}-{}", std::process::id()));
        for folder in ["porcelain", "run", "dev/input/by-path", "sys/class/input"] {
            fs::create_dir_all(dir.join(folder)).unwrap();
        }
        let known = Arc::new(Mutex::new(None));
        let socket = UnixListener::bind(dir.join("niri")).unwrap();
        let touchpads = known.clone();
        thread::spawn(move || {
            for stream in socket.incoming() {
                let mut stream = stream.unwrap();
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                let reply = if line.trim() == r#""Touchpads""# {
                    match &*touchpads.lock().unwrap() {
                        Some(known) => json!({ "Ok": { "Touchpads": known } }),
                        None => json!({ "Err": "error parsing request" }),
                    }
                } else {
                    json!({ "Ok": "Handled" })
                };
                writeln!(stream, "{reply}").unwrap();
            }
        });
        Self {
            dir,
            known,
            daemon: None,
        }
    }

    /// What niri says about each touchpad's right clicks.
    fn niri_knows(&self, right_clicks: &[&[&str]]) {
        let touchpad = |clicks: &&[&str]| json!({ "name": "Touchpad", "right_click": clicks });
        *self.known.lock().unwrap() = Some(right_clicks.iter().map(touchpad).collect());
    }

    /// Like the kernel: the description first, then the device.
    fn plug_in(&self, device: &str, properties: &str, abs: &str, key: &str) {
        let about = self.dir.join("sys/class/input").join(device).join("device");
        fs::create_dir_all(about.join("capabilities")).unwrap();
        let write = |file: &str, bits: &str| fs::write(about.join(file), format!("{bits}\n"));
        write("properties", properties).unwrap();
        write("capabilities/abs", abs).unwrap();
        write("capabilities/key", key).unwrap();
        fs::write(self.dir.join("dev/input").join(device), "").unwrap();
    }

    fn plug_in_touchpad(&self, device: &str) {
        self.plug_in(device, "5", "2e0800000000003", "e520 10000 0 0 0 0");
    }

    /// The device goes first, and its description a little later.
    fn unplug(&self, device: &str) {
        fs::remove_file(self.dir.join("dev/input").join(device)).unwrap();
    }

    fn start(&mut self) {
        let daemon = Command::new(env!("CARGO_BIN_EXE_porcelain-settings-daemon"))
            .env("PORCELAIN_DEVICES", &self.dir)
            .env("XDG_RUNTIME_DIR", self.dir.join("run"))
            .env("XDG_CONFIG_HOME", &self.dir)
            .env("HOME", &self.dir)
            .env("WAYLAND_DISPLAY", self.dir.join("nothing"))
            .env("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/nonexistent")
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
            .env("NIRI_SOCKET", self.dir.join("niri"))
            .spawn()
            .unwrap();
        self.daemon = Some(daemon);
    }

    fn status(&self) -> Option<Status> {
        let text = fs::read_to_string(self.dir.join("run/porcelain/status.json")).ok()?;
        serde_json::from_str(&text).ok()
    }

    fn wait_for(&self, what: &str, is: impl Fn(&Status) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !self.status().is_some_and(|status| is(&status)) {
            let status = self.status();
            assert!(Instant::now() < deadline, "not {what}: {status:?}");
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn wait_for_touchpad(&self, there: bool) {
        self.wait_for("the right touchpad", |status| status.touchpad == there);
    }
}

impl Drop for Computer {
    fn drop(&mut self) {
        if let Some(daemon) = &mut self.daemon {
            let _ = daemon.kill();
            let _ = daemon.wait();
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn a_touchpad_comes_and_goes() {
    let mut desktop = Computer::new("desktop");
    desktop.plug_in("event0", "0", "0", "1f0000 0 0 0 0");
    desktop.start();
    desktop.wait_for_touchpad(false);
    desktop.plug_in_touchpad("event1");
    desktop.wait_for_touchpad(true);
    // Another mouse changes nothing, and neither does losing one of two touchpads.
    desktop.plug_in("event2", "0", "0", "1f0000 0 0 0 0");
    desktop.plug_in_touchpad("event3");
    desktop.unplug("event1");
    thread::sleep(Duration::from_millis(300));
    desktop.wait_for_touchpad(true);
    desktop.unplug("event3");
    desktop.wait_for_touchpad(false);
}

#[test]
fn a_laptop_has_one_from_the_start() {
    let mut laptop = Computer::new("laptop");
    laptop.plug_in_touchpad("event4");
    laptop.start();
    laptop.wait_for_touchpad(true);
}

#[test]
fn niri_says_which_right_clicks_there_are() {
    let both: &[&str] = &["corner", "two_fingers"];
    let mut laptop = Computer::new("right-click");
    laptop.plug_in_touchpad("event4");
    laptop.niri_knows(&[both]);
    laptop.start();
    laptop.wait_for("both right clicks", |s| {
        s.right_click && !s.touchpad_buttons
    });
    // A second one, with real buttons.
    laptop.niri_knows(&[both, &[]]);
    laptop.plug_in_touchpad("event5");
    laptop.wait_for("real buttons", |s| s.right_click && s.touchpad_buttons);
    laptop.niri_knows(&[&[]]);
    laptop.unplug("event4");
    laptop.wait_for("only buttons", |s| !s.right_click && s.touchpad_buttons);
    laptop.niri_knows(&[]);
    laptop.unplug("event5");
    laptop.wait_for("nothing", |s| {
        !(s.touchpad || s.right_click || s.touchpad_buttons)
    });
}

#[test]
fn an_older_niri_has_no_choice_of_right_click() {
    let mut laptop = Computer::new("older-right-click");
    laptop.plug_in_touchpad("event4");
    laptop.start();
    laptop.wait_for("a touchpad", |s| s.touchpad);
    laptop.wait_for("no choice", |s| !(s.right_click || s.touchpad_buttons));
}
