//! The desktop's surface: a layer over the wallpaper and under the windows, as large as the
//! screen, drawn without the graphics chip and only where something changed. Menus and questions
//! belong over the windows. Each gets a popup, which shows the same pixels once more.

use std::cell::RefCell;
use std::io::Read as _;
use std::os::fd::AsFd as _;
use std::rc::Rc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::Context as _;
use calloop::{EventLoop, LoopHandle};
use calloop_wayland_source::WaylandSource;
use porcelain_kit::art;
use porcelain_theme::{DARK, LIGHT};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use slint::platform::software_renderer::{
    MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType, TargetPixel,
};
use slint::platform::{
    Clipboard, EventLoopProxy, Key, Platform, PointerEventButton, WindowAdapter, WindowEvent,
};
use slint::{
    ComponentHandle as _, EventLoopError, LogicalPosition, PhysicalSize, PlatformError,
    SharedString,
};
use smithay_client_toolkit::compositor::{
    CompositorHandler, CompositorState, FrameCallbackData, Region,
};
use smithay_client_toolkit::data_device_manager::DataDeviceManagerState;
use smithay_client_toolkit::data_device_manager::data_device::{DataDevice, DataDeviceHandler};
use smithay_client_toolkit::data_device_manager::data_offer::{DataOfferHandler, DragOffer};
use smithay_client_toolkit::dispatch2::Dispatch2;
use smithay_client_toolkit::error::GlobalError;
use smithay_client_toolkit::globals::ProvidesBoundGlobal;
use smithay_client_toolkit::output::{OutputHandler, OutputState};
use smithay_client_toolkit::registry::{ProvidesRegistryState, RegistryState};
use smithay_client_toolkit::seat::keyboard::{
    KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers,
};
use smithay_client_toolkit::seat::pointer::cursor_shape::CursorShapeManager;
use smithay_client_toolkit::seat::pointer::{
    BTN_LEFT, BTN_MIDDLE, BTN_RIGHT, PointerEvent, PointerEventKind, PointerHandler,
};
use smithay_client_toolkit::seat::{Capability, SeatHandler, SeatState};
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shell::wlr_layer::{
    Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
    LayerSurfaceConfigure,
};
use smithay_client_toolkit::shell::xdg::XdgPositioner;
use smithay_client_toolkit::shell::xdg::popup::{Popup, PopupConfigure, PopupHandler};
use smithay_client_toolkit::shm::slot::{Buffer, SlotPool};
use smithay_client_toolkit::shm::{Shm, ShmHandler};
use smithay_client_toolkit::{delegate_dispatch2, delegate_registry, registry_handlers};
use wayland_client::backend::Backend;
use wayland_client::globals::registry_queue_init;
use wayland_client::protocol::wl_data_device_manager::DndAction;
use wayland_client::protocol::{
    wl_data_device, wl_keyboard, wl_output, wl_pointer, wl_seat, wl_shm, wl_surface,
};
use wayland_client::{Connection, EventQueue, Proxy, QueueHandle};
use wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::Shape;
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1;
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_v1::{
    self, WpFractionalScaleV1,
};
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;
use wayland_protocols::xdg::shell::client::{xdg_positioner, xdg_wm_base};

use crate::ui;
use crate::window::Files;

/// The layer-shell namespace.
const NAMESPACE: &str = "porcelain-desktop";
/// How long another program may take to say what it copied.
const PASTE_PATIENCE: Duration = Duration::from_millis(500); // not a design value
/// No name is longer.
const PASTED_MOST: usize = 4096;
/// Popups start and end on multiples of this, which are whole pixels at the usual scales.
const EVEN: f32 = 4.; // not a design value

/// A pixel as Wayland wants it.
#[derive(Clone, Copy, Default)]
#[repr(transparent)]
struct Pixel(u32);

impl Pixel {
    fn times(self, by: f32) -> Self {
        Self(self.0.to_be_bytes().map(|v| f32::from(v) * by).pack())
    }
}

trait Pack {
    fn pack(self) -> u32;
}

impl Pack for [f32; 4] {
    fn pack(self) -> u32 {
        u32::from_be_bytes(self.map(|v| v.round() as u8))
    }
}

impl TargetPixel for Pixel {
    fn blend(&mut self, color: PremultipliedRgbaColor) {
        let rest = 255 - u32::from(color.alpha);
        let part = |shift: u32, value: u8| {
            (((self.0 >> shift & 255) * rest + 127) / 255 + u32::from(value)).min(255) << shift
        };
        self.0 = part(24, color.alpha)
            | part(16, color.red)
            | part(8, color.green)
            | part(0, color.blue);
    }

    fn from_rgb(red: u8, green: u8, blue: u8) -> Self {
        Self(u32::from_be_bytes([255, red, green, blue]))
    }

    fn background() -> Self {
        Self(0)
    }
}

/// The picture in a buffer, which can be a little larger than that.
fn pixels(bytes: &mut [u8], (width, height): (i32, i32)) -> &mut [Pixel] {
    // SAFETY: a pixel is four bytes that can be anything.
    let (before, pixels, after) = unsafe { bytes.align_to_mut::<Pixel>() };
    assert!(before.is_empty() && after.is_empty(), "buffers are aligned");
    &mut pixels[..(width * height) as usize]
}

type Task = Box<dyn FnOnce() + Send>;

struct Proxies(Mutex<calloop::channel::Sender<Task>>);

impl EventLoopProxy for Proxies {
    fn quit_event_loop(&self) -> Result<(), EventLoopError> {
        // The desktop stays.
        Ok(())
    }

    fn invoke_from_event_loop(&self, task: Task) -> Result<(), EventLoopError> {
        let sender = self.0.lock().unwrap_or_else(|broken| broken.into_inner());
        sender
            .send(task)
            .map_err(|_| EventLoopError::EventLoopTerminated)
    }
}

/// What a field can paste.
struct Paste {
    connection: Connection,
    device: RefCell<Option<DataDevice>>,
    /// What was copied in here.
    own: RefCell<Option<String>>,
}

impl Paste {
    fn read(&self) -> Option<String> {
        let device = self.device.borrow();
        let offer = device.as_ref()?.data().selection_offer()?;
        let kind = offer.with_mime_types(|kinds| {
            ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"]
                .into_iter()
                .find(|kind| kinds.iter().any(|k| k == kind))
        })?;
        let mut pipe = std::fs::File::from(std::os::fd::OwnedFd::from(
            offer.receive(kind.to_owned()).ok()?,
        ));
        self.connection.flush().ok()?;
        let (start, mut text, mut part) = (Instant::now(), Vec::new(), [0; 512]);
        while text.len() <= PASTED_MOST {
            let left = PASTE_PATIENCE.checked_sub(start.elapsed())?;
            let left = Timespec::try_from(left).ok()?;
            let mut ready = [PollFd::from_borrowed_fd(pipe.as_fd(), PollFlags::IN)];
            if poll(&mut ready, Some(&left)).ok()? == 0 {
                return None;
            }
            match pipe.read(&mut part).ok()? {
                0 => return String::from_utf8(text).ok(),
                n => text.extend_from_slice(&part[..n]),
            }
        }
        None
    }
}

struct Desk {
    window: Rc<MinimalSoftwareWindow>,
    start: Instant,
    tasks: calloop::channel::Sender<Task>,
    paste: Rc<Paste>,
}

impl Platform for Desk {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.window.clone())
    }

    fn duration_since_start(&self) -> Duration {
        self.start.elapsed()
    }

    fn new_event_loop_proxy(&self) -> Option<Box<dyn EventLoopProxy>> {
        Some(Box::new(Proxies(Mutex::new(self.tasks.clone()))))
    }

    fn set_clipboard_text(&self, text: &str, which: Clipboard) {
        if which == Clipboard::DefaultClipboard {
            self.paste.own.replace(Some(text.into()));
        }
    }

    fn clipboard_text(&self, which: Clipboard) -> Option<String> {
        if which != Clipboard::DefaultClipboard {
            return None;
        }
        self.paste
            .own
            .borrow()
            .clone()
            .or_else(|| self.paste.read())
    }
}

/// Something that is open over the desktop.
struct Over {
    popup: Popup,
    viewport: Option<WpViewport>,
    /// Where it is on the desktop: left, top, width and height.
    area: [i32; 4],
    shadow: Vec<u8>,
    shadow_size: (i32, i32),
    /// niri agreed to it, and wants a picture.
    configured: bool,
    pixels: Vec<Pixel>,
    /// The pixels aren't on the screen yet.
    news: bool,
}

struct App {
    registry: RegistryState,
    seats: SeatState,
    outputs: OutputState,
    compositor: CompositorState,
    shm: Shm,
    pool: SlotPool,
    wm_base: WmBase,
    clipboard: Option<DataDeviceManagerState>,
    paste: Rc<Paste>,
    cursors: Option<CursorShapeManager>,
    viewporter: Option<WpViewporter>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
    qh: QueueHandle<Self>,
    handle: LoopHandle<'static, Self>,

    window: Rc<MinimalSoftwareWindow>,
    files: Files,
    layer: LayerSurface,
    fractional: Option<WpFractionalScaleV1>,
    viewport: Option<WpViewport>,
    /// One is on the screen while the other is drawn.
    buffers: [Option<Buffer>; 2],
    /// The one to draw next.
    turn: usize,
    /// The desktop's size, once niri said it.
    size: (i32, i32),
    scale120: u32,
    frame_pending: bool,
    overs: [Option<Over>; OVERS],
    modifiers: Modifiers,
    gone: bool,
}

const OVERS: usize = 7;

pub struct Screen {
    connection: Connection,
    window: Rc<MinimalSoftwareWindow>,
    tasks: calloop::channel::Channel<Task>,
    paste: Rc<Paste>,
}

impl Screen {
    /// Before there is a window: it draws with what is set up here.
    pub fn connect() -> anyhow::Result<Self> {
        let connection = Connection::connect_to_env().context("no desktop")?;
        let window = MinimalSoftwareWindow::new(RepaintBufferType::SwappedBuffers);
        let (send, tasks) = calloop::channel::channel();
        let paste = Rc::new(Paste {
            connection: connection.clone(),
            device: RefCell::default(),
            own: RefCell::default(),
        });
        slint::platform::set_platform(Box::new(Desk {
            window: window.clone(),
            start: Instant::now(),
            tasks: send,
            paste: paste.clone(),
        }))
        .map_err(|err| anyhow::anyhow!("{err}"))?;
        Ok(Self {
            connection,
            window,
            tasks,
            paste,
        })
    }

    /// The same connection for another thread, with a queue of its own. If both shared one, the other
    /// thread could take in what is meant for this one just before it goes to sleep, like the size of
    /// the screen. Then it would never wake up, and the desktop would stay without its files.
    pub fn for_another_thread(&self) -> Connection {
        let display = self.connection.backend().display_ptr();
        // SAFETY: the connection is open for as long as the program runs. The other thread ends before
        // it does, with the window's `App`.
        Connection::from_backend(unsafe { Backend::from_foreign_display(display.cast()) })
    }

    pub fn run(self, files: Files) -> anyhow::Result<()> {
        let (globals, queue) = registry_queue_init::<App>(&self.connection)?;
        let queue: EventQueue<App> = queue;
        let qh = queue.handle();
        let mut events: EventLoop<'static, App> = EventLoop::try_new()?;
        let handle = events.handle();
        WaylandSource::new(self.connection, queue)
            .insert(handle.clone())
            .map_err(|err| err.error)?;
        handle
            .insert_source(self.tasks, |event, (), _: &mut App| {
                if let calloop::channel::Event::Msg(task) = event {
                    task();
                }
            })
            .map_err(|err| err.error)?;

        let compositor = CompositorState::bind(&globals, &qh)?;
        let layers = LayerShell::bind(&globals, &qh)?;
        let shm = Shm::bind(&globals, &qh)?;
        let viewporter: Option<WpViewporter> = globals.bind(&qh, 1..=1, Ignore).ok();
        let scales: Option<WpFractionalScaleManagerV1> = globals.bind(&qh, 1..=1, Ignore).ok();
        let surface = compositor.create_surface(&qh);
        let fractional = scales
            .filter(|_| viewporter.is_some())
            .map(|scales| scales.get_fractional_scale(&surface, &qh, Ignore));
        let viewport = viewporter
            .as_ref()
            .map(|v| v.get_viewport(&surface, &qh, Ignore));
        let layer = layers.create_layer_surface(&qh, surface, Layer::Bottom, Some(NAMESPACE), None);
        layer.set_anchor(Anchor::all());
        layer.set_exclusive_zone(-1);
        layer.set_keyboard_interactivity(KeyboardInteractivity::OnDemand);
        layer.commit();

        files.window.show()?;
        let mut app = App {
            registry: RegistryState::new(&globals),
            seats: SeatState::new(&globals, &qh),
            outputs: OutputState::new(&globals, &qh),
            pool: SlotPool::new(4096, &shm)?,
            shm,
            compositor,
            wm_base: WmBase(globals.bind(&qh, 1..=6, Ignore)?),
            clipboard: DataDeviceManagerState::bind(&globals, &qh).ok(),
            paste: self.paste,
            cursors: CursorShapeManager::bind(&globals, &qh).ok(),
            viewporter,
            keyboard: None,
            pointer: None,
            qh,
            handle,
            window: self.window,
            files,
            layer,
            fractional,
            viewport,
            buffers: Default::default(),
            turn: 0,
            size: (0, 0),
            scale120: 120,
            frame_pending: false,
            overs: Default::default(),
            modifiers: Modifiers::default(),
            gone: false,
        };
        while !app.gone {
            slint::platform::update_timers_and_animations();
            app.draw();
            // While something moves, niri says when to draw next.
            let wait = if app.frame_pending {
                None
            } else {
                slint::platform::duration_until_next_timer_update()
            };
            events.dispatch(wait, &mut app)?;
        }
        // It starts again on another screen.
        anyhow::bail!("the screen is gone")
    }
}

// ---- The picture

impl App {
    fn scale(&self) -> f32 {
        self.scale120 as f32 / 120.
    }

    fn physical(&self, length: i32) -> i32 {
        (length * self.scale120 as i32 + 60) / 120
    }

    /// Another size, or another scale: a new picture.
    fn resize(&mut self) {
        if self.size.0 <= 0 || self.size.1 <= 0 {
            return;
        }
        let window = self.files.window.window();
        window.dispatch_event(WindowEvent::ScaleFactorChanged {
            scale_factor: self.scale(),
        });
        let (width, height) = (self.physical(self.size.0), self.physical(self.size.1));
        window.set_size(PhysicalSize::new(width as u32, height as u32));
        self.buffers = Default::default();
        self.overs = Default::default();
        window.request_redraw();
        // The small pictures get sharper.
        self.files.window.invoke_news();
    }

    fn draw(&mut self) {
        if self.size.0 <= 0 || self.frame_pending {
            return;
        }
        let (width, height) = (self.physical(self.size.0), self.physical(self.size.1));
        if self.buffers[self.turn].is_none() {
            let new = self
                .pool
                .create_buffer(width, height, width * 4, wl_shm::Format::Argb8888);
            match new {
                Ok((buffer, canvas)) => {
                    canvas.fill(0);
                    self.buffers[self.turn] = Some(buffer);
                }
                Err(err) => return log::error!("can't draw: {err}"),
            }
        }
        let Some(buffer) = &self.buffers[self.turn] else {
            return;
        };
        // Still with niri: this comes again when it's back.
        let Some(canvas) = buffer.canvas(&mut self.pool) else {
            return;
        };
        let canvas = pixels(canvas, (width, height));
        let mut changed = None;
        self.window.draw_if_needed(|renderer| {
            changed = Some(renderer.render(canvas, width as usize));
        });
        let Some(changed) = changed else {
            self.show_overs();
            return;
        };
        self.copy_overs((width, height));
        let surface = self.layer.wl_surface();
        for (at, size) in changed.iter() {
            surface.damage_buffer(at.x, at.y, size.width as i32, size.height as i32);
        }
        match &self.viewport {
            Some(viewport) => viewport.set_destination(self.size.0, self.size.1),
            None => surface.set_buffer_scale((self.scale120 / 120).max(1) as i32),
        }
        surface.frame(&self.qh, FrameCallbackData(surface.clone()));
        self.frame_pending = true;
        if let Some(buffer) = &self.buffers[self.turn]
            && let Err(err) = buffer.attach_to(surface)
        {
            log::error!("can't show the desktop: {err}");
        }
        surface.commit();
        self.turn = 1 - self.turn;
        self.show_overs();
    }

    /// What is open over the desktop, the lowest first.
    fn open(&self) -> [ui::Over; OVERS] {
        let window = &self.files.window;
        [
            window.get_over_works(),
            window.get_over_toast(),
            window.get_over_question(),
            window.get_over_opener(),
            window.get_over_getter(),
            window.get_over_menu(),
            window.get_over_inner(),
        ]
        .map(round)
    }

    /// Copies what is open into its popups. One that isn't open anymore goes.
    fn copy_overs(&mut self, screen: (i32, i32)) {
        for (i, over) in self.open().into_iter().enumerate() {
            if over.shown <= 0. || over.width < 1. || over.height < 1. {
                self.overs[i] = None;
                continue;
            }
            let area = area(&over);
            if self.overs[i].as_ref().is_none_or(|old| old.area != area) {
                self.overs[i] = self
                    .new_over(&over, area)
                    .inspect_err(|err| log::error!("no menu: {err:#}"))
                    .ok();
            }
            let dark = self.files.window.global::<ui::Theme>().get_dark();
            let scale = self.scale();
            let [left, top, width, height] = area.map(|v| self.physical(v));
            let (Some(into), Some(buffer)) = (&mut self.overs[i], &self.buffers[self.turn]) else {
                continue;
            };
            let Some(canvas) = buffer.canvas(&mut self.pool) else {
                continue;
            };
            copy(
                pixels(canvas, screen),
                screen,
                into,
                [left, top, width, height],
                &over,
                scale,
                dark,
            );
            into.news = true;
        }
    }

    fn new_over(&self, over: &ui::Over, area: [i32; 4]) -> anyhow::Result<Over> {
        let [x, y, width, height] = area;
        let positioner = XdgPositioner::new(&self.wm_base)?;
        positioner.set_size(width, height);
        positioner.set_anchor_rect(x, y, 1, 1);
        positioner.set_anchor(xdg_positioner::Anchor::TopLeft);
        positioner.set_gravity(xdg_positioner::Gravity::BottomRight);
        let surface = self.compositor.create_surface(&self.qh);
        let popup = Popup::from_surface(None, &positioner, &self.qh, surface, &self.wm_base)
            .context("no popup")?;
        self.layer.get_popup(popup.xdg_popup());
        let viewport = self.viewporter.as_ref();
        let viewport = viewport.map(|v| v.get_viewport(popup.wl_surface(), &self.qh, Ignore));
        // Clicks next to it are for what is there.
        let region = Region::new(&self.compositor)?;
        region.add(
            over.x as i32 - x,
            over.y as i32 - y,
            over.width.ceil() as i32,
            over.height.ceil() as i32,
        );
        popup
            .wl_surface()
            .set_input_region(Some(region.wl_region()));
        popup.wl_surface().commit();
        let shadow = art::shadow(over.width, over.height, over.radius, self.scale());
        let shadow = shadow.to_rgba8().context("no shadow")?;
        Ok(Over {
            popup,
            viewport,
            area,
            shadow_size: (shadow.width() as i32, shadow.height() as i32),
            shadow: shadow.as_slice().iter().map(|pixel| pixel.a).collect(),
            configured: false,
            pixels: Vec::new(),
            news: false,
        })
    }

    fn show_overs(&mut self) {
        for i in 0..OVERS {
            let Some(over) = &self.overs[i] else { continue };
            if !over.configured || !over.news {
                continue;
            }
            let [_, _, width, height] = over.area.map(|v| self.physical(v));
            let Some(over) = &mut self.overs[i] else {
                continue;
            };
            let buffer =
                self.pool
                    .create_buffer(width, height, width * 4, wl_shm::Format::Argb8888);
            let (buffer, canvas) = match buffer {
                Ok(new) => new,
                Err(err) => {
                    log::error!("can't draw a menu: {err}");
                    continue;
                }
            };
            pixels(canvas, (width, height)).copy_from_slice(&over.pixels);
            let surface = over.popup.wl_surface();
            match &over.viewport {
                Some(viewport) => viewport.set_destination(over.area[2], over.area[3]),
                None => surface.set_buffer_scale((self.scale120 / 120).max(1) as i32),
            }
            surface.damage_buffer(0, 0, width, height);
            if let Err(err) = buffer.attach_to(surface) {
                log::error!("can't show a menu: {err}");
            }
            surface.commit();
            over.news = false;
        }
    }

    fn set_scale(&mut self, scale120: u32) {
        if scale120 != self.scale120 && scale120 > 0 {
            self.scale120 = scale120;
            self.resize();
        }
    }

    /// Where the mouse is on the desktop, if this surface is ours.
    fn place(
        &self,
        surface: &wl_surface::WlSurface,
        (x, y): (f64, f64),
    ) -> Option<LogicalPosition> {
        if surface == self.layer.wl_surface() {
            return Some(LogicalPosition::new(x as f32, y as f32));
        }
        let mut overs = self.overs.iter().flatten();
        let over = overs.find(|over| over.popup.wl_surface() == surface)?;
        let (left, top) = (f64::from(over.area[0]), f64::from(over.area[1]));
        Some(LogicalPosition::new((x + left) as f32, (y + top) as f32))
    }
}

/// A pill says a radius that is larger than itself.
fn round(over: ui::Over) -> ui::Over {
    let radius = over.radius.min(over.width / 2.).min(over.height / 2.);
    ui::Over { radius, ..over }
}

/// The popup for something, with room for its shadow and for coming in.
fn area(over: &ui::Over) -> [i32; 4] {
    let around = art::shadow_reach();
    let down = |v: f32| (v / EVEN).floor() * EVEN;
    let up = |v: f32| (v / EVEN).ceil() * EVEN;
    let (left, top) = (down(over.x - around), down(over.y - around));
    let (right, bottom) = (
        up(over.x + over.width + around),
        up(over.y + over.height + around),
    );
    [left, top, right - left, bottom - top].map(|v| v as i32)
}

/// What is open, with its shadow, from the picture of the whole desktop.
fn copy(
    from: &[Pixel],
    (wide, high): (i32, i32),
    into: &mut Over,
    [left, top, width, height]: [i32; 4],
    over: &ui::Over,
    scale: f32,
    dark: bool,
) {
    let color = if dark { DARK } else { LIGHT }.menu_shadow;
    // Its edge is a line outside.
    let line = scale.floor().max(1.);
    let (x, y) = (over.x * scale, (over.y + over.off) * scale);
    let (x, y) = (x.round() - left as f32, y.round() - top as f32);
    let (w, h) = ((over.width * scale).round(), (over.height * scale).round());
    let radius = over.radius * scale;
    let reach = (art::shadow_reach() * scale).round() as i32;
    into.pixels.clear();
    into.pixels.reserve((width * height) as usize);
    for row in 0..height {
        for column in 0..width {
            let inside = cover(
                column as f32 + 0.5 - x,
                row as f32 + 0.5 - y,
                (w, h),
                radius,
                line,
            );
            let (px, py) = (left + column, top + row);
            let seen = inside > 0. && (0..wide).contains(&px) && (0..high).contains(&py);
            let mut pixel = Pixel(0);
            if inside < 1. {
                let (sx, sy) = (column - x as i32 + reach, row - y as i32 + reach);
                let (sw, sh) = into.shadow_size;
                if (0..sw).contains(&sx) && (0..sh).contains(&sy) {
                    let shade = f32::from(into.shadow[(sy * sw + sx) as usize]);
                    let shade = shade * color.a * over.shown * (1. - inside);
                    pixel =
                        Pixel([shade, shade * color.r, shade * color.g, shade * color.b].pack());
                }
            }
            if seen {
                let whole = from[(py * wide + px) as usize].times(inside);
                pixel = Pixel(pixel.0 + whole.0);
            }
            into.pixels.push(pixel);
        }
    }
}

/// How much of a pixel is in a rounded box that is so much larger on every side.
fn cover(x: f32, y: f32, (w, h): (f32, f32), radius: f32, larger: f32) -> f32 {
    let far = |v: f32, size: f32| (v - size / 2.).abs() - (size / 2. - radius);
    let (dx, dy) = (far(x, w), far(y, h));
    let outside = dx.max(0.).hypot(dy.max(0.)) + dx.max(dy).min(0.) - radius;
    (0.5 + larger - outside).clamp(0., 1.)
}

// ---- The keyboard

/// A key as Slint calls it.
fn name(event: &KeyEvent) -> Option<SharedString> {
    let key = match event.keysym {
        Keysym::Return | Keysym::KP_Enter => Key::Return,
        Keysym::Escape => Key::Escape,
        Keysym::Tab => Key::Tab,
        Keysym::ISO_Left_Tab => Key::Backtab,
        Keysym::BackSpace => Key::Backspace,
        Keysym::Delete | Keysym::KP_Delete => Key::Delete,
        Keysym::Insert | Keysym::KP_Insert => Key::Insert,
        Keysym::Up | Keysym::KP_Up => Key::UpArrow,
        Keysym::Down | Keysym::KP_Down => Key::DownArrow,
        Keysym::Left | Keysym::KP_Left => Key::LeftArrow,
        Keysym::Right | Keysym::KP_Right => Key::RightArrow,
        Keysym::Home | Keysym::KP_Home => Key::Home,
        Keysym::End | Keysym::KP_End => Key::End,
        Keysym::Page_Up | Keysym::KP_Page_Up => Key::PageUp,
        Keysym::Page_Down | Keysym::KP_Page_Down => Key::PageDown,
        Keysym::Menu => Key::Menu,
        Keysym::F2 => Key::F2,
        Keysym::F5 => Key::F5,
        Keysym::F10 => Key::F10,
        // With Ctrl held it isn't text, but still this letter.
        other => {
            let text = event
                .utf8
                .clone()
                .filter(|text| !text.is_empty() && !text.chars().any(char::is_control));
            return text
                .or_else(|| other.key_char().map(String::from))
                .map(Into::into);
        }
    };
    Some(key.into())
}

impl App {
    fn press(&self, event: &KeyEvent) {
        if let Some(text) = name(event) {
            let window = self.files.window.window();
            window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
            window.dispatch_event(WindowEvent::KeyReleased { text });
        }
    }

    /// Slint counts these as keys.
    fn hold(&mut self, new: Modifiers) {
        let old = std::mem::replace(&mut self.modifiers, new);
        let window = self.files.window.window();
        for (key, was, is) in [
            (Key::Control, old.ctrl, new.ctrl),
            (Key::Shift, old.shift, new.shift),
            (Key::Alt, old.alt, new.alt),
            (Key::Meta, old.logo, new.logo),
        ] {
            let text = key.into();
            match (was, is) {
                (false, true) => window.dispatch_event(WindowEvent::KeyPressed { text }),
                (true, false) => window.dispatch_event(WindowEvent::KeyReleased { text }),
                _ => {}
            }
        }
    }
}

// ---- Wayland

impl CompositorHandler for App {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        factor: i32,
    ) {
        // For compositors without wp-fractional-scale.
        if self.fractional.is_none() && surface == self.layer.wl_surface() {
            self.set_scale(factor.max(1) as u32 * 120);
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

    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {
        self.frame_pending = false;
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
        &mut self.outputs
    }

    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}

    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}

    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl LayerShellHandler for App {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &LayerSurface) {
        self.gone = true;
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _: u32,
    ) {
        let (width, height) = configure.new_size;
        let size = (width as i32, height as i32);
        if size != self.size {
            self.size = size;
            self.resize();
        }
    }
}

impl PopupHandler for App {
    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        popup: &Popup,
        _: PopupConfigure,
    ) {
        let mut overs = self.overs.iter_mut().flatten();
        if let Some(over) = overs.find(|over| over.popup.wl_surface() == popup.wl_surface()) {
            over.configured = true;
        }
        self.show_overs();
    }

    fn done(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Popup) {
        self.files.window.invoke_close_menu();
    }
}

impl SeatHandler for App {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seats
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}

    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if let Some(clipboard) = &self.clipboard
            && self.paste.device.borrow().is_none()
        {
            let device = clipboard.get_data_device(qh, &seat);
            self.paste.device.replace(Some(device));
        }
        if capability == Capability::Keyboard && self.keyboard.is_none() {
            let keyboard = self.seats.get_keyboard_with_repeat(
                qh,
                &seat,
                None,
                self.handle.clone(),
                Box::new(|app: &mut App, _, event| app.press(&event)),
            );
            match keyboard {
                Ok(keyboard) => self.keyboard = Some(keyboard),
                Err(err) => log::error!("no keyboard: {err}"),
            }
        }
        if capability == Capability::Pointer && self.pointer.is_none() {
            self.pointer = self.seats.get_pointer(qh, &seat).ok();
        }
    }

    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Keyboard
            && let Some(keyboard) = self.keyboard.take()
        {
            keyboard.release();
        }
        if capability == Capability::Pointer
            && let Some(pointer) = self.pointer.take()
        {
            pointer.release();
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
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
        let window = self.files.window.window();
        window.dispatch_event(WindowEvent::WindowActiveChanged(true));
    }

    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: &wl_surface::WlSurface,
        _: u32,
    ) {
        self.hold(Modifiers::default());
        // Someone clicked a window.
        self.files.window.invoke_close_menu();
        let window = self.files.window.window();
        window.dispatch_event(WindowEvent::WindowActiveChanged(false));
        // Something else may be copied by the time it comes back.
        self.paste.own.replace(None);
    }

    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        self.press(&event);
    }

    fn repeat_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        self.press(&event);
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
        modifiers: Modifiers,
        _: RawModifiers,
        _: u32,
    ) {
        self.hold(modifiers);
    }
}

impl PointerHandler for App {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        pointer: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        let button = |which| match which {
            BTN_LEFT => Some(PointerEventButton::Left),
            BTN_RIGHT => Some(PointerEventButton::Right),
            BTN_MIDDLE => Some(PointerEventButton::Middle),
            _ => None,
        };
        for event in events {
            let Some(position) = self.place(&event.surface, event.position) else {
                continue;
            };
            let window = self.files.window.window();
            match event.kind {
                PointerEventKind::Enter { serial } => {
                    if let Some(cursors) = &self.cursors {
                        let device = cursors.get_shape_device(pointer, qh);
                        device.set_shape(serial, Shape::Default);
                        device.destroy();
                    }
                    window.dispatch_event(WindowEvent::PointerMoved { position });
                }
                PointerEventKind::Motion { .. } => {
                    window.dispatch_event(WindowEvent::PointerMoved { position });
                }
                PointerEventKind::Leave { .. } => {
                    window.dispatch_event(WindowEvent::PointerExited);
                }
                PointerEventKind::Press { button: which, .. } => {
                    if let Some(button) = button(which) {
                        window.dispatch_event(WindowEvent::PointerPressed { position, button });
                    }
                }
                PointerEventKind::Release { button: which, .. } => {
                    if let Some(button) = button(which) {
                        window.dispatch_event(WindowEvent::PointerReleased { position, button });
                    }
                }
                PointerEventKind::Axis {
                    horizontal,
                    vertical,
                    ..
                } => {
                    window.dispatch_event(WindowEvent::PointerScrolled {
                        position,
                        delta_x: -horizontal.absolute as f32,
                        delta_y: -vertical.absolute as f32,
                    });
                }
            }
        }
    }
}

impl ShmHandler for App {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

// Only for pasting, which reads the offer when it's needed.
impl DataDeviceHandler for App {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_data_device::WlDataDevice,
        _: f64,
        _: f64,
        _: &wl_surface::WlSurface,
    ) {
    }

    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_data_device::WlDataDevice) {}

    fn motion(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_data_device::WlDataDevice,
        _: f64,
        _: f64,
    ) {
    }

    fn selection(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_data_device::WlDataDevice,
    ) {
    }

    fn drop_performed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_data_device::WlDataDevice,
    ) {
    }
}

impl DataOfferHandler for App {
    fn source_actions(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &mut DragOffer,
        _: DndAction,
    ) {
    }

    fn selected_action(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &mut DragOffer,
        _: DndAction,
    ) {
    }
}

impl ProvidesRegistryState for App {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, SeatState];
}

delegate_registry!(App);
delegate_dispatch2!(App);

/// For objects that have nothing to say, or nothing that matters here.
struct Ignore;

macro_rules! ignore {
    ($($object:ty),*) => {$(
        impl Dispatch2<$object, App> for Ignore {
            fn event(
                &self,
                _: &mut App,
                _: &$object,
                _: <$object as Proxy>::Event,
                _: &Connection,
                _: &QueueHandle<App>,
            ) {
            }
        }
    )*};
}
ignore!(WpFractionalScaleManagerV1, WpViewporter, WpViewport);

impl Dispatch2<WpFractionalScaleV1, App> for Ignore {
    fn event(
        &self,
        app: &mut App,
        _: &WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        _: &Connection,
        _: &QueueHandle<App>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            app.set_scale(scale);
        }
    }
}

/// xdg-shell, for the popups alone.
struct WmBase(xdg_wm_base::XdgWmBase);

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popups_have_room_for_the_shadow_and_whole_pixels() {
        let over = ui::Over {
            x: 501.3,
            y: 40.,
            width: 216.,
            height: 190.,
            radius: 12.,
            off: -6.,
            shown: 0.5,
        };
        let [x, y, width, height] = area(&over);
        let reach = art::shadow_reach() as i32;
        assert!(x <= 501 - reach && y <= 40 - reach);
        assert!(x + width >= 718 + reach && y + height >= 230 + reach);
        for part in [x, y, width, height] {
            assert_eq!(part % 4, 0, "{part}");
        }
    }

    #[test]
    fn a_rounded_box_covers_its_middle_and_not_its_corners() {
        let at = |x, y| cover(x, y, (100., 60.), 12., 1.);
        assert_eq!(at(50.5, 30.5), 1.);
        assert_eq!(at(-0.5, 30.5), 1., "the line outside belongs to it");
        assert_eq!(at(-2.5, 30.5), 0.);
        assert_eq!(at(0.5, 0.5), 0.);
        assert_eq!(at(12.5, 0.5), 1.);
    }

    #[test]
    fn a_pill_is_full_in_the_middle() {
        let pill = round(ui::Over {
            width: 200.,
            height: 40.,
            radius: 999.,
            ..Default::default()
        });
        assert_eq!(pill.radius, 20.);
        assert_eq!(cover(12., 20., (200., 40.), pill.radius, 1.), 1.);
        assert_eq!(cover(2., 2., (200., 40.), pill.radius, 1.), 0.);
    }

    #[test]
    fn a_buffer_that_is_too_large_is_fine() {
        // Aligned like one from Wayland.
        let mut memory = [0_u32; 16];
        // SAFETY: these are bytes, too.
        let (_, bytes, _) = unsafe { memory.align_to_mut::<u8>() };
        assert_eq!(pixels(bytes, (7, 2)).len(), 14);
    }
}
