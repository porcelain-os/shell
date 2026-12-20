//! Motion, from the design deck's Motion slides.
//!
//! Everything glides on one curve ("calm glide") with no overshoot; only the Wi-Fi switch's
//! knob settles (a small overshoot). Every animation can be interrupted: it retargets from where
//! it is and how fast it moves, so reversing halfway never jumps or restarts. With Reduce motion,
//! slides, settles and stretches become a plain 120 ms fade.

use std::time::{Duration, Instant};

/// A cubic Bézier easing curve from (0, 0) to (1, 1), as in CSS.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Curve {
    x1: f64,
    y1: f64,
    x2: f64,
    y2: f64,
}

/// "Calm glide": the curve for everything.
pub const GLIDE: Curve = Curve::new(0.22, 1., 0.36, 1.);
/// The switch knob's settle: it passes its end by 2% of its travel, then comes back (the deck's
/// "2% settle", as in the approved demo).
pub const SETTLE: Curve = Curve::new(0.3, 1.25, 0.6, 1.);
/// Linear, for Reduce motion's fades.
pub const LINEAR: Curve = Curve::new(0., 0., 1., 1.);

/// Reduce motion's fade, which replaces scales, slides, settles and stretches.
pub const REDUCED_MS: u64 = 120;

impl Curve {
    pub const fn new(x1: f64, y1: f64, x2: f64, y2: f64) -> Self {
        Self { x1, y1, x2, y2 }
    }

    fn bezier(t: f64, p1: f64, p2: f64) -> f64 {
        let u = 1. - t;
        3. * u * u * t * p1 + 3. * u * t * t * p2 + t * t * t
    }

    /// Progress at time `x`, both 0 to 1 (progress may pass 1 on an overshooting curve).
    pub fn y(&self, x: f64) -> f64 {
        if x <= 0. {
            return 0.;
        }
        if x >= 1. {
            return 1.;
        }
        // x(t) is monotonic for control points inside 0..1: bisect for t.
        let (mut lo, mut hi) = (0., 1.);
        for _ in 0..32 {
            let mid = (lo + hi) / 2.;
            if Self::bezier(mid, self.x1, self.x2) < x {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        Self::bezier((lo + hi) / 2., self.y1, self.y2)
    }

    /// The curve's slope at the start.
    fn initial_slope(&self) -> f64 {
        if self.x1 > 0. { self.y1 / self.x1 } else { 0. }
    }
}

/// A value animating toward a target.
#[derive(Debug, Clone, Copy)]
pub struct Tween {
    from: f64,
    to: f64,
    start: Instant,
    duration: Duration,
    curve: Curve,
    /// Carries the speed the value had when retargeted, fading out over the animation.
    kick: f64,
}

impl Tween {
    /// A value at rest.
    pub fn at(value: f64) -> Self {
        Self {
            from: value,
            to: value,
            start: Instant::now(),
            duration: Duration::ZERO,
            curve: GLIDE,
            kick: 0.,
        }
    }

    fn progress(&self, now: Instant) -> f64 {
        if self.duration.is_zero() {
            return 1.;
        }
        (now.saturating_duration_since(self.start).as_secs_f64() / self.duration.as_secs_f64())
            .min(1.)
    }

    pub fn value(&self, now: Instant) -> f64 {
        let t = self.progress(now);
        // t(1-t)²: starts at the speed it was kicked with, and is gone by the end.
        let fade = t * (1. - t) * (1. - t);
        self.from + (self.to - self.from) * self.curve.y(t) + self.kick * fade
    }

    /// The value's speed, per second.
    fn velocity(&self, now: Instant) -> f64 {
        if self.done(now) {
            return 0.;
        }
        let dt = Duration::from_millis(1);
        (self.value(now + dt) - self.value(now)) / dt.as_secs_f64()
    }

    pub fn target(&self) -> f64 {
        self.to
    }

    pub fn done(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.start) >= self.duration
    }

    /// Animates to `to` from wherever the value is now, keeping its speed.
    pub fn set(&mut self, to: f64, ms: u64, curve: Curve, now: Instant) {
        let from = self.value(now);
        let velocity = self.velocity(now);
        let duration = Duration::from_millis(ms);
        // A moving value keeps its speed: replace the curve's own starting speed with it.
        let kick = if velocity != 0. && !duration.is_zero() {
            velocity * duration.as_secs_f64() - (to - from) * curve.initial_slope()
        } else {
            0.
        };
        *self = Self {
            from,
            to,
            start: now,
            duration,
            curve,
            kick,
        };
    }

    /// Jumps to `value` (dragging follows the pointer exactly).
    pub fn jump(&mut self, value: f64) {
        *self = Self::at(value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glide_starts_fast_and_ends_gently() {
        assert_eq!(GLIDE.y(0.), 0.);
        assert_eq!(GLIDE.y(1.), 1.);
        assert!(GLIDE.y(0.25) > 0.6);
        assert!(GLIDE.y(0.9) > 0.99);
        // Never overshoots.
        assert!((1..100).all(|i| GLIDE.y(f64::from(i) / 100.) <= 1.));
    }

    #[test]
    fn settle_overshoots_a_little() {
        let peak = (1..100)
            .map(|i| SETTLE.y(f64::from(i) / 100.))
            .fold(0., f64::max);
        assert!(peak > 1.015 && peak < 1.025, "{peak}");
    }

    #[test]
    fn reversing_halfway_does_not_jump() {
        let start = Instant::now();
        let mut tween = Tween::at(0.);
        tween.set(1., 200, GLIDE, start);
        let mid = start + Duration::from_millis(40);
        let before = tween.value(mid);
        let speed = tween.velocity(mid);
        tween.set(0., 200, GLIDE, mid);
        assert!((tween.value(mid) - before).abs() < 1e-9);
        // Still moving forward for a moment, then back to 0.
        assert!((tween.velocity(mid) - speed).abs() / speed < 0.05);
        assert!((tween.value(mid + Duration::from_millis(200))).abs() < 1e-9);
    }

    #[test]
    fn jumping_settles_at_once() {
        let mut tween = Tween::at(0.);
        tween.jump(0.4);
        let now = Instant::now();
        assert_eq!(tween.value(now), 0.4);
        assert!(tween.done(now));
    }
}
