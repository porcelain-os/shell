//! Puts our window in front of the one that asked, and lets it go with that one. The program gave
//! its window a name for this (xdg-foreign), and only the compositor knows whose it is.

use std::time::Duration;

use anyhow::Context as _;
use raw_window_handle::{
    HasDisplayHandle as _, HasWindowHandle as _, RawDisplayHandle, RawWindowHandle,
};
use slint::{ComponentHandle, Timer, Weak};
use wayland_client::backend::{Backend, ObjectId};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, Proxy as _, QueueHandle, delegate_noop};
use wayland_protocols::xdg::foreign::zv2::client::zxdg_exported_v2::{self, ZxdgExportedV2};
use wayland_protocols::xdg::foreign::zv2::client::zxdg_exporter_v2::ZxdgExporterV2;
use wayland_protocols::xdg::foreign::zv2::client::zxdg_imported_v2::ZxdgImportedV2;
use wayland_protocols::xdg::foreign::zv2::client::zxdg_importer_v2::ZxdgImporterV2;

impl Dispatch<ZxdgExportedV2, ()> for Heard {
    fn event(
        heard: &mut Self,
        _: &ZxdgExportedV2,
        event: zxdg_exported_v2::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zxdg_exported_v2::Event::Handle { handle } = event {
            heard.name = Some(handle);
        }
    }
}

/// For as long as this is there.
pub struct Parent {
    _imported: ZxdgImportedV2,
}

#[derive(Default)]
struct Heard {
    name: Option<String>,
}

impl Dispatch<WlRegistry, GlobalListContents> for Heard {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
delegate_noop!(Heard: ZxdgImporterV2);
// Its only event says that the other window is gone. The portal says that, too.
delegate_noop!(Heard: ignore ZxdgImportedV2);

delegate_noop!(Heard: ZxdgExporterV2);

/// Runs this with the window's connection. The window gets it a moment after it was told to show
/// itself, on a busy computer a longer one.
pub fn when_open<W: ComponentHandle + 'static>(
    window: &W,
    then: impl FnOnce(W, Connection) + 'static,
) {
    try_open(window.as_weak(), then, 20); // not a design value
}

fn try_open<W: ComponentHandle + 'static>(
    window: Weak<W>,
    then: impl FnOnce(W, Connection) + 'static,
    more: u32,
) {
    const SOON: Duration = Duration::from_millis(300); // not a design value
    Timer::single_shot(SOON, move || {
        let Some(shown) = window.upgrade() else {
            return;
        };
        match connection(shown.window()) {
            Ok(connection) => then(shown, connection),
            Err(_) if more > 0 => try_open(window, then, more - 1),
            Err(err) => log::warn!("the window has no connection: {err:#}"),
        }
    });
}

/// The connection that a window has.
pub fn connection(window: &slint::Window) -> anyhow::Result<Connection> {
    let handle = window.window_handle();
    let RawDisplayHandle::Wayland(display) = handle.display_handle()?.as_raw() else {
        anyhow::bail!("our window isn't of Wayland");
    };
    // SAFETY: the window has this connection, and is longer there than what is made with it here.
    let backend = unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) };
    Ok(Connection::from_backend(backend))
}

/// The connection that a window has, and its surface there.
pub fn surface(window: &slint::Window) -> anyhow::Result<(Connection, WlSurface)> {
    let handle = window.window_handle();
    let RawWindowHandle::Wayland(surface) = handle.window_handle()?.as_raw() else {
        anyhow::bail!("our window isn't of Wayland");
    };
    let connection = connection(window)?;
    // SAFETY: it is the surface of the window, which is there now.
    let id = unsafe { ObjectId::from_ptr(WlSurface::interface(), surface.surface.as_ptr().cast()) };
    let surface = WlSurface::from_id(&connection, id?)?;
    Ok((connection, surface))
}

/// `name` is as the portal has it, like "wayland:123". Before the window's first picture, or it
/// opens somewhere else first.
pub fn belong(window: &slint::Window, name: &str) -> anyhow::Result<Parent> {
    let name = name.strip_prefix("wayland:").context("not of Wayland")?;
    let (connection, surface) = surface(window)?;
    let (globals, queue) = registry_queue_init::<Heard>(&connection)?;
    let queue = queue.handle();
    let importer: ZxdgImporterV2 = globals.bind(&queue, 1..=1, ())?;
    let imported = importer.import_toplevel(name.into(), &queue, ());
    imported.set_parent_of(&surface);
    importer.destroy();
    connection.flush()?;
    Ok(Parent {
        _imported: imported,
    })
}

/// A name for our window, for as long as this is there.
pub struct Named {
    pub name: String,
    _exported: ZxdgExportedV2,
}

/// For a window of ours that asks for a file, so that the other one belongs to it.
pub fn name(window: &slint::Window) -> anyhow::Result<Named> {
    let (connection, surface) = surface(window)?;
    let (globals, mut queue) = registry_queue_init::<Heard>(&connection)?;
    let exporter: ZxdgExporterV2 = globals.bind(&queue.handle(), 1..=1, ())?;
    let exported = exporter.export_toplevel(&surface, &queue.handle(), ());
    let mut heard = Heard::default();
    queue.roundtrip(&mut heard)?;
    exporter.destroy();
    let name = heard.name.context("the compositor gave it no name")?;
    Ok(Named {
        name: format!("wayland:{name}"),
        _exported: exported,
    })
}
