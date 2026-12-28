//! Two fingers that move apart or together on a touchpad. The library under our windows (winit)
//! doesn't tell about them on Wayland, so this asks the compositor itself, over the connection
//! that the window has. A thread waits for them, so that nothing happens without one.

use std::cell::RefCell;
use std::os::fd::{AsFd as _, OwnedFd};
use std::rc::Rc;
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use anyhow::Context as _;
use rustix::event::{EventfdFlags, PollFd, PollFlags, eventfd, poll};
use slint::{ComponentHandle, Timer};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_pointer::WlPointer;
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_seat::{self, WlSeat};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, WEnum, delegate_noop};
use wayland_protocols::wp::pointer_gestures::zv1::client::zwp_pointer_gesture_pinch_v1::{
    self, ZwpPointerGesturePinchV1,
};
use wayland_protocols::wp::pointer_gestures::zv1::client::zwp_pointer_gestures_v1::ZwpPointerGesturesV1;

use crate::pick::parent;

struct Listener {
    gestures: ZwpPointerGesturesV1,
    pinch: Option<(WlPointer, ZwpPointerGesturePinchV1)>,
    /// How far apart the fingers are, compared to when they came down.
    apart: f64,
    pinched: Box<dyn Fn(f32) + Send>,
}

impl Dispatch<WlRegistry, GlobalListContents> for Listener {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
delegate_noop!(Listener: ZwpPointerGesturesV1);
delegate_noop!(Listener: ignore WlPointer);

impl Dispatch<WlSeat, ()> for Listener {
    fn event(
        listener: &mut Self,
        seat: &WlSeat,
        event: wl_seat::Event,
        (): &(),
        _: &Connection,
        queue: &QueueHandle<Self>,
    ) {
        // A touchpad or mouse may come later.
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(has),
        } = event
            && has.contains(wl_seat::Capability::Pointer)
            && listener.pinch.is_none()
        {
            let pointer = seat.get_pointer(queue, ());
            let pinch = listener.gestures.get_pinch_gesture(&pointer, queue, ());
            listener.pinch = Some((pointer, pinch));
        }
    }
}

impl Dispatch<ZwpPointerGesturePinchV1, ()> for Listener {
    fn event(
        listener: &mut Self,
        _: &ZwpPointerGesturePinchV1,
        event: zwp_pointer_gesture_pinch_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwp_pointer_gesture_pinch_v1::Event::Begin { .. } => listener.apart = 1.,
            zwp_pointer_gesture_pinch_v1::Event::Update { scale, .. } if scale > 0. => {
                let by = scale / listener.apart;
                listener.apart = scale;
                (listener.pinched)(by as f32);
            }
            _ => {}
        }
    }
}

/// For as long as this is there. It has to go before the window's connection does.
pub struct Pinches {
    stop: Arc<OwnedFd>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Pinches {
    fn drop(&mut self) {
        let told = rustix::io::write(&*self.stop, &1u64.to_ne_bytes());
        if let Some(thread) = self.thread.take().filter(|_| told.is_ok()) {
            let _ = thread.join();
        }
    }
}

/// Follows them once the window is there, until the end of what this gives.
pub fn when_open<W: ComponentHandle + 'static>(
    window: &W,
    pinched: impl Fn(W, f32) + Copy + Send + 'static,
) -> Rc<RefCell<Option<Pinches>>> {
    let window = window.as_weak();
    let pinches = Rc::new(RefCell::new(None));
    let later = pinches.clone();
    // The window gets its connection a moment after it was told to show itself.
    const SOON: Duration = Duration::from_millis(300); // not a design value
    Timer::single_shot(SOON, move || {
        let Some(shown) = window.upgrade() else {
            return;
        };
        let followed = follow(shown.window(), move |by| {
            let _ = window.upgrade_in_event_loop(move |window| pinched(window, by));
        });
        match followed {
            Ok(followed) => *later.borrow_mut() = Some(followed),
            Err(err) => log::warn!("no zooming with two fingers: {err:#}"),
        }
    });
    pinches
}

/// `pinched` gets how much larger to make it each time, like 1.02. It runs on another thread.
fn follow(
    window: &slint::Window,
    pinched: impl Fn(f32) + Send + 'static,
) -> anyhow::Result<Pinches> {
    let connection = parent::connection(window)?;
    let (globals, mut queue) = registry_queue_init::<Listener>(&connection)?;
    let handle = queue.handle();
    let gestures = globals.bind(&handle, 1..=1, ())?;
    let _seat: WlSeat = globals.bind(&handle, 1..=1, ())?;
    let mut listener = Listener {
        gestures,
        pinch: None,
        apart: 1.,
        pinched: Box::new(pinched),
    };
    let stop = Arc::new(eventfd(0, EventfdFlags::CLOEXEC)?);
    let stopped = stop.clone();
    let thread = thread::Builder::new()
        .name("pinches".into())
        .spawn(move || {
            if let Err(err) = listen(&mut queue, &mut listener, &stopped) {
                log::warn!("no more pinches: {err:#}");
            }
            if let Some((_, pinch)) = listener.pinch.take() {
                pinch.destroy();
            }
            let _ = queue.flush();
        });
    Ok(Pinches {
        stop,
        thread: Some(thread.context("can't start a thread")?),
    })
}

fn listen(
    queue: &mut EventQueue<Listener>,
    listener: &mut Listener,
    stop: &OwnedFd,
) -> anyhow::Result<()> {
    loop {
        queue.dispatch_pending(listener)?;
        queue.flush()?;
        // None: something came in between.
        let Some(reading) = queue.prepare_read() else {
            continue;
        };
        let connection = reading.connection_fd();
        let mut ready = [
            PollFd::from_borrowed_fd(connection, PollFlags::IN),
            PollFd::from_borrowed_fd(stop.as_fd(), PollFlags::IN),
        ];
        match poll(&mut ready, None) {
            Err(rustix::io::Errno::INTR) => continue,
            result => result?,
        };
        if !ready[1].revents().is_empty() {
            return Ok(());
        }
        match reading.read() {
            // The window's own thread was faster.
            Err(wayland_client::backend::WaylandError::Io(err))
                if err.kind() == std::io::ErrorKind::WouldBlock => {}
            result => {
                result?;
            }
        }
    }
}
