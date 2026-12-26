//! Emoji. Slint's drawing leaves them blank: the font that the system has keeps them as layers of
//! shapes and gradients (COLRv1). Here one becomes a picture, to be laid over the gap.

use std::cell::RefCell;
use std::collections::HashMap;

use parley::FontData;
use skrifa::bitmap::BitmapStrikes;
use skrifa::color::{Brush, ColorPainter, ColorStop, CompositeMode, Extend, Transform};
use skrifa::instance::{LocationRef, Size};
use skrifa::metrics::BoundingBox;
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::raw::TableProvider as _;
use skrifa::{FontRef, GlyphId, MetadataProvider as _};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};
use tiny_skia::{
    BlendMode, Color, FillRule, GradientStop, LinearGradient, Mask, Paint, Path, PathBuilder,
    Pixmap, PixmapPaint, Point, RadialGradient, Rect, Shader, SpreadMode, SweepGradient,
    Transform as Matrix,
};

/// So many pictures are kept; more than anyone sees at once.
const KEPT: usize = 1000;
/// None is larger than this many pixels.
const LARGEST: f32 = 2048.; // not a design value

/// One picture, and where it goes from the glyph's own place on the line, in pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct Emoji {
    pub image: Image,
    pub left: f32,
    /// How far its top is above the line.
    pub above: f32,
    pub wide: f32,
    pub high: f32,
}

/// The font, the glyph, and the size of the letters in 64ths of a pixel.
type Key = (u64, u32, u32, u32);

thread_local! {
    static KNOWN: RefCell<HashMap<Key, Option<Emoji>>> = RefCell::default();
}

/// Whether glyphs of this font can be such pictures. Cheap enough to ask for every run.
pub fn has(font: &FontData) -> bool {
    let Ok(font) = FontRef::from_index(font.data.as_ref(), font.index) else {
        return false;
    };
    font.colr().is_ok() && BitmapStrikes::new(&font).is_empty()
}

/// The picture for a glyph, `size` pixels being the size of the letters. `None` if it is an
/// ordinary letter.
pub fn picture(font: &FontData, glyph: u32, size: f32) -> Option<Emoji> {
    let key = (font.data.id(), font.index, glyph, (size * 64.) as u32);
    if let Some(known) = KNOWN.with_borrow(|known| known.get(&key).cloned()) {
        return known;
    }
    let made = make(font, glyph, size);
    KNOWN.with_borrow_mut(|known| {
        if known.len() >= KEPT {
            known.clear();
        }
        known.insert(key, made.clone());
    });
    made
}

fn make(font: &FontData, glyph: u32, size: f32) -> Option<Emoji> {
    let font = FontRef::from_index(font.data.as_ref(), font.index).ok()?;
    let color = font.color_glyphs().get(GlyphId::new(glyph))?;
    let units = f32::from(font.head().ok()?.units_per_em());
    let scale = size / units;
    let place = LocationRef::default();
    let bounds = color.bounding_box(place, Size::unscaled()).or_else(|| {
        font.glyph_metrics(Size::unscaled(), place)
            .bounds(GlyphId::new(glyph))
    })?;
    // On whole pixels, so that it is as sharp as it can be.
    let left = (bounds.x_min * scale).floor();
    let above = (bounds.y_max * scale).ceil();
    let wide = (bounds.x_max * scale).ceil() - left;
    let high = above - (bounds.y_min * scale).floor();
    if !(1. ..=LARGEST).contains(&wide) || !(1. ..=LARGEST).contains(&high) {
        return None;
    }
    // Fonts count upward, pictures downward.
    let start = Matrix::from_row(scale, 0., 0., -scale, -left, above);
    let mut painter = Painter {
        font: &font,
        colors: font
            .color_palettes()
            .get(0)?
            .colors()
            .iter()
            .map(|color| Color::from_rgba8(color.red, color.green, color.blue, color.alpha))
            .collect(),
        at: vec![start],
        clips: vec![None],
        layers: vec![Pixmap::new(wide as u32, high as u32)?],
        modes: Vec::new(),
    };
    color.paint(place, &mut painter).ok()?;
    let picture = painter.layers.into_iter().next()?;
    let pixels = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
        picture.data(),
        picture.width(),
        picture.height(),
    );
    Some(Emoji {
        image: Image::from_rgba8_premultiplied(pixels),
        left,
        above,
        wide,
        high,
    })
}

/// Follows the font's instructions: where, inside of what, on which layer, with which colors.
struct Painter<'a> {
    font: &'a FontRef<'a>,
    colors: Vec<Color>,
    at: Vec<Matrix>,
    clips: Vec<Option<Mask>>,
    layers: Vec<Pixmap>,
    modes: Vec<BlendMode>,
}

impl Painter<'_> {
    fn now(&self) -> Matrix {
        self.at.last().copied().unwrap_or_default()
    }

    fn path(&self, glyph: GlyphId) -> Option<Path> {
        let mut pen = Pen(PathBuilder::new());
        let settings = DrawSettings::unhinted(Size::unscaled(), LocationRef::default());
        self.font
            .outline_glyphs()
            .get(glyph)?
            .draw(settings, &mut pen)
            .ok()?;
        pen.0.finish()
    }

    fn clip(&mut self, path: Option<Path>) {
        let now = self.now();
        let Some(layer) = self.layers.last() else {
            return;
        };
        let clip = match (self.clips.last().cloned().flatten(), path) {
            (Some(mut clip), Some(path)) => {
                clip.intersect_path(&path, FillRule::Winding, true, now);
                Some(clip)
            }
            (None, Some(path)) => {
                let mut clip = Mask::new(layer.width(), layer.height());
                if let Some(clip) = &mut clip {
                    clip.fill_path(&path, FillRule::Winding, true, now);
                }
                clip
            }
            // Nothing is inside of nothing.
            (_, None) => Mask::new(layer.width(), layer.height()),
        };
        self.clips.push(clip);
    }

    fn color(&self, index: u16, alpha: f32) -> Color {
        // 0xFFFF is the color of the text around it, which no emoji uses for more than a shade.
        let mut color = self
            .colors
            .get(usize::from(index))
            .copied()
            .unwrap_or(Color::BLACK);
        color.apply_opacity(alpha.clamp(0., 1.));
        color
    }

    fn stops(&self, stops: &[ColorStop]) -> Vec<GradientStop> {
        stops
            .iter()
            .map(|stop| GradientStop::new(stop.offset, self.color(stop.palette_index, stop.alpha)))
            .collect()
    }

    fn shader(&self, brush: &Brush, at: Matrix) -> Option<Shader<'static>> {
        let mode = |extend: &Extend| match extend {
            Extend::Repeat => SpreadMode::Repeat,
            Extend::Reflect => SpreadMode::Reflect,
            _ => SpreadMode::Pad,
        };
        let point = |x: f32, y: f32| Point::from_xy(x, y);
        match brush {
            Brush::Solid {
                palette_index,
                alpha,
            } => Some(Shader::SolidColor(self.color(*palette_index, *alpha))),
            Brush::LinearGradient {
                p0,
                p1,
                color_stops,
                extend,
            } => LinearGradient::new(
                point(p0.x, p0.y),
                point(p1.x, p1.y),
                self.stops(color_stops),
                mode(extend),
                at,
            ),
            Brush::RadialGradient {
                c0,
                r0,
                c1,
                r1,
                color_stops,
                extend,
            } => RadialGradient::new(
                point(c0.x, c0.y),
                *r0,
                point(c1.x, c1.y),
                *r1,
                self.stops(color_stops),
                mode(extend),
                at,
            ),
            Brush::SweepGradient {
                c0,
                start_angle,
                end_angle,
                color_stops,
                extend,
            } => {
                // It counts clockwise with y going down, which `at` already turns around.
                let turn = Matrix::from_row(1., 0., 0., -1., 0., 2. * c0.y);
                SweepGradient::new(
                    point(c0.x, c0.y),
                    *start_angle,
                    *end_angle,
                    self.stops(color_stops),
                    mode(extend),
                    at.pre_concat(turn),
                )
            }
        }
    }

    /// Fills a shape, or everything inside of the clip. `by` moves the colors, not the shape.
    fn paint(&mut self, path: Option<&Path>, brush: &Brush, by: Matrix) {
        let now = self.now();
        let clip = self.clips.last().and_then(Option::as_ref);
        // The shape's own transform moves its colors, too.
        let at = if path.is_some() { by } else { now };
        let Some(shader) = self.shader(brush, at) else {
            return;
        };
        let paint = Paint {
            shader,
            anti_alias: true,
            ..Paint::default()
        };
        let Some(layer) = self.layers.last_mut() else {
            return;
        };
        match path {
            Some(path) => layer.fill_path(path, &paint, FillRule::Winding, now, clip),
            None => {
                let (w, h) = (layer.width() as f32, layer.height() as f32);
                if let Some(all) = Rect::from_xywh(0., 0., w, h) {
                    layer.fill_rect(all, &paint, Matrix::identity(), clip);
                }
            }
        }
    }
}

fn matrix(by: Transform) -> Matrix {
    Matrix::from_row(by.xx, by.yx, by.xy, by.yy, by.dx, by.dy)
}

impl ColorPainter for Painter<'_> {
    fn push_transform(&mut self, by: Transform) {
        self.at.push(self.now().pre_concat(matrix(by)));
    }

    fn pop_transform(&mut self) {
        self.at.pop();
    }

    fn push_clip_glyph(&mut self, glyph: GlyphId) {
        let path = self.path(glyph);
        self.clip(path);
    }

    fn push_clip_box(&mut self, area: BoundingBox) {
        let area = Rect::from_ltrb(area.x_min, area.y_min, area.x_max, area.y_max);
        self.clip(area.map(PathBuilder::from_rect));
    }

    fn pop_clip(&mut self) {
        self.clips.pop();
    }

    fn fill(&mut self, brush: Brush<'_>) {
        self.paint(None, &brush, Matrix::identity());
    }

    // Without a mask for every shape, which most of them are.
    fn fill_glyph(&mut self, glyph: GlyphId, by: Option<Transform>, brush: Brush<'_>) {
        if let Some(path) = self.path(glyph) {
            self.paint(Some(&path), &brush, by.map_or(Matrix::identity(), matrix));
        }
    }

    fn push_layer(&mut self, mode: CompositeMode) {
        let size = self
            .layers
            .last()
            .map(|layer| (layer.width(), layer.height()));
        if let Some(layer) = size.and_then(|(w, h)| Pixmap::new(w, h)) {
            self.layers.push(layer);
            self.modes.push(blend(mode));
        }
    }

    fn pop_layer(&mut self) {
        let Some(mode) = self.modes.pop() else {
            return;
        };
        let (Some(top), Some(under)) = (self.layers.pop(), self.layers.last_mut()) else {
            return;
        };
        let paint = PixmapPaint {
            blend_mode: mode,
            ..PixmapPaint::default()
        };
        let clip = self.clips.last().and_then(Option::as_ref);
        under.draw_pixmap(0, 0, top.as_ref(), &paint, Matrix::identity(), clip);
    }
}

fn blend(mode: CompositeMode) -> BlendMode {
    match mode {
        CompositeMode::Clear => BlendMode::Clear,
        CompositeMode::Src => BlendMode::Source,
        CompositeMode::Dest => BlendMode::Destination,
        CompositeMode::DestOver => BlendMode::DestinationOver,
        CompositeMode::SrcIn => BlendMode::SourceIn,
        CompositeMode::DestIn => BlendMode::DestinationIn,
        CompositeMode::SrcOut => BlendMode::SourceOut,
        CompositeMode::DestOut => BlendMode::DestinationOut,
        CompositeMode::SrcAtop => BlendMode::SourceAtop,
        CompositeMode::DestAtop => BlendMode::DestinationAtop,
        CompositeMode::Xor => BlendMode::Xor,
        CompositeMode::Plus => BlendMode::Plus,
        CompositeMode::Screen => BlendMode::Screen,
        CompositeMode::Overlay => BlendMode::Overlay,
        CompositeMode::Darken => BlendMode::Darken,
        CompositeMode::Lighten => BlendMode::Lighten,
        CompositeMode::ColorDodge => BlendMode::ColorDodge,
        CompositeMode::ColorBurn => BlendMode::ColorBurn,
        CompositeMode::HardLight => BlendMode::HardLight,
        CompositeMode::SoftLight => BlendMode::SoftLight,
        CompositeMode::Difference => BlendMode::Difference,
        CompositeMode::Exclusion => BlendMode::Exclusion,
        CompositeMode::Multiply => BlendMode::Multiply,
        CompositeMode::HslHue => BlendMode::Hue,
        CompositeMode::HslSaturation => BlendMode::Saturation,
        CompositeMode::HslColor => BlendMode::Color,
        CompositeMode::HslLuminosity => BlendMode::Luminosity,
        _ => BlendMode::SourceOver,
    }
}

struct Pen(PathBuilder);

impl OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x, y);
    }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.0.quad_to(cx, cy, x, y);
    }
    fn curve_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
        self.0.cubic_to(ax, ay, bx, by, x, y);
    }
    fn close(&mut self) {
        self.0.close();
    }
}
