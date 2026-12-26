//! The program that reads the file. It gets the file and a line to the Viewer, and nothing else.

use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::AsFd as _;
use std::sync::Arc;

use anyhow::Context as _;
use hayro::hayro_interpret::font::{Glyph, GlyphRun};
use hayro::hayro_interpret::hayro_cmap::BfString;
use hayro::hayro_interpret::{
    BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps,
    InterpreterCache, InterpreterSettings, SoftMask, interpret_page,
};
use hayro::hayro_syntax::page::Page;
use hayro::hayro_syntax::{DecryptionError, LoadPdfError, Pdf};
use hayro::kurbo::{Affine, BezPath, Point, Rect as Box4};
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::vello_cpu::{
    Pixmap, RasterizerSettings, RenderContext, RenderSettings as Drawing, Resources, TargetInit,
};
use hayro::{RenderCache, RenderSettings, render_into};
use porcelain_room::May;
use rustix::mm::{MapFlags, ProtFlags, mmap, munmap};

use crate::line::{self, Ask};
use crate::{Fault, Letters, Part, Rect};

/// Memory, and what is only mapped, on top of the file itself.
const MOST_MEMORY: u64 = 2 << 30;

/// What was read stays for the next page, but not forever.
const FRESH_AFTER: usize = 24;

/// The file as memory: only the parts that are looked at are read.
struct Mapped {
    at: *mut std::ffi::c_void,
    size: usize,
}

// SAFETY: nobody writes to it here.
unsafe impl Send for Mapped {}
// SAFETY: as above.
unsafe impl Sync for Mapped {}

impl Mapped {
    fn new(file: &File) -> anyhow::Result<Self> {
        let size = usize::try_from(file.metadata()?.len())?;
        anyhow::ensure!(size > 0, "the file is empty");
        // SAFETY: a new piece of memory. If another program shortens the file meanwhile, this
        // program ends, and the Viewer starts it again.
        let at = unsafe {
            mmap(
                std::ptr::null_mut(),
                size,
                ProtFlags::READ,
                MapFlags::PRIVATE,
                file.as_fd(),
                0,
            )?
        };
        Ok(Self { at, size })
    }
}

impl AsRef<[u8]> for Mapped {
    fn as_ref(&self) -> &[u8] {
        // SAFETY: mapped until it is dropped.
        unsafe { std::slice::from_raw_parts(self.at.cast(), self.size) }
    }
}

impl Drop for Mapped {
    fn drop(&mut self) {
        // SAFETY: nothing borrows it anymore.
        let _ = unsafe { munmap(self.at, self.size) };
    }
}

/// The whole program: the line is its input, and the file its output, which it only reads.
pub fn run() -> anyhow::Result<()> {
    let line = File::from(io::stdin().as_fd().try_clone_to_owned()?);
    let file = File::from(io::stdout().as_fd().try_clone_to_owned()?);
    let data = Mapped::new(&file)?;
    lock(data.size as u64).context("this isn't locked")?;
    Ok(serve(line, data)?)
}

/// `file` is how large it is. There is no way back.
pub fn lock(file: u64) -> io::Result<()> {
    porcelain_room::lock(MOST_MEMORY.saturating_add(file), May::Nothing)
}

/// The same without being locked, for tests.
pub(crate) fn bare(line: impl Read + Write, file: &File) -> anyhow::Result<()> {
    Ok(serve(line, Mapped::new(file)?)?)
}

fn serve(mut line: impl Read + Write, data: Mapped) -> io::Result<()> {
    let data = Arc::new(data);
    // Until a password fits.
    let pdf = loop {
        let Some(ask) = Ask::hear(&mut line)? else {
            return Ok(());
        };
        let opened = match ask {
            Ask::Open(password) => open(&data, &password),
            _ => Err(Fault::Broken),
        };
        match opened {
            Ok(pdf) => break pdf,
            Err(fault) => line::refuse(&mut line, fault)?,
        }
    };
    let pages = pdf.pages();
    let sizes: Vec<_> = pages
        .iter()
        .take(line::MOST_PAGES)
        .map(|page| {
            let (wide, high) = page.render_dimensions();
            let fair = |side: f32| if line::may_be(side) { side.max(1.) } else { 1. };
            (fair(wide), fair(high))
        })
        .collect();
    line::send_sizes(&mut line, &sizes)?;
    let mut cache = RenderCache::new();
    let mut drawn = 0;
    while let Some(ask) = Ask::hear(&mut line)? {
        match ask {
            Ask::Draw(part) => {
                let page = pages.get(part.page as usize);
                match page.and_then(|page| draw(page, &cache, part)) {
                    Some(pixels) => line::send_pixels(&mut line, pixels.data_as_u8_slice())?,
                    None => line::refuse(&mut line, Fault::Broken)?,
                }
                drawn += 1;
                if drawn % FRESH_AFTER == 0 {
                    cache = RenderCache::new();
                }
            }
            Ask::Letters(page) => match pages.get(page as usize) {
                Some(page) => line::send_letters(&mut line, &letters(page))?,
                None => line::refuse(&mut line, Fault::Broken)?,
            },
            Ask::Open(_) => line::refuse(&mut line, Fault::Broken)?,
        }
    }
    Ok(())
}

fn open(data: &Arc<Mapped>, password: &str) -> Result<Pdf, Fault> {
    let fault = match Pdf::new_with_password(data.clone(), password) {
        Ok(pdf) if pdf.pages().is_empty() => return Err(Fault::Broken),
        Ok(pdf) => return Ok(pdf),
        Err(fault) => fault,
    };
    match fault {
        LoadPdfError::Decryption(DecryptionError::PasswordProtected) => Err(Fault::Locked),
        _ => Err(Fault::Broken),
    }
}

fn draw<'a>(page: &'a Page<'a>, cache: &RenderCache<'a>, part: Part) -> Option<Pixmap> {
    let (width, height) = (
        u16::try_from(part.width).ok()?,
        u16::try_from(part.height).ok()?,
    );
    if width == 0 || height == 0 {
        return None;
    }
    let (wide, high) = page.render_dimensions();
    let transform = Affine::translate((-f64::from(part.x), -f64::from(part.y)))
        * Affine::scale_non_uniform(
            f64::from(part.whole.0) / f64::from(wide),
            f64::from(part.whole.1) / f64::from(high),
        )
        * hayro_transform(page);
    // One thread: others couldn't be started in here.
    let drawing = Drawing {
        num_threads: 0,
        ..Default::default()
    };
    let mut context = RenderContext::new_with(width, height, drawing);
    render_into(
        page,
        cache,
        &InterpreterSettings::default(),
        &RenderSettings::default(),
        &mut context,
        transform,
    );
    context.flush();
    let mut pixels = Pixmap::new(width, height);
    context.render_with(
        &mut pixels,
        &mut Resources::default(),
        RasterizerSettings {
            target_init: TargetInit::Clear(WHITE),
            ..Default::default()
        },
    );
    Some(pixels)
}

/// From the page's own directions to ours: from the upper left corner, down and to the right.
fn hayro_transform(page: &Page<'_>) -> Affine {
    use hayro::hayro_interpret::util::TransformExt as _;
    page.initial_transform(true).to_kurbo()
}

#[derive(Default)]
struct Listener {
    letters: Letters,
}

impl<'a> Device<'a> for Listener {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'a>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(
        &mut self,
        _: f32,
        _: Option<SoftMask<'a>>,
        _: BlendMode,
        _: bool,
        _: bool,
    ) {
    }
    fn draw_image(&mut self, _: Image<'a, '_>, _: ImageDrawProps<'a>) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}

    // Hidden letters too: a scanned page has its recognized words like that.
    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, _: &DrawMode) {
        for placed in run.glyphs() {
            let letters = &mut self.letters;
            if !line::fits(letters) {
                return;
            }
            let glyph: &Glyph<'_> = placed;
            let before = letters.text.len();
            match glyph.as_unicode() {
                Some(BfString::Char(one)) => letters.text.push(one),
                Some(BfString::String(some)) if some.len() <= 64 => letters.text.push_str(&some),
                _ => continue,
            }
            let width = match glyph {
                Glyph::Outline(glyph) => glyph.advance_width(),
                Glyph::Type3(glyph) => glyph.advance_width(),
            };
            // About what letters reach above and below their line, in thousandths of their size.
            let (up, down) = (800., -200.);
            let width = f64::from(width.unwrap_or(500.));
            let place = props.transform * placed.transform();
            let corners = [(0., down), (width, down), (0., up), (width, up)];
            let mut corners = corners.map(|(x, y)| place * Point::new(x, y)).into_iter();
            let first = corners.next().unwrap_or_default();
            let around = corners.fold(Box4::from_points(first, first), |a, b| a.union_pt(b));
            let place = Rect {
                x: around.x0 as f32,
                y: around.y0 as f32,
                width: around.width() as f32,
                height: around.height() as f32,
            };
            let fair = [place.x, place.y, place.width, place.height];
            if fair.into_iter().all(line::may_be) {
                let end = letters.text.len() as u32;
                letters.all.push((end, place));
            } else {
                letters.text.truncate(before);
            }
        }
    }
}

fn letters<'a>(page: &'a Page<'a>) -> Letters {
    let (wide, high) = page.render_dimensions();
    let cache = InterpreterCache::new();
    let mut context = Context::new(
        hayro_transform(page),
        Box4::new(0., 0., wide.into(), high.into()),
        &cache,
        page.xref(),
        InterpreterSettings::default(),
    );
    let mut listener = Listener::default();
    interpret_page(page, &mut context, &mut listener);
    listener.letters
}
