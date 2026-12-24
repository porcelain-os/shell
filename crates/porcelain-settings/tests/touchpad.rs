//! Whether there is a touchpad, from the kernel's descriptions of its devices to the status file
//! that the Settings pages read. The devices are files in a folder of the test's own.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::thread;
use std::time::{Duration, Instant};

struct Computer {
    dir: PathBuf,
    daemon: Option<Child>,
}

impl Computer {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("porcelain-{name}-{}", std::process::id()));
        for folder in ["porcelain", "run", "dev/input/by-path", "sys/class/input"] {
            fs::create_dir_all(dir.join(folder)).unwrap();
        }
        Self { dir, daemon: None }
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
            .env_remove("NIRI_SOCKET")
            .spawn()
            .unwrap();
        self.daemon = Some(daemon);
    }

    fn wait_for_touchpad(&self, there: bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while touchpad(&self.dir) != Some(there) {
            assert!(Instant::now() < deadline, "touchpad isn't {there}");
            thread::sleep(Duration::from_millis(10));
        }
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

fn touchpad(dir: &Path) -> Option<bool> {
    let text = fs::read_to_string(dir.join("run/porcelain/status.json")).ok()?;
    let status: porcelain_settings::status::Status = serde_json::from_str(&text).ok()?;
    Some(status.touchpad)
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
