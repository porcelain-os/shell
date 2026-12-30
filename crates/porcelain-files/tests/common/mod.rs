//! The window without a screen: real clicks and keys go in, and pictures can come out.
#![allow(dead_code)]

use std::cell::RefCell;
use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

use porcelain_files::disks::DisksApp;
use porcelain_files::film::Film;
use porcelain_files::install::Install;
use porcelain_files::paper::Paper;
use porcelain_files::properties::Properties;
use porcelain_files::text::TextApp;
use porcelain_files::viewer::Viewer;
use porcelain_files::{Files, ui};
use slint::platform::software_renderer::{
    MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType,
};
use slint::platform::{
    Clipboard, EventLoopProxy, Key, Platform, PointerEventButton, WindowAdapter, WindowEvent,
};
use slint::{
    ComponentHandle as _, LogicalPosition, Model as _, PhysicalSize, PlatformError, SharedString,
};

type Task = Box<dyn FnOnce() + Send>;
type Tasks = Arc<Mutex<VecDeque<Task>>>;

struct Still {
    start: Instant,
    last: Rc<RefCell<Option<Rc<MinimalSoftwareWindow>>>>,
    tasks: Tasks,
    /// What was copied, and what was only chosen.
    clipboards: RefCell<[Option<String>; 2]>,
}

struct Proxy(Tasks);

impl EventLoopProxy for Proxy {
    fn quit_event_loop(&self) -> Result<(), slint::EventLoopError> {
        Ok(())
    }
    fn invoke_from_event_loop(&self, task: Task) -> Result<(), slint::EventLoopError> {
        self.0.lock().unwrap().push_back(task);
        Ok(())
    }
}

impl Platform for Still {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
        self.last.replace(Some(window.clone()));
        Ok(window)
    }
    fn duration_since_start(&self) -> Duration {
        self.start.elapsed()
    }
    fn set_clipboard_text(&self, text: &str, which: Clipboard) {
        let which = usize::from(which == Clipboard::SelectionClipboard);
        self.clipboards.borrow_mut()[which] = Some(text.into());
    }
    fn clipboard_text(&self, which: Clipboard) -> Option<String> {
        let which = usize::from(which == Clipboard::SelectionClipboard);
        self.clipboards.borrow()[which].clone()
    }
    fn new_event_loop_proxy(&self) -> Option<Box<dyn EventLoopProxy>> {
        Some(Box::new(Proxy(self.tasks.clone())))
    }
}

/// All windows of a test, one after the other.
pub struct Desk {
    last: Rc<RefCell<Option<Rc<MinimalSoftwareWindow>>>>,
    tasks: Tasks,
    pub home: PathBuf,
    ours: bool,
}

impl Desk {
    /// Makes a new home folder, too, and it's gone at the end.
    pub fn new() -> Self {
        let base = std::env::var_os("FILES_TEST_HOME").map(PathBuf::from);
        let base = base.unwrap_or_else(|| PathBuf::from(env!("CARGO_TARGET_TMPDIR")));
        let home = base.join(format!("window-{}/sim", std::process::id()));
        fs::create_dir_all(&home).unwrap();
        let mut desk = Self::at(&home);
        desk.ours = true;
        desk
    }

    /// In a home folder that is there already, and stays.
    pub fn at(home: &Path) -> Self {
        let home = fs::canonicalize(home).unwrap();
        // SAFETY: there is no other thread yet.
        unsafe {
            std::env::set_var("HOME", &home);
            for name in ["XDG_DATA_HOME", "XDG_STATE_HOME", "XDG_CONFIG_HOME"] {
                std::env::remove_var(name);
            }
        }
        let (last, tasks) = (Rc::default(), Tasks::default());
        slint::platform::set_platform(Box::new(Still {
            start: Instant::now(),
            last: Rc::clone(&last),
            tasks: tasks.clone(),
            clipboards: RefCell::default(),
        }))
        .expect("no other platform yet");
        Self {
            last,
            tasks,
            home,
            ours: false,
        }
    }

    /// An empty home at the same place. What was in the old one is out of the way, and goes at the
    /// end.
    pub fn clean_home(&self) {
        let mut old = (0..).map(|n| self.home.with_file_name(format!("old-{n}")));
        let old = old.find(|path| !path.exists()).unwrap();
        fs::rename(&self.home, old).unwrap();
        fs::create_dir(&self.home).unwrap();
    }

    pub fn file(&self, path: &str, content: impl AsRef<[u8]>) -> PathBuf {
        let path = self.home.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
        path
    }

    /// A photo from a camera that was held upright: it's stored lying down.
    pub fn photo(&self, path: &str, (wide, high): (u32, u32)) -> PathBuf {
        use exif::experimental::Writer;
        use exif::{Field, In, Tag, Value};
        use image::ImageEncoder as _;
        let fields = [
            (Tag::Orientation, Value::Short(vec![6])),
            (
                Tag::DateTimeOriginal,
                Value::Ascii(vec![b"2026:12:18 08:41:07".to_vec()]),
            ),
        ]
        .map(|(tag, value)| Field {
            tag,
            ifd_num: In::PRIMARY,
            value,
        });
        let mut writer = Writer::new();
        fields.iter().for_each(|field| writer.push_field(field));
        let mut exif = std::io::Cursor::new(Vec::new());
        writer.write(&mut exif, false).unwrap();
        let picture = image::RgbImage::from_fn(wide, high, |x, y| {
            image::Rgb([(x * 255 / wide) as u8, (y * 255 / high) as u8, 120])
        });
        let mut jpeg = Vec::new();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new(&mut jpeg);
        encoder.set_exif_metadata(exif.into_inner()).unwrap();
        picture.write_with_encoder(encoder).unwrap();
        self.file(path, jpeg)
    }

    pub fn folder(&self, path: &str) -> PathBuf {
        let path = self.home.join(path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    pub fn open(&self, folder: &Path) -> Screen {
        self.open_sized(folder, 1.)
    }

    pub fn open_sized(&self, folder: &Path, scale: f32) -> Screen {
        let files = porcelain_files::open(Some(folder.to_path_buf())).unwrap();
        self.show(files, (1018., 640.), scale)
    }

    /// Any window of ours, at this size.
    pub fn show<W: Open>(&self, files: W, (wide, high): (f32, f32), scale: f32) -> Screen<W> {
        let window = self.last.take().expect("it made a window");
        let (wide, high) = ((wide * scale) as usize, (high * scale) as usize);
        window.dispatch_event(WindowEvent::ScaleFactorChanged {
            scale_factor: scale,
        });
        window.set_size(PhysicalSize::new(wide as u32, high as u32));
        files.show();
        window.dispatch_event(WindowEvent::WindowActiveChanged(true));
        let mut screen = Screen {
            files,
            window,
            tasks: self.tasks.clone(),
            pixels: vec![PremultipliedRgbaColor::default(); wide * high],
            wide,
        };
        screen.turn();
        screen
    }
}

impl Drop for Desk {
    fn drop(&mut self) {
        if self.ours {
            let _ = fs::remove_dir_all(self.home.parent().unwrap());
        }
    }
}

/// One of our windows.
pub trait Open {
    fn show(&self);
    /// Whether it still waits for something that comes by itself in a moment.
    fn waits(&self) -> bool {
        false
    }
    /// For when a test fails.
    fn about(&self) -> String;
}

impl Open for Files {
    fn show(&self) {
        self.window.show().unwrap();
    }

    fn waits(&self) -> bool {
        let reads = self.is_reading();
        if reads && self.window.get_files().row_count() == 0 {
            assert_eq!(self.window.get_state_title(), "", "it isn't read yet");
            assert_eq!(self.window.get_count(), "", "it isn't read yet");
        }
        reads
    }

    fn about(&self) -> String {
        let files = self.window.get_files();
        let chosen = files.iter().filter(|file| file.chosen);
        let dialogs = self.window.global::<ui::Dialogs>();
        let asks = dialogs.get_open().then(|| dialogs.get_question());
        format!(
            "{:?} {:?} “{}” question: {asks:?}",
            names(files.iter()),
            names(chosen),
            self.window.get_count(),
        )
    }
}

impl Open for DisksApp {
    fn show(&self) {
        self.window.show().unwrap();
    }

    fn about(&self) -> String {
        let window = &self.window;
        let asks = window.get_asks().then(|| window.get_asking());
        let parts: Vec<_> = window.get_parts().iter().collect();
        format!("{parts:?} {:?} question: {asks:?}", window.get_work())
    }
}

impl Open for Properties {
    fn show(&self) {
        self.window.show().unwrap();
    }

    fn about(&self) -> String {
        let facts: Vec<_> = self.window.get_facts().iter().collect();
        let dialogs = self.window.global::<ui::Dialogs>();
        let asks = dialogs.get_open().then(|| dialogs.get_question());
        format!("{facts:?} question: {asks:?}")
    }
}

impl Open for Install {
    fn show(&self) {
        self.window.show().unwrap();
    }

    fn about(&self) -> String {
        Install::about(self)
    }
}

impl Open for TextApp {
    fn show(&self) {
        self.window.show().unwrap();
    }

    fn about(&self) -> String {
        let dialogs = self.window.global::<ui::Dialogs>();
        let asks = dialogs.get_open().then(|| dialogs.get_question());
        let rows: Vec<_> = self.window.get_rows().iter().map(|row| row.text).collect();
        format!("“{}” {rows:?} question: {asks:?}", self.window.get_name())
    }
}

impl Open for Film {
    fn show(&self) {
        self.window.show().unwrap();
    }

    fn about(&self) -> String {
        let window = &self.window;
        format!(
            "“{}” {} of {} s, plays {}, picture {}, “{}” getter “{}”",
            window.get_name(),
            window.get_at(),
            window.get_long(),
            window.get_playing(),
            window.get_has_picture(),
            window.get_state_title(),
            window.get_getter_text(),
        )
    }
}

impl Open for Paper {
    fn show(&self) {
        self.window.show().unwrap();
    }

    fn about(&self) -> String {
        let window = &self.window;
        format!(
            "“{}” {} of {} at {}, moved {}, “{}” find “{}” {}",
            window.get_name(),
            window.get_at() + 1,
            window.get_count(),
            window.get_zoom(),
            window.get_bar_at(),
            window.get_state_title(),
            window.get_find_text(),
            window.get_find_note(),
        )
    }
}

impl Open for Viewer {
    fn show(&self) {
        self.window.show().unwrap();
    }

    fn about(&self) -> String {
        let window = &self.window;
        format!(
            "“{}” {} {}x{} “{}” several {} first {} last {}",
            window.get_name(),
            window.get_zoom(),
            window.get_picture_width(),
            window.get_picture_height(),
            window.get_state_title(),
            window.get_several(),
            window.get_first(),
            window.get_last(),
        )
    }
}

pub struct Screen<W: Open = Files> {
    pub files: W,
    window: Rc<MinimalSoftwareWindow>,
    tasks: Tasks,
    pixels: Vec<PremultipliedRgbaColor>,
    wide: usize,
}

impl<W: Open> Screen<W> {
    /// What an event loop does in one go, and on until the folders are read, as a person would
    /// wait to see them: a busy computer takes its time. Says whether anything was drawn.
    pub fn turn(&mut self) -> bool {
        let start = Instant::now();
        let mut drawn = self.turn_once();
        while self.files.waits() && start.elapsed() < Duration::from_secs(10) {
            sleep(Duration::from_millis(1));
            drawn |= self.turn_once();
        }
        drawn
    }

    /// One go of an event loop, which doesn't wait for anything.
    pub fn turn_once(&mut self) -> bool {
        // Not what comes meanwhile: a video never stops to bring news.
        let tasks = std::mem::take(&mut *self.tasks.lock().unwrap());
        for task in tasks {
            task();
        }
        slint::platform::update_timers_and_animations();
        self.window.draw_if_needed(|renderer| {
            renderer.render(&mut self.pixels, self.wide);
        })
    }

    pub fn wait(&mut self, millis: u64) {
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(millis) {
            self.turn();
            sleep(Duration::from_millis(2));
        }
    }

    /// Goes on until this is so.
    #[track_caller]
    pub fn until(&mut self, what: &str, so: impl Fn(&Self) -> bool) {
        self.until_within(10, what, so);
    }

    /// The same for what takes a while, like very many files on a slow disk.
    #[track_caller]
    pub fn until_within(&mut self, seconds: u64, what: &str, so: impl Fn(&Self) -> bool) {
        let start = Instant::now();
        loop {
            self.turn();
            if so(self) {
                return;
            }
            assert!(
                start.elapsed() < Duration::from_secs(seconds),
                "never: {what}\n{}",
                self.files.about(),
            );
            sleep(Duration::from_millis(1));
        }
    }

    // ---- The mouse and the keys

    fn at(x: f32, y: f32) -> LogicalPosition {
        LogicalPosition::new(x, y)
    }

    /// How many colors there are from this column on: one, if nothing is drawn there.
    #[allow(dead_code, reason = "not every test looks")]
    pub fn colors_from(&self, x: usize) -> usize {
        let wide = self.window.size().width as usize;
        let rows = self.pixels.chunks_exact(wide);
        let mut seen: Vec<_> = rows
            .flat_map(|row| &row[x..])
            .map(|p| [p.red, p.green, p.blue, p.alpha])
            .collect();
        seen.sort_unstable();
        seen.dedup();
        seen.len()
    }

    pub fn move_to(&mut self, x: f32, y: f32) {
        let position = Self::at(x, y);
        self.window
            .dispatch_event(WindowEvent::PointerMoved { position });
        self.turn();
    }

    pub fn press(&mut self, x: f32, y: f32, button: PointerEventButton) {
        self.move_to(x, y);
        let position = Self::at(x, y);
        self.window
            .dispatch_event(WindowEvent::PointerPressed { position, button });
        self.turn();
    }

    pub fn release(&mut self, x: f32, y: f32, button: PointerEventButton) {
        let position = Self::at(x, y);
        self.window
            .dispatch_event(WindowEvent::PointerReleased { position, button });
        self.turn();
    }

    pub fn click(&mut self, (x, y): (f32, f32)) {
        self.press(x, y, PointerEventButton::Left);
        self.release(x, y, PointerEventButton::Left);
    }

    pub fn right_click(&mut self, (x, y): (f32, f32)) {
        self.press(x, y, PointerEventButton::Right);
        self.release(x, y, PointerEventButton::Right);
    }

    pub fn drag(&mut self, from: (f32, f32), to: (f32, f32)) {
        self.press(from.0, from.1, PointerEventButton::Left);
        for step in 1..=8 {
            let part = step as f32 / 8.;
            self.move_to(
                from.0 + (to.0 - from.0) * part,
                from.1 + (to.1 - from.1) * part,
            );
        }
        self.release(to.0, to.1, PointerEventButton::Left);
    }

    /// The mouse wheel: 60 is one notch up.
    pub fn wheel(&mut self, (x, y): (f32, f32), by: f32) {
        self.window.dispatch_event(WindowEvent::PointerScrolled {
            position: Self::at(x, y),
            delta_x: 0.,
            delta_y: by,
        });
        self.turn();
    }

    /// One key while others are held.
    pub fn with(&mut self, held: &[Key], key: Key) {
        held.iter().for_each(|key| self.hold(*key));
        self.key(key);
        held.iter().rev().for_each(|key| self.let_go(*key));
    }

    pub fn hold(&mut self, key: Key) {
        let text = SharedString::from(key);
        self.window.dispatch_event(WindowEvent::KeyPressed { text });
    }

    pub fn let_go(&mut self, key: Key) {
        let text = SharedString::from(key);
        self.window
            .dispatch_event(WindowEvent::KeyReleased { text });
        self.turn();
    }

    pub fn key(&mut self, key: Key) {
        self.hold(key);
        self.let_go(key);
    }

    pub fn ctrl(&mut self, letter: char) {
        self.hold(Key::Control);
        self.write(&letter.to_string());
        self.let_go(Key::Control);
    }

    pub fn write(&mut self, text: &str) {
        for letter in text.chars() {
            let text = SharedString::from(letter);
            self.window
                .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
            self.window
                .dispatch_event(WindowEvent::KeyReleased { text });
        }
        self.turn();
    }

    pub fn save(&mut self, file: &Path) {
        self.turn();
        let high = self.pixels.len() / self.wide;
        let mut out = tiny_skia::Pixmap::new(self.wide as u32, high as u32).unwrap();
        for (to, p) in out
            .data_mut()
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(&self.pixels)
        {
            to.copy_from_slice(&[p.red, p.green, p.blue, p.alpha]);
        }
        out.save_png(file).unwrap();
    }
}

impl Screen {
    pub fn ui(&self) -> &ui::FilesWindow {
        &self.files.window
    }

    pub fn names(&self) -> Vec<String> {
        names(self.ui().get_files().iter())
    }

    pub fn chosen(&self) -> Vec<String> {
        names(self.ui().get_files().iter().filter(|file| file.chosen))
    }

    /// What is in each column, and what is chosen there.
    pub fn columns(&self) -> Vec<(Vec<String>, Vec<String>)> {
        let shelves = self.ui().get_shelves();
        let columns = shelves.iter().map(|shelf| {
            let chosen = shelf.files.iter().filter(|file| file.chosen);
            (names(shelf.files.iter()), names(chosen))
        });
        columns.collect()
    }

    pub fn way(&self) -> Vec<String> {
        let path = self.ui().get_path();
        path.iter().map(Into::into).collect()
    }

    pub fn row(&self, name: &str) -> usize {
        let names = self.names();
        names
            .iter()
            .position(|one| one == name)
            .unwrap_or_else(|| panic!("no “{name}” in {names:?}"))
    }

    pub fn question(&self) -> Option<(String, String, Vec<String>)> {
        let dialogs = self.ui().global::<ui::Dialogs>();
        let question = dialogs.get_question();
        let buttons = question.buttons.iter().map(|one| one.text.into());
        dialogs.get_open().then(|| {
            (
                question.title.into(),
                question.text.into(),
                buttons.collect(),
            )
        })
    }

    #[track_caller]
    pub fn answer(&mut self, title: &str, button: &str) {
        self.answer_with(title, button, None);
    }

    #[track_caller]
    pub fn answer_with(&mut self, title: &str, button: &str, words: Option<&str>) {
        self.until(&format!("the question “{title}”"), |screen| {
            screen.question().is_some_and(|(now, ..)| now == title)
        });
        let (_, _, buttons) = self.question().unwrap();
        let at = buttons.iter().position(|one| one == button);
        let at = at.unwrap_or_else(|| panic!("no “{button}” in {buttons:?}"));
        let dialogs = self.ui().global::<ui::Dialogs>();
        if let Some(words) = words {
            dialogs.set_words(words.into());
        }
        dialogs.invoke_reply(at as i32);
        self.turn();
    }
}

fn names(files: impl Iterator<Item = ui::File>) -> Vec<String> {
    files.map(|file| file.name.into()).collect()
}
