//! Who had the keyboard before a menu, a question or a calendar opened, so that it goes back
//! there. Slint can't say this in its own language.

use std::cell::RefCell;

use slint::private_unstable_api::re_exports::{FocusReason, ItemWeak, WindowInner};

/// One entry for everything that is open over the window, the last one on top: its ticket, and
/// what had the keyboard before it.
#[derive(Default)]
pub struct Keyboard(RefCell<Vec<(i32, ItemWeak)>>);

impl Keyboard {
    /// Something opens and is about to take the keyboard. It gets a ticket to give it back with.
    pub fn borrow(&self, window: &slint::Window) -> i32 {
        let has_it = WindowInner::from_pub(window).focus_item.borrow().clone();
        let mut open = self.0.borrow_mut();
        let ticket = open.iter().map(|(ticket, _)| ticket + 1).max().unwrap_or(1);
        open.push((ticket, has_it));
        ticket
    }

    /// It closes. When what had the keyboard is gone by now, nothing has it; Slint itself takes
    /// it from what is hidden.
    pub fn give_back(&self, window: &slint::Window, ticket: i32) {
        let mut open = self.0.borrow_mut();
        let Some(at) = open.iter().position(|(of, _)| *of == ticket) else {
            return;
        };
        let (_, before) = open.remove(at);
        // Something is still open over it: that keeps the keyboard, and gives it back further down.
        if let Some((_, above)) = open.get_mut(at) {
            *above = before;
            return;
        }
        drop(open);
        let window = WindowInner::from_pub(window);
        let has_it = window.focus_item.borrow().upgrade();
        if let Some(before) = before.upgrade() {
            window.set_focus_item(&before, true, FocusReason::Programmatic);
        } else if let Some(has_it) = has_it {
            window.set_focus_item(&has_it, false, FocusReason::Programmatic);
        }
    }

    /// To the next thing that takes the keyboard, like Tab, or to the last one.
    pub fn step(window: &slint::Window, forward: bool) {
        let window = WindowInner::from_pub(window);
        if forward {
            window.focus_next_item();
        } else {
            window.focus_previous_item();
        }
    }
}
