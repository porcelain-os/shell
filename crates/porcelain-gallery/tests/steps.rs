//! Clicks through every element in light and dark, without a screen: nothing may crash, and
//! nothing may be drawn while nothing changes. `tests/steps/*.steps` says what is done.

use std::path::Path;
use std::process::Command;

fn follow(name: &str) {
    let here = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/steps");
    let steps = std::fs::read_to_string(here.join(name).with_extension("steps")).unwrap();
    let to = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::create_dir_all(&to).unwrap();
    for mode in ["light", "dark"] {
        let dark = if mode == "dark" { "on" } else { "off" };
        let file = to.join(mode);
        // The pictures of the two modes get names of their own.
        let steps = steps.replace("shot ", &format!("shot {mode}-"));
        let all = format!("size 1180 900 1\ndark {dark}\nwait 500\n{steps}");
        std::fs::write(&file, all).unwrap();
        let done = Command::new(env!("CARGO_BIN_EXE_porcelain-gallery"))
            .arg("--steps")
            .args([&file, &to])
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&done.stderr);
        assert!(done.status.success(), "{name}, {mode}: {said}");
    }
}

macro_rules! steps {
    ($($name:ident)*) => { $(#[test] fn $name() { follow(stringify!($name)); })* };
}

steps!(buttons choices drag fields menus messages rest sliders turning windows);
