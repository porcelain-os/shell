//! porcelain-files [folder]: the "Files" app.

use std::path::PathBuf;

fn main() -> anyhow::Result<()> {
    // What a big picture took goes back to the system as soon as it is small. Otherwise glibc
    // learns to keep such blocks, which was 47 MB after eight photos.
    // SAFETY: only sets a number, before there are other threads.
    unsafe { libc::mallopt(libc::M_MMAP_THRESHOLD, 1 << 20) };
    // Slint's accessibility support logs every D-Bus handshake at info.
    let filter = env_logger::Env::default().default_filter_or("info,zbus=warn,tracing=warn");
    env_logger::Builder::from_env(filter).init();
    match std::env::args_os().nth(1) {
        Some(arg) if arg == "--version" => {
            println!("porcelain-files {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        folder => porcelain_files::run(folder.map(PathBuf::from)),
    }
}
