//! Motion, from the design deck's Motion slides.
//!
//! Everything glides on one curve ("calm glide") with no overshoot; only the Wi-Fi switch's
//! knob settles (a small overshoot). Every animation can be interrupted: it retargets from where
//! it is and how fast it moves, so reversing halfway never jumps or restarts. With Reduce motion,
//! slides, settles and stretches become a plain 120 ms fade.

use std::time::{Duration, Instant};

pub use porcelain_theme::Curve;

/// "Calm glide": the curve for everything.
pub const GLIDE: Curve = porcelain_theme::motion::GLIDE;
/// The switch knob's settle: it passes its end by 2% of its travel, then comes back.
pub const SETTLE: Curve = porcelain_theme::motion::SETTLE;
/// Linear, for Reduce motion's fades.
pub const LINEAR: Curve = porcelain_theme::motion::LINEAR;

/// Reduce motion's fade, which replaces scales, slides, settles and stretches.
pub const REDUCED_MS: u64 = porcelain_theme::motion::REDUCED_FADE_MS as u64;

/// A curve's slope at the start.
fn initial_slope(curve: &Curve) -> f64 {
    if curve.x1 > 0. {
        curve.y1 / curve.x1
    } else {
        0.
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
        let dt = Duration::from_millis(1); // not a design value: a numeric derivative's step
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
            velocity * duration.as_secs_f64() - (to - from) * initial_slope(&curve)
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
