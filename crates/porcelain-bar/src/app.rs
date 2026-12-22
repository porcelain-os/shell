//! The Wayland side: one layer-shell surface per output, the status menus as its popups,
//! input, and frame pacing.

use calloop::timer::{TimeoutAction, Timer};
use calloop::{LoopHandle, RegistrationToken};
use porcelain_ui::autohide::AutoHide;
use smithay_client_toolkit::compositor::{
    CompositorHandler, CompositorState, FrameCallbackData, Region,
};
use smithay_client_toolkit::dispatch2::Dispatch2;
use smithay_client_toolkit::error::GlobalError;
use smithay_client_toolkit::globals::ProvidesBoundGlobal;
use smithay_client_toolkit::output::{OutputHandler, OutputState};
use smithay_client_toolkit::registry::{ProvidesRegistryState, RegistryState};
use smithay_client_toolkit::seat::keyboard::{
    KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers,
};
use smithay_client_toolkit::seat::pointer::{
    BTN_LEFT, CursorIcon, PointerEvent, PointerEventKind, PointerHandler, ThemeSpec, ThemedPointer,
};
use smithay_client_toolkit::seat::{Capability, SeatHandler, SeatState};
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shell::wlr_layer::{
    Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
    LayerSurfaceConfigure,
};
use smithay_client_toolkit::shell::xdg::XdgPositioner;
use smithay_client_toolkit::shell::xdg::popup::{Popup, PopupConfigure, PopupHandler};
use smithay_client_toolkit::shm::{Shm, ShmHandler};
use smithay_client_toolkit::{delegate_dispatch2, delegate_registry, registry_handlers};
use std::time::{Duration, Instant};
use wayland_client::backend::ObjectId;
use wayland_client::globals::GlobalList;
use wayland_client::protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_surface};
use wayland_client::{Connection, Proxy, QueueHandle};
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1;
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_v1::{
    self, WpFractionalScaleV1,
};
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;
use wayland_protocols::xdg::shell::client::{xdg_positioner, xdg_wm_base};

use crate::bar::{BarTarget, BarView, Model};
use crate::menu::{self, Action, MenuKind, MenuView};
use crate::{Message, clock, sound, system};
use porcelain_ui::render::{Gpu, Target};
use porcelain_ui::theme::{BAR_HEIGHT, Look, LookMotion, MENU_GAP};
use porcelain_ui::{config, niri};

/// The layer-shell namespace; niri's layer-rule matches it to blur the bar's background.
pub const NAMESPACE: &str = "porcelain-bar";
/// How often a slide is drawn: about once a frame at 60 Hz.
const SLIDE_FRAME: Duration = Duration::from_millis(16); // not a design value: frame pacing

/// The invisible strip at the top edge that brings a hidden bar back (no blur, no rule).
pub const EDGE_NAMESPACE: &str = "porcelain-bar-edge";

/// An invisible strip along the screen's top edge, while a maximized window hides the bar:
/// the mouse reaching it slides the bar back.
struct Edge {
    layer: LayerSurface,
    target: Option<Target>,
    width: u32,
}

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
    /// Whether the opaque region is set (Reduce transparency, once fully faded in).
    opaque: bool,
    /// Sliding away from maximized windows.
    autohide: AutoHide,
    edge: Option<Edge>,
    /// The exclusive zone and top margin last set on the layer surface.
    exclusive: bool,
    /// The last frame showed the slide's end (or no slide).
    slide_settled: bool,
    margin: i32,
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

/// The open status menu: an xdg_popup of one bar's layer surface.
struct OpenMenu {
    /// The bar it hangs from, by output.
    output: wl_output::WlOutput,
    popup: Popup,
    viewport: Option<WpViewport>,
    target: Option<Target>,
    view: MenuView,
    /// Logical size, as last requested.
    size: (u32, u32),
    /// The icon it hangs from: x and width on the bar, logical.
    anchor: (i32, i32),
    scale120: u32,
    configured: bool,
    frame_pending: bool,
    dirty: bool,
    reposition_token: u32,
}

impl OpenMenu {
    fn scale(&self) -> f64 {
        f64::from(self.scale120) / 120.
    }

    fn physical(&self, logical: u32) -> i32 {
        ((u64::from(logical) * u64::from(self.scale120) + 60) / 120) as i32
    }
}

pub struct App {
    registry_state: RegistryState,
    seat_state: SeatState,
    output_state: OutputState,
    compositor: CompositorState,
    layer_shell: LayerShell,
    xdg_shell: WmBase,
    shm: Shm,
    fractional_manager: Option<WpFractionalScaleManagerV1>,
    viewporter: Option<WpViewporter>,
    conn: Connection,
    qh: QueueHandle<Self>,
    gpu: Gpu,
    bars: Vec<Bar>,
    pointer: Option<ThemedPointer>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    seat: Option<wl_seat::WlSeat>,
    /// The bar under the pointer, by surface.
    pointer_surface: Option<ObjectId>,
    menu: Option<OpenMenu>,
    /// Colors crossfading after dark mode or Reduce transparency changes.
    look: LookMotion,
    sender: calloop::channel::Sender<Message>,
    sound: sound::Control,
    handle: LoopHandle<'static, App>,
    /// The auto-hide timer, while one is set.
    hide_timer: Option<RegistrationToken>,
    /// Drives auto-hide slides; frame callbacks stop once a surface is off screen.
    slide_timer: Option<RegistrationToken>,
    /// niri's workspaces and windows, for auto-hide.
    niri: niri::State,
    pub model: Model,
    pub exit: bool,
}

impl App {
    pub fn new(
        globals: &GlobalList,
        qh: &QueueHandle<Self>,
        conn: Connection,
        sender: calloop::channel::Sender<Message>,
        sound: sound::Control,
        handle: LoopHandle<'static, App>,
    ) -> anyhow::Result<Self> {
        let compositor = CompositorState::bind(globals, qh)?;
        let layer_shell = LayerShell::bind(globals, qh)?;
        let xdg_shell = WmBase(globals.bind(qh, 1..=6, Ignore)?);
        let shm = Shm::bind(globals, qh)?;
        let fractional_manager = globals.bind(qh, 1..=1, Ignore).ok();
        let viewporter = globals.bind(qh, 1..=1, Ignore).ok();
        let gpu = Gpu::new(&conn)?;
        let (date, time) = clock::now();
        let appearance = config::appearance().unwrap_or_default();
        Ok(Self {
            registry_state: RegistryState::new(globals),
            seat_state: SeatState::new(globals, qh),
            output_state: OutputState::new(globals, qh),
            compositor,
            layer_shell,
            xdg_shell,
            shm,
            fractional_manager,
            viewporter,
            conn,
            qh: qh.clone(),
            gpu,
            bars: Vec::new(),
            pointer: None,
            keyboard: None,
            seat: None,
            pointer_surface: None,
            menu: None,
            sender,
            sound,
            handle,
            hide_timer: None,
            slide_timer: None,
            niri: niri::State::default(),
            model: Model {
                date,
                time,
                appearance,
                look: Look::of(appearance),
                ..Model::default()
            },
            look: LookMotion::new(appearance),
            exit: false,
        })
    }

    pub fn handle(&mut self, message: Message) {
        let before = self.model.clone();
        match message {
            Message::Niri(state) => {
                self.model.workspaces = state.workspaces.clone();
                let mut occupied: Vec<u64> = state
                    .windows
                    .iter()
                    .filter_map(|w| w.workspace_id)
                    .collect();
                occupied.sort_unstable();
                occupied.dedup();
                self.model.occupied = occupied;
                self.set_niri(state);
            }
            Message::Network(network) => self.model.network = network,
            Message::NetworkDetails(details) => self.model.network_details = Some(details),
            Message::JoinFailed(ssid) => {
                if let Some(menu) = &mut self.menu {
                    menu.view.join_failed(ssid, &self.model);
                    self.update_menu();
                }
            }
            Message::Battery(battery) => self.model.battery = battery,
            Message::Audio(audio) => {
                self.model.sound = audio.sound;
                self.model.outputs = audio.outputs;
            }
        }
        if self.model != before {
            self.redraw_all();
            if let Some(menu) = &mut self.menu {
                menu.view.model_changed(&self.model);
            }
            self.update_menu();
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

    /// The settings file may have changed.
    pub fn reload_appearance(&mut self) {
        let Some(appearance) = config::appearance() else {
            return;
        };
        if appearance != self.model.appearance {
            log::info!("appearance: {appearance:?}");
            self.model.appearance = appearance;
            self.look.set(appearance, Instant::now());
            for bar in &mut self.bars {
                bar.view.invalidate();
                bar.autohide.set_reduce_motion(appearance.reduce_motion);
            }
            self.redraw_all();
            if let Some(menu) = &mut self.menu {
                menu.view.invalidate();
            }
            self.update_menu();
        }
    }

    /// niri's layout changed: bars slide away from maximized windows, or come back.
    fn set_niri(&mut self, state: niri::State) {
        self.niri = state;
        let now = Instant::now();
        for i in 0..self.bars.len() {
            let maximized = self.niri.maximized_on(self.bars[i].output_name.as_deref());
            if self.bars[i].autohide.set_maximized(maximized, now) {
                self.update_edge(i);
                self.bars[i].dirty = true;
                self.draw(i);
            }
        }
        self.schedule_hide();
        self.slide_soon();
    }

    /// Creates or removes a bar's edge strip, as its auto-hide wants.
    fn update_edge(&mut self, index: usize) {
        let wants = self.bars[index].autohide.wants_edge();
        let bar = &mut self.bars[index];
        match (wants, bar.edge.is_some()) {
            (true, false) => {
                let surface = self.compositor.create_surface(&self.qh);
                let layer = self.layer_shell.create_layer_surface(
                    &self.qh,
                    surface,
                    Layer::Top,
                    Some(EDGE_NAMESPACE),
                    Some(&bar.output),
                );
                layer.set_anchor(Anchor::TOP | Anchor::LEFT | Anchor::RIGHT);
                layer.set_size(0, 1);
                // At the very edge, whatever else reserves space there.
                layer.set_exclusive_zone(-1);
                layer.set_keyboard_interactivity(KeyboardInteractivity::None);
                layer.commit();
                bar.edge = Some(Edge {
                    layer,
                    target: None,
                    width: 0,
                });
            }
            (false, true) => {
                if let Some(mut edge) = bar.edge.take()
                    && let Some(target) = edge.target.take()
                {
                    self.gpu.destroy_target(target);
                }
            }
            _ => {}
        }
    }

    /// Draws an edge strip: one fully transparent row of pixels, there only to catch the mouse.
    fn draw_edge(&mut self, index: usize) {
        let Some(edge) = &mut self.bars[index].edge else {
            return;
        };
        if edge.width == 0 {
            return;
        }
        let surface = edge.layer.wl_surface().clone();
        let width = edge.width as i32;
        match &mut edge.target {
            Some(target) => self.gpu.resize(target, width, 1),
            None => match self.gpu.create_target(&surface, width, 1) {
                Ok(target) => edge.target = Some(target),
                Err(err) => {
                    log::error!("can't draw the bar's edge: {err:#}");
                    return;
                }
            },
        }
        let target = edge.target.as_ref().expect("created above");
        if let Err(err) = self.gpu.present(target, [0.; 4], &[], None, &[]) {
            log::error!("can't draw the bar's edge: {err:#}");
        }
    }

    /// The mouse entered or left a bar or its edge strip.
    fn set_inside(&mut self, index: usize, inside: bool) {
        let now = Instant::now();
        self.bars[index].autohide.set_inside(inside, now);
        self.bars[index].dirty = true;
        self.draw(index);
        self.schedule_hide();
        self.slide_soon();
    }

    /// Sets a timer for the earliest bar that waits to slide away.
    fn schedule_hide(&mut self) {
        if let Some(token) = self.hide_timer.take() {
            self.handle.remove(token);
        }
        let Some(deadline) = self.bars.iter().filter_map(|b| b.autohide.deadline()).min() else {
            return;
        };
        let timer = Timer::from_deadline(deadline);
        match self.handle.insert_source(timer, |_, _, app: &mut App| {
            app.hide_timer = None;
            let now = Instant::now();
            for i in 0..app.bars.len() {
                if app.bars[i].autohide.tick(now) {
                    app.bars[i].dirty = true;
                    app.draw(i);
                }
            }
            app.schedule_hide();
            app.slide_soon();
            TimeoutAction::Drop
        }) {
            Ok(token) => self.hide_timer = Some(token),
            Err(err) => log::error!("can't set the auto-hide timer: {err}"),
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
        let mut autohide = AutoHide::default();
        autohide.set_reduce_motion(self.model.appearance.reduce_motion);
        autohide.set_maximized(
            self.niri.maximized_on(output_name.as_deref()),
            Instant::now(),
        );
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
            opaque: false,
            autohide,
            edge: None,
            exclusive: true,
            slide_settled: true,
            margin: 0,
        });
        let index = self.bars.len() - 1;
        self.update_edge(index);
    }

    fn remove_bar(&mut self, index: usize) {
        if self
            .menu
            .as_ref()
            .is_some_and(|m| m.output == self.bars[index].output)
        {
            self.close_menu();
        }
        let mut bar = self.bars.remove(index);
        bar.view.release_textures(&self.gpu);
        if let Some(mut edge) = bar.edge.take()
            && let Some(target) = edge.target.take()
        {
            self.gpu.destroy_target(target);
        }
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
        let now = Instant::now();
        self.model.look = self.look.look(now);
        let look_moving = self.look.animating(now);
        // Opaque only once the solid color has fully faded in.
        let opaque = self.model.appearance.reduce_transparency && !look_moving;
        if opaque != bar.opaque {
            bar.opaque = opaque;
            set_opaque_region(&self.compositor, bar, opaque);
        }
        let scale = bar.scale();
        let logical = (bar.width as i32, BAR_HEIGHT as i32);
        let viewport = bar.viewport.clone();
        // Auto-hide: give up the reserved space for a maximized window, and slide off the top.
        let exclusive = bar.autohide.exclusive();
        let mut moved = false;
        if exclusive != bar.exclusive {
            moved = true;
            bar.exclusive = exclusive;
            bar.layer
                .set_exclusive_zone(if exclusive { BAR_HEIGHT as i32 } else { 0 });
        }
        let margin = -(bar.autohide.amount(now) * f64::from(BAR_HEIGHT)).round() as i32;
        if margin != bar.margin {
            moved = true;
            bar.margin = margin;
            bar.layer.set_margin(margin, 0, 0, 0);
        }
        let sliding = bar.autohide.animating(now);
        bar.slide_settled = !sliding;
        // The new zone and margin only reach niri with a commit, and an unchanged frame isn't
        // presented: draw this one in full so it is.
        if moved || sliding {
            bar.view.invalidate();
        }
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
                if animating || look_moving {
                    surface.frame(&qh, FrameCallbackData(surface.clone()));
                    wants_frame = true;
                }
            },
        );
        bar.frame_pending = wants_frame;
        if let Err(err) = result {
            log::error!("can't draw the bar: {err:#}");
        }
        if sliding {
            self.slide_soon();
        }
    }

    /// Draws the next step of every auto-hide slide in about a frame's time. A timer, not frame
    /// callbacks: niri sends none to a surface that is off screen, so a hidden bar could
    /// never start sliding back. It runs only while something slides.
    fn slide_soon(&mut self) {
        if self.slide_timer.is_some() {
            return;
        }
        let timer = Timer::from_duration(SLIDE_FRAME);
        match self.handle.insert_source(timer, |_, _, app: &mut App| {
            app.slide_timer = None;
            let now = Instant::now();
            for i in 0..app.bars.len() {
                let s = &mut app.bars[i];
                if s.autohide.animating(now) || !s.slide_settled {
                    s.frame_pending = false;
                    s.dirty = true;
                    app.draw(i);
                }
            }
            TimeoutAction::Drop
        }) {
            Ok(token) => self.slide_timer = Some(token),
            Err(err) => log::error!("can't set the slide timer: {err}"),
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

    /// Opens a status menu under its icon. `serial` is the button press's, for the popup grab
    /// (the compositor closes the menu on a click elsewhere).
    fn open_menu(&mut self, index: usize, kind: MenuKind, serial: u32) {
        self.close_menu();
        let Some(seat) = self.seat.clone() else {
            return;
        };
        let bar = &mut self.bars[index];
        let Some(anchor) = bar.view.anchor(kind) else {
            return;
        };
        let scale = bar.scale();
        let left = (f64::from(anchor.x) / scale).round() as i32;
        let right = (f64::from(anchor.x + anchor.w) / scale).round() as i32;
        let anchor = (left, (right - left).max(1));

        if kind == MenuKind::Network {
            system::want_details(&self.sender, true);
        }
        let view = MenuView::new(kind);
        let size = view.size(&self.model);
        let positioner = match positioner(&self.xdg_shell, size, anchor) {
            Ok(positioner) => positioner,
            Err(err) => {
                log::error!("can't open the menu: {err:#}");
                return;
            }
        };

        // The menu takes the keyboard while it's open (Esc, typing a Wi-Fi password).
        bar.layer
            .set_keyboard_interactivity(KeyboardInteractivity::OnDemand);
        bar.layer.commit();

        let surface = self.compositor.create_surface(&self.qh);
        let popup = match Popup::from_surface(None, &positioner, &self.qh, surface, &self.xdg_shell)
        {
            Ok(popup) => popup,
            Err(err) => {
                log::error!("can't open the menu: {err}");
                return;
            }
        };
        bar.layer.get_popup(popup.xdg_popup());
        popup.xdg_popup().grab(&seat, serial);
        let viewport = self
            .viewporter
            .as_ref()
            .map(|v| v.get_viewport(popup.wl_surface(), &self.qh, Ignore));
        popup.wl_surface().commit();

        bar.view.open = Some(kind);
        bar.dirty = true;
        bar.autohide.set_held(true, Instant::now());
        self.menu = Some(OpenMenu {
            output: bar.output.clone(),
            popup,
            viewport,
            target: None,
            view,
            size,
            anchor,
            scale120: bar.scale120,
            configured: false,
            frame_pending: false,
            dirty: true,
            reposition_token: 0,
        });
        self.draw(index);
    }

    fn close_menu(&mut self) {
        let Some(mut menu) = self.menu.take() else {
            return;
        };
        menu.view.release_textures(&self.gpu);
        if let Some(target) = menu.target.take() {
            self.gpu.destroy_target(target);
        }
        if let Some(viewport) = menu.viewport.take() {
            viewport.destroy();
        }
        if menu.view.kind == MenuKind::Network {
            system::want_details(&self.sender, false);
        }
        // Dropping the popup destroys it and its surface.
        drop(menu);
        if let Some(i) = self.bars.iter().position(|b| b.view.open.is_some()) {
            let bar = &mut self.bars[i];
            bar.layer
                .set_keyboard_interactivity(KeyboardInteractivity::None);
            bar.layer.commit();
            bar.view.open = None;
            bar.dirty = true;
            bar.autohide.set_held(false, Instant::now());
            self.draw(i);
            self.schedule_hide();
        }
    }

    /// The model or the menu's state changed: resize the menu if its rows did, and redraw.
    fn update_menu(&mut self) {
        let Some(menu) = &mut self.menu else {
            return;
        };
        let size = menu.view.size(&self.model);
        if size != menu.size {
            menu.size = size;
            match positioner(&self.xdg_shell, size, menu.anchor) {
                Ok(positioner) => {
                    menu.reposition_token += 1;
                    menu.popup.reposition(&positioner, menu.reposition_token);
                }
                Err(err) => log::warn!("can't resize the menu: {err:#}"),
            }
            // Drawn at the new size once the compositor configures it.
            return;
        }
        menu.dirty = true;
        self.draw_menu();
    }

    fn draw_menu(&mut self) {
        let Some(menu) = &mut self.menu else {
            return;
        };
        if !menu.configured || menu.frame_pending || !menu.dirty {
            return;
        }
        // The height eases when rows come and go: the surface and its geometry (which the
        // compositor's blur follows) grow or shrink a little every frame.
        let reduce_motion = self.model.appearance.reduce_motion;
        let logical_height = menu
            .view
            .height(menu.size.1, reduce_motion, Instant::now())
            .round()
            .max(1.) as u32;
        let (width, height) = (menu.physical(menu.size.0), menu.physical(logical_height));
        if width <= 0 || height <= 0 {
            return;
        }
        let surface = menu.popup.wl_surface().clone();
        match &mut menu.target {
            Some(target) => self.gpu.resize(target, width, height),
            None => match self.gpu.create_target(&surface, width, height) {
                Ok(target) => menu.target = Some(target),
                Err(err) => {
                    log::error!("can't draw the menu: {err:#}");
                    return;
                }
            },
        }
        menu.dirty = false;
        self.model.look = self.look.look(Instant::now());
        let look_moving = self.look.animating(Instant::now());
        let scale = menu.scale();
        let logical = (menu.size.0 as i32, logical_height as i32);
        let viewport = menu.viewport.clone();
        let xdg_surface = menu.popup.xdg_surface().clone();
        let qh = self.qh.clone();
        let mut wants_frame = false;
        let target = menu.target.as_ref().expect("created above");
        let result = menu
            .view
            .render(&self.gpu, target, &self.model, scale, |animating| {
                match &viewport {
                    Some(viewport) => viewport.set_destination(logical.0, logical.1),
                    None => surface.set_buffer_scale((scale.round() as i32).max(1)),
                }
                xdg_surface.set_window_geometry(0, 0, logical.0, logical.1);
                if animating || look_moving {
                    surface.frame(&qh, FrameCallbackData(surface.clone()));
                    wants_frame = true;
                }
            });
        menu.frame_pending = wants_frame;
        if let Err(err) = result {
            log::error!("can't draw the menu: {err:#}");
        }
    }

    fn perform(&mut self, action: Action) {
        match action {
            Action::SetWifi(on) => system::run(&self.sender, system::Command::SetWifi(on)),
            Action::Join { ssid, password } => {
                system::run(&self.sender, system::Command::Join { ssid, password })
            }
            Action::SetVolume(volume) => self.sound.send(sound::Command::SetVolume(volume)),
            Action::ToggleMute => self.sound.send(sound::Command::ToggleMute),
            Action::SetOutput(name) => self.sound.send(sound::Command::SetOutput(name)),
            Action::Close => self.close_menu(),
        }
    }

    fn menu_pointer_event(&mut self, event: &PointerEvent) {
        let Some(menu) = &mut self.menu else {
            return;
        };
        let scale = menu.scale();
        let (x, y) = (event.position.0 * scale, event.position.1 * scale);
        let (redraw, action) = match event.kind {
            PointerEventKind::Enter { .. } => {
                if let Some(pointer) = &self.pointer {
                    let _ = pointer.set_cursor(&self.conn, CursorIcon::Default);
                }
                menu.view.pointer_at(x, y)
            }
            PointerEventKind::Motion { .. } => menu.view.pointer_at(x, y),
            PointerEventKind::Leave { .. } => (menu.view.pointer_left(), None),
            PointerEventKind::Press {
                button: BTN_LEFT, ..
            } => menu.view.press(x, y),
            PointerEventKind::Release {
                button: BTN_LEFT, ..
            } => menu.view.release(),
            _ => (false, None),
        };
        if let Some(action) = action {
            self.perform(action);
        }
        if redraw {
            self.update_menu();
        }
    }

    fn pointer_event(&mut self, event: &PointerEvent) {
        if self
            .menu
            .as_ref()
            .is_some_and(|m| m.popup.wl_surface() == &event.surface)
        {
            self.menu_pointer_event(event);
            return;
        }
        if let Some(index) = self.bars.iter().position(|b| {
            b.edge
                .as_ref()
                .is_some_and(|e| e.layer.wl_surface() == &event.surface)
        }) {
            match event.kind {
                PointerEventKind::Enter { .. } => self.set_inside(index, true),
                PointerEventKind::Leave { .. } => {
                    // Onto the bar itself counts as still inside; its Enter follows.
                    if self.pointer_surface.is_none() {
                        self.set_inside(index, false);
                    }
                }
                _ => {}
            }
            return;
        }
        let Some(index) = self.bar_index(&event.surface) else {
            return;
        };
        match event.kind {
            PointerEventKind::Enter { .. } => self.set_inside(index, true),
            PointerEventKind::Leave { .. } => self.set_inside(index, false),
            _ => {}
        }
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
                button: BTN_LEFT,
                serial,
                ..
            } => match bar.view.press() {
                Some(BarTarget::Menu(kind)) => {
                    bar.view.cancel_press();
                    let same = self.menu.as_ref().is_some_and(|m| {
                        m.view.kind == kind && m.output == self.bars[index].output
                    });
                    if same {
                        self.close_menu();
                    } else {
                        self.open_menu(index, kind, serial);
                    }
                    return;
                }
                Some(_) => true,
                None => false,
            },
            PointerEventKind::Release {
                button: BTN_LEFT, ..
            } => {
                let (redraw, clicked) = bar.view.release();
                if let Some(workspace) = clicked {
                    niri::focus_workspace(workspace);
                }
                redraw
            }
            PointerEventKind::Axis { vertical, .. } => {
                // Scrolling on the sound icon changes the volume: 5% a wheel notch.
                if bar.view.target_at(x, y) == Some(BarTarget::Menu(MenuKind::Sound))
                    && vertical.absolute != 0.
                {
                    let step = -vertical.absolute / 10. * 0.05;
                    self.sound.send(sound::Command::Step(step.clamp(-0.2, 0.2)));
                }
                false
            }
            _ => false,
        };
        if redraw {
            bar.dirty = true;
            self.draw(index);
        }
    }
}

/// Places a menu under its icon: its right edge at the icon's, `MENU_GAP` below the bar,
/// kept on screen.
fn positioner(
    xdg_shell: &WmBase,
    size: (u32, u32),
    (x, width): (i32, i32),
) -> anyhow::Result<XdgPositioner> {
    let positioner = XdgPositioner::new(xdg_shell)?;
    positioner.set_size(size.0 as i32, size.1 as i32);
    positioner.set_anchor_rect(x, 0, width, BAR_HEIGHT as i32);
    positioner.set_anchor(xdg_positioner::Anchor::BottomRight);
    positioner.set_gravity(xdg_positioner::Gravity::BottomLeft);
    positioner.set_offset(0, MENU_GAP as i32);
    positioner.set_constraint_adjustment(
        xdg_positioner::ConstraintAdjustment::SlideX | xdg_positioner::ConstraintAdjustment::SlideY,
    );
    Ok(positioner)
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
        if let Some(menu) = &mut self.menu
            && menu.popup.wl_surface() == surface
        {
            menu.frame_pending = false;
            if menu.view.animating() || self.look.animating(Instant::now()) {
                menu.dirty = true;
            }
            self.draw_menu();
            return;
        }
        if let Some(i) = self.bar_index(surface) {
            let bar = &mut self.bars[i];
            bar.frame_pending = false;
            let now = Instant::now();
            if bar.view.animating() || self.look.animating(now) || bar.autohide.animating(now) {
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
        } else if let Some(bar) = self
            .bars
            .iter_mut()
            .find(|b| b.edge.as_ref().is_some_and(|e| &e.layer == layer))
            && let Some(mut edge) = bar.edge.take()
            && let Some(target) = edge.target.take()
        {
            self.gpu.destroy_target(target);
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
        if let Some(i) = self
            .bars
            .iter()
            .position(|b| b.edge.as_ref().is_some_and(|e| &e.layer == layer))
        {
            if let Some(edge) = &mut self.bars[i].edge {
                edge.width = configure.new_size.0;
            }
            self.draw_edge(i);
            return;
        }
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
            set_opaque_region(&self.compositor, bar, bar.opaque);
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

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, seat: wl_seat::WlSeat) {
        self.seat.get_or_insert(seat);
    }

    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        self.seat.get_or_insert(seat.clone());
        if capability == Capability::Keyboard && self.keyboard.is_none() {
            match self.seat_state.get_keyboard(qh, &seat, None) {
                Ok(keyboard) => self.keyboard = Some(keyboard),
                Err(err) => log::warn!("no keyboard: {err}"),
            }
        }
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
        if capability == Capability::Keyboard
            && let Some(keyboard) = self.keyboard.take()
        {
            keyboard.release();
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

impl KeyboardHandler for App {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: &wl_surface::WlSurface,
        _: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
    }

    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: &wl_surface::WlSurface,
        _: u32,
    ) {
    }

    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        let Some(menu) = &mut self.menu else {
            return;
        };
        let key = match event.keysym {
            Keysym::Escape => menu::Key::Escape,
            Keysym::Return | Keysym::KP_Enter => menu::Key::Enter,
            Keysym::BackSpace => menu::Key::Backspace,
            _ => match event.utf8 {
                Some(text) if !text.is_empty() => menu::Key::Text(text),
                _ => return,
            },
        };
        let (redraw, action) = menu.view.key(key);
        if let Some(action) = action {
            self.perform(action);
        }
        if redraw {
            self.update_menu();
        }
    }

    fn repeat_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        _: KeyEvent,
    ) {
    }

    fn release_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        _: KeyEvent,
    ) {
    }

    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        _: Modifiers,
        _: RawModifiers,
        _: u32,
    ) {
    }
}

impl PopupHandler for App {
    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        popup: &Popup,
        config: PopupConfigure,
    ) {
        let Some(menu) = &mut self.menu else {
            return;
        };
        if &menu.popup != popup {
            return;
        }
        if config.width > 0 && config.height > 0 {
            menu.size = (config.width as u32, config.height as u32);
        }
        menu.configured = true;
        menu.dirty = true;
        // A configure needs a new frame even if one is pending.
        menu.frame_pending = false;
        self.draw_menu();
    }

    fn done(&mut self, _: &Connection, _: &QueueHandle<Self>, popup: &Popup) {
        if self.menu.as_ref().is_some_and(|m| &m.popup == popup) {
            self.close_menu();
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

/// xdg-shell, for the menus' popups (the bar has no windows).
pub struct WmBase(xdg_wm_base::XdgWmBase);

impl<const V: u32> ProvidesBoundGlobal<xdg_wm_base::XdgWmBase, V> for WmBase {
    fn bound_global(&self) -> Result<xdg_wm_base::XdgWmBase, GlobalError> {
        Ok(self.0.clone())
    }
}

impl Dispatch2<xdg_wm_base::XdgWmBase, App> for Ignore {
    fn event(
        &self,
        _: &mut App,
        wm_base: &xdg_wm_base::XdgWmBase,
        event: xdg_wm_base::Event,
        _: &Connection,
        _: &QueueHandle<App>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            wm_base.pong(serial);
        }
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
