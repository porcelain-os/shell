//! Porcelain OS's own Terminal commands: one program, installed under each command's name.
//!
//! They say little: one line with the result, the state or what went wrong. No line explains
//! what a command or a flag does.

mod about;
mod brew;
mod ereset;
mod lockdown;
mod open;
mod packets;
mod speed;
mod stimulant;
mod system;
mod time;
mod ui;
mod update;

use std::env;
use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    // A closed pipe (`packets | head`) ends a command, as with every other one.
    // SAFETY: nothing else in the process handles this signal, and no thread runs yet.
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
    let mut args = env::args_os().map(|arg| arg.to_string_lossy().into_owned());
    let name = args.next().unwrap_or_default();
    let mut name = Path::new(&name)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    // For services and sudo: the command is the first argument.
    if name == system::PROGRAM {
        name = args.next().unwrap_or_default();
    }
    let args: Vec<String> = args.collect();
    let result = match name.as_str() {
        "about" => about::run(&args),
        "brew" => brew::run(&args),
        "ereset" => ereset::run(&args),
        "lockdown" => lockdown::run(&args),
        "open" => open::run(&args),
        "packets" => packets::run(&args),
        "speed" => speed::run(&args),
        "stimulant" => stimulant::run(&args),
        "unupdate" => update::back(&args),
        "update" => update::run(&args),
        _ => Err(anyhow::anyhow!("no such command")),
    };
    match result {
        Ok(code) => code,
        Err(err) => {
            eprintln!("{name}: {err:#}");
            ExitCode::FAILURE
        }
    }
}
