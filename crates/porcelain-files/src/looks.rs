//! Small pictures of pictures, and what else takes a moment to find out about a file. Threads do
//! that, the last wish first: what is on the screen now comes before what was scrolled past.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, File};
use std::io::BufReader;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;

use image::{DynamicImage, ImageDecoder as _, ImageReader, Limits};
use porcelain_theme::file;
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

/// So many are kept, a few screens full, and not more memory than this.
const KEPT: usize = 300;
const MOST_KEPT: usize = 32 << 20;
/// How much larger than usual they are made. Icons of any size in between show the next larger one,
/// so moving the slider doesn't read every picture again and again.
const SIZES: [f64; 3] = [1., 1.75, file::ICON_LARGEST / file::PICTURE]; // not a design value
/// Wishes from further back are forgotten; who still wants them asks again.
const WISHES: usize = 200;
/// A picture may take this much memory while it is read. A few bytes can claim to be a picture of
/// any size.
const MOST_MEMORY: u64 = 400 << 20;
/// A bigger file isn't read just to show it small.
const BIGGEST: u64 = 200 << 20;

type Pixels = SharedPixelBuffer<Rgba8Pixel>;
/// Changed or replaced, it is another picture.
type Key = (PathBuf, i64, u64);

#[derive(Default)]
struct Wishes {
    list: Vec<(Key, (u32, u32))>,
    /// With how wide it was asked for.
    done: Vec<(Key, u32, Option<Pixels>)>,
    over: bool,
}

type Shared = Arc<(Mutex<Wishes>, Condvar)>;

#[derive(Clone, Default)]
struct Look {
    /// `None` while it is asked for, or if it can't be shown.
    image: Option<Image>,
    /// How wide it was asked for.
    asked: u32,
}

impl Look {
    fn bytes(&self) -> usize {
        let size = self.image.as_ref().map(Image::size).unwrap_or_default();
        size.width as usize * size.height as usize * 4
    }
}

/// The small pictures for the icons, and how names are shown.
pub struct Looks {
    shared: Shared,
    known: RefCell<HashMap<Key, Look>>,
    order: RefCell<VecDeque<Key>>,
    /// All that are kept together, in bytes.
    taken: Cell<usize>,
    pub scale: Cell<f32>,
    /// How large the icons are, in pixels of the design.
    pub picture: Cell<f64>,
    /// Whether names show their endings.
    pub endings: Cell<bool>,
    /// Only the icons show them.
    pub on: Cell<bool>,
}

impl Looks {
    /// `tell` is called from another thread when there are new ones.
    pub fn new(tell: impl Fn() + Send + Clone + 'static) -> Self {
        let shared = Shared::default();
        // The rest of the computer stays free for the rest.
        let threads = thread::available_parallelism().map_or(1, |all| (all.get() / 2).clamp(1, 4));
        for _ in 0..threads {
            let (shared, tell) = (shared.clone(), tell.clone());
            thread::Builder::new()
                .name("files-pictures".into())
                .spawn(move || work(&shared, tell))
                .expect("there is room for a thread");
        }
        Self {
            shared,
            known: RefCell::default(),
            order: RefCell::default(),
            taken: Cell::new(0),
            scale: Cell::new(1.),
            picture: Cell::new(file::PICTURE),
            endings: Cell::new(true),
            on: Cell::new(false),
        }
    }

    pub fn get(&self, path: PathBuf, modified: i64, size: u64) -> Option<Image> {
        if !self.on.get() || size == 0 || size > BIGGEST {
            return None;
        }
        let key = (path, modified, size);
        let larger = self.picture.get() / file::PICTURE;
        let larger = SIZES.into_iter().find(|size| *size >= larger);
        let scale = f64::from(self.scale.get()) * larger.unwrap_or(1.);
        let side = |length: f64| (length * scale).ceil() as u32;
        let to = (side(file::THUMB_WIDTH), side(file::THUMB_HEIGHT));
        let known = self.known.borrow().get(&key).cloned();
        let image = known.as_ref().and_then(|known| known.image.clone());
        if known.is_some_and(|known| known.asked >= to.0) {
            return image;
        }
        // Until the larger one is there, the small one stays.
        self.keep(
            key.clone(),
            Look {
                image: image.clone(),
                asked: to.0,
            },
        );
        let mut wishes = self.shared.0.lock().unwrap();
        wishes.list.push((key, to));
        if wishes.list.len() > WISHES {
            let (forgotten, _) = wishes.list.remove(0);
            self.forget(&forgotten);
        }
        self.shared.1.notify_one();
        image
    }

    fn keep(&self, key: Key, look: Look) {
        self.taken.set(self.taken.get() + look.bytes());
        let last = self.known.borrow_mut().insert(key.clone(), look);
        match last {
            Some(last) => self.taken.set(self.taken.get() - last.bytes()),
            None => self.order.borrow_mut().push_back(key),
        }
        while self.known.borrow().len() > KEPT || self.taken.get() > MOST_KEPT {
            let Some(oldest) = self.order.borrow_mut().pop_front() else {
                break;
            };
            self.forget(&oldest);
        }
    }

    fn forget(&self, key: &Key) {
        if let Some(look) = self.known.borrow_mut().remove(key) {
            self.taken.set(self.taken.get() - look.bytes());
        }
    }

    /// The new ones; says which files they are of.
    pub fn take(&self) -> HashSet<PathBuf> {
        let done = std::mem::take(&mut self.shared.0.lock().unwrap().done);
        let mut paths = HashSet::new();
        for (key, asked, pixels) in done {
            let Some(pixels) = pixels else { continue };
            let known = self.known.borrow().get(&key).cloned().unwrap_or_default();
            // The larger one was faster.
            if known.bytes() > pixels.as_bytes().len() {
                continue;
            }
            paths.insert(key.0.clone());
            let look = Look {
                image: Some(Image::from_rgba8_premultiplied(pixels)),
                asked: asked.max(known.asked),
            };
            self.keep(key, look);
        }
        paths
    }
}

impl Drop for Looks {
    fn drop(&mut self) {
        self.shared.0.lock().unwrap().over = true;
        self.shared.1.notify_all();
    }
}

fn work(shared: &Shared, tell: impl Fn()) {
    let (wishes, came) = &**shared;
    loop {
        let (key, to) = {
            let mut wishes = wishes.lock().unwrap();
            loop {
                if wishes.over {
                    return;
                }
                match wishes.list.pop() {
                    Some(wish) => break wish,
                    None => wishes = came.wait(wishes).unwrap(),
                }
            }
        };
        let pixels = read(&key.0).map(|(picture, _)| fill(&picture, to));
        let found = pixels.is_some();
        wishes.lock().unwrap().done.push((key, to.0, pixels));
        if found {
            tell();
        }
    }
}

/// The picture, the right way up, and its Exif data.
fn read(path: &Path) -> Option<(DynamicImage, Option<Vec<u8>>)> {
    let mut reader = ImageReader::new(BufReader::new(File::open(path).ok()?))
        .with_guessed_format()
        .ok()?;
    let mut limits = Limits::default();
    limits.max_alloc = Some(MOST_MEMORY);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    // Not every kind keeps to the limit by itself.
    if decoder.total_bytes() > MOST_MEMORY {
        return None;
    }
    let exif = decoder.exif_metadata().ok().flatten();
    let turned = decoder.orientation().ok();
    let mut picture = DynamicImage::from_decoder(decoder).ok()?;
    if let Some(turned) = turned {
        picture.apply_orientation(turned);
    }
    Some((picture, exif))
}

/// Just big enough to fill this many pixels.
fn fill(picture: &DynamicImage, (wide, high): (u32, u32)) -> Pixels {
    let (w, h) = (picture.width().max(1), picture.height().max(1));
    let scale = (f64::from(wide) / f64::from(w)).max(f64::from(high) / f64::from(h));
    let small;
    let picture = if scale < 1. {
        let side = |length: u32| (f64::from(length) * scale).round().max(1.) as u32;
        small = picture.thumbnail_exact(side(w), side(h));
        &small
    } else {
        picture
    };
    let mut pixels = picture.to_rgba8();
    for pixel in pixels.pixels_mut() {
        let alpha = u16::from(pixel[3]);
        for color in 0..3 {
            pixel[color] = (u16::from(pixel[color]) * alpha / 255) as u8;
        }
    }
    Pixels::clone_from_slice(pixels.as_raw(), pixels.width(), pixels.height())
}

/// What the preview shows and what takes a moment.
#[derive(Default)]
pub struct Found {
    pub picture: Option<Pixels>,
    /// "4032 × 3024"
    pub pixels: Option<(u32, u32)>,
    /// Like the camera wrote it: "2026:12:18 08:41:07".
    pub taken: Option<String>,
    pub size: u64,
}

/// Finds out about the chosen things, until the preview shows something else.
pub struct Finder {
    found: Arc<Mutex<Option<Found>>>,
}

impl Finder {
    /// `picture` says how big, for one picture; otherwise their sizes are added up.
    pub fn start(
        paths: Vec<PathBuf>,
        picture: Option<(u32, u32)>,
        tell: impl FnOnce() + Send + 'static,
    ) -> Self {
        let found = Arc::new(Mutex::new(None));
        // As soon as nobody waits for it, it ends.
        let theirs = Arc::downgrade(&found);
        let find = move || {
            let mut all = Found::default();
            if let (Some(to), [path]) = (picture, &paths[..]) {
                if let Some((picture, exif)) = read(path) {
                    all.pixels = Some((picture.width(), picture.height()));
                    all.taken = exif.and_then(taken);
                    all.picture = Some(fill(&picture, to));
                }
            } else {
                all.size = size(paths, &|| theirs.strong_count() > 0);
            }
            if let Some(found) = theirs.upgrade() {
                *found.lock().unwrap() = Some(all);
                tell();
            }
        };
        thread::Builder::new()
            .name("files-preview".into())
            .spawn(find)
            .expect("there is room for a thread");
        Self { found }
    }

    pub fn take(&self) -> Option<Found> {
        self.found.lock().unwrap().take()
    }
}

fn taken(exif: Vec<u8>) -> Option<String> {
    let exif = exif::Reader::new().read_raw(exif).ok()?;
    let field = exif.get_field(exif::Tag::DateTimeOriginal, exif::In::PRIMARY)?;
    let exif::Value::Ascii(lines) = &field.value else {
        return None;
    };
    Some(String::from_utf8_lossy(lines.first()?).into_owned())
}

/// All files in there together. Another disk that shows up inside doesn't count.
fn size(mut waiting: Vec<PathBuf>, go_on: &dyn Fn() -> bool) -> u64 {
    let mut all = 0;
    let mut disks: Vec<u64> = Vec::new();
    for path in &waiting {
        disks.extend(fs::symlink_metadata(path).map(|meta| meta.dev()).ok());
    }
    while let Some(path) = waiting.pop() {
        if !go_on() {
            return all;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_dir() && disks.contains(&meta.dev()) {
            for one in fs::read_dir(&path).into_iter().flatten().flatten() {
                match one.metadata() {
                    Ok(meta) if meta.is_dir() => waiting.push(one.path()),
                    Ok(meta) if meta.is_file() => all += meta.len(),
                    _ => {}
                }
            }
        } else if meta.is_file() {
            all += meta.len();
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_fills_its_place() {
        let picture = DynamicImage::new_rgba8(4000, 1000);
        let small = fill(&picture, (120, 90));
        assert_eq!((small.width(), small.height()), (360, 90));
        // A small one isn't blown up here.
        let small = fill(&DynamicImage::new_rgba8(10, 10), (120, 90));
        assert_eq!((small.width(), small.height()), (10, 10));
        let line = fill(&DynamicImage::new_rgba8(20_000, 1), (120, 90));
        assert_eq!((line.width(), line.height()), (20_000, 1));
    }

    #[test]
    fn what_only_claims_to_be_a_picture() {
        let file = std::env::temp_dir().join(format!("files-huge-{}.bmp", std::process::id()));
        // 60,000 pixels wide and high, in 54 bytes.
        let mut bmp = b"BM\x36\0\0\0\0\0\0\0\x36\0\0\0\x28\0\0\0".to_vec();
        bmp.extend(60_000_u32.to_le_bytes());
        bmp.extend(60_000_u32.to_le_bytes());
        bmp.extend(b"\x01\0\x18\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0");
        fs::write(&file, bmp).unwrap();
        assert!(read(&file).is_none());
        fs::write(&file, "no picture at all").unwrap();
        assert!(read(&file).is_none());
        fs::remove_file(&file).unwrap();
    }
}
