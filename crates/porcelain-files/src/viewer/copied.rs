//! "Copy": the picture and the file together. A chat asks for the picture, a file browser for the
//! file. On Wayland whoever copied something hands it over when it is pasted, so a small program of
//! its own stays for that, after the window is closed too, until something else is copied.

use std::fs::{self, File};
use std::io::Write as _;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, OnceLock};
use std::thread;

use anyhow::Context as _;
use image::ImageEncoder as _;
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry::WlRegistry;
use wayland_client::protocol::wl_seat::{self, WlSeat};
use wayland_client::{Connection, Dispatch, QueueHandle, event_created_child};
use wayland_protocols_wlr::data_control::v1::client::{
    zwlr_data_control_device_v1::{self as device, ZwlrDataControlDeviceV1},
    zwlr_data_control_manager_v1::{self as manager, ZwlrDataControlManagerV1},
    zwlr_data_control_offer_v1::{self as offer, ZwlrDataControlOfferV1},
    zwlr_data_control_source_v1::{self as source, ZwlrDataControlSourceV1},
};

use super::loader::{Glycin, Source as _};

const PICTURE: &str = "image/png";
const LIST: &str = "text/uri-list";
const FILES: &str = "x-special/gnome-copied-files";

/// Starts the program that hands it over.
pub fn copy(path: &Path) {
    let me = std::env::current_exe().unwrap_or_else(|_| "porcelain-files".into());
    let mut program = Command::new(me);
    let program = program.arg("--copied").arg(path).stdin(Stdio::null());
    match program.spawn() {
        // Someone has to notice when it ends, or it stays in the list of processes.
        Ok(mut program) => drop(thread::spawn(move || program.wait())),
        Err(err) => log::warn!("nothing was copied: {err}"),
    }
}

struct Copied {
    path: PathBuf,
    png: Arc<OnceLock<Vec<u8>>>,
    over: bool,
}

/// Hands it over whenever someone pastes, until something else is copied.
pub fn serve(path: PathBuf) -> anyhow::Result<()> {
    let connection = Connection::connect_to_env().context("there is no desktop")?;
    let (globals, mut queue) = registry_queue_init::<Copied>(&connection)?;
    let handle = queue.handle();
    let manager: ZwlrDataControlManagerV1 = globals.bind(&handle, 1..=2, ())?;
    let seat: WlSeat = globals.bind(&handle, 1..=1, ())?;
    let source = manager.create_data_source(&handle, ());
    for kind in [PICTURE, LIST, FILES] {
        source.offer(kind.into());
    }
    manager
        .get_data_device(&seat, &handle, ())
        .set_selection(Some(&source));
    let mut copied = Copied {
        path,
        png: Arc::default(),
        over: false,
    };
    while !copied.over {
        queue.blocking_dispatch(&mut copied)?;
    }
    Ok(())
}

fn hand_over(kind: &str, path: &Path, png: &OnceLock<Vec<u8>>, to: OwnedFd) {
    let mut to = File::from(to);
    let sent = match kind {
        PICTURE => to.write_all(png.get_or_init(|| as_png(path).unwrap_or_default())),
        LIST => to.write_all(format!("{}\r\n", address(path)).as_bytes()),
        _ => to.write_all(format!("copy\n{}", address(path)).as_bytes()),
    };
    if let Err(err) = sent {
        log::info!("it wasn't taken: {err}");
    }
}

/// Every program can read these. One that is a PNG is given as it is.
fn as_png(path: &Path) -> Option<Vec<u8>> {
    let bytes = fs::read(path).ok()?;
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(bytes);
    }
    drop(bytes);
    let frame = Glycin.open(path).ok()?.next().ok()?;
    let mut pixels = frame.pixels;
    for pixel in pixels.make_mut_slice() {
        // Back from what the graphics chip wants.
        let a = u16::from(pixel.a);
        if a != 0 && a != 255 {
            let part = |v: u8| (u16::from(v) * 255 / a).min(255) as u8;
            (pixel.r, pixel.g, pixel.b) = (part(pixel.r), part(pixel.g), part(pixel.b));
        }
    }
    let mut png = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new_with_quality(
        &mut png,
        image::codecs::png::CompressionType::Fast,
        image::codecs::png::FilterType::Adaptive,
    );
    let (wide, high) = (pixels.width(), pixels.height());
    encoder
        .write_image(
            pixels.as_bytes(),
            wide,
            high,
            image::ExtendedColorType::Rgba8,
        )
        .ok()?;
    Some(png)
}

/// "file:///home/me/A%20day.jpg"
fn address(path: &Path) -> String {
    let mut out = String::from("file://");
    for &byte in path.as_os_str().as_bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte.into());
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

impl Dispatch<ZwlrDataControlSourceV1, ()> for Copied {
    fn event(
        copied: &mut Self,
        _: &ZwlrDataControlSourceV1,
        event: source::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            source::Event::Send { mime_type, fd } => {
                let (path, png) = (copied.path.clone(), copied.png.clone());
                thread::spawn(move || hand_over(&mime_type, &path, &png, fd));
            }
            source::Event::Cancelled => copied.over = true,
            _ => {}
        }
    }
}

impl Dispatch<ZwlrDataControlDeviceV1, ()> for Copied {
    fn event(
        copied: &mut Self,
        _: &ZwlrDataControlDeviceV1,
        event: device::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            // What others copy isn't of interest here.
            device::Event::DataOffer { id } => id.destroy(),
            device::Event::Finished => copied.over = true,
            _ => {}
        }
    }

    event_created_child!(Copied, ZwlrDataControlDeviceV1, [
        device::EVT_DATA_OFFER_OPCODE => (ZwlrDataControlOfferV1, ()),
    ]);
}

/// These say nothing that matters here.
macro_rules! quiet {
    ($($kind:ty, $event:ty, $data:ty;)*) => {$(
        impl Dispatch<$kind, $data> for Copied {
            fn event(
                _: &mut Self,
                _: &$kind,
                _: $event,
                _: &$data,
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
            }
        }
    )*};
}
quiet! {
    ZwlrDataControlManagerV1, manager::Event, ();
    ZwlrDataControlOfferV1, offer::Event, ();
    WlSeat, wl_seat::Event, ();
    WlRegistry, wayland_client::protocol::wl_registry::Event, GlobalListContents;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        let path = Path::new("/home/me/Žlutý den 100%.jpg");
        assert_eq!(
            address(path),
            "file:///home/me/%C5%BDlut%C3%BD%20den%20100%25.jpg"
        );
    }
}
