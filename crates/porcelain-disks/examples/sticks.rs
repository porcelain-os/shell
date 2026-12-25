//! For porcelain/test-sticks.sh, and to look at a real computer:
//!
//!   sticks list          what is plugged in
//!   sticks open          opens what comes, until it is stopped
//!   sticks mount DEVICE
//!   sticks eject DEVICE

use porcelain_disks::{Disks, open_what_comes};

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let args: Vec<_> = std::env::args().skip(1).collect();
    let words: Vec<_> = args.iter().map(String::as_str).collect();
    if words == ["open"] {
        open_what_comes();
        loop {
            std::thread::park();
        }
    }
    let disks = Disks::connect().expect("the system bus");
    let volumes = disks.volumes().expect("UDisks2");
    let find = |device: &str| volumes.iter().find(|one| one.device == device);
    let said = match words[..] {
        ["list"] => {
            for one in &volumes {
                println!(
                    "{} {:?} {} {} {:?}{}",
                    one.device,
                    one.label,
                    one.kind,
                    one.size,
                    one.state,
                    if one.read_only { " read-only" } else { "" }
                );
            }
            Ok(String::new())
        }
        ["mount", device] => find(device)
            .ok_or(porcelain_disks::Trouble::Gone)
            .and_then(|one| disks.mount(one))
            .map(|at| at.display().to_string()),
        ["eject", device] => find(device)
            .ok_or(porcelain_disks::Trouble::Gone)
            .and_then(|one| disks.eject(one))
            .map(|()| "safe to take out".into()),
        _ => panic!("list, open, mount DEVICE or eject DEVICE"),
    };
    match said {
        Ok(said) if said.is_empty() => {}
        Ok(said) => println!("{said}"),
        Err(trouble) => {
            println!("{trouble:?}");
            std::process::exit(1);
        }
    }
}
