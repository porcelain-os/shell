//! porcelain-files [folder]: the "Files" app.
//! porcelain-files --desktop: the files on the desktop, under all windows.
//! porcelain-files --properties: what is known about files, whose paths come in with a zero after
//! each, so that no list of names is too long, and nobody else sees them.
//! porcelain-files --properties device: the same for a disk.
//! porcelain-files --text [files...]: the "Text Editor", with these.
//! porcelain-files --text --left: the same, only for what was left behind unsaved.
//! porcelain-files --view files...: the "Viewer", with these, or with one and those beside it.
//! porcelain-files --get-video-decoder: downloads it for another program, and says how it goes.
//! porcelain-files --copied file: hands this picture to whoever pastes it.
//! porcelain-files --disks [device [--format]]: the "Disks" window, with this one shown.
//! porcelain-files --portal: waits on the bus for programs that open or save files, and ends when
//! none does.
//! porcelain-files --install file: the window that installs an app from this file.
//! porcelain-files --uninstall app: the one that uninstalls an app, like debian/discord.
//! porcelain-files --pick: the window for that. What is asked comes in, and the answer goes out.

use std::ffi::OsStr;
use std::io::Read as _;
use std::os::unix::ffi::OsStrExt as _;
use std::path::PathBuf;

use anyhow::Context as _;
use porcelain_apps::store::Id;
use porcelain_files::install::Of as Install;
use porcelain_files::properties::Of;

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
        Some(arg) if arg == "--desktop" => porcelain_files::desk::run(),
        Some(arg) if arg == "--disks" => {
            let mut args = std::env::args().skip(2);
            porcelain_files::disks::run(porcelain_files::disks::Start {
                device: args.next(),
                format: args.next().is_some_and(|arg| arg == "--format"),
            })
        }
        Some(arg) if arg == "--text" => {
            let mut files: Vec<_> = std::env::args_os().skip(2).collect();
            let left = files.first().is_some_and(|arg| arg == "--left");
            if left {
                files.clear();
            }
            porcelain_files::text::run(porcelain_files::text::Start {
                files: files.into_iter().map(PathBuf::from).collect(),
                left,
            })
        }
        Some(arg) if arg == "--view" => {
            let files = std::env::args_os().skip(2).map(PathBuf::from);
            porcelain_files::viewer::run(files.collect())
        }
        Some(arg) if arg == "--get-video-decoder" => {
            if !porcelain_files::film::get::run() {
                std::process::exit(1);
            }
            Ok(())
        }
        Some(arg) if arg == "--install" => {
            let file = std::env::args_os().nth(2).context("which file?")?;
            porcelain_files::install::run(Install::Install(file.into()))
        }
        Some(arg) if arg == "--uninstall" => {
            let id = std::env::args().nth(2).and_then(|id| Id::read(&id));
            porcelain_files::install::run(Install::Uninstall(id.context("which app?")?))
        }
        Some(arg) if arg == "--copied" => {
            let file = std::env::args_os().nth(2).unwrap_or_default();
            porcelain_files::viewer::hand_over(PathBuf::from(file))
        }
        Some(arg) if arg == "--properties" => {
            let of = match std::env::args().nth(2) {
                Some(device) => Of::Disk(device),
                None => {
                    let mut names = Vec::new();
                    std::io::stdin().read_to_end(&mut names)?;
                    let names = names
                        .split(|&byte| byte == 0)
                        .filter(|name| !name.is_empty());
                    Of::Things(names.map(|name| OsStr::from_bytes(name).into()).collect())
                }
            };
            porcelain_files::properties::run(of)
        }
        Some(arg) if arg == "--pick" => porcelain_files::pick::run(),
        Some(arg) if arg == "--portal" => porcelain_files::pick::portal::run(),
        folder => porcelain_files::run(folder.map(PathBuf::from)),
    }
}
