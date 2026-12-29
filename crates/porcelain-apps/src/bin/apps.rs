//! Installs, starts, updates and uninstalls apps. It does one thing and ends.

use std::ffi::OsString;
use std::io::Read as _;
use std::path::Path;
use std::process::ExitCode;
use std::thread;

use anyhow::{Context as _, bail};
use porcelain_apps::run;
use porcelain_apps::step::{Step, Teller, Why};
use porcelain_apps::store::{Id, Person, Store};
use porcelain_apps::system::stop;
use porcelain_apps::work;

const HELP: &str = "\
porcelain-apps install FILE        install a .deb or .rpm
porcelain-apps uninstall APP       uninstall an app, like debian/discord
porcelain-apps update              update all of them
porcelain-apps run APP -- COMMAND  start something of an app
porcelain-apps quit APP            close an app
";

fn main() -> ExitCode {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    match start(&args) {
        Ok(code) => code,
        Err(err) => {
            log::error!("{err:#}");
            ExitCode::FAILURE
        }
    }
}

fn start(args: &[OsString]) -> anyhow::Result<ExitCode> {
    let word = |at: usize| args.get(at).and_then(|word| word.to_str());
    let app = || word(1).and_then(Id::read).context("which app?");
    match word(0) {
        Some("install") => {
            let file = args.get(1).context("which file?")?;
            heed();
            Ok(tell(|teller| {
                work::install(Path::new(file), teller).map(drop)
            }))
        }
        Some("uninstall") => {
            let app = app()?;
            Ok(tell(|teller| work::uninstall(&app, teller)))
        }
        Some("update") => work::update(&mut Teller::new(|_| {})).map(|()| ExitCode::SUCCESS),
        Some("run") if word(2) == Some("--") => {
            run::run(&Store::new()?, &Person::me()?, &app()?, &args[3..])?;
            Ok(ExitCode::SUCCESS)
        }
        Some("quit") => run::quit(&app()?).map(|()| ExitCode::SUCCESS),
        Some("--help") => {
            print!("{HELP}");
            Ok(ExitCode::SUCCESS)
        }
        _ => bail!("see --help"),
    }
}

/// Who asked for it closes our input to cancel.
fn heed() {
    thread::spawn(|| {
        let mut input = std::io::stdin();
        while input.read(&mut [0; 64]).is_ok_and(|n| n > 0) {}
        stop::now();
    });
}

fn tell(work: impl FnOnce(&mut Teller) -> anyhow::Result<()>) -> ExitCode {
    let mut teller = Teller::lines();
    let (last, code) = match work(&mut teller) {
        Ok(()) => (Step::Done, ExitCode::SUCCESS),
        Err(err) => {
            let why = Why::of(&err);
            if why != Why::Cancelled {
                log::error!("{err:#}");
            }
            (Step::Failed(why), ExitCode::FAILURE)
        }
    };
    teller.say(last);
    code
}
