//! Porcelain's design kit: every element of the interface, ready to use in Slint.
//!
//! The elements are the Slint files in `ui/`; `README.md` says which one to use for what. This
//! crate draws what Slint can't: icons, the glow under the mouse, the light on an edge, shapes
//! that flow like liquid, and the glass of menus. It needs no graphics chip and no system
//! library, so the same kit runs in the shell, in apps and in the gallery on a Mac.
//!
//! An app compiles its window with `porcelain-kit-build`, exports `Art` and `Theme` from it, and
//! calls [`connect!`] once after creating it. [`dress!`] gives it the user's colors.

pub mod art;
pub mod emoji;
pub mod glass;
pub mod keyboard;
pub mod liquid;
pub mod names;
pub mod text;

pub use porcelain_theme;

/// One of the design's colors, for Slint.
pub fn color(color: porcelain_theme::Color) -> slint::Color {
    slint::Color::from_argb_f32(color.a, color.r, color.g, color.b)
}

/// Gives a window the user's colors. `$look` has the settings' `dark_mode`, `reduce_transparency`,
/// `reduce_motion` and `accent`. The window's Slint file must also
/// `export { Colors, Shades } from "@porcelain";`.
#[macro_export]
macro_rules! dress {
    ($window:expr, $look:expr) => {{
        use $crate::slint::Global as _;
        let look = $look;
        let shades = |dark| {
            let palette = $crate::porcelain_theme::Palette::of(dark, look.accent);
            $crate::porcelain_theme::shades!(Shades, palette, $crate::color)
        };
        let colors = Colors::get($window);
        colors.set_light(shades(false));
        colors.set_night(shades(true));
        let theme = Theme::get($window);
        theme.set_reduce_motion(look.reduce_motion);
        theme.set_dark(look.dark_mode);
        theme.set_solid(look.reduce_transparency);
    }};
}

/// Gives a window everything the kit draws. Call it once, right after creating the window. The
/// window's Slint file must `export { Art, Theme } from "@porcelain";`.
#[macro_export]
macro_rules! connect {
    ($window:expr) => {{
        use $crate::slint::{ComponentHandle as _, Global as _};
        let art = Art::get($window);
        art.on_icon(|name, size, scale| $crate::art::icon(&name, size, scale));
        art.on_icon_glow(|name, size, scale| $crate::art::icon_glow(&name, size, scale));
        art.on_icon_middle(|size, scale| $crate::art::icon_middle(size, scale));
        art.on_around(|w, h, radius, scale| $crate::art::around(w, h, radius, scale));
        art.on_edge(
            |strip, w, h, radius, outside, line, start, middle, end, scale| {
                let rim = [start, middle, end];
                $crate::art::edge(strip, w, h, radius, outside, line, rim, scale)
            },
        );
        art.on_dots(|time, scale| $crate::liquid::dots(time, scale));
        art.on_loader(|kind, time, done, size, scale| {
            $crate::liquid::loader(kind, time, done, size, scale)
        });
        art.on_busy(|width, time, scale| $crate::liquid::busy(width, time, scale));
        art.on_incoming(|width, at, on, time, scale| {
            $crate::liquid::incoming(width, at, on, time, scale)
        });
        art.on_pages(|wide, there, bud, scale| $crate::liquid::pages(&wide, &there, bud, scale));
        art.on_buds(|places, line, scale| $crate::liquid::buds(&places, line, scale));
        art.on_arc(|size, stroke, at, scale| $crate::art::arc(size, stroke, at, scale));
        art.on_graph(|values, w, h, filled, scale| {
            $crate::art::graph(&values, w, h, filled, scale)
        });
        art.on_dashes(|w, h, radius, scale| $crate::art::dashes(w, h, radius, scale));
        art.on_initials(|name| $crate::text::initials(&name));
        art.on_weekday(|year, month, day| $crate::text::weekday(year, month, day));
        art.on_days_in(|year, month| $crate::text::days_in(year, month));
        art.on_clock(|seconds| $crate::text::clock(seconds));
        $crate::names::ready();
        art.on_fit_name(|name, size, room, lines| $crate::names::fit(&name, size, room, lines));
        art.on_carry(|| $crate::slint::SharedString::from("files").into());

        // Menus are glass over the window's own content: it is looked at when one opens.
        let behind = ::std::rc::Rc::new(::std::cell::RefCell::new(None::<$crate::glass::Behind>));
        art.on_behind({
            let behind = behind.clone();
            move |_look, x, y, w, h, scale| match &*behind.borrow() {
                Some(behind) => behind.part(x, y, w, h, scale),
                None => $crate::slint::Image::default(),
            }
        });
        let theme = Theme::get($window);
        let keyboard = ::std::rc::Rc::new($crate::keyboard::Keyboard::default());
        theme.on_borrow_keyboard({
            let (window, keyboard) = ($window.as_weak(), keyboard.clone());
            move || {
                window
                    .upgrade()
                    .map_or(0, |window| keyboard.borrow(window.window()))
            }
        });
        theme.on_step_keyboard({
            let window = $window.as_weak();
            move |forward| {
                if let Some(window) = window.upgrade() {
                    $crate::keyboard::Keyboard::step(window.window(), forward);
                }
            }
        });
        theme.on_return_keyboard({
            let window = $window.as_weak();
            move |ticket| {
                if let Some(window) = window.upgrade() {
                    keyboard.give_back(window.window(), ticket);
                }
            }
        });
        theme.on_look_behind({
            let window = $window.as_weak();
            move || {
                let Some(window) = window.upgrade() else {
                    return false;
                };
                let Ok(picture) = window.window().take_snapshot() else {
                    return false;
                };
                let theme = Theme::get(&window);
                let (dark, solid) = (theme.get_dark(), theme.get_solid_color());
                let scale = window.window().scale_factor();
                let look = $crate::glass::Behind::new(&picture, dark, scale, solid);
                *behind.borrow_mut() = Some(look);
                true
            }
        });
    }};
}

#[doc(hidden)]
pub use slint;
