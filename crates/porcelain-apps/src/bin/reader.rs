//! What looks into packages, in a locked room: see `reader`.

use std::io;

fn main() -> anyhow::Result<()> {
    match porcelain_apps::reader::run() {
        // Who asked knows enough.
        Err(err) if err.downcast_ref().map(io::Error::kind) == Some(io::ErrorKind::BrokenPipe) => {
            Ok(())
        }
        done => done,
    }
}
