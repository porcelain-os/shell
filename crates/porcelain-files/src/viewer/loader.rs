//! Reads pictures with glycin, which GTK uses, too: a small program without internet and without
//! the person's files does the work, so a harmful picture harms nothing.
//!
//! The library is only opened for the first picture. Files itself starts without it.

use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::OnceLock;
use std::time::Duration;

use slint::{Rgba8Pixel, SharedPixelBuffer};

pub type Pixels = SharedPixelBuffer<Rgba8Pixel>;

/// A picture takes at most this much memory. A few bytes can claim to be one of any size.
pub const MOST_MEMORY: u64 = 500 << 20;
/// Drawings have no size of their own: they are drawn this large.
const DRAWING: u32 = 2400; // not a design value

/// The program inside its own locked room. There is a choice without one, which is never used.
const BWRAP: c_uint = 1;
/// Red, green, blue, and how much of it covers what is behind, already multiplied.
const RGBA: (c_uint, c_uint) = (1 << 2, 2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// It's larger than [`MOST_MEMORY`].
    TooLarge,
    /// It's broken, or no picture we know.
    Unreadable,
}

type Object = *mut c_void;

#[repr(C)]
struct GError {
    domain: u32,
    code: c_int,
    message: *const c_char,
}

type Read = unsafe extern "C" fn(Object, *mut *mut GError) -> Object;
type Number = unsafe extern "C" fn(Object) -> u32;

struct Library {
    file: unsafe extern "C" fn(*const c_char) -> Object,
    unref: unsafe extern "C" fn(Object),
    error_free: unsafe extern "C" fn(*mut GError),
    bytes_data: unsafe extern "C" fn(Object, *mut usize) -> *const u8,
    loader: unsafe extern "C" fn(Object) -> Object,
    sandbox: unsafe extern "C" fn(Object, c_uint),
    formats: unsafe extern "C" fn(Object, c_uint),
    load: Read,
    kind: unsafe extern "C" fn(Object) -> *const c_char,
    width: Number,
    height: Number,
    next: Read,
    request: unsafe extern "C" fn() -> Object,
    scale: unsafe extern "C" fn(Object, u32, u32),
    specific: unsafe extern "C" fn(Object, Object, *mut *mut GError) -> Object,
    delay: unsafe extern "C" fn(Object) -> i64,
    frame_width: Number,
    frame_height: Number,
    stride: Number,
    format: Number,
    bytes: unsafe extern "C" fn(Object) -> Object,
}

fn library() -> Option<&'static Library> {
    static LIBRARY: OnceLock<Option<Library>> = OnceLock::new();
    LIBRARY
        .get_or_init(|| {
            // SAFETY: a name that ends with a zero; the library stays open for good.
            let handle = unsafe { libc::dlopen(c"libglycin-2.so.0".as_ptr(), libc::RTLD_NOW) };
            if handle.is_null() {
                log::warn!("glycin isn't there, so no picture can be shown");
                return None;
            }
            /// A function of the library or of GLib, which it uses. Its type is the field's.
            macro_rules! find {
                ($name:literal) => {{
                    // SAFETY: the handle is open.
                    let found = unsafe { libc::dlsym(handle, $name.as_ptr()) };
                    if found.is_null() {
                        log::warn!("glycin has no {:?}", $name);
                        return None;
                    }
                    #[allow(clippy::missing_transmute_annotations, reason = "it's the field's")]
                    // SAFETY: the types above are those of glycin.h and GLib's headers.
                    unsafe {
                        std::mem::transmute(found)
                    }
                }};
            }
            Some(Library {
                file: find!(c"g_file_new_for_path"),
                unref: find!(c"g_object_unref"),
                error_free: find!(c"g_error_free"),
                bytes_data: find!(c"g_bytes_get_data"),
                loader: find!(c"gly_loader_new"),
                sandbox: find!(c"gly_loader_set_sandbox_selector"),
                formats: find!(c"gly_loader_set_accepted_memory_formats"),
                load: find!(c"gly_loader_load"),
                kind: find!(c"gly_image_get_mime_type"),
                width: find!(c"gly_image_get_width"),
                height: find!(c"gly_image_get_height"),
                next: find!(c"gly_image_next_frame"),
                request: find!(c"gly_frame_request_new"),
                scale: find!(c"gly_frame_request_set_scale"),
                specific: find!(c"gly_image_get_specific_frame"),
                delay: find!(c"gly_frame_get_delay"),
                frame_width: find!(c"gly_frame_get_width"),
                frame_height: find!(c"gly_frame_get_height"),
                stride: find!(c"gly_frame_get_stride"),
                format: find!(c"gly_frame_get_memory_format"),
                bytes: find!(c"gly_frame_get_buf_bytes"),
            })
        })
        .as_ref()
}

/// One of GLib's objects, let go of at the end.
struct Held(&'static Library, NonNull<c_void>);

impl Held {
    fn new(library: &'static Library, object: Object) -> Option<Self> {
        NonNull::new(object).map(|object| Self(library, object))
    }

    fn get(&self) -> Object {
        self.1.as_ptr()
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        // SAFETY: it is ours, and this is the only time.
        unsafe { (self.0.unref)(self.get()) }
    }
}

/// Who reads pictures. In tests, someone else.
pub trait Source: Send + Sync {
    fn open(&self, path: &Path) -> Result<Box<dyn Frames>, Trouble>;
}

/// An open picture, whose frames come one after the other.
pub trait Frames {
    /// The next one; after the last one the first comes again.
    fn next(&mut self) -> Result<Frame, Trouble>;
}

pub struct Glycin;

impl Source for Glycin {
    fn open(&self, path: &Path) -> Result<Box<dyn Frames>, Trouble> {
        Ok(Box::new(Picture::open(path)?))
    }
}

struct Picture {
    path: PathBuf,
    library: &'static Library,
    image: Held,
    drawing: bool,
    size: (u32, u32),
}

/// What is shown of it at a time.
pub struct Frame {
    pub pixels: Pixels,
    /// How long, if there is another one.
    pub lasts: Option<Duration>,
}

impl Picture {
    fn open(path: &Path) -> Result<Self, Trouble> {
        let library = library().ok_or(Trouble::Unreadable)?;
        let name = CString::new(path.as_os_str().as_bytes()).map_err(|_| Trouble::Unreadable)?;
        // SAFETY: each object is checked before it is used, and lives longer than its use.
        let (image, drawing, size) = unsafe {
            let file = Held::new(library, (library.file)(name.as_ptr()));
            let file = file.ok_or(Trouble::Unreadable)?;
            let loader = Held::new(library, (library.loader)(file.get()));
            let loader = loader.ok_or(Trouble::Unreadable)?;
            (library.sandbox)(loader.get(), BWRAP);
            (library.formats)(loader.get(), RGBA.0);
            let image = ask(library, path, |error| (library.load)(loader.get(), error))?;
            let kind = (library.kind)(image.get());
            let drawing =
                !kind.is_null() && CStr::from_ptr(kind).to_bytes().starts_with(b"image/svg");
            let size = ((library.width)(image.get()), (library.height)(image.get()));
            (image, drawing, size)
        };
        if !drawing && !fits(size) {
            return Err(Trouble::TooLarge);
        }
        Ok(Self {
            path: path.into(),
            library,
            image,
            drawing,
            size,
        })
    }
}

/// Files that ask for less than this mean "a usual speed", as every browser reads them.
const TOO_FAST: Duration = Duration::from_millis(15); // not a design value
const INSTEAD: Duration = Duration::from_millis(100); // not a design value

impl Frames for Picture {
    fn next(&mut self) -> Result<Frame, Trouble> {
        let library = self.library;
        let path = &self.path;
        // SAFETY: as above.
        unsafe {
            let frame = if self.drawing {
                let request = Held::new(library, (library.request)()).ok_or(Trouble::Unreadable)?;
                let (wide, high) = drawn(self.size);
                (library.scale)(request.get(), wide, high);
                ask(library, path, |error| {
                    (library.specific)(self.image.get(), request.get(), error)
                })?
            } else {
                ask(library, path, |error| {
                    (library.next)(self.image.get(), error)
                })?
            };
            let frame = frame.get();
            let size = ((library.frame_width)(frame), (library.frame_height)(frame));
            let stride = (library.stride)(frame) as usize;
            if (library.format)(frame) != RGBA.1 {
                log::warn!("glycin sent colors we didn't ask for");
                return Err(Trouble::Unreadable);
            }
            if !fits(size) {
                return Err(Trouble::TooLarge);
            }
            // These belong to the frame.
            let bytes = NonNull::new((library.bytes)(frame)).ok_or(Trouble::Unreadable)?;
            let mut length = 0;
            let data = (library.bytes_data)(bytes.as_ptr(), &mut length);
            let pixels = (!data.is_null())
                .then(|| copied(std::slice::from_raw_parts(data, length), size, stride));
            let lasts = (library.delay)(frame);
            Ok(Frame {
                pixels: pixels.flatten().ok_or(Trouble::Unreadable)?,
                // Zero is a still picture. Some films say almost nothing, and mean a tenth.
                lasts: (lasts > 0 && !self.drawing).then(|| {
                    let lasts = Duration::from_micros(lasts as u64);
                    if lasts < TOO_FAST { INSTEAD } else { lasts }
                }),
            })
        }
    }
}

/// SAFETY: `call` gives an object of its own or an error, as GLib's functions do.
unsafe fn ask(
    library: &'static Library,
    path: &Path,
    call: impl FnOnce(*mut *mut GError) -> Object,
) -> Result<Held, Trouble> {
    let mut error: *mut GError = std::ptr::null_mut();
    let object = call(&mut error);
    if let Some(found) = NonNull::new(error) {
        // SAFETY: an error of GLib has words that end with a zero, and is ours.
        unsafe {
            let words = CStr::from_ptr(found.as_ref().message).to_string_lossy();
            let first = words.lines().next().unwrap_or_default();
            log::warn!("can't read {}: {first}", path.display());
            (library.error_free)(found.as_ptr());
        }
    }
    Held::new(library, object).ok_or(Trouble::Unreadable)
}

fn fits((wide, high): (u32, u32)) -> bool {
    let bytes = (u64::from(wide) * u64::from(high)).saturating_mul(4);
    wide > 0 && high > 0 && bytes <= MOST_MEMORY
}

/// How large a drawing is drawn: in its own shape, whatever it says its size is.
fn drawn((wide, high): (u32, u32)) -> (u32, u32) {
    let (wide, high) = (f64::from(wide.max(1)), f64::from(high.max(1)));
    let by = f64::from(DRAWING) / wide.max(high);
    [wide, high]
        .map(|side| ((side * by).round() as u32).max(1))
        .into()
}

/// The rows without what may be between them. None if there are fewer than there should be.
fn copied(data: &[u8], (wide, high): (u32, u32), stride: usize) -> Option<Pixels> {
    let row = wide as usize * 4;
    let needed = stride.checked_mul(high as usize - 1)?.checked_add(row)?;
    if stride < row || data.len() < needed {
        return None;
    }
    let mut pixels = Pixels::new(wide, high);
    let to = pixels.make_mut_bytes().chunks_exact_mut(row);
    for (to, from) in to.zip(data.chunks(stride)) {
        to.copy_from_slice(&from[..row]);
    }
    Some(pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_that_are_too_short_are_refused() {
        let data = [7u8; 4 * 2 * 3];
        assert!(copied(&data, (2, 3), 8).is_some());
        assert!(
            copied(&data, (2, 3), 12).is_none(),
            "the last row is missing"
        );
        assert!(copied(&data, (3, 2), 8).is_none(), "rows would overlap");
        assert!(copied(&data[..23], (2, 3), 8).is_none());
        assert!(copied(&data, (2, u32::MAX), usize::MAX).is_none());
        let between = [1, 1, 1, 1, 9, 9, 2, 2, 2, 2];
        let pixels = copied(&between, (1, 2), 6).unwrap();
        assert_eq!(pixels.as_bytes(), [1, 1, 1, 1, 2, 2, 2, 2]);
    }

    #[test]
    fn sizes() {
        assert!(fits((12_000, 9_000)) && !fits((60_000, 60_000)));
        assert!(!fits((0, 5)) && !fits((u32::MAX, u32::MAX)));
        assert_eq!(drawn((24, 12)), (2400, 1200));
        assert_eq!(drawn((0, 0)), (2400, 2400));
        assert_eq!(drawn((1_000_000, 1)), (2400, 1));
    }
}
