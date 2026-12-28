//! The Viewer, with real keys and clicks, as far as it goes without a screen. Glycin needs a real
//! system, so the pictures are read by another one here; porcelain/test-viewer.sh uses the real.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{Desk, Screen};
use image::AnimationDecoder as _;
use porcelain_disks::{Trouble as DiskTrouble, Volume};
use porcelain_files::properties::Of;
use porcelain_files::sticks::Keeper;
use porcelain_files::ui;
use porcelain_files::viewer::{Frame, Frames, Pixels, Source, Trouble, Viewer, open};
use slint::ComponentHandle as _;
use slint::platform::{Key, PointerEventButton};

type View = Screen<Viewer>;

const SIZE: (f32, f32) = (720., 480.);

/// Reads with the image crate, which is there anyway.
struct Plain;

struct Film(Vec<(Pixels, Option<Duration>)>, usize);

impl Source for Plain {
    fn open(&self, path: &Path) -> Result<Box<dyn Frames>, Trouble> {
        let bytes = fs::read(path).map_err(|_| Trouble::Unreadable)?;
        if path.file_name().is_some_and(|name| name == "slow.png") {
            std::thread::sleep(Duration::from_millis(1500));
        }
        let pixels = |picture: image::DynamicImage| {
            let picture = picture.into_rgba8();
            Pixels::clone_from_slice(picture.as_raw(), picture.width(), picture.height())
        };
        if path.extension().is_some_and(|ending| ending == "gif") {
            let gif = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(bytes)).unwrap();
            let frames = gif.into_frames().map(|frame| {
                let frame = frame.unwrap();
                let lasts = Duration::from(frame.delay());
                (pixels(frame.into_buffer().into()), Some(lasts))
            });
            return Ok(Box::new(Film(frames.collect(), 0)));
        }
        let mut from = std::io::Cursor::new(&bytes);
        let exif = exif::Reader::new().read_from_container(&mut from).ok();
        let note = exif.as_ref().and_then(|exif| {
            let field = exif.get_field(exif::Tag::Orientation, exif::In::PRIMARY)?;
            image::metadata::Orientation::from_exif(field.value.get_uint(0)? as u8)
        });
        let mut picture = image::load_from_memory(&bytes).map_err(|_| Trouble::Unreadable)?;
        if let Some(note) = note {
            picture.apply_orientation(note);
        }
        Ok(Box::new(Film(vec![(pixels(picture), None)], 0)))
    }
}

impl Frames for Film {
    fn next(&mut self) -> Result<Frame, Trouble> {
        let (pixels, lasts) = self.0[self.1 % self.0.len()].clone();
        self.1 += 1;
        Ok(Frame { pixels, lasts })
    }
}

#[derive(Default)]
struct Asked(Mutex<Vec<String>>);

impl Keeper for Asked {
    fn show_terminal(&self, _: &Path) {
        unreachable!()
    }

    fn show_wallpapers(&self) {
        unreachable!()
    }

    fn mount(&self, _: &Volume) -> Result<PathBuf, DiskTrouble> {
        unreachable!()
    }
    fn eject(&self, _: &Volume) -> Result<(), DiskTrouble> {
        unreachable!()
    }
    fn show_disks(&self, _: Option<&str>, _: bool) {}
    fn show_folder(&self, folder: Option<&Path>) {
        self.0.lock().unwrap().push(format!("folder {folder:?}"));
    }
    fn show_properties(&self, of: Of) {
        self.0.lock().unwrap().push(format!("{of:?}"));
    }
}

fn picture(desk: &Desk, path: &str, (wide, high): (u32, u32)) -> PathBuf {
    let picture = image::RgbImage::from_fn(wide, high, |x, y| {
        // Mountains, about.
        let hill = 0.45 + 0.2 * (x as f32 / wide as f32 * 9.).sin() * (x as f32 / 90.).cos();
        let y = y as f32 / high as f32;
        match y > hill {
            true => image::Rgb([40, 60 + (y * 90.) as u8, 70]),
            false => image::Rgb([250 - (y * 200.) as u8, 170, 120 + (y * 200.) as u8]),
        }
    });
    let path = desk.home.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    picture.save(&path).unwrap();
    path
}

fn show(desk: &Desk, files: &[&Path]) -> (View, Arc<Asked>) {
    let asked = Arc::new(Asked::default());
    let files: Vec<_> = files.iter().map(|path| path.to_path_buf()).collect();
    let alone = files.len() == 1;
    let viewer = open(files, Arc::new(Plain), asked.clone()).unwrap();
    let mut screen = desk.show(viewer, SIZE, 1.);
    if alone {
        // The folder is read.
        screen.wait(150);
    }
    (screen, asked)
}

fn name(screen: &View) -> String {
    screen.files.window.get_name().into()
}

fn zoom(screen: &View) -> String {
    screen.files.window.get_zoom().into()
}

/// Left, top, width and height.
fn place(screen: &View) -> [f32; 4] {
    let window = &screen.files.window;
    [
        window.get_picture_x(),
        window.get_picture_y(),
        window.get_picture_width(),
        window.get_picture_height(),
    ]
}

#[track_caller]
fn comes(screen: &mut View, wanted: &str) {
    screen.until(&format!("“{wanted}” is shown"), |screen| {
        name(screen) == wanted && !screen.files.window.get_opening()
    });
}

fn note(path: &Path) -> Option<u32> {
    let mut from = std::io::Cursor::new(fs::read(path).unwrap());
    let exif = exif::Reader::new().read_from_container(&mut from).ok()?;
    let field = exif.get_field(exif::Tag::Orientation, exif::In::PRIMARY)?;
    field.value.get_uint(0)
}

/// Slint has one platform for each process, so it's all one test.
#[test]
fn viewer() {
    let desk = Desk::new();
    what_takes_a_while(&desk);
    through_a_folder(&desk);
    larger_and_smaller(&desk);
    turns(&desk);
    to_the_trash_and_back(&desk);
    what_cannot_be_shown(&desk);
    others_change_the_folder(&desk);
    what_moves(&desk);
    buttons_go(&desk);
    menu(&desk);
}

/// The window doesn't wait for it, and shows it once it's there.
fn what_takes_a_while(desk: &Desk) {
    let slow = picture(desk, "slow/slow.png", (600, 400));
    let (mut screen, _) = show(desk, &[&slow]);
    screen.until("it says that it's being read", |screen| {
        screen.files.window.get_opening()
    });
    assert_eq!(zoom(&screen), "");
    screen.until("it is shown", |screen| zoom(screen) == "100%");
    assert!(!screen.files.window.get_opening());
}

fn through_a_folder(desk: &Desk) {
    for name in ["trip/p10.jpg", "trip/p2.jpg", "trip/p1.png"] {
        picture(desk, name, (600, 400));
    }
    desk.file("trip/notes.txt", "not a picture");
    desk.file("trip/.p3.jpg", "hidden");
    desk.folder("trip/folder.jpg");
    let (mut screen, _) = show(desk, &[&desk.home.join("trip/p2.jpg")]);
    comes(&mut screen, "p2.jpg");
    let window = screen.files.window.clone_strong();
    assert!(window.get_several() && !window.get_first() && !window.get_last());
    screen.key(Key::RightArrow);
    comes(&mut screen, "p10.jpg");
    assert!(window.get_last());
    screen.key(Key::RightArrow);
    comes(&mut screen, "p10.jpg");
    screen.key(Key::Home);
    comes(&mut screen, "p1.png");
    assert!(window.get_first());
    screen.key(Key::PageDown);
    comes(&mut screen, "p2.jpg");
    // The buttons do the same.
    let (x, y) = (window.get_pill_x(), window.get_pill_y());
    let middle = y + window.get_pill_height() / 2.;
    screen.click((x + 28., middle));
    comes(&mut screen, "p1.png");
    // Only those that were asked for, in the order they came.
    let two = ["trip/p10.jpg", "trip/p1.png"].map(|name| desk.home.join(name));
    let (mut screen, _) = show(desk, &[&two[0], &two[1]]);
    comes(&mut screen, "p10.jpg");
    screen.key(Key::RightArrow);
    comes(&mut screen, "p1.png");
    screen.key(Key::RightArrow);
    comes(&mut screen, "p1.png");
}

fn larger_and_smaller(desk: &Desk) {
    let big = picture(desk, "big/one.jpg", (2400, 1200));
    let (mut screen, _) = show(desk, &[&big]);
    comes(&mut screen, "one.jpg");
    assert_eq!(place(&screen), [0., 60., 720., 360.]);
    assert_eq!(zoom(&screen), "30%");
    assert!(!screen.files.window.get_several());
    if let Some(folder) = std::env::var_os("VIEWER_PICTURES") {
        screen.wait(400);
        screen.save(&Path::new(&folder).join("light.png"));
        screen.files.window.global::<ui::Theme>().set_dark(true);
        screen.wait(500);
        screen.files.window.invoke_resized();
        screen.wait(100);
        screen.save(&Path::new(&folder).join("dark.png"));
        screen.files.window.global::<ui::Theme>().set_dark(false);
    }
    // A double click: its own size, and what was under the mouse stays there.
    screen.click((180., 240.));
    screen.click((180., 240.));
    screen.until("its own size", |screen| zoom(screen) == "100%");
    assert_eq!(place(&screen), [-420., -360., 2400., 1200.]);
    screen.drag((300., 200.), (200., 150.));
    assert_eq!(place(&screen), [-520., -410., 2400., 1200.]);
    screen.key(Key::RightArrow);
    assert_eq!(place(&screen), [-610., -410., 2400., 1200.]);
    assert_eq!(name(&screen), "one.jpg");
    screen.write("0");
    assert_eq!(zoom(&screen), "30%");
    screen.write("++");
    assert_eq!(zoom(&screen), "47%");
    screen.write("-");
    assert_eq!(zoom(&screen), "38%");
    screen.hold(Key::Control);
    screen.wheel((360., 240.), 60.);
    screen.let_go(Key::Control);
    assert_eq!(zoom(&screen), "47%");
    // It ends somewhere, and there its pixels are squares.
    screen.write("++++++++++++++++++++");
    assert_eq!(zoom(&screen), "800%");
    assert!(screen.files.window.get_squares());
    // A small one isn't blown up.
    let small = picture(desk, "small/one.png", (40, 20));
    let (mut screen, _) = show(desk, &[&small]);
    comes(&mut screen, "one.png");
    assert_eq!(place(&screen), [340., 230., 40., 20.]);
    assert_eq!(zoom(&screen), "100%");
}

fn turns(desk: &Desk) {
    let photo = desk.photo("turn/photo.jpg", (300, 200));
    picture(desk, "turn/x.png", (300, 200));
    let (mut screen, _) = show(desk, &[&photo]);
    comes(&mut screen, "photo.jpg");
    assert_eq!(place(&screen)[2..], [200., 300.]);
    screen.write("r");
    assert_eq!(place(&screen)[2..], [300., 200.], "at once");
    screen.until("it is noted", |_| note(&photo) == Some(3));
    screen.write("rrr");
    screen.until("all are noted", |_| note(&photo) == Some(6));
    assert_eq!(place(&screen)[2..], [200., 300.]);
    // The other way.
    screen.hold(Key::Shift);
    screen.write("R");
    screen.let_go(Key::Shift);
    screen.until("back", |_| note(&photo) == Some(1));
    // Seen again after others, it's still as it was turned.
    screen.wait(200);
    assert_eq!(place(&screen)[2..], [300., 200.]);
    screen.key(Key::RightArrow);
    comes(&mut screen, "x.png");
    // This kind is only turned while it is open.
    let before = fs::read(desk.home.join("turn/x.png")).unwrap();
    screen.write("r");
    assert_eq!(place(&screen)[2..], [200., 300.]);
    screen.wait(100);
    screen.key(Key::LeftArrow);
    comes(&mut screen, "photo.jpg");
    assert_eq!(place(&screen)[2..], [300., 200.]);
    screen.key(Key::RightArrow);
    comes(&mut screen, "x.png");
    assert_eq!(place(&screen)[2..], [200., 300.]);
    assert_eq!(fs::read(desk.home.join("turn/x.png")).unwrap(), before);
    // What was just begun is done before it closes.
    screen.key(Key::LeftArrow);
    comes(&mut screen, "photo.jpg");
    screen.write("r");
    screen.files.app.end();
    assert_eq!(note(&photo), Some(6));
}

fn to_the_trash_and_back(desk: &Desk) {
    let [a, b] = ["trash/a.png", "trash/b.png"].map(|name| picture(desk, name, (60, 40)));
    let (mut screen, _) = show(desk, &[&a]);
    comes(&mut screen, "a.png");
    screen.key(Key::Delete);
    comes(&mut screen, "b.png");
    let toasts = |screen: &View| {
        let window = &screen.files.window;
        let toasts = window.global::<ui::Toasts>();
        toasts.get_open().then(|| toasts.get_text().to_string())
    };
    screen.until("it says so", |screen| toasts(screen).is_some());
    assert_eq!(toasts(&screen).unwrap(), "Moved to Trash");
    assert!(!a.exists());
    screen.key(Key::Delete);
    screen.until("nothing is left", |screen| {
        screen.files.window.get_state_title() == "No pictures here"
    });
    screen.until("both are gone", |_| !b.exists());
    screen.wait(150);
    assert!(!screen.files.window.get_can_trash());
    screen.ctrl('z');
    comes(&mut screen, "b.png");
    assert_eq!(screen.files.window.get_state_title(), "");
    screen.ctrl('z');
    comes(&mut screen, "a.png");
    assert!(a.exists() && b.exists());
    screen.wait(200);
    screen.key(Key::RightArrow);
    comes(&mut screen, "b.png");
}

fn what_cannot_be_shown(desk: &Desk) {
    let broken = desk.file("odd/a.jpg", "no picture at all");
    picture(desk, "odd/b.png", (60, 40));
    let phone = desk.file("odd/c.heic", "from a phone");
    let (mut screen, _) = show(desk, &[&broken]);
    comes(&mut screen, "a.jpg");
    let window = screen.files.window.clone_strong();
    assert_eq!(window.get_state_title(), "This picture can't be read");
    assert!(!window.get_has_picture());
    screen.write("r+1");
    screen.key(Key::RightArrow);
    comes(&mut screen, "b.png");
    assert!(window.get_has_picture() && window.get_state_title() == "");
    let (mut screen, _) = show(desk, &[&phone]);
    comes(&mut screen, "c.heic");
    assert_eq!(screen.files.window.get_state_title(), "HEIC can't be shown");
}

fn others_change_the_folder(desk: &Desk) {
    let a = picture(desk, "live/a.png", (60, 40));
    let c = picture(desk, "live/c.png", (60, 40));
    let (mut screen, _) = show(desk, &[&a]);
    comes(&mut screen, "a.png");
    picture(desk, "live/b.png", (90, 40));
    screen.wait(300);
    screen.key(Key::RightArrow);
    comes(&mut screen, "b.png");
    // Saved again by another program, with another size.
    picture(desk, "live/b.png", (90, 80));
    screen.until("the new one is shown", |screen| place(screen)[3] == 80.);
    fs::remove_file(desk.home.join("live/b.png")).unwrap();
    comes(&mut screen, "c.png");
    fs::remove_file(c).unwrap();
    comes(&mut screen, "a.png");
    fs::remove_file(a).unwrap();
    screen.until("nothing is left", |screen| {
        screen.files.window.get_state_title() == "No pictures here"
    });
}

fn what_moves(desk: &Desk) {
    let path = desk.home.join("film/a.gif");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut gif = image::codecs::gif::GifEncoder::new(fs::File::create(&path).unwrap());
    for color in [[255, 0, 0, 255], [0, 0, 255, 255]] {
        let frame = image::RgbaImage::from_pixel(80, 60, image::Rgba(color));
        let lasts = image::Delay::from_saturating_duration(Duration::from_millis(60));
        gif.encode_frame(image::Frame::from_parts(frame, 0, 0, lasts))
            .unwrap();
    }
    drop(gif);
    let (mut screen, _) = show(desk, &[&path]);
    comes(&mut screen, "a.gif");
    let first = |screen: &View| {
        let pixels = screen.files.window.get_picture().to_rgba8_premultiplied();
        pixels.unwrap().as_slice()[0]
    };
    for _ in 0..3 {
        screen.until("red", |screen| first(screen).r > 200);
        screen.until("blue", |screen| first(screen).b > 200);
    }
}

fn buttons_go(desk: &Desk) {
    let one = picture(desk, "calm/one.png", (600, 400));
    let (mut screen, _) = show(desk, &[&one]);
    comes(&mut screen, "one.png");
    let window = screen.files.window.clone_strong();
    screen.move_to(300., 100.);
    assert!(window.get_pill_shown());
    screen.wait(2300);
    assert!(!window.get_pill_shown());
    screen.move_to(310., 110.);
    assert!(window.get_pill_shown());
    // Not while the mouse is on them.
    let (x, y) = (window.get_pill_x(), window.get_pill_y());
    screen.move_to(x + 40., y + 20.);
    screen.wait(2300);
    assert!(window.get_pill_shown());
    screen.write("f");
    assert!(window.get_whole());
    screen.key(Key::Escape);
    assert!(!window.get_whole());
}

fn menu(desk: &Desk) {
    let one = picture(desk, "menu/one.png", (600, 400));
    let (mut screen, asked) = show(desk, &[&one]);
    comes(&mut screen, "one.png");
    screen.press(200., 200., PointerEventButton::Right);
    screen.release(200., 200., PointerEventButton::Right);
    let menus = |screen: &View| screen.files.window.global::<ui::Menus>().get_open();
    assert!(menus(&screen));
    screen.key(Key::Escape);
    screen.until("it closes", |screen| !menus(screen));
    screen.with(&[Key::Alt], Key::Return);
    let last = asked.0.lock().unwrap().pop().unwrap();
    assert_eq!(last, format!("{:?}", Of::Things(vec![one])));
}
