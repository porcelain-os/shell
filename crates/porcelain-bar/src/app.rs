//! The Wayland side: one layer-shell surface per output, input, and frame pacing.

use smithay_client_toolkit::compositor::{
    CompositorHandler, CompositorState, FrameCallbackData, Region,
};
use smithay_client_toolkit::dispatch2::Dispatch2;
use smithay_client_toolkit::output::{OutputHandler, OutputState};
use smithay_client_toolkit::registry::{ProvidesRegistryState, RegistryState};
use smithay_client_toolkit::seat::pointer::{
    BTN_LEFT, CursorIcon, PointerEvent, PointerEventKind, PointerHandler, ThemeSpec, ThemedPointer,
};
use smithay_client_toolkit::seat::{Capability, SeatHandler, SeatState};
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shell::wlr_layer::{
    Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
    LayerSurfaceConfigure,
};
use smithay_client_toolkit::shm::{Shm, ShmHandler};
use smithay_client_toolkit::{delegate_dispatch2, delegate_registry, registry_handlers};
use wayland_client::backend::ObjectId;
use wayland_client::globals::GlobalList;
use wayland_client::protocol::{wl_output, wl_pointer, wl_seat, wl_surface};
use wayland_client::{Connection, Proxy, QueueHandle};
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1;
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_v1::{
    self, WpFractionalScaleV1,
};
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;

use crate::bar::{BarView, Model};
use crate::render::{Gpu, Target};
use crate::theme::BAR_HEIGHT;
use crate::{Message, clock, niri, settings};

/// The layer-shell namespace; niri's layer-rule matches it to blur the bar's background.
pub const NAMESPACE: &str = "porcelain-bar";

struct Bar {
    output: wl_output::WlOutput,
    output_name: Option<String>,
    layer: LayerSurface,
    viewport: Option<WpViewport>,
    fractional: Option<WpFractionalScaleV1>,
    /// Logical width from the compositor; 0 until the first configure.
    width: u32,
    /// Scale in 120ths (wp-fractional-scale), or the integer scale times 120.
    scale120: u32,
    target: Option<Target>,
    view: BarView,
    frame_pending: bool,
    dirty: bool,
}

impl Bar {
    fn scale(&self) -> f64 {
        f64::from(self.scale120) / 120.
    }

    fn physical(&self, logical: u32) -> i32 {
        // Rounded as the fractional-scale protocol says.
        ((u64::from(logical) * u64::from(self.scale120) + 60) / 120) as i32
    }
}

pub struct App {
    registry_state: RegistryState,
    seat_state: SeatState,
    output_state: OutputState,
    compositor: CompositorState,
    layer_shell: LayerShell,
    shm: Shm,
    fractional_manager: Option<WpFractionalScaleManagerV1>,
    viewporter: Option<WpViewporter>,
    conn: Connection,
    qh: QueueHandle<Self>,
    gpu: Gpu,
    bars: Vec<Bar>,
    pointer: Option<ThemedPointer>,
    /// The bar under the pointer, by surface.
    pointer_surface: Option<ObjectId>,
    pub model: Model,
    pub exit: bool,
}

impl App {
    pub fn new(
        globals: &GlobalList,
        qh: &QueueHandle<Self>,
        conn: Connection,
    ) -> anyhow::Result<Self> {
        let compositor = CompositorState::bind(globals, qh)?;
        let layer_shell = LayerShell::bind(globals, qh)?;
        let shm = Shm::bind(globals, qh)?;
        let fractional_manager = globals.bind(qh, 1..=1, Ignore).ok();
        let viewporter = globals.bind(qh, 1..=1, Ignore).ok();
        let gpu = Gpu::new(&conn)?;
        let (date, time) = clock::now();
        Ok(Self {
            registry_state: RegistryState::new(globals),
            seat_state: SeatState::new(globals, qh),
            output_state: OutputState::new(globals, qh),
            compositor,
            layer_shell,
            shm,
            fractional_manager,
            viewporter,
            conn,
            qh: qh.clone(),
            gpu,
            bars: Vec::new(),
            pointer: None,
            pointer_surface: None,
            model: Model {
                date,
                time,
                appearance: settings::load(),
                ..Model::default()
            },
            exit: false,
        })
    }

    pub fn handle(&mut self, message: Message) {
        let before = self.model.clone();
        match message {
            Message::Workspaces(workspaces) => self.model.workspaces = workspaces,
            Message::Network(network) => self.model.network = network,
            Message::Battery(battery) => self.model.battery = battery,
            Message::Sound(sound) => self.model.sound = sound,
        }
        if self.model != before {
            self.redraw_all();
        }
    }

    /// The minute changed (or the clock was set).
    pub fn tick(&mut self) {
        let (date, time) = clock::now();
        if (date.as_str(), time.as_str()) != (self.model.date.as_str(), self.model.time.as_str()) {
            self.model.date = date;
            self.model.time = time;
            self.redraw_all();
        }
    }

    /// niri's config may have changed.
    pub fn reload_appearance(&mut self) {
        let appearance = settings::load();
        if appearance != self.model.appearance {
            log::info!("appearance: {appearance:?}");
            self.model.appearance = appearance;
            for bar in &mut self.bars {
                bar.view.invalidate();
                set_opaque_region(&self.compositor, bar, appearance.reduce_transparency);
            }
            self.redraw_all();
        }
    }

    fn redraw_all(&mut self) {
        for i in 0..self.bars.len() {
            self.bars[i].dirty = true;
            self.draw(i);
        }
    }

    fn bar_index(&self, surface: &wl_surface::WlSurface) -> Option<usize> {
        self.bars
            .iter()
            .position(|b| b.layer.wl_surface() == surface)
    }

    fn create_bar(&mut self, qh: &QueueHandle<Self>, output: wl_output::WlOutput) {
        let surface = self.compositor.create_surface(qh);
        // Fractional scales need both protocols; without them, integer scales.
        let (fractional, viewport) = match (&self.fractional_manager, &self.viewporter) {
            (Some(manager), Some(viewporter)) => (
                Some(manager.get_fractional_scale(&surface, qh, ScaleData(surface.id()))),
                Some(viewporter.get_viewport(&surface, qh, Ignore)),
            ),
            _ => (None, None),
        };

        let layer = self.layer_shell.create_layer_surface(
            qh,
            surface,
            Layer::Top,
            Some(NAMESPACE),
            Some(&output),
        );
        layer.set_anchor(Anchor::TOP | Anchor::LEFT | Anchor::RIGHT);
        layer.set_size(0, BAR_HEIGHT);
        layer.set_exclusive_zone(BAR_HEIGHT as i32);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        layer.commit();

        let info = self.output_state.info(&output);
        let output_name = info.as_ref().and_then(|i| i.name.clone());
        let scale120 = info.map_or(1, |i| i.scale_factor.max(1)) as u32 * 120;
        log::info!("bar on output {output_name:?}");
        self.bars.push(Bar {
            output,
            output_name,
            layer,
            viewport,
            fractional,
            width: 0,
            scale120,
            target: None,
            view: BarView::default(),
            frame_pending: false,
            dirty: true,
        });
    }

    fn remove_bar(&mut self, index: usize) {
        let mut bar = self.bars.remove(index);
        bar.view.release_textures(&self.gpu);
        if let Some(target) = bar.target.take() {
            self.gpu.destroy_target(target);
        }
        if let Some(f) = bar.fractional.take() {
            f.destroy();
        }
        if let Some(v) = bar.viewport.take() {
            v.destroy();
        }
    }

    /// Draws a bar now, unless a frame is pending (then its frame callback draws it).
    fn draw(&mut self, index: usize) {
        let bar = &mut self.bars[index];
        if bar.width == 0 || bar.frame_pending || !bar.dirty {
            return;
        }
        let (width, height) = (bar.physical(bar.width), bar.physical(BAR_HEIGHT));
        if width <= 0 || height <= 0 {
            return;
        }

        let surface = bar.layer.wl_surface().clone();
        match &mut bar.target {
            Some(target) => self.gpu.resize(target, width, height),
            None => match self.gpu.create_target(&surface, width, height) {
                Ok(target) => bar.target = Some(target),
                Err(err) => {
                    log::error!("can't draw the bar: {err:#}");
                    return;
                }
            },
        }

        bar.dirty = false;
        let scale = bar.scale();
        let logical = (bar.width as i32, BAR_HEIGHT as i32);
        let viewport = bar.viewport.clone();
        let qh = self.qh.clone();
        let mut wants_frame = false;
        let target = bar.target.as_ref().expect("created above");
        let result = bar.view.render(
            &self.gpu,
            target,
            &self.model,
            bar.output_name.as_deref(),
            scale,
            |animating| {
                match &viewport {
                    Some(viewport) => viewport.set_destination(logical.0, logical.1),
                    None => surface.set_buffer_scale((scale.round() as i32).max(1)),
                }
                if animating {
                    surface.frame(&qh, FrameCallbackData(surface.clone()));
                    wants_frame = true;
                }
            },
        );
        bar.frame_pending = wants_frame;
        if let Err(err) = result {
            log::error!("can't draw the bar: {err:#}");
        }
    }

    pub fn set_fractional_scale(&mut self, surface: &ObjectId, scale120: u32) {
        if let Some(i) = self
            .bars
            .iter()
            .position(|b| &b.layer.wl_surface().id() == surface)
            && self.bars[i].scale120 != scale120
        {
            self.bars[i].scale120 = scale120;
            self.bars[i].view.invalidate();
            self.bars[i].dirty = true;
            self.draw(i);
        }
    }

    fn pointer_event(&mut self, event: &PointerEvent) {
        let Some(index) = self.bar_index(&event.surface) else {
            return;
        };
        let bar = &mut self.bars[index];
        let scale = bar.scale();
        let (x, y) = (event.position.0 * scale, event.position.1 * scale);
        let redraw = match event.kind {
            PointerEventKind::Enter { .. } => {
                self.pointer_surface = Some(event.surface.id());
                if let Some(pointer) = &self.pointer {
                    let _ = pointer.set_cursor(&self.conn, CursorIcon::Default);
                }
                bar.view.pointer_at(x, y)
            }
            PointerEventKind::Motion { .. } => bar.view.pointer_at(x, y),
            PointerEventKind::Leave { .. } => {
                self.pointer_surface = None;
                bar.view.pointer_left()
            }
            PointerEventKind::Press {
                button: BTN_LEFT, ..
            } => bar.view.press(),
            PointerEventKind::Release {
                button: BTN_LEFT, ..
            } => {
                let (redraw, clicked) = bar.view.release();
                if let Some(workspace) = clicked {
                    niri::focus_workspace(workspace);
                }
                redraw
            }
            _ => false,
        };
        if redraw {
            bar.dirty = true;
            self.draw(index);
        }
    }
}

fn set_opaque_region(compositor: &CompositorState, bar: &Bar, opaque: bool) {
    let surface = bar.layer.wl_surface();
    if opaque && let Ok(region) = Region::new(compositor) {
        region.add(0, 0, bar.width as i32, BAR_HEIGHT as i32);
        surface.set_opaque_region(Some(region.wl_region()));
    } else {
        surface.set_opaque_region(None);
    }
}

impl CompositorHandler for App {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        factor: i32,
    ) {
        // Integer scales, for compositors without wp-fractional-scale.
        if let Some(i) = self.bar_index(surface)
            && self.bars[i].fractional.is_none()
        {
            let id = surface.id();
            self.set_fractional_scale(&id, factor.max(1) as u32 * 120);
        }
    }

    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }

    fn frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        _time: u32,
    ) {
        if let Some(i) = self.bar_index(surface) {
            let bar = &mut self.bars[i];
            bar.frame_pending = false;
            if bar.view.animating() {
                bar.dirty = true;
            }
            self.draw(i);
        }
    }

    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for App {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }

    fn new_output(&mut self, _: &Connection, qh: &QueueHandle<Self>, output: wl_output::WlOutput) {
        self.create_bar(qh, output);
    }

    fn update_output(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        let name = self.output_state.info(&output).and_then(|i| i.name);
        if let Some(i) = self.bars.iter().position(|b| b.output == output)
            && self.bars[i].output_name != name
        {
            self.bars[i].output_name = name;
            self.bars[i].dirty = true;
            self.draw(i);
        }
    }

    fn output_destroyed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        if let Some(i) = self.bars.iter().position(|b| b.output == output) {
            self.remove_bar(i);
        }
    }
}

impl LayerShellHandler for App {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        if let Some(i) = self.bars.iter().position(|b| &b.layer == layer) {
            self.remove_bar(i);
        }
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _serial: u32,
    ) {
        let Some(i) = self.bars.iter().position(|b| &b.layer == layer) else {
            return;
        };
        let bar = &mut self.bars[i];
        let width = configure.new_size.0;
        if width == 0 {
            return;
        }
        if bar.width != width {
            bar.width = width;
            bar.view.invalidate();
            set_opaque_region(
                &self.compositor,
                bar,
                self.model.appearance.reduce_transparency,
            );
        }
        bar.dirty = true;
        // A configure needs a new frame even if one is pending.
        bar.frame_pending = false;
        self.draw(i);
    }
}

impl SeatHandler for App {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}

    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Pointer && self.pointer.is_none() {
            let cursor_surface = self.compositor.create_surface(qh);
            match self.seat_state.get_pointer_with_theme::<Self, ()>(
                qh,
                &seat,
                self.shm.wl_shm(),
                cursor_surface,
                ThemeSpec::default(),
            ) {
                Ok(pointer) => self.pointer = Some(pointer),
                Err(err) => log::warn!("no pointer: {err}"),
            }
        }
    }

    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Pointer {
            self.pointer = None;
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl PointerHandler for App {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        for event in events {
            self.pointer_event(event);
        }
    }
}

impl ShmHandler for App {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for App {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    registry_handlers![OutputState, SeatState];
}

delegate_registry!(App);
delegate_dispatch2!(App);

/// User data for protocol objects whose events the bar ignores (or that have none).
pub struct Ignore;

impl Dispatch2<WpFractionalScaleManagerV1, App> for Ignore {
    fn event(
        &self,
        _: &mut App,
        _: &WpFractionalScaleManagerV1,
        _: <WpFractionalScaleManagerV1 as Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<App>,
    ) {
    }
}

impl Dispatch2<WpViewporter, App> for Ignore {
    fn event(
        &self,
        _: &mut App,
        _: &WpViewporter,
        _: <WpViewporter as Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<App>,
    ) {
    }
}

impl Dispatch2<WpViewport, App> for Ignore {
    fn event(
        &self,
        _: &mut App,
        _: &WpViewport,
        _: <WpViewport as Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<App>,
    ) {
    }
}

/// A bar surface's fractional scale object; remembers which surface it belongs to.
pub struct ScaleData(ObjectId);

impl Dispatch2<WpFractionalScaleV1, App> for ScaleData {
    fn event(
        &self,
        app: &mut App,
        _: &WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        _: &Connection,
        _: &QueueHandle<App>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            app.set_fractional_scale(&self.0, scale);
        }
    }
}
