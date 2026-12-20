//! porcelain-dock: the Porcelain OS dock.
//!
//! A layer-shell client along the bottom of every output: the launcher button and search field
//! (both open app search), the pinned apps and then other open apps, each with a running dot.
//! Clicking an app focuses its window, or starts it. It slides away from maximized windows,
//! like the top bar. Event-driven: it wakes for Wayland input, niri events and a change to the
//! settings file. Nothing polls.

mod app;
mod apps;
mod dock;
mod preview;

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
                "usage: porcelain-dock --preview FILE.png [--dark] [--scale N] [--hover]",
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
                    other => anyhow::bail!("unknown option {other}"),
                }
            }
            preview::write(&path, &options)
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

    niri::spawn(move |state| sender.send(state.clone()).is_ok());
    let mut app = App::new(&globals, &qh, conn, handle.clone())?;

    while !app.exit {
        event_loop.dispatch(None, &mut app)?;
    }
    Ok(())
}
