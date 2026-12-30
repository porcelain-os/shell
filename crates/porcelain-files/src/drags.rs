//! Files that are dragged from one window to another: between windows of Files, the desktop and
//! other apps. The library under our windows only knows drags inside of one, so this talks to the
//! compositor itself, over the connection that the window has. A thread waits for it.
//!
//! A drag starts inside its window, where the design kit draws it. It becomes one of the system's
//! once it leaves the window. The desktop has windows over it, so there it is one from the start.
//! What the system then says goes to the same places in the window that take files anyway.

use std::ffi::OsStr;
use std::io::{Read as _, Write as _};
use std::os::fd::AsFd as _;
use std::os::unix::ffi::OsStrExt as _;
use std::path::PathBuf;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::Context as _;
use calloop::channel::{self, Channel, Sender};
use calloop::{EventLoop, LoopSignal};
use calloop_wayland_source::WaylandSource;
use i_slint_core::api::LogicalPosition;
use i_slint_core::data_transfer::DataTransfer;
use i_slint_core::input::BackendDragEvent;
use i_slint_core::items::{AllowedDragActions, DragAction, DropEvent};
use i_slint_core::window::WindowInner;
use porcelain_theme::{Palette, dock, font, space};
use porcelain_ui::paint::{self, TextStyle};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use slint::ComponentHandle as _;
use smithay_client_toolkit::compositor::{CompositorHandler, CompositorState};
use smithay_client_toolkit::data_device_manager::data_device::{DataDevice, DataDeviceHandler};
use smithay_client_toolkit::data_device_manager::data_offer::{DataOfferHandler, DragOffer};
use smithay_client_toolkit::data_device_manager::data_source::{DataSourceHandler, DragSource};
use smithay_client_toolkit::data_device_manager::{DataDeviceManagerState, WritePipe};
use smithay_client_toolkit::dispatch2::Dispatch2;
use smithay_client_toolkit::output::{OutputHandler, OutputState};
use smithay_client_toolkit::registry::{ProvidesRegistryState, RegistryState};
use smithay_client_toolkit::seat::pointer::BTN_LEFT;
use smithay_client_toolkit::seat::{Capability, SeatHandler, SeatState};
use smithay_client_toolkit::shm::slot::SlotPool;
use smithay_client_toolkit::shm::{Shm, ShmHandler};
use smithay_client_toolkit::{delegate_dispatch2, delegate_registry, registry_handlers};
use wayland_client::globals::registry_queue_init;
use wayland_client::protocol::wl_data_device_manager::DndAction;
use wayland_client::protocol::{
    wl_data_device, wl_data_source, wl_output, wl_pointer, wl_seat, wl_shm, wl_surface,
};
use wayland_client::{Connection, EventQueue, Proxy as _, QueueHandle, WEnum};

use crate::ui;

/// How files are written down for other programs.
const LIST: &str = "text/uri-list";
/// How long another program may take to say what it carries, and how much it may say.
const PATIENCE: Duration = Duration::from_millis(500); // not a design value
const MOST: usize = 16 * 1024 * 1024; // not a design value

/// What the window tells the thread.
enum Tell {
    /// These are being dragged in the window.
    Carry(Carry),
    LetGo,
    /// What would happen to those that are over the window.
    Would(DragAction),
    /// They were dropped, and this happened.
    Did(DragAction),
    Stop,
}

pub struct Carry {
    pub paths: Vec<PathBuf>,
    pub label: String,
    pub look: Palette,
    /// The window's size. `None`: the system takes over at once.
    pub inside: Option<(f64, f64)>,
    pub scale: f64,
}

/// What the thread tells the window.
#[derive(Debug, Clone, PartialEq)]
pub enum Over {
    /// The system has what was dragged in the window.
    Taken,
    /// Files are over the window.
    Came {
        paths: Vec<PathBuf>,
        /// They can be moved, not only copied.
        moves: bool,
    },
    At(f32, f32),
    Dropped,
    Gone,
}

/// For as long as this is there. It has to go before the window's connection does.
pub struct Drags {
    tell: Sender<Tell>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Drags {
    fn drop(&mut self) {
        if self.tell.send(Tell::Stop).is_ok()
            && let Some(thread) = self.thread.take()
        {
            let _ = thread.join();
        }
    }
}

impl Drags {
    /// `window` is what the mouse may be over already: the compositor says where it is only when it
    /// comes to a window. `over` runs on another thread.
    pub fn follow(
        connection: Connection,
        window: Option<wl_surface::WlSurface>,
        over: impl Fn(Over) + Send + 'static,
    ) -> anyhow::Result<Self> {
        let (tell, told) = channel::channel();
        let (globals, queue) = registry_queue_init::<App>(&connection)?;
        let queue: EventQueue<App> = queue;
        let qh = queue.handle();
        let shm = Shm::bind(&globals, &qh)?;
        let app = App {
            registry: RegistryState::new(&globals),
            seats: SeatState::new(&globals, &qh),
            outputs: OutputState::new(&globals, &qh),
            compositor: CompositorState::bind(&globals, &qh)?,
            manager: DataDeviceManagerState::bind(&globals, &qh)?,
            pool: SlotPool::new(4096, &shm)?,
            shm,
            device: None,
            pointer: None,
            under: window,
            pressed: None,
            carry: None,
            dragged: None,
            offer: None,
            qh,
            tell: Box::new(over),
            stop: None,
        };
        let thread = thread::Builder::new()
            .name("drags".into())
            .spawn(move || {
                if let Err(err) = listen(connection, queue, told, app) {
                    log::warn!("no more dragging between windows: {err:#}");
                }
            })
            .context("can't start a thread")?;
        Ok(Self {
            tell,
            thread: Some(thread),
        })
    }

    pub fn carry(&self, carry: Carry) {
        let _ = self.tell.send(Tell::Carry(carry));
    }

    pub fn let_go(&self) {
        let _ = self.tell.send(Tell::LetGo);
    }

    pub fn would(&self, action: DragAction) {
        let _ = self.tell.send(Tell::Would(action));
    }

    pub fn did(&self, action: DragAction) {
        let _ = self.tell.send(Tell::Did(action));
    }
}

/// Gives the window what the system says about a drag, as if it had been one inside of it. Says what
/// would happen, or what did.
pub fn pass(window: &ui::FilesWindow, over: &Over, moves: bool) -> DragAction {
    thread_local! {
        static AT: std::cell::Cell<(f32, f32)> = const { std::cell::Cell::new((0., 0.)) };
    }
    let allowed = AllowedDragActions {
        copy: true,
        move_: moves,
        link: false,
    };
    let event = |(x, y): (f32, f32)| {
        let mut event = DropEvent::default();
        event.data = DataTransfer::from(slint::SharedString::from("files"));
        event.position = LogicalPosition::new(x, y);
        event.proposed_action = match moves {
            true => DragAction::Move,
            false => DragAction::Copy,
        };
        event
    };
    let event = match over {
        Over::Came { .. } | Over::Taken => return DragAction::None,
        Over::At(x, y) => {
            AT.set((*x, *y));
            BackendDragEvent::Move {
                event: event((*x, *y)),
                allowed,
            }
        }
        Over::Dropped => BackendDragEvent::Drop {
            event: event(AT.get()),
            allowed,
        },
        Over::Gone => BackendDragEvent::Leave,
    };
    let done = WindowInner::from_pub(window.window()).process_drag_event(event);
    done.unwrap_or(DragAction::None)
}

// ---- The thread

struct App {
    registry: RegistryState,
    seats: SeatState,
    outputs: OutputState,
    compositor: CompositorState,
    shm: Shm,
    pool: SlotPool,
    manager: DataDeviceManagerState,
    device: Option<DataDevice>,
    pointer: Option<wl_pointer::WlPointer>,
    /// What the mouse is over.
    under: Option<wl_surface::WlSurface>,
    /// The last press: where, and its number.
    pressed: Option<(wl_surface::WlSurface, u32)>,
    carry: Option<Carry>,
    /// Ours, which the system has now.
    dragged: Option<Dragged>,
    /// What is over the window. The files are there once the other program said which.
    offer: Option<Offer>,
    qh: QueueHandle<Self>,
    tell: Box<dyn Fn(Over) + Send>,
    stop: Option<LoopSignal>,
}

struct Dragged {
    _source: DragSource,
    paths: Vec<PathBuf>,
    _label: Option<wl_surface::WlSurface>,
}

struct Offer {
    offer: DragOffer,
    dropped: bool,
}

fn listen(
    connection: Connection,
    queue: EventQueue<App>,
    told: Channel<Tell>,
    mut app: App,
) -> anyhow::Result<()> {
    let mut events: EventLoop<'static, App> = EventLoop::try_new()?;
    let handle = events.handle();
    WaylandSource::new(connection, queue)
        .insert(handle.clone())
        .map_err(|err| err.error)?;
    handle
        .insert_source(told, |event, (), app: &mut App| {
            if let channel::Event::Msg(tell) = event {
                app.hear(tell);
            }
        })
        .map_err(|err| err.error)?;
    app.stop = Some(events.get_signal());
    events.run(None, &mut app, |_| {})?;
    Ok(())
}

impl App {
    fn hear(&mut self, tell: Tell) {
        match tell {
            Tell::Carry(carry) => {
                let at_once = carry.inside.is_none();
                self.carry = Some(carry);
                if at_once {
                    self.start();
                }
            }
            Tell::LetGo => self.carry = None,
            Tell::Would(action) => self.answer(action),
            Tell::Did(action) => {
                if let Some(offer) = self.offer.take_if(|offer| offer.dropped) {
                    if action != DragAction::None {
                        offer.offer.finish();
                    }
                    offer.offer.destroy();
                }
            }
            Tell::Stop => {
                if let Some(stop) = &self.stop {
                    stop.stop();
                }
            }
        }
    }

    fn answer(&self, action: DragAction) {
        let Some(offer) = self.offer.as_ref().filter(|offer| !offer.dropped) else {
            return;
        };
        let action = match action {
            DragAction::Move => DndAction::Move,
            DragAction::Copy => DndAction::Copy,
            _ => DndAction::None,
        };
        let takes = action != DndAction::None;
        let offer = &offer.offer;
        offer.accept_mime_type(offer.serial, takes.then(|| LIST.to_owned()));
        offer.set_actions(action, action);
    }

    /// The system takes the drag over.
    fn start(&mut self) {
        let (Some(carry), Some(device)) = (self.carry.take(), &self.device) else {
            return;
        };
        let Some((surface, serial)) = &self.pressed else {
            return;
        };
        let actions = DndAction::Move | DndAction::Copy;
        let source = self
            .manager
            .create_drag_and_drop_source(&self.qh, [LIST], actions);
        let label = self.compositor.create_surface(&self.qh);
        source.start_drag(device, surface, Some(&label), *serial);
        (self.tell)(Over::Taken);
        let label = draw(&mut self.pool, &label, &carry)
            .inspect_err(|err| log::warn!("no label for what is dragged: {err:#}"))
            .map(|()| label)
            .ok();
        self.dragged = Some(Dragged {
            _source: source,
            paths: carry.paths,
            _label: label,
        });
    }

    fn end(&mut self) {
        if let Some(Dragged {
            _label: Some(label),
            ..
        }) = self.dragged.take()
        {
            label.destroy();
        }
    }

    /// Which files are over the window. Ours are known; another program is asked.
    fn paths(&self, offer: &DragOffer) -> Option<Vec<PathBuf>> {
        if let Some(dragged) = &self.dragged {
            return Some(dragged.paths.clone());
        }
        offer
            .with_mime_types(|kinds| kinds.iter().any(|kind| kind == LIST))
            .then_some(())?;
        let mut pipe =
            std::fs::File::from(std::os::fd::OwnedFd::from(offer.receive(LIST.into()).ok()?));
        self.device.as_ref()?;
        let connection = Connection::from_backend(offer.surface.backend().upgrade()?);
        connection.flush().ok()?;
        let (start, mut text, mut part) = (Instant::now(), Vec::new(), [0; 4096]);
        while text.len() <= MOST {
            let left = PATIENCE.checked_sub(start.elapsed())?;
            let left = Timespec::try_from(left).ok()?;
            let mut ready = [PollFd::from_borrowed_fd(pipe.as_fd(), PollFlags::IN)];
            if poll(&mut ready, Some(&left)).ok()? == 0 {
                return None;
            }
            match pipe.read(&mut part).ok()? {
                0 => return Some(read_list(&text)).filter(|paths| !paths.is_empty()),
                n => text.extend_from_slice(&part[..n]),
            }
        }
        None
    }
}

/// The label at the mouse, as the design kit draws it inside a window.
fn draw(pool: &mut SlotPool, on: &wl_surface::WlSurface, carry: &Carry) -> anyhow::Result<()> {
    // Its picture has whole pixels for each point: niri makes it fit.
    let scale = carry.scale.ceil().max(1.);
    let small = TextStyle::default();
    let text = paint::text(&carry.label, font::SMALL, scale, carry.look.text, small)?;
    let height = dock::LABEL_HEIGHT;
    let width = f64::from(text.image.width()) / scale + 2. * space::MEDIUM;
    // The buffer's size is a multiple of the scale.
    let width = width.ceil();
    let picture = paint::label(width, height, scale, &text, &carry.look)?;
    let (wide, high) = (picture.width(), picture.height());
    let (buffer, canvas) = pool.create_buffer(wide, high, wide * 4, wl_shm::Format::Argb8888)?;
    let stride = picture.stride() as usize;
    picture.with_data(|data| {
        for (row, line) in canvas.chunks_exact_mut(wide as usize * 4).enumerate() {
            line.copy_from_slice(&data[row * stride..][..line.len()]);
        }
    })?;
    let away = space::MEDIUM as i32;
    if on.version() >= 5 {
        on.offset(away, away);
    }
    on.set_buffer_scale(scale as i32);
    on.damage_buffer(0, 0, wide, high);
    buffer.attach_to(on)?;
    on.commit();
    Ok(())
}

// ---- Files as other programs write them down

fn write_list(paths: &[PathBuf]) -> Vec<u8> {
    let mut text = Vec::new();
    for path in paths {
        text.extend_from_slice(b"file://");
        for &byte in path.as_os_str().as_bytes() {
            if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
                text.push(byte);
            } else {
                let _ = write!(text, "%{byte:02X}");
            }
        }
        text.extend_from_slice(b"\r\n");
    }
    text
}

/// Only files that are on this computer.
fn read_list(text: &[u8]) -> Vec<PathBuf> {
    let lines = text.split(|&byte| byte == b'\n' || byte == b'\r');
    let path = |line: &[u8]| {
        let rest = line.strip_prefix(b"file://")?;
        let slash = rest.iter().position(|&byte| byte == b'/')?;
        // A name before it would be another computer.
        if !matches!(&rest[..slash], b"" | b"localhost") {
            return None;
        }
        let (mut path, mut rest) = (Vec::new(), &rest[slash..]);
        while let Some((&byte, more)) = rest.split_first() {
            rest = more;
            let code = (byte == b'%').then(|| more.get(..2)).flatten();
            let code = code.and_then(|code| std::str::from_utf8(code).ok());
            match code.and_then(|code| u8::from_str_radix(code, 16).ok()) {
                Some(code) => {
                    path.push(code);
                    rest = &more[2..];
                }
                None => path.push(byte),
            }
        }
        (!path.contains(&0)).then(|| PathBuf::from(OsStr::from_bytes(&path)))
    };
    lines.filter_map(path).collect()
}

// ---- Wayland

impl DataDeviceHandler for App {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_data_device::WlDataDevice,
        x: f64,
        y: f64,
        _: &wl_surface::WlSurface,
    ) {
        let offer = self.device.as_ref().and_then(|it| it.data().drag_offer());
        let Some(offer) = offer else { return };
        let Some(paths) = self.paths(&offer) else {
            offer.accept_mime_type(offer.serial, None);
            return;
        };
        let moves = self.dragged.is_some() || offer.source_actions.contains(DndAction::Move);
        self.offer = Some(Offer {
            offer,
            dropped: false,
        });
        (self.tell)(Over::Came { paths, moves });
        (self.tell)(Over::At(x as f32, y as f32));
    }

    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_data_device::WlDataDevice) {
        // After a drop as well, and then the offer is still needed.
        if self.offer.take_if(|offer| !offer.dropped).is_some() {
            (self.tell)(Over::Gone);
        }
    }

    fn motion(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_data_device::WlDataDevice,
        x: f64,
        y: f64,
    ) {
        if self.offer.is_some() {
            (self.tell)(Over::At(x as f32, y as f32));
        }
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
        if let Some(offer) = &mut self.offer {
            offer.dropped = true;
            (self.tell)(Over::Dropped);
        }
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

impl DataSourceHandler for App {
    fn accept_mime(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_data_source::WlDataSource,
        _: Option<String>,
    ) {
    }

    fn send_request(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_data_source::WlDataSource,
        _: String,
        pipe: WritePipe,
    ) {
        let Some(dragged) = &self.dragged else {
            return;
        };
        let text = write_list(&dragged.paths);
        // The other program may read slowly.
        thread::spawn(move || {
            let mut pipe = std::fs::File::from(std::os::fd::OwnedFd::from(pipe));
            let _ = pipe.write_all(&text);
        });
    }

    fn cancelled(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_data_source::WlDataSource,
    ) {
        self.end();
    }

    fn dnd_dropped(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_data_source::WlDataSource,
    ) {
    }

    fn dnd_finished(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_data_source::WlDataSource,
    ) {
        self.end();
    }

    fn action(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_data_source::WlDataSource,
        _: DndAction,
    ) {
    }
}

/// Not the toolkit's: that one leaves out everything until the mouse comes to the window, and it may
/// be there already.
struct Mouse;

impl Dispatch2<wl_pointer::WlPointer, App> for Mouse {
    fn event(
        &self,
        app: &mut App,
        _: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        _: &Connection,
        _: &QueueHandle<App>,
    ) {
        match event {
            wl_pointer::Event::Enter { surface, .. } => app.under = Some(surface),
            wl_pointer::Event::Button {
                button: BTN_LEFT,
                serial,
                state,
                ..
            } => {
                if state == WEnum::Value(wl_pointer::ButtonState::Pressed) {
                    app.pressed = app.under.clone().map(|surface| (surface, serial));
                } else {
                    app.pressed = None;
                    app.carry = None;
                }
            }
            wl_pointer::Event::Motion {
                surface_x: x,
                surface_y: y,
                ..
            } => {
                let inside = app.carry.as_ref().and_then(|carry| carry.inside);
                if inside.is_some_and(|(w, h)| x < 0. || y < 0. || x >= w || y >= h) {
                    app.start();
                }
            }
            _ => {}
        }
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
        if capability == Capability::Pointer && self.pointer.is_none() {
            self.device = Some(self.manager.get_data_device(qh, &seat));
            self.pointer = Some(seat.get_pointer(qh, Mouse));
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
            pointer.release();
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl CompositorHandler for App {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: i32,
    ) {
    }

    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }

    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {}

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

impl ShmHandler for App {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_name_survives_the_list() {
        let odd = OsStr::from_bytes(b"/home/x/\xffodd #1 100%\n.txt");
        let paths = [PathBuf::from(odd), "/tmp/ž y".into()];
        let text = write_list(&paths);
        assert!(text.ends_with(b"/tmp/%C5%BE%20y\r\n"));
        assert_eq!(read_list(&text), paths);
    }

    #[test]
    fn only_files_of_this_computer_count() {
        let text = b"# made by someone\r\nfile://localhost/a%20b\nhttps://example.org/c\n\
            file://elsewhere/d\nfile:///e%zz%\nfile:///f%00\n";
        let expected = ["/a b", "/e%zz%"].map(PathBuf::from);
        assert_eq!(read_list(text), expected);
    }
}
