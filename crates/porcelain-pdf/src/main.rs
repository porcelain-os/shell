//! The reader, which the Viewer starts in a locked room: see `room`.

fn main() -> anyhow::Result<()> {
    // The tests have it try something that it must not be able to do.
    #[cfg(debug_assertions)]
    if let Ok(tries) = std::env::var("PORCELAIN_PDF_TRIES") {
        porcelain_pdf::reader::lock(0)?;
        match tries.as_str() {
            "open" => drop(std::fs::read("/etc/passwd")),
            "start" => drop(std::process::Command::new("/bin/true").status()),
            _ => drop(std::net::TcpStream::connect("127.0.0.1:9")),
        }
        return Ok(());
    }
    porcelain_pdf::reader::run()
}
