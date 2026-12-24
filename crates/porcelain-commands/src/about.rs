//! `about`: Porcelain's version, and the computer.

use std::process::ExitCode;

use porcelain_ui::about;

use crate::ui;

const USAGE: &str = "usage: about";

pub fn run(args: &[String]) -> anyhow::Result<ExitCode> {
    if let Some(done) = ui::usage(args, USAGE) {
        return Ok(done);
    }
    if !args.is_empty() {
        return ui::wrong(USAGE);
    }
    let about = about::read();
    println!(
        "{}\n",
        ui::bold(format!("Porcelain OS {}", about.version).trim_end())
    );
    let width = about.details.iter().map(|(name, _)| name.len()).max();
    let width = width.unwrap_or(0);
    for (name, values) in &about.details {
        // There can be two graphics chips; the name stands before the first.
        let names = std::iter::once(*name).chain(std::iter::repeat(""));
        for (name, value) in names.zip(values) {
            println!("{}  {value}", ui::dim(format!("{name:width$}")));
        }
    }
    Ok(ExitCode::SUCCESS)
}
