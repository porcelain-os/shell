//! porcelain-shell: the Porcelain OS wallpaper, top bar and dock, in one process, and the banner
//! that shows for a moment what a key changed.
//!
//! They are layer-shell surfaces on every output, sharing one Wayland connection, one GPU context,
//! one niri event stream and one settings watcher. It is event-driven: it wakes for Wayland
//! input, a timer at each new minute, D-Bus signals, PipeWire and niri events, a change to the
//! settings file and `porcelain-shell --search` (Super+D). Nothing polls.

mod banner;
mod bar;
mod bubble;
mod bus;
mod dock;
mod notices;
mod shell;
mod wallpaper;

use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::time::Duration;

use anyhow::Context;
use calloop::generic::Generic;
use calloop::{EventLoop, Interest, Mode, PostAction};
use calloop_wayland_source::WaylandSource;
use porcelain_ui::{config, niri};
use wayland_client::Connection;
use wayland_client::globals::registry_queue_init;

use crate::shell::Shell;

fn main() -> anyhow::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();

    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        None => run(),
        // Design reviews: draw the bar or the dock into a PNG without a compositor. Only in
        // development builds (`cargo run --features preview -- --preview FILE.png`), not in the
        // RPM.
        #[cfg(feature = "preview")]
        Some("--preview") => bar::preview::main(args),
        #[cfg(feature = "preview")]
        Some("--preview-dock") => dock::preview::main(args),
        // Package builds: a small check drawing of the bar's pieces instead (see `check`).
        #[cfg(not(feature = "preview"))]
        Some("--preview") => bar::check::main(args),
        // Super+D: tells the running shell to open (or close) search.
        Some("--search") => {
            let mut stream = UnixStream::connect(dock::socket_path())
                .context("can't reach the shell (is porcelain-shell running?)")?;
            stream.write_all(b"search\n")?;
            Ok(())
        }
        Some("--version") => {
            println!("porcelain-shell {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some(other) => anyhow::bail!("unknown argument {other}"),
    }
}

fn run() -> anyhow::Result<()> {
    let conn = Connection::connect_to_env().context("can't connect to the Wayland compositor")?;
    let (globals, queue) = registry_queue_init::<Shell>(&conn)?;
    let qh = queue.handle();

    let mut event_loop: EventLoop<Shell> = EventLoop::try_new()?;
    let handle = event_loop.handle();
    WaylandSource::new(conn.clone(), queue)
        .insert(handle.clone())
        .map_err(|err| anyhow::anyhow!("can't watch the Wayland connection: {}", err.error))?;

    // The bar's system threads (network, battery, sound).
    let (sender, channel) = calloop::channel::channel();
    handle
        .insert_source(channel, |event, _, shell: &mut Shell| {
            if let calloop::channel::Event::Msg(message) = event {
                shell.handle(message);
            }
        })
        .map_err(|err| anyhow::anyhow!("{}", err.error))?;

    // One niri event stream for both panels.
    let (niri_sender, niri_channel) = calloop::channel::channel();
    handle
        .insert_source(niri_channel, |event, _, shell: &mut Shell| {
            if let calloop::channel::Event::Msg(state) = event {
                shell.niri_changed(state);
            }
        })
        .map_err(|err| anyhow::anyhow!("{}", err.error))?;

    let timer = bar::clock::MinuteTimer::new().context("can't create the clock timer")?;
    handle
        .insert_source(
            Generic::new(timer, Interest::READ, Mode::Level),
            |_, timer, shell: &mut Shell| {
                timer.fired()?;
                shell.bar.tick();
                Ok(PostAction::Continue)
            },
        )
        .map_err(|err| anyhow::anyhow!("{}", err.error))?;

    match config::Watcher::new() {
        Ok(watcher) => {
            handle
                .insert_source(
                    Generic::new(watcher, Interest::READ, Mode::Level),
                    |_, watcher, shell: &mut Shell| {
                        watcher.drain();
                        shell.settings_changed();
                        Ok(PostAction::Continue)
                    },
                )
                .map_err(|err| anyhow::anyhow!("{}", err.error))?;
        }
        Err(err) => log::warn!("can't watch the settings file: {err}"),
    }

    // Apps come and go, and run without a window.
    let apps = porcelain_apps::store::data().ok();
    let watched: [(_, fn(&mut Shell)); 2] = [
        (apps.map(|data| data.join("applications")), |shell| {
            shell.apps_changed();
        }),
        (porcelain_apps::running::folder(), |shell| {
            shell.running_changed();
        }),
    ];
    for (folder, changed) in watched {
        let watcher = folder.map(|folder| config::Watcher::of(&folder));
        let Some(Ok(watcher)) = watcher else {
            log::warn!("can't watch the apps");
            continue;
        };
        let source = Generic::new(watcher, Interest::READ, Mode::Level);
        handle
            .insert_source(source, move |_, watcher, shell: &mut Shell| {
                watcher.drain();
                changed(shell);
                Ok(PostAction::Continue)
            })
            .map_err(|err| anyhow::anyhow!("{}", err.error))?;
    }

    // `porcelain-shell --search` (Super+D) knocks here.
    let path = dock::socket_path();
    let _ = std::fs::remove_file(&path);
    match UnixListener::bind(&path) {
        Ok(listener) => {
            listener.set_nonblocking(true)?;
            handle
                .insert_source(
                    Generic::new(listener, Interest::READ, Mode::Level),
                    |_, listener, shell: &mut Shell| {
                        while let Ok((mut stream, _)) = listener.accept() {
                            let _ = stream.set_nonblocking(false);
                            let _ = stream.set_read_timeout(Some(Duration::from_millis(100))); // not a design value
                            let mut message = [0u8; 16];
                            let n = stream.read(&mut message).unwrap_or(0);
                            if message[..n].trim_ascii() == b"search" {
                                shell.toggle_search();
                            }
                        }
                        Ok(PostAction::Continue)
                    },
                )
                .map_err(|err| anyhow::anyhow!("{}", err.error))?;
        }
        Err(err) => log::warn!("can't listen at {}: {err}", path.display()),
    }

    niri::spawn(move |state| niri_sender.send(state.clone()).is_ok());
    bar::system::spawn(sender.clone());
    let sound = bar::sound::spawn(sender.clone());
    let mut shell = Shell::new(&globals, &qh, conn, sender, sound, handle.clone())?;

    loop {
        event_loop.dispatch(None, &mut shell)?;
    }
}
