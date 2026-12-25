//! The banner's Wayland side. It's a popup of an invisible 2 by 2 pixel layer surface on the
//! overlay layer, so it's above everything, also a full-screen window, and niri fades and grows it
//! like a menu. Both exist only while it shows.

use std::rc::Rc;
use std::time::{Duration, Instant};

use anyhow::Context as _;
use calloop::timer::{TimeoutAction, Timer};
use calloop::{LoopHandle, RegistrationToken};
use porcelain_ui::render::{Gpu, Target};
use porcelain_ui::theme::*;
use porcelain_ui::{config, niri};
use smithay_client_toolkit::compositor::{CompositorState, FrameCallbackData, Region};
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shell::wlr_layer::{
    Anchor, KeyboardInteractivity, Layer, LayerShell, LayerSurface,
};
use smithay_client_toolkit::shell::xdg::XdgPositioner;
use smithay_client_toolkit::shell::xdg::popup::{Popup, PopupConfigure};
use wayland_client::backend::ObjectId;
use wayland_client::globals::GlobalList;
use wayland_client::protocol::wl_surface;
use wayland_client::{Proxy, QueueHandle};
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1;
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_v1::WpFractionalScaleV1;
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;
use wayland_protocols::xdg::shell::client::xdg_positioner;

use crate::banner::Content;
use crate::banner::view::{self, View};
use crate::shell::{Ignore, ScaleData, Shell, WmBase};

/// The layer-shell namespace; niri's layer-rule matches it to make its popup glass.
pub const NAMESPACE: &str = "porcelain-banner";

/// The invisible surface the banner hangs from. Even, so the banner sits in the exact middle.
const ANCHOR: i32 = 2;

/// How long the invisible surface stays for niri to fade the banner out, with room for a frame or
/// two that comes late.
const FADE_OUT: Duration = Duration::from_millis(
    (token::motion::POPUP_CLOSE_MS + token::motion::REDUCED_FADE_MS) as u64, // the longer of both, and room
);

/// Where a banner is: it moves for neither while it shows.
#[derive(Debug, Clone, PartialEq)]
struct Place {
    output: Option<String>,
    full_screen: bool,
}

/// The pill itself.
struct Pill {
    popup: Popup,
    viewport: Option<WpViewport>,
    target: Option<Target>,
    view: View,
    /// Logical size, as last requested.
    size: (u32, u32),
    configured: bool,
    frame_pending: bool,
    /// It's still moving: draw again after that frame.
    moving: bool,
    /// The key press whose picture is on its way to the screen.
    on_its_way: Option<Instant>,
    dirty: bool,
    reposition_token: u32,
}

/// A banner on screen, or fading out (then without its pill).
struct Shown {
    place: Place,
    layer: LayerSurface,
    /// The invisible surface's one frame.
    anchor: Option<Target>,
    fractional: Option<WpFractionalScaleV1>,
    scale120: u32,
    content: Content,
    pill: Option<Pill>,
    /// A key was pressed and its picture isn't on screen yet.
    asked: Option<Instant>,
}

pub struct Panel {
    compositor: CompositorState,
    layer_shell: LayerShell,
    xdg_shell: WmBase,
    fractional_manager: Option<WpFractionalScaleManagerV1>,
    viewporter: Option<WpViewporter>,
    qh: QueueHandle<Shell>,
    gpu: Rc<Gpu>,
    handle: LoopHandle<'static, Shell>,
    appearance: Appearance,
    /// The scale the last banner had: the next one most likely has it too.
    scale120: u32,
    shown: Option<Shown>,
    /// Ends the banner, and then the invisible surface.
    timer: Option<RegistrationToken>,
}

impl Panel {
    pub fn new(
        globals: &GlobalList,
        qh: &QueueHandle<Shell>,
        gpu: Rc<Gpu>,
        handle: LoopHandle<'static, Shell>,
    ) -> anyhow::Result<Self> {
        Ok(Self {
            compositor: CompositorState::bind(globals, qh)?,
            layer_shell: LayerShell::bind(globals, qh)?,
            xdg_shell: WmBase(globals.bind(qh, 1..=6, Ignore)?),
            fractional_manager: globals.bind(qh, 1..=1, Ignore).ok(),
            viewporter: globals.bind(qh, 1..=1, Ignore).ok(),
            qh: qh.clone(),
            gpu,
            handle,
            appearance: config::appearance().unwrap_or_default(),
            scale120: 120,
            shown: None,
            timer: None,
        })
    }

    /// Shows `content` for a moment on the output in use, or changes the banner that is there.
    pub fn show(&mut self, content: Content, niri: &niri::State) {
        let place = Place {
            output: niri.focused_output().map(str::to_owned),
            full_screen: niri.full_screen(),
        };
        let now = Instant::now();
        // While the pill shows, it stays in its place. Another screen gets its own.
        let same = self.shown.as_ref().is_some_and(|s| {
            s.place.output == place.output && (s.pill.is_some() || s.place == place)
        });
        if !same {
            self.remove();
            self.create_layer(place, content, now);
        } else if let Some(shown) = &mut self.shown {
            shown.content = content;
            shown.asked = Some(now);
            if shown.pill.is_some() {
                self.update();
            } else {
                // It was fading out.
                self.open_pill();
            }
        }
        self.stay();
    }

    /// Keeps the banner for its full time from now on.
    fn stay(&mut self) {
        self.end_after(Duration::from_millis(BANNER_STAY_MS), |shell| {
            shell.banner.fade_out();
        });
    }

    /// Whether a surface is the banner's.
    pub fn owns(&self, surface: &wl_surface::WlSurface) -> bool {
        self.shown.as_ref().is_some_and(|s| {
            s.layer.wl_surface() == surface
                || s.pill
                    .as_ref()
                    .is_some_and(|p| p.popup.wl_surface() == surface)
        })
    }

    pub fn reload_appearance(&mut self) {
        let Some(appearance) = config::appearance() else {
            return;
        };
        if appearance != self.appearance {
            self.appearance = appearance;
            if let Some(pill) = self.shown.as_mut().and_then(|s| s.pill.as_mut()) {
                pill.dirty = true;
                self.draw();
            }
        }
    }

    fn end_after(&mut self, time: Duration, end: fn(&mut Shell)) {
        if let Some(token) = self.timer.take() {
            self.handle.remove(token);
        }
        let timer = Timer::from_duration(time);
        match self
            .handle
            .insert_source(timer, move |_, _, shell: &mut Shell| {
                shell.banner.timer = None;
                end(shell);
                TimeoutAction::Drop
            }) {
            Ok(token) => self.timer = Some(token),
            Err(err) => log::error!("can't set the banner's timer: {err}"),
        }
    }

    fn create_layer(&mut self, place: Place, content: Content, now: Instant) {
        let surface = self.compositor.create_surface(&self.qh);
        let fractional = self
            .fractional_manager
            .as_ref()
            .filter(|_| self.viewporter.is_some())
            .map(|m| m.get_fractional_scale(&surface, &self.qh, ScaleData(surface.id())));
        // Without an output, niri takes the one in use.
        let layer = self.layer_shell.create_layer_surface(
            &self.qh,
            surface,
            Layer::Overlay,
            Some(NAMESPACE),
            None,
        );
        let bottom = if place.full_screen {
            BANNER_BOTTOM_FULL_SCREEN
        } else {
            BANNER_BOTTOM
        };
        layer.set_anchor(Anchor::BOTTOM);
        layer.set_size(ANCHOR as u32, ANCHOR as u32);
        layer.set_margin(0, 0, bottom as i32, 0);
        // From the screen's edge, whether the dock is there or not.
        layer.set_exclusive_zone(-1);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        self.let_clicks_through(layer.wl_surface());
        layer.commit();
        self.shown = Some(Shown {
            place,
            layer,
            anchor: None,
            fractional,
            scale120: self.scale120,
            content,
            pill: None,
            asked: Some(now),
        });
        // Asked for at once, so both can be drawn as soon as niri answers.
        self.open_pill();
    }

    fn let_clicks_through(&self, surface: &wl_surface::WlSurface) {
        match Region::new(&self.compositor) {
            Ok(nothing) => surface.set_input_region(Some(nothing.wl_region())),
            Err(err) => log::error!("can't make a region: {err}"),
        }
    }

    /// Opens the pill on the invisible surface.
    fn open_pill(&mut self) {
        if let Err(err) = self.try_open_pill() {
            log::error!("can't open the banner: {err:#}");
        }
    }

    fn try_open_pill(&mut self) -> anyhow::Result<()> {
        let surface = self.compositor.create_surface(&self.qh);
        let Some(shown) = &mut self.shown else {
            return Ok(());
        };
        let size = view::size(&shown.content, shown.scale());
        let positioner = positioner(&self.xdg_shell, size)?;
        let popup = Popup::from_surface(None, &positioner, &self.qh, surface, &self.xdg_shell)
            .context("no popup")?;
        shown.layer.get_popup(popup.xdg_popup());
        let viewport = self
            .viewporter
            .as_ref()
            .map(|v| v.get_viewport(popup.wl_surface(), &self.qh, Ignore));
        popup.wl_surface().commit();
        let surface = popup.wl_surface().clone();
        shown.pill = Some(Pill {
            popup,
            viewport,
            target: None,
            view: View::default(),
            size,
            configured: false,
            frame_pending: false,
            moving: false,
            on_its_way: None,
            dirty: true,
            reposition_token: 0,
        });
        self.let_clicks_through(&surface);
        Ok(())
    }

    /// The content or the scale changed: resizes the pill if it needs another size, and redraws.
    fn update(&mut self) {
        let Some(shown) = &mut self.shown else {
            return;
        };
        let size = view::size(&shown.content, shown.scale());
        let Some(pill) = &mut shown.pill else {
            return;
        };
        pill.dirty = true;
        if size != pill.size {
            pill.size = size;
            match positioner(&self.xdg_shell, size) {
                Ok(positioner) => {
                    pill.reposition_token += 1;
                    pill.popup.reposition(&positioner, pill.reposition_token);
                    // Drawn at the new size once niri configures it.
                    pill.configured = false;
                }
                Err(err) => log::warn!("can't resize the banner: {err:#}"),
            }
            return;
        }
        self.draw();
    }

    fn draw(&mut self) {
        let Some(shown) = &mut self.shown else {
            return;
        };
        if shown.anchor.is_none() {
            return; // drawn as soon as the invisible surface is
        }
        let (scale, scale120) = (shown.scale(), shown.scale120);
        let Some(pill) = &mut shown.pill else {
            return;
        };
        if !pill.configured || pill.frame_pending || !pill.dirty {
            return;
        }
        // The surface has room for the shadow; its geometry, which niri's glass follows, is only
        // the pill.
        let margin = view::margin();
        let logical = (
            pill.size.0 as i32 + 2 * margin,
            pill.size.1 as i32 + 2 * margin,
        );
        let physical = |v: i32| (v * scale120 as i32 + 60) / 120;
        let (width, height) = (physical(logical.0), physical(logical.1));
        let surface = pill.popup.wl_surface().clone();
        match &mut pill.target {
            Some(target) => self.gpu.resize(target, width, height),
            None => match self.gpu.create_target(&surface, width, height) {
                Ok(target) => pill.target = Some(target),
                Err(err) => {
                    log::error!("can't draw the banner: {err:#}");
                    return;
                }
            },
        }
        pill.dirty = false;
        let viewport = pill.viewport.clone();
        let xdg_surface = pill.popup.xdg_surface().clone();
        let size = pill.size;
        let qh = self.qh.clone();
        let asked = shown.asked.take();
        let (mut still_moving, mut wants_frame) = (false, false);
        let target = pill.target.as_ref().expect("created above");
        let result = pill.view.render(
            &self.gpu,
            target,
            &shown.content,
            self.appearance,
            scale,
            |moving| {
                match &viewport {
                    Some(viewport) => viewport.set_destination(logical.0, logical.1),
                    None => surface.set_buffer_scale((scale.round() as i32).max(1)),
                }
                xdg_surface.set_window_geometry(margin, margin, size.0 as i32, size.1 as i32);
                still_moving = moving;
                if moving || asked.is_some() {
                    surface.frame(&qh, FrameCallbackData(surface.clone()));
                    wants_frame = true;
                }
            },
        );
        pill.moving = still_moving;
        pill.frame_pending = wants_frame;
        match result {
            Ok(()) => {
                if let Some(asked) = asked {
                    log::debug!("banner drawn {:.1?} after the key", asked.elapsed());
                    pill.on_its_way = Some(asked);
                }
            }
            Err(err) => log::error!("can't draw the banner: {err:#}"),
        }
    }

    /// Its time is over: niri fades the pill out, which needs the invisible surface a bit longer.
    fn fade_out(&mut self) {
        self.close_pill();
        self.end_after(FADE_OUT, |shell| {
            shell.banner.remove();
            shell.keys.rest();
        });
    }

    fn close_pill(&mut self) {
        let Some(mut pill) = self.shown.as_mut().and_then(|s| s.pill.take()) else {
            return;
        };
        pill.view.release_textures(&self.gpu);
        if let Some(target) = pill.target.take() {
            self.gpu.destroy_target(target);
        }
        if let Some(viewport) = pill.viewport.take() {
            viewport.destroy();
        }
        // Dropping the popup destroys it and its surface.
    }

    /// Removes everything, at once.
    fn remove(&mut self) {
        self.close_pill();
        if let Some(mut shown) = self.shown.take() {
            if let Some(target) = shown.anchor.take() {
                self.gpu.destroy_target(target);
            }
            if let Some(fractional) = shown.fractional.take() {
                fractional.destroy();
            }
        }
    }

    pub fn layer_configure(&mut self, layer: &LayerSurface) {
        let Some(shown) = &mut self.shown else {
            return;
        };
        if &shown.layer != layer || shown.anchor.is_some() {
            return;
        }
        let surface = shown.layer.wl_surface().clone();
        let drawn = self
            .gpu
            .create_target(&surface, ANCHOR, ANCHOR)
            .and_then(|target| {
                let target = shown.anchor.insert(target);
                self.gpu.present(target, [0.; 4], &[], None, &[])
            });
        match drawn {
            Ok(()) => self.draw(),
            Err(err) => log::error!("can't show the banner: {err:#}"),
        }
    }

    /// niri removed the surface (its output is gone).
    pub fn layer_closed(&mut self, layer: &LayerSurface) {
        if self.shown.as_ref().is_some_and(|s| &s.layer == layer) {
            self.remove();
        }
    }

    pub fn popup_configure(&mut self, popup: &Popup, _: PopupConfigure) {
        let Some(pill) = self.pill(popup) else {
            return;
        };
        pill.configured = true;
        pill.dirty = true;
        pill.view.invalidate();
        // A configure needs a new frame even if one is pending.
        pill.frame_pending = false;
        self.draw();
    }

    pub fn popup_done(&mut self, popup: &Popup) {
        if self.pill(popup).is_some() {
            self.close_pill();
        }
    }

    fn pill(&mut self, popup: &Popup) -> Option<&mut Pill> {
        let pill = self.shown.as_mut()?.pill.as_mut()?;
        (&pill.popup == popup).then_some(pill)
    }

    /// niri put the last picture on the screen.
    pub fn frame(&mut self) {
        let Some(pill) = self.shown.as_mut().and_then(|s| s.pill.as_mut()) else {
            return;
        };
        pill.frame_pending = false;
        pill.dirty |= pill.moving;
        if let Some(asked) = pill.on_its_way.take() {
            log::debug!(
                "niri showed the banner {:.1?} after the key",
                asked.elapsed()
            );
            // Its time counts from here: the first picture can take a while.
            self.stay();
        }
        self.draw();
    }

    pub fn set_fractional_scale(&mut self, surface: &ObjectId, scale120: u32) {
        if let Some(shown) = &mut self.shown
            && &shown.layer.wl_surface().id() == surface
            && shown.scale120 != scale120
        {
            shown.scale120 = scale120;
            self.scale120 = scale120;
            self.update();
        }
    }

    pub fn scale_factor_changed(&mut self, surface: &wl_surface::WlSurface, factor: i32) {
        // Integer scales, for compositors without wp-fractional-scale.
        if self.shown.as_ref().is_some_and(|s| s.fractional.is_none()) {
            self.set_fractional_scale(&surface.id(), factor.max(1) as u32 * 120);
        }
    }
}

impl Shown {
    fn scale(&self) -> f64 {
        f64::from(self.scale120) / 120.
    }
}

/// Places the pill: its bottom edge at the invisible surface's, centered on it.
fn positioner(xdg_shell: &WmBase, size: (u32, u32)) -> anyhow::Result<XdgPositioner> {
    let positioner = XdgPositioner::new(xdg_shell)?;
    positioner.set_size(size.0 as i32, size.1 as i32);
    positioner.set_anchor_rect(0, 0, ANCHOR, ANCHOR);
    positioner.set_anchor(xdg_positioner::Anchor::Bottom);
    positioner.set_gravity(xdg_positioner::Gravity::Top);
    Ok(positioner)
}
