//! The workspace dots, liquid (the deck's "Motion · Gooey" slide).
//!
//! Only desktops in use show a dot: ones with windows, and the one you're on. niri always keeps
//! an empty workspace at the end; it has no dot. Resting on the dots grows a faint pill out of
//! the last one, which pinches off like a drop; clicking it goes to that empty workspace, and the
//! faint pill becomes its dot while the active pill flows over to it. Switching desktops moves
//! the active pill as one drop: its front end leads and its back follows a moment later, so it
//! stretches across the dots in between and gathers itself again. An empty desktop you leave
//! melts away.
//!
//! Positions are logical pixels from the first dot's left edge.

use std::time::{Duration, Instant};

use porcelain_ui::motion::{GLIDE, REDUCED_MS, Tween};
use porcelain_ui::theme::token::workspaces;
use porcelain_ui::theme::{DOT_GAP, DOT_SIZE, INACTIVE_DOT_ALPHA, PILL_WIDTH};

/// The new-desktop pill's width: between a dot and the active pill.
pub const BUD_WIDTH: f64 = workspaces::BUD_WIDTH;
/// Its opacity: fainter than a dot.
pub const BUD_ALPHA: f32 = workspaces::BUD_OPACITY as f32;
/// Dots gliding to new places, and the active pill's front end.
const MOVE_MS: u64 = workspaces::MOVE_MS as u64;
/// The active pill's back end, which follows a moment later.
const TRAIL_MS: u64 = workspaces::TRAIL_MS as u64;
const TRAIL_DELAY: Duration = Duration::from_millis(workspaces::TRAIL_DELAY_MS as u64);
/// A new dot growing in, an old one melting away.
const GROW_MS: u64 = workspaces::GROW_MS as u64;
const MELT_MS: u64 = workspaces::MELT_MS as u64;
/// The new-desktop pill: out after a short rest (so passing over doesn't start it), back a
/// little after the pointer leaves.
const BUD_IN_MS: u64 = workspaces::BUD_IN_MS as u64;
const BUD_OUT_MS: u64 = workspaces::BUD_OUT_MS as u64;
const BUD_INTENT: Duration = Duration::from_millis(workspaces::BUD_INTENT_MS as u64);
const BUD_GRACE: Duration = Duration::from_millis(workspaces::BUD_GRACE_MS as u64);
/// How much more the active pill's color counts where it joins a dot.
const ACTIVE_WEIGHT: f32 = workspaces::ACTIVE_WEIGHT as f32;

/// One pill to draw, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pill {
    pub x: f64,
    pub width: f64,
    pub radius: f64,
    pub alpha: f32,
    pub weight: f32,
}

/// The dots at one moment: what the bar lays out.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Frame {
    /// Each workspace's dot: its id, where it is now, and its width at rest (for the glow).
    pub dots: Vec<(u64, f64, f64)>,
    pub pills: Vec<Pill>,
    /// The new-desktop pill's click area, once it has grown out.
    pub bud: Option<(f64, f64)>,
    /// Where the pointer counts as resting on the dots.
    pub region: (f64, f64),
}

#[derive(Debug, Clone, Copy)]
struct Geo {
    x: Tween,
    width: Tween,
    /// Grows in from 0 and melts back to it.
    size: Tween,
    /// Its width at rest.
    rest: f64,
}

#[derive(Debug)]
pub struct Dots {
    /// Visible workspaces in order, and whether each is active.
    shown: Vec<(u64, bool)>,
    geo: Vec<(u64, Geo)>,
    melting: Vec<Geo>,
    /// The active pill's two ends.
    left: Tween,
    right: Tween,
    active: Option<u64>,
    /// The empty workspace the new-desktop pill opens.
    spare: Option<u64>,
    bud: Tween,
    /// A clicked new-desktop pill, becoming that workspace's dot: where it was.
    opening: Option<(u64, f64, f64)>,
    hovered: bool,
    reduce_motion: bool,
    started: bool,
}

impl Default for Dots {
    fn default() -> Self {
        Self {
            shown: Vec::new(),
            geo: Vec::new(),
            melting: Vec::new(),
            left: Tween::at(0.),
            right: Tween::at(PILL_WIDTH),
            active: None,
            spare: None,
            bud: Tween::at(0.),
            opening: None,
            hovered: false,
            reduce_motion: false,
            started: false,
        }
    }
}

/// Where each visible workspace rests: id, x, width.
fn rest_layout(shown: &[(u64, bool)]) -> Vec<(u64, f64, f64)> {
    let mut x = 0.;
    shown
        .iter()
        .map(|&(id, active)| {
            let w = if active { PILL_WIDTH } else { DOT_SIZE };
            let at = (id, x, w);
            x += w + DOT_GAP;
            at
        })
        .collect()
}

/// The new-desktop pill at `t` (0 to 1) after a dot ending at `end`: it leads with its right
/// end, and its left end lets go late, so it stretches out of the dot and pinches off.
fn bud_span(t: f64, end: f64) -> (f64, f64) {
    let right = end + (DOT_GAP + BUD_WIDTH) * t;
    let left = end - DOT_SIZE + (DOT_GAP + DOT_SIZE) * t.max(0.).powf(2.5);
    (left, (right - left).max(0.))
}

impl Dots {
    fn ms(&self, ms: u64) -> u64 {
        if self.reduce_motion { 0 } else { ms }
    }

    /// The new-desktop pill fades in place when motion is reduced.
    fn bud_ms(&self, ms: u64) -> u64 {
        if self.reduce_motion { REDUCED_MS } else { ms }
    }

    /// Follows niri: the visible workspaces (id, active) in order, and the empty one a click on
    /// the new-desktop pill opens. Cheap when nothing changed.
    pub fn sync(
        &mut self,
        shown: &[(u64, bool)],
        spare: Option<u64>,
        reduce_motion: bool,
        now: Instant,
    ) {
        self.reduce_motion = reduce_motion;
        if spare != self.spare {
            self.spare = spare;
            if spare.is_none() {
                let ms = self.bud_ms(BUD_OUT_MS);
                self.bud.set(0., ms, GLIDE, now);
            }
        }
        if self.started && shown == self.shown.as_slice() {
            return;
        }
        let rest = rest_layout(shown);

        // Dots that stay glide to their places; new ones grow in (or take over the clicked
        // new-desktop pill); the others melt away.
        let mut geo = Vec::with_capacity(rest.len());
        for &(id, x, w) in &rest {
            let g = match self.geo.iter().position(|(i, _)| *i == id) {
                Some(i) => {
                    let mut g = self.geo.remove(i).1;
                    let ms = self.ms(MOVE_MS);
                    g.x.set(x, ms, GLIDE, now);
                    g.width.set(w, ms, GLIDE, now);
                    g.rest = w;
                    g
                }
                None => {
                    let opened = self.opening.filter(|(i, ..)| *i == id);
                    let mut g = Geo {
                        x: Tween::at(x),
                        width: Tween::at(w),
                        size: Tween::at(1.),
                        rest: w,
                    };
                    if let Some((_, bx, bw)) = opened {
                        self.opening = None;
                        self.bud.jump(0.);
                        g.x = Tween::at(bx);
                        g.width = Tween::at(bw);
                        let ms = self.ms(MOVE_MS);
                        g.x.set(x, ms, GLIDE, now);
                        g.width.set(w, ms, GLIDE, now);
                    } else if self.started {
                        g.size = Tween::at(0.);
                        let ms = self.ms(GROW_MS);
                        g.size.set(1., ms, GLIDE, now);
                    }
                    g
                }
            };
            geo.push((id, g));
        }
        let melt_ms = self.ms(MELT_MS);
        for (_, mut g) in self.geo.drain(..) {
            g.size.set(0., melt_ms, GLIDE, now);
            self.melting.push(g);
        }
        self.geo = geo;

        // The active pill.
        let active = shown.iter().find(|(_, a)| *a).map(|(id, _)| *id);
        if let Some(&(_, x, _)) = rest.iter().find(|(id, ..)| Some(*id) == active) {
            let (to_left, to_right) = (x, x + PILL_WIDTH);
            if !self.started || self.reduce_motion {
                self.left.jump(to_left);
                self.right.jump(to_right);
            } else if active != self.active {
                // One drop: the front end leads, the back follows.
                let center = (self.left.target() + self.right.target()) / 2.;
                let (lead, lead_to, trail, trail_to) = if center <= x + PILL_WIDTH / 2. {
                    (&mut self.right, to_right, &mut self.left, to_left)
                } else {
                    (&mut self.left, to_left, &mut self.right, to_right)
                };
                lead.set(lead_to, MOVE_MS, GLIDE, now);
                trail.set(trail_to, TRAIL_MS, GLIDE, now + TRAIL_DELAY);
            } else if self.left.target() != to_left {
                self.left.set(to_left, MOVE_MS, GLIDE, now);
                self.right.set(to_right, MOVE_MS, GLIDE, now);
            }
        }
        self.active = active;
        self.shown = shown.to_vec();
        self.started = true;
    }

    /// The pointer came to rest on the dots, or left them. Returns whether to redraw.
    pub fn set_hovered(&mut self, hovered: bool, now: Instant) -> bool {
        if hovered == self.hovered {
            return false;
        }
        self.hovered = hovered;
        if hovered && self.spare.is_some() {
            if self.bud.target() != 1. {
                let ms = self.bud_ms(BUD_IN_MS);
                self.bud.set(1., ms, GLIDE, now + BUD_INTENT);
            }
        } else if self.bud.target() != 0. {
            let ms = self.bud_ms(BUD_OUT_MS);
            self.bud.set(0., ms, GLIDE, now + BUD_GRACE);
        }
        true
    }

    /// The new-desktop pill was clicked: the workspace to go to.
    pub fn open_bud(&mut self, now: Instant) -> Option<u64> {
        let id = self.spare?;
        let t = self.bud.value(now);
        if t < 0.5 {
            return None;
        }
        let (x, w) = bud_span(if self.reduce_motion { 1. } else { t }, self.end(now));
        self.opening = Some((id, x, w));
        Some(id)
    }

    /// Where the last dot ends now.
    fn end(&self, now: Instant) -> f64 {
        self.geo
            .last()
            .map_or(0., |(_, g)| g.x.value(now) + g.width.value(now))
    }

    pub fn animating(&self, now: Instant) -> bool {
        !self.left.done(now)
            || !self.right.done(now)
            || !self.bud.done(now)
            || !self.melting.is_empty()
            || self
                .geo
                .iter()
                .any(|(_, g)| !g.x.done(now) || !g.width.done(now) || !g.size.done(now))
    }

    /// The dots as they are at `now`. Drops dots that have melted away.
    pub fn frame(&mut self, now: Instant) -> Frame {
        self.melting.retain(|g| !g.size.done(now));
        let mut pills = Vec::new();
        let mut dots = Vec::new();
        for (id, g) in &self.geo {
            let (x, w, s) = (g.x.value(now), g.width.value(now), g.size.value(now));
            dots.push((*id, x, g.rest));
            if s > 0.01 {
                pills.push(Pill {
                    x: x + (w - w * s) / 2.,
                    width: w * s,
                    radius: DOT_SIZE / 2. * s,
                    alpha: INACTIVE_DOT_ALPHA,
                    weight: 1.,
                });
            }
        }
        for g in &self.melting {
            let (x, w, s) = (g.x.value(now), g.width.value(now), g.size.value(now));
            if s > 0.01 {
                pills.push(Pill {
                    x: x + (w - DOT_SIZE * s) / 2.,
                    width: DOT_SIZE * s,
                    radius: DOT_SIZE / 2. * s,
                    alpha: INACTIVE_DOT_ALPHA,
                    weight: 1.,
                });
            }
        }
        if self.active.is_some() {
            let (l, r) = (self.left.value(now), self.right.value(now));
            pills.push(Pill {
                x: l.min(r),
                width: (r - l).abs().max(DOT_SIZE),
                radius: DOT_SIZE / 2.,
                alpha: 1.,
                weight: ACTIVE_WEIGHT,
            });
        }
        let end = self.end(now);
        let t = self.bud.value(now);
        let mut bud = None;
        if t > 0.005 && !self.geo.is_empty() {
            // Reduced motion: no stretching, it fades in where it ends up.
            let (span, alpha) = if self.reduce_motion {
                (1., BUD_ALPHA * t as f32)
            } else {
                (t, BUD_ALPHA)
            };
            let (x, w) = bud_span(span, end);
            pills.push(Pill {
                x,
                width: w,
                radius: DOT_SIZE / 2.,
                alpha,
                weight: 1.,
            });
            if self.bud.target() == 1. && t > 0.5 {
                // A little wider than the pill, easy to hit.
                bud = Some((end + DOT_GAP - 3., BUD_WIDTH + 6.));
            }
        }
        let region_end = if self.spare.is_some() {
            end + DOT_GAP + BUD_WIDTH + 3.
        } else {
            end + DOT_GAP / 2.
        };
        Frame {
            dots,
            pills,
            bud,
            region: (-DOT_GAP / 2., region_end),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    fn active_pill(f: &Frame) -> Pill {
        *f.pills.iter().find(|p| p.alpha == 1.).unwrap()
    }

    #[test]
    fn rests_like_the_prototype() {
        let now = Instant::now();
        let mut dots = Dots::default();
        dots.sync(&[(1, true), (2, false)], Some(3), false, now);
        let f = dots.frame(now);
        assert_eq!(
            f.dots,
            [(1, 0., PILL_WIDTH), (2, PILL_WIDTH + DOT_GAP, DOT_SIZE)]
        );
        let pill = active_pill(&f);
        assert_eq!((pill.x, pill.width), (0., PILL_WIDTH));
        assert!(!dots.animating(now));
        assert_eq!(f.bud, None);
    }

    #[test]
    fn the_new_desktop_pill_waits_then_grows_out() {
        let start = Instant::now();
        let mut dots = Dots::default();
        dots.sync(&[(1, true)], Some(2), false, start);
        assert!(dots.set_hovered(true, start));
        // Passing over: nothing yet.
        assert_eq!(dots.frame(at(start, 100)).pills.len(), 2);
        let f = dots.frame(at(start, 120 + 260));
        assert_eq!(f.pills.len(), 3);
        let (x, w) = f.bud.unwrap();
        assert_eq!((x, w), (PILL_WIDTH + DOT_GAP - 3., BUD_WIDTH + 6.));

        // Clicking it goes to the spare workspace, whose dot starts where the pill was.
        let t = at(start, 500);
        assert_eq!(dots.open_bud(t), Some(2));
        dots.sync(&[(1, false), (2, true)], Some(3), false, t);
        let f = dots.frame(t);
        let new = f.dots.iter().find(|d| d.0 == 2).unwrap();
        assert!((new.1 - (PILL_WIDTH + DOT_GAP)).abs() < 0.5, "{new:?}");
        assert_eq!(dots.bud.target(), 0.);
    }

    #[test]
    fn no_new_desktop_pill_without_a_spare_workspace() {
        let now = Instant::now();
        let mut dots = Dots::default();
        dots.sync(&[(1, true)], None, false, now);
        dots.set_hovered(true, now);
        assert_eq!(dots.frame(at(now, 1000)).pills.len(), 2);
        assert_eq!(dots.open_bud(at(now, 1000)), None);
    }

    #[test]
    fn switching_stretches_the_pill_then_gathers_it() {
        let start = Instant::now();
        let mut dots = Dots::default();
        let shown = [(1, true), (2, false), (3, false)];
        dots.sync(&shown, None, false, start);
        dots.sync(&[(1, false), (2, false), (3, true)], None, false, start);
        // Midway the front end is ahead and the pill is longer than at rest.
        let mid = active_pill(&dots.frame(at(start, 100)));
        assert!(mid.width > PILL_WIDTH + 4., "{mid:?}");
        let end = active_pill(&dots.frame(at(start, 70 + 320)));
        assert!((end.width - PILL_WIDTH).abs() < 1e-6);
        assert!(!dots.animating(at(start, 70 + 320)));
    }

    #[test]
    fn a_left_desktop_melts_away() {
        let start = Instant::now();
        let mut dots = Dots::default();
        dots.sync(&[(1, false), (2, true)], Some(3), false, start);
        dots.sync(&[(1, true)], Some(3), false, start);
        assert_eq!(dots.frame(at(start, 100)).dots.len(), 1);
        assert_eq!(dots.melting.len(), 1);
        dots.frame(at(start, 300));
        assert!(dots.melting.is_empty());
    }

    #[test]
    fn reduce_motion_jumps() {
        let now = Instant::now();
        let mut dots = Dots::default();
        dots.sync(&[(1, true), (2, false)], None, true, now);
        dots.sync(&[(1, false), (2, true)], None, true, now);
        let pill = active_pill(&dots.frame(now));
        assert_eq!(pill.x, DOT_SIZE + DOT_GAP);
    }
}
