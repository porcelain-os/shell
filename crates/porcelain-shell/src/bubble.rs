//! Something small that floats over the desktop for a moment: the banner of a key, a notification.
//! It's a popup of an invisible 2 by 2 pixel layer surface, so niri moves it, fades it and gives
//! it its glass like a menu. Both exist only while it shows.

use std::rc::Rc;

use anyhow::Context as _;
use porcelain_ui::render::{Gpu, Target};
use smithay_client_toolkit::compositor::{CompositorState, FrameCallbackData, Region};
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shell::wlr_layer::{
    Anchor, KeyboardInteractivity, Layer, LayerShell, LayerSurface,
};
use smithay_client_toolkit::shell::xdg::XdgPositioner;
use smithay_client_toolkit::shell::xdg::popup::Popup;
use wayland_client::backend::ObjectId;
use wayland_client::globals::GlobalList;
use wayland_client::protocol::wl_surface;
use wayland_client::{Proxy, QueueHandle};
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1;
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_v1::WpFractionalScaleV1;
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;
use wayland_protocols::xdg::shell::client::xdg_positioner;

use crate::shell::{Ignore, ScaleData, Shell, WmBase};

/// The invisible surface. Even, so that what is centered on it sits in the exact middle.
const ROOT: i32 = 2;

/// What bubbles are made with.
pub struct Maker {
    compositor: CompositorState,
    layer_shell: LayerShell,
    xdg_shell: WmBase,
    fractional_manager: Option<WpFractionalScaleManagerV1>,
    viewporter: Option<WpViewporter>,
    qh: QueueHandle<Shell>,
    pub gpu: Rc<Gpu>,
}

/// Where a bubble floats and what it's for.
#[derive(Debug, Clone, Copy)]
pub struct Spot {
    /// niri's layer-rule matches it to give the popup its glass.
    pub namespace: &'static str,
    pub layer: Layer,
    /// The screen's edges it keeps its distance from, and how far that is: top, right, bottom and
    /// left.
    pub edges: Anchor,
    pub distance: (i32, i32, i32, i32),
    /// Which of its own corners or sides is there.
    pub hangs_from: xdg_positioner::Anchor,
    /// Room for the shadow around it.
    pub margin: i32,
    /// Whether it can be clicked. If not, clicks go to what is behind it.
    pub clicks: bool,
}

/// The popup, while it's open.
struct Open {
    popup: Popup,
    viewport: Option<WpViewport>,
    target: Option<Target>,
    /// Logical size without the shadow, as last requested.
    size: (u32, u32),
    configured: bool,
    frame_pending: bool,
    dirty: bool,
    reposition_token: u32,
}

pub struct Bubble {
    spot: Spot,
    layer: LayerSurface,
    /// The invisible surface's one frame.
    root: Option<Target>,
    fractional: Option<WpFractionalScaleV1>,
    scale120: u32,
    open: Option<Open>,
}

impl Maker {
    pub fn new(
        globals: &GlobalList,
        qh: &QueueHandle<Shell>,
        gpu: Rc<Gpu>,
    ) -> anyhow::Result<Self> {
        Ok(Self {
            compositor: CompositorState::bind(globals, qh)?,
            layer_shell: LayerShell::bind(globals, qh)?,
            xdg_shell: WmBase(globals.bind(qh, 1..=6, Ignore)?),
            fractional_manager: globals.bind(qh, 1..=1, Ignore).ok(),
            viewporter: globals.bind(qh, 1..=1, Ignore).ok(),
            qh: qh.clone(),
            gpu,
        })
    }

    /// The part of a surface that takes clicks, in logical pixels; `None` for nothing.
    fn set_clicks(&self, surface: &wl_surface::WlSurface, part: Option<(i32, i32, i32, i32)>) {
        match Region::new(&self.compositor) {
            Ok(region) => {
                if let Some((x, y, w, h)) = part {
                    region.add(x, y, w, h);
                }
                surface.set_input_region(Some(region.wl_region()));
            }
            Err(err) => log::error!("can't make a region: {err}"),
        }
    }

    /// Places the popup: the corner or side it hangs from at the invisible surface's.
    fn positioner(
        &self,
        size: (u32, u32),
        hangs_from: xdg_positioner::Anchor,
    ) -> anyhow::Result<XdgPositioner> {
        use xdg_positioner::{Anchor, Gravity};
        let positioner = XdgPositioner::new(&self.xdg_shell)?;
        positioner.set_size(size.0 as i32, size.1 as i32);
        positioner.set_anchor_rect(0, 0, ROOT, ROOT);
        positioner.set_anchor(hangs_from);
        positioner.set_gravity(match hangs_from {
            Anchor::Bottom => Gravity::Top,
            Anchor::TopRight => Gravity::BottomLeft,
            _ => Gravity::None,
        });
        Ok(positioner)
    }
}

impl Bubble {
    /// On the screen in use. `scale120` is a guess (120 is 100%), until niri says what it is.
    pub fn new(maker: &Maker, spot: Spot, scale120: u32) -> Self {
        let surface = maker.compositor.create_surface(&maker.qh);
        let fractional = maker
            .fractional_manager
            .as_ref()
            .filter(|_| maker.viewporter.is_some())
            .map(|m| m.get_fractional_scale(&surface, &maker.qh, ScaleData(surface.id())));
        // Without an output, niri takes the one in use.
        let layer = maker.layer_shell.create_layer_surface(
            &maker.qh,
            surface,
            spot.layer,
            Some(spot.namespace),
            None,
        );
        layer.set_anchor(spot.edges);
        layer.set_size(ROOT as u32, ROOT as u32);
        let (top, right, bottom, left) = spot.distance;
        layer.set_margin(top, right, bottom, left);
        // From the screen's edge, whether the bar or the dock is there or not.
        layer.set_exclusive_zone(-1);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        maker.set_clicks(layer.wl_surface(), None);
        layer.commit();
        Self {
            spot,
            layer,
            root: None,
            fractional,
            scale120,
            open: None,
        }
    }

    pub fn scale(&self) -> f64 {
        f64::from(self.scale120) / 120.
    }

    pub fn scale120(&self) -> u32 {
        self.scale120
    }

    /// Names it among others.
    pub fn id(&self) -> ObjectId {
        self.layer.wl_surface().id()
    }

    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Opens the popup, `size` logical pixels large.
    pub fn open(&mut self, maker: &Maker, size: (u32, u32)) -> anyhow::Result<()> {
        let surface = maker.compositor.create_surface(&maker.qh);
        let positioner = maker.positioner(size, self.spot.hangs_from)?;
        let popup = Popup::from_surface(None, &positioner, &maker.qh, surface, &maker.xdg_shell)
            .context("no popup")?;
        self.layer.get_popup(popup.xdg_popup());
        let viewport = maker
            .viewporter
            .as_ref()
            .map(|v| v.get_viewport(popup.wl_surface(), &maker.qh, Ignore));
        popup.wl_surface().commit();
        self.open = Some(Open {
            popup,
            viewport,
            target: None,
            size,
            configured: false,
            frame_pending: false,
            dirty: true,
            reposition_token: 0,
        });
        self.share_clicks(maker);
        Ok(())
    }

    fn share_clicks(&self, maker: &Maker) {
        let Some(open) = &self.open else {
            return;
        };
        let (w, h) = (open.size.0 as i32, open.size.1 as i32);
        let margin = self.spot.margin;
        let part = self.spot.clicks.then_some((margin, margin, w, h));
        maker.set_clicks(open.popup.wl_surface(), part);
    }

    /// Something on it changed: it gets drawn again.
    pub fn touch(&mut self) {
        if let Some(open) = &mut self.open {
            open.dirty = true;
        }
    }

    /// Something changed: it gets drawn again, at this size.
    pub fn change(&mut self, maker: &Maker, size: (u32, u32)) {
        let hangs_from = self.spot.hangs_from;
        let Some(open) = &mut self.open else {
            return;
        };
        open.dirty = true;
        if size == open.size {
            return;
        }
        open.size = size;
        match maker.positioner(size, hangs_from) {
            Ok(positioner) => {
                open.reposition_token += 1;
                open.popup.reposition(&positioner, open.reposition_token);
                // Drawn at the new size once niri configures it.
                open.configured = false;
            }
            Err(err) => log::warn!("can't resize a bubble: {err:#}"),
        }
        self.share_clicks(maker);
    }

    /// Keeps this distance from the screen's top from now on.
    pub fn move_to(&mut self, top: i32) {
        let (old, right, bottom, left) = self.spot.distance;
        if top == old {
            return;
        }
        self.spot.distance.0 = top;
        self.layer.set_margin(top, right, bottom, left);
        self.layer.commit();
    }

    /// Asks for [`Bubble::frame`] with niri's next frame, without drawing anything.
    pub fn ask_for_frame(&mut self, maker: &Maker) {
        if let Some(open) = &mut self.open
            && open.target.is_some()
            && !open.frame_pending
        {
            let surface = open.popup.wl_surface();
            surface.frame(&maker.qh, FrameCallbackData(surface.clone()));
            surface.commit();
            open.frame_pending = true;
        }
    }

    /// Draws it if something changed and niri is ready for it. `render` draws on a target that has
    /// room for the shadow, and says before it presents whether it wants another frame.
    pub fn draw(
        &mut self,
        maker: &Maker,
        render: impl FnOnce(&Gpu, &Target, f64, &mut dyn FnMut(bool)) -> anyhow::Result<()>,
    ) -> bool {
        let (scale, scale120, margin) = (self.scale(), self.scale120, self.spot.margin);
        if self.root.is_none() {
            return false; // drawn as soon as the invisible surface is
        }
        let Some(open) = &mut self.open else {
            return false;
        };
        if !open.configured || open.frame_pending || !open.dirty {
            return false;
        }
        // The surface has room for the shadow; its geometry, which niri's glass follows, is only
        // what is inside it.
        let logical = (
            open.size.0 as i32 + 2 * margin,
            open.size.1 as i32 + 2 * margin,
        );
        // Rounded as the fractional-scale protocol says.
        let physical = |v: i32| (v * scale120 as i32 + 60) / 120;
        let (width, height) = (physical(logical.0), physical(logical.1));
        let surface = open.popup.wl_surface().clone();
        match &mut open.target {
            Some(target) => maker.gpu.resize(target, width, height),
            None => match maker.gpu.create_target(&surface, width, height) {
                Ok(target) => open.target = Some(target),
                Err(err) => {
                    log::error!("can't draw a bubble: {err:#}");
                    return false;
                }
            },
        }
        open.dirty = false;
        let viewport = open.viewport.clone();
        let xdg_surface = open.popup.xdg_surface().clone();
        let size = open.size;
        let mut wants_frame = false;
        let target = open.target.as_ref().expect("created above");
        let result = render(&maker.gpu, target, scale, &mut |wants| {
            match &viewport {
                Some(viewport) => viewport.set_destination(logical.0, logical.1),
                None => surface.set_buffer_scale((scale.round() as i32).max(1)),
            }
            xdg_surface.set_window_geometry(margin, margin, size.0 as i32, size.1 as i32);
            if wants {
                surface.frame(&maker.qh, FrameCallbackData(surface.clone()));
                wants_frame = true;
            }
        });
        open.frame_pending = wants_frame;
        if let Err(err) = &result {
            log::error!("can't draw a bubble: {err:#}");
        }
        result.is_ok()
    }

    /// Closes the popup; niri fades it out, which needs the invisible surface a bit longer.
    pub fn close(&mut self, maker: &Maker) {
        let Some(mut open) = self.open.take() else {
            return;
        };
        if let Some(target) = open.target.take() {
            maker.gpu.destroy_target(target);
        }
        if let Some(viewport) = open.viewport.take() {
            viewport.destroy();
        }
        // Dropping the popup destroys it and its surface.
    }

    /// Removes everything, at once.
    pub fn remove(mut self, maker: &Maker) {
        self.close(maker);
        if let Some(target) = self.root.take() {
            maker.gpu.destroy_target(target);
        }
        if let Some(fractional) = self.fractional.take() {
            fractional.destroy();
        }
    }

    pub fn owns(&self, surface: &wl_surface::WlSurface) -> bool {
        self.layer.wl_surface() == surface || self.owns_popup(surface)
    }

    fn owns_popup(&self, surface: &wl_surface::WlSurface) -> bool {
        self.open
            .as_ref()
            .is_some_and(|open| open.popup.wl_surface() == surface)
    }

    pub fn has_layer(&self, layer: &LayerSurface) -> bool {
        &self.layer == layer
    }

    pub fn has_popup(&self, popup: &Popup) -> bool {
        self.open.as_ref().is_some_and(|open| &open.popup == popup)
    }

    /// niri answered about the invisible surface. Draw after it.
    pub fn layer_configure(&mut self, maker: &Maker) {
        if self.root.is_some() {
            return;
        }
        let surface = self.layer.wl_surface().clone();
        let drawn = maker
            .gpu
            .create_target(&surface, ROOT, ROOT)
            .and_then(|target| {
                let target = self.root.insert(target);
                maker.gpu.present(target, [0.; 4], &[], None, &[])
            });
        if let Err(err) = drawn {
            log::error!("can't show a bubble: {err:#}");
        }
    }

    /// niri answered about the popup. Draw it in full after that.
    pub fn popup_configure(&mut self) {
        if let Some(open) = &mut self.open {
            open.configured = true;
            open.dirty = true;
            // A configure needs a new frame even if one is pending.
            open.frame_pending = false;
        }
    }

    /// niri put the last picture on the screen. `dirty` if it changed since, or still moves.
    pub fn frame(&mut self, dirty: bool) {
        if let Some(open) = &mut self.open {
            open.frame_pending = false;
            open.dirty |= dirty;
        }
    }

    /// Takes the scale of the invisible surface for both. Returns whether it changed.
    pub fn set_fractional_scale(&mut self, surface: &ObjectId, scale120: u32) -> bool {
        if &self.layer.wl_surface().id() != surface || self.scale120 == scale120 {
            return false;
        }
        self.scale120 = scale120;
        true
    }

    /// Integer scales, for compositors without wp-fractional-scale.
    pub fn scale_factor_changed(&mut self, surface: &ObjectId, factor: i32) -> bool {
        self.fractional.is_none() && self.set_fractional_scale(surface, factor.max(1) as u32 * 120)
    }
}
