//! The control center: separate pieces of clear glass under the bar's toggle icon. What it has, and
//! in which order, is chosen in Settings: Wi-Fi, Dark mode, Night light, the brightness (on a machine
//! whose screen has a backlight), the volume, and the battery, next to a button for Settings.

use std::time::{Duration, Instant};

use crate::bar::menu::{Action, MenuKind, time_left};
use crate::bar::popup::PopupView;
use crate::bar::slider::{self, Slider};
use crate::bar::system::{Battery, Network};
use crate::bar::view::{Model, battery_icon, sound_icon};
use porcelain_ui::canvas::{Canvas, Hit, Hover, Piece, Placed, Size, put};
use porcelain_ui::config::Control;
use porcelain_ui::motion::{GLIDE, LINEAR, REDUCED_MS, Tween};
use porcelain_ui::paint::{Icon, TextStyle, px};
use porcelain_ui::render::{Gpu, Rect, Target};
use porcelain_ui::theme::*;

/// The pieces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Network,
    DarkMode,
    NightLight,
    Brightness,
    Sound,
    Footer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Spot {
    Wifi,
    DarkMode,
    NightLight,
    Mute,
    Settings,
    Brightness,
    Volume,
}

/// How long a clicked tile waits for the change to happen before showing the real state.
const PENDING: Duration = Duration::from_secs(5); // not a design value: a timeout

/// A tile's button, on or off.
#[derive(Default)]
struct Toggle {
    /// Its color, 0 off to 1 on.
    color: Option<Tween>,
    /// Clicked to this state; shown until the model agrees (or doesn't in time).
    pending: Option<(bool, Instant)>,
}

impl Toggle {
    /// Whether it shows as on, and how far its color is, for the model's state.
    fn shown(&mut self, on: bool, reduce_motion: bool, now: Instant) -> (bool, f32) {
        if let Some((pending, since)) = self.pending
            && (pending == on || now.duration_since(since) > PENDING)
        {
            self.pending = None;
        }
        let on = self.pending.map_or(on, |(p, _)| p);
        let target = if on { 1. } else { 0. };
        let color = self.color.get_or_insert_with(|| Tween::at(target));
        if color.target() != target {
            if reduce_motion {
                color.set(target, REDUCED_MS, LINEAR, now);
            } else {
                color.set(target, CONTROL_BUTTON_FADE_MS, GLIDE, now);
            }
        }
        (on, color.value(now).clamp(0., 1.) as f32)
    }

    /// Clicked: shows the other state at once. Returns it.
    fn flip(&mut self) -> bool {
        let on = self.color.as_ref().is_some_and(|c| c.target() == 1.);
        self.pending = Some((!on, Instant::now()));
        !on
    }

    fn moving(&self, now: Instant) -> bool {
        self.color.as_ref().is_some_and(|c| !c.done(now))
    }
}

/// What a tile shows.
#[derive(Debug, Clone, PartialEq)]
struct Tile {
    icon: Icon,
    name: &'static str,
    status: String,
    on: bool,
    /// What clicking it does; `None` for the Ethernet tile, which only shows the state.
    target: Option<Spot>,
}

fn network_tile(model: &Model, pending: Option<bool>) -> Tile {
    let details = model.network_details.as_ref();
    let wifi = details.map_or(model.network != Network::Ethernet, |d| d.wifi_device);
    if !wifi {
        let on = details.map_or(model.network == Network::Ethernet, |d| d.ethernet_connected);
        return Tile {
            icon: Icon::Ethernet,
            name: "Ethernet",
            status: if on { "Connected" } else { "Offline" }.into(),
            on,
            target: None,
        };
    }
    let enabled = details.map_or(model.network == Network::Wifi, |d| d.wifi_enabled);
    let on = pending.unwrap_or(enabled);
    let connected = details.and_then(|d| d.networks.iter().find(|n| n.connected));
    let status = match connected {
        _ if !on => "Off".into(),
        Some(network) if enabled => network.ssid.clone(),
        None if model.network == Network::Wifi && enabled => "Connected".into(),
        _ => "On".into(),
    };
    Tile {
        icon: if on { Icon::Wifi } else { Icon::WifiOff },
        name: "Wi-Fi",
        status,
        on,
        target: Some(Spot::Wifi),
    }
}

fn switch_tile(icon: Icon, name: &'static str, on: bool, target: Spot) -> Tile {
    Tile {
        icon,
        name,
        status: if on { "On" } else { "Off" }.into(),
        on,
        target: Some(target),
    }
}

/// The battery, if it's to be shown.
fn battery(model: &Model) -> Option<Battery> {
    let shown = model.controls.contains(&Control::Battery);
    model.battery.filter(|_| shown)
}

/// "42%, about 2 h 10 min left".
fn battery_text(model: &Model) -> Option<String> {
    let battery = battery(model)?;
    let left = time_left(battery);
    let mut chars = left.chars();
    let first = chars.next()?.to_lowercase();
    Some(format!(
        "{:.0}%, {first}{}",
        battery.percent,
        chars.as_str()
    ))
}

/// Each piece's place, in logical pixels. Two tiles that follow each other share a line, and one that
/// is left over has its own.
fn pieces(model: &Model) -> Vec<(Part, Rect)> {
    let half = (CONTROL_WIDTH - CONTROL_GAP) / 2.;
    let rect = |x: f64, y: f64, w: f64, h: f64| Rect {
        x: x as i32,
        y: y as i32,
        w: w as i32,
        h: h as i32,
    };
    let parts = model.controls.iter().filter_map(|control| match control {
        Control::Network => Some(Part::Network),
        Control::DarkMode => Some(Part::DarkMode),
        Control::NightLight => Some(Part::NightLight),
        Control::Brightness => model.brightness.map(|_| Part::Brightness),
        Control::Volume => model.sound.map(|_| Part::Sound),
        Control::Battery => None,
    });
    let mut parts = parts.chain([Part::Footer]).peekable();
    let is_tile = |part: &Part| matches!(part, Part::Network | Part::DarkMode | Part::NightLight);
    let mut pieces = Vec::new();
    let mut y = 0.;
    while let Some(part) = parts.next() {
        let height = match part {
            Part::Network | Part::DarkMode | Part::NightLight => CONTROL_TILE_HEIGHT,
            Part::Brightness | Part::Sound => CONTROL_SLIDER_HEIGHT,
            Part::Footer => CONTROL_FOOTER_HEIGHT,
        };
        match parts.next_if(|next| is_tile(&part) && is_tile(next)) {
            Some(second) => {
                pieces.push((part, rect(0., y, half, height)));
                pieces.push((second, rect(half + CONTROL_GAP, y, half, height)));
            }
            None => pieces.push((part, rect(0., y, CONTROL_WIDTH, height))),
        }
        y += height + CONTROL_GAP;
    }
    pieces
}

/// The open control center.
#[derive(Default)]
pub struct ControlView {
    canvas: Canvas,
    hover: Hover<Spot>,
    hits: Vec<Hit<Spot>>,
    wifi: Toggle,
    dark_mode: Toggle,
    night_light: Toggle,
    brightness: Slider,
    volume: Slider,
    reduce_motion: bool,
}

/// The control center laid out, in physical pixels.
struct Layout {
    placed: Vec<Placed>,
    hits: Vec<Hit<Spot>>,
    brightness: Option<slider::Place>,
    volume: Option<slider::Place>,
}

/// One frame's animated values.
struct Motion {
    wifi: f32,
    dark_mode: f32,
    night_light: f32,
    brightness: f64,
    volume: f64,
}

impl ControlView {
    fn motion(&mut self, model: &Model, now: Instant) -> Motion {
        let reduce = model.appearance.reduce_motion;
        self.reduce_motion = reduce;
        let network = network_tile(model, None);
        let (_, wifi) = self.wifi.shown(network.on, reduce, now);
        let (_, dark_mode) = self
            .dark_mode
            .shown(model.appearance.dark_mode, reduce, now);
        let (_, night_light) = self.night_light.shown(model.night_light, reduce, now);
        let volume = model.sound.map_or(0., |s| s.volume);
        Motion {
            wifi,
            dark_mode,
            night_light,
            brightness: self
                .brightness
                .shown(model.brightness.unwrap_or(0.), reduce, now),
            volume: self.volume.shown(volume, reduce, now),
        }
    }

    fn moving(&self, now: Instant) -> bool {
        self.wifi.moving(now)
            || self.dark_mode.moving(now)
            || self.night_light.moving(now)
            || self.brightness.moving(now)
            || self.volume.moving(now)
    }

    fn layout(
        &self,
        model: &Model,
        motion: &Motion,
        scale: f64,
        mut size_of: impl FnMut(&Piece) -> Size,
        glow: impl Fn(Spot) -> f32,
    ) -> Layout {
        let palette = &model.look.palette;
        let p = |v: f64| px(v, scale);
        let mut laid = Layout {
            placed: Vec::new(),
            hits: Vec::new(),
            brightness: None,
            volume: None,
        };
        for (part, rect) in pieces(model) {
            let (x, y) = (p(rect.x.into()), p(rect.y.into()));
            let (w, h) = (
                p((rect.x + rect.w).into()) - x,
                p((rect.y + rect.h).into()) - y,
            );
            let area = Rect { x, y, w, h };
            let (width, height) = (f64::from(w) / scale, f64::from(h) / scale);
            laid.placed.push(Placed {
                piece: Piece::Shape {
                    width,
                    height,
                    radius: CONTROL_RADIUS,
                    color: model.look.clear,
                    shadow: false,
                },
                x,
                y,
                alpha: 1.,
            });
            laid.placed.push(Placed {
                piece: Piece::edge(width, height, CONTROL_RADIUS, palette),
                x,
                y,
                alpha: 1.,
            });
            let ends = (x + p(CONTROL_INSET), x + w - p(CONTROL_INSET));
            match part {
                Part::Network | Part::DarkMode | Part::NightLight => {
                    let pending = |toggle: &Toggle| toggle.pending.map(|(on, _)| on);
                    let (tile, on) = match part {
                        Part::Network => (network_tile(model, pending(&self.wifi)), motion.wifi),
                        Part::NightLight => {
                            let on = pending(&self.night_light).unwrap_or(model.night_light);
                            let tile =
                                switch_tile(Icon::Sunset, "Night light", on, Spot::NightLight);
                            (tile, motion.night_light)
                        }
                        _ => {
                            let on = pending(&self.dark_mode);
                            let on = on.unwrap_or(model.appearance.dark_mode);
                            let tile = switch_tile(Icon::Moon, "Dark mode", on, Spot::DarkMode);
                            (tile, motion.dark_mode)
                        }
                    };
                    let strength = tile.target.map_or(0., &glow);
                    draw_tile(
                        &mut laid.placed,
                        &mut size_of,
                        palette,
                        scale,
                        area,
                        &tile,
                        on,
                        strength,
                    );
                    laid.hits
                        .extend(tile.target.map(|target| Hit { target, rect: area }));
                }
                Part::Brightness => {
                    let place = slider::draw(
                        &mut laid.placed,
                        &mut size_of,
                        palette,
                        scale,
                        ends,
                        (y, h),
                        Icon::Sun,
                        motion.brightness,
                        0.,
                    );
                    laid.brightness = Some(place);
                    laid.hits.push(Hit {
                        target: Spot::Brightness,
                        rect: place.line,
                    });
                }
                Part::Sound => {
                    let place = slider::draw(
                        &mut laid.placed,
                        &mut size_of,
                        palette,
                        scale,
                        ends,
                        (y, h),
                        sound_icon(model.sound),
                        motion.volume,
                        glow(Spot::Mute),
                    );
                    laid.volume = Some(place);
                    laid.hits.push(Hit {
                        target: Spot::Mute,
                        rect: place.icon,
                    });
                    laid.hits.push(Hit {
                        target: Spot::Volume,
                        rect: place.line,
                    });
                }
                Part::Footer => {
                    let icon_px = p(ICON_SIZE);
                    let icon_y = y + (h - icon_px) / 2;
                    let mut left = ends.0;
                    let text = battery_text(model);
                    if let Some(battery) = battery(model) {
                        let (icon, fill) = battery_icon(battery);
                        let piece = Piece::Icon {
                            icon,
                            color: palette.text,
                            fill,
                        };
                        put(&mut laid.placed, piece, left, icon_y, palette, 0., scale);
                        left += icon_px + p(CONTROL_ITEM_GAP);
                    }
                    // Without a battery the whole piece is the Settings button, so it says so.
                    let settings = glow(Spot::Settings);
                    let (text, strength) = match text {
                        Some(text) => (text, 0.),
                        None => ("Settings".into(), settings),
                    };
                    let piece = Piece::text(text, LABEL_FONT_SIZE, palette.secondary_text);
                    let text_y = size_of(&piece).centered(y, h);
                    put(
                        &mut laid.placed,
                        piece,
                        left,
                        text_y,
                        palette,
                        strength,
                        scale,
                    );
                    let icon = Piece::Icon {
                        icon: Icon::Settings,
                        color: palette.text,
                        fill: None,
                    };
                    let icon_x = ends.1 - icon_px;
                    put(
                        &mut laid.placed,
                        icon,
                        icon_x,
                        icon_y,
                        palette,
                        settings,
                        scale,
                    );
                    let rect = if battery(model).is_some() {
                        let from = icon_x - p(CONTROL_ITEM_GAP);
                        Rect {
                            x: from,
                            w: x + w - from,
                            ..area
                        }
                    } else {
                        area
                    };
                    laid.hits.push(Hit {
                        target: Spot::Settings,
                        rect,
                    });
                }
            }
        }
        laid
    }
}

/// A tile: a round button with an icon, the name and the state next to it.
#[allow(clippy::too_many_arguments)]
fn draw_tile(
    placed: &mut Vec<Placed>,
    size_of: &mut impl FnMut(&Piece) -> Size,
    palette: &Palette,
    scale: f64,
    area: Rect,
    tile: &Tile,
    on: f32,
    glow: f32,
) {
    let p = |v: f64| px(v, scale);
    let size = p(CONTROL_BUTTON);
    let (x, y) = (
        area.x + p(CONTROL_TILE_PADDING),
        area.y + (area.h - size) / 2,
    );
    let icon_px = p(ICON_SIZE);
    let (icon_x, icon_y) = (x + (size - icon_px) / 2, y + (size - icon_px) / 2);
    // The off and the on button crossfade.
    for (color, ink, alpha) in [
        (palette.well, palette.text, 1. - on),
        (palette.accent, palette.on_accent, on),
    ] {
        if alpha <= 0. {
            continue;
        }
        placed.push(Placed {
            piece: Piece::Shape {
                width: CONTROL_BUTTON,
                height: CONTROL_BUTTON,
                radius: CONTROL_BUTTON / 2.,
                color,
                shadow: false,
            },
            x,
            y,
            alpha,
        });
        let first = placed.len();
        let icon = Piece::Icon {
            icon: tile.icon,
            color: ink,
            fill: None,
        };
        put(placed, icon, icon_x, icon_y, palette, glow, scale);
        for piece in &mut placed[first..] {
            piece.alpha *= alpha;
        }
    }

    let text_x = x + size + p(CONTROL_BUTTON_GAP);
    let max_width = f64::from(area.x + area.w - text_x) / scale - GRID;
    let text = |text: &str, size: f64, color: Color| Piece::Text {
        text: text.into(),
        size,
        color,
        style: TextStyle {
            max_width: Some(max_width),
            ..TextStyle::default()
        },
    };
    let half = CONTROL_LINE_SPACING / 2.;
    for (piece, offset, strength) in [
        (text(tile.name, MENU_FONT_SIZE, palette.text), -half, glow),
        (
            text(&tile.status, LABEL_FONT_SIZE, palette.secondary_text),
            half,
            0.,
        ),
    ] {
        let y = size_of(&piece).centered(area.y, area.h) + (offset * scale).round() as i32;
        put(placed, piece, text_x, y, palette, strength, scale);
    }
}

impl PopupView for ControlView {
    fn kind(&self) -> MenuKind {
        MenuKind::Control
    }

    fn size(&self, model: &Model) -> (u32, u32) {
        let height = pieces(model).iter().map(|(_, r)| r.y + r.h).max();
        (CONTROL_WIDTH as u32, height.unwrap_or(0) as u32)
    }

    fn glass(&self, model: &Model) -> Option<(Vec<Rect>, f64)> {
        let rects = pieces(model).into_iter().map(|(_, r)| r).collect();
        Some((rects, CONTROL_RADIUS))
    }

    fn render(
        &mut self,
        gpu: &Gpu,
        target: &Target,
        model: &Model,
        scale: f64,
        before_present: &mut dyn FnMut(bool),
    ) -> anyhow::Result<()> {
        self.canvas.begin(gpu, target, scale)?;
        let now = Instant::now();
        self.hover.prune(now);
        let motion = self.motion(model, now);
        let animating = self.hover.animating(now) || self.moving(now);
        let mut canvas = std::mem::take(&mut self.canvas);
        let laid = self.layout(
            model,
            &motion,
            scale,
            |piece| canvas.size_of(gpu, piece),
            |hit| self.hover.strength(hit, now),
        );
        self.canvas = canvas;
        self.hits = laid.hits;
        self.brightness.place = laid.brightness;
        self.volume.place = laid.volume;
        self.canvas.present(
            gpu,
            target,
            [0.; 4],
            &laid.placed,
            None,
            animating,
            before_present,
        )
    }

    fn invalidate(&mut self) {
        self.canvas.invalidate();
    }

    fn release_textures(&mut self, gpu: &Gpu) {
        self.canvas.release_textures(gpu);
    }

    fn pointer_at(&mut self, x: f64, y: f64) -> (bool, Option<Action>) {
        if let Some(value) = self.volume.drag(x) {
            return (true, Some(Action::SetVolume(value)));
        }
        if let Some(value) = self.brightness.drag(x) {
            return (true, Some(Action::SetBrightness(value)));
        }
        let hit =
            Hit::find(&self.hits, x, y).filter(|h| !matches!(h, Spot::Volume | Spot::Brightness));
        (self.hover.set(hit), None)
    }

    fn pointer_left(&mut self) -> bool {
        self.hover.left()
    }

    fn press(&mut self, x: f64, y: f64) -> (bool, Option<Action>) {
        match Hit::find(&self.hits, x, y) {
            Some(Spot::Volume) => {
                let value = self.volume.press(x, self.reduce_motion);
                (true, value.map(Action::SetVolume))
            }
            Some(Spot::Brightness) => {
                let value = self.brightness.press(x, self.reduce_motion);
                (true, value.map(Action::SetBrightness))
            }
            _ => (self.hover.press().is_some(), None),
        }
    }

    fn release(&mut self) -> (bool, Option<Action>) {
        if self.volume.release() || self.brightness.release() {
            return (true, None);
        }
        let (redraw, clicked) = self.hover.release();
        match clicked {
            Some(Spot::Wifi) => (true, Some(Action::SetWifi(self.wifi.flip()))),
            Some(Spot::DarkMode) => (true, Some(Action::SetDarkMode(self.dark_mode.flip()))),
            Some(Spot::NightLight) => {
                let on = self.night_light.flip();
                (true, Some(Action::SetNightLight(on)))
            }
            Some(Spot::Mute) => (redraw, Some(Action::ToggleMute)),
            Some(Spot::Settings) => (redraw, Some(Action::OpenSettings)),
            Some(Spot::Volume | Spot::Brightness) | None => (redraw, None),
        }
    }
}

/// The control center's pieces for `--preview`, laid out at `scale`, and its height in physical
/// pixels.
#[cfg(feature = "preview")]
pub fn preview(
    model: &Model,
    scale: f64,
    size_of: impl FnMut(&Piece) -> Size,
    hovered: bool,
) -> (Vec<Placed>, i32) {
    let mut view = ControlView::default();
    let motion = view.motion(model, Instant::now());
    let glow = |t| if hovered && t == Spot::Wifi { 1. } else { 0. };
    let laid = view.layout(model, &motion, scale, size_of, glow);
    (laid.placed, px(f64::from(view.size(model).1), scale))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bar::sound::Sound;
    use crate::bar::system::{NetworkDetails, WifiNetwork};
    use porcelain_ui::config::ControlCenter;

    fn model() -> Model {
        Model {
            network: Network::Wifi,
            network_details: Some(NetworkDetails {
                wifi_device: true,
                wifi_enabled: true,
                networks: vec![WifiNetwork {
                    ssid: "Home".into(),
                    strength: 80,
                    secured: true,
                    connected: true,
                    known: true,
                }],
                ethernet_device: true,
                ethernet_connected: false,
            }),
            sound: Some(Sound {
                volume: 0.55,
                muted: false,
            }),
            brightness: Some(0.8),
            battery: Some(Battery {
                percent: 42.,
                charging: false,
                full: false,
                seconds_left: Some(7800),
            }),
            controls: ControlCenter::default().controls(),
            ..Model::default()
        }
    }

    fn laid(view: &mut ControlView, model: &Model, scale: f64) -> Layout {
        let motion = view.motion(model, Instant::now());
        let size_of = |piece: &Piece| {
            let painted = piece.paint(scale).unwrap();
            Size {
                width: painted.image.width(),
                height: painted.image.height(),
                digits: painted.digits,
            }
        };
        let laid = view.layout(model, &motion, scale, size_of, |_| 0.);
        view.hits = laid.hits.clone();
        view.brightness.place = laid.brightness;
        view.volume.place = laid.volume;
        laid
    }

    fn click(view: &mut ControlView, target: Spot) -> Option<Action> {
        let r = view.hits.iter().find(|h| h.target == target).unwrap().rect;
        let (x, y) = (f64::from(r.x + r.w / 2), f64::from(r.y + r.h / 2));
        view.pointer_at(x, y);
        let pressed = view.press(x, y).1;
        view.release().1.or(pressed)
    }

    #[test]
    fn matches_the_mockup() {
        let view = ControlView::default();
        // 60 + 12 + 48 + 12 + 48 + 12 + 36
        assert_eq!(view.size(&model()), (288, 228));
        let (rects, radius) = view.glass(&model()).unwrap();
        assert_eq!((rects.len(), radius), (5, 16.));
        assert_eq!((rects[0].w, rects[1].x, rects[1].w), (138, 150, 138));
    }

    #[test]
    fn it_has_what_was_chosen_in_that_order() {
        let mut m = model();
        m.controls = vec![
            Control::Volume,
            Control::NightLight,
            Control::DarkMode,
            Control::Network,
        ];
        let mut view = ControlView::default();
        // Two tiles share a line, and the third has its own. 48 + 60 + 60 + 36, and 3 gaps.
        assert_eq!(view.size(&m), (288, 240));
        let (rects, _) = view.glass(&m).unwrap();
        assert_eq!((rects[1].y, rects[2].y, rects[3].y), (60, 60, 132));
        assert_eq!((rects[1].w, rects[3].w), (138, 288));
        let laid = laid(&mut view, &m, 1.);
        let battery =
            |p: &Placed| matches!(&p.piece, Piece::Text { text, .. } if text.contains("left"));
        assert!(!laid.placed.iter().any(battery));
        assert_eq!(
            click(&mut view, Spot::NightLight),
            Some(Action::SetNightLight(true))
        );
        m.controls.clear();
        assert_eq!(view.size(&m), (288, 36));
    }

    #[test]
    fn a_desktop_pc_has_no_brightness_and_no_battery() {
        let mut m = model();
        m.brightness = None;
        m.battery = None;
        m.network_details = Some(NetworkDetails {
            ethernet_device: true,
            ethernet_connected: true,
            ..NetworkDetails::default()
        });
        let mut view = ControlView::default();
        assert_eq!(view.size(&m), (288, 168));
        let laid = laid(&mut view, &m, 1.);
        let texts: Vec<&str> = laid
            .placed
            .iter()
            .filter_map(|p| match &p.piece {
                Piece::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            texts,
            [
                "Ethernet",
                "Connected",
                "Dark mode",
                "Off",
                "55%",
                "Settings"
            ]
        );
        // A cable can't be switched off here.
        assert!(laid.hits.iter().all(|h| h.target != Spot::Wifi));
        assert_eq!(click(&mut view, Spot::Settings), Some(Action::OpenSettings));
    }

    #[test]
    fn tiles_show_a_click_at_once() {
        let mut m = model();
        let mut view = ControlView::default();
        laid(&mut view, &m, 1.);
        assert_eq!(click(&mut view, Spot::Wifi), Some(Action::SetWifi(false)));
        assert_eq!(
            click(&mut view, Spot::DarkMode),
            Some(Action::SetDarkMode(true))
        );
        assert_eq!(network_tile(&m, Some(false)).status, "Off");
        // The model still says on: the button fades to off anyway.
        let now = Instant::now();
        view.motion(&m, now);
        let end = view.motion(&m, now + Duration::from_millis(CONTROL_BUTTON_FADE_MS));
        assert_eq!((end.wifi, end.dark_mode), (0., 1.));
        // Dark mode happens, the Wi-Fi never agrees: that tile shows the truth again.
        m.appearance.dark_mode = true;
        let later = now + PENDING + Duration::from_secs(1);
        view.motion(&m, later);
        let end = view.motion(&m, later + Duration::from_millis(CONTROL_BUTTON_FADE_MS));
        assert_eq!((end.wifi, end.dark_mode), (1., 1.));
        assert!(view.wifi.pending.is_none() && view.dark_mode.pending.is_none());
    }

    #[test]
    fn the_sliders_drag_past_their_ends() {
        let mut view = ControlView::default();
        for scale in [1., 1.25, 2.] {
            laid(&mut view, &model(), scale);
            let line = view.brightness.place.unwrap().line;
            let (x, y) = (f64::from(line.x), f64::from(line.y + line.h / 2));
            let end = f64::from(line.x + line.w);
            assert_eq!(view.press(x, y).1, Some(Action::SetBrightness(0.)));
            assert_eq!(
                view.pointer_at(end + 50., -9.).1,
                Some(Action::SetBrightness(1.))
            );
            assert_eq!(view.release().1, None);
            assert_eq!(view.pointer_at(end, y).1, None, "not dragging any more");
        }
        assert_eq!(click(&mut view, Spot::Mute), Some(Action::ToggleMute));
        assert!(
            matches!(click(&mut view, Spot::Volume), Some(Action::SetVolume(v)) if (v - 0.5).abs() < 0.01)
        );
    }

    #[test]
    fn everything_stays_inside_its_piece() {
        let mut m = model();
        if let Some(d) = &mut m.network_details {
            d.networks[0].ssid = "A very long network name indeed".into();
        }
        for scale in [1., 1.25, 2.] {
            let laid = laid(&mut ControlView::default(), &m, scale);
            for p in &laid.placed {
                if !matches!(p.piece, Piece::Text { .. } | Piece::Icon { .. }) {
                    continue;
                }
                let image = p.piece.paint(scale).unwrap().image;
                let inside = pieces(&m).iter().any(|(_, r)| {
                    p.x >= px(r.x.into(), scale)
                        && p.x + image.width() <= px((r.x + r.w).into(), scale)
                        && p.y >= px(r.y.into(), scale)
                        && p.y + image.height() <= px((r.y + r.h).into(), scale)
                });
                assert!(inside, "{:?} at {}, {} (scale {scale})", p.piece, p.x, p.y);
            }
        }
    }

    #[test]
    fn the_battery_reads_like_a_sentence() {
        assert_eq!(
            battery_text(&model()).unwrap(),
            "42%, about 2 h 10 min left"
        );
    }
}
