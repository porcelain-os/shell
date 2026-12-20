//! The top bar and the dock get out of the way of maximized windows (the user's call after
//! testing): they slide off their edge on the calm-glide curve, and the window takes
//! the whole screen. The mouse at that edge slides them back over the window; they leave again
//! a moment after the mouse does. With Reduce motion they appear and go at once (the
//! compositor's blur behind them can't fade, so a fade would leave a ghost).

use std::time::{Duration, Instant};

use crate::motion::{GLIDE, Tween};

/// How long a slide takes.
pub const SLIDE_MS: u64 = porcelain_theme::motion::SLIDE_AWAY_MS as u64;
/// How long after the mouse leaves before sliding away.
pub const LEAVE_DELAY: Duration =
    Duration::from_millis(porcelain_theme::motion::LEAVE_DELAY_MS as u64);

#[derive(Debug, Clone, Copy)]
pub struct AutoHide {
    /// A maximized window is on this output's active workspace.
    maximized: bool,
    /// The mouse is on the surface or its edge strip.
    inside: bool,
    /// Something keeps it shown (an open menu).
    held: bool,
    /// 0 shown, 1 hidden.
    hidden: Tween,
    /// When to slide away, once the mouse has left.
    hide_at: Option<Instant>,
    reduce_motion: bool,
}

impl Default for AutoHide {
    fn default() -> Self {
        Self {
            maximized: false,
            inside: false,
            held: false,
            hidden: Tween::at(0.),
            hide_at: None,
            reduce_motion: false,
        }
    }
}

impl AutoHide {
    pub fn set_reduce_motion(&mut self, reduce: bool) {
        self.reduce_motion = reduce;
    }

    /// Whether it should reserve its space on screen (windows stay clear of it). Off while a
    /// window is maximized, so that window gets the whole screen.
    pub fn exclusive(&self) -> bool {
        !self.maximized
    }

    /// Whether it needs the invisible strip at its screen edge that brings it back.
    pub fn wants_edge(&self) -> bool {
        self.maximized
    }

    /// A maximized window appeared on or left the active workspace. Returns whether anything
    /// changed.
    pub fn set_maximized(&mut self, maximized: bool, now: Instant) -> bool {
        if self.maximized == maximized {
            return false;
        }
        self.maximized = maximized;
        self.hide_at = None;
        self.update(now);
        true
    }

    /// The mouse entered or left the surface (or its edge strip).
    pub fn set_inside(&mut self, inside: bool, now: Instant) {
        self.inside = inside;
        self.hide_at = (!inside && self.maximized && !self.held).then_some(now + LEAVE_DELAY);
        if inside {
            self.update(now);
        }
    }

    /// Keeps it shown (a menu is open), or lets it go again.
    pub fn set_held(&mut self, held: bool, now: Instant) {
        self.held = held;
        if held {
            self.hide_at = None;
            self.update(now);
        } else if !self.inside && self.maximized {
            self.hide_at = Some(now + LEAVE_DELAY);
        }
    }

    /// When `tick` should run next.
    pub fn deadline(&self) -> Option<Instant> {
        self.hide_at
    }

    /// Slides away if the mouse has been gone long enough. Returns whether it started to.
    pub fn tick(&mut self, now: Instant) -> bool {
        match self.hide_at {
            Some(at) if now >= at => {
                self.hide_at = None;
                self.update(now);
                true
            }
            _ => false,
        }
    }

    fn should_hide(&self) -> bool {
        self.maximized && !self.inside && !self.held && self.hide_at.is_none()
    }

    fn update(&mut self, now: Instant) {
        let target = if self.should_hide() { 1. } else { 0. };
        if self.hidden.target() == target {
            return;
        }
        if self.reduce_motion {
            self.hidden.jump(target);
        } else {
            self.hidden.set(target, SLIDE_MS, GLIDE, now);
        }
    }

    /// How far it has slid off its edge: 0 shown, 1 hidden.
    pub fn amount(&self, now: Instant) -> f64 {
        self.hidden.value(now).clamp(0., 1.)
    }

    /// Whether it's fully off screen (nothing to draw).
    pub fn gone(&self, now: Instant) -> bool {
        self.hidden.target() == 1. && self.hidden.done(now)
    }

    pub fn animating(&self, now: Instant) -> bool {
        !self.hidden.done(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn later(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    #[test]
    fn stays_while_nothing_is_maximized() {
        let start = Instant::now();
        let mut hide = AutoHide::default();
        hide.set_inside(false, start);
        assert!(hide.exclusive());
        assert_eq!(hide.deadline(), None);
        assert_eq!(hide.amount(later(start, 1000)), 0.);
    }

    #[test]
    fn slides_away_for_a_maximized_window_and_back_on_hover() {
        let start = Instant::now();
        let mut hide = AutoHide::default();
        assert!(hide.set_maximized(true, start));
        assert!(!hide.exclusive() && hide.wants_edge());
        let mid = hide.amount(later(start, 110));
        assert!(mid > 0.5 && mid < 1., "{mid}");
        assert!(hide.gone(later(start, SLIDE_MS)));

        // The mouse at the edge brings it back.
        let t = later(start, 1000);
        hide.set_inside(true, t);
        assert_eq!(hide.amount(later(t, SLIDE_MS)), 0.);

        // It waits half a second after the mouse leaves.
        let t = later(start, 2000);
        hide.set_inside(false, t);
        assert!(!hide.tick(later(t, 499)));
        assert_eq!(hide.amount(later(t, 499)), 0.);
        assert!(hide.tick(later(t, 500)));
        assert!(hide.gone(later(t, 500 + SLIDE_MS)));
    }

    #[test]
    fn an_open_menu_keeps_it_shown() {
        let start = Instant::now();
        let mut hide = AutoHide::default();
        hide.set_maximized(true, start);
        hide.set_inside(true, start);
        hide.set_held(true, start);
        hide.set_inside(false, start);
        assert_eq!(hide.deadline(), None);
        hide.set_held(false, later(start, 100));
        assert_eq!(hide.deadline(), Some(later(start, 600)));
    }

    #[test]
    fn unmaximizing_brings_it_back() {
        let start = Instant::now();
        let mut hide = AutoHide::default();
        hide.set_maximized(true, start);
        let t = later(start, 1000);
        assert!(hide.set_maximized(false, t));
        assert!(hide.exclusive());
        assert_eq!(hide.amount(later(t, SLIDE_MS)), 0.);
    }

    #[test]
    fn reduce_motion_hides_at_once() {
        let start = Instant::now();
        let mut hide = AutoHide::default();
        hide.set_reduce_motion(true);
        hide.set_maximized(true, start);
        assert!(hide.gone(start));
    }
}
