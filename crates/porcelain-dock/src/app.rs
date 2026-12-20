//! The Wayland side: one layer-shell surface per output along the bottom, input, frame pacing,
//! and sliding away from maximized windows.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use calloop::timer::{TimeoutAction, Timer};
use calloop::{LoopHandle, RegistrationToken};
use porcelain_ui::autohide::AutoHide;
use porcelain_ui::render::{Gpu, Target};
use porcelain_ui::theme::{
    Appearance, DOCK_HEIGHT, DOCK_MARGIN, DOCK_SIDE_MARGIN, Look, LookMotion,
};
use porcelain_ui::{config, niri, settings};
use smithay_client_toolkit::compositor::{CompositorHandler, CompositorState, FrameCallbackData};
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

use crate::apps::{self, App as DesktopApp};
use crate::dock::{self, DockView, Model, Target as DockTarget, tile_id};

/// The layer-shell namespace; niri's layer-rule matches it to blur behind the dock.
pub const NAMESPACE: &str = "porcelain-dock";
/// The invisible strip at the bottom edge that brings a hidden dock back.
/// How often a slide is drawn: about once a frame at 60 Hz.
const SLIDE_FRAME: Duration = Duration::from_millis(16);

pub const EDGE_NAMESPACE: &str = "porcelain-dock-edge";

/// The app search the launcher button and the search field open.
const APP_SEARCH: &str = "fuzzel";

struct Edge {
    layer: LayerSurface,
    target: Option<Target>,
    width: u32,
}

struct Dock {
    output: wl_output::WlOutput,
    output_name: Option<String>,
    layer: LayerSurface,
    viewport: Option<WpViewport>,
    fractional: Option<WpFractionalScaleV1>,
    /// Logical width from the compositor; 0 until the first configure.
    width: u32,
    scale120: u32,
    target: Option<Target>,
    view: DockView,
    frame_pending: bool,
    dirty: bool,
    autohide: AutoHide,
    edge: Option<Edge>,
    exclusive: bool,
    /// The last frame showed the slide's end (or no slide).
    slide_settled: bool,
    margin: i32,
}

impl Dock {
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
    shm: Shm,
    fractional_manager: Option<WpFractionalScaleManagerV1>,
    viewporter: Option<WpViewporter>,
    conn: Connection,
    qh: QueueHandle<Self>,
    gpu: Gpu,
    docks: Vec<Dock>,
    pointer: Option<ThemedPointer>,
    handle: LoopHandle<'static, App>,
    hide_timer: Option<RegistrationToken>,
    /// Drives auto-hide slides; frame callbacks stop once a surface is off screen.
    slide_timer: Option<RegistrationToken>,
    appearance: Appearance,
    look: LookMotion,
    niri: niri::State,
    pinned: Vec<String>,
    apps: HashMap<String, DesktopApp>,
    /// App ids no installed app owns (so a rescan doesn't repeat for them).
    unknown: HashSet<String>,
    model: Model,
    pub exit: bool,
}

/// The logo for the launcher button: installed with the shell, or from the source tree.
fn logo_path() -> PathBuf {
    let installed = PathBuf::from("/usr/share/porcelain-shell/logo.png");
    if installed.is_file() {
        installed
    } else {
        PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../data/logo.png"))
    }
}

impl App {
    pub fn new(
        globals: &GlobalList,
        qh: &QueueHandle<Self>,
        conn: Connection,
        handle: LoopHandle<'static, App>,
    ) -> anyhow::Result<Self> {
        let compositor = CompositorState::bind(globals, qh)?;
        let layer_shell = LayerShell::bind(globals, qh)?;
        let shm = Shm::bind(globals, qh)?;
        let fractional_manager = globals.bind(qh, 1..=1, Ignore).ok();
        let viewporter = globals.bind(qh, 1..=1, Ignore).ok();
        let gpu = Gpu::new(&conn)?;
        let appearance = settings::load();
        let pinned = load_pinned();
        let apps = apps::load_all();
        let mut app = Self {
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
            docks: Vec::new(),
            pointer: None,
            handle,
            hide_timer: None,
            slide_timer: None,
            appearance,
            look: LookMotion::new(appearance),
            niri: niri::State::default(),
            pinned,
            apps,
            unknown: HashSet::new(),
            model: Model {
                look: Look::of(appearance),
                logo: logo_path(),
                ..Model::default()
            },
            exit: false,
        };
        app.rebuild();
        Ok(app)
    }

    /// Rebuilds the tiles; redraws if they changed.
    fn rebuild(&mut self) {
        let tiles = dock::tiles(&self.pinned, &self.apps, &self.niri.windows);
        if tiles != self.model.tiles {
            self.model.tiles = tiles;
            self.redraw_all();
        }
    }

    /// niri's layout changed.
    pub fn set_niri(&mut self, state: niri::State) {
        // A new app may have been installed since the last scan.
        let rescan = state
            .windows
            .iter()
            .filter_map(|w| w.app_id.as_deref())
            .any(|id| !self.unknown.contains(id) && !self.apps.values().any(|a| a.owns(id)));
        if rescan {
            self.apps = apps::load_all();
            for id in state.windows.iter().filter_map(|w| w.app_id.as_deref()) {
                if !self.apps.values().any(|a| a.owns(id)) {
                    self.unknown.insert(id.to_owned());
                }
            }
        }
        self.niri = state;
        self.rebuild();

        let now = Instant::now();
        for i in 0..self.docks.len() {
            let maximized = self.niri.maximized_on(self.docks[i].output_name.as_deref());
            if self.docks[i].autohide.set_maximized(maximized, now) {
                self.update_edge(i);
                self.docks[i].dirty = true;
                self.draw(i);
            }
        }
        self.schedule_hide();
        self.slide_soon();
    }

    /// The settings file changed: the pinned apps may have.
    pub fn reload_config(&mut self) {
        let pinned = load_pinned();
        if pinned != self.pinned {
            self.pinned = pinned;
            self.apps = apps::load_all();
            self.unknown.clear();
            self.rebuild();
        }
    }

    /// niri's config may have changed: dark mode, Reduce transparency, Reduce motion.
    pub fn reload_appearance(&mut self) {
        let appearance = settings::load();
        if appearance != self.appearance {
            self.appearance = appearance;
            self.look.set(appearance, Instant::now());
            for dock in &mut self.docks {
                dock.view.invalidate();
                dock.autohide.set_reduce_motion(appearance.reduce_motion);
            }
            self.redraw_all();
        }
    }

    fn redraw_all(&mut self) {
        for i in 0..self.docks.len() {
            self.docks[i].dirty = true;
            self.draw(i);
        }
    }

    fn dock_index(&self, surface: &wl_surface::WlSurface) -> Option<usize> {
        self.docks
            .iter()
            .position(|d| d.layer.wl_surface() == surface)
    }

    fn create_dock(&mut self, qh: &QueueHandle<Self>, output: wl_output::WlOutput) {
        let surface = self.compositor.create_surface(qh);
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
        layer.set_anchor(Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
        layer.set_size(0, DOCK_HEIGHT);
        layer.set_margin(
            0,
            DOCK_SIDE_MARGIN as i32,
            DOCK_MARGIN as i32,
            DOCK_SIDE_MARGIN as i32,
        );
        layer.set_exclusive_zone(DOCK_HEIGHT as i32);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        layer.commit();

        let info = self.output_state.info(&output);
        let output_name = info.as_ref().and_then(|i| i.name.clone());
        let scale120 = info.map_or(1, |i| i.scale_factor.max(1)) as u32 * 120;
        log::info!("dock on output {output_name:?}");
        let mut autohide = AutoHide::default();
        autohide.set_reduce_motion(self.appearance.reduce_motion);
        autohide.set_maximized(
            self.niri.maximized_on(output_name.as_deref()),
            Instant::now(),
        );
        self.docks.push(Dock {
            output,
            output_name,
            layer,
            viewport,
            fractional,
            width: 0,
            scale120,
            target: None,
            view: DockView::default(),
            frame_pending: false,
            dirty: true,
            autohide,
            edge: None,
            exclusive: true,
            slide_settled: true,
            margin: DOCK_MARGIN as i32,
        });
        let index = self.docks.len() - 1;
        self.update_edge(index);
    }

    fn remove_dock(&mut self, index: usize) {
        let mut dock = self.docks.remove(index);
        dock.view.release_textures(&self.gpu);
        if let Some(target) = dock.target.take() {
            self.gpu.destroy_target(target);
        }
        if let Some(mut edge) = dock.edge.take()
            && let Some(target) = edge.target.take()
        {
            self.gpu.destroy_target(target);
        }
        if let Some(f) = dock.fractional.take() {
            f.destroy();
        }
        if let Some(v) = dock.viewport.take() {
            v.destroy();
        }
    }

    fn update_edge(&mut self, index: usize) {
        let wants = self.docks[index].autohide.wants_edge();
        let dock = &mut self.docks[index];
        match (wants, dock.edge.is_some()) {
            (true, false) => {
                let surface = self.compositor.create_surface(&self.qh);
                let layer = self.layer_shell.create_layer_surface(
                    &self.qh,
                    surface,
                    Layer::Top,
                    Some(EDGE_NAMESPACE),
                    Some(&dock.output),
                );
                layer.set_anchor(Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
                layer.set_size(0, 1);
                layer.set_exclusive_zone(-1);
                layer.set_keyboard_interactivity(KeyboardInteractivity::None);
                layer.commit();
                dock.edge = Some(Edge {
                    layer,
                    target: None,
                    width: 0,
                });
            }
            (false, true) => {
                if let Some(mut edge) = dock.edge.take()
                    && let Some(target) = edge.target.take()
                {
                    self.gpu.destroy_target(target);
                }
            }
            _ => {}
        }
    }

    /// One fully transparent row of pixels, there only to catch the mouse.
    fn draw_edge(&mut self, index: usize) {
        let Some(edge) = &mut self.docks[index].edge else {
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
                    log::error!("can't draw the dock's edge: {err:#}");
                    return;
                }
            },
        }
        let target = edge.target.as_ref().expect("created above");
        if let Err(err) = self.gpu.present(target, [0.; 4], &[], &[]) {
            log::error!("can't draw the dock's edge: {err:#}");
        }
    }

    fn set_inside(&mut self, index: usize, inside: bool) {
        self.docks[index]
            .autohide
            .set_inside(inside, Instant::now());
        self.docks[index].dirty = true;
        self.draw(index);
        self.schedule_hide();
        self.slide_soon();
    }

    fn schedule_hide(&mut self) {
        if let Some(token) = self.hide_timer.take() {
            self.handle.remove(token);
        }
        let Some(deadline) = self
            .docks
            .iter()
            .filter_map(|d| d.autohide.deadline())
            .min()
        else {
            return;
        };
        match self
            .handle
            .insert_source(Timer::from_deadline(deadline), |_, _, app: &mut App| {
                app.hide_timer = None;
                let now = Instant::now();
                for i in 0..app.docks.len() {
                    if app.docks[i].autohide.tick(now) {
                        app.docks[i].dirty = true;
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

    /// Draws a dock now, unless a frame is pending (then its frame callback draws it).
    fn draw(&mut self, index: usize) {
        let dock = &mut self.docks[index];
        if dock.width == 0 || dock.frame_pending || !dock.dirty {
            return;
        }
        let (width, height) = (dock.physical(dock.width), dock.physical(DOCK_HEIGHT));
        if width <= 0 || height <= 0 {
            return;
        }
        let surface = dock.layer.wl_surface().clone();
        match &mut dock.target {
            Some(target) => self.gpu.resize(target, width, height),
            None => match self.gpu.create_target(&surface, width, height) {
                Ok(target) => dock.target = Some(target),
                Err(err) => {
                    log::error!("can't draw the dock: {err:#}");
                    return;
                }
            },
        }
        dock.dirty = false;
        let now = Instant::now();
        self.model.look = self.look.look(now);
        let look_moving = self.look.animating(now);

        // Auto-hide: give up the reserved space for a maximized window, and slide off the
        // bottom edge.
        let exclusive = dock.autohide.exclusive();
        let mut moved = false;
        if exclusive != dock.exclusive {
            moved = true;
            dock.exclusive = exclusive;
            dock.layer
                .set_exclusive_zone(if exclusive { DOCK_HEIGHT as i32 } else { 0 });
        }
        let travel = f64::from(DOCK_HEIGHT + DOCK_MARGIN);
        let margin = DOCK_MARGIN as i32 - (dock.autohide.amount(now) * travel).round() as i32;
        if margin != dock.margin {
            moved = true;
            dock.margin = margin;
            dock.layer
                .set_margin(0, DOCK_SIDE_MARGIN as i32, margin, DOCK_SIDE_MARGIN as i32);
        }
        let sliding = dock.autohide.animating(now);
        dock.slide_settled = !sliding;
        // The new zone and margin only reach niri with a commit, and an unchanged frame isn't
        // presented: draw this one in full so it is.
        if moved || sliding {
            dock.view.invalidate();
        }

        let scale = dock.scale();
        let logical = (dock.width as i32, DOCK_HEIGHT as i32);
        let viewport = dock.viewport.clone();
        let qh = self.qh.clone();
        let mut wants_frame = false;
        let target = dock.target.as_ref().expect("created above");
        let result = dock
            .view
            .render(&self.gpu, target, &self.model, scale, |animating| {
                match &viewport {
                    Some(viewport) => viewport.set_destination(logical.0, logical.1),
                    None => surface.set_buffer_scale((scale.round() as i32).max(1)),
                }
                if animating || look_moving {
                    surface.frame(&qh, FrameCallbackData(surface.clone()));
                    wants_frame = true;
                }
            });
        dock.frame_pending = wants_frame;
        if let Err(err) = result {
            log::error!("can't draw the dock: {err:#}");
        }
        if sliding {
            self.slide_soon();
        }
    }

    /// Draws the next step of every auto-hide slide in about a frame's time. A timer, not frame
    /// callbacks: niri sends none to a surface that is off screen, so a hidden dock could
    /// never start sliding back. It runs only while something slides.
    fn slide_soon(&mut self) {
        if self.slide_timer.is_some() {
            return;
        }
        let timer = Timer::from_duration(SLIDE_FRAME);
        match self.handle.insert_source(timer, |_, _, app: &mut App| {
            app.slide_timer = None;
            let now = Instant::now();
            for i in 0..app.docks.len() {
                let d = &mut app.docks[i];
                if d.autohide.animating(now) || !d.slide_settled {
                    d.frame_pending = false;
                    d.dirty = true;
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
            .docks
            .iter()
            .position(|d| &d.layer.wl_surface().id() == surface)
            && self.docks[i].scale120 != scale120
        {
            self.docks[i].scale120 = scale120;
            self.docks[i].view.invalidate();
            self.docks[i].dirty = true;
            self.draw(i);
        }
    }

    /// A click on the launcher, the search field or a tile.
    fn clicked(&mut self, index: usize, target: DockTarget) {
        match target {
            DockTarget::Launcher | DockTarget::Search => {
                niri::spawn_command(vec![APP_SEARCH.to_owned()]);
            }
            DockTarget::Tile(id) => {
                let Some(tile) = self.model.tiles.iter().find(|t| tile_id(&t.key) == id) else {
                    return;
                };
                if tile.windows.is_empty() {
                    if tile.exec.is_empty() {
                        return;
                    }
                    niri::spawn_command(tile.exec.clone());
                    self.docks[index].view.pulse(target);
                    self.docks[index].dirty = true;
                    self.draw(index);
                    return;
                }
                // The app's focused window cycles to its next one; otherwise its first.
                let focused = tile.windows.iter().position(|w| {
                    self.niri
                        .windows
                        .iter()
                        .any(|nw| nw.id == *w && nw.is_focused)
                });
                let next = match focused {
                    Some(i) => tile.windows[(i + 1) % tile.windows.len()],
                    None => tile.windows[0],
                };
                niri::focus_window(next);
            }
        }
    }

    fn pointer_event(&mut self, event: &PointerEvent) {
        if let Some(index) = self.docks.iter().position(|d| {
            d.edge
                .as_ref()
                .is_some_and(|e| e.layer.wl_surface() == &event.surface)
        }) {
            match event.kind {
                PointerEventKind::Enter { .. } => self.set_inside(index, true),
                PointerEventKind::Leave { .. } => self.set_inside(index, false),
                _ => {}
            }
            return;
        }
        let Some(index) = self.dock_index(&event.surface) else {
            return;
        };
        let scale = self.docks[index].scale();
        let (x, y) = (event.position.0 * scale, event.position.1 * scale);
        let redraw = match event.kind {
            PointerEventKind::Enter { .. } => {
                if let Some(pointer) = &self.pointer {
                    let _ = pointer.set_cursor(&self.conn, CursorIcon::Default);
                }
                self.set_inside(index, true);
                self.docks[index].view.pointer_at(x, y)
            }
            PointerEventKind::Motion { .. } => self.docks[index].view.pointer_at(x, y),
            PointerEventKind::Leave { .. } => {
                self.set_inside(index, false);
                self.docks[index].view.pointer_left()
            }
            PointerEventKind::Press {
                button: BTN_LEFT, ..
            } => self.docks[index].view.press(),
            PointerEventKind::Release {
                button: BTN_LEFT, ..
            } => {
                let (redraw, clicked) = self.docks[index].view.release();
                if let Some(target) = clicked {
                    self.clicked(index, target);
                }
                redraw
            }
            _ => false,
        };
        if redraw {
            self.docks[index].dirty = true;
            self.draw(index);
        }
    }
}

fn load_pinned() -> Vec<String> {
    match config::load() {
        Ok(settings) => settings.dock.pinned,
        Err(err) => {
            log::warn!("{err:#}");
            config::Settings::default().dock.pinned
        }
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
        if let Some(i) = self.dock_index(surface)
            && self.docks[i].fractional.is_none()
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
        if let Some(i) = self.dock_index(surface) {
            let dock = &mut self.docks[i];
            dock.frame_pending = false;
            let now = Instant::now();
            if dock.view.animating() || self.look.animating(now) || dock.autohide.animating(now) {
                dock.dirty = true;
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
        self.create_dock(qh, output);
    }

    fn update_output(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        let name = self.output_state.info(&output).and_then(|i| i.name);
        if let Some(i) = self.docks.iter().position(|d| d.output == output)
            && self.docks[i].output_name != name
        {
            self.docks[i].output_name = name;
        }
    }

    fn output_destroyed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        if let Some(i) = self.docks.iter().position(|d| d.output == output) {
            self.remove_dock(i);
        }
    }
}

impl LayerShellHandler for App {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        if let Some(i) = self.docks.iter().position(|d| &d.layer == layer) {
            self.remove_dock(i);
        } else if let Some(dock) = self
            .docks
            .iter_mut()
            .find(|d| d.edge.as_ref().is_some_and(|e| &e.layer == layer))
            && let Some(mut edge) = dock.edge.take()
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
            .docks
            .iter()
            .position(|d| d.edge.as_ref().is_some_and(|e| &e.layer == layer))
        {
            if let Some(edge) = &mut self.docks[i].edge {
                edge.width = configure.new_size.0;
            }
            self.draw_edge(i);
            return;
        }
        let Some(i) = self.docks.iter().position(|d| &d.layer == layer) else {
            return;
        };
        let dock = &mut self.docks[i];
        let width = configure.new_size.0;
        if width == 0 {
            return;
        }
        if dock.width != width {
            dock.width = width;
            dock.view.invalidate();
        }
        dock.dirty = true;
        dock.frame_pending = false;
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
            let surface = self.compositor.create_surface(qh);
            match self.seat_state.get_pointer_with_theme::<Self, ()>(
                qh,
                &seat,
                self.shm.wl_shm(),
                surface,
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
        if capability == Capability::Pointer
            && let Some(pointer) = self.pointer.take()
        {
            pointer.pointer().release();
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

/// For the globals whose events the dock doesn't use.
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
