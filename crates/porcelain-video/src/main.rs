//! The decoder, which the Viewer starts in a locked room: see `room`. It can also try itself: see
//! `tries`.

fn main() {
    // The tests have it try something that it must not be able to do.
    #[cfg(debug_assertions)]
    if let Ok(tries) = std::env::var("PORCELAIN_VIDEO_TRIES") {
        porcelain_video::decoder::lock().expect("this isn't locked");
        match tries.as_str() {
            "open" if std::fs::read("/etc/passwd").is_ok() => panic!("it can read files"),
            "open" => {}
            "start" => drop(std::process::Command::new("/bin/true").status()),
            "thread" => std::thread::spawn(|| ())
                .join()
                .expect("a thread ended badly"),
            _ => drop(std::net::TcpStream::connect("127.0.0.1:9")),
        }
        return;
    }
    let mut args = std::env::args().skip(1);
    if args.next().is_some_and(|arg| arg == "--try") {
        if let Err(err) = porcelain_video::tries::run(args) {
            eprintln!("{err:#}");
            std::process::exit(1);
        }
        return;
    }
    let Err(err) = porcelain_video::decoder::run();
    eprintln!("the decoder stopped: {err:#}");
    std::process::exit(porcelain_video::decoder::code(&err));
}
