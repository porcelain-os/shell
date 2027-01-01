//! The cards at the top right, each a bubble of its own. The newest is on top; the others move
//! down for it, and up again when one goes.

use std::rc::Rc;
use std::time::{Duration, Instant};

use calloop::timer::{TimeoutAction, Timer};
use calloop::{LoopHandle, RegistrationToken};
use porcelain_ui::config;
use porcelain_ui::motion::{GLIDE, Tween};
use porcelain_ui::theme::token::notice;
use porcelain_ui::theme::*;
use smithay_client_toolkit::seat::pointer::{
    BTN_LEFT, CursorIcon, PointerEvent, PointerEventKind, ThemedPointer,
};
use smithay_client_toolkit::shell::wlr_layer::{Anchor, Layer, LayerSurface};
use smithay_client_toolkit::shell::xdg::popup::Popup;
use wayland_client::backend::ObjectId;
use wayland_client::protocol::wl_surface;
use wayland_client::{Connection, Proxy};
use wayland_protocols::xdg::shell::client::xdg_positioner;

use crate::bubble::{Bubble, Maker, Spot};
use crate::notices::Notice;
use crate::notices::card::{self, Part, View};
use crate::shell::Shell;

/// The layer-shell namespace.
pub const NAMESPACE: &str = "porcelain-notice";

/// How long the invisible surface stays for niri to fade the card out, with room for a frame or
/// two that comes late.
const FADE_OUT: Duration = Duration::from_millis(
    (notice::FADE_OUT_MS + token::motion::REDUCED_FADE_MS) as u64, // the longer of both, and room
);

/// What somebody did with a card.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Click {
    pub id: u32,
    pub part: Part,
}

struct Card {
    notice: Rc<Notice>,
    bubble: Bubble,
    view: View,
    /// Its distance from the screen's top, in logical pixels.
    top: Tween,
    height: u32,
    /// The pointer is on it: it stays.
    held: bool,
    /// Ends it, or the invisible surface once it's closed.
    timer: Option<RegistrationToken>,
}

impl Card {
    fn is_open(&self) -> bool {
        self.bubble.is_open()
    }
}

pub struct Cards {
    conn: Connection,
    handle: LoopHandle<'static, Shell>,
    pointer: Option<Rc<ThemedPointer>>,
    appearance: Appearance,
    /// The scale the last card had: the next one most likely has it too.
    scale120: u32,
    /// Where the topmost card is: below the top bar, if that's in view.
    first: f64,
    /// From the top down; those that fade out too.
    cards: Vec<Card>,
}

/// Where the topmost card is: below the top bar, if that's in view.
fn first(full_screen: bool) -> f64 {
    if full_screen {
        MENU_GAP
    } else {
        f64::from(BAR_HEIGHT) + MENU_GAP
    }
}

/// Which of the open ones, from the newest down, has to go for the newest: the oldest, but an
/// urgent one only for an urgent one.
fn one_too_many(open: &[&Notice]) -> Option<u32> {
    if open.len() <= notice::MOST {
        return None;
    }
    let older = open[1..].iter().rev();
    let calm = older.clone().find(|n| !n.urgent);
    calm.or(older.clone().next()).map(|n| n.id)
}

impl Cards {
    pub fn new(conn: Connection, handle: LoopHandle<'static, Shell>) -> Self {
        Self {
            conn,
            handle,
            pointer: None,
            appearance: config::appearance().unwrap_or_default(),
            scale120: 120,
            first: first(false),
            cards: Vec::new(),
        }
    }

    pub fn set_pointer(&mut self, pointer: Option<Rc<ThemedPointer>>) {
        self.pointer = pointer;
    }

    /// Shows a notification, in the place of the one with the same id if that's still there.
    /// `full_screen`: a window fills the screen, without the top bar. Returns the id of the one
    /// that had to go for it.
    pub fn show(&mut self, maker: &Maker, notice: Rc<Notice>, full_screen: bool) -> Option<u32> {
        self.first = first(full_screen);
        let same = |c: &Card| c.is_open() && c.notice.id == notice.id;
        if let Some(i) = self.cards.iter().position(same) {
            self.cards[i].notice = notice;
            self.resize(maker, i);
            self.start_timer(i);
            self.settle(maker);
            return None;
        }
        let spot = Spot {
            namespace: NAMESPACE,
            // Most wait under a window that fills the screen; what is urgent can't.
            layer: if notice.urgent {
                Layer::Overlay
            } else {
                Layer::Top
            },
            edges: Anchor::TOP | Anchor::RIGHT,
            distance: (self.first as i32, EDGE_PADDING as i32, 0, 0),
            hangs_from: xdg_positioner::Anchor::TopRight,
            margin: card::margin(),
            clicks: true,
        };
        let size = card::size(&notice, f64::from(self.scale120) / 120.);
        let mut bubble = Bubble::new(maker, spot, self.scale120);
        if let Err(err) = bubble.open(maker, size) {
            log::error!("can't show a notification: {err:#}");
            bubble.remove(maker);
            return None;
        }
        let card = Card {
            notice,
            bubble,
            view: View::default(),
            top: Tween::at(self.first),
            height: size.1,
            held: false,
            timer: None,
        };
        self.cards.insert(0, card);
        self.start_timer(0);
        let open: Vec<&Notice> = self
            .cards
            .iter()
            .filter(|c| c.is_open())
            .map(|c| &*c.notice)
            .collect();
        let oldest = one_too_many(&open);
        if let Some(oldest) = oldest {
            self.close(maker, oldest);
        }
        self.settle(maker);
        oldest
    }

    /// The top bar went, or came back: the cards follow.
    pub fn full_screen(&mut self, maker: &Maker, full_screen: bool) {
        let first = first(full_screen);
        if first != self.first {
            self.first = first;
            self.settle(maker);
        }
    }

    /// Closes the card of this notification, if it has one.
    pub fn close(&mut self, maker: &Maker, id: u32) {
        let Some(i) = self
            .cards
            .iter()
            .position(|c| c.is_open() && c.notice.id == id)
        else {
            return;
        };
        let card = &mut self.cards[i];
        card.view.release_textures(&maker.gpu);
        card.bubble.close(maker);
        self.end_after(i, FADE_OUT, |shell, id| {
            shell.cards.forget(&shell.maker, id);
        });
        self.settle(maker);
    }

    /// Closes all but the urgent ones. Returns the ids of those that it closed.
    pub fn make_way(&mut self, maker: &Maker) -> Vec<u32> {
        let open = self.cards.iter().filter(|c| c.is_open());
        let calm: Vec<u32> = open
            .filter(|c| !c.notice.urgent)
            .map(|c| c.notice.id)
            .collect();
        for &id in &calm {
            self.close(maker, id);
        }
        calm
    }

    /// Removes what is left of a card that faded out.
    fn forget(&mut self, maker: &Maker, id: u32) {
        let faded = |c: &Card| !c.is_open() && c.notice.id == id;
        if let Some(i) = self.cards.iter().position(faded) {
            self.drop_card(maker, i);
        }
    }

    fn drop_card(&mut self, maker: &Maker, i: usize) {
        let mut card = self.cards.remove(i);
        if let Some(timer) = card.timer.take() {
            self.handle.remove(timer);
        }
        card.view.release_textures(&maker.gpu);
        card.bubble.remove(maker);
    }

    /// A card stays for its time, unless the pointer is on it or it waits for an answer.
    fn start_timer(&mut self, i: usize) {
        let card = &mut self.cards[i];
        if card.held || card.notice.stays {
            if let Some(timer) = card.timer.take() {
                self.handle.remove(timer);
            }
            return;
        }
        let stay = Duration::from_millis(notice::STAY_MS.into());
        self.end_after(i, stay, |shell, id| shell.notice_expired(id));
    }

    fn end_after(&mut self, i: usize, time: Duration, end: fn(&mut Shell, u32)) {
        let card = &mut self.cards[i];
        if let Some(timer) = card.timer.take() {
            self.handle.remove(timer);
        }
        // Not by its place: the cards around it come and go.
        let surface = card.bubble.id();
        let timer = Timer::from_duration(time);
        match self
            .handle
            .insert_source(timer, move |_, _, shell: &mut Shell| {
                let mut cards = shell.cards.cards.iter_mut();
                if let Some(card) = cards.find(|c| c.bubble.id() == surface) {
                    card.timer = None;
                    let id = card.notice.id;
                    end(shell, id);
                }
                TimeoutAction::Drop
            }) {
            Ok(token) => card.timer = Some(token),
            Err(err) => log::error!("can't set a notification's timer: {err}"),
        }
    }

    /// Sends every card to its place below the ones above it.
    fn settle(&mut self, maker: &Maker) {
        let now = Instant::now();
        let open = self.cards.iter_mut().filter(|c| c.is_open());
        let mut top = self.first;
        for card in open {
            if card.top.target() != top {
                if self.appearance.reduce_motion {
                    card.top.jump(top);
                } else {
                    card.top.set(top, MENU_RESIZE_MS, GLIDE, now);
                }
            }
            top += f64::from(card.height) + notice::BETWEEN;
        }
        for i in 0..self.cards.len() {
            self.advance(maker, i);
        }
    }

    /// Moves a card on its way, and draws it if something changed.
    fn advance(&mut self, maker: &Maker, i: usize) {
        let appearance = self.appearance;
        let Card {
            notice,
            bubble,
            view,
            top,
            ..
        } = &mut self.cards[i];
        if !bubble.is_open() {
            return;
        }
        let now = Instant::now();
        bubble.move_to(top.value(now).round() as i32);
        let on_its_way = !top.done(now);
        bubble.draw(maker, |gpu, target, scale, before_present| {
            view.render(gpu, target, notice, appearance, scale, |moving| {
                before_present(moving || on_its_way);
            })
        });
        if on_its_way {
            bubble.ask_for_frame(maker);
        }
    }

    /// Its words, the scale or the look changed.
    fn resize(&mut self, maker: &Maker, i: usize) {
        let card = &mut self.cards[i];
        let size = card::size(&card.notice, card.bubble.scale());
        card.height = size.1;
        card.bubble.change(maker, size);
    }

    pub fn reload_appearance(&mut self, maker: &Maker) {
        let Some(appearance) = config::appearance() else {
            return;
        };
        if appearance != self.appearance {
            self.appearance = appearance;
            for i in 0..self.cards.len() {
                self.resize(maker, i);
            }
            self.settle(maker);
        }
    }

    fn of_surface(&self, surface: &wl_surface::WlSurface) -> Option<usize> {
        self.cards.iter().position(|c| c.bubble.owns(surface))
    }

    pub fn owns(&self, surface: &wl_surface::WlSurface) -> bool {
        self.of_surface(surface).is_some()
    }

    /// The pointer did something on a card. Returns what was clicked.
    pub fn pointer_event(&mut self, maker: &Maker, event: &PointerEvent) -> Option<Click> {
        let i = self.of_surface(&event.surface)?;
        let card = &mut self.cards[i];
        let scale = card.bubble.scale();
        let (x, y) = (event.position.0 * scale, event.position.1 * scale);
        let mut clicked = None;
        let redraw = match event.kind {
            PointerEventKind::Enter { .. } => {
                if let Some(pointer) = &self.pointer {
                    let _ = pointer.set_cursor(&self.conn, CursorIcon::Default);
                }
                card.held = true;
                let redraw = card.view.pointer_at(x, y);
                self.start_timer(i);
                redraw
            }
            PointerEventKind::Motion { .. } => card.view.pointer_at(x, y),
            PointerEventKind::Leave { .. } => {
                card.held = false;
                let redraw = card.view.pointer_left();
                if card.is_open() {
                    self.start_timer(i);
                }
                redraw
            }
            PointerEventKind::Press {
                button: BTN_LEFT, ..
            } => card.view.press(),
            PointerEventKind::Release {
                button: BTN_LEFT, ..
            } => {
                let (redraw, part) = card.view.release();
                let id = card.notice.id;
                clicked = part.map(|part| Click { id, part });
                redraw
            }
            _ => false,
        };
        if redraw {
            self.cards[i].bubble.touch();
            self.advance(maker, i);
        }
        clicked
    }

    pub fn layer_configure(&mut self, maker: &Maker, layer: &LayerSurface) {
        if let Some(i) = self.cards.iter().position(|c| c.bubble.has_layer(layer)) {
            self.cards[i].bubble.layer_configure(maker);
            self.advance(maker, i);
        }
    }

    /// niri removed the surface (its output is gone).
    pub fn layer_closed(&mut self, maker: &Maker, layer: &LayerSurface) {
        if let Some(i) = self.cards.iter().position(|c| c.bubble.has_layer(layer)) {
            self.drop_card(maker, i);
            self.settle(maker);
        }
    }

    pub fn popup_configure(&mut self, maker: &Maker, popup: &Popup) {
        if let Some(i) = self.cards.iter().position(|c| c.bubble.has_popup(popup)) {
            let card = &mut self.cards[i];
            card.bubble.popup_configure();
            card.view.invalidate();
            self.advance(maker, i);
        }
    }

    pub fn popup_done(&mut self, maker: &Maker, popup: &Popup) {
        if let Some(i) = self.cards.iter().position(|c| c.bubble.has_popup(popup)) {
            self.close(maker, self.cards[i].notice.id);
        }
    }

    /// niri put a card's last picture on the screen.
    pub fn frame(&mut self, maker: &Maker, surface: &wl_surface::WlSurface) {
        if let Some(i) = self.of_surface(surface) {
            let card = &mut self.cards[i];
            let moving = card.view.moving();
            card.bubble.frame(moving);
            self.advance(maker, i);
        }
    }

    pub fn set_fractional_scale(&mut self, maker: &Maker, surface: &ObjectId, scale120: u32) {
        let changed = |c: &mut Card| c.bubble.set_fractional_scale(surface, scale120);
        if let Some(i) = self.cards.iter_mut().position(changed) {
            self.rescaled(maker, i);
        }
    }

    pub fn scale_factor_changed(
        &mut self,
        maker: &Maker,
        surface: &wl_surface::WlSurface,
        factor: i32,
    ) {
        let id = surface.id();
        let changed = |c: &mut Card| c.bubble.scale_factor_changed(&id, factor);
        if let Some(i) = self.cards.iter_mut().position(changed) {
            self.rescaled(maker, i);
        }
    }

    fn rescaled(&mut self, maker: &Maker, i: usize) {
        self.scale120 = self.cards[i].bubble.scale120();
        self.resize(maker, i);
        self.settle(maker);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notices::card::tests::notice;

    #[test]
    fn urgent_ones_go_last() {
        let card = |id, urgent| Notice {
            id,
            urgent,
            ..notice("", &[])
        };
        let goes = |cards: &[Notice]| one_too_many(&cards.iter().collect::<Vec<_>>());
        let calm = [5, 4, 3].map(|id| card(id, false));
        assert_eq!(goes(&calm), None);
        let [a, b, c] = calm;
        assert_eq!(goes(&[a, b, c, card(2, true)]), Some(3));
        assert_eq!(goes(&[5, 4, 3, 2].map(|id| card(id, true))), Some(2));
        let [b, c, d] = [4, 3, 2].map(|id| card(id, true));
        assert_eq!(goes(&[card(5, false), b, c, d]), Some(2));
    }
}
