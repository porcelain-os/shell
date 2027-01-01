//! Drawing the bar's and the menus' pieces into images with cairo and pango, as niri's title
//! bars do.
//!
//! Each piece (a text, an icon, a shape, a glow) is drawn once at the output's scale and kept
//! as a GPU texture; frames only composite textures.

use std::cell::Cell;

use anyhow::ensure;
use cairo::{Context, Format, ImageSurface, LineCap, LineJoin, LinearGradient, Operator};
use kurbo::{BezPath, PathEl};
use pango::FontDescription;

use crate::theme::token::app_tile;
use crate::theme::{
    Color, EDGE_ANGLE, EDGE_MIDDLE, EDGE_WIDTH, FONT_FAMILY, GLOW_RADIUS, ICON_SIZE, ICON_STROKE,
    KNOB_SHADOW_BLUR, KNOB_SHADOW_OFFSET, KNOB_SHADOW_REACH, RIM_MIDDLE,
};

/// Converts a logical length to whole physical pixels.
pub fn px(logical: f64, scale: f64) -> i32 {
    (logical * scale).round() as i32
}

fn set_color(cr: &Context, color: Color) {
    cr.set_source_rgba(
        color.r.into(),
        color.g.into(),
        color.b.into(),
        color.a.into(),
    );
}

fn font(size: f64, scale: f64, medium: bool) -> FontDescription {
    let mut font = FontDescription::new();
    font.set_family(FONT_FAMILY);
    if medium {
        font.set_weight(pango::Weight::Medium);
    }
    font.set_absolute_size((size * scale).round() * f64::from(pango::SCALE));
    font
}

fn layout(
    cr: &Context,
    text: &str,
    size: f64,
    scale: f64,
    medium: bool,
    letter_spacing: f64,
    bold: Option<(usize, usize)>,
) -> pango::Layout {
    let layout = pangocairo::functions::create_layout(cr);
    layout.context().set_round_glyph_positions(false);
    layout.set_single_paragraph_mode(true);
    layout.set_font_description(Some(&font(size, scale, medium)));
    // Tabular digits, so the clock doesn't shift sideways as the minutes change.
    let attributes = pango::AttrList::new();
    attributes.insert(pango::AttrFontFeatures::new("tnum"));
    if letter_spacing != 0. {
        attributes.insert(pango::AttrInt::new_letter_spacing(
            (letter_spacing * scale * f64::from(pango::SCALE)).round() as i32,
        ));
    }
    if let Some((start, end)) = bold {
        // Red Hat Display's Medium face declares a weight near SemiBold; Porcelain OS's
        // fontconfig rule (/etc/fonts/conf.d/62-porcelain-redhat-weights.conf) corrects it, so
        // Medium picks the Medium face.
        let mut weight = pango::AttrInt::new_weight(pango::Weight::Medium);
        weight.set_start_index(start as u32);
        weight.set_end_index(end as u32);
        attributes.insert(weight);
    }
    layout.set_attributes(Some(&attributes));
    layout.set_text(text);
    layout
}

/// A drawn text and where its digits sit, to center it on the bar.
pub struct Text {
    pub image: ImageSurface,
    /// Distance from the image's top to the top of a digit, in physical pixels.
    pub digit_top: i32,
    /// Height of a digit (lining figures are as tall as capitals), in physical pixels.
    pub digit_height: i32,
}

/// How a text is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TextStyle {
    /// Medium weight (menu titles), else regular.
    pub medium: bool,
    /// Cut off with an ellipsis past this many logical pixels.
    pub max_width: Option<f64>,
    /// Extra space between letters, in logical pixels (small capitals labels).
    pub letter_spacing: f64,
    /// A part in the Medium face, by byte range (search's matched letters).
    pub bold: Option<(usize, usize)>,
    /// Past `max_width` it goes on in the next line, up to this many; 0 and 1 are one line.
    pub lines: usize,
}

/// Draws text in the interface font.
pub fn text(
    text: &str,
    size: f64,
    scale: f64,
    color: Color,
    style: TextStyle,
) -> anyhow::Result<Text> {
    let probe = ImageSurface::create(Format::ARgb32, 1, 1)?;
    let cr = Context::new(&probe)?;

    // Center on the digits so every text on the bar shares one optical middle.
    let reference = layout(&cr, "0123456789", size, scale, style.medium, 0., None);
    let (ink, _) = reference.pixel_extents();

    let layout = layout(
        &cr,
        text,
        size,
        scale,
        style.medium,
        style.letter_spacing,
        style.bold,
    );
    if let Some(max) = style.max_width {
        layout.set_width(px(max, scale) * pango::SCALE);
        layout.set_ellipsize(pango::EllipsizeMode::End);
        if style.lines > 1 {
            // Lets U+2028 start a new line.
            layout.set_single_paragraph_mode(false);
            layout.set_wrap(pango::WrapMode::WordChar);
            // Negative: lines, not a height.
            layout.set_height(-(style.lines as i32));
            // What doesn't fit ends up in the last line, where Pango would draw a sign for U+2028.
            if let Some(last) = layout.line_readonly(style.lines as i32 - 1)
                && let Some((before, rest)) = text.split_at_checked(last.start_index() as usize)
                && rest.contains('\u{2028}')
            {
                layout.set_text(&format!("{before}{}", rest.replace('\u{2028}', " ")));
            }
        }
    }
    let (width, height) = layout.pixel_size();
    ensure!(width > 0 && height > 0, "empty text");

    let image = ImageSurface::create(Format::ARgb32, width, height)?;
    let cr = Context::new(&image)?;
    set_color(&cr, color);
    pangocairo::functions::show_layout(&cr, &layout);
    drop(cr);

    Ok(Text {
        image,
        digit_top: ink.y(),
        digit_height: ink.height(),
    })
}

/// A Feather icon (feathericons.com, MIT license). Feather has no Ethernet icon, so that one
/// comes from Lucide (lucide.dev, ISC license), a fork of Feather on the same grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Icon {
    Check,
    Ethernet,
    Headphones,
    Lock,
    /// Dark mode.
    Moon,
    Sunset,
    Speaker,
    /// Brightness, and Settings' Appearance page.
    Sun,
    /// The control center.
    ToggleRight,
    Wifi,
    WifiOff,
    Volume,
    Volume1,
    Volume2,
    VolumeX,
    Battery,
    BatteryCharging,
    Bell,
    /// The Terminal's icon in the dock.
    Terminal,
    Settings,
    /// Files' icon in the dock.
    Folder,
    /// Disks' icon in the dock.
    HardDrive,
    /// Text Editor's icon in the dock.
    Edit3,
    Eye,
    Globe,
    Search,
    /// An app without an icon.
    Square,
    /// Settings' pages: Displays, Dock and About (Appearance is the sun).
    Monitor,
    Sidebar,
    Info,
    /// What a key changed: the keyboard's language, the microphone.
    Keyboard,
    Mic,
    MicOff,
    /// The handle that drags a row.
    Menu,
    Plus,
    X,
    ChevronDown,
    ChevronLeft,
    ChevronRight,
    /// The logo's menu, and the menus of the dock's apps.
    Activity,
    Power,
    RefreshCw,
    ExternalLink,
    Pin,
    PinOff,
    Trash2,
}

/// Draws an icon into a square image `ICON_SIZE` logical pixels wide.
///
/// `fill` fills the battery's body to that fraction, as in the prototype.
pub fn icon(
    icon: Icon,
    scale: f64,
    color: Color,
    fill: Option<f64>,
) -> anyhow::Result<ImageSurface> {
    icon_sized(icon, ICON_SIZE, scale, color, fill)
}

/// Draws an icon into a square image `size` logical pixels wide, with the same 1px stroke.
pub fn icon_sized(
    icon: Icon,
    size: f64,
    scale: f64,
    color: Color,
    fill: Option<f64>,
) -> anyhow::Result<ImageSurface> {
    let size = px(size, scale).max(1);
    let image = ImageSurface::create(Format::ARgb32, size, size)?;
    let cr = Context::new(&image)?;
    let pen = Pen::new(&cr, size, scale);

    set_color(&cr, color);
    cr.set_line_width(pen.stroke);
    cr.set_line_cap(LineCap::Round);
    cr.set_line_join(LineJoin::Round);
    draw_feather(&pen, icon);
    cr.stroke()?;

    if let (Icon::Battery, Some(fill)) = (icon, fill) {
        // Inside the body, with a one-stroke gap to the outline.
        let (left, top) = pen.point(1., 6.);
        let (right, bottom) = pen.point(19., 18.);
        let inset = pen.stroke * 1.5;
        let (x0, y0, x1, y1) = (left + inset, top + inset, right - inset, bottom - inset);
        let width = ((x1 - x0) * fill.clamp(0., 1.)).round();
        if width > 0. && y1 > y0 {
            cr.rectangle(x0, y0, width, y1 - y0);
            cr.fill()?;
        }
    }

    drop(cr);
    Ok(image)
}

/// Words in a solid pill with a thin line around it: the label of files being dragged.
pub fn label(
    width: f64,
    height: f64,
    scale: f64,
    text: &Text,
    look: &porcelain_theme::Palette,
) -> anyhow::Result<ImageSurface> {
    let (w, h) = (px(width, scale).max(1), px(height, scale).max(1));
    let image = ImageSurface::create(Format::ARgb32, w, h)?;
    let cr = Context::new(&image)?;
    let line = px(1., scale).max(1);
    for (inset, color) in [(0, look.line), (line, look.solid)] {
        let (w, h) = (f64::from(w - 2 * inset), f64::from(h - 2 * inset));
        rounded_rect(&cr, inset.into(), inset.into(), w, h, h / 2.);
        // The line is see-through, but nothing behind the label shows.
        if inset == 0 {
            set_color(&cr, look.solid);
            cr.fill_preserve()?;
        }
        set_color(&cr, color);
        cr.fill()?;
    }
    let (x, y) = ((w - text.image.width()) / 2, (h - text.image.height()) / 2);
    cr.set_source_surface(&text.image, x.into(), y.into())?;
    cr.paint()?;
    drop(cr);
    Ok(image)
}

/// The workspace indicator: a pill for the active workspace, a dot for the others.
pub fn dot(width: f64, height: f64, scale: f64, color: Color) -> anyhow::Result<ImageSurface> {
    let (w, h) = (px(width, scale).max(1), px(height, scale).max(1));
    let image = ImageSurface::create(Format::ARgb32, w, h)?;
    let cr = Context::new(&image)?;
    rounded_rect(&cr, 0., 0., f64::from(w), f64::from(h), f64::from(h) / 2.);
    set_color(&cr, color);
    cr.fill()?;
    drop(cr);
    Ok(image)
}

/// A soft glow around a drawn piece (`shape`, drawn opaque in the glow's color): the shape a
/// pixel wider, blurred, at `alpha`. The image is larger than the shape by `glow_margin` on
/// every side.
pub fn glow(shape: &ImageSurface, alpha: f32, scale: f64) -> anyhow::Result<ImageSurface> {
    let margin = glow_margin(scale);
    let (w, h) = (shape.width(), shape.height());
    let mut wide = ImageSurface::create(Format::ARgb32, w + 2 * margin, h + 2 * margin)?;
    {
        let cr = Context::new(&wide)?;
        let grow = scale.round().max(1.);
        let m = f64::from(margin);
        for (dx, dy) in [(0., 0.), (-grow, 0.), (grow, 0.), (0., -grow), (0., grow)] {
            cr.set_source_surface(shape, m + dx, m + dy)?;
            cr.paint()?;
        }
    }
    blur(&mut wide, (GLOW_RADIUS * scale).round().max(1.) as usize)?;
    let image = ImageSurface::create(Format::ARgb32, wide.width(), wide.height())?;
    {
        let cr = Context::new(&image)?;
        cr.set_source_surface(&wide, 0., 0.)?;
        cr.paint_with_alpha(alpha.into())?;
    }
    Ok(image)
}

/// How far a shape's shadow reaches past it, in physical pixels.
pub fn shadow_margin(scale: f64) -> i32 {
    px(KNOB_SHADOW_REACH, scale)
}

/// A rounded rectangle (the menus, switches, sliders, the password field). With a shadow, the
/// image is larger by `shadow_margin` on every side.
pub fn shape(
    width: f64,
    height: f64,
    radius: f64,
    color: Color,
    shadow: bool,
    scale: f64,
) -> anyhow::Result<ImageSurface> {
    let (w, h) = (px(width, scale).max(1), px(height, scale).max(1));
    let margin = if shadow { shadow_margin(scale) } else { 0 };
    let mut image = ImageSurface::create(Format::ARgb32, w + 2 * margin, h + 2 * margin)?;
    let (x, y, w, h, r) = (
        f64::from(margin),
        f64::from(margin),
        f64::from(w),
        f64::from(h),
        (radius * scale).min(f64::from(h) / 2.),
    );
    if shadow {
        // A soft drop shadow, a pixel down, as on Apple's slider knobs.
        {
            let cr = Context::new(&image)?;
            rounded_rect(&cr, x, y + KNOB_SHADOW_OFFSET * scale, w, h, r);
            set_color(&cr, porcelain_theme::LIGHT.knob_shadow);
            cr.fill()?;
        }
        blur(
            &mut image,
            (KNOB_SHADOW_BLUR * scale).round().max(1.) as usize,
        )?;
        // Only around the shape: a glass knob would show the shadow through it.
        let cr = Context::new(&image)?;
        rounded_rect(&cr, x, y, w, h, r);
        cr.set_operator(Operator::DestOut);
        cr.set_source_rgb(0., 0., 0.);
        cr.fill()?;
    }
    let cr = Context::new(&image)?;
    rounded_rect(&cr, x, y, w, h, r);
    set_color(&cr, color);
    if shadow {
        // The two antialiased edges meet without a gap.
        cr.set_operator(Operator::Add);
    }
    cr.fill()?;
    drop(cr);
    Ok(image)
}

/// Colors running across a piece of glass `w` x `h` pixels large at `EDGE_ANGLE` (counted as in
/// CSS), the first and last landing exactly on two corners.
fn across(w: f64, h: f64, colors: &[(f64, Color)]) -> LinearGradient {
    let (sin, cos) = EDGE_ANGLE.to_radians().sin_cos();
    let half = ((w * sin).abs() + (h * cos).abs()) / 2.;
    let (dx, dy) = (sin * half, -cos * half);
    let gradient = LinearGradient::new(w / 2. - dx, h / 2. - dy, w / 2. + dx, h / 2. + dy);
    for &(at, c) in colors {
        gradient.add_color_stop_rgba(at, c.r.into(), c.g.into(), c.b.into(), c.a.into());
    }
    gradient
}

/// The thickness of the lines along glass's edge, in whole physical pixels.
fn edge_line(scale: f64) -> f64 {
    (EDGE_WIDTH * scale).round().max(1.)
}

/// How far the faint line around an app's tile reaches past it, in physical pixels.
pub fn tile_margin(scale: f64) -> i32 {
    edge_line(scale) as i32
}

/// A thin slab of glass (an app's tile, a button, a notification) with a very soft gradient, a
/// faint line just outside it and a hairline of light just inside it. The image is larger than the
/// slab by `tile_margin` on every side.
pub fn tile(
    (width, height): (f64, f64),
    corner: f64,
    [start, end]: [Color; 2],
    edge: Color,
    [light, middle, last]: [Color; 3],
    scale: f64,
) -> anyhow::Result<ImageSurface> {
    let margin = tile_margin(scale);
    let (w, h) = (px(width, scale).max(1), px(height, scale).max(1));
    let image = ImageSurface::create(Format::ARgb32, w + 2 * margin, h + 2 * margin)?;
    let cr = Context::new(&image)?;
    let (w, h, line) = (f64::from(w), f64::from(h), edge_line(scale));
    // A corner can't be rounder than half the shorter side.
    let corner = (corner * scale).min(w.min(h) / 2.);
    cr.translate(margin.into(), margin.into());

    rounded_rect(&cr, 0., 0., w, h, corner);
    cr.set_source(across(w, h, &[(0., start), (1., end)]))?;
    cr.fill()?;

    cr.set_line_width(line);
    let half = line / 2.;
    rounded_rect(&cr, -half, -half, w + line, h + line, corner + half);
    set_color(&cr, edge);
    cr.stroke()?;

    rounded_rect(&cr, half, half, w - line, h - line, corner - half);
    cr.set_source(across(
        w,
        h,
        &[(0., light), (RIM_MIDDLE, middle), (1., last)],
    ))?;
    cr.stroke()?;
    drop(cr);
    Ok(image)
}

/// How far the glow around a slab reaches past it, in physical pixels.
pub fn halo_margin(scale: f64) -> i32 {
    soft_shadow_margin(app_tile::GLOW_RADIUS, app_tile::GLOW_SPREAD, scale)
}

/// The hover glow around a slab: only around it, because the glass would show it through. The
/// image is larger than the slab by `halo_margin` on every side.
pub fn halo(
    (width, height): (f64, f64),
    corner: f64,
    color: Color,
    scale: f64,
) -> anyhow::Result<ImageSurface> {
    let margin = halo_margin(scale);
    let (w, h) = (px(width, scale).max(1), px(height, scale).max(1));
    let mut image = ImageSurface::create(Format::ARgb32, w + 2 * margin, h + 2 * margin)?;
    let (at, w, h) = (f64::from(margin), f64::from(w), f64::from(h));
    let corner = (corner * scale).min(w.min(h) / 2.);
    let spread = app_tile::GLOW_SPREAD * scale;
    {
        let cr = Context::new(&image)?;
        let start = at - spread;
        let (wide, high) = (w + 2. * spread, h + 2. * spread);
        rounded_rect(&cr, start, start, wide, high, corner + spread);
        set_color(&cr, color);
        cr.fill()?;
    }
    let radius = (app_tile::GLOW_RADIUS * scale).round().max(1.);
    blur(&mut image, radius as usize)?;
    let cr = Context::new(&image)?;
    cr.set_operator(Operator::DestOut);
    rounded_rect(&cr, at, at, w, h, corner);
    cr.set_source_rgb(0., 0., 0.);
    cr.fill()?;
    drop(cr);
    Ok(image)
}

/// The light along the edge of a piece of clear glass: a line just inside its bounds, its color
/// running across the glass as a gradient at `EDGE_ANGLE` (counted as in CSS).
pub fn edge(
    width: f64,
    height: f64,
    radius: f64,
    [start, middle, end]: [Color; 3],
    scale: f64,
) -> anyhow::Result<ImageSurface> {
    let (w, h) = (px(width, scale).max(1), px(height, scale).max(1));
    let image = ImageSurface::create(Format::ARgb32, w, h)?;
    let (w, h) = (f64::from(w), f64::from(h));
    let gradient = across(
        w,
        h,
        &[
            (0., start),
            (EDGE_MIDDLE, middle),
            (1. - EDGE_MIDDLE, middle),
            (1., end),
        ],
    );
    let line = edge_line(scale);
    let cr = Context::new(&image)?;
    rounded_rect(
        &cr,
        line / 2.,
        line / 2.,
        w - line,
        h - line,
        radius * scale - line / 2.,
    );
    cr.set_source(&gradient)?;
    cr.set_line_width(line);
    cr.stroke()?;
    drop(cr);
    Ok(image)
}

/// How far a soft shadow's image reaches past its shape, in physical pixels.
pub fn soft_shadow_margin(blur: f64, down: f64, scale: f64) -> i32 {
    // Three box blurs end one and a half times their blur away.
    px(blur * 1.5 + down, scale) // not a design value: how far this blur reaches
}

/// The soft shadow under a floating piece of glass: only around it, because the glass would show
/// it through. The image is larger than the shape by `soft_shadow_margin` on every side.
pub fn soft_shadow(
    width: f64,
    height: f64,
    radius: f64,
    (blur_radius, down): (f64, f64),
    color: Color,
    scale: f64,
) -> anyhow::Result<ImageSurface> {
    let margin = soft_shadow_margin(blur_radius, down, scale);
    let (w, h) = (px(width, scale).max(1), px(height, scale).max(1));
    let (full_w, full_h) = (w + 2 * margin, h + 2 * margin);
    // It has no detail, so it's blurred small and scaled up: many times less work.
    let small_blur = 8.; // not a design value: the blur in the small image, in pixels
    let shrink = (blur_radius * scale / small_blur).floor().max(1.);
    let small = |v: i32| (f64::from(v) / shrink).ceil() as i32 + 1;
    let mut image = ImageSurface::create(Format::ARgb32, small(full_w), small(full_h))?;
    let (x, y) = (f64::from(margin), f64::from(margin));
    let (w, h) = (f64::from(w), f64::from(h));
    {
        let cr = Context::new(&image)?;
        cr.scale(1. / shrink, 1. / shrink);
        rounded_rect(&cr, x, y + down * scale, w, h, radius * scale);
        set_color(&cr, color);
        cr.fill()?;
    }
    blur(
        &mut image,
        (blur_radius * scale / shrink).round().max(1.) as usize,
    )?;
    let out = ImageSurface::create(Format::ARgb32, full_w, full_h)?;
    let cr = Context::new(&out)?;
    cr.save()?;
    cr.scale(shrink, shrink);
    cr.set_source_surface(&image, 0., 0.)?;
    cr.paint()?;
    cr.restore()?;
    rounded_rect(&cr, x, y, w, h, radius * scale);
    cr.set_operator(Operator::DestOut);
    cr.set_source_rgb(0., 0., 0.);
    cr.fill()?;
    drop(cr);
    Ok(out)
}

/// How far a glow image reaches past its shape, in physical pixels.
pub fn glow_margin(scale: f64) -> i32 {
    px(GLOW_RADIUS * 2., scale)
}

fn rounded_rect(cr: &Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    use std::f64::consts::PI;
    let r = r.min(w / 2.).min(h / 2.);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -PI / 2., 0.);
    cr.arc(x + w - r, y + h - r, r, 0., PI / 2.);
    cr.arc(x + r, y + h - r, r, PI / 2., PI);
    cr.arc(x + r, y + r, r, PI, 3. * PI / 2.);
    cr.close_path();
}

/// Blurs an image in place, close to a Gaussian blur of `radius` (three box blurs), the same
/// glow as niri's title bars.
fn blur(image: &mut ImageSurface, radius: usize) -> anyhow::Result<()> {
    image.flush();
    let width = image.width() as usize;
    let height = image.height() as usize;
    let stride = image.stride() as usize;
    let mut data = image.data()?;

    let box_radius = (radius / 2).max(1);
    let mut line = Vec::new();
    for _ in 0..3 {
        for y in 0..height {
            line.clear();
            line.extend((0..width).map(|x| y * stride + x * 4));
            box_blur_line(&mut data, &line, box_radius);
        }
        for x in 0..width {
            line.clear();
            line.extend((0..height).map(|y| y * stride + x * 4));
            box_blur_line(&mut data, &line, box_radius);
        }
    }
    Ok(())
}

/// Box-blurs the pixels at `offsets` (one row or column), every channel; outside is clear.
fn box_blur_line(data: &mut [u8], offsets: &[usize], radius: usize) {
    let len = offsets.len();
    let window = (2 * radius + 1) as u32;
    let source: Vec<[u8; 4]> = offsets
        .iter()
        .map(|&o| [data[o], data[o + 1], data[o + 2], data[o + 3]])
        .collect();

    let mut sum = [0u32; 4];
    for pixel in source.iter().take(radius.min(len)) {
        for c in 0..4 {
            sum[c] += u32::from(pixel[c]);
        }
    }
    for (i, &offset) in offsets.iter().enumerate() {
        if i + radius < len {
            for c in 0..4 {
                sum[c] += u32::from(source[i + radius][c]);
            }
        }
        if i > radius {
            for c in 0..4 {
                sum[c] -= u32::from(source[i - radius - 1][c]);
            }
        }
        for c in 0..4 {
            data[offset + c] = ((sum[c] + window / 2) / window) as u8;
        }
    }
}

/// Draws on the 24-unit Feather grid, mapped onto pixels so thin lines stay crisp.
///
/// The grid's center (12, 12) lands on a pixel center for an odd stroke width (a pixel edge
/// for an even one), and every line end and arc end snaps to that same kind of position, so
/// straight lines cover whole pixels and mirrored shapes stay mirrored.
struct Pen<'a> {
    cr: &'a Context,
    /// Physical pixels per grid unit.
    unit: f64,
    center: f64,
    stroke: f64,
    /// Where the line is, on the grid.
    at: Cell<(f64, f64)>,
}

impl<'a> Pen<'a> {
    fn new(cr: &'a Context, size: i32, scale: f64) -> Self {
        let stroke = (ICON_STROKE * scale).round().max(1.);
        let odd = stroke % 2. == 1.;
        let center = if odd {
            (f64::from(size) / 2.).floor() + 0.5
        } else {
            (f64::from(size) / 2.).round()
        };
        Self {
            cr,
            unit: f64::from(size) / 24.,
            center,
            stroke,
            at: Cell::default(),
        }
    }

    fn snap(&self, v: f64) -> f64 {
        if self.stroke % 2. == 1. {
            (v - 0.5).round() + 0.5
        } else {
            v.round()
        }
    }

    /// A grid point in pixels, snapped.
    fn point(&self, x: f64, y: f64) -> (f64, f64) {
        (
            self.snap(self.center + (x - 12.) * self.unit),
            self.snap(self.center + (y - 12.) * self.unit),
        )
    }

    /// A grid point in pixels, not snapped (curve control points).
    fn raw(&self, x: f64, y: f64) -> (f64, f64) {
        (
            self.center + (x - 12.) * self.unit,
            self.center + (y - 12.) * self.unit,
        )
    }

    fn move_to(&self, x: f64, y: f64) {
        self.at.set((x, y));
        let (x, y) = self.point(x, y);
        self.cr.move_to(x, y);
    }

    fn line_to(&self, x: f64, y: f64) {
        self.at.set((x, y));
        let (x, y) = self.point(x, y);
        self.cr.line_to(x, y);
    }

    fn close(&self) {
        self.cr.close_path();
    }

    fn line(&self, x1: f64, y1: f64, x2: f64, y2: f64) {
        self.move_to(x1, y1);
        self.line_to(x2, y2);
    }

    fn polyline(&self, points: &[(f64, f64)]) {
        let mut iter = points.iter();
        if let Some(&(x, y)) = iter.next() {
            self.move_to(x, y);
        }
        for &(x, y) in iter {
            self.line_to(x, y);
        }
    }

    fn curve_to(&self, x1: f64, y1: f64, x2: f64, y2: f64, x: f64, y: f64) {
        let (x1, y1) = self.raw(x1, y1);
        let (x2, y2) = self.raw(x2, y2);
        self.at.set((x, y));
        let (x, y) = self.point(x, y);
        self.cr.curve_to(x1, y1, x2, y2, x, y);
    }

    /// An SVG circular arc (`A r r 0 large sweep x y`) from the current point. Its radius grows
    /// and shrinks with the distance between its snapped ends, so a half circle stays one.
    fn arc_to(&self, r: f64, large: bool, sweep: bool, x: f64, y: f64) {
        let Some((x1, y1)) = self.cr.current_point().ok() else {
            return;
        };
        let (from_x, from_y) = self.at.replace((x, y));
        let (x2, y2) = self.point(x, y);
        let r = r * (x2 - x1).hypot(y2 - y1) / (x - from_x).hypot(y - from_y);
        svg_arc(self.cr, (x1, y1), (x2, y2), r, large, sweep);
    }

    fn rect(&self, x: f64, y: f64, w: f64, h: f64, r: f64) {
        let (x0, y0) = self.point(x, y);
        let (x1, y1) = self.point(x + w, y + h);
        rounded_rect(self.cr, x0, y0, x1 - x0, y1 - y0, r * self.unit);
    }

    /// A circle, its radius in whole pixels so it stays round and crisp.
    fn circle(&self, x: f64, y: f64, r: f64) {
        let (x, y) = self.point(x, y);
        let r = (r * self.unit).round().max(1.);
        self.cr.new_sub_path();
        self.cr.arc(x, y, r, 0., std::f64::consts::TAU);
    }

    /// SVG path data as it is, for shapes with details smaller than a pixel: moved to whole
    /// pixels, those would bend.
    fn path(&self, data: &str) {
        let Ok(path) = BezPath::from_svg(data) else {
            return;
        };
        for part in path.elements() {
            match *part {
                PathEl::MoveTo(p) => {
                    let (x, y) = self.raw(p.x, p.y);
                    self.cr.move_to(x, y);
                }
                PathEl::LineTo(p) => {
                    let (x, y) = self.raw(p.x, p.y);
                    self.cr.line_to(x, y);
                }
                PathEl::CurveTo(a, b, p) => {
                    let [(ax, ay), (bx, by), (x, y)] = [a, b, p].map(|p| self.raw(p.x, p.y));
                    self.cr.curve_to(ax, ay, bx, by, x, y);
                }
                // No icon has one.
                PathEl::QuadTo(..) => {}
                PathEl::ClosePath => self.close(),
            }
        }
    }

    /// A round dot (Feather's zero-length line with round caps).
    fn dot(&self, x: f64, y: f64) {
        let (x, y) = self.point(x, y);
        self.cr.move_to(x, y);
        self.cr.line_to(x + 0.01, y);
    }
}

/// Adds an SVG endpoint-parameterized circular arc to the path (SVG 1.1, F.6.5).
fn svg_arc(cr: &Context, p1: (f64, f64), p2: (f64, f64), r: f64, large: bool, sweep: bool) {
    let hx = (p1.0 - p2.0) / 2.;
    let hy = (p1.1 - p2.1) / 2.;
    let d2 = hx * hx + hy * hy;
    if d2 == 0. {
        return;
    }
    let r = r.max(d2.sqrt());
    let mut coef = ((r * r - d2) / d2).max(0.).sqrt();
    if large == sweep {
        coef = -coef;
    }
    let (cxp, cyp) = (coef * hy, -coef * hx);
    let cx = cxp + (p1.0 + p2.0) / 2.;
    let cy = cyp + (p1.1 + p2.1) / 2.;

    let a1 = (hy - cyp).atan2(hx - cxp);
    let a2 = (-hy - cyp).atan2(-hx - cxp);
    let mut delta = a2 - a1;
    use std::f64::consts::TAU;
    if sweep && delta < 0. {
        delta += TAU;
    } else if !sweep && delta > 0. {
        delta -= TAU;
    }
    // Cairo's angles grow clockwise on screen, like SVG's positive sweep.
    if sweep {
        cr.arc(cx, cy, r, a1, a1 + delta);
    } else {
        cr.arc_negative(cx, cy, r, a1, a1 + delta);
    }
}

/// The outline of Feather's "settings".
const GEAR: &str = "M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 0 1 0 2.83 2 2 0 0 1-2.83 0l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 0 1-2 2 2 2 0 0 1-2-2v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 0 1-2.83 0 2 2 0 0 1 0-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 0 1-2-2 2 2 0 0 1 2-2h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 0 1 0-2.83 2 2 0 0 1 2.83 0l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 0 1 2-2 2 2 0 0 1 2 2v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 0 1 2.83 0 2 2 0 0 1 0 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 0 1 2 2 2 2 0 0 1-2 2h-.09a1.65 1.65 0 0 0-1.51 1z";

/// Feather's paths, in absolute grid coordinates.
fn draw_feather(p: &Pen, icon: Icon) {
    let speaker = || {
        p.polyline(&[
            (11., 5.),
            (6., 9.),
            (2., 9.),
            (2., 15.),
            (6., 15.),
            (11., 19.),
            (11., 5.),
        ])
    };
    let small_wave = || {
        // M15.54 8.46a5 5 0 0 1 0 7.07
        p.move_to(15.54, 8.46);
        p.arc_to(5., false, true, 15.54, 15.53);
    };
    // The bars as they are: moved to whole pixels, the gaps between them would differ.
    let wifi_low = || {
        p.path("M8.53 16.11a6 6 0 0 1 6.95 0");
        p.dot(12., 20.);
    };
    let battery_tip = || p.line(23., 13., 23., 11.);

    match icon {
        Icon::Activity => p.path("M22 12L18 12 15 21 9 3 6 12 2 12"),
        Icon::Trash2 => {
            p.polyline(&[(3., 6.), (5., 6.), (21., 6.)]);
            p.path(
                "M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2",
            );
            p.line(10., 11., 10., 17.);
            p.line(14., 11., 14., 17.);
        }
        Icon::Power => {
            p.path("M18.36 6.64a9 9 0 1 1-12.73 0");
            p.line(12., 2., 12., 12.);
        }
        Icon::RefreshCw => {
            p.polyline(&[(23., 4.), (23., 10.), (17., 10.)]);
            p.polyline(&[(1., 20.), (1., 14.), (7., 14.)]);
            p.path("M3.51 9a9 9 0 0 1 14.85-3.36L23 10M1 14l4.64 4.36A9 9 0 0 0 20.49 15");
        }
        Icon::Pin => {
            p.path("M12 17v5");
            p.path("M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z");
        }
        Icon::PinOff => {
            p.path("M12 17v5");
            p.path("M15 9.34V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H7.89");
            p.path("m2 2 20 20");
            p.path("M9 9v1.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h11");
        }
        Icon::ExternalLink => {
            p.path("M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6");
            p.polyline(&[(15., 3.), (21., 3.), (21., 9.)]);
            p.line(10., 14., 21., 3.);
        }
        Icon::Terminal => {
            p.polyline(&[(4., 17.), (10., 11.), (4., 5.)]);
            p.line(12., 19., 20., 19.);
        }
        Icon::Settings => {
            p.circle(12., 12., 3.);
            p.path(GEAR);
        }
        Icon::Folder => {
            p.path("M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z")
        }
        Icon::HardDrive => {
            p.line(22., 12., 2., 12.);
            p.path(
                "M5.45 5.11L2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z",
            );
            p.dot(6., 16.);
            p.dot(10., 16.);
        }
        Icon::Edit3 => p.path("M12 20h9M16.5 3.5a2.121 2.121 0 0 1 3 3L7 19l-4 1 1-4L16.5 3.5z"),
        Icon::Eye => {
            p.path("M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8z");
            p.circle(12., 12., 3.);
        }
        Icon::Globe => {
            p.circle(12., 12., 10.);
            p.line(2., 12., 22., 12.);
            p.move_to(12., 2.);
            for (x, y) in [(16., 12.), (12., 22.), (8., 12.), (12., 2.)] {
                p.arc_to(15.3, false, true, x, y);
            }
        }
        Icon::Search => {
            p.circle(11., 11., 8.);
            p.line(21., 21., 16.65, 16.65);
        }
        Icon::Square => p.rect(3., 3., 18., 18., 2.),
        Icon::Monitor => {
            p.rect(2., 3., 20., 14., 2.);
            p.line(8., 21., 16., 21.);
            p.line(12., 17., 12., 21.);
        }
        Icon::Sidebar => {
            p.rect(3., 3., 18., 18., 2.);
            p.line(9., 3., 9., 21.);
        }
        Icon::Info => {
            p.circle(12., 12., 10.);
            p.line(12., 16., 12., 12.);
            p.dot(12., 8.);
        }
        Icon::Menu => {
            p.line(3., 12., 21., 12.);
            p.line(3., 6., 21., 6.);
            p.line(3., 18., 21., 18.);
        }
        Icon::Plus => {
            p.line(12., 5., 12., 19.);
            p.line(5., 12., 19., 12.);
        }
        Icon::X => {
            p.line(18., 6., 6., 18.);
            p.line(6., 6., 18., 18.);
        }
        Icon::ChevronDown => p.polyline(&[(6., 9.), (12., 15.), (18., 9.)]),
        Icon::ChevronLeft => p.polyline(&[(15., 18.), (9., 12.), (15., 6.)]),
        Icon::ChevronRight => p.polyline(&[(9., 18.), (15., 12.), (9., 6.)]),
        Icon::Check => p.polyline(&[(20., 6.), (9., 17.), (4., 12.)]),
        Icon::Lock => {
            p.rect(3., 11., 18., 11., 2.);
            // M7 11V7a5 5 0 0 1 10 0v4
            p.move_to(7., 11.);
            p.line_to(7., 7.);
            p.arc_to(5., false, true, 17., 7.);
            p.line_to(17., 11.);
        }
        Icon::Moon => {
            // M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z
            p.move_to(21., 12.79);
            p.arc_to(9., true, true, 11.21, 3.);
            p.arc_to(7., false, false, 21., 12.79);
            p.close();
        }
        Icon::Sun => {
            p.circle(12., 12., 5.);
            p.line(12., 1., 12., 3.);
            p.line(12., 21., 12., 23.);
            p.line(4.22, 4.22, 5.64, 5.64);
            p.line(18.36, 18.36, 19.78, 19.78);
            p.line(1., 12., 3., 12.);
            p.line(21., 12., 23., 12.);
            p.line(4.22, 19.78, 5.64, 18.36);
            p.line(18.36, 5.64, 19.78, 4.22);
        }
        Icon::Sunset => {
            p.path("M17 18a5 5 0 0 0-10 0");
            p.line(12., 9., 12., 2.);
            p.line(4.22, 10.22, 5.64, 11.64);
            p.line(1., 18., 3., 18.);
            p.line(21., 18., 23., 18.);
            p.line(18.36, 11.64, 19.78, 10.22);
            p.line(23., 22., 1., 22.);
            p.polyline(&[(16., 5.), (12., 9.), (8., 5.)]);
        }
        // From Lucide: Feather has no keyboard.
        Icon::Keyboard => {
            p.rect(2., 4., 20., 16., 2.);
            for x in [6., 10., 14., 18.] {
                p.dot(x, 8.);
            }
            for x in [8., 12., 16.] {
                p.dot(x, 12.);
            }
            p.line(7., 16., 17., 16.);
        }
        Icon::Mic => {
            // M12 1a3 3 0 0 0-3 3v8a3 3 0 0 0 6 0V4a3 3 0 0 0-3-3z
            p.move_to(12., 1.);
            p.arc_to(3., false, false, 9., 4.);
            p.line_to(9., 12.);
            p.arc_to(3., false, false, 15., 12.);
            p.line_to(15., 4.);
            p.arc_to(3., false, false, 12., 1.);
            p.close();
            // M19 10v2a7 7 0 0 1-14 0v-2
            p.move_to(19., 10.);
            p.line_to(19., 12.);
            p.arc_to(7., false, true, 5., 12.);
            p.line_to(5., 10.);
            p.line(12., 19., 12., 23.);
            p.line(8., 23., 16., 23.);
        }
        Icon::MicOff => {
            p.line(1., 1., 23., 23.);
            // M9 9v3a3 3 0 0 0 5.12 2.12M15 9.34V4a3 3 0 0 0-5.94-.6
            p.move_to(9., 9.);
            p.line_to(9., 12.);
            p.arc_to(3., false, false, 14.12, 14.12);
            p.move_to(15., 9.34);
            p.line_to(15., 4.);
            p.arc_to(3., false, false, 9.06, 3.4);
            // M17 16.95A7 7 0 0 1 5 12v-2m14 0v2a7 7 0 0 1-.11 1.23
            p.move_to(17., 16.95);
            p.arc_to(7., false, true, 5., 12.);
            p.line_to(5., 10.);
            p.move_to(19., 10.);
            p.line_to(19., 12.);
            p.arc_to(7., false, true, 18.89, 13.23);
            p.line(12., 19., 12., 23.);
            p.line(8., 23., 16., 23.);
        }
        Icon::ToggleRight => {
            p.rect(1., 5., 22., 14., 7.);
            p.circle(16., 12., 3.);
        }
        Icon::Speaker => {
            p.rect(4., 2., 16., 20., 2.);
            p.circle(12., 14., 4.);
            p.dot(12., 6.);
        }
        Icon::Headphones => {
            // M3 18v-6a9 9 0 0 1 18 0v6
            p.move_to(3., 18.);
            p.line_to(3., 12.);
            p.arc_to(9., false, true, 21., 12.);
            p.line_to(21., 18.);
            // M21 19a2 2 0 0 1-2 2h-1a2 2 0 0 1-2-2v-3a2 2 0 0 1 2-2h3z
            p.move_to(21., 19.);
            p.arc_to(2., false, true, 19., 21.);
            p.line_to(18., 21.);
            p.arc_to(2., false, true, 16., 19.);
            p.line_to(16., 16.);
            p.arc_to(2., false, true, 18., 14.);
            p.line_to(21., 14.);
            p.close();
            // M3 19a2 2 0 0 0 2 2h1a2 2 0 0 0 2-2v-3a2 2 0 0 0-2-2H3z
            p.move_to(3., 19.);
            p.arc_to(2., false, false, 5., 21.);
            p.line_to(6., 21.);
            p.arc_to(2., false, false, 8., 19.);
            p.line_to(8., 16.);
            p.arc_to(2., false, false, 6., 14.);
            p.line_to(3., 14.);
            p.close();
        }
        Icon::Ethernet => {
            // Lucide "ethernet-port": the socket, then its four pins (M6 8v1 ... M18 8v1).
            p.move_to(19., 17.);
            p.arc_to(2., false, false, 17.235, 18.059);
            p.line_to(16.765, 18.941);
            p.arc_to(2., false, true, 15., 20.);
            p.line_to(9., 20.);
            p.arc_to(2., false, true, 7.235, 18.941);
            p.line_to(6.765, 18.059);
            p.arc_to(2., false, false, 5., 17.);
            p.line_to(4., 17.);
            p.arc_to(2., false, true, 2., 15.);
            p.line_to(2., 6.);
            p.arc_to(2., false, true, 4., 4.);
            p.line_to(20., 4.);
            p.arc_to(2., false, true, 22., 6.);
            p.line_to(22., 15.);
            p.arc_to(2., false, true, 20., 17.);
            p.close();
            for x in [6., 10., 14., 18.] {
                p.line(x, 8., x, 9.);
            }
        }
        Icon::Wifi => {
            p.path("M5 12.55a11 11 0 0 1 14.08 0M1.42 9a16 16 0 0 1 21.16 0");
            wifi_low();
        }
        Icon::WifiOff => {
            p.line(1., 1., 23., 23.);
            p.path("M16.72 11.06A10.94 10.94 0 0 1 19 12.55");
            p.path("M5 12.55a10.94 10.94 0 0 1 5.17-2.39");
            p.path("M10.71 5.05A16 16 0 0 1 22.58 9M1.42 9a15.91 15.91 0 0 1 4.7-2.88");
            wifi_low();
        }
        Icon::Volume => speaker(),
        Icon::Volume1 => {
            speaker();
            small_wave();
        }
        Icon::Volume2 => {
            speaker();
            // M19.07 4.93a10 10 0 0 1 0 14.14
            p.move_to(19.07, 4.93);
            p.arc_to(10., false, true, 19.07, 19.07);
            small_wave();
        }
        Icon::VolumeX => {
            speaker();
            p.line(23., 9., 17., 15.);
            p.line(17., 9., 23., 15.);
        }
        Icon::Battery => {
            p.rect(1., 6., 18., 12., 2.);
            battery_tip();
        }
        Icon::BatteryCharging => {
            // M5 18H3a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h3.19
            p.move_to(5., 18.);
            p.line_to(3., 18.);
            p.arc_to(2., false, true, 1., 16.);
            p.line_to(1., 8.);
            p.arc_to(2., false, true, 3., 6.);
            p.line_to(6.19, 6.);
            // M15 6h2a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2h-3.19
            p.move_to(15., 6.);
            p.line_to(17., 6.);
            p.arc_to(2., false, true, 19., 8.);
            p.line_to(19., 16.);
            p.arc_to(2., false, true, 17., 18.);
            p.line_to(13.81, 18.);
            battery_tip();
            p.polyline(&[(11., 6.), (7., 12.), (13., 12.), (9., 18.)]);
        }
        Icon::Bell => {
            // M18 8A6 6 0 0 0 6 8c0 7-3 9-3 9h18s-3-2-3-9
            p.move_to(18., 8.);
            p.arc_to(6., false, false, 6., 8.);
            p.curve_to(6., 15., 3., 17., 3., 17.);
            p.line_to(21., 17.);
            p.curve_to(21., 17., 18., 15., 18., 8.);
            // M13.73 21a2 2 0 0 1-3.46 0
            p.move_to(13.73, 21.);
            p.arc_to(2., false, true, 10.27, 21.);
        }
    }
}

/// Cairo's picture as red, green, blue and how much it covers, already multiplied: its width, its
/// height, and its bytes.
pub fn rgba(mut surface: ImageSurface) -> anyhow::Result<(u32, u32, Vec<u8>)> {
    surface.flush();
    let (wide, high) = (surface.width() as usize, surface.height() as usize);
    let stride = surface.stride() as usize;
    let data = surface.data()?;
    let mut out = Vec::with_capacity(wide * high * 4);
    for line in data.chunks(stride).take(high) {
        for pixel in line[..wide * 4].as_chunks::<4>().0 {
            let [a, r, g, b] = u32::from_ne_bytes(*pixel).to_be_bytes();
            out.extend([r, g, b, a]);
        }
    }
    Ok((wide as u32, high as u32, out))
}

/// An app's icon from a file (SVG or PNG), fitted into a square `size` logical pixels wide and
/// centered. With `tint`, only its shape is kept, in that color (for glows and logos).
pub fn image(
    path: &std::path::Path,
    size: f64,
    scale: f64,
    tint: Option<Color>,
) -> anyhow::Result<ImageSurface> {
    let side = px(size, scale).max(1);
    let mut out = ImageSurface::create(Format::ARgb32, side, side)?;
    let is_svg = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("svg"));
    if is_svg {
        let data = std::fs::read(path)?;
        let tree = resvg::usvg::Tree::from_data(&data, &resvg::usvg::Options::default())?;
        let tree_size = tree.size();
        let fit = f64::from(side) / f64::from(tree_size.width().max(tree_size.height()));
        let (w, h) = (
            f64::from(tree_size.width()) * fit,
            f64::from(tree_size.height()) * fit,
        );
        let mut pixmap = resvg::tiny_skia::Pixmap::new(side as u32, side as u32)
            .ok_or_else(|| anyhow::anyhow!("empty icon"))?;
        let transform = resvg::tiny_skia::Transform::from_row(
            fit as f32,
            0.,
            0.,
            fit as f32,
            ((f64::from(side) - w) / 2.) as f32,
            ((f64::from(side) - h) / 2.) as f32,
        );
        resvg::render(&tree, transform, &mut pixmap.as_mut());
        // tiny-skia is premultiplied RGBA; cairo is premultiplied ARGB in native byte order.
        let stride = out.stride() as usize;
        let mut data = out.data()?;
        for (i, px) in pixmap.pixels().iter().enumerate() {
            let (x, y) = (i % side as usize, i / side as usize);
            let argb = u32::from(px.alpha()) << 24
                | u32::from(px.red()) << 16
                | u32::from(px.green()) << 8
                | u32::from(px.blue());
            data[y * stride + x * 4..y * stride + x * 4 + 4].copy_from_slice(&argb.to_ne_bytes());
        }
    } else {
        let mut file = std::fs::File::open(path)?;
        let png = ImageSurface::create_from_png(&mut file)?;
        let (w, h) = (f64::from(png.width()), f64::from(png.height()));
        ensure!(w > 0. && h > 0., "empty icon");
        let fit = f64::from(side) / w.max(h);
        let cr = Context::new(&out)?;
        cr.translate(
            (f64::from(side) - w * fit) / 2.,
            (f64::from(side) - h * fit) / 2.,
        );
        cr.scale(fit, fit);
        cr.set_source_surface(&png, 0., 0.)?;
        cr.source().set_filter(cairo::Filter::Good);
        cr.paint()?;
    }
    out.mark_dirty();
    match tint {
        None => Ok(out),
        Some(color) => {
            let tinted = ImageSurface::create(Format::ARgb32, side, side)?;
            let cr = Context::new(&tinted)?;
            set_color(&cr, color);
            cr.mask_surface(&out, 0., 0.)?;
            drop(cr);
            Ok(tinted)
        }
    }
}

/// A square part of a square picture: where its left and top edges are and how large it is, as
/// shares of the picture's side.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Part {
    pub left: f64,
    pub top: f64,
    pub side: f64,
}

/// An image file's `part`, `size` logical pixels large, its corners cut off `corner` round.
pub fn image_part(
    path: &std::path::Path,
    size: f64,
    part: Part,
    corner: f64,
    scale: f64,
) -> anyhow::Result<ImageSurface> {
    let picture = image(path, size / part.side, scale, None)?;
    let whole = f64::from(picture.width());
    let side = px(size, scale).max(1);
    let out = ImageSurface::create(Format::ARgb32, side, side)?;
    let cr = Context::new(&out)?;
    rounded_rect(&cr, 0., 0., side.into(), side.into(), corner * scale);
    // Whole pixels, so that nothing gets soft.
    let (x, y) = ((part.left * whole).round(), (part.top * whole).round());
    cr.set_source_surface(&picture, -x, -y)?;
    cr.fill()?;
    drop(cr);
    Ok(out)
}

/// A rounded rectangle's hairline edge, 1 physical pixel inside its bounds.
pub fn frame(
    width: f64,
    height: f64,
    radius: f64,
    color: Color,
    scale: f64,
) -> anyhow::Result<ImageSurface> {
    let (w, h) = (px(width, scale).max(1), px(height, scale).max(1));
    let image = ImageSurface::create(Format::ARgb32, w, h)?;
    let cr = Context::new(&image)?;
    let line = scale.round().max(1.);
    rounded_rect(
        &cr,
        line / 2.,
        line / 2.,
        f64::from(w) - line,
        f64::from(h) - line,
        radius * scale - line / 2.,
    );
    set_color(&cr, color);
    cr.set_line_width(line);
    cr.stroke()?;
    drop(cr);
    Ok(image)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sun_and_the_toggle_are_symmetric() {
        for scale in [1., 1.25, 1.5, 2.] {
            for icon in [Icon::Sun, Icon::ToggleRight] {
                let mut image =
                    super::icon(icon, scale, porcelain_theme::LIGHT.text, None).unwrap();
                let (x0, y0, x1, y1) = ink(&mut image).unwrap();
                let (w, h) = (image.width(), image.height());
                assert!((x0 - (w - 1 - x1)).abs() <= 1, "{icon:?} {scale}");
                assert!((y0 - (h - 1 - y1)).abs() <= 1, "{icon:?} {scale}");
            }
        }
    }

    /// Bounding box of the opaque pixels.
    fn ink(image: &mut ImageSurface) -> Option<(i32, i32, i32, i32)> {
        let (w, h, stride) = (image.width(), image.height(), image.stride());
        let data = image.data().unwrap();
        let mut bbox: Option<(i32, i32, i32, i32)> = None;
        for y in 0..h {
            for x in 0..w {
                if data[(y * stride + x * 4 + 3) as usize] > 40 {
                    let b = bbox.get_or_insert((x, y, x, y));
                    *b = (b.0.min(x), b.1.min(y), b.2.max(x), b.3.max(y));
                }
            }
        }
        bbox
    }

    const ALL: [Icon; 14] = [
        Icon::Check,
        Icon::Headphones,
        Icon::Lock,
        Icon::Speaker,
        Icon::Ethernet,
        Icon::Wifi,
        Icon::WifiOff,
        Icon::Volume,
        Icon::Volume1,
        Icon::Volume2,
        Icon::VolumeX,
        Icon::Battery,
        Icon::BatteryCharging,
        Icon::Bell,
    ];

    #[test]
    fn icons_fit_their_box() {
        for scale in [1., 1.25, 1.5, 2.] {
            for icon in ALL {
                let mut image = super::icon(icon, scale, Color::hex(0), Some(0.5)).unwrap();
                let size = image.width();
                let (x0, y0, x1, y1) =
                    ink(&mut image).unwrap_or_else(|| panic!("{icon:?} is empty"));
                assert!(
                    x0 >= 0 && y0 >= 0 && x1 < size && y1 < size,
                    "{icon:?} at {scale}"
                );
            }
        }
    }

    #[test]
    fn battery_lines_are_crisp() {
        // At 1x the battery's top edge is a whole row of fully opaque pixels.
        let mut image = icon(Icon::Battery, 1., Color::hex(0), None).unwrap();
        let stride = image.stride() as usize;
        let height = image.height() as usize;
        let data = image.data().unwrap();
        let rows: Vec<usize> = (0..height)
            .filter(|&y| (4..10).all(|x| data[y * stride + x * 4 + 3] == 255))
            .collect();
        assert!(!rows.is_empty(), "no crisp horizontal edge");
    }

    #[test]
    fn wifi_is_symmetric() {
        let mut image = icon(Icon::Wifi, 1., Color::hex(0), None).unwrap();
        let (x0, _, x1, _) = ink(&mut image).unwrap();
        let center = f64::from(image.width() / 2) + 0.5;
        assert!((f64::from(x0) + f64::from(x1 + 1)) / 2. - center <= 0.5);
    }

    #[test]
    fn glow_is_larger_and_soft() {
        let shape = dot(8., 8., 1., Color::hex(0xFFFFFF)).unwrap();
        let mut glow = glow(&shape, 0.5, 1.).unwrap();
        let margin = glow_margin(1.);
        assert_eq!(glow.width(), 8 + 2 * margin);
        let (x0, ..) = ink(&mut glow).unwrap();
        assert!(x0 < margin, "the glow reaches past the dot");
    }

    #[test]
    fn long_text_is_cut_off() {
        let style = TextStyle {
            max_width: Some(100.),
            ..TextStyle::default()
        };
        let long = "A very long network name that won't fit in the menu";
        let cut = text(long, 14., 1., Color::hex(0), style).unwrap();
        assert!(cut.image.width() <= 100);
        let full = text(long, 14., 1., Color::hex(0), TextStyle::default()).unwrap();
        assert!(full.image.width() > 100);
    }

    #[test]
    fn a_soft_shadow_is_around_the_glass_and_fades_out() {
        for scale in [1., 1.25, 2.] {
            let mut image = super::soft_shadow(
                216.,
                42.,
                99.,
                (36., 12.),
                porcelain_theme::LIGHT.menu_shadow,
                scale,
            )
            .unwrap();
            let margin = super::soft_shadow_margin(36., 12., scale);
            let (w, h, stride) = (image.width(), image.height(), image.stride());
            assert_eq!(w, super::px(216., scale) + 2 * margin);
            let data = image.data().unwrap();
            let alpha = |x: i32, y: i32| data[(y * stride + x * 4 + 3) as usize];
            assert_eq!(alpha(w / 2, h / 2), 0, "nothing behind the glass");
            assert!(alpha(w / 2, h - margin + 4) > 10, "under it");
            assert!(
                alpha(w / 2, h - margin + 4) > alpha(w / 2, margin - 4),
                "it sits lower"
            );
            for at in [(0, h / 2), (w - 1, h / 2), (w / 2, 0), (w / 2, h - 1)] {
                assert!(alpha(at.0, at.1) <= 1, "cut off at {at:?}, scale {scale}");
            }
        }
    }

    #[test]
    fn shadowed_shapes_have_room_for_the_shadow() {
        let plain = shape(24., 24., 12., Color::hex(0xFFFFFF), false, 1.).unwrap();
        assert_eq!(plain.width(), 24);
        let knob = shape(24., 24., 12., Color::hex(0xFFFFFF), true, 2.).unwrap();
        assert_eq!(knob.width(), 48 + 2 * shadow_margin(2.));
    }
}
