//! Porcelain OS's own Terminal commands: one program, installed under each command's name.
//!
//! They say little: one line with the result, the state or what went wrong. What a command or a
//! flag does is only in its help.

mod about;
mod brew;
mod ereset;
mod help;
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

use help::Help;

type Run = fn(&[String]) -> anyhow::Result<ExitCode>;

/// By name, as `help` lists them.
const COMMANDS: [(Help, Run); 10] = [
    (about::HELP, about::run),
    (brew::HELP, brew::run),
    (ereset::HELP, ereset::run),
    (lockdown::HELP, lockdown::run),
    (open::HELP, open::run),
    (packets::HELP, packets::run),
    (speed::HELP, speed::run),
    (stimulant::HELP, stimulant::run),
    (update::HELP_BACK, update::back),
    (update::HELP, update::run),
];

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
    let command = COMMANDS.iter().find(|(help, _)| help.name == name);
    let result = match command {
        Some((_, run)) => run(&args),
        None if name == "help" => help::run(&args),
        None => Err(anyhow::anyhow!("no such command")),
    };
    match result {
        Ok(code) => code,
        Err(err) => {
            eprintln!("{name}: {err:#}");
            ExitCode::FAILURE
        }
    }
}
