//! For porcelain/test-sticks.sh, and to look at a real computer:
//!
//!   sticks list          what is plugged in
//!   sticks open          opens what comes, until it is stopped
//!   sticks mount DEVICE
//!   sticks eject DEVICE
//!
//! Only with THROWAWAY=1, as these lose what is on it:
//!
//!   sticks format DISK NAME
//!   sticks overwrite DISK NAME
//!   sticks format-later DISK NAME    asks about it as it is now, and does it after a line came in

use porcelain_disks::{Change, Disks, New, Table, Trouble, Watch, open_what_comes};

/// All of a disk, as it is now.
fn format(disks: &Disks, device: &str, name: &str, how: &str) -> Result<(), Trouble> {
    let throwaway = std::env::var("THROWAWAY").is_ok_and(|yes| yes == "1");
    assert!(throwaway, "only on a throwaway computer, with THROWAWAY=1");
    let all = disks.disks()?;
    let disk = all.iter().find(|one| one.device == device);
    let disk = disk.ok_or(Trouble::Gone)?;
    if how == "format-later" {
        println!("asked");
        let _ = std::io::stdin().read_line(&mut String::new());
    }
    let new = New {
        name: name.into(),
        overwrite: how == "overwrite",
        ..New::default()
    };
    disks.change(disk, &Change::FormatAll(new, Table::Dos), &Watch::default())
}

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
            .ok_or(Trouble::Gone)
            .and_then(|one| disks.mount(one))
            .map(|at| at.display().to_string()),
        ["eject", device] => find(device)
            .ok_or(Trouble::Gone)
            .and_then(|one| disks.eject(one))
            .map(|()| "safe to take out".into()),
        [
            how @ ("format" | "overwrite" | "format-later"),
            device,
            name,
        ] => format(&disks, device, name, how).map(|()| "formatted".into()),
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
