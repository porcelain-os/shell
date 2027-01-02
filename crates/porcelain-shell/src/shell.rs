//! The Wayland side shared by the wallpaper, the top bar, the dock, the banner and the
//! notifications: one connection, one GPU, one seat. The Wayland handlers live here, once, and pass
//! each event to the panel whose surface it's for.

use std::rc::Rc;

use calloop::generic::Generic;
use calloop::{Interest, LoopHandle, Mode, PostAction};
use porcelain_ui::niri;
use porcelain_ui::paint::Icon;
use porcelain_ui::render::Gpu;
use smithay_client_toolkit::compositor::{CompositorHandler, CompositorState};
use smithay_client_toolkit::dispatch2::Dispatch2;
use smithay_client_toolkit::error::GlobalError;
use smithay_client_toolkit::globals::ProvidesBoundGlobal;
use smithay_client_toolkit::output::{OutputHandler, OutputState};
use smithay_client_toolkit::registry::{ProvidesRegistryState, RegistryState};
use smithay_client_toolkit::seat::keyboard::{
    KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers,
};
use smithay_client_toolkit::seat::pointer::{
    PointerEvent, PointerEventKind, PointerHandler, ThemeSpec, ThemedPointer,
};
use smithay_client_toolkit::seat::{Capability, SeatHandler, SeatState};
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shell::wlr_layer::{
    LayerShellHandler, LayerSurface, LayerSurfaceConfigure,
};
use smithay_client_toolkit::shell::xdg::popup::{Popup, PopupConfigure, PopupHandler};
use smithay_client_toolkit::shm::{Shm, ShmHandler};
use smithay_client_toolkit::{delegate_dispatch2, delegate_registry, registry_handlers};
use wayland_client::backend::ObjectId;
use wayland_client::globals::GlobalList;
use wayland_client::protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_surface};
use wayland_client::{Connection, Proxy, QueueHandle};
use wayland_protocols::ext::background_effect::v1::client::ext_background_effect_manager_v1::ExtBackgroundEffectManagerV1;
use wayland_protocols::ext::background_effect::v1::client::ext_background_effect_surface_v1::ExtBackgroundEffectSurfaceV1;
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1;
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_v1::{
    self, WpFractionalScaleV1,
};
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;
use wayland_protocols::xdg::shell::client::xdg_wm_base;

use crate::bubble::Maker;
use crate::notices::bus::Bus;
use crate::notices::{Cards, Notices};
use crate::wallpaper::Wallpaper;
use crate::{banner, bar, dock};

mod news;

/// The part that has the keyboard, or that an event is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Focus {
    Bar,
    Dock,
    Notices,
}

pub struct Shell {
    registry_state: RegistryState,
    seat_state: SeatState,
    output_state: OutputState,
    compositor: CompositorState,
    shm: Shm,
    handle: LoopHandle<'static, Shell>,
    seat: Option<wl_seat::WlSeat>,
    pointer: Option<Rc<ThemedPointer>>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    keyboard_focus: Option<Focus>,
    wallpaper: Wallpaper,
    pub bar: bar::Panel,
    pub dock: dock::Panel,
    pub maker: Maker,
    pub banner: banner::Panel,
    pub cards: Cards,
    notices: Notices,
    /// The session bus; without it there are only the shell's own notifications.
    bus: Option<Bus>,
    /// The notification about the battery.
    battery_notice: Option<u32>,
    pub keys: banner::keys::Keys,
    /// niri's layout, for the banner.
    niri: niri::State,
    /// niri was asked for the volume, microphone and brightness keys.
    listening: bool,
}

impl Shell {
    pub fn new(
        globals: &GlobalList,
        qh: &QueueHandle<Self>,
        conn: Connection,
        sender: calloop::channel::Sender<bar::Message>,
        sound: bar::sound::Control,
        handle: LoopHandle<'static, Self>,
    ) -> anyhow::Result<Self> {
        let wallpaper = Wallpaper::new(globals, qh)?;
        // One EGL display and context for every surface of both panels.
        let gpu = Rc::new(Gpu::new(&conn)?);
        let bar = bar::Panel::new(
            globals,
            qh,
            conn.clone(),
            gpu.clone(),
            sender,
            sound,
            handle.clone(),
        )?;
        let mut dock = dock::Panel::new(globals, qh, conn.clone(), gpu.clone(), handle.clone())?;
        if let Err(err) = dock.tray.listen(&handle) {
            log::warn!("apps without a window can't offer anything: {err:#}");
        }
        let maker = Maker::new(globals, qh, gpu)?;
        let banner = banner::Panel::new(handle.clone());
        let cards = Cards::new(conn, handle.clone());
        let bus = Bus::listen(&handle)
            .inspect_err(|err| log::warn!("no notifications from apps: {err:#}"))
            .ok();
        Ok(Self {
            registry_state: RegistryState::new(globals),
            seat_state: SeatState::new(globals, qh),
            output_state: OutputState::new(globals, qh),
            compositor: CompositorState::bind(globals, qh)?,
            shm: Shm::bind(globals, qh)?,
            handle,
            seat: None,
            pointer: None,
            keyboard: None,
            keyboard_focus: None,
            wallpaper,
            bar,
            dock,
            maker,
            banner,
            cards,
            notices: Notices::default(),
            bus,
            battery_notice: None,
            keys: Default::default(),
            niri: Default::default(),
            listening: false,
        })
    }

    /// Super+D (`porcelain-shell --search`): opens search, or closes it.
    pub fn toggle_search(&mut self) {
        self.bar.close_menu();
        self.dock.toggle_search();
    }

    /// Closes the popup of the panel that isn't `pressed`. The compositor closes a popup when
    /// another app is clicked, but both panels are one app. It must close before the pressed
    /// panel opens its own: a second popup that takes the input is a protocol error, which
    /// ends the shell.
    fn close_other_popup(&mut self, pressed: Focus) {
        match pressed {
            Focus::Bar => {
                self.dock.close_search();
                self.dock.close_menu();
            }
            Focus::Dock => self.bar.close_menu(),
            Focus::Notices => {
                self.bar.close_menu();
                self.dock.close_search();
                self.dock.close_menu();
            }
        }
    }

    /// niri's workspaces, windows or keyboard languages changed.
    pub fn niri_changed(&mut self, state: niri::State) {
        let switched = state.layouts.switches > self.niri.layouts.switches;
        self.niri = state.clone();
        self.cards.full_screen(&self.maker, self.niri.full_screen());
        if switched {
            let niri::Layouts { names, current, .. } = state.layouts.clone();
            let content = banner::Content::Languages { names, current };
            self.banner.show(&self.maker, content, &self.niri);
        }
        self.bar.niri_changed(state.clone());
        self.dock.set_niri(state);
    }

    /// A volume, microphone or brightness key was pressed.
    pub fn key_pressed(&mut self, name: &str) {
        let bar = &self.bar;
        let content = self
            .keys
            .press(name, bar.sound(), |command| bar.send_sound(command));
        if let Some(content) = content {
            self.banner.show(&self.maker, content, &self.niri);
        }
    }

    /// News from the threads that follow the system.
    pub fn handle(&mut self, message: bar::Message) {
        if let bar::Message::Microphone(muted) = message {
            let icon = if muted { Icon::MicOff } else { Icon::Mic };
            self.banner
                .show(&self.maker, banner::Content::Icon(icon), &self.niri);
            return;
        }
        let ready = matches!(message, bar::Message::Audio(_));
        if let bar::Message::Battery(battery) = message {
            self.battery_changed(battery);
        }
        self.bar.handle(message);
        // Until the volume is known, niri's own commands change it.
        if ready && !self.listening {
            self.listening = true;
            if let Err(err) = self.listen_to_keys() {
                log::warn!("no banner for the volume and brightness keys: {err:#}");
            }
        }
    }

    /// Takes over the volume, microphone and brightness keys. If the shell ends, niri runs its own
    /// commands for them again.
    fn listen_to_keys(&self) -> anyhow::Result<()> {
        let keys = Generic::new(niri::Keys::listen()?, Interest::READ, Mode::Level);
        self.handle
            .insert_source(keys, |_, keys, shell: &mut Shell| {
                // SAFETY: only read from; the source keeps the socket.
                match unsafe { keys.get_mut() }.pressed() {
                    Ok(names) => {
                        for name in names {
                            shell.key_pressed(&name);
                        }
                        Ok(PostAction::Continue)
                    }
                    Err(err) => {
                        log::warn!("no banner for the volume and brightness keys: {err:#}");
                        Ok(PostAction::Remove)
                    }
                }
            })
            .map_err(|err| anyhow::anyhow!("{}", err.error))?;
        Ok(())
    }

    /// The settings file changed: the appearance, or the dock's pinned apps.
    pub fn settings_changed(&mut self) {
        self.wallpaper.reload_appearance();
        self.bar.reload_appearance();
        self.dock.reload_config();
        self.dock.reload_appearance();
        self.banner.reload_appearance(&self.maker);
        self.cards.reload_appearance(&self.maker);
    }

    pub fn apps_changed(&mut self) {
        self.dock.reload_apps();
    }

    pub fn running_changed(&mut self) {
        self.dock.reload_running();
    }

    /// Gives both panels the seat and the pointer.
    fn share_seat(&mut self) {
        self.bar.set_seat(self.seat.clone());
        self.dock.set_seat(self.seat.clone());
        self.bar.set_pointer(self.pointer.clone());
        self.dock.set_pointer(self.pointer.clone());
        self.cards.set_pointer(self.pointer.clone());
    }

    fn owner(&self, surface: &wl_surface::WlSurface) -> Option<Focus> {
        if self.bar.owns(surface) {
            Some(Focus::Bar)
        } else if self.dock.owns(surface) {
            Some(Focus::Dock)
        } else if self.cards.owns(surface) {
            Some(Focus::Notices)
        } else {
            None
        }
    }

    /// A held key repeats.
    fn repeat_key(&mut self, event: KeyEvent) {
        match self.keyboard_focus {
            // Only what is typed: Esc and Enter would act twice.
            Some(Focus::Bar)
                if !matches!(
                    event.keysym,
                    Keysym::Escape | Keysym::Return | Keysym::KP_Enter
                ) =>
            {
                self.bar.press_key(event);
            }
            Some(Focus::Dock) => self.dock.search_key(&event),
            _ => {}
        }
    }
}

impl CompositorHandler for Shell {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        factor: i32,
    ) {
        self.bar.scale_factor_changed(surface, factor);
        self.dock.scale_factor_changed(surface, factor);
        self.banner
            .scale_factor_changed(&self.maker, surface, factor);
        self.cards
            .scale_factor_changed(&self.maker, surface, factor);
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
        _: u32,
    ) {
        match self.owner(surface) {
            Some(Focus::Bar) => self.bar.frame(surface),
            Some(Focus::Dock) => self.dock.frame(surface),
            Some(Focus::Notices) => self.cards.frame(&self.maker, surface),
            None if self.wallpaper.owns(surface) => self.wallpaper.frame(),
            None if self.banner.owns(surface) => self.banner.frame(&self.maker),
            None => {}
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

impl OutputHandler for Shell {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }

    fn new_output(&mut self, _: &Connection, qh: &QueueHandle<Self>, output: wl_output::WlOutput) {
        let info = self.output_state.info(&output);
        self.wallpaper.new_output(qh, output.clone());
        self.bar.new_output(qh, output.clone(), info.clone());
        self.dock.new_output(qh, output, info);
    }

    fn update_output(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        let name = self.output_state.info(&output).and_then(|i| i.name);
        self.bar.update_output(output.clone(), name.clone());
        self.dock.update_output(output, name);
    }

    fn output_destroyed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        self.wallpaper.output_destroyed(&output);
        self.bar.output_destroyed(output.clone());
        self.dock.output_destroyed(output);
    }
}

impl LayerShellHandler for Shell {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        self.wallpaper.layer_closed(layer);
        self.bar.layer_closed(layer);
        self.dock.layer_closed(layer);
        self.banner.layer_closed(&self.maker, layer);
        self.cards.layer_closed(&self.maker, layer);
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _: u32,
    ) {
        match self.owner(layer.wl_surface()) {
            Some(Focus::Bar) => self.bar.layer_configure(layer, configure),
            Some(Focus::Dock) => self.dock.layer_configure(layer, configure),
            Some(Focus::Notices) => self.cards.layer_configure(&self.maker, layer),
            None if self.banner.owns(layer.wl_surface()) => {
                self.banner.layer_configure(&self.maker, layer);
            }
            None => self.wallpaper.layer_configure(layer, configure),
        }
    }
}

impl PopupHandler for Shell {
    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        popup: &Popup,
        config: PopupConfigure,
    ) {
        match self.owner(popup.wl_surface()) {
            Some(Focus::Bar) => self.bar.popup_configure(popup, config),
            Some(Focus::Dock) => self.dock.popup_configure(popup, config),
            Some(Focus::Notices) => self.cards.popup_configure(&self.maker, popup),
            None => self.banner.popup_configure(&self.maker, popup, config),
        }
    }

    fn done(&mut self, _: &Connection, _: &QueueHandle<Self>, popup: &Popup) {
        self.bar.popup_done(popup);
        self.dock.popup_done(popup);
        self.banner.popup_done(&self.maker, popup);
        self.cards.popup_done(&self.maker, popup);
    }
}

impl SeatHandler for Shell {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, seat: wl_seat::WlSeat) {
        self.seat.get_or_insert(seat);
        self.share_seat();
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
            // Held keys repeat in the search field and the Wi-Fi password.
            match self.seat_state.get_keyboard_with_repeat(
                qh,
                &seat,
                None,
                self.handle.clone(),
                Box::new(|shell: &mut Shell, _, event| shell.repeat_key(event)),
            ) {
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
                Ok(pointer) => self.pointer = Some(Rc::new(pointer)),
                Err(err) => log::warn!("no pointer: {err}"),
            }
        }
        self.share_seat();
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
            self.keyboard_focus = None;
        }
        self.share_seat();
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl PointerHandler for Shell {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        for event in events {
            let Some(panel) = self.owner(&event.surface) else {
                continue;
            };
            if matches!(event.kind, PointerEventKind::Press { .. }) {
                self.close_other_popup(panel);
            }
            match panel {
                Focus::Bar => self.bar.pointer_event(event),
                Focus::Dock => self.dock.pointer_event(event),
                Focus::Notices => {
                    if let Some(click) = self.cards.pointer_event(&self.maker, event) {
                        self.card_clicked(click);
                    }
                }
            }
        }
    }
}

impl KeyboardHandler for Shell {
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
        self.keyboard_focus = self.owner(surface);
        if self.keyboard_focus == Some(Focus::Dock) {
            self.dock.keyboard_enter(surface, serial);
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
        if self.keyboard_focus.take() == Some(Focus::Dock) {
            self.dock.keyboard_leave();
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
        match self.keyboard_focus {
            Some(Focus::Bar) => self.bar.press_key(event),
            Some(Focus::Dock) => self.dock.press_key(event),
            // Cards never have the keyboard.
            Some(Focus::Notices) | None => {}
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

impl ShmHandler for Shell {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for Shell {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    registry_handlers![OutputState, SeatState];
}

delegate_registry!(Shell);
delegate_dispatch2!(Shell);

/// User data for protocol objects whose events the shell ignores (or that have none).
pub struct Ignore;

impl Dispatch2<WpFractionalScaleManagerV1, Shell> for Ignore {
    fn event(
        &self,
        _: &mut Shell,
        _: &WpFractionalScaleManagerV1,
        _: <WpFractionalScaleManagerV1 as Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<Shell>,
    ) {
    }
}

impl Dispatch2<ExtBackgroundEffectManagerV1, Shell> for Ignore {
    fn event(
        &self,
        _: &mut Shell,
        _: &ExtBackgroundEffectManagerV1,
        _: <ExtBackgroundEffectManagerV1 as Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<Shell>,
    ) {
    }
}

impl Dispatch2<ExtBackgroundEffectSurfaceV1, Shell> for Ignore {
    fn event(
        &self,
        _: &mut Shell,
        _: &ExtBackgroundEffectSurfaceV1,
        _: <ExtBackgroundEffectSurfaceV1 as Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<Shell>,
    ) {
    }
}

impl Dispatch2<WpViewporter, Shell> for Ignore {
    fn event(
        &self,
        _: &mut Shell,
        _: &WpViewporter,
        _: <WpViewporter as Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<Shell>,
    ) {
    }
}

impl Dispatch2<WpViewport, Shell> for Ignore {
    fn event(
        &self,
        _: &mut Shell,
        _: &WpViewport,
        _: <WpViewport as Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<Shell>,
    ) {
    }
}

/// xdg-shell, for the panels' popups (the shell has no windows).
pub struct WmBase(pub xdg_wm_base::XdgWmBase);

impl<const V: u32> ProvidesBoundGlobal<xdg_wm_base::XdgWmBase, V> for WmBase {
    fn bound_global(&self) -> Result<xdg_wm_base::XdgWmBase, GlobalError> {
        Ok(self.0.clone())
    }
}

impl Dispatch2<xdg_wm_base::XdgWmBase, Shell> for Ignore {
    fn event(
        &self,
        _: &mut Shell,
        wm_base: &xdg_wm_base::XdgWmBase,
        event: xdg_wm_base::Event,
        _: &Connection,
        _: &QueueHandle<Shell>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            wm_base.pong(serial);
        }
    }
}

/// A panel surface's fractional scale object; remembers which surface it belongs to.
pub struct ScaleData(pub ObjectId);

impl Dispatch2<WpFractionalScaleV1, Shell> for ScaleData {
    fn event(
        &self,
        shell: &mut Shell,
        _: &WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        _: &Connection,
        _: &QueueHandle<Shell>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            shell.bar.set_fractional_scale(&self.0, scale);
            shell.dock.set_fractional_scale(&self.0, scale);
            shell
                .banner
                .set_fractional_scale(&shell.maker, &self.0, scale);
            shell
                .cards
                .set_fractional_scale(&shell.maker, &self.0, scale);
        }
    }
}
