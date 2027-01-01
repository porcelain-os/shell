//! What one output's bar shows and where: layout, hover, and drawing it.

use std::rc::Rc;
use std::time::Instant;

use crate::bar::dots::{self, Dots};
use crate::bar::menu::MenuKind;
use crate::bar::sound::{Output, Sound};
use crate::bar::system::{Battery, Network, NetworkDetails};
use crate::notices::Notice;
use porcelain_ui::canvas::{Canvas, Hit, Hover, Piece, Placed, Size};
use porcelain_ui::config::Control;
use porcelain_ui::liquid::{self, Liquid};
use porcelain_ui::niri::Workspace;
use porcelain_ui::paint::{self, Icon, px};
use porcelain_ui::render::{Gpu, Rect, Target};
use porcelain_ui::theme::token::notice;
use porcelain_ui::theme::*;

/// Everything the bar and its menus show. Shared by the bars of all outputs.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Model {
    pub date: String,
    pub time: String,
    pub workspaces: Vec<Workspace>,
    /// Workspaces with windows.
    pub occupied: Vec<u64>,
    pub network: Network,
    /// The Wi-Fi list and such; read while the network menu is open (and kept after).
    pub network_details: Option<NetworkDetails>,
    pub sound: Option<Sound>,
    pub outputs: Vec<Output>,
    pub battery: Option<Battery>,
    /// The built-in screen's brightness, 0.0 to 1.0; read while the control center is open.
    pub brightness: Option<f64>,
    pub appearance: Appearance,
    /// What the control center has.
    pub controls: Vec<Control>,
    pub night_light: bool,
    /// The list behind the bell, the newest first, and whether nobody saw the newest yet.
    pub notices: Vec<Rc<Notice>>,
    pub news: bool,
    /// The colors drawn now (crossfading after an appearance change).
    pub look: Look,
}

impl Model {
    /// Whether the bar itself looks the same, whatever changed for its menus.
    pub fn same_bar(&self, other: &Model) -> bool {
        let bar = |model: &Model| Model {
            network_details: None,
            outputs: Vec::new(),
            battery: model.battery.map(|battery| Battery {
                seconds_left: None,
                ..battery
            }),
            brightness: None,
            controls: Vec::new(),
            night_light: false,
            notices: Vec::new(),
            ..model.clone()
        };
        bar(self) == bar(other)
    }
}

/// What can be clicked on the bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BarTarget {
    Workspace(u64),
    /// The faint pill that grows out of the last dot: a new desktop.
    NewDesktop,
    Menu(MenuKind),
}

/// The bar laid out, in physical pixels.
pub struct BarLayout {
    pub placed: Vec<Placed>,
    pub hits: Vec<Hit<BarTarget>>,
    /// Each status icon's box, where its menu hangs from.
    pub anchors: Vec<(MenuKind, Rect)>,
    /// The workspace dots, drawn as one liquid shape.
    pub liquid: Option<Liquid>,
    /// Where the pointer rests on the dots (x from, x to).
    pub dots_region: (i32, i32),
}

/// The workspaces that get a dot on `output`, in order, with whether each is active: those with
/// windows and the one you're on. Also the empty workspace niri keeps for a new desktop.
pub fn shown(model: &Model, output: Option<&str>) -> (Vec<(u64, bool)>, Option<u64>) {
    let here = model
        .workspaces
        .iter()
        .filter(|w| output.is_none() || w.output.as_deref() == output);
    let mut shown = Vec::new();
    let mut spare = None;
    for ws in here {
        if ws.is_active || model.occupied.contains(&ws.id) {
            shown.push((ws.id, ws.is_active));
        } else if spare.is_none() {
            spare = Some(ws.id);
        }
    }
    (shown, spare)
}

/// Lays out the bar.
///
/// `size_of` measures a piece at `scale`. `glow` gives a target's hover glow strength.
pub fn layout(
    model: &Model,
    scale: f64,
    width: i32,
    dots: &dots::Frame,
    mut size_of: impl FnMut(&Piece) -> Size,
    glow: impl Fn(BarTarget) -> f32,
) -> BarLayout {
    let palette = &model.look.palette;
    let height = px(f64::from(BAR_HEIGHT), scale);
    let pad = px(EDGE_PADDING, scale);
    let mut placed = Vec::new();
    let mut hits = Vec::new();
    let mut anchors = Vec::new();
    let middle = |h: i32| (height - h) / 2;
    let margin = paint::glow_margin(scale);
    let with_glow = |placed: &mut Vec<Placed>, piece: Piece, x: i32, y: i32, strength: f32| {
        if strength > 0. {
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
    };

    // Left: one dot per workspace in use; the active one is a pill. They're drawn as one
    // liquid shape; hover glows sit under them.
    let gap = px(DOT_GAP, scale);
    let at = |x: f64| pad + (x * scale).round() as i32;
    let dot_h = px(DOT_SIZE, scale);
    for &(id, x, rest) in &dots.dots {
        let target = BarTarget::Workspace(id);
        let strength = glow(target);
        if strength > 0. {
            let piece = Piece::Dot {
                width: rest,
                color: palette.text,
            };
            placed.push(Placed {
                piece: piece.glow(palette.glow),
                x: at(x) - margin,
                y: middle(dot_h) - margin,
                alpha: strength,
            });
        }
        // The click area spans the bar's height and half the gaps on each side.
        hits.push(Hit {
            target,
            rect: Rect {
                x: at(x) - gap / 2,
                y: 0,
                w: px(rest, scale) + gap,
                h: height,
            },
        });
    }
    if let Some((x, w)) = dots.bud {
        hits.push(Hit {
            target: BarTarget::NewDesktop,
            rect: Rect {
                x: at(x),
                y: 0,
                w: px(w, scale),
                h: height,
            },
        });
    }
    let reach = liquid::REACH * scale;
    let liquid = (!dots.pills.is_empty()).then(|| {
        let from = (pad as f64 - reach - 2. * scale).floor().max(0.) as i32;
        let to = dots
            .pills
            .iter()
            .map(|p| f64::from(pad) + (p.x + p.width) * scale)
            .fold(0., f64::max)
            + reach
            + 2. * scale;
        Liquid {
            rect: Rect {
                x: from,
                y: 0,
                w: (to.ceil() as i32 - from).max(1),
                h: height,
            },
            center_y: height as f32 / 2.,
            pills: dots
                .pills
                .iter()
                .map(|p| liquid::Pill {
                    x: (f64::from(pad) + p.x * scale) as f32,
                    width: (p.width * scale) as f32,
                    radius: (p.radius * scale) as f32,
                    alpha: p.alpha,
                    weight: p.weight,
                })
                .collect(),
            color: palette.text,
            reach: reach as f32,
            scale: scale as f32,
        }
    });
    let dots_region = (at(dots.region.0), at(dots.region.1));

    // Center: date and time.
    let date = Piece::text(&model.date, CLOCK_FONT_SIZE, palette.text);
    let time = Piece::text(&model.time, CLOCK_FONT_SIZE, palette.text);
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

    // Right, from the edge inwards: notifications, battery, sound, network. Each opens a menu.
    let icon_px = px(ICON_SIZE, scale);
    let icon_gap = px(ICON_GAP, scale);
    let mut right = width - pad;
    let mut status = |placed: &mut Vec<Placed>,
                      right: &mut i32,
                      kind: MenuKind,
                      icon: Icon,
                      fill: Option<f64>,
                      label: Option<Piece>| {
        let target = BarTarget::Menu(kind);
        let strength = glow(target);
        let hit_right = *right + icon_gap / 2;
        if let Some(label) = label {
            let s = size_of(&label);
            *right -= s.width;
            with_glow(placed, label, *right, text_y(s), strength);
            *right -= px(PERCENT_GAP, scale);
        }
        *right -= icon_px;
        let piece = Piece::Icon {
            icon,
            color: palette.text,
            fill,
        };
        let y = middle(icon_px);
        with_glow(placed, piece, *right, y, strength);
        anchors.push((
            kind,
            Rect {
                x: *right,
                y,
                w: hit_right - icon_gap / 2 - *right,
                h: icon_px,
            },
        ));
        hits.push(Hit {
            target,
            rect: Rect {
                x: *right - icon_gap / 2,
                y: 0,
                w: hit_right - (*right - icon_gap / 2),
                h: height,
            },
        });
        *right -= icon_gap;
    };

    status(
        &mut placed,
        &mut right,
        MenuKind::Notifications,
        Icon::Bell,
        None,
        None,
    );
    if model.news {
        // At the bell's shoulder, off its strokes.
        let dot = px(notice::DOT, scale);
        placed.push(Placed {
            piece: Piece::Shape {
                width: notice::DOT,
                height: notice::DOT,
                radius: notice::DOT / 2.,
                color: palette.accent,
                shadow: false,
            },
            x: width - pad - dot / 2,
            y: middle(icon_px) - dot / 4,
            alpha: 1.,
        });
    }

    status(
        &mut placed,
        &mut right,
        MenuKind::Control,
        Icon::ToggleRight,
        None,
        None,
    );

    if let Some(battery) = model.battery {
        let percent = Piece::text(
            format!("{:.0}%", battery.percent),
            PERCENT_FONT_SIZE,
            palette.secondary_text,
        );
        let (icon, fill) = battery_icon(battery);
        status(
            &mut placed,
            &mut right,
            MenuKind::Battery,
            icon,
            fill,
            Some(percent),
        );
    }

    // Sound is always shown: muted when there is no output device or no sound server.
    status(
        &mut placed,
        &mut right,
        MenuKind::Sound,
        sound_icon(model.sound),
        None,
        None,
    );

    // The network is always shown too.
    let network_icon = match model.network {
        Network::Disconnected => Icon::WifiOff,
        Network::Ethernet => Icon::Ethernet,
        Network::Wifi => Icon::Wifi,
    };
    status(
        &mut placed,
        &mut right,
        MenuKind::Network,
        network_icon,
        None,
        None,
    );

    BarLayout {
        placed,
        hits,
        anchors,
        liquid,
        dots_region,
    }
}

/// The battery icon, and how full it's drawn.
pub fn battery_icon(battery: Battery) -> (Icon, Option<f64>) {
    if battery.charging {
        (Icon::BatteryCharging, None)
    } else {
        (Icon::Battery, Some(battery.percent / 100.))
    }
}

/// The speaker icon for a volume.
pub fn sound_icon(sound: Option<Sound>) -> Icon {
    match sound {
        None => Icon::VolumeX,
        Some(sound) if sound.muted => Icon::VolumeX,
        Some(sound) if sound.volume < 0.005 => Icon::Volume,
        Some(sound) if sound.volume < 0.5 => Icon::Volume1,
        Some(_) => Icon::Volume2,
    }
}

/// One output's bar: its textures, hover state and last frame.
#[derive(Default)]
pub struct BarView {
    canvas: Canvas,
    hits: Vec<Hit<BarTarget>>,
    anchors: Vec<(MenuKind, Rect)>,
    hover: Hover<BarTarget>,
    /// The menu open from this bar; its icon keeps glowing.
    pub open: Option<MenuKind>,
    dots: Dots,
    dots_region: (i32, i32),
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
        self.canvas.begin(gpu, target, scale)?;
        let now = Instant::now();
        self.hover.prune(now);
        let (visible, spare) = shown(model, output);
        self.dots
            .sync(&visible, spare, model.appearance.reduce_motion, now);
        let dots = self.dots.frame(now);
        let animating = self.hover.animating(now) || self.dots.animating(now);
        let (hover, open) = (&self.hover, self.open);
        let glow = |t: BarTarget| {
            let strength = hover.strength(t, now);
            if open.is_some_and(|kind| t == BarTarget::Menu(kind)) {
                strength.max(1.)
            } else {
                strength
            }
        };
        let canvas = &mut self.canvas;
        let laid = layout(
            model,
            scale,
            target.width,
            &dots,
            |piece| canvas.size_of(gpu, piece),
            glow,
        );
        self.hits = laid.hits;
        self.anchors = laid.anchors;
        self.dots_region = laid.dots_region;
        let background = model.look.background.premultiplied();
        self.canvas.present(
            gpu,
            target,
            background,
            &laid.placed,
            laid.liquid.as_ref(),
            animating,
            before_present,
        )
    }

    /// Forgets the last frame, so the next one is drawn in full.
    pub fn invalidate(&mut self) {
        self.canvas.invalidate();
    }

    pub fn release_textures(&mut self, gpu: &Gpu) {
        self.canvas.release_textures(gpu);
    }

    /// Where a menu hangs from: its icon's box, in physical pixels.
    pub fn anchor(&self, kind: MenuKind) -> Option<Rect> {
        self.anchors
            .iter()
            .find(|(k, _)| *k == kind)
            .map(|(_, rect)| *rect)
    }

    /// What is at `(x, y)`, in physical pixels.
    pub fn target_at(&self, x: f64, y: f64) -> Option<BarTarget> {
        Hit::find(&self.hits, x, y)
    }

    /// The pointer moved to `(x, y)`, in physical pixels. Returns whether to redraw.
    pub fn pointer_at(&mut self, x: f64, y: f64) -> bool {
        let target = self.target_at(x, y);
        let (from, to) = self.dots_region;
        let on_dots = x >= f64::from(from) && x < f64::from(to);
        let dots = self.dots.set_hovered(on_dots, Instant::now());
        self.hover.set(target) | dots
    }

    pub fn pointer_left(&mut self) -> bool {
        let dots = self.dots.set_hovered(false, Instant::now());
        self.hover.left() | dots
    }

    /// The primary button went down. Returns the target under it. Menus open right away (on
    /// the press, like a Mac's menu bar); call [`BarView::cancel_press`] then.
    pub fn press(&mut self) -> Option<BarTarget> {
        self.hover.press()
    }

    pub fn cancel_press(&mut self) {
        self.hover.cancel_press();
    }

    /// The primary button came up. Returns whether to redraw, and the workspace to switch to
    /// if a dot was clicked.
    pub fn release(&mut self) -> (bool, Option<u64>) {
        let (redraw, clicked) = self.hover.release();
        let workspace = match clicked {
            Some(BarTarget::Workspace(id)) => Some(id),
            Some(BarTarget::NewDesktop) => self.dots.open_bud(Instant::now()),
            _ => None,
        };
        (redraw, workspace)
    }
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
            // 3 is the empty workspace niri keeps: it has no dot.
            occupied: vec![1, 2],
            network: Network::Wifi,
            sound: Some(Sound {
                volume: 0.6,
                muted: false,
            }),
            battery: Some(Battery {
                percent: 100.,
                charging: false,
                full: false,
                seconds_left: None,
            }),
            ..Model::default()
        }
    }

    fn frame(m: &Model, output: Option<&str>) -> dots::Frame {
        let now = Instant::now();
        let mut d = Dots::default();
        let (visible, spare) = shown(m, output);
        d.sync(&visible, spare, false, now);
        d.frame(now)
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
    fn only_what_the_bar_shows_redraws_it() {
        let before = model();
        let battery = |change: fn(&mut Battery)| {
            let mut model = model();
            change(model.battery.as_mut().unwrap());
            model
        };
        assert!(battery(|b| b.seconds_left = Some(7200)).same_bar(&before));
        assert!(!battery(|b| b.percent = 99.).same_bar(&before));
        assert!(!battery(|b| b.charging = true).same_bar(&before));
        let mut list = model();
        list.network_details = Some(NetworkDetails::default());
        list.brightness = Some(0.5);
        assert!(list.same_bar(&before));
        list.time = "13:42".into();
        assert!(!list.same_bar(&before));
    }

    #[test]
    fn layout_matches_the_prototype_order() {
        let BarLayout { placed, hits, .. } = layout(
            &model(),
            1.,
            1920,
            &frame(&model(), Some("Virtual-1")),
            measure(1.),
            |_| 0.,
        );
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
            [
                Icon::Bell,
                Icon::ToggleRight,
                Icon::Battery,
                Icon::Volume2,
                Icon::Wifi
            ]
        );
        // Two dots (the empty workspace has none) and five status icons.
        assert_eq!(hits.len(), 7);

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
    fn the_dots_are_liquid_and_start_at_the_edge_padding() {
        let laid = layout(
            &model(),
            1.,
            1920,
            &frame(&model(), None),
            measure(1.),
            |_| 0.,
        );
        let liquid = laid.liquid.unwrap();
        let pill = liquid.pills.iter().find(|p| p.alpha == 1.).unwrap();
        assert_eq!((pill.x, pill.width), (18., PILL_WIDTH as f32));
        assert_eq!(liquid.center_y, 15.);
        // The active pill and the other dot, each a faint dot under it.
        assert_eq!(liquid.pills.len(), 3);
    }

    #[test]
    fn empty_workspaces_have_no_dot() {
        let mut m = model();
        m.occupied = vec![];
        let (visible, spare) = shown(&m, None);
        assert_eq!(visible, [(1, true)]);
        assert_eq!(spare, Some(2));
    }

    #[test]
    fn clock_is_centered() {
        let mut size_of = measure(1.);
        let placed = layout(
            &model(),
            1.,
            1920,
            &frame(&model(), None),
            &mut size_of,
            |_| 0.,
        )
        .placed;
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
        let placed = layout(&m, 1., 1920, &frame(&m, None), measure(1.), |_| 0.).placed;
        let icons = placed
            .iter()
            .filter(|p| matches!(p.piece, Piece::Icon { .. }))
            .count();
        assert_eq!(icons, 4, "network, sound, the control center and the bell");
        assert!(
            !placed
                .iter()
                .any(|p| matches!(&p.piece, Piece::Text { text, .. } if text.ends_with('%')))
        );
    }

    #[test]
    fn only_this_outputs_workspaces() {
        let mut m = model();
        m.workspaces[1].output = Some("HDMI-A-1".into());
        let hits = layout(
            &m,
            1.,
            1920,
            &frame(&m, Some("Virtual-1")),
            measure(1.),
            |_| 0.,
        )
        .hits;
        let dots = hits
            .iter()
            .filter(|h| matches!(h.target, BarTarget::Workspace(_)))
            .count();
        assert_eq!(dots, 1);
    }

    #[test]
    fn hover_glow_sits_under_the_dot() {
        let placed = layout(
            &model(),
            1.,
            1920,
            &frame(&model(), None),
            measure(1.),
            |t| {
                if t == BarTarget::Workspace(2) { 1. } else { 0. }
            },
        )
        .placed;
        let glow = placed
            .iter()
            .find(|p| matches!(p.piece, Piece::Glow { .. }))
            .unwrap();
        // Under the second dot: after the pill and a gap.
        assert_eq!(glow.x + paint::glow_margin(1.), 18 + 24 + 6);
    }

    #[test]
    fn click_needs_press_and_release_on_the_same_dot() {
        let mut view = BarView::default();
        let hits = layout(
            &model(),
            1.,
            1920,
            &frame(&model(), None),
            measure(1.),
            |_| 0.,
        )
        .hits;
        view.hits = hits.clone();
        let center = |h: &Hit<BarTarget>| (f64::from(h.rect.x + h.rect.w / 2), 15.);

        let (x, y) = center(&hits[1]);
        assert!(view.pointer_at(x, y));
        assert_eq!(view.press(), Some(BarTarget::Workspace(2)));
        assert_eq!(view.release(), (true, Some(2)));

        assert!(view.press().is_some());
        let (x, y) = center(&hits[2]);
        view.pointer_at(x, y);
        assert_eq!(view.release(), (true, None));
    }

    #[test]
    fn status_icons_open_their_menus() {
        let laid = layout(
            &model(),
            1.,
            1920,
            &frame(&model(), None),
            measure(1.),
            |_| 0.,
        );
        let menus: Vec<MenuKind> = laid
            .hits
            .iter()
            .filter_map(|h| match h.target {
                BarTarget::Menu(kind) => Some(kind),
                _ => None,
            })
            .collect();
        assert_eq!(
            menus,
            [
                MenuKind::Notifications,
                MenuKind::Control,
                MenuKind::Battery,
                MenuKind::Sound,
                MenuKind::Network
            ]
        );
        // The bell's menu hangs from its right edge, 18 px from the screen's.
        let (_, bell) = laid.anchors[0];
        assert_eq!(bell.x + bell.w, 1920 - 18);
        // Click areas don't overlap.
        for pair in laid.hits.windows(2) {
            let (a, b) = (pair[0].rect, pair[1].rect);
            assert!(a.x + a.w <= b.x || b.x + b.w <= a.x, "{a:?} {b:?}");
        }
    }
}
