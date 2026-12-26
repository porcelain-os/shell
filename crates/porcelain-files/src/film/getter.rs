//! What goes on behind the window that asks for the video decoder. Files and the Viewer both have
//! that window.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use super::fetch::{Shop, Step, Why};
use crate::ui::GetterStep;

/// The window it is in.
pub trait Asks: Clone + Send + 'static {
    fn show(&self, step: GetterStep, text: String, part: f32);
    fn hide(&self);
    /// Calls this one's `Getter::told` on the window's thread.
    fn tell(&self, run: u64, step: Step);
}

pub struct Getter<A: Asks> {
    pub shop: Arc<dyn Shop>,
    pub asks: A,
    run: Cell<u64>,
    stop: RefCell<Arc<AtomicBool>>,
    then: RefCell<Option<Box<dyn FnOnce()>>>,
}

fn megabytes(bytes: f64) -> u64 {
    (bytes / 1e6).round() as u64
}

impl<A: Asks> Getter<A> {
    pub fn new(shop: Arc<dyn Shop>, asks: A) -> Rc<Self> {
        Rc::new(Self {
            shop,
            asks,
            run: Cell::default(),
            stop: RefCell::default(),
            then: RefCell::default(),
        })
    }

    /// Asks for it, and does this once it is here.
    pub fn ask(&self, then: impl FnOnce() + 'static) {
        self.stop();
        *self.then.borrow_mut() = Some(Box::new(then));
        let size = format!("{} MB", megabytes(self.shop.size() as f64));
        self.asks.show(GetterStep::Asking, size, 0.);
    }

    pub fn go(&self) {
        self.stop();
        let stop = Arc::new(AtomicBool::new(false));
        *self.stop.borrow_mut() = stop.clone();
        let (run, shop, asks) = (self.run.get(), self.shop.clone(), self.asks.clone());
        self.told(run, Step::At(0.));
        thread::spawn(move || shop.fetch(&stop, &mut |step| asks.tell(run, step)));
    }

    pub fn cancel(&self) {
        self.stop();
        self.then.borrow_mut().take();
    }

    fn stop(&self) {
        self.stop.borrow().store(true, Ordering::Relaxed);
        self.run.set(self.run.get() + 1);
    }

    pub fn told(&self, run: u64, step: Step) {
        if run != self.run.get() {
            return;
        }
        match step {
            Step::At(part) => {
                let size = self.shop.size() as f64;
                let text = format!("{} of {} MB", megabytes(size * part), megabytes(size));
                self.asks.show(GetterStep::Coming, text, part as f32);
            }
            Step::Done => {
                self.asks.hide();
                let then = self.then.borrow_mut().take();
                if let Some(then) = then {
                    then();
                }
            }
            Step::Failed(why) => {
                let text = match why {
                    Why::NoInternet => "No internet",
                    Why::NoSpace => "The disk is full",
                    Why::Unfit => "Flathub has none that fits",
                    Why::Cancelled => return,
                };
                self.asks.show(GetterStep::Failed, text.into(), 0.);
            }
        }
    }
}

impl<A: Asks> Drop for Getter<A> {
    fn drop(&mut self) {
        self.stop.borrow().store(true, Ordering::Relaxed);
    }
}
