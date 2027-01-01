//! The banner's Wayland side: a bubble on the overlay layer, so it's above everything, also a
//! full-screen window.

use std::time::{Duration, Instant};

use calloop::timer::{TimeoutAction, Timer};
use calloop::{LoopHandle, RegistrationToken};
use porcelain_ui::theme::*;
use porcelain_ui::{config, niri};
use smithay_client_toolkit::shell::wlr_layer::{Anchor, Layer, LayerSurface};
use smithay_client_toolkit::shell::xdg::popup::{Popup, PopupConfigure};
use wayland_client::Proxy;
use wayland_client::backend::ObjectId;
use wayland_client::protocol::wl_surface;
use wayland_protocols::xdg::shell::client::xdg_positioner;

use crate::banner::Content;
use crate::banner::view::{self, View};
use crate::bubble::{Bubble, Maker, Spot};
use crate::shell::Shell;

/// The layer-shell namespace.
pub const NAMESPACE: &str = "porcelain-banner";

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

/// A banner on screen, or fading out (then its bubble is closed).
struct Shown {
    place: Place,
    bubble: Bubble,
    view: View,
    content: Content,
    /// It's still moving: draw again after that frame.
    moving: bool,
    /// A key was pressed and its picture isn't on screen yet.
    asked: Option<Instant>,
    /// The key press whose picture is on its way to the screen.
    on_its_way: Option<Instant>,
}

pub struct Panel {
    handle: LoopHandle<'static, Shell>,
    appearance: Appearance,
    /// The scale the last banner had: the next one most likely has it too.
    scale120: u32,
    shown: Option<Shown>,
    /// Ends the banner, and then the invisible surface.
    timer: Option<RegistrationToken>,
}

impl Panel {
    pub fn new(handle: LoopHandle<'static, Shell>) -> Self {
        Self {
            handle,
            appearance: config::appearance().unwrap_or_default(),
            scale120: 120,
            shown: None,
            timer: None,
        }
    }

    /// Shows `content` for a moment on the output in use, or changes the banner that is there.
    pub fn show(&mut self, maker: &Maker, content: Content, niri: &niri::State) {
        let place = Place {
            output: niri.focused_output().map(str::to_owned),
            full_screen: niri.full_screen(),
        };
        let now = Instant::now();
        // While the pill shows, it stays in its place. Another screen gets its own.
        let same = self.shown.as_ref().is_some_and(|s| {
            s.place.output == place.output && (s.bubble.is_open() || s.place == place)
        });
        if !same {
            self.remove(maker);
            self.create(maker, place, content, now);
        } else if let Some(shown) = &mut self.shown {
            shown.content = content;
            shown.asked = Some(now);
            if shown.bubble.is_open() {
                self.update(maker);
            } else {
                // It was fading out.
                shown.view = View::default();
                shown.open(maker);
            }
        }
        self.stay();
    }

    /// Keeps the banner for its full time from now on.
    fn stay(&mut self) {
        self.end_after(Duration::from_millis(BANNER_STAY_MS), |shell| {
            shell.banner.fade_out(&shell.maker);
        });
    }

    /// Whether a surface is the banner's.
    pub fn owns(&self, surface: &wl_surface::WlSurface) -> bool {
        self.shown.as_ref().is_some_and(|s| s.bubble.owns(surface))
    }

    pub fn reload_appearance(&mut self, maker: &Maker) {
        let Some(appearance) = config::appearance() else {
            return;
        };
        if appearance != self.appearance {
            self.appearance = appearance;
            self.update(maker);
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

    fn create(&mut self, maker: &Maker, place: Place, content: Content, now: Instant) {
        let bottom = if place.full_screen {
            BANNER_BOTTOM_FULL_SCREEN
        } else {
            BANNER_BOTTOM
        };
        let spot = Spot {
            namespace: NAMESPACE,
            layer: Layer::Overlay,
            edges: Anchor::BOTTOM,
            distance: (0, 0, bottom as i32, 0),
            hangs_from: xdg_positioner::Anchor::Bottom,
            margin: view::margin(),
            clicks: false,
        };
        let mut shown = Shown {
            place,
            bubble: Bubble::new(maker, spot, self.scale120),
            view: View::default(),
            content,
            moving: false,
            asked: Some(now),
            on_its_way: None,
        };
        // Asked for at once, so both can be drawn as soon as niri answers.
        shown.open(maker);
        self.shown = Some(shown);
    }

    /// The content, the look or the scale changed: resizes the pill if it needs another size, and
    /// redraws.
    fn update(&mut self, maker: &Maker) {
        if let Some(shown) = &mut self.shown {
            let size = view::size(&shown.content, shown.bubble.scale());
            shown.bubble.change(maker, size);
            self.draw(maker);
        }
    }

    fn draw(&mut self, maker: &Maker) {
        let Some(shown) = &mut self.shown else {
            return;
        };
        let Shown {
            bubble,
            view,
            content,
            moving,
            asked,
            ..
        } = shown;
        let appearance = self.appearance;
        let first = asked.is_some();
        let drawn = bubble.draw(maker, |gpu, target, scale, before_present| {
            view.render(gpu, target, content, appearance, scale, |still_moving| {
                *moving = still_moving;
                before_present(still_moving || first);
            })
        });
        if drawn && let Some(asked) = shown.asked.take() {
            log::debug!("banner drawn {:.1?} after the key", asked.elapsed());
            shown.on_its_way = Some(asked);
        }
    }

    /// Its time is over.
    fn fade_out(&mut self, maker: &Maker) {
        self.close(maker);
        self.end_after(FADE_OUT, |shell| {
            shell.banner.remove(&shell.maker);
            shell.keys.rest();
        });
    }

    fn close(&mut self, maker: &Maker) {
        if let Some(shown) = &mut self.shown {
            shown.view.release_textures(&maker.gpu);
            shown.bubble.close(maker);
        }
    }

    /// Removes everything, at once.
    fn remove(&mut self, maker: &Maker) {
        self.close(maker);
        if let Some(shown) = self.shown.take() {
            shown.bubble.remove(maker);
        }
    }

    pub fn layer_configure(&mut self, maker: &Maker, layer: &LayerSurface) {
        if let Some(shown) = &mut self.shown
            && shown.bubble.has_layer(layer)
        {
            shown.bubble.layer_configure(maker);
            self.draw(maker);
        }
    }

    /// niri removed the surface (its output is gone).
    pub fn layer_closed(&mut self, maker: &Maker, layer: &LayerSurface) {
        if self
            .shown
            .as_ref()
            .is_some_and(|s| s.bubble.has_layer(layer))
        {
            self.remove(maker);
        }
    }

    pub fn popup_configure(&mut self, maker: &Maker, popup: &Popup, _: PopupConfigure) {
        if let Some(shown) = &mut self.shown
            && shown.bubble.has_popup(popup)
        {
            shown.bubble.popup_configure();
            shown.view.invalidate();
            self.draw(maker);
        }
    }

    pub fn popup_done(&mut self, maker: &Maker, popup: &Popup) {
        if self
            .shown
            .as_ref()
            .is_some_and(|s| s.bubble.has_popup(popup))
        {
            self.close(maker);
        }
    }

    /// niri put the last picture on the screen.
    pub fn frame(&mut self, maker: &Maker) {
        let Some(shown) = &mut self.shown else {
            return;
        };
        shown.bubble.frame(shown.moving);
        if let Some(asked) = shown.on_its_way.take() {
            log::debug!(
                "niri showed the banner {:.1?} after the key",
                asked.elapsed()
            );
            // Its time counts from here: the first picture can take a while.
            self.stay();
        }
        self.draw(maker);
    }

    pub fn set_fractional_scale(&mut self, maker: &Maker, surface: &ObjectId, scale120: u32) {
        if let Some(shown) = &mut self.shown
            && shown.bubble.set_fractional_scale(surface, scale120)
        {
            self.scale120 = scale120;
            self.update(maker);
        }
    }

    pub fn scale_factor_changed(
        &mut self,
        maker: &Maker,
        surface: &wl_surface::WlSurface,
        factor: i32,
    ) {
        if let Some(shown) = &mut self.shown
            && shown.bubble.scale_factor_changed(&surface.id(), factor)
        {
            self.scale120 = shown.bubble.scale120();
            self.update(maker);
        }
    }
}

impl Shown {
    fn open(&mut self, maker: &Maker) {
        let size = view::size(&self.content, self.bubble.scale());
        if let Err(err) = self.bubble.open(maker, size) {
            log::error!("can't open the banner: {err:#}");
        }
    }
}
