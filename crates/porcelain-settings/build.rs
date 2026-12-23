//! Writes Porcelain's design tokens as a Slint file (`tokens.slint`, a global called `Tokens`),
//! so the window takes every color, size and timing from them, then compiles the window.

use std::fmt::Write as _;
use std::path::PathBuf;

use porcelain_theme::{Color, DARK, LIGHT};

/// Adds one token: `settings::ROW_HEIGHT` becomes `Tokens.settings-row-height`.
fn property(out: &mut String, kind: &str, token: &str, value: &str) {
    let name = token.replace("::", "-").replace('_', "-").to_lowercase();
    let _ = writeln!(out, "    out property <{kind}> {name}: {value};");
}

macro_rules! tokens {
    ($out:expr, $kind:literal, $unit:literal, $($module:ident::$token:ident),+ $(,)?) => {
        $(property(
            $out,
            $kind,
            concat!(stringify!($module), "::", stringify!($token)),
            &format!("{}{}", porcelain_theme::$module::$token, $unit),
        );)+
    };
}

macro_rules! curves {
    ($out:expr, $($token:ident),+) => {
        $({
            let (x1, y1, x2, y2) = curve(&porcelain_theme::motion::$token);
            let value = format!("cubic-bezier({x1}, {y1}, {x2}, {y2})");
            property($out, "easing", concat!("motion::", stringify!($token)), &value);
        })+
    };
}

macro_rules! colors {
    ($out:expr, $($field:ident),+ $(,)?) => {
        $(
            let field = stringify!($field);
            property($out, "color", &format!("light::{field}"), &color(LIGHT.$field));
            property($out, "color", &format!("dark::{field}"), &color(DARK.$field));
        )+
    };
}

fn color(c: Color) -> String {
    let byte = |v: f32| (v * 255.).round() as u8;
    format!("rgba({}, {}, {}, {})", byte(c.r), byte(c.g), byte(c.b), c.a)
}

fn curve(curve: &porcelain_theme::Curve) -> (f64, f64, f64, f64) {
    (curve.x1, curve.y1, curve.x2, curve.y2)
}

fn main() {
    let mut out = String::from("export global Tokens {\n");
    let o = &mut out;
    property(
        o,
        "string",
        "font::family",
        &format!("{:?}", porcelain_theme::font::FAMILY),
    );
    tokens!(
        o,
        "length",
        "px",
        font::INTERFACE,
        font::SMALL,
        font::LARGE,
        radius::MENU,
        radius::BUTTON,
        icon::STROKE,
        bar::ICON_SIZE,
        dock::TILE_ICON,
        menu::ROW_HEIGHT,
        menu::ROW_ICON_GAP,
        menu::SWITCH_WIDTH,
        menu::SWITCH_HEIGHT,
        menu::SWITCH_KNOB_INSET,
        menu::SWITCH_STRETCH,
        settings::WIDTH,
        settings::HEIGHT,
        settings::SIDEBAR_WIDTH,
        settings::SIDEBAR_PADDING,
        settings::SIDEBAR_TOP,
        settings::SIDEBAR_GAP,
        settings::SIDEBAR_INSET,
        settings::PAGE_PADDING,
        settings::PAGE_TOP,
        settings::SECTION_GAP,
        settings::HEADING_HEIGHT,
        settings::HEADING_GAP,
        settings::CARD_INSET,
        settings::ROW_HEIGHT,
        settings::TALL_ROW_HEIGHT,
        settings::FACT_ROW_HEIGHT,
        settings::ITEM_GAP,
        settings::LINE_GAP,
        settings::SMALL_ICON,
        settings::SMALL_ICON_GAP,
        settings::PREVIEW_HEIGHT,
        settings::PREVIEW_GAP,
        settings::PREVIEW_RING,
        settings::PREVIEW_BAR,
        settings::PREVIEW_WINDOW_TOP,
        settings::PREVIEW_WINDOW_HEIGHT,
        settings::PREVIEW_WINDOW_RADIUS,
        settings::PREVIEW_DOCK_WIDTH,
        settings::PREVIEW_DOCK_HEIGHT,
        settings::PREVIEW_DOCK_BOTTOM,
        settings::PREVIEW_DOCK_RADIUS,
        settings::PREVIEW_LINE_INSET,
        settings::PREVIEW_LINE_TOP,
        settings::PREVIEW_LINE_STEP,
        settings::PREVIEW_LINE_HEIGHT,
        settings::PREVIEW_LINE_FIRST,
        settings::PREVIEW_LINE_SECOND,
        settings::PREVIEW_LINE_THIRD,
        settings::SEGMENT_HEIGHT,
        settings::SEGMENT_WIDTH,
        settings::SEGMENT_INSET,
        settings::DROPDOWN_WIDTH,
        settings::DROPDOWN_PADDING,
        settings::DROPDOWN_INSET,
        settings::LOGO,
        settings::LOGO_GAP,
    );
    tokens!(
        o,
        "duration",
        "ms",
        motion::HOVER_IN_MS,
        motion::HOVER_OUT_MS,
        motion::DARK_MODE_FADE_MS,
        motion::SOLID_FADE_MS,
        motion::REDUCED_FADE_MS,
        motion::POPUP_OPEN_MS,
        motion::POPUP_CLOSE_MS,
        menu::SWITCH_TIME_MS,
        menu::ROW_FADE_MS,
        menu::RESIZE_MS,
    );
    tokens!(
        o,
        "float",
        "",
        icon::GLOW_STRENGTH,
        icon::PRESSED_GLOW,
        motion::POPUP_FROM_SCALE,
        settings::PREVIEW_WINDOW_WIDTH,
        settings::PREVIEW_HEADING_STRENGTH,
        settings::PREVIEW_TEXT_STRENGTH,
    );
    tokens!(o, "int", "", settings::DROPDOWN_MAX_ROWS);
    curves!(o, GLIDE, SETTLE, LINEAR);
    colors!(
        o,
        text,
        secondary_text,
        accent,
        glow,
        glass_tint,
        window_tint,
        solid,
        line,
        track,
        segment_on,
        preview_dock,
        knob,
        knob_on,
        desktop_top,
        desktop_bottom,
    );
    out.push_str("}\n");

    let dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    std::fs::write(dir.join("tokens.slint"), out).expect("can't write tokens.slint");
    println!("cargo:rerun-if-changed=build.rs");
    let config = slint_build::CompilerConfiguration::new()
        .with_include_paths(vec![dir])
        .with_style("fluent".into());
    slint_build::compile_with_config("ui/settings.slint", config).expect("the window compiles");
}
