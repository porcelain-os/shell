//! The Wayland side: one layer-shell surface per output along the bottom, input, frame pacing,
//! and sliding away from maximized windows.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use calloop::timer::{TimeoutAction, Timer};
use calloop::{LoopHandle, RegistrationToken};
use porcelain_ui::autohide::AutoHide;
use porcelain_ui::canvas::Canvas;
use porcelain_ui::render::{Gpu, Target};
use porcelain_ui::theme::{
    Appearance, DOCK_HEIGHT, DOCK_MARGIN, Look, LookMotion, MENU_GAP, token,
};
use porcelain_ui::{config, niri};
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

use crate::apps::{self, App as DesktopApp};
use crate::dock::{
    self, DockView, LABEL_DELAY_MS, LABEL_GAP, LABEL_HEIGHT, Model, SEARCH_X, Target as DockTarget,
    tile_id,
};
use crate::search::{self, PANEL_WIDTH, Search};

/// The layer-shell namespace; niri's layer-rule matches it to blur behind the dock.
pub const NAMESPACE: &str = "porcelain-dock";
/// How often a slide is drawn: about once a frame at 60 Hz.
const SLIDE_FRAME: Duration = Duration::from_millis(16); // not a design value: frame pacing

/// The invisible strip at the bottom edge that brings a hidden dock back.
pub const EDGE_NAMESPACE: &str = "porcelain-dock-edge";

/// Open search: the results panel, an xdg_popup of one dock's layer surface, above its field.
struct OpenSearch {
    /// The dock it belongs to, by output.
    output: wl_output::WlOutput,
    /// Created once the dock has the keyboard (with that serial, for the grab).
    popup: Option<Popup>,
    viewport: Option<WpViewport>,
    target: Option<Target>,
    view: Search,
    /// Logical size, as last requested.
    size: (u32, u32),
    scale120: u32,
    configured: bool,
    frame_pending: bool,
    dirty: bool,
    reposition_token: u32,
}

/// The name label over the icon the pointer rests on: an xdg_popup of the dock, with no input.
struct OpenLabel {
    tile: u64,
    name: String,
    popup: Popup,
    viewport: Option<WpViewport>,
    target: Option<Target>,
    canvas: Canvas,
    size: (u32, u32),
    scale120: u32,
    configured: bool,
}

/// The caret's blink: on and off this long, while search has the keyboard. It stops (solid)
/// after `CARET_BLINKS` changes without typing, so an idle field costs nothing.
const CARET_BLINK: Duration = Duration::from_millis(token::dock::CARET_BLINK_MS as u64);
const CARET_BLINKS: u32 = token::dock::CARET_BLINKS as u32;

impl OpenSearch {
    fn scale(&self) -> f64 {
        f64::from(self.scale120) / 120.
    }

    fn physical(&self, logical: u32) -> i32 {
        ((u64::from(logical) * u64::from(self.scale120) + 60) / 120) as i32
    }
}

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
    /// Logical width, as last asked of the compositor.
    width: u32,
    /// The compositor has configured it (it may be drawn).
    configured: bool,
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
    seat: Option<wl_seat::WlSeat>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    xdg_shell: WmBase,
    search: Option<OpenSearch>,
    /// The dock has the keyboard (search is open and focused): the caret blinks.
    search_focused: bool,
    caret_timer: Option<RegistrationToken>,
    caret_blinks: u32,
    label: Option<OpenLabel>,
    /// A label about to show: the dock and the tile, once the pointer has rested.
    label_pending: Option<(usize, u64)>,
    label_timer: Option<RegistrationToken>,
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
        let xdg_shell = WmBase(globals.bind(qh, 1..=6, Ignore)?);
        let gpu = Gpu::new(&conn)?;
        let appearance = config::appearance().unwrap_or_default();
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
            seat: None,
            keyboard: None,
            xdg_shell,
            search: None,
            search_focused: false,
            caret_timer: None,
            caret_blinks: 0,
            label: None,
            label_pending: None,
            label_timer: None,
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
                reduce_motion: appearance.reduce_motion,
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

    /// The settings file may have changed: dark mode, Reduce transparency, Reduce motion.
    pub fn reload_appearance(&mut self) {
        let Some(appearance) = config::appearance() else {
            return;
        };
        if appearance != self.appearance {
            self.appearance = appearance;
            self.look.set(appearance, Instant::now());
            self.model.reduce_motion = appearance.reduce_motion;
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
        // Centered at the bottom, as wide as what it holds (niri blurs the whole surface, so
        // the surface is the dock's own shape). `draw` keeps the width up to date.
        let mut view = DockView::default();
        let width = view.width(&self.model, Instant::now()).ceil() as u32;
        layer.set_anchor(Anchor::BOTTOM);
        layer.set_size(width, DOCK_HEIGHT);
        layer.set_margin(0, 0, DOCK_MARGIN as i32, 0);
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
            width,
            configured: false,
            scale120,
            target: None,
            view,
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
        if let Err(err) = self.gpu.present(target, [0.; 4], &[], None, &[]) {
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
        if !dock.configured || dock.frame_pending || !dock.dirty {
            return;
        }
        let now = Instant::now();
        self.model.look = self.look.look(now);
        // The dock hugs its contents: as icons grow in or narrow away, so does the surface.
        let mut moved = false;
        let want = dock.view.width(&self.model, now).ceil() as u32;
        if want != dock.width {
            moved = true;
            dock.width = want;
            dock.layer.set_size(want, DOCK_HEIGHT);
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
        let look_moving = self.look.animating(now);

        // Auto-hide: give up the reserved space for a maximized window, and slide off the
        // bottom edge.
        let exclusive = dock.autohide.exclusive();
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
            dock.layer.set_margin(0, 0, margin, 0);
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
            .render(&self.gpu, target, &self.model, scale, now, |animating| {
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
            // Opened on the press (see `pointer_event`).
            DockTarget::Launcher | DockTarget::Search => {}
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

    /// Super+D (`porcelain-dock --search`): opens search on the focused output's dock, or
    /// closes it.
    pub fn toggle_search(&mut self) {
        if self.search.is_some() {
            self.close_search();
            return;
        }
        let focused = self
            .niri
            .workspaces
            .iter()
            .find(|w| w.is_focused)
            .and_then(|w| w.output.clone());
        let index = self
            .docks
            .iter()
            .position(|d| d.output_name.is_some() && d.output_name == focused)
            .unwrap_or(0);
        if index < self.docks.len() {
            self.open_search(index, None);
        }
    }

    /// Opens search on a dock: the field takes the keyboard and the panel opens above it.
    /// `serial` is the click's, for the popup's grab (a click elsewhere then closes search);
    /// without one (the shortcut), the panel opens when the keyboard arrives, with its serial.
    fn open_search(&mut self, index: usize, serial: Option<u32>) {
        self.close_search();
        self.hide_label();
        let dock = &mut self.docks[index];
        dock.layer
            .set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
        dock.layer.commit();
        dock.autohide.set_held(true, Instant::now());
        let view = Search::new(&self.apps);
        let height = view.target_height() as u32;
        self.search = Some(OpenSearch {
            output: dock.output.clone(),
            popup: None,
            viewport: None,
            target: None,
            view,
            size: (PANEL_WIDTH as u32, height),
            scale120: dock.scale120,
            configured: false,
            frame_pending: false,
            dirty: true,
            reposition_token: 0,
        });
        self.model.query = Some(String::new());
        if let Some(serial) = serial {
            self.show_panel(index, serial);
        }
        self.docks[index].dirty = true;
        self.draw(index);
        self.slide_soon();
    }

    /// Creates the results panel's popup, grabbing with `serial`.
    fn show_panel(&mut self, index: usize, serial: u32) {
        let Some(seat) = self.seat.clone() else {
            return;
        };
        let Some(open) = &mut self.search else {
            return;
        };
        if open.popup.is_some() {
            return;
        }
        let positioner = match panel_positioner(&self.xdg_shell, open.size) {
            Ok(positioner) => positioner,
            Err(err) => {
                log::error!("can't open search: {err:#}");
                return;
            }
        };
        let surface = self.compositor.create_surface(&self.qh);
        let popup = match Popup::from_surface(None, &positioner, &self.qh, surface, &self.xdg_shell)
        {
            Ok(popup) => popup,
            Err(err) => {
                log::error!("can't open search: {err}");
                return;
            }
        };
        self.docks[index].layer.get_popup(popup.xdg_popup());
        popup.xdg_popup().grab(&seat, serial);
        open.viewport = self
            .viewporter
            .as_ref()
            .map(|v| v.get_viewport(popup.wl_surface(), &self.qh, Ignore));
        popup.wl_surface().commit();
        open.popup = Some(popup);
    }

    fn close_search(&mut self) {
        let Some(mut open) = self.search.take() else {
            return;
        };
        open.view.release_textures(&self.gpu);
        if let Some(target) = open.target.take() {
            self.gpu.destroy_target(target);
        }
        if let Some(viewport) = open.viewport.take() {
            viewport.destroy();
        }
        // Dropping the popup destroys it and its surface.
        drop(open.popup.take());
        self.model.query = None;
        self.search_focused = false;
        self.stop_caret();
        if let Some(i) = self.docks.iter().position(|d| d.output == open.output) {
            let dock = &mut self.docks[i];
            dock.layer
                .set_keyboard_interactivity(KeyboardInteractivity::None);
            dock.layer.commit();
            dock.autohide.set_held(false, Instant::now());
            dock.dirty = true;
            self.draw(i);
            self.schedule_hide();
            self.slide_soon();
        }
    }

    /// A key while search is open.
    fn search_key(&mut self, event: &KeyEvent) {
        let Some(open) = &mut self.search else {
            return;
        };
        let key = match event.keysym {
            Keysym::Escape => search::Key::Escape,
            Keysym::Return | Keysym::KP_Enter => search::Key::Enter,
            Keysym::BackSpace => search::Key::Backspace,
            Keysym::Up | Keysym::KP_Up => search::Key::Up,
            Keysym::Down | Keysym::KP_Down | Keysym::Tab => search::Key::Down,
            _ => match event.utf8.as_deref() {
                Some(text) if text.chars().any(|c| !c.is_control()) => {
                    search::Key::Text(text.chars().filter(|c| !c.is_control()).collect())
                }
                _ => return,
            },
        };
        let mut query = open.view.query().to_owned();
        match key {
            search::Key::Escape => return self.close_search(),
            search::Key::Enter => return self.launch_selected(),
            search::Key::Up => {
                if open.view.step(-1) {
                    open.dirty = true;
                    self.draw_search();
                }
                return;
            }
            search::Key::Down => {
                if open.view.step(1) {
                    open.dirty = true;
                    self.draw_search();
                }
                return;
            }
            search::Key::Backspace => {
                if query.pop().is_none() {
                    return;
                }
            }
            search::Key::Text(text) => query.push_str(&text),
        }
        let now = Instant::now();
        open.view.set_query(
            &self.apps,
            query.clone(),
            self.appearance.reduce_motion,
            now,
        );
        open.dirty = true;
        self.model.query = Some(query);
        let output = open.output.clone();
        // Typing shows the caret solid, then it blinks again.
        if self.search_focused {
            self.model.caret = true;
            self.caret_blinks = 0;
            self.start_caret();
        }
        self.draw_search();
        if let Some(i) = self.docks.iter().position(|d| d.output == output) {
            self.docks[i].dirty = true;
            self.draw(i);
        }
    }

    /// Opens the selected app (or focuses it, if it's open) and closes search.
    fn launch_selected(&mut self) {
        let Some(entry) = self
            .search
            .as_ref()
            .and_then(|o| o.view.selected_entry().cloned())
        else {
            return;
        };
        self.close_search();
        let running = self
            .model
            .tiles
            .iter()
            .find(|t| t.key == entry.id && !t.windows.is_empty());
        match running {
            Some(tile) => niri::focus_window(tile.windows[0]),
            None if !entry.exec.is_empty() => niri::spawn_command(entry.exec),
            None => {}
        }
    }

    /// Draws the results panel, resizing its popup as its height eases.
    fn draw_search(&mut self) {
        let Some(open) = &mut self.search else {
            return;
        };
        let Some(popup) = &open.popup else {
            return;
        };
        if !open.configured || open.frame_pending || !open.dirty {
            return;
        }
        let now = Instant::now();
        // The panel grows upward from the dock, so its size goes through the compositor (a
        // reposition) and is drawn at the new size once configured.
        let height = open.view.height(now).max(1.) as u32;
        if height != open.size.1 {
            open.size.1 = height;
            match panel_positioner(&self.xdg_shell, open.size) {
                Ok(positioner) => {
                    open.reposition_token += 1;
                    popup.reposition(&positioner, open.reposition_token);
                }
                Err(err) => log::warn!("can't resize search: {err:#}"),
            }
            return;
        }
        let (width, height) = (open.physical(open.size.0), open.physical(open.size.1));
        if width <= 0 || height <= 0 {
            return;
        }
        let surface = popup.wl_surface().clone();
        let xdg_surface = popup.xdg_surface().clone();
        match &mut open.target {
            Some(target) => self.gpu.resize(target, width, height),
            None => match self.gpu.create_target(&surface, width, height) {
                Ok(target) => open.target = Some(target),
                Err(err) => {
                    log::error!("can't draw search: {err:#}");
                    return;
                }
            },
        }
        open.dirty = false;
        self.model.look = self.look.look(now);
        let look_moving = self.look.animating(now);
        let scale = open.scale();
        let logical = (open.size.0 as i32, open.size.1 as i32);
        let viewport = open.viewport.clone();
        let qh = self.qh.clone();
        let mut wants_frame = false;
        let target = open.target.as_ref().expect("created above");
        let result = open.view.render(
            &self.gpu,
            target,
            &self.model.look,
            scale,
            now,
            |animating| {
                match &viewport {
                    Some(viewport) => viewport.set_destination(logical.0, logical.1),
                    None => surface.set_buffer_scale((scale.round() as i32).max(1)),
                }
                xdg_surface.set_window_geometry(0, 0, logical.0, logical.1);
                if animating || look_moving {
                    surface.frame(&qh, FrameCallbackData(surface.clone()));
                    wants_frame = true;
                }
            },
        );
        open.frame_pending = wants_frame;
        if let Err(err) = result {
            log::error!("can't draw search: {err:#}");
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
        if let Some(open) = &mut self.search
            && open
                .popup
                .as_ref()
                .is_some_and(|p| p.wl_surface() == &event.surface)
        {
            let scale = open.scale();
            let (x, y) = (event.position.0 * scale, event.position.1 * scale);
            match event.kind {
                PointerEventKind::Enter { .. } => {
                    if let Some(pointer) = &self.pointer {
                        let _ = pointer.set_cursor(&self.conn, CursorIcon::Default);
                    }
                    if open.view.pointer_at(x, y) {
                        open.dirty = true;
                        self.draw_search();
                    }
                }
                PointerEventKind::Motion { .. } => {
                    if open.view.pointer_at(x, y) {
                        open.dirty = true;
                        self.draw_search();
                    }
                }
                PointerEventKind::Press {
                    button: BTN_LEFT, ..
                } => {
                    if let Some(row) = open.view.row_at(x, y) {
                        open.view.selected = row;
                        self.launch_selected();
                    }
                }
                // The wheel scrolls a row a notch; a touchpad, by its pixels.
                PointerEventKind::Axis { vertical, .. } => {
                    let dy = if vertical.value120 != 0 {
                        f64::from(vertical.value120) / 120. * 36.
                    } else if vertical.discrete != 0 {
                        f64::from(vertical.discrete) * 36.
                    } else {
                        vertical.absolute
                    };
                    if dy != 0. && open.view.scroll_by(dy) {
                        open.dirty = true;
                        self.draw_search();
                    }
                }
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
                button: BTN_LEFT,
                serial,
                ..
            } => match self.docks[index].view.target_at(x, y) {
                // Search opens on the press, like a menu (the press's serial grabs the popup).
                Some(DockTarget::Launcher) if self.search.is_some() => {
                    self.close_search();
                    false
                }
                Some(DockTarget::Launcher | DockTarget::Search) => {
                    if self.search.is_none() {
                        self.open_search(index, Some(serial));
                    }
                    false
                }
                _ => self.docks[index].view.press(),
            },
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
        self.update_label(index);
    }

    /// The caret blinks: shown now, flipping every `CARET_BLINK`.
    fn start_caret(&mut self) {
        if let Some(token) = self.caret_timer.take() {
            self.handle.remove(token);
        }
        let timer = Timer::from_duration(CARET_BLINK);
        match self.handle.insert_source(timer, |_, _, app: &mut App| {
            app.caret_blinks += 1;
            let stop = app.caret_blinks >= CARET_BLINKS;
            app.model.caret = stop || !app.model.caret;
            app.redraw_search_dock();
            if stop {
                app.caret_timer = None;
                TimeoutAction::Drop
            } else {
                TimeoutAction::ToDuration(CARET_BLINK)
            }
        }) {
            Ok(token) => self.caret_timer = Some(token),
            Err(err) => log::error!("can't blink the caret: {err}"),
        }
    }

    /// No keyboard: no caret, no timer.
    fn stop_caret(&mut self) {
        if let Some(token) = self.caret_timer.take() {
            self.handle.remove(token);
        }
        self.model.caret = false;
    }

    /// Redraws the dock search is open on.
    fn redraw_search_dock(&mut self) {
        let Some(output) = self.search.as_ref().map(|o| o.output.clone()) else {
            return;
        };
        if let Some(i) = self.docks.iter().position(|d| d.output == output) {
            self.docks[i].dirty = true;
            self.draw(i);
        }
    }

    /// The pointer moved on a dock: show the name of the icon it rests on, after
    /// `LABEL_DELAY_MS` (at once when moving from one icon to the next).
    fn update_label(&mut self, index: usize) {
        let under = if self.search.is_some() {
            None
        } else {
            self.docks[index].view.tile_under().map(|(id, _)| id)
        };
        let showing = self.label.as_ref().map(|l| l.tile);
        if under.is_some()
            && (under == showing || self.label_pending == under.map(|id| (index, id)))
        {
            return;
        }
        let was_showing = showing.is_some();
        self.hide_label();
        self.label_pending = None;
        if let Some(token) = self.label_timer.take() {
            self.handle.remove(token);
        }
        let Some(id) = under else {
            return;
        };
        if was_showing {
            self.show_label(index, id);
            return;
        }
        self.label_pending = Some((index, id));
        let timer = Timer::from_duration(Duration::from_millis(LABEL_DELAY_MS));
        match self.handle.insert_source(timer, |_, _, app: &mut App| {
            app.label_timer = None;
            if let Some((index, id)) = app.label_pending.take()
                && index < app.docks.len()
            {
                app.show_label(index, id);
            }
            TimeoutAction::Drop
        }) {
            Ok(token) => self.label_timer = Some(token),
            Err(err) => log::error!("can't time the label: {err}"),
        }
    }

    /// Shows a tile's name over it, if the pointer is still on it.
    fn show_label(&mut self, index: usize, id: u64) {
        let dock = &self.docks[index];
        let Some((under, rect)) = dock.view.tile_under() else {
            return;
        };
        if under != id || self.search.is_some() {
            return;
        }
        let Some(name) = self
            .model
            .tiles
            .iter()
            .find(|t| tile_id(&t.key) == id)
            .map(|t| t.name.clone())
        else {
            return;
        };
        let scale = dock.scale();
        let text_width = match dock::label_text(&name, &self.model.look).paint(scale) {
            Ok(painted) => painted.image.width(),
            Err(err) => {
                log::error!("can't draw the label: {err:#}");
                return;
            }
        };
        let size = (dock::label_width(text_width, scale), LABEL_HEIGHT as u32);
        let logical = |v: i32| (f64::from(v) / scale).round() as i32;
        let (x, y, w, h) = (
            logical(rect.x),
            logical(rect.y),
            logical(rect.w),
            logical(rect.h),
        );
        let positioner = match XdgPositioner::new(&self.xdg_shell) {
            Ok(positioner) => positioner,
            Err(err) => {
                log::error!("can't show the label: {err}");
                return;
            }
        };
        positioner.set_size(size.0 as i32, size.1 as i32);
        positioner.set_anchor_rect(x, y, w.max(1), h.max(1));
        positioner.set_anchor(xdg_positioner::Anchor::Top);
        positioner.set_gravity(xdg_positioner::Gravity::Top);
        // Its bottom edge `LABEL_GAP` above the dock's top (the tile sits `y` below it).
        positioner.set_offset(0, -(y + LABEL_GAP as i32));
        positioner.set_constraint_adjustment(xdg_positioner::ConstraintAdjustment::SlideX);
        let surface = self.compositor.create_surface(&self.qh);
        // The pointer passes through it.
        if let Ok(region) = Region::new(&self.compositor) {
            surface.set_input_region(Some(region.wl_region()));
        }
        let popup = match Popup::from_surface(None, &positioner, &self.qh, surface, &self.xdg_shell)
        {
            Ok(popup) => popup,
            Err(err) => {
                log::error!("can't show the label: {err}");
                return;
            }
        };
        dock.layer.get_popup(popup.xdg_popup());
        let viewport = self
            .viewporter
            .as_ref()
            .map(|v| v.get_viewport(popup.wl_surface(), &self.qh, Ignore));
        popup.wl_surface().commit();
        self.label = Some(OpenLabel {
            tile: id,
            name,
            popup,
            viewport,
            target: None,
            canvas: Canvas::default(),
            size,
            scale120: dock.scale120,
            configured: false,
        });
    }

    fn hide_label(&mut self) {
        let Some(mut label) = self.label.take() else {
            return;
        };
        label.canvas.release_textures(&self.gpu);
        if let Some(target) = label.target.take() {
            self.gpu.destroy_target(target);
        }
        if let Some(viewport) = label.viewport.take() {
            viewport.destroy();
        }
    }

    fn draw_label(&mut self) {
        let Some(label) = &mut self.label else {
            return;
        };
        if !label.configured {
            return;
        }
        let scale = f64::from(label.scale120) / 120.;
        let physical = |v: u32| ((u64::from(v) * u64::from(label.scale120) + 60) / 120) as i32;
        let (width, height) = (physical(label.size.0), physical(label.size.1));
        let surface = label.popup.wl_surface().clone();
        match &mut label.target {
            Some(target) => self.gpu.resize(target, width, height),
            None => match self.gpu.create_target(&surface, width, height) {
                Ok(target) => label.target = Some(target),
                Err(err) => {
                    log::error!("can't draw the label: {err:#}");
                    return;
                }
            },
        }
        let target = label.target.as_ref().expect("created above");
        let look = self.look.look(Instant::now());
        let logical = (label.size.0 as i32, label.size.1 as i32);
        let viewport = label.viewport.clone();
        let xdg_surface = label.popup.xdg_surface().clone();
        let gpu = &self.gpu;
        let result = label.canvas.begin(gpu, target, scale).and_then(|()| {
            let canvas = &mut label.canvas;
            let placed = dock::label_layout(&label.name, &look, scale, width, height, |p| {
                canvas.size_of(gpu, p)
            });
            label
                .canvas
                .present(gpu, target, [0.; 4], &placed, None, false, |_| {
                    match &viewport {
                        Some(viewport) => viewport.set_destination(logical.0, logical.1),
                        None => surface.set_buffer_scale((scale.round() as i32).max(1)),
                    }
                    xdg_surface.set_window_geometry(0, 0, logical.0, logical.1);
                })
        });
        if let Err(err) = result {
            log::error!("can't draw the label: {err:#}");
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
        if let Some(open) = &mut self.search
            && open
                .popup
                .as_ref()
                .is_some_and(|p| p.wl_surface() == surface)
        {
            open.frame_pending = false;
            if open.view.animating(Instant::now()) || self.look.animating(Instant::now()) {
                open.dirty = true;
            }
            self.draw_search();
            return;
        }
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
        dock.configured = true;
        dock.dirty = true;
        dock.frame_pending = false;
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
            // Held keys repeat (Backspace, the arrows) at the compositor's rate.
            match self.seat_state.get_keyboard_with_repeat(
                qh,
                &seat,
                None,
                self.handle.clone(),
                Box::new(|app: &mut App, _, event| app.search_key(&event)),
            ) {
                Ok(keyboard) => self.keyboard = Some(keyboard),
                Err(err) => log::warn!("no keyboard: {err}"),
            }
        }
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

/// Places the results panel above the search field: its left edge 6 px left of the field's,
/// `MENU_GAP` above the dock, growing upward.
fn panel_positioner(xdg_shell: &WmBase, size: (u32, u32)) -> anyhow::Result<XdgPositioner> {
    let positioner = XdgPositioner::new(xdg_shell)?;
    positioner.set_size(size.0 as i32, size.1.max(1) as i32);
    positioner.set_anchor_rect((SEARCH_X - 6.) as i32, 0, 1, 1);
    positioner.set_anchor(xdg_positioner::Anchor::TopLeft);
    positioner.set_gravity(xdg_positioner::Gravity::TopRight);
    positioner.set_offset(0, -(MENU_GAP as i32));
    positioner.set_constraint_adjustment(
        xdg_positioner::ConstraintAdjustment::SlideX | xdg_positioner::ConstraintAdjustment::SlideY,
    );
    Ok(positioner)
}

impl KeyboardHandler for App {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        surface: &wl_surface::WlSurface,
        serial: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
        // Search opened by the shortcut: the dock has the keyboard now; open the panel with
        // this serial for its grab.
        if let Some(i) = self.dock_index(surface)
            && self
                .search
                .as_ref()
                .is_some_and(|o| o.popup.is_none() && o.output == self.docks[i].output)
        {
            self.show_panel(i, serial);
        }
        // The field has the keyboard: the caret shows and blinks.
        if self.search.is_some() && !self.search_focused {
            self.search_focused = true;
            self.model.caret = true;
            self.caret_blinks = 0;
            self.start_caret();
            self.redraw_search_dock();
        }
    }

    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: &wl_surface::WlSurface,
        _: u32,
    ) {
        if self.search_focused {
            self.search_focused = false;
            self.stop_caret();
            self.redraw_search_dock();
        }
    }

    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        self.search_key(&event);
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
        if let Some(label) = &mut self.label
            && &label.popup == popup
        {
            label.configured = true;
            self.draw_label();
            return;
        }
        let Some(open) = &mut self.search else {
            return;
        };
        if open.popup.as_ref() != Some(popup) {
            return;
        }
        if config.width > 0 && config.height > 0 {
            open.size = (config.width as u32, config.height as u32);
        }
        open.configured = true;
        open.dirty = true;
        // A configure needs a new frame even if one is pending.
        open.frame_pending = false;
        self.draw_search();
    }

    fn done(&mut self, _: &Connection, _: &QueueHandle<Self>, popup: &Popup) {
        if self.label.as_ref().is_some_and(|l| &l.popup == popup) {
            self.hide_label();
            return;
        }
        // A click elsewhere: search closes.
        if self
            .search
            .as_ref()
            .is_some_and(|o| o.popup.as_ref() == Some(popup))
        {
            self.close_search();
        }
    }
}

/// xdg-shell, for the search panel's popup (the dock has no windows).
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
