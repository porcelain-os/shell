//! What one output's bar shows and where: layout, hover, and drawing it.

use std::time::Instant;

use crate::menu::MenuKind;
use crate::sound::{Output, Sound};
use crate::system::{Battery, Network, NetworkDetails};
use porcelain_ui::canvas::{Canvas, Hit, Hover, Piece, Placed, Size};
use porcelain_ui::niri::Workspace;
use porcelain_ui::paint::{self, Icon, px};
use porcelain_ui::render::{Gpu, Rect, Target};
use porcelain_ui::theme::*;

/// Everything the bar and its menus show. Shared by the bars of all outputs.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Model {
    pub date: String,
    pub time: String,
    pub workspaces: Vec<Workspace>,
    pub network: Network,
    /// The Wi-Fi list and such; read while the network menu is open (and kept after).
    pub network_details: Option<NetworkDetails>,
    pub sound: Option<Sound>,
    pub outputs: Vec<Output>,
    pub battery: Option<Battery>,
    pub appearance: Appearance,
    /// The colors drawn now (crossfading after an appearance change).
    pub look: Look,
}

/// What can be clicked on the bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BarTarget {
    Workspace(u64),
    Menu(MenuKind),
}

/// The bar laid out, in physical pixels.
pub struct BarLayout {
    pub placed: Vec<Placed>,
    pub hits: Vec<Hit<BarTarget>>,
    /// Each status icon's box, where its menu hangs from.
    pub anchors: Vec<(MenuKind, Rect)>,
}

/// Lays out the bar.
///
/// `size_of` measures a piece at `scale`. `glow` gives a target's hover glow strength.
pub fn layout(
    model: &Model,
    output: Option<&str>,
    scale: f64,
    width: i32,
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

    // Left: one dot per workspace on this output; the active one is a pill.
    let mut x = pad;
    let dot_h = px(DOT_SIZE, scale);
    let gap = px(DOT_GAP, scale);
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
        let target = BarTarget::Workspace(ws.id);
        let piece = Piece::Dot {
            width: dot_width,
            color,
        };
        with_glow(&mut placed, piece, x, middle(dot_h), glow(target));
        // The click area spans the bar's height and half the gaps on each side.
        let rect = Rect {
            x: x - gap / 2,
            y: 0,
            w: w + gap,
            h: height,
        };
        hits.push(Hit { target, rect });
        x += w + gap;
    }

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

    if let Some(battery) = model.battery {
        let percent = Piece::text(
            format!("{:.0}%", battery.percent),
            PERCENT_FONT_SIZE,
            palette.secondary_text,
        );
        let (icon, fill) = if battery.charging {
            (Icon::BatteryCharging, None)
        } else {
            (Icon::Battery, Some(battery.percent / 100.))
        };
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
        let animating = self.hover.animating(now);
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
            output,
            scale,
            target.width,
            |piece| canvas.size_of(gpu, piece),
            glow,
        );
        self.hits = laid.hits;
        self.anchors = laid.anchors;
        let background = model.look.background.premultiplied();
        self.canvas.present(
            gpu,
            target,
            background,
            &laid.placed,
            animating,
            before_present,
        )
    }

    /// Whether the bar must be drawn again for an animation.
    pub fn animating(&self) -> bool {
        self.hover.animating(Instant::now())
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
        self.hover.set(target)
    }

    pub fn pointer_left(&mut self) -> bool {
        self.hover.left()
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
        let BarLayout { placed, hits, .. } =
            layout(&model(), Some("Virtual-1"), 1., 1920, measure(1.), |_| 0.);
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
        // Three dots and four status icons.
        assert_eq!(hits.len(), 7);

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
        let placed = layout(&model(), None, 1., 1920, &mut size_of, |_| 0.).placed;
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
        let placed = layout(&m, None, 1., 1920, measure(1.), |_| 0.).placed;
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
        let hits = layout(&m, Some("Virtual-1"), 1., 1920, measure(1.), |_| 0.).hits;
        let dots = hits
            .iter()
            .filter(|h| matches!(h.target, BarTarget::Workspace(_)))
            .count();
        assert_eq!(dots, 2);
    }

    #[test]
    fn hover_glow_sits_under_the_dot() {
        let placed = layout(&model(), None, 1., 1920, measure(1.), |t| {
            if t == BarTarget::Workspace(2) { 1. } else { 0. }
        })
        .placed;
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
        let hits = layout(&model(), None, 1., 1920, measure(1.), |_| 0.).hits;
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
        let laid = layout(&model(), None, 1., 1920, measure(1.), |_| 0.);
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
