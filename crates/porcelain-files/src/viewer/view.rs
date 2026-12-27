//! Where the picture is in the window, in pixels of the screen.

/// One pixel of the picture is at most so many on the screen.
pub const LARGEST: f32 = 8.; // not a design value
/// How much one press of plus or minus does.
pub const STEP: f32 = 1.25; // not a design value

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct View {
    picture: (f32, f32),
    room: (f32, f32),
    /// None: as large as fits, but not larger than it is.
    zoom: Option<f32>,
    /// How far its middle is from the window's.
    off: (f32, f32),
}

impl View {
    /// Another picture, which starts fitted.
    pub fn show(&mut self, (wide, high): (u32, u32)) {
        self.picture = (wide as f32, high as f32);
        self.fit();
    }

    /// The same picture, but it has another size now.
    pub fn is_now(&mut self, (wide, high): (u32, u32)) {
        self.picture = (wide as f32, high as f32);
        self.keep_in();
    }

    pub fn resize(&mut self, room: (f32, f32)) {
        self.room = room;
        if self.zoom.is_some_and(|zoom| zoom <= self.fitted()) {
            self.zoom = None;
        }
        self.keep_in();
    }

    fn fitted(&self) -> f32 {
        let (wide, high) = (self.picture.0.max(1.), self.picture.1.max(1.));
        (self.room.0 / wide)
            .min(self.room.1 / high)
            .clamp(0.0001, 1.)
    }

    /// The window.
    pub fn room(&self) -> (f32, f32) {
        self.room
    }

    /// Pixels on the screen for one of the picture.
    pub fn scale(&self) -> f32 {
        self.zoom.unwrap_or_else(|| self.fitted())
    }

    pub fn is_fitted(&self) -> bool {
        self.zoom.is_none()
    }

    /// Whether part of it is outside the window.
    pub fn moves(&self) -> bool {
        let place = self.place();
        place.width > self.room.0 + 0.5 || place.height > self.room.1 + 0.5
    }

    pub fn place(&self) -> Rect {
        let scale = self.scale();
        let (width, height) = (self.picture.0 * scale, self.picture.1 * scale);
        // On whole pixels, or it would be a little soft.
        Rect {
            x: ((self.room.0 - width) / 2. + self.off.0).round(),
            y: ((self.room.1 - height) / 2. + self.off.1).round(),
            width: width.round().max(1.),
            height: height.round().max(1.),
        }
    }

    pub fn fit(&mut self) {
        (self.zoom, self.off) = (None, (0., 0.));
    }

    /// So large, and what is at this place stays there.
    pub fn zoom(&mut self, to: f32, at: (f32, f32)) {
        let before = self.scale();
        let to = to.min(LARGEST);
        if to <= self.fitted() {
            return self.fit();
        }
        let from = |at: f32, room: f32, off: f32| at - room / 2. - off;
        let by = to / before;
        self.off = (
            at.0 - self.room.0 / 2. - from(at.0, self.room.0, self.off.0) * by,
            at.1 - self.room.1 / 2. - from(at.1, self.room.1, self.off.1) * by,
        );
        self.zoom = Some(to);
        self.keep_in();
    }

    /// One step larger or smaller. Never past its own size without stopping there.
    pub fn step(&mut self, larger: bool, at: (f32, f32)) {
        let now = self.scale();
        let to = if larger { now * STEP } else { now / STEP };
        let passes = (now < 0.999 && to > 1.) || (now > 1.001 && to < 1.);
        self.zoom(if passes { 1. } else { to }, at);
    }

    pub fn middle(&self) -> (f32, f32) {
        (self.room.0 / 2., self.room.1 / 2.)
    }

    pub fn drag(&mut self, x: f32, y: f32) {
        self.off = (self.off.0 + x, self.off.1 + y);
        self.keep_in();
    }

    /// No empty space where there could be picture.
    fn keep_in(&mut self) {
        let scale = self.scale();
        let within = |off: f32, picture: f32, room: f32| {
            let spare = ((picture * scale - room) / 2.).max(0.);
            off.clamp(-spare, spare)
        };
        self.off = (
            within(self.off.0, self.picture.0, self.room.0),
            within(self.off.1, self.picture.1, self.room.1),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view() -> View {
        let mut view = View::default();
        view.resize((1000., 500.));
        view.show((4000, 3000));
        view
    }

    #[test]
    fn it_starts_fitted_and_in_the_middle() {
        let view = view();
        assert!((view.scale() - 1. / 6.).abs() < 1e-6 && view.is_fitted() && !view.moves());
        let place = view.place();
        assert_eq!((place.y, place.height, place.width), (0., 500., 667.));
        assert_eq!(place.x, 167.);
    }

    #[test]
    fn small_ones_are_not_blown_up() {
        let mut view = view();
        view.show((100, 50));
        assert_eq!(view.scale(), 1.);
        assert_eq!(view.place().x, 450.);
        view.step(false, (0., 0.));
        assert!(view.is_fitted());
    }

    #[test]
    fn what_is_under_the_mouse_stays_there() {
        let mut view = view();
        let at = (400., 200.);
        let spot = |view: &View| {
            let place = view.place();
            (
                (at.0 - place.x) / view.scale(),
                (at.1 - place.y) / view.scale(),
            )
        };
        let before = spot(&view);
        view.zoom(1., at);
        let after = spot(&view);
        assert!((before.0 - after.0).abs() < 7. && (before.1 - after.1).abs() < 7.);
        assert!(view.moves());
    }

    #[test]
    fn it_stops_at_its_edges() {
        let mut view = view();
        view.zoom(1., (500., 250.));
        view.drag(1e6, -1e6);
        let place = view.place();
        assert_eq!((place.x, place.y + place.height), (0., 500.));
        view.resize((5000., 5000.));
        assert!(view.is_fitted(), "it fits now");
    }

    #[test]
    fn steps_stop_at_its_own_size_and_have_an_end() {
        let mut view = view();
        let mut seen = false;
        for _ in 0..40 {
            view.step(true, (0., 0.));
            seen |= view.scale() == 1.;
        }
        assert!(seen);
        assert_eq!(view.scale(), LARGEST);
        for _ in 0..40 {
            view.step(false, (0., 0.));
        }
        assert!(view.is_fitted());
    }
}
