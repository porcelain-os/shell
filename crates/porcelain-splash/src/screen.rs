//! The screens of one graphics device, without a desktop. At first that is the picture that the
//! computer's firmware set up (the kernel's simpledrm), later the real graphics driver.

use std::fs::File;
use std::io;
use std::os::fd::{AsFd, BorrowedFd};

use anyhow::{Context, Result, bail};
use drm::buffer::{Buffer, DrmFourcc};
use drm::control::dumbbuffer::DumbBuffer;
use drm::control::{ClipRect, Device as _, ModeTypeFlags, connector, crtc, framebuffer};

use crate::picture::Picture;

struct Card(File);

impl AsFd for Card {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}
impl drm::Device for Card {}
impl drm::control::Device for Card {}

struct Output {
    crtc: crtc::Handle,
    framebuffer: framebuffer::Handle,
    buffer: DumbBuffer,
    picture: Picture,
}

pub struct Screens {
    card: Card,
    outputs: Vec<Output>,
}

impl Screens {
    /// Shows the background on every connected screen. Fails if there is none, or if another
    /// program has them.
    pub fn take(device: File) -> Result<Self> {
        let mut screens = Self {
            card: Card(device),
            outputs: Vec::new(),
        };
        let card = &screens.card;
        let all = card.resource_handles().context("not a screen")?;
        for &handle in all.connectors() {
            // As the driver knows it. Asking the screens anew would stop the dots for a moment.
            let Ok(connector) = card.get_connector(handle, false) else {
                continue;
            };
            if connector.state() != connector::State::Connected {
                continue;
            }
            let taken = |crtc: &crtc::Handle| screens.outputs.iter().any(|o| o.crtc == *crtc);
            // What the screen shows already stays as it is: changing it makes it black for a second.
            let current = connector.current_encoder();
            let current = current.and_then(|encoder| card.get_encoder(encoder).ok()?.crtc());
            let current = current.filter(|crtc| !taken(crtc));
            let running = current.and_then(|crtc| card.get_crtc(crtc).ok()?.mode());
            let possible = connector
                .encoders()
                .iter()
                .filter_map(|&e| card.get_encoder(e).ok());
            let mut possible = possible.flat_map(|e| all.filter_crtcs(e.possible_crtcs()));
            let Some(crtc) = current.or_else(|| possible.find(|crtc| !taken(crtc))) else {
                continue;
            };
            let modes = connector.modes();
            let best = modes
                .iter()
                .find(|m| m.mode_type().contains(ModeTypeFlags::PREFERRED));
            let Some(mode) = running.or(best.or(modes.first()).copied()) else {
                continue;
            };

            let (width, height) = mode.size();
            let size = (width.into(), height.into());
            let mut buffer = card.create_dumb_buffer(size, DrmFourcc::Xrgb8888, 32)?;
            let picture = Picture::new(width.into(), height.into());
            let pitch = buffer.pitch() as usize;
            picture.clear(&mut card.map_dumb_buffer(&mut buffer)?, pitch);
            let framebuffer = card.add_framebuffer(&buffer, 24, 32)?;
            card.set_crtc(crtc, Some(framebuffer), (0, 0), &[handle], Some(mode))
                .context("another program has the screen")?;
            screens.outputs.push(Output {
                crtc,
                framebuffer,
                buffer,
                picture,
            });
        }
        if screens.outputs.is_empty() {
            bail!("no screen is connected");
        }
        Ok(screens)
    }

    /// Draws the dots. An error means that the device is gone: its real driver took over.
    pub fn draw(&mut self, time: f64, strength: f32) -> io::Result<()> {
        for output in &mut self.outputs {
            let pitch = output.buffer.pitch() as usize;
            let mut pixels = self.card.map_dumb_buffer(&mut output.buffer)?;
            output.picture.draw(time, strength, &mut pixels, pitch);
            drop(pixels);
            let [left, top, right, bottom] = output.picture.dots().map(|v| v as u16);
            let clip = ClipRect::new(left, top, right, bottom);
            match self.card.dirty_framebuffer(output.framebuffer, &[clip]) {
                // Drivers that show the memory as it is don't have it.
                Err(err) if err.raw_os_error() == Some(rustix::io::Errno::NOSYS.raw_os_error()) => {
                }
                other => other?,
            }
        }
        Ok(())
    }

    /// Lets another program show something. Until it does, the last picture stays.
    pub fn release(&self) -> io::Result<()> {
        use drm::Device as _;
        self.card.release_master_lock()
    }

    /// Whether another program shows something now.
    pub fn replaced(&self) -> bool {
        self.outputs.iter().any(|output| {
            let now = self.card.get_crtc(output.crtc);
            now.is_ok_and(|now| now.framebuffer() != Some(output.framebuffer))
        })
    }
}
