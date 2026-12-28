//! The wallpaper: Porcelain's light or dark one, behind everything on every output, crossfading
//! when dark mode is switched. Or the user's own, which stays the same in both.
//!
//! The picture goes to the compositor in shared memory, once, and the compositor scales it to
//! fill each output on the GPU. Between switches the shell draws nothing and keeps no copy.

use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::Context as _;
use porcelain_ui::config;
use porcelain_ui::motion::{GLIDE, Tween};
use porcelain_ui::theme::DARK_MODE_FADE_MS;
use smithay_client_toolkit::compositor::{CompositorState, FrameCallbackData, Region};
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shell::wlr_layer::{
    Anchor, KeyboardInteractivity, Layer, LayerShell, LayerSurface, LayerSurfaceConfigure,
};
use smithay_client_toolkit::shm::Shm;
use smithay_client_toolkit::shm::slot::SlotPool;
use wayland_client::QueueHandle;
use wayland_client::globals::GlobalList;
use wayland_client::protocol::{wl_output, wl_shm, wl_surface};
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;

use crate::shell::{Ignore, Shell};

/// The layer-shell namespace.
pub const NAMESPACE: &str = "porcelain-wallpaper";

/// The wallpapers the OS image installs.
const LIGHT: &str = porcelain_ui::config::LIGHT_WALLPAPER;
const DARK: &str = porcelain_ui::config::DARK_WALLPAPER;

/// A decoded wallpaper: 4 bytes a pixel (blue, green, red, unused), rows without padding.
struct Picture {
    width: i32,
    height: i32,
    pixels: Vec<u8>,
}

impl Picture {
    fn own_or(own: Option<&Path>, dark: bool) -> anyhow::Result<Self> {
        if let Some(path) = own {
            match Self::read(path) {
                Ok(picture) => return Ok(picture),
                Err(err) => log::warn!("can't show {}: {err:#}", path.display()),
            }
        }
        Self::load(dark)
    }

    fn load(dark: bool) -> anyhow::Result<Self> {
        let path = Path::new(if dark { DARK } else { LIGHT });
        Self::read(path).with_context(|| format!("can't load {}", path.display()))
    }

    fn read(path: &Path) -> anyhow::Result<Self> {
        let mut file = std::io::BufReader::new(std::fs::File::open(path)?);
        let mut image = cairo::ImageSurface::create_from_png(&mut file)?;
        let (width, height) = (image.width(), image.height());
        // Both of cairo's formats for PNGs without gray are 4 bytes a pixel.
        anyhow::ensure!(
            matches!(image.format(), cairo::Format::Rgb24 | cairo::Format::ARgb32),
            "unexpected pixel format"
        );
        let row = width as usize * 4;
        let stride = image.stride() as usize;
        let data = image.data()?;
        let mut pixels = Vec::with_capacity(row * height as usize);
        for line in data.chunks(stride).take(height as usize) {
            pixels.extend_from_slice(&line[..row]);
        }
        Ok(Self {
            width,
            height,
            pixels,
        })
    }
}

/// Writes the mix of two pictures of the same size: all `from` at 0, all `to` at 1.
fn mix(from: &[u8], to: &[u8], amount: f64, out: &mut [u8]) {
    let t = (amount.clamp(0., 1.) * 256.).round() as u32;
    for ((out, &a), &b) in out.iter_mut().zip(from).zip(to) {
        *out = ((u32::from(a) * (256 - t) + u32::from(b) * t) >> 8) as u8;
    }
}

/// The part of a `picture` (width, height) that fills an output of `size` without stretching:
/// the largest centered rectangle of the output's shape, as x, y, width and height.
fn crop(picture: (i32, i32), size: (u32, u32)) -> (f64, f64, f64, f64) {
    let (pw, ph) = (f64::from(picture.0), f64::from(picture.1));
    let (w, h) = (f64::from(size.0.max(1)), f64::from(size.1.max(1)));
    let scale = (pw / w).min(ph / h);
    // Wayland's fixed-point numbers have 8 bits after the point. Rounding up could reach past
    // the picture's edge, which is a protocol error.
    let floor = |v: f64| (v * 256.).floor() / 256.;
    let (cw, ch) = (floor(w * scale), floor(h * scale));
    (floor((pw - cw) / 2.), floor((ph - ch) / 2.), cw, ch)
}

struct Surface {
    output: wl_output::WlOutput,
    layer: LayerSurface,
    viewport: WpViewport,
    /// Logical size, once configured.
    size: Option<(u32, u32)>,
}

/// A running crossfade: both pictures, and the memory its frames are drawn in.
struct Fade {
    light: Picture,
    dark: Picture,
    pool: SlotPool,
}

pub struct Wallpaper {
    qh: QueueHandle<Shell>,
    compositor: CompositorState,
    layer_shell: LayerShell,
    viewporter: Option<WpViewporter>,
    shm: Shm,
    surfaces: Vec<Surface>,
    /// The user's own picture.
    own: Option<PathBuf>,
    /// Light is 0, dark is 1.
    dark: Tween,
    fade: Option<Fade>,
    /// The size of the picture on screen, for cropping when an output changes size.
    picture_size: Option<(i32, i32)>,
    frame_pending: bool,
}

impl Wallpaper {
    pub fn new(globals: &GlobalList, qh: &QueueHandle<Shell>) -> anyhow::Result<Self> {
        let settings = config::load().unwrap_or_default();
        let dark = settings.appearance.dark_mode;
        Ok(Self {
            qh: qh.clone(),
            compositor: CompositorState::bind(globals, qh)?,
            layer_shell: LayerShell::bind(globals, qh)?,
            viewporter: globals.bind(qh, 1..=1, Ignore).ok(),
            shm: Shm::bind(globals, qh)?,
            surfaces: Vec::new(),
            own: settings.wallpaper,
            dark: Tween::at(position(dark)),
            fade: None,
            picture_size: None,
            frame_pending: false,
        })
    }

    pub fn owns(&self, surface: &wl_surface::WlSurface) -> bool {
        self.surfaces
            .iter()
            .any(|s| s.layer.wl_surface() == surface)
    }

    pub fn new_output(&mut self, qh: &QueueHandle<Shell>, output: wl_output::WlOutput) {
        let Some(viewporter) = &self.viewporter else {
            log::warn!("no wallpaper: the compositor can't scale surfaces");
            return;
        };
        let surface = self.compositor.create_surface(qh);
        let viewport = viewporter.get_viewport(&surface, qh, Ignore);
        let layer = self.layer_shell.create_layer_surface(
            qh,
            surface,
            Layer::Background,
            Some(NAMESPACE),
            Some(&output),
        );
        layer.set_anchor(Anchor::all());
        // Under the bar and the dock too, not only in the space they leave.
        layer.set_exclusive_zone(-1);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        // Clicks go to the desktop.
        if let Ok(region) = Region::new(&self.compositor) {
            layer
                .wl_surface()
                .set_input_region(Some(region.wl_region()));
        }
        layer.commit();
        self.surfaces.push(Surface {
            output,
            layer,
            viewport,
            size: None,
        });
    }

    pub fn output_destroyed(&mut self, output: &wl_output::WlOutput) {
        self.remove(|s| &s.output == output);
    }

    pub fn layer_closed(&mut self, layer: &LayerSurface) {
        self.remove(|s| &s.layer == layer);
    }

    fn remove(&mut self, gone: impl Fn(&Surface) -> bool) {
        self.surfaces.retain(|s| {
            if gone(s) {
                s.viewport.destroy();
                return false;
            }
            true
        });
        // The frame it was waiting for may have been the removed output's.
        self.frame_pending = false;
        if self.fade.is_some() {
            self.draw_or_log();
        }
    }

    pub fn layer_configure(&mut self, layer: &LayerSurface, configure: LayerSurfaceConfigure) {
        let Some(surface) = self.surfaces.iter_mut().find(|s| &s.layer == layer) else {
            return;
        };
        let first = surface.size.is_none();
        surface.size = Some(configure.new_size);
        match self.picture_size {
            // Already has its picture: only the crop changes.
            Some(picture) if !first => {
                surface.fit(picture);
                surface.layer.commit();
            }
            _ => self.draw_or_log(),
        }
    }

    /// The settings file changed: crossfades if dark mode did.
    pub fn reload_appearance(&mut self) {
        let Ok(settings) = config::load() else {
            // Someone is in the middle of a change; the others say so.
            return;
        };
        let to = position(settings.appearance.dark_mode);
        if settings.wallpaper != self.own {
            self.own = settings.wallpaper;
            self.fade = None;
            self.dark = Tween::at(to);
            return self.draw_or_log();
        }
        if to == self.dark.target() {
            return;
        }
        if self.own.is_some() {
            self.dark = Tween::at(to);
            return;
        }
        if self.fade.is_none() {
            match self.start_fade() {
                Ok(fade) => self.fade = Some(fade),
                // Switch without it.
                Err(err) => log::warn!("the wallpaper can't crossfade: {err:#}"),
            }
        }
        if self.fade.is_some() {
            // From now, not from before the pictures loaded.
            self.dark.set(to, DARK_MODE_FADE_MS, GLIDE, Instant::now());
        } else {
            self.dark = Tween::at(to);
        }
        if !self.frame_pending {
            self.draw_or_log();
        }
    }

    fn start_fade(&self) -> anyhow::Result<Fade> {
        let (light, dark) = (Picture::load(false)?, Picture::load(true)?);
        anyhow::ensure!(
            (light.width, light.height) == (dark.width, dark.height),
            "the light and dark wallpapers have different sizes"
        );
        // Two frames: one on screen, one being drawn.
        let pool = SlotPool::new(light.pixels.len() * 2, &self.shm)?;
        Ok(Fade { light, dark, pool })
    }

    pub fn frame(&mut self) {
        self.frame_pending = false;
        if self.fade.is_some() {
            self.draw_or_log();
        }
    }

    fn draw_or_log(&mut self) {
        if let Err(err) = self.draw() {
            log::error!("can't draw the wallpaper: {err:#}");
        }
    }

    /// Shows the current picture, or the crossfade's current frame, on every output.
    fn draw(&mut self) -> anyhow::Result<()> {
        if self.surfaces.iter().all(|s| s.size.is_none()) {
            return Ok(());
        }
        let now = Instant::now();
        let done = self.dark.done(now);
        let format = wl_shm::Format::Xrgb8888;
        let (buffer, size) = match &mut self.fade {
            Some(Fade { light, dark, pool }) => {
                let (buffer, canvas) =
                    pool.create_buffer(light.width, light.height, light.width * 4, format)?;
                mix(&light.pixels, &dark.pixels, self.dark.value(now), canvas);
                (buffer, (light.width, light.height))
            }
            None => {
                let dark = self.dark.target() > position(false);
                let picture = Picture::own_or(self.own.as_deref(), dark)?;
                let mut pool = SlotPool::new(picture.pixels.len(), &self.shm)?;
                let (buffer, canvas) =
                    pool.create_buffer(picture.width, picture.height, picture.width * 4, format)?;
                canvas[..picture.pixels.len()].copy_from_slice(&picture.pixels);
                (buffer, (picture.width, picture.height))
            }
        };
        self.picture_size = Some(size);
        // Held until the compositor lets go of it (it copies the picture to the GPU).
        buffer.activate()?;
        for surface in self.surfaces.iter().filter(|s| s.size.is_some()) {
            let wl = surface.layer.wl_surface();
            wl.attach(Some(buffer.wl_buffer()), 0, 0);
            wl.damage_buffer(0, 0, size.0, size.1);
            surface.fit(size);
            if !done && !self.frame_pending {
                self.frame_pending = true;
                wl.frame(&self.qh, FrameCallbackData(wl.clone()));
            }
            surface.layer.commit();
        }
        if done {
            // The pictures and the frames' memory go; the compositor has its copy.
            self.fade = None;
        }
        Ok(())
    }
}

impl Surface {
    /// Crops the picture to the output's shape and scales it to its size.
    fn fit(&self, picture: (i32, i32)) {
        let Some(size) = self.size else {
            return;
        };
        let (x, y, w, h) = crop(picture, size);
        self.viewport.set_source(x, y, w, h);
        self.viewport.set_destination(size.0 as i32, size.1 as i32);
    }
}

/// Light is 0, dark is 1.
fn position(dark: bool) -> f64 {
    if dark { 1. } else { 0. }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_without_stretching() {
        // The same shape: all of it.
        assert_eq!(crop((2000, 1125), (1920, 1080)), (0., 0., 2000., 1125.));
        // A taller screen: the sides are cut, evenly.
        let (x, y, w, h) = crop((2000, 1125), (1280, 800));
        assert_eq!((y, h), (0., 1125.));
        assert_eq!((x, w), (100., 1800.));
        // A wider one: the top and bottom.
        let (x, y, w, h) = crop((2000, 1000), (2000, 500));
        assert_eq!((x, y, w, h), (0., 250., 2000., 500.));
        // Never outside the picture (that's a protocol error), whatever the size.
        for size in [
            (1, 1),
            (1366, 768),
            (3440, 1440),
            (1080, 1920),
            (1707, 1067),
        ] {
            let (x, y, w, h) = crop((2000, 1125), size);
            assert!(x >= 0. && y >= 0. && w > 0. && h > 0., "{size:?}");
            assert!(x + w <= 2000. && y + h <= 1125., "{size:?}");
        }
    }

    #[test]
    fn crossfades_from_one_picture_to_the_other() {
        let (light, dark) = ([255, 0, 100, 0], [0, 255, 200, 0]);
        let at = |amount| {
            let mut out = [0; 4];
            mix(&light, &dark, amount, &mut out);
            out
        };
        assert_eq!(at(0.), light);
        assert_eq!(at(1.), dark);
        assert_eq!(at(0.5), [127, 127, 150, 0]);
    }
}
