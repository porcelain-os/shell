//! Who had the keyboard before a menu, a question or a calendar opened, so that it goes back
//! there. Slint can't say this in its own language.

use std::cell::RefCell;

use slint::private_unstable_api::re_exports::{FocusReason, ItemWeak, WindowInner};

/// One entry for everything that is open over the window, the last one on top.
#[derive(Default)]
pub struct Keyboard(RefCell<Vec<ItemWeak>>);

impl Keyboard {
    /// Something opens and is about to take the keyboard.
    pub fn borrow(&self, window: &slint::Window) {
        let has_it = WindowInner::from_pub(window).focus_item.borrow().clone();
        self.0.borrow_mut().push(has_it);
    }

    /// It closes. When what had the keyboard is gone by now, nothing has it; Slint itself takes
    /// it from what is hidden.
    pub fn give_back(&self, window: &slint::Window) {
        let Some(before) = self.0.borrow_mut().pop() else {
            return;
        };
        let window = WindowInner::from_pub(window);
        let has_it = window.focus_item.borrow().upgrade();
        if let Some(before) = before.upgrade() {
            window.set_focus_item(&before, true, FocusReason::Programmatic);
        } else if let Some(has_it) = has_it {
            window.set_focus_item(&has_it, false, FocusReason::Programmatic);
        }
    }
}
