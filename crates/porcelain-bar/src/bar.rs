//! What one output's bar shows and where: layout, hover, and drawing it.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use cairo::ImageSurface;

use crate::niri::Workspace;
use crate::paint::{self, Icon, px};
use crate::render::{Draw, Gpu, Rect, Target, Texture};
use crate::sound::Sound;
use crate::system::{Battery, Network};
use crate::theme::*;

/// Everything the bar shows. Shared by the bars of all outputs.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Model {
    pub date: String,
    pub time: String,
    pub workspaces: Vec<Workspace>,
    pub network: Network,
    pub sound: Option<Sound>,
    pub battery: Option<Battery>,
    pub appearance: Appearance,
}

/// Something drawn on the bar.
#[derive(Debug, Clone, PartialEq)]
pub enum Piece {
    Text {
        text: String,
        size: f64,
        color: Color,
    },
    Icon {
        icon: Icon,
        color: Color,
        fill: Option<f64>,
    },
    Dot {
        width: f64,
        color: Color,
    },
    Glow {
        width: f64,
        color: Color,
    },
}

impl Piece {
    /// Identifies the drawn image, for the texture cache.
    fn key(&self) -> String {
        match self {
            Piece::Text { text, size, color } => format!("text|{size}|{:08x}|{text}", color.key()),
            Piece::Icon { icon, color, fill } => {
                format!(
                    "icon|{icon:?}|{:08x}|{:?}",
                    color.key(),
                    fill.map(|f| (f * 100.).round())
                )
            }
            Piece::Dot { width, color } => format!("dot|{width}|{:08x}", color.key()),
            Piece::Glow { width, color } => format!("glow|{width}|{:08x}", color.key()),
        }
    }

    pub fn paint(&self, scale: f64) -> anyhow::Result<Painted> {
        Ok(match self {
            Piece::Text { text, size, color } => {
                let text = paint::text(text, *size, scale, *color)?;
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
            Piece::Glow { width, color } => Painted {
                image: paint::dot_glow(*width, DOT_SIZE, scale, *color)?,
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
#[derive(Debug, Clone, Copy)]
pub struct Size {
    pub width: i32,
    pub height: i32,
    pub digits: Option<(i32, i32)>,
}

/// A piece at its place, in physical pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct Placed {
    pub piece: Piece,
    pub x: i32,
    pub y: i32,
    pub alpha: f32,
}

/// A workspace dot's clickable area.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DotHit {
    pub workspace: u64,
    pub rect: Rect,
}

/// Lays out the bar.
///
/// `size_of` measures a piece at `scale`. `glow` gives a workspace's hover glow strength.
pub fn layout(
    model: &Model,
    output: Option<&str>,
    scale: f64,
    width: i32,
    mut size_of: impl FnMut(&Piece) -> Size,
    glow: impl Fn(u64) -> f32,
) -> (Vec<Placed>, Vec<DotHit>) {
    let palette = model.appearance.palette();
    let height = px(f64::from(BAR_HEIGHT), scale);
    let pad = px(EDGE_PADDING, scale);
    let mut placed = Vec::new();
    let mut hits = Vec::new();
    let middle = |h: i32| (height - h) / 2;

    // Left: one dot per workspace on this output; the active one is a pill.
    let mut x = pad;
    let dot_h = px(DOT_SIZE, scale);
    let gap = px(DOT_GAP, scale);
    let margin = paint::glow_margin(scale);
    for ws in model
        .workspaces
        .iter()
        .filter(|w| output.is_none() || w.output.as_deref() == output)
    {
        let (dot_width, color) = if ws.is_active {
            (PILL_WIDTH, palette.text)
        } else {
            (DOT_SIZE, palette.text.fade(INACTIVE_DOT_ALPHA))
        };
        let w = px(dot_width, scale);
        let y = middle(dot_h);
        let strength = glow(ws.id);
        if strength > 0. {
            let piece = Piece::Glow {
                width: dot_width,
                color: palette.glow,
            };
            placed.push(Placed {
                piece,
                x: x - margin,
                y: y - margin,
                alpha: strength,
            });
        }
        placed.push(Placed {
            piece: Piece::Dot {
                width: dot_width,
                color,
            },
            x,
            y,
            alpha: 1.,
        });
        // The click area spans the bar's height and half the gaps on each side.
        let rect = Rect {
            x: x - gap / 2,
            y: 0,
            w: w + gap,
            h: height,
        };
        hits.push(DotHit {
            workspace: ws.id,
            rect,
        });
        x += w + gap;
    }

    // Center: date and time.
    let text = |text: &str, size: f64, color: Color| Piece::Text {
        text: text.into(),
        size,
        color,
    };
    let date = text(&model.date, CLOCK_FONT_SIZE, palette.text);
    let time = text(&model.time, CLOCK_FONT_SIZE, palette.text);
    let (ds, ts) = (size_of(&date), size_of(&time));
    let clock_gap = px(CLOCK_GAP, scale);
    let x0 = (width - (ds.width + clock_gap + ts.width)) / 2;
    let text_y = |s: Size| match s.digits {
        Some((top, h)) => middle(h) - top,
        None => middle(s.height),
    };
    placed.push(Placed {
        y: text_y(ds),
        piece: date,
        x: x0,
        alpha: 1.,
    });
    placed.push(Placed {
        y: text_y(ts),
        piece: time,
        x: x0 + ds.width + clock_gap,
        alpha: 1.,
    });

    // Right, from the edge inwards: notifications, battery, sound, Wi-Fi.
    let icon_px = px(ICON_SIZE, scale);
    let icon_gap = px(ICON_GAP, scale);
    let mut right = width - pad;
    let push_icon = |placed: &mut Vec<Placed>, right: &mut i32, icon: Icon, fill: Option<f64>| {
        *right -= icon_px;
        let piece = Piece::Icon {
            icon,
            color: palette.text,
            fill,
        };
        placed.push(Placed {
            piece,
            x: *right,
            y: middle(icon_px),
            alpha: 1.,
        });
        *right -= icon_gap;
    };

    push_icon(&mut placed, &mut right, Icon::Bell, None);

    if let Some(battery) = model.battery {
        let percent = text(
            &format!("{:.0}%", battery.percent),
            PERCENT_FONT_SIZE,
            palette.secondary_text,
        );
        let ps = size_of(&percent);
        right -= ps.width;
        placed.push(Placed {
            y: text_y(ps),
            piece: percent,
            x: right,
            alpha: 1.,
        });
        right -= px(PERCENT_GAP, scale);
        if battery.charging {
            push_icon(&mut placed, &mut right, Icon::BatteryCharging, None);
        } else {
            push_icon(
                &mut placed,
                &mut right,
                Icon::Battery,
                Some(battery.percent / 100.),
            );
        }
    }

    // Sound is always shown: muted when there is no output device or no sound server.
    let sound_icon = match model.sound {
        None => Icon::VolumeX,
        Some(sound) if sound.muted => Icon::VolumeX,
        Some(sound) if sound.volume < 0.005 => Icon::Volume,
        Some(sound) if sound.volume < 0.5 => Icon::Volume1,
        Some(_) => Icon::Volume2,
    };
    push_icon(&mut placed, &mut right, sound_icon, None);

    // The network is always shown too.
    let network_icon = match model.network {
        Network::Disconnected => Icon::WifiOff,
        Network::Ethernet => Icon::Ethernet,
        Network::Wifi => Icon::Wifi,
    };
    push_icon(&mut placed, &mut right, network_icon, None);

    (placed, hits)
}

/// The hover glow fading in or out.
#[derive(Debug, Clone, Copy)]
struct Fade {
    from: f32,
    to: f32,
    start: Instant,
    duration: Duration,
}

impl Fade {
    fn value(&self, now: Instant) -> f32 {
        let t = if self.duration.is_zero() {
            1.
        } else {
            (now.saturating_duration_since(self.start).as_secs_f32() / self.duration.as_secs_f32())
                .min(1.)
        };
        let eased = 1. - (1. - t).powi(3);
        self.from + (self.to - self.from) * eased
    }

    fn done(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.start) >= self.duration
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

/// One output's bar: its textures, hover state and last frame.
#[derive(Default)]
pub struct BarView {
    scale: f64,
    cache: HashMap<String, Cached>,
    last: Vec<Drawn>,
    last_frame: Option<([f32; 4], i32, i32)>,
    hits: Vec<DotHit>,
    hovered: Option<u64>,
    pressed: Option<u64>,
    fades: HashMap<u64, Fade>,
}

impl BarView {
    /// Draws and presents a frame. `before_present` runs right before the frame is committed,
    /// with whether an animation needs another frame.
    pub fn render(
        &mut self,
        gpu: &Gpu,
        target: &Target,
        model: &Model,
        output: Option<&str>,
        scale: f64,
        before_present: impl FnOnce(bool),
    ) -> anyhow::Result<()> {
        gpu.bind(target)?;
        if self.scale != scale {
            for (_, cached) in self.cache.drain() {
                gpu.delete(cached.texture);
            }
            self.scale = scale;
        }

        let now = Instant::now();
        self.fades
            .retain(|_, fade| !(fade.done(now) && fade.to == 0.));
        let animating = self.fades.values().any(|fade| !fade.done(now));
        let pressed = self.pressed.filter(|p| self.hovered == Some(*p));
        let fades = &self.fades;
        let glow = |id: u64| {
            let value = fades.get(&id).map_or(0., |f| f.value(now));
            if pressed == Some(id) {
                value * PRESSED_GLOW
            } else {
                value
            }
        };

        let cache = &mut self.cache;
        let mut size_of = |piece: &Piece| -> Size {
            match ensure_texture(cache, gpu, piece, scale) {
                Some(cached) => cached.size,
                None => Size {
                    width: 0,
                    height: 0,
                    digits: None,
                },
            }
        };
        let (placed, hits) = layout(model, output, scale, target.width, &mut size_of, glow);
        self.hits = hits;

        let mut drawn = Vec::with_capacity(placed.len());
        for p in &placed {
            if let Some(cached) = ensure_texture(&mut self.cache, gpu, &p.piece, scale) {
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

        let background = model.appearance.background().premultiplied();
        let frame = (background, target.width, target.height);
        let damage = if self.last_frame == Some(frame) {
            diff(&self.last, &drawn)
        } else {
            Vec::new()
        };
        if self.last_frame == Some(frame) && damage.is_empty() && !animating {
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
        gpu.present(target, background, &draws, &damage)?;

        // Drop textures this frame didn't use (old clock texts, finished glows).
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

        self.last = drawn;
        self.last_frame = Some(frame);
        Ok(())
    }

    /// Whether the bar must be drawn again for an animation.
    pub fn animating(&self) -> bool {
        let now = Instant::now();
        self.fades.values().any(|f| !f.done(now))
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

    /// The pointer moved to `(x, y)`, in physical pixels. Returns whether to redraw.
    pub fn pointer_at(&mut self, x: f64, y: f64) -> bool {
        let hovered = self
            .hits
            .iter()
            .find(|h| {
                let r = h.rect;
                x >= f64::from(r.x)
                    && x < f64::from(r.x + r.w)
                    && y >= f64::from(r.y)
                    && y < f64::from(r.y + r.h)
            })
            .map(|h| h.workspace);
        self.set_hovered(hovered)
    }

    pub fn pointer_left(&mut self) -> bool {
        self.pressed = None;
        self.set_hovered(None)
    }

    fn set_hovered(&mut self, hovered: Option<u64>) -> bool {
        if hovered == self.hovered {
            return false;
        }
        let now = Instant::now();
        if let Some(old) = self.hovered {
            self.fade(old, 0., now);
        }
        if let Some(new) = hovered {
            self.fade(new, 1., now);
        }
        self.hovered = hovered;
        true
    }

    fn fade(&mut self, id: u64, to: f32, now: Instant) {
        let from = self.fades.get(&id).map_or(0., |f| f.value(now));
        let ms = if to > from {
            HOVER_FADE_IN_MS
        } else {
            HOVER_FADE_OUT_MS
        };
        self.fades.insert(
            id,
            Fade {
                from,
                to,
                start: now,
                duration: Duration::from_millis(ms),
            },
        );
    }

    /// The primary button went down. Returns whether to redraw.
    pub fn press(&mut self) -> bool {
        self.pressed = self.hovered;
        self.pressed.is_some()
    }

    /// The primary button came up. Returns the workspace to switch to, if it was clicked.
    pub fn release(&mut self) -> (bool, Option<u64>) {
        let pressed = self.pressed.take();
        let clicked = pressed.filter(|p| self.hovered == Some(*p));
        (pressed.is_some(), clicked)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn model() -> Model {
        let ws = |id, idx, active| Workspace {
            id,
            idx,
            output: Some("Virtual-1".into()),
            is_active: active,
            is_focused: active,
        };
        Model {
            date: "Tue 8 Dec".into(),
            time: "13:41".into(),
            workspaces: vec![ws(1, 1, true), ws(2, 2, false), ws(3, 3, false)],
            network: Network::Wifi,
            sound: Some(Sound {
                volume: 0.6,
                muted: false,
            }),
            battery: Some(Battery {
                percent: 100.,
                charging: false,
            }),
            appearance: Appearance::default(),
        }
    }

    fn measure(scale: f64) -> impl FnMut(&Piece) -> Size {
        move |piece| {
            let painted = piece.paint(scale).unwrap();
            Size {
                width: painted.image.width(),
                height: painted.image.height(),
                digits: painted.digits,
            }
        }
    }

    #[test]
    fn layout_matches_the_prototype_order() {
        let (placed, hits) = layout(&model(), Some("Virtual-1"), 1., 1920, measure(1.), |_| 0.);
        let icons: Vec<Icon> = placed
            .iter()
            .filter_map(|p| match p.piece {
                Piece::Icon { icon, .. } => Some(icon),
                _ => None,
            })
            .collect();
        // Placed right to left.
        assert_eq!(
            icons,
            [Icon::Bell, Icon::Battery, Icon::Volume2, Icon::Wifi]
        );
        assert_eq!(hits.len(), 3);

        // The first dot is the pill, 18 px from the left edge.
        let first = placed
            .iter()
            .find(|p| matches!(p.piece, Piece::Dot { .. }))
            .unwrap();
        assert_eq!((first.x, first.y), (18, 11));
        assert!(matches!(first.piece, Piece::Dot { width, .. } if width == PILL_WIDTH));

        // The bell's box is 18 px from the right edge.
        let bell = placed
            .iter()
            .find(|p| {
                matches!(
                    p.piece,
                    Piece::Icon {
                        icon: Icon::Bell,
                        ..
                    }
                )
            })
            .unwrap();
        assert_eq!(bell.x + 16, 1920 - 18);
        assert_eq!(bell.y, 7);
    }

    #[test]
    fn clock_is_centered() {
        let mut size_of = measure(1.);
        let (placed, _) = layout(&model(), None, 1., 1920, &mut size_of, |_| 0.);
        let texts: Vec<&Placed> = placed
            .iter()
            .filter(|p| matches!(p.piece, Piece::Text { size, .. } if size == CLOCK_FONT_SIZE))
            .collect();
        let (date, time) = (texts[0], texts[1]);
        let right = time.x + size_of(&time.piece).width;
        assert!((date.x + right - 1920).abs() <= 1, "{} .. {right}", date.x);
        assert_eq!(date.y, time.y);
    }

    #[test]
    fn only_the_battery_hides() {
        let mut m = model();
        m.network = Network::Disconnected;
        m.battery = None;
        m.sound = None;
        let (placed, _) = layout(&m, None, 1., 1920, measure(1.), |_| 0.);
        let icons = placed
            .iter()
            .filter(|p| matches!(p.piece, Piece::Icon { .. }))
            .count();
        assert_eq!(icons, 3, "network, sound and the bell");
        assert!(
            !placed
                .iter()
                .any(|p| matches!(&p.piece, Piece::Text { text, .. } if text.ends_with('%')))
        );
    }

    #[test]
    fn only_this_outputs_workspaces() {
        let mut m = model();
        m.workspaces[2].output = Some("HDMI-A-1".into());
        let (_, hits) = layout(&m, Some("Virtual-1"), 1., 1920, measure(1.), |_| 0.);
        assert_eq!(hits.len(), 2);
    }

    #[test]
    fn hover_glow_sits_under_the_dot() {
        let (placed, _) = layout(&model(), None, 1., 1920, measure(1.), |id| {
            if id == 2 { 1. } else { 0. }
        });
        let glow = placed
            .iter()
            .position(|p| matches!(p.piece, Piece::Glow { .. }))
            .unwrap();
        assert!(matches!(placed[glow + 1].piece, Piece::Dot { .. }));
        assert_eq!(placed[glow].x + paint::glow_margin(1.), placed[glow + 1].x);
    }

    #[test]
    fn click_needs_press_and_release_on_the_same_dot() {
        let mut view = BarView::default();
        let (_, hits) = layout(&model(), None, 1., 1920, measure(1.), |_| 0.);
        view.hits = hits.clone();
        let center = |h: &DotHit| (f64::from(h.rect.x + h.rect.w / 2), 15.);

        let (x, y) = center(&hits[1]);
        assert!(view.pointer_at(x, y));
        assert!(view.press());
        assert_eq!(view.release(), (true, Some(2)));

        assert!(view.press());
        let (x, y) = center(&hits[2]);
        view.pointer_at(x, y);
        assert_eq!(view.release(), (true, None));
    }

    #[test]
    fn diff_finds_changes() {
        let a = Drawn {
            key: "a".into(),
            rect: Rect {
                x: 0,
                y: 0,
                w: 1,
                h: 1,
            },
            alpha: 1.,
        };
        let b = Drawn {
            key: "b".into(),
            rect: Rect {
                x: 5,
                y: 0,
                w: 1,
                h: 1,
            },
            alpha: 1.,
        };
        assert!(diff(&[a.clone()], &[a.clone()]).is_empty());
        assert_eq!(diff(&[a.clone()], &[b.clone()]).len(), 2);
    }
}
