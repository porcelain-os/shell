//! The desktop: the files in the folder "Desktop", on the wallpaper and under the windows.
//! What they do is the Files window's code; `screen` puts it on the screen.

pub(crate) mod cells;
mod screen;

use std::cell::RefCell;
use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::thread;

use anyhow::Context as _;
use porcelain_kit::glass::{self, Over};
use porcelain_ui::config;
use slint::{ComponentHandle as _, Image, Rgba8Pixel, SharedPixelBuffer};

use crate::window::{Files, open_desktop, show_settings, watch};
use crate::{places, ui};

pub fn run() -> anyhow::Result<()> {
    let folder = places::desktop();
    fs::create_dir_all(&folder).with_context(|| format!("no {}", folder.display()))?;
    let screen = screen::Screen::connect()?;
    let files = open_desktop(folder)?;
    watch(&files.window)?;
    connect_glass(&files);
    files.drags(screen.for_another_thread());
    screen.run(files)
}

/// The wallpaper, small: enough for what glass shows of it.
#[derive(Clone)]
struct Wallpaper {
    small: SharedPixelBuffer<Rgba8Pixel>,
    size: (f32, f32),
}

impl Wallpaper {
    fn read(path: &Path) -> anyhow::Result<Self> {
        let picture = image::open(path)?.into_rgba8();
        let size = (picture.width() as f32, picture.height() as f32);
        // The glass blurs much more than this.
        let by = (picture.width() / 480).max(1); // not a design value
        let small = image::imageops::thumbnail(
            &picture,
            (picture.width() / by).max(1),
            (picture.height() / by).max(1),
        );
        Ok(Self {
            small: SharedPixelBuffer::clone_from_slice(
                small.as_raw(),
                small.width(),
                small.height(),
            ),
            size,
        })
    }
}

type Shown = Rc<RefCell<Option<Wallpaper>>>;

/// Menus look at the wallpaper: the window itself is see-through.
fn connect_glass(files: &Files) {
    let window = &files.window;
    let shown = Shown::default();
    let theme = window.global::<ui::Theme>();
    theme.on_look_behind({
        let shown = shown.clone();
        move || shown.borrow().is_some()
    });
    window.global::<ui::Art>().on_behind({
        let (weak, shown) = (window.as_weak(), shown.clone());
        move |_look, x, y, width, height, scale| {
            let (Some(window), Some(wallpaper)) = (weak.upgrade(), &*shown.borrow()) else {
                return Image::default();
            };
            let screen = window.window().size();
            let theme = window.global::<ui::Theme>();
            glass::over_picture(
                &wallpaper.small,
                Over {
                    picture: glass::fills(
                        wallpaper.size,
                        (screen.width as f32, screen.height as f32),
                    ),
                    glass: [x, y, width, height].map(|v| v * scale),
                    around: theme.get_solid_color(),
                    dark: theme.get_dark(),
                    scale,
                },
            )
        }
    });
    let last = RefCell::new(None);
    let look = move |window: &ui::FilesWindow| {
        let Ok(settings) = config::load() else {
            return;
        };
        let path = settings.wallpaper.clone().unwrap_or_else(|| {
            match settings.appearance.dark_mode {
                true => config::DARK_WALLPAPER,
                false => config::LIGHT_WALLPAPER,
            }
            .into()
        });
        if last.replace(Some(path.clone())).as_ref() == Some(&path) {
            return;
        }
        // A large picture takes a moment.
        let weak = window.as_weak();
        thread::spawn(move || {
            let new = Wallpaper::read(&path)
                .inspect_err(|err| log::warn!("can't see {}: {err:#}", path.display()))
                .ok();
            let _ = weak.upgrade_in_event_loop(move |window| {
                WALLPAPER.set(new);
                window.invoke_wallpaper_came();
            });
        });
    };
    window.on_wallpaper_came(move || {
        shown.replace(WALLPAPER.take());
    });
    look(window);
    let weak = window.as_weak();
    window.on_settings_changed(move || {
        if let Some(window) = weak.upgrade() {
            show_settings(&window);
            look(&window);
        }
    });
}

thread_local! {
    /// On its way from the thread that read it.
    static WALLPAPER: RefCell<Option<Wallpaper>> = const { RefCell::new(None) };
}
