//! The window on the screen: a popup of an invisible 2 by 2 pixel layer surface on the overlay
//! layer, like the shell's banner, so niri gives it the glass of menus and fades it in and out.
//! The invisible surface has the keyboard, and drawing is done without the graphics chip.

use std::io::Read as _;
use std::os::unix::net::UnixStream;
use std::rc::Rc;
use std::time::{Duration, Instant};

use anyhow::Context as _;
use calloop::generic::Generic;
use calloop::timer::{TimeoutAction, Timer};
use calloop::{EventLoop, Interest, LoopHandle, Mode, PostAction, RegistrationToken};
use calloop_wayland_source::WaylandSource;
use porcelain_kit::art;
use porcelain_password::helper::Said;
use porcelain_password::people::{Person, asked, person};
use porcelain_password::question::{End, Question};
use porcelain_password::seal;
use porcelain_password::secret::{wipe, wipe_text};
use porcelain_theme::motion;
use slint::platform::software_renderer::{
    MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType, TargetPixel,
};
use slint::platform::{Key, Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{ComponentHandle as _, LogicalPosition, PhysicalSize, PlatformError, SharedString};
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
    KeyEvent, KeyboardHandler, Keymap, Keysym, Modifiers, RawModifiers, RepeatInfo,
};
use smithay_client_toolkit::seat::pointer::cursor_shape::CursorShapeManager;
use smithay_client_toolkit::seat::pointer::{
    BTN_LEFT, PointerEvent, PointerEventKind, PointerHandler,
};
use smithay_client_toolkit::seat::{Capability, SeatHandler, SeatState};
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shell::wlr_layer::{
    KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
    LayerSurfaceConfigure,
};
use smithay_client_toolkit::shell::xdg::XdgPositioner;
use smithay_client_toolkit::shell::xdg::popup::{Popup, PopupConfigure, PopupHandler};
use smithay_client_toolkit::shm::slot::SlotPool;
use smithay_client_toolkit::shm::{Shm, ShmHandler};
use smithay_client_toolkit::{delegate_dispatch2, delegate_registry, registry_handlers};
use wayland_client::globals::registry_queue_init;
use wayland_client::protocol::wl_data_device_manager::DndAction;
use wayland_client::protocol::{
    wl_data_device, wl_keyboard, wl_output, wl_pointer, wl_seat, wl_shm, wl_surface,
};
use wayland_client::{Connection, Proxy, QueueHandle};
use wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::Shape;
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1;
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_v1::{
    self, WpFractionalScaleV1,
};
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;
use wayland_protocols::xdg::shell::client::{xdg_positioner, xdg_wm_base};

use crate::check::Check;
use crate::keys::{Edit, Typed};
use crate::watch::{self, Watch};
use crate::{Art, Colors, PasswordWindow, Theme};

/// The layer-shell namespace. niri's layer-rule matches it for the glass; it gives no rights.
const NAMESPACE: &str = "porcelain-password";

/// The invisible surface it hangs from. Even, so the window sits in the exact middle.
const ANCHOR: i32 = 2;

/// How long the invisible surface stays for niri to fade the window out, with room for a frame or
/// two that comes late.
const FADE_OUT: Duration =
    Duration::from_millis((motion::POPUP_CLOSE_MS + motion::REDUCED_FADE_MS) as u64);

/// A pixel as Wayland wants it.
#[derive(Clone, Copy, Default)]
#[repr(transparent)]
struct Pixel(u32);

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

struct Desk {
    window: Rc<MinimalSoftwareWindow>,
    start: Instant,
}

impl Platform for Desk {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.window.clone())
    }

    fn duration_since_start(&self) -> Duration {
        self.start.elapsed()
    }
}

struct App {
    registry: RegistryState,
    seats: SeatState,
    outputs: OutputState,
    compositor: CompositorState,
    shm: Shm,
    pool: SlotPool,
    wm_base: WmBase,
    clipboard: Option<(DataDeviceManagerState, DataDevice)>,
    cursors: Option<CursorShapeManager>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
    qh: QueueHandle<Self>,
    handle: LoopHandle<'static, Self>,

    window: Rc<MinimalSoftwareWindow>,
    ui: PasswordWindow,
    layer: LayerSurface,
    fractional: Option<WpFractionalScaleV1>,
    popup: Option<Popup>,
    viewport: Option<WpViewport>,
    pixels: Vec<Pixel>,
    /// Logical size without the shadow, as last asked for.
    size: (i32, i32),
    /// Room for the shadow.
    around: i32,
    scale120: u32,
    moved: u32,
    /// niri agreed to the size, and wants a picture.
    configured: bool,
    frame_pending: bool,
    /// The invisible surface has its picture.
    anchored: bool,

    typed: Typed,
    shows: bool,
    modifiers: Modifiers,
    languages: Vec<String>,
    repeat: RepeatInfo,
    repeating: Option<RegistrationToken>,
    /// A paste that isn't here yet, and the end of our patience with it.
    pasting: Option<[RegistrationToken; 2]>,

    question: Question,
    people: Vec<Person>,
    listener: UnixStream,
    says: calloop::channel::Sender<(u32, Said)>,
    check: Option<Check>,
    tries: u32,
    /// What was typed is on its way.
    checking: bool,
    closing: bool,
    over: bool,
}

pub fn run(question: Question, listener: UnixStream) -> anyhow::Result<()> {
    // SAFETY: can't fail.
    let me = unsafe { libc::getuid() };
    let people = asked(&question.people, me);
    if people.is_empty() {
        anyhow::bail!("nobody can say yes");
    }

    // Only niri's own socket, by its name: never a connection that someone else has made.
    let desktop = std::env::var("WAYLAND_DISPLAY").context("no desktop")?;
    let socket = UnixStream::connect(format!("/run/user/{me}/{desktop}")).context("no desktop")?;
    let conn = Connection::from_socket(socket)?;
    seal::leave_the_group()?;
    let (globals, queue) = registry_queue_init::<App>(&conn)?;
    let qh = queue.handle();
    let mut events: EventLoop<'static, App> = EventLoop::try_new()?;
    let handle = events.handle();
    WaylandSource::new(conn, queue)
        .insert(handle.clone())
        .map_err(|err| err.error)?;

    let window = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
    slint::platform::set_platform(Box::new(Desk {
        window: window.clone(),
        start: Instant::now(),
    }))
    .map_err(|err| anyhow::anyhow!("{err}"))?;
    let ui = PasswordWindow::new()?;
    porcelain_kit::connect!(&ui);
    let theme = ui.global::<Theme>();
    theme.set_dark(question.look.dark);
    theme.set_solid(question.look.solid);
    theme.set_reduce_motion(question.look.calm);
    theme.set_solid_amount(question.look.solid.into());
    // It stays as it opened: the kit's own window would fade over.
    ui.global::<Colors>().set_dark(question.look.dark.into());
    ui.set_asks(question.words.title.as_str().into());
    ui.set_asker(question.words.asker.as_str().into());
    ui.set_text(question.words.text.as_str().into());
    ui.set_button(question.words.button.as_str().into());
    let names: Vec<SharedString> = people.iter().map(|p| p.name.as_str().into()).collect();
    ui.set_people(names.as_slice().into());
    let around = art::shadow_reach().ceil() as i32;
    ui.set_around(around as f32);
    ui.set_hint(hint(&people, person(me).as_ref()));

    let compositor = CompositorState::bind(&globals, &qh)?;
    let layers = LayerShell::bind(&globals, &qh)?;
    let shm = Shm::bind(&globals, &qh)?;
    let viewporter: Option<WpViewporter> = globals.bind(&qh, 1..=1, Ignore).ok();
    let scales: Option<WpFractionalScaleManagerV1> = globals.bind(&qh, 1..=1, Ignore).ok();
    let surface = compositor.create_surface(&qh);
    let fractional = scales
        .filter(|_| viewporter.is_some())
        .map(|scales| scales.get_fractional_scale(&surface, &qh, Ignore));
    // Without an output, niri takes the one in use; without an anchor, its middle.
    let layer = layers.create_layer_surface(&qh, surface, Layer::Overlay, Some(NAMESPACE), None);
    layer.set_size(ANCHOR as u32, ANCHOR as u32);
    layer.set_exclusive_zone(-1);
    layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
    let nothing = Region::new(&compositor)?;
    layer
        .wl_surface()
        .set_input_region(Some(nothing.wl_region()));
    layer.commit();

    let (says, said) = calloop::channel::channel();
    handle
        .insert_source(said, |event, _, app: &mut App| {
            if let calloop::channel::Event::Msg((number, said)) = event {
                app.helper_said(number, said);
            }
        })
        .map_err(|err| err.error)?;
    // The listener has nothing more to say: when it wakes us, the question is off.
    handle
        .insert_source(
            Generic::new(listener.try_clone()?, Interest::READ, Mode::Level),
            |_, _, app| {
                app.close();
                Ok(PostAction::Remove)
            },
        )
        .map_err(|err| err.error)?;

    let clipboard = DataDeviceManagerState::bind(&globals, &qh).ok();
    let seats = SeatState::new(&globals, &qh);
    let clipboard = clipboard.and_then(|manager| {
        let device = manager.get_data_device(&qh, &seats.seats().next()?);
        Some((manager, device))
    });
    let mut app = App {
        registry: RegistryState::new(&globals),
        seats,
        outputs: OutputState::new(&globals, &qh),
        pool: SlotPool::new(4096, &shm)?,
        shm,
        compositor,
        wm_base: WmBase(globals.bind(&qh, 1..=6, Ignore)?),
        clipboard,
        cursors: CursorShapeManager::bind(&globals, &qh).ok(),
        keyboard: None,
        pointer: None,
        qh,
        handle: handle.clone(),
        window,
        layer,
        fractional,
        popup: None,
        viewport: None,
        pixels: Vec::new(),
        size: (0, 0),
        around,
        scale120: 120,
        moved: 0,
        configured: false,
        frame_pending: false,
        anchored: false,
        typed: Typed::default(),
        shows: false,
        modifiers: Modifiers::default(),
        languages: Vec::new(),
        repeat: RepeatInfo::Disable,
        repeating: None,
        pasting: None,
        question,
        people,
        listener,
        says,
        check: None,
        tries: 0,
        checking: false,
        closing: false,
        over: false,
        ui,
    };
    // The last one, so that it's told last before a rest.
    handle
        .insert_source(Watch(watch::WORK), |_, _, _| {})
        .map_err(|err| err.error)?;
    app.connect();
    app.open(viewporter.as_ref())?;
    app.start_check();

    while !app.over {
        slint::platform::update_timers_and_animations();
        app.fit();
        app.draw();
        // While something moves, niri says when to draw next.
        let wait = if app.frame_pending {
            None
        } else {
            slint::platform::duration_until_next_timer_update()
        };
        events.dispatch(wait, &mut app)?;
    }
    Ok(())
}

/// What the empty field says.
fn hint(people: &[Person], me: Option<&Person>) -> SharedString {
    match people {
        [only] if Some(only) != me => format!("{}’s password", only.name).into(),
        _ => "Password".into(),
    }
}

/// Something the person clicked, for the next round of the loop.
enum Click {
    Allow,
    Cancel,
    Show,
    Person,
}

// ---- The question

impl App {
    fn connect(&self) {
        let (send, clicks) = calloop::channel::channel();
        let clicked = |click: fn() -> Click| {
            let send = send.clone();
            move || drop(send.send(click()))
        };
        self.ui.on_allow(clicked(|| Click::Allow));
        self.ui.on_cancel(clicked(|| Click::Cancel));
        self.ui.on_show_clicked(clicked(|| Click::Show));
        self.ui.on_person_picked(clicked(|| Click::Person));
        let source = self
            .handle
            .insert_source(clicks, |event, _, app: &mut App| {
                let calloop::channel::Event::Msg(click) = event else {
                    return;
                };
                match click {
                    Click::Allow => app.allow(),
                    Click::Cancel => app.end(End::Cancelled),
                    Click::Show => {
                        app.shows = !app.shows;
                        app.show_typed();
                        app.ui.invoke_type();
                    }
                    Click::Person => {
                        app.stop_pasting();
                        drop(app.typed.take());
                        app.show_typed();
                        app.ui.set_wrong(false);
                        app.ui.set_news("".into());
                        app.start_check();
                        app.ui.invoke_type();
                    }
                }
            });
        if source.is_err() {
            eprintln!("the buttons don't work");
        }
    }

    /// Lets polkit's helper begin: it says at once if the system won't take a password now.
    fn start_check(&mut self) {
        let person = &self.people[self.ui.get_person() as usize % self.people.len()];
        self.tries += 1;
        self.check = Some(Check::start(
            self.tries,
            &person.login,
            &self.question.cookie,
            self.says.clone(),
        ));
    }

    fn allow(&mut self) {
        if self.checking || self.closing || self.typed.is_empty() {
            return;
        }
        self.stop_pasting();
        self.checking = true;
        self.ui.set_checking(true);
        self.ui.set_wrong(false);
        self.ui.set_news("".into());
        match &self.check {
            Some(check) if check.waits => self.give(),
            // It gets it as soon as it asks.
            Some(_) => {}
            None => self.start_check(),
        }
    }

    fn give(&mut self) {
        // The dots stay until there is an answer.
        self.show_typed();
        let secret = self.typed.take();
        if let Some(check) = &mut self.check {
            check.give(secret);
        }
    }

    fn helper_said(&mut self, number: u32, said: Said) {
        let Some(check) = self.check.as_mut().filter(|check| check.number == number) else {
            return;
        };
        if self.closing {
            return;
        }
        match said {
            Said::Hidden(name) | Said::Seen(name) => {
                let another = check.given;
                check.waits = true;
                if another {
                    // The system wants more than the password, like a code.
                    self.ui.set_hint(name.trim_end_matches(':').into());
                    self.type_again();
                } else if self.checking {
                    self.give();
                }
            }
            Said::Info(text) => {
                check.told |= check.given;
                let before = self.ui.get_news();
                // A new try can begin with what the last one ended with.
                if before.is_empty() {
                    self.ui.set_news(text.into());
                } else if !before.lines().any(|line| line == text) {
                    self.ui.set_news(format!("{before}\n{text}").into());
                }
            }
            Said::Right => self.end(End::Given),
            Said::Wrong => {
                let (given, told) = (check.given, check.told);
                self.check = None;
                self.type_again();
                if given {
                    // If the system gave another reason, that is it.
                    self.ui.set_wrong(!told);
                    self.start_check();
                } else if self.ui.get_news().is_empty() {
                    self.ui
                        .set_news("The password can’t be checked right now.".into());
                }
            }
        }
    }

    fn type_again(&mut self) {
        self.checking = false;
        self.ui.set_checking(false);
        drop(self.typed.take());
        self.show_typed();
        self.ui.invoke_type();
    }

    fn show_typed(&self) {
        let (before, after) = self.typed.seen(self.shows);
        self.ui.set_before(before.as_str().into());
        self.ui.set_after(after.as_str().into());
        self.ui.set_all_chosen(self.typed.all_chosen());
        self.ui.set_shows(self.shows);
        wipe_text(before);
        wipe_text(after);
    }

    /// Tells the listener, and goes.
    fn end(&mut self, end: End) {
        if !self.closing {
            // If the listener is gone, there is nobody to tell.
            let _ = end.send(&mut self.listener);
            self.close();
        }
    }

    fn close(&mut self) {
        if self.closing {
            return;
        }
        self.closing = true;
        drop(self.typed.take());
        self.check = None;
        self.stop_repeating();
        self.stop_pasting();
        if let Some(viewport) = self.viewport.take() {
            viewport.destroy();
        }
        // niri fades it out, which needs the invisible surface a bit longer. That lets go of the
        // keyboard at once.
        self.popup = None;
        self.layer
            .set_keyboard_interactivity(KeyboardInteractivity::None);
        self.layer.commit();
        let timer = Timer::from_duration(FADE_OUT);
        let source = self.handle.insert_source(timer, |_, _, app: &mut App| {
            app.over = true;
            TimeoutAction::Drop
        });
        self.over = source.is_err();
    }
}

// ---- The keyboard

impl App {
    fn key(&mut self, mut event: KeyEvent) {
        self.stop_repeating();
        self.stop_pasting();
        self.press(&event);
        if let Some(text) = event.utf8.take() {
            wipe_text(text);
        }
    }

    fn press(&mut self, event: &KeyEvent) {
        if self.closing {
            return;
        }
        let Modifiers {
            ctrl,
            alt,
            shift,
            logo,
            ..
        } = self.modifiers;
        match event.keysym {
            Keysym::Escape => return self.end(End::Cancelled),
            Keysym::Tab | Keysym::ISO_Left_Tab => {
                self.ui.global::<Theme>().set_keyboard(true);
                let back = shift || event.keysym == Keysym::ISO_Left_Tab;
                return self.pass_on(if back { Key::Backtab } else { Key::Tab }.into());
            }
            _ => {}
        }
        if !self.ui.get_typing() {
            // The buttons and the accounts.
            let key: SharedString = match event.keysym {
                Keysym::Return | Keysym::KP_Enter => Key::Return.into(),
                Keysym::space => " ".into(),
                _ => return,
            };
            return self.pass_on(key);
        }
        if self.checking {
            return;
        }
        let edit = match event.keysym {
            Keysym::Return | Keysym::KP_Enter => return self.allow(),
            Keysym::Insert if shift => return self.paste(),
            Keysym::v | Keysym::V if ctrl => return self.paste(),
            Keysym::a | Keysym::A if ctrl => Edit::All,
            Keysym::u | Keysym::U if ctrl => Edit::Clear,
            Keysym::BackSpace if ctrl => Edit::Clear,
            Keysym::BackSpace => Edit::Back,
            Keysym::Delete | Keysym::KP_Delete => Edit::Delete,
            Keysym::Left | Keysym::KP_Left => Edit::Left,
            Keysym::Right | Keysym::KP_Right => Edit::Right,
            Keysym::Home | Keysym::KP_Home => Edit::Start,
            Keysym::End | Keysym::KP_End => Edit::End,
            _ => {
                if !ctrl
                    && !alt
                    && !logo
                    && let Some(text) = &event.utf8
                {
                    self.insert(text);
                }
                return;
            }
        };
        self.edit(edit);
        if matches!(edit, Edit::Back | Edit::Delete | Edit::Left | Edit::Right) {
            self.repeat(edit);
        }
    }

    fn pass_on(&self, text: SharedString) {
        let window = self.ui.window();
        window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        window.dispatch_event(WindowEvent::KeyReleased { text });
    }

    fn insert(&mut self, text: &str) {
        if text.is_empty() || text.chars().any(char::is_control) {
            return;
        }
        self.typed.insert(text);
        self.ui.set_wrong(false);
        self.show_typed();
    }

    fn edit(&mut self, edit: Edit) {
        self.typed.edit(edit);
        self.show_typed();
    }

    /// Only the keys that move and delete repeat: letters that nobody can see shouldn't.
    fn repeat(&mut self, edit: Edit) {
        let RepeatInfo::Repeat { rate, delay } = self.repeat else {
            return;
        };
        let step = Duration::from_secs(1) / rate.get(); // not a design value
        let timer = Timer::from_duration(Duration::from_millis(delay.into()));
        self.repeating = self
            .handle
            .insert_source(timer, move |_, _, app: &mut App| {
                app.edit(edit);
                TimeoutAction::ToDuration(step)
            })
            .ok();
    }

    fn stop_repeating(&mut self) {
        if let Some(token) = self.repeating.take() {
            self.handle.remove(token);
        }
    }

    /// For passwords from a password manager. The program that has it can take its time, so a late
    /// answer doesn't count: it would land in the middle of what is typed by then.
    fn paste(&mut self) {
        let Some(offer) = self
            .clipboard
            .as_ref()
            .and_then(|(_, device)| device.data().selection_offer())
        else {
            return;
        };
        let kind = offer.with_mime_types(|kinds| {
            ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"]
                .into_iter()
                .find(|kind| kinds.iter().any(|k| k == kind))
        });
        let Some(pipe) = kind.and_then(|kind| offer.receive(kind.to_owned()).ok()) else {
            return;
        };
        let mut text = Pasting(Vec::with_capacity(PASTED_MOST));
        let source = self
            .handle
            .insert_source(pipe, move |_, pipe, app: &mut App| {
                match read_pasted(pipe, &mut text.0) {
                    Pasted::More => return PostAction::Continue,
                    Pasted::All => {
                        if let Ok(words) = std::str::from_utf8(&text.0) {
                            app.insert(words.trim_end_matches(['\r', '\n']));
                        }
                    }
                    Pasted::TooMuch => {}
                }
                app.stop_pasting();
                PostAction::Continue
            });
        let Ok(source) = source else {
            return eprintln!("can't paste");
        };
        let timer = Timer::from_duration(PASTE_PATIENCE);
        let end = self.handle.insert_source(timer, |_, _, app: &mut App| {
            app.stop_pasting();
            TimeoutAction::Drop
        });
        match end {
            Ok(end) => self.pasting = Some([source, end]),
            Err(_) => self.handle.remove(source),
        }
    }

    fn stop_pasting(&mut self) {
        for source in self.pasting.take().into_iter().flatten() {
            self.handle.remove(source);
        }
    }
}

/// Longer than any password.
const PASTED_MOST: usize = 4096;
/// How long a paste may take.
const PASTE_PATIENCE: Duration = Duration::from_secs(2); // not a design value

/// What came of a paste so far. Wiped however it ends.
struct Pasting(Vec<u8>);

impl Drop for Pasting {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}

enum Pasted {
    More,
    All,
    TooMuch,
}

fn read_pasted(pipe: &mut calloop::generic::NoIoDrop<std::fs::File>, text: &mut Vec<u8>) -> Pasted {
    let mut part = [0; 512];
    // SAFETY: the file isn't closed or replaced, only read.
    let read = unsafe { pipe.get_mut() }.read(&mut part);
    let result = match read {
        Ok(0) => Pasted::All,
        // It has all its room from the start, so it never moves and leaves a copy.
        Ok(n) if text.len() + n <= PASTED_MOST => {
            text.extend_from_slice(&part[..n]);
            Pasted::More
        }
        Ok(_) => Pasted::TooMuch,
        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => Pasted::More,
        Err(_) => Pasted::TooMuch,
    };
    wipe(&mut part);
    result
}

/// The names of the keyboard's languages, from its keymap: `name[1]="English (US)";`.
fn languages(keymap: &str) -> Vec<String> {
    keymap
        .lines()
        .filter_map(|line| line.trim().strip_prefix("name["))
        .filter_map(|line| Some(line.split_once("]=\"")?.1.split_once('"')?.0.to_owned()))
        .collect()
}

// ---- The picture

impl App {
    fn scale(&self) -> f32 {
        self.scale120 as f32 / 120.
    }

    fn card(&self) -> (i32, i32) {
        (
            self.ui.get_card_width() as i32,
            self.ui.get_card_height() as i32,
        )
    }

    fn positioner(&self) -> anyhow::Result<XdgPositioner> {
        let positioner = XdgPositioner::new(&self.wm_base)?;
        positioner.set_size(self.size.0, self.size.1);
        positioner.set_anchor_rect(0, 0, ANCHOR, ANCHOR);
        positioner.set_anchor(xdg_positioner::Anchor::None);
        positioner.set_gravity(xdg_positioner::Gravity::None);
        Ok(positioner)
    }

    fn open(&mut self, viewporter: Option<&WpViewporter>) -> anyhow::Result<()> {
        self.ui.show()?;
        self.ui
            .window()
            .dispatch_event(WindowEvent::WindowActiveChanged(true));
        self.ui.invoke_type();
        self.size = self.card();
        self.resize();
        let surface = self.compositor.create_surface(&self.qh);
        let positioner = self.positioner()?;
        let popup = Popup::from_surface(None, &positioner, &self.qh, surface, &self.wm_base)
            .context("no popup")?;
        self.layer.get_popup(popup.xdg_popup());
        self.viewport = viewporter.map(|v| v.get_viewport(popup.wl_surface(), &self.qh, Ignore));
        popup.wl_surface().commit();
        self.popup = Some(popup);
        Ok(())
    }

    /// Size and scale for Slint, and a shadow that fits.
    fn resize(&mut self) {
        let scale = self.scale();
        let window = self.ui.window();
        window.dispatch_event(WindowEvent::ScaleFactorChanged {
            scale_factor: scale,
        });
        let (width, height) = self.pixel_size();
        window.set_size(PhysicalSize::new(width as u32, height as u32));
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        self.ui
            .set_shadow(art::shadow(w, h, self.ui.get_card_radius(), scale));
        self.pixels = vec![Pixel(0); (width * height) as usize];
        window.request_redraw();
    }

    /// With the shadow, in the screen's pixels.
    fn pixel_size(&self) -> (i32, i32) {
        let physical = |v: i32| ((v + 2 * self.around) * self.scale120 as i32 + 60) / 120;
        (physical(self.size.0), physical(self.size.1))
    }

    /// Asks niri for another size when there is more or less to say.
    fn fit(&mut self) {
        let card = self.card();
        if card == self.size || self.popup.is_none() {
            return;
        }
        self.size = card;
        self.resize();
        let positioner = self.positioner();
        if let (Some(popup), Ok(positioner)) = (&self.popup, positioner) {
            self.moved += 1;
            popup.reposition(&positioner, self.moved);
            // Drawn once niri agrees.
            self.configured = false;
        }
    }

    fn draw(&mut self) {
        let (width, height) = self.pixel_size();
        let Some(popup) = &self.popup else {
            return;
        };
        if !self.configured || self.frame_pending || !self.anchored {
            return;
        }
        let mut changed = None;
        self.window.draw_if_needed(|renderer| {
            changed = Some(renderer.render(&mut self.pixels, width as usize));
        });
        let Some(changed) = changed else {
            return;
        };
        let surface = popup.wl_surface();
        let buffer = self
            .pool
            .create_buffer(width, height, width * 4, wl_shm::Format::Argb8888);
        let (buffer, canvas) = match buffer {
            Ok(new) => new,
            Err(err) => {
                eprintln!("can't draw: {err}");
                return;
            }
        };
        for (to, from) in canvas.as_chunks_mut::<4>().0.iter_mut().zip(&self.pixels) {
            *to = from.0.to_le_bytes();
        }
        for (at, size) in changed.iter() {
            surface.damage_buffer(at.x, at.y, size.width as i32, size.height as i32);
        }
        match &self.viewport {
            Some(viewport) => viewport
                .set_destination(self.size.0 + 2 * self.around, self.size.1 + 2 * self.around),
            None => surface.set_buffer_scale((self.scale120 / 120).max(1) as i32),
        }
        // Its geometry, which niri's glass follows, is without the shadow. So are clicks.
        let (x, y) = (self.around, self.around);
        popup
            .xdg_surface()
            .set_window_geometry(x, y, self.size.0, self.size.1);
        if let Ok(region) = Region::new(&self.compositor) {
            region.add(x, y, self.size.0, self.size.1);
            surface.set_input_region(Some(region.wl_region()));
        }
        surface.frame(&self.qh, FrameCallbackData(surface.clone()));
        self.frame_pending = true;
        if let Err(err) = buffer.attach_to(surface) {
            eprintln!("can't show the picture: {err}");
        }
        surface.commit();
    }

    fn set_scale(&mut self, scale120: u32) {
        if scale120 != self.scale120 && scale120 > 0 {
            self.scale120 = scale120;
            self.resize();
        }
    }
}

// ---- Wayland

impl CompositorHandler for App {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        factor: i32,
    ) {
        // For compositors without wp-fractional-scale.
        if self.fractional.is_none() {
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
    /// Its screen is gone.
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &LayerSurface) {
        self.end(End::Cancelled);
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        layer: &LayerSurface,
        _: LayerSurfaceConfigure,
        _: u32,
    ) {
        if self.anchored {
            return;
        }
        match self
            .pool
            .create_buffer(ANCHOR, ANCHOR, ANCHOR * 4, wl_shm::Format::Argb8888)
        {
            Ok((buffer, canvas)) => {
                canvas.fill(0);
                self.anchored = buffer.attach_to(layer.wl_surface()).is_ok();
                layer.commit();
            }
            Err(err) => eprintln!("can't show the window: {err}"),
        }
    }
}

impl PopupHandler for App {
    fn configure(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Popup, _: PopupConfigure) {
        self.configured = true;
        // It needs a new picture, even if one is on its way.
        self.frame_pending = false;
        self.window.request_redraw();
    }

    fn done(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Popup) {
        self.end(End::Cancelled);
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
        if capability == Capability::Keyboard && self.keyboard.is_none() {
            match self.seats.get_keyboard(qh, &seat, None) {
                Ok(keyboard) => self.keyboard = Some(keyboard),
                Err(err) => eprintln!("no keyboard: {err}"),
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
            self.stop_repeating();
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
    }

    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: &wl_surface::WlSurface,
        _: u32,
    ) {
        self.stop_repeating();
    }

    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        self.key(event);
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
        mut event: KeyEvent,
    ) {
        self.stop_repeating();
        if let Some(text) = event.utf8.take() {
            wipe_text(text);
        }
    }

    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        modifiers: Modifiers,
        _: RawModifiers,
        layout: u32,
    ) {
        self.modifiers = modifiers;
        self.ui.set_caps(modifiers.caps_lock);
        let language = self
            .languages
            .get(layout as usize)
            .filter(|_| self.languages.len() > 1);
        self.ui
            .set_language(language.map_or("", String::as_str).into());
    }

    fn update_repeat_info(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        info: RepeatInfo,
    ) {
        self.repeat = info;
    }

    fn update_keymap(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        keymap: Keymap<'_>,
    ) {
        self.languages = languages(&keymap.as_string());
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
        for event in events {
            if self.popup.as_ref().map(|p| p.wl_surface()) != Some(&event.surface) {
                continue;
            }
            let position = LogicalPosition::new(event.position.0 as f32, event.position.1 as f32);
            let button = PointerEventButton::Left;
            let window = self.ui.window();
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
                PointerEventKind::Press { button: which, .. } if which == BTN_LEFT => {
                    self.ui.global::<Theme>().set_keyboard(false);
                    window.dispatch_event(WindowEvent::PointerPressed { position, button });
                }
                PointerEventKind::Release { button: which, .. } if which == BTN_LEFT => {
                    window.dispatch_event(WindowEvent::PointerReleased { position, button });
                }
                _ => {}
            }
        }
    }
}

impl ShmHandler for App {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

// Only the clipboard is used, and it needs no answers: the offer is read when it's pasted.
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

/// xdg-shell, for the popup alone.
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
    fn finds_the_languages() {
        let keymap = "xkb_symbols \"x\" {\n\tname[1]=\"English (US)\";\n\tname[2]=\"Czech (QWERTY)\";\n\n\tkey <ESC> {};\n";
        assert_eq!(languages(keymap), ["English (US)", "Czech (QWERTY)"]);
        assert!(languages("xkb_keymap {};").is_empty());
    }

    #[test]
    fn says_whose_password() {
        let anna = Person {
            login: "anna".into(),
            name: "Anna".into(),
            home: "/home/anna".into(),
        };
        let one = std::slice::from_ref(&anna);
        assert_eq!(hint(one, Some(&anna)), "Password");
        assert_eq!(hint(one, None), "Anna’s password");
    }
}
