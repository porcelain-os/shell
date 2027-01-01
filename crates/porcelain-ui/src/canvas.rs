//! What the bar and the menus have in common: pieces drawn into textures (cached), frames that
//! send only what changed, and hover glows that fade in and out.

use std::collections::HashMap;
use std::hash::Hash;
use std::time::Instant;

use cairo::ImageSurface;

use crate::liquid::Liquid;
use crate::motion::{GLIDE, Tween};
use crate::paint::{self, Icon, TextStyle};
use crate::render::{Draw, Gpu, Rect, Target, Texture};
use crate::theme::*;

/// Something drawn on the bar or in a menu. Sizes are logical pixels.
#[derive(Debug, Clone, PartialEq)]
pub enum Piece {
    Text {
        text: String,
        size: f64,
        color: Color,
        style: TextStyle,
    },
    Icon {
        icon: Icon,
        color: Color,
        fill: Option<f64>,
    },
    /// A workspace dot (or the active workspace's pill).
    Dot { width: f64, color: Color },
    /// A rounded rectangle; with a shadow, its image is larger by `paint::shadow_margin`.
    Shape {
        width: f64,
        height: f64,
        radius: f64,
        color: Color,
        shadow: bool,
    },
    /// A soft glow around another piece; its image is larger by `paint::glow_margin`.
    Glow { of: Box<Piece>, color: Color },
    /// A rounded rectangle's hairline edge.
    Frame {
        width: f64,
        height: f64,
        radius: f64,
        color: Color,
    },
    /// The light along clear glass's edge, brightest at the top left: `light` is its color at
    /// the start, along the middle and at the end.
    Edge {
        width: f64,
        height: f64,
        radius: f64,
        light: [Color; 3],
    },
    /// The soft shadow around a floating piece of glass this size; its image is larger by
    /// `paint::soft_shadow_margin`.
    SoftShadow {
        width: f64,
        height: f64,
        radius: f64,
        blur: f64,
        drop: f64,
        color: Color,
    },
    /// A slab of glass (an app's tile, a button, a notification); its image is larger by
    /// `paint::tile_margin`. `face` runs from its top left to its bottom right, `edge` is the line
    /// around it, `rim` the light on its edge.
    Tile {
        width: f64,
        height: f64,
        corner: f64,
        face: [Color; 2],
        edge: Color,
        rim: [Color; 3],
    },
    /// The hover glow around a slab; its image is larger by `paint::halo_margin`.
    Halo {
        width: f64,
        height: f64,
        corner: f64,
        color: Color,
    },
    /// An icon at another size than the bar's (on an app's tile).
    Glyph { icon: Icon, size: f64, color: Color },
    /// An image from a file (an app's icon, the logo), `size` wide; with `tint`, only its
    /// shape, in that color.
    Image {
        path: std::path::PathBuf,
        size: f64,
        tint: Option<Color>,
    },
    /// A part of an image from a file, `size` wide, its corners cut off `corner` round (an app's
    /// icon that is its own tile).
    ImagePart {
        path: std::path::PathBuf,
        size: f64,
        part: paint::Part,
        corner: f64,
    },
}

impl Piece {
    pub fn text(text: impl Into<String>, size: f64, color: Color) -> Self {
        Piece::Text {
            text: text.into(),
            size,
            color,
            style: TextStyle::default(),
        }
    }

    /// Clear glass's edge light, for a piece of glass this size.
    pub fn edge(width: f64, height: f64, radius: f64, palette: &Palette) -> Self {
        Piece::Edge {
            width,
            height,
            radius,
            light: [palette.edge_start, palette.edge_middle, palette.edge_end],
        }
    }

    /// The glow around this piece, in `color`.
    pub fn glow(&self, color: Color) -> Self {
        Piece::Glow {
            of: Box::new(self.clone()),
            color,
        }
    }

    /// Identifies the drawn image, for the texture cache.
    pub fn key(&self) -> String {
        match self {
            Piece::Text {
                text,
                size,
                color,
                style,
            } => format!(
                "text|{size}|{:08x}|{}|{:?}|{}|{:?}|{}|{text}",
                color.key(),
                style.medium,
                style.max_width,
                style.letter_spacing,
                style.bold,
                style.lines
            ),
            Piece::Icon { icon, color, fill } => {
                format!(
                    "icon|{icon:?}|{:08x}|{:?}",
                    color.key(),
                    fill.map(|f| (f * 100.).round())
                )
            }
            Piece::Dot { width, color } => format!("dot|{width}|{:08x}", color.key()),
            Piece::Shape {
                width,
                height,
                radius,
                color,
                shadow,
            } => format!(
                "shape|{width}|{height}|{radius}|{:08x}|{shadow}",
                color.key()
            ),
            Piece::Glow { of, color } => format!("glow|{:08x}|{}", color.key(), of.key()),
            Piece::Glyph { icon, size, color } => {
                format!("glyph|{icon:?}|{size}|{:08x}", color.key())
            }
            Piece::SoftShadow {
                width,
                height,
                radius,
                blur,
                drop,
                color,
            } => format!(
                "shadow|{width}|{height}|{radius}|{blur}|{drop}|{:08x}",
                color.key()
            ),
            Piece::Frame {
                width,
                height,
                radius,
                color,
            } => format!("frame|{width}|{height}|{radius}|{:08x}", color.key()),
            Piece::Edge {
                width,
                height,
                radius,
                light: [a, b, c],
            } => format!(
                "edge|{width}|{height}|{radius}|{:08x}{:08x}{:08x}",
                a.key(),
                b.key(),
                c.key()
            ),
            Piece::Tile {
                width,
                height,
                corner,
                face: [start, end],
                edge,
                rim: [a, b, c],
            } => format!(
                "tile|{width}|{height}|{corner}|{:08x}{:08x}|{:08x}|{:08x}{:08x}{:08x}",
                start.key(),
                end.key(),
                edge.key(),
                a.key(),
                b.key(),
                c.key()
            ),
            Piece::Halo {
                width,
                height,
                corner,
                color,
            } => format!("halo|{width}|{height}|{corner}|{:08x}", color.key()),
            Piece::Image { path, size, tint } => {
                format!("image|{size}|{:?}|{}", tint.map(Color::key), path.display())
            }
            Piece::ImagePart {
                path,
                size,
                part,
                corner,
            } => format!("part|{size}|{part:?}|{corner}|{}", path.display()),
        }
    }

    /// The same piece in another color.
    fn recolored(&self, new: Color) -> Self {
        let mut piece = self.clone();
        match &mut piece {
            Piece::Text { color, .. }
            | Piece::Icon { color, .. }
            | Piece::Dot { color, .. }
            | Piece::Shape { color, .. }
            | Piece::Glow { color, .. }
            | Piece::Glyph { color, .. }
            | Piece::SoftShadow { color, .. }
            | Piece::Halo { color, .. }
            | Piece::Frame { color, .. } => *color = new,
            Piece::Tile {
                face, edge, rim, ..
            } => {
                *face = [new; 2];
                *edge = new;
                *rim = [new; 3];
            }
            Piece::Edge { light, .. } => *light = [new; 3],
            Piece::Image { tint, .. } => *tint = Some(new),
            // It has only its own colors.
            Piece::ImagePart { .. } => {}
        }
        piece
    }

    pub fn paint(&self, scale: f64) -> anyhow::Result<Painted> {
        Ok(match self {
            Piece::Text {
                text,
                size,
                color,
                style,
            } => {
                let text = paint::text(text, *size, scale, *color, *style)?;
                Painted {
                    image: text.image,
                    digits: Some((text.digit_top, text.digit_height)),
                }
            }
            Piece::Icon { icon, color, fill } => Painted {
                image: paint::icon(*icon, scale, *color, *fill)?,
                digits: None,
            },
            Piece::Dot { width, color } => Painted {
                image: paint::dot(*width, DOT_SIZE, scale, *color)?,
                digits: None,
            },
            Piece::Shape {
                width,
                height,
                radius,
                color,
                shadow,
            } => Painted {
                image: paint::shape(*width, *height, *radius, *color, *shadow, scale)?,
                digits: None,
            },
            Piece::Glow { of, color } => {
                // not a design value: the glow's own color, fully opaque before it's blurred
                let shape = of.recolored(Color { a: 1., ..*color }).paint(scale)?;
                Painted {
                    image: paint::glow(&shape.image, color.a, scale)?,
                    digits: None,
                }
            }
            Piece::SoftShadow {
                width,
                height,
                radius,
                blur,
                drop,
                color,
            } => Painted {
                image: paint::soft_shadow(*width, *height, *radius, (*blur, *drop), *color, scale)?,
                digits: None,
            },
            Piece::Frame {
                width,
                height,
                radius,
                color,
            } => Painted {
                image: paint::frame(*width, *height, *radius, *color, scale)?,
                digits: None,
            },
            Piece::Edge {
                width,
                height,
                radius,
                light,
            } => Painted {
                image: paint::edge(*width, *height, *radius, *light, scale)?,
                digits: None,
            },
            Piece::Glyph { icon, size, color } => Painted {
                image: paint::icon_sized(*icon, *size, scale, *color, None)?,
                digits: None,
            },
            Piece::Tile {
                width,
                height,
                corner,
                face,
                edge,
                rim,
            } => Painted {
                image: paint::tile((*width, *height), *corner, *face, *edge, *rim, scale)?,
                digits: None,
            },
            Piece::Halo {
                width,
                height,
                corner,
                color,
            } => Painted {
                image: paint::halo((*width, *height), *corner, *color, scale)?,
                digits: None,
            },
            Piece::Image { path, size, tint } => Painted {
                image: paint::image(path, *size, scale, *tint)?,
                digits: None,
            },
            Piece::ImagePart {
                path,
                size,
                part,
                corner,
            } => Painted {
                image: paint::image_part(path, *size, *part, *corner, scale)?,
                digits: None,
            },
        })
    }
}

/// A piece drawn into an image.
pub struct Painted {
    pub image: ImageSurface,
    /// For text: the digits' top and height in the image.
    pub digits: Option<(i32, i32)>,
}

/// A piece's size, as the layout needs it.
#[derive(Debug, Clone, Copy, Default)]
pub struct Size {
    pub width: i32,
    pub height: i32,
    pub digits: Option<(i32, i32)>,
}

impl Size {
    /// The top of a piece this size, vertically centered in the band of height `h` at `top`.
    /// Text is centered on its digits, so everything on a line looks level.
    pub fn centered(&self, top: i32, h: i32) -> i32 {
        match self.digits {
            Some((digit_top, digit_h)) => top + (h - digit_h) / 2 - digit_top,
            None => top + (h - self.height) / 2,
        }
    }
}

/// A piece at its place, in physical pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct Placed {
    pub piece: Piece,
    pub x: i32,
    pub y: i32,
    pub alpha: f32,
}

/// Places a piece, over its hover glow at `strength`.
pub fn put(
    placed: &mut Vec<Placed>,
    piece: Piece,
    x: i32,
    y: i32,
    palette: &Palette,
    strength: f32,
    scale: f64,
) {
    if strength > 0. {
        let margin = paint::glow_margin(scale);
        placed.push(Placed {
            piece: piece.glow(palette.glow),
            x: x - margin,
            y: y - margin,
            alpha: strength,
        });
    }
    placed.push(Placed {
        piece,
        x,
        y,
        alpha: 1.,
    });
}

/// Something clickable, in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hit<T> {
    pub target: T,
    pub rect: Rect,
}

impl<T: Copy> Hit<T> {
    pub fn find(hits: &[Hit<T>], x: f64, y: f64) -> Option<T> {
        hits.iter()
            .find(|h| {
                let r = h.rect;
                x >= f64::from(r.x)
                    && x < f64::from(r.x + r.w)
                    && y >= f64::from(r.y)
                    && y < f64::from(r.y + r.h)
            })
            .map(|h| h.target)
    }
}

struct Cached {
    texture: Texture,
    size: Size,
    used: bool,
}

/// What was drawn where, to find what changed between frames.
#[derive(Debug, Clone, PartialEq)]
struct Drawn {
    key: String,
    rect: Rect,
    alpha: f32,
}

/// One surface's textures and last frame.
#[derive(Default)]
pub struct Canvas {
    scale: f64,
    cache: HashMap<String, Cached>,
    last: Vec<Drawn>,
    last_frame: Option<([f32; 4], i32, i32)>,
    last_liquid: Option<Liquid>,
}

impl Canvas {
    /// Starts a frame at `scale`: binds the target and drops textures of another scale.
    pub fn begin(&mut self, gpu: &Gpu, target: &Target, scale: f64) -> anyhow::Result<()> {
        gpu.bind(target)?;
        if self.scale != scale {
            self.release_textures(gpu);
            self.scale = scale;
        }
        Ok(())
    }

    /// A piece's size at the current scale (drawing it into a texture if it's new).
    pub fn size_of(&mut self, gpu: &Gpu, piece: &Piece) -> Size {
        ensure_texture(&mut self.cache, gpu, piece, self.scale)
            .map(|c| c.size)
            .unwrap_or_default()
    }

    /// Draws `placed` over `background` and presents it, sending only what changed since the
    /// last frame, with `liquid` drawn over it. `before_present` runs right before the commit,
    /// with `animating`.
    #[allow(clippy::too_many_arguments)]
    pub fn present(
        &mut self,
        gpu: &Gpu,
        target: &Target,
        background: [f32; 4],
        placed: &[Placed],
        liquid: Option<&Liquid>,
        animating: bool,
        before_present: impl FnOnce(bool),
    ) -> anyhow::Result<()> {
        let mut drawn = Vec::with_capacity(placed.len());
        for p in placed {
            if let Some(cached) = ensure_texture(&mut self.cache, gpu, &p.piece, self.scale) {
                let rect = Rect {
                    x: p.x,
                    y: p.y,
                    w: cached.size.width,
                    h: cached.size.height,
                };
                drawn.push(Drawn {
                    key: p.piece.key(),
                    rect,
                    alpha: p.alpha,
                });
            }
        }

        let frame = (background, target.width, target.height);
        let mut damage = if self.last_frame == Some(frame) {
            diff(&self.last, &drawn)
        } else {
            Vec::new()
        };
        let liquid_changed = self.last_liquid.as_ref() != liquid;
        if self.last_frame == Some(frame) && liquid_changed {
            damage.extend(self.last_liquid.as_ref().map(|l| l.rect));
            damage.extend(liquid.map(|l| l.rect));
        }
        if self.last_frame == Some(frame) && damage.is_empty() && !animating {
            self.prune(gpu);
            return Ok(());
        }

        let draws: Vec<Draw> = drawn
            .iter()
            .filter_map(|d| {
                self.cache.get(&d.key).map(|c| Draw {
                    texture: &c.texture,
                    x: d.rect.x,
                    y: d.rect.y,
                    alpha: d.alpha,
                })
            })
            .collect();
        before_present(animating);
        gpu.present(target, background, &draws, liquid, &damage)?;
        self.prune(gpu);

        self.last = drawn;
        self.last_liquid = liquid.cloned();
        self.last_frame = Some(frame);
        Ok(())
    }

    /// Drops textures this frame didn't use (old clock texts, finished glows).
    fn prune(&mut self, gpu: &Gpu) {
        let unused: Vec<String> = self
            .cache
            .iter()
            .filter(|(_, c)| !c.used)
            .map(|(k, _)| k.clone())
            .collect();
        for key in unused {
            if let Some(cached) = self.cache.remove(&key) {
                gpu.delete(cached.texture);
            }
        }
        for cached in self.cache.values_mut() {
            cached.used = false;
        }
    }

    /// Forgets the last frame, so the next one is drawn in full.
    pub fn invalidate(&mut self) {
        self.last_frame = None;
    }

    pub fn release_textures(&mut self, gpu: &Gpu) {
        for (_, cached) in self.cache.drain() {
            gpu.delete(cached.texture);
        }
    }
}

fn ensure_texture<'a>(
    cache: &'a mut HashMap<String, Cached>,
    gpu: &Gpu,
    piece: &Piece,
    scale: f64,
) -> Option<&'a mut Cached> {
    let key = piece.key();
    if !cache.contains_key(&key) {
        let painted = piece
            .paint(scale)
            .map_err(|err| log::debug!("can't draw {piece:?}: {err:#}"))
            .ok()?;
        let size = Size {
            width: painted.image.width(),
            height: painted.image.height(),
            digits: painted.digits,
        };
        let texture = gpu
            .upload(painted.image)
            .map_err(|err| log::warn!("can't upload a texture: {err:#}"))
            .ok()?;
        cache.insert(
            key.clone(),
            Cached {
                texture,
                size,
                used: false,
            },
        );
    }
    let cached = cache.get_mut(&key)?;
    cached.used = true;
    Some(cached)
}

/// Rectangles that differ between two frames.
fn diff(old: &[Drawn], new: &[Drawn]) -> Vec<Rect> {
    let mut damage: Vec<Rect> = old
        .iter()
        .filter(|d| !new.contains(d))
        .map(|d| d.rect)
        .collect();
    damage.extend(new.iter().filter(|d| !old.contains(d)).map(|d| d.rect));
    damage
}

/// Which target is hovered and pressed, and the glows fading in and out.
pub struct Hover<K> {
    hovered: Option<K>,
    pressed: Option<K>,
    /// Glows fading in and out, 0 to 1.
    fades: HashMap<K, Tween>,
}

impl<K> Default for Hover<K> {
    fn default() -> Self {
        Self {
            hovered: None,
            pressed: None,
            fades: HashMap::new(),
        }
    }
}

impl<K: Copy + Eq + Hash> Hover<K> {
    /// Glow strength, 0 to 1; a pressed target's glow dims.
    pub fn strength(&self, target: K, now: Instant) -> f32 {
        let value = self.fades.get(&target).map_or(0., |f| f.value(now)) as f32;
        if self.pressed == Some(target) && self.hovered == Some(target) {
            value * PRESSED_GLOW
        } else {
            value
        }
    }

    /// Drops finished fade-outs. Call once per frame.
    pub fn prune(&mut self, now: Instant) {
        self.fades.retain(|_, f| !(f.done(now) && f.target() == 0.));
    }

    pub fn animating(&self, now: Instant) -> bool {
        self.fades.values().any(|f| !f.done(now))
    }

    /// The pointer is over `target` (or nothing). Returns whether to redraw.
    pub fn set(&mut self, target: Option<K>) -> bool {
        if target == self.hovered {
            return false;
        }
        let now = Instant::now();
        if let Some(old) = self.hovered {
            self.fade(old, 0., now);
        }
        if let Some(new) = target {
            self.fade(new, 1., now);
        }
        self.hovered = target;
        true
    }

    pub fn left(&mut self) -> bool {
        self.pressed = None;
        self.set(None)
    }

    fn fade(&mut self, target: K, to: f64, now: Instant) {
        let ms = if to > 0. {
            HOVER_FADE_IN_MS
        } else {
            HOVER_FADE_OUT_MS
        };
        self.fades
            .entry(target)
            .or_insert_with(|| Tween::at(0.))
            .set(to, ms, GLIDE, now);
    }

    /// The primary button went down; returns the target under it.
    pub fn press(&mut self) -> Option<K> {
        self.pressed = self.hovered;
        self.pressed
    }

    /// The primary button came up. Returns whether to redraw, and the clicked target (pressed
    /// and released on the same one).
    pub fn release(&mut self) -> (bool, Option<K>) {
        let pressed = self.pressed.take();
        let clicked = pressed.filter(|p| self.hovered == Some(*p));
        (pressed.is_some(), clicked)
    }

    /// Forgets a press without clicking (the press opened a menu instead).
    pub fn cancel_press(&mut self) {
        self.pressed = None;
    }
}
