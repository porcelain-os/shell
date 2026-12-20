//! porcelain-bar: the Porcelain OS top bar.
//!
//! A layer-shell client on every output: workspace dots on the left, the date and time in the
//! middle, Wi-Fi, sound, battery and notifications on the right. It is event-driven: it wakes
//! for Wayland input, a timer at each new minute, D-Bus signals, PipeWire and niri events, and
//! a change to the appearance settings. Nothing polls.

mod app;
mod bar;
mod clock;
mod dots;
mod menu;
mod preview;
mod sound;
mod system;

use anyhow::Context;
use calloop::generic::Generic;
use calloop::{EventLoop, Interest, Mode, PostAction};
use calloop_wayland_source::WaylandSource;
use wayland_client::Connection;
use wayland_client::globals::registry_queue_init;

use porcelain_ui::{niri, settings};

use crate::app::App;

/// Updates from the threads that follow the system, for the main loop.
pub enum Message {
    Niri(niri::State),
    Network(system::Network),
    NetworkDetails(system::NetworkDetails),
    /// Joining this Wi-Fi network failed.
    JoinFailed(String),
    Battery(Option<system::Battery>),
    Audio(sound::Audio),
}

fn main() -> anyhow::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();

    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        None => run(),
        Some("--preview") => {
            let path = args
                .next()
                .context("usage: porcelain-bar --preview FILE.png [--dark] [--reduce-transparency] [--scale N] [--width N] [--hover] [--menu network|sound|battery|notifications]")?;
            let mut options = preview::Options::default();
            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--dark" => options.dark = true,
                    "--reduce-transparency" => options.reduce_transparency = true,
                    "--scale" => {
                        options.scale = args.next().context("--scale needs a number")?.parse()?
                    }
                    "--width" => {
                        options.width = args.next().context("--width needs a number")?.parse()?
                    }
                    "--hover" => options.hover = true,
                    "--menu" => {
                        options.menu = Some(match args.next().as_deref() {
                            Some("network") => menu::MenuKind::Network,
                            Some("sound") => menu::MenuKind::Sound,
                            Some("battery") => menu::MenuKind::Battery,
                            Some("notifications") => menu::MenuKind::Notifications,
                            _ => anyhow::bail!(
                                "--menu needs network, sound, battery or notifications"
                            ),
                        })
                    }
                    other => anyhow::bail!("unknown option {other}"),
                }
            }
            preview::write(&path, &options)
        }
        Some("--version") => {
            println!("porcelain-bar {}", env!("CARGO_PKG_VERSION"));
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
            if let calloop::channel::Event::Msg(message) = event {
                app.handle(message);
            }
        })
        .map_err(|err| anyhow::anyhow!("{}", err.error))?;

    let timer = clock::MinuteTimer::new().context("can't create the clock timer")?;
    handle
        .insert_source(
            Generic::new(timer, Interest::READ, Mode::Level),
            |_, timer, app: &mut App| {
                timer.fired()?;
                app.tick();
                Ok(PostAction::Continue)
            },
        )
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
        Err(err) => log::warn!("can't watch the settings: {err}"),
    }

    let niri_sender = sender.clone();
    niri::spawn(move |state| niri_sender.send(Message::Niri(state.clone())).is_ok());
    system::spawn(sender.clone());
    let sound = sound::spawn(sender.clone());
    let mut app = App::new(&globals, &qh, conn, sender, sound, handle.clone())?;

    while !app.exit {
        event_loop.dispatch(None, &mut app)?;
    }
    Ok(())
}
