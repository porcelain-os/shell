//! What is in a package: `look file [where its picture is]`.

use std::path::Path;

use porcelain_apps::look::{Heard, look};

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let start = std::time::Instant::now();
    let hint = args.get(1).map_or("", String::as_str);
    let done = look(Path::new(&args[0]), hint, |heard| {
        let what = match heard {
            Heard::Picture(ending, bytes) => format!("Picture {ending} {}", bytes.len()),
            other => format!("{other:?}"),
        };
        println!("{:5} ms  {what}", start.elapsed().as_millis());
        true
    });
    println!("{:5} ms  {done:?}", start.elapsed().as_millis());
    Ok(())
}
