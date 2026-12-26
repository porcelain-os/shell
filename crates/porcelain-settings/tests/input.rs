//! The mouse, touchpad and keyboard settings, from the settings file to niri's socket. What niri
//! does with them is for its own tests, and for porcelain/test-daemon.sh with a niri that has
//! `SetInput`.

use std::fs;
use std::io::{BufRead as _, BufReader, Write as _};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

/// The daemon, with a stand-in for niri that keeps the `SetInput` requests.
struct Session {
    dir: PathBuf,
    requests: Receiver<Value>,
    daemon: Child,
}

impl Session {
    /// `known`: whether this niri knows the request.
    fn start(name: &str, known: bool, input: &Value) -> Self {
        let dir = std::env::temp_dir().join(format!("porcelain-{name}-{}", std::process::id()));
        fs::create_dir_all(dir.join("porcelain")).unwrap();
        fs::create_dir_all(dir.join("run")).unwrap();
        let socket = UnixListener::bind(dir.join("niri")).unwrap();
        let (sender, requests) = channel();
        thread::spawn(move || {
            for stream in socket.incoming() {
                let mut stream = stream.unwrap();
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                let request: Value = serde_json::from_str(&line).unwrap();
                let reply = if let Some(input) = request.get("SetInput") {
                    sender.send(input.clone()).unwrap();
                    if known {
                        json!({ "Ok": "Handled" })
                    } else {
                        json!({ "Err": "error parsing request" })
                    }
                } else if request == "Outputs" {
                    json!({ "Ok": { "Outputs": {} } })
                } else {
                    json!({ "Ok": "Handled" })
                };
                writeln!(stream, "{reply}").unwrap();
            }
        });
        save(&dir, input);
        let daemon = Command::new(env!("CARGO_BIN_EXE_porcelain-settings-daemon"))
            .env("XDG_RUNTIME_DIR", dir.join("run"))
            .env("XDG_CONFIG_HOME", &dir)
            .env("HOME", &dir)
            .env("NIRI_SOCKET", dir.join("niri"))
            .env("WAYLAND_DISPLAY", dir.join("nothing"))
            .env("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/nonexistent")
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
            .spawn()
            .unwrap();
        Self {
            dir,
            requests,
            daemon,
        }
    }

    fn set(&self, input: &Value) {
        save(&self.dir, input);
    }

    fn request(&self) -> Value {
        self.requests
            .recv_timeout(Duration::from_secs(10))
            .expect("no SetInput after 10 s")
    }

    fn assert_quiet(&self) {
        let request = self.requests.recv_timeout(Duration::from_millis(700));
        assert!(request.is_err(), "{request:?}");
    }

    fn status(&self) -> Value {
        // It's written right after the settings were sent.
        thread::sleep(Duration::from_millis(500));
        let text = fs::read_to_string(self.dir.join("run/porcelain/status.json")).unwrap();
        serde_json::from_str(&text).unwrap()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn save(dir: &std::path::Path, input: &Value) {
    let (new, file) = (
        dir.join("porcelain/.new"),
        dir.join("porcelain/settings.json"),
    );
    fs::write(&new, json!({ "input": input }).to_string()).unwrap();
    fs::rename(new, file).unwrap();
}

/// Everything niri is told when nothing is set.
fn defaults() -> Value {
    json!({
        "mouse": {
            "natural_scroll": false, "speed": 0.0, "scroll_speed": 1.0, "left_handed": false
        },
        "touchpad": {
            "natural_scroll": true, "speed": 0.0, "scroll_speed": 1.0, "left_handed": false,
            "tap_to_click": true, "right_click": "corner", "ignore_while_typing": true
        },
        "keyboard": { "repeat_delay": 600, "repeat_rate": 25 }
    })
}

#[test]
fn every_setting_reaches_niri() {
    let session = Session::start("input", true, &json!({}));
    assert_eq!(session.request(), defaults());
    assert_eq!(session.status()["input"], true);

    for (device, setting, value) in [
        ("mouse", "natural_scroll", json!(true)),
        ("mouse", "speed", json!(0.4)),
        ("mouse", "scroll_speed", json!(2.0)),
        ("mouse", "left_handed", json!(true)),
        ("touchpad", "natural_scroll", json!(false)),
        ("touchpad", "speed", json!(-0.4)),
        ("touchpad", "scroll_speed", json!(0.5)),
        ("touchpad", "left_handed", json!(true)),
        ("touchpad", "tap_to_click", json!(false)),
        ("touchpad", "right_click", json!("two_fingers")),
        ("touchpad", "ignore_while_typing", json!(false)),
        ("keyboard", "switch_shortcut", json!("super_space")),
        ("keyboard", "switch_shortcut", json!("alt_shift")),
        ("keyboard", "switch_shortcut", json!("caps_lock")),
        ("keyboard", "switch_shortcut", json!("none")),
        ("keyboard", "repeat_delay", json!(300)),
        ("keyboard", "repeat_rate", json!(40)),
        (
            "keyboard",
            "layouts",
            json!([{ "layout": "us", "variant": "" }, { "layout": "cz", "variant": "qwerty" }]),
        ),
    ] {
        session.set(&json!({ device: { setting: value } }));
        // The one before is back at its default.
        let mut wanted = defaults();
        wanted[device][setting] = value;
        // New layouts need a shortcut; the installer's keep theirs.
        if setting == "layouts" {
            wanted["keyboard"]["switch_shortcut"] = json!("super_space");
        }
        assert_eq!(session.request(), wanted, "{device} {setting}");
    }

    // Saving something else doesn't disturb the keyboard.
    let same = json!([{ "layout": "us", "variant": "" }, { "layout": "cz", "variant": "qwerty" }]);
    session.set(&json!({ "keyboard": { "layouts": same, "repeat_delay": 600 } }));
    session.assert_quiet();
}

#[test]
fn niri_never_gets_what_it_would_refuse() {
    let layout = |layout: &str| json!({ "layout": layout, "variant": "" });
    let session = Session::start(
        "bad-input",
        true,
        &json!({
            "mouse": { "speed": 7.0, "scroll_speed": 0.0 },
            "touchpad": { "right_click": "elbow" },
            "keyboard": {
                "repeat_rate": 5000,
                "layouts": [
                    layout("nowhere"), layout("us"), layout("cz"), layout("de"), layout("fr"),
                    layout("gb")
                ]
            }
        }),
    );
    let request = session.request();
    assert_eq!(request["mouse"]["speed"], 1.0);
    assert_eq!(request["mouse"]["scroll_speed"], 0.1);
    assert_eq!(request["touchpad"]["right_click"], "corner");
    assert_eq!(request["keyboard"]["repeat_rate"], 100);
    let layouts = &request["keyboard"]["layouts"];
    assert_eq!(
        *layouts,
        json!([layout("us"), layout("cz"), layout("de"), layout("fr")])
    );
}

#[test]
fn an_older_niri_is_only_worth_a_line() {
    let mut session = Session::start("older-niri", false, &json!({}));
    session.request();
    assert_eq!(session.status()["input"], false);
    // Everything else goes on.
    session.set(&json!({ "mouse": { "speed": 0.5 } }));
    assert_eq!(session.request()["mouse"]["speed"], 0.5);
    assert!(session.daemon.try_wait().unwrap().is_none());
}
