//! porcelain-dock: the Porcelain OS dock.
//!
//! A compact layer-shell client centered at the bottom of every output: the launcher button and
//! the search field (both open app search), the pinned apps and then other open apps, each with
//! a running dot. Clicking an app focuses its window, or starts it. It slides away from
//! maximized windows, like the top bar. Event-driven: it wakes for Wayland input, niri events,
//! a change to the settings file and `porcelain-dock --search` (Super+D). Nothing polls.

mod app;
mod apps;
mod dock;
mod preview;
mod search;

use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::time::Duration;

use anyhow::Context;
use calloop::generic::Generic;
use calloop::{EventLoop, Interest, Mode, PostAction};
use calloop_wayland_source::WaylandSource;
use porcelain_ui::{config, niri, settings};
use wayland_client::Connection;
use wayland_client::globals::registry_queue_init;

use crate::app::App;

fn main() -> anyhow::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();

    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        None => run(),
        Some("--preview") => {
            let path = args.next().context(
                "usage: porcelain-dock --preview FILE.png [--dark] [--scale N] [--hover] [--grow 0..1] [--search QUERY]",
            )?;
            let mut options = preview::Options::default();
            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--dark" => options.dark = true,
                    "--reduce-transparency" => options.reduce_transparency = true,
                    "--scale" => {
                        options.scale = args.next().context("--scale needs a number")?.parse()?
                    }
                    "--hover" => options.hover = true,
                    "--search" => {
                        options.search = Some(
                            args.next()
                                .context("--search needs a query (may be empty)")?,
                        )
                    }
                    "--grow" => {
                        options.grow = args.next().context("--grow needs a number")?.parse()?
                    }
                    other => anyhow::bail!("unknown option {other}"),
                }
            }
            preview::write(&path, &options)
        }
        // Super+D: tells the running dock to open (or close) search.
        Some("--search") => {
            let mut stream = UnixStream::connect(socket_path())
                .context("can't reach the dock (is porcelain-dock running?)")?;
            stream.write_all(b"search\n")?;
            Ok(())
        }
        Some("--version") => {
            println!("porcelain-dock {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some(other) => anyhow::bail!("unknown argument {other}"),
    }
}

fn run() -> anyhow::Result<()> {
    let conn = Connection::connect_to_env().context("can't connect to the Wayland compositor")?;
    let (globals, queue) = registry_queue_init::<App>(&conn)?;
    let qh = queue.handle();

    let mut event_loop: EventLoop<App> = EventLoop::try_new()?;
    let handle = event_loop.handle();
    WaylandSource::new(conn.clone(), queue)
        .insert(handle.clone())
        .map_err(|err| anyhow::anyhow!("can't watch the Wayland connection: {}", err.error))?;

    let (sender, channel) = calloop::channel::channel();
    handle
        .insert_source(channel, |event, _, app: &mut App| {
            if let calloop::channel::Event::Msg(state) = event {
                app.set_niri(state);
            }
        })
        .map_err(|err| anyhow::anyhow!("{}", err.error))?;

    match settings::Watcher::new() {
        Ok(watcher) => {
            handle
                .insert_source(
                    Generic::new(watcher, Interest::READ, Mode::Level),
                    |_, watcher, app: &mut App| {
                        watcher.drain();
                        app.reload_appearance();
                        Ok(PostAction::Continue)
                    },
                )
                .map_err(|err| anyhow::anyhow!("{}", err.error))?;
        }
        Err(err) => log::warn!("can't watch niri's config: {err}"),
    }
    match config::Watcher::new() {
        Ok(watcher) => {
            handle
                .insert_source(
                    Generic::new(watcher, Interest::READ, Mode::Level),
                    |_, watcher, app: &mut App| {
                        watcher.drain();
                        app.reload_config();
                        Ok(PostAction::Continue)
                    },
                )
                .map_err(|err| anyhow::anyhow!("{}", err.error))?;
        }
        Err(err) => log::warn!("can't watch the settings file: {err}"),
    }

    // `porcelain-dock --search` (Super+D) knocks here.
    let path = socket_path();
    let _ = std::fs::remove_file(&path);
    match UnixListener::bind(&path) {
        Ok(listener) => {
            listener.set_nonblocking(true)?;
            handle
                .insert_source(
                    Generic::new(listener, Interest::READ, Mode::Level),
                    |_, listener, app: &mut App| {
                        while let Ok((mut stream, _)) = listener.accept() {
                            let _ = stream.set_nonblocking(false);
                            let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));
                            let mut message = [0u8; 16];
                            let n = stream.read(&mut message).unwrap_or(0);
                            if message[..n].trim_ascii() == b"search" {
                                app.toggle_search();
                            }
                        }
                        Ok(PostAction::Continue)
                    },
                )
                .map_err(|err| anyhow::anyhow!("{}", err.error))?;
        }
        Err(err) => log::warn!("can't listen at {}: {err}", path.display()),
    }

    niri::spawn(move |state| sender.send(state.clone()).is_ok());
    let mut app = App::new(&globals, &qh, conn, handle.clone())?;

    while !app.exit {
        event_loop.dispatch(None, &mut app)?;
    }
    Ok(())
}

/// Where the running dock listens for `--search`.
fn socket_path() -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    dir.join("porcelain-dock.sock")
}
