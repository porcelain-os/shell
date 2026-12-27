//! Where the pages are in the window. Everything is in pixels of the screen, except on a page:
//! there it is in points, as the document says.

use std::ops::RangeInclusive;

use porcelain_pdf::Rect as Points;
use porcelain_theme::space;

pub use crate::viewer::Rect;

/// A point is at most so many logical pixels.
const LARGEST: f32 = 8.; // not a design value
const SMALLEST: f32 = 0.1; // not a design value
const STEP: f32 = 1.25; // not a design value
/// So much of the window's width a page gets by itself.
const WIDE: f32 = 0.816; // not a design value
/// It isn't made larger than this by itself.
const COZY: f32 = 1.5; // not a design value

/// A place in the document.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spot {
    pub page: usize,
    /// How far down the page, in points. Also a little under it, for the space between two.
    pub down: f32,
}

#[derive(Clone, Debug, Default)]
pub struct View {
    pages: Vec<(f32, f32)>,
    /// How high all pages before each one are, in points.
    above: Vec<f64>,
    room: (f32, f32),
    /// Screen pixels for a logical one.
    scale: f32,
    /// Screen pixels for a point. None: what fits.
    zoom: Option<f32>,
    /// One page at a time, as large as the screen.
    single: bool,
    at: usize,
    /// How much is above the window: of the document, or of the page if there is a single one.
    down: f64,
    /// How far the middle of the pages is from the window's.
    off: f32,
}

impl View {
    pub fn show(&mut self, pages: Vec<(f32, f32)>) {
        let mut sum = 0.;
        self.above = pages
            .iter()
            .map(|(_, high)| {
                let above = sum;
                sum += f64::from(*high);
                above
            })
            .collect();
        self.above.push(sum);
        self.pages = pages;
        self.at = self.at.min(self.pages.len().saturating_sub(1));
        self.keep_in();
    }

    pub fn pages(&self) -> usize {
        self.pages.len()
    }

    pub fn size(&self, page: usize) -> (f32, f32) {
        self.pages[page]
    }

    pub fn room(&self) -> (f32, f32) {
        self.room
    }

    /// The page that is read.
    pub fn at(&self) -> usize {
        self.at
    }

    /// What is at the top stays there.
    pub fn resize(&mut self, room: (f32, f32), scale: f32) {
        if (room, scale) == (self.room, self.scale) {
            return;
        }
        let spot = self.spot();
        self.zoom = self.zoom.map(|zoom| zoom / self.scale.max(0.01) * scale);
        (self.room, self.scale) = (room, scale);
        self.go(spot);
    }

    pub fn is_single(&self) -> bool {
        self.single
    }

    pub fn single(&mut self, on: bool) {
        let at = self.at;
        (self.single, self.zoom, self.off) = (on, None, 0.);
        self.turn_to(at);
    }

    fn gap(&self) -> f64 {
        (space::MEDIUM * f64::from(self.scale)).round()
    }

    fn fitted(&self) -> f32 {
        let Some(&(wide, high)) = self.pages.get(self.at) else {
            return self.scale.max(0.01);
        };
        if self.single {
            return (self.room.0 / wide).min(self.room.1 / high);
        }
        // One very wide page doesn't make all others tiny.
        let first = self.pages[0].0;
        let widest = self.pages.iter().map(|page| page.0).fold(first, f32::max);
        let widest = widest.min(first * COZY);
        (self.room.0 * WIDE / widest).clamp(SMALLEST * self.scale, COZY * self.scale)
    }

    /// Screen pixels for a point.
    pub fn zoom(&self) -> f32 {
        self.zoom.unwrap_or_else(|| self.fitted()).max(0.001)
    }

    pub fn percent(&self) -> f32 {
        self.zoom() / self.scale.max(0.01) * 100.
    }

    /// Where a page starts, from the start of the document.
    fn top(&self, page: usize) -> f64 {
        match self.single {
            true => 0.,
            false => self.above[page] * f64::from(self.zoom()) + page as f64 * self.gap(),
        }
    }

    /// Everything that can be scrolled.
    pub fn all(&self) -> f64 {
        let zoom = f64::from(self.zoom());
        match (self.single, self.pages.len()) {
            (_, 0) => 0.,
            (true, _) => f64::from(self.pages[self.at].1) * zoom,
            (false, count) => self.above[count] * zoom + (count - 1) as f64 * self.gap(),
        }
    }

    pub fn down(&self) -> f64 {
        self.down
    }

    /// How far everything is moved down because it doesn't fill the window.
    fn spare(&self) -> f64 {
        (f64::from(self.room.1) - self.all()).max(0.) / 2.
    }

    pub fn place(&self, page: usize) -> Rect {
        let zoom = self.zoom();
        let (wide, high) = self.pages[page];
        let (width, height) = ((wide * zoom).round(), (high * zoom).round());
        Rect {
            x: ((self.room.0 - width) / 2. + self.off).round(),
            y: (self.top(page) - self.down + self.spare()).round() as f32,
            width: width.max(1.),
            height: height.max(1.),
        }
    }

    /// The page at so much of the document, or the one before the space there.
    fn page_at(&self, down: f64) -> usize {
        if self.single {
            return self.at;
        }
        let (mut low, mut high) = (0, self.pages.len().saturating_sub(1));
        while low < high {
            let middle = (low + high).div_ceil(2);
            if self.top(middle) <= down {
                low = middle;
            } else {
                high = middle - 1;
            }
        }
        low
    }

    /// Those in the window, and in so much above and below it.
    pub fn seen(&self, more: f32) -> RangeInclusive<usize> {
        let from = self.down - self.spare();
        let to = from + f64::from(self.room.1);
        self.page_at(from - f64::from(more))..=self.page_at(to + f64::from(more))
    }

    /// Whether it is wider than the window.
    pub fn is_wide(&self) -> bool {
        self.widest() > self.room.0 + 0.5
    }

    fn widest(&self) -> f32 {
        let pages = match self.pages.is_empty() {
            true => &[],
            false => &self.pages[self.seen(0.)],
        };
        let wide = pages.iter().map(|page| page.0).fold(0., f32::max);
        (wide * self.zoom()).round()
    }

    fn keep_in(&mut self) {
        let most = (self.all() - f64::from(self.room.1)).max(0.);
        self.down = self.down.clamp(0., most).round();
        let spare = ((self.widest() - self.room.0) / 2.).max(0.);
        self.off = self.off.clamp(-spare, spare);
    }

    pub fn scroll(&mut self, right: f32, down: f64) {
        self.down += down;
        self.off -= right;
        self.keep_in();
        self.look();
    }

    /// The page that is read is the one a third down the window, or the last one at the end.
    fn look(&mut self) {
        if self.single || self.pages.is_empty() {
            return;
        }
        let room = f64::from(self.room.1);
        let end = self.down + room >= self.all() - 1.;
        let part = if end && self.down > 0. { 1. } else { 1. / 3. };
        self.at = self.page_at(self.down - self.spare() + room * part);
    }

    pub fn scroll_to(&mut self, down: f64) {
        self.scroll(0., down - self.down);
    }

    /// The start of a page.
    pub fn turn_to(&mut self, page: usize) {
        if self.pages.is_empty() {
            return;
        }
        self.at = page.min(self.pages.len() - 1);
        self.down = self.top(self.at);
        self.keep_in();
    }

    /// What is at the top of the window.
    pub fn spot(&self) -> Spot {
        if self.pages.is_empty() {
            return Spot::default();
        }
        let page = self.page_at(self.down);
        Spot {
            page,
            down: ((self.down - self.top(page)) / f64::from(self.zoom())) as f32,
        }
    }

    pub fn go(&mut self, spot: Spot) {
        if self.pages.is_empty() {
            return;
        }
        let page = spot.page.min(self.pages.len() - 1);
        if self.single {
            self.at = page;
        }
        let down = f64::from(spot.down.clamp(0., self.pages[page].1 * 1.1));
        self.down = self.top(page) + down * f64::from(self.zoom());
        self.keep_in();
        self.look();
    }

    pub fn fit(&mut self) {
        self.set_zoom(None, self.middle());
    }

    pub fn middle(&self) -> (f32, f32) {
        (self.room.0 / 2., self.room.1 / 2.)
    }

    /// What is under this place stays there.
    pub fn zoom_to(&mut self, zoom: f32, at: (f32, f32)) {
        let least = (SMALLEST * self.scale).min(self.fitted());
        self.set_zoom(Some(zoom.clamp(least, LARGEST * self.scale)), at);
    }

    fn set_zoom(&mut self, zoom: Option<f32>, at: (f32, f32)) {
        if self.pages.is_empty() {
            return;
        }
        let before = self.zoom();
        let page = self.page_at(self.down - self.spare() + f64::from(at.1));
        let place = self.place(page);
        let part = f64::from((at.1 - place.y) / before);
        self.zoom = zoom;
        let by = self.zoom() / before;
        let from = at.0 - self.room.0 / 2.;
        self.off = from - (from - self.off) * by;
        self.down = 0.;
        let top = f64::from(self.place(page).y);
        self.down = top + part * f64::from(self.zoom()) - f64::from(at.1);
        self.keep_in();
        self.look();
    }

    /// Never past its real size or what fits without stopping there.
    pub fn step(&mut self, larger: bool, at: (f32, f32)) {
        let now = self.zoom();
        let to = if larger { now * STEP } else { now / STEP };
        let stops = |stop: f32| match larger {
            true => now < stop * 0.999 && to > stop,
            false => now > stop * 1.001 && to < stop,
        };
        let fitted = self.fitted();
        if self.zoom.is_some() && stops(fitted) {
            return self.set_zoom(None, at);
        }
        self.zoom_to(if stops(self.scale) { self.scale } else { to }, at);
    }

    /// The place on the page that is nearest.
    pub fn on_page(&self, (x, y): (f32, f32)) -> Option<(usize, f32, f32)> {
        if self.pages.is_empty() {
            return None;
        }
        let page = self.page_at(self.down - self.spare() + f64::from(y));
        let (place, zoom) = (self.place(page), self.zoom());
        Some((page, (x - place.x) / zoom, (y - place.y) / zoom))
    }

    /// Scrolls to this part of a page if it isn't in the window, with `under` above it free.
    pub fn reveal(&mut self, page: usize, part: Points, under: f32) {
        if self.single && page != self.at {
            self.turn_to(page);
        }
        let (place, zoom) = (self.place(page), self.zoom());
        let (top, bottom) = (place.y + part.y * zoom, place.y + part.bottom() * zoom);
        if top < under || bottom > self.room.1 - under {
            self.down += f64::from(top - self.room.1 / 3.);
        }
        let (left, right) = (place.x + part.x * zoom, place.x + part.right() * zoom);
        if left < 0. || right > self.room.0 {
            self.off -= (left + right - self.room.0) / 2.;
        }
        self.keep_in();
        self.look();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: (f32, f32) = (595., 842.);

    fn view(pages: usize) -> View {
        let mut view = View::default();
        view.resize((760., 636.), 1.);
        view.show(vec![PAGE; pages]);
        view
    }

    #[test]
    fn it_starts_as_wide_as_the_window_allows() {
        let view = view(8);
        assert_eq!(view.percent().round(), 104.);
        let place = view.place(0);
        assert_eq!((place.x, place.y, place.width), (70., 0., 620.));
        assert_eq!(view.seen(0.), 0..=0);
        // Exactly the space between two pages is between them.
        assert_eq!(view.place(1).y, place.height + 12.);
    }

    #[test]
    fn it_scrolls_to_the_end_and_knows_which_page_is_read() {
        let mut view = view(8);
        view.turn_to(2);
        assert_eq!((view.at(), view.place(2).y), (2, 0.));
        view.scroll(0., 800.);
        assert_eq!(view.at(), 3);
        view.scroll(0., 1e9);
        assert_eq!(view.at(), 7);
        let place = view.place(7);
        assert_eq!(place.y + place.height, 636.);
        view.scroll(50., -1e9);
        assert_eq!(view.at(), 0);
        assert_eq!((view.place(0).x, view.down()), (70., 0.));
    }

    #[test]
    fn a_small_document_is_in_the_middle() {
        let mut view = View::default();
        view.resize((800., 600.), 1.);
        view.show(vec![(100., 100.)]);
        assert_eq!(view.percent().round(), 150.);
        let place = view.place(0);
        assert_eq!((place.x, place.y), (325., 225.));
        assert_eq!(view.on_page((400., 300.)), Some((0, 50., 50.)));
    }

    #[test]
    fn what_is_under_the_mouse_stays_there() {
        let mut view = view(8);
        view.scroll(0., 1500.);
        let at = (300., 200.);
        // Narrower than the window, it stays in its middle.
        view.zoom_to(1.4, at);
        let before = view.on_page(at).unwrap();
        for larger in [true, true, true, false, true] {
            view.step(larger, at);
            let after = view.on_page(at).unwrap();
            assert_eq!(before.0, after.0);
            let far = (before.1 - after.1).abs().max((before.2 - after.2).abs());
            assert!(far < 2., "{before:?} {after:?}");
        }
        assert!(view.is_wide());
    }

    #[test]
    fn steps_stop_at_what_fits_and_at_its_real_size() {
        let mut view = view(3);
        let mut seen = Vec::new();
        for _ in 0..20 {
            view.step(true, (0., 0.));
        }
        assert_eq!(view.percent(), 800.);
        for _ in 0..25 {
            view.step(false, (0., 0.));
            seen.push(view.percent().round());
        }
        assert!(seen.contains(&104.) && seen.contains(&100.), "{seen:?}");
        assert_eq!(seen.last(), Some(&10.));
        view.fit();
        assert_eq!(view.percent().round(), 104.);
    }

    #[test]
    fn another_size_keeps_the_place() {
        let mut view = view(8);
        view.scroll(0., 2000.);
        let before = view.spot();
        view.resize((1500., 900.), 2.);
        view.resize((1000., 700.), 1.);
        let after = view.spot();
        assert_eq!(before.page, after.page);
        assert!(
            (before.down - after.down).abs() < 2.,
            "{before:?} {after:?}"
        );
    }

    #[test]
    fn full_screen_has_one_page_at_a_time() {
        let mut view = view(4);
        view.turn_to(2);
        view.resize((1920., 1080.), 1.);
        view.single(true);
        assert_eq!((view.at(), view.seen(0.)), (2, 2..=2));
        let place = view.place(2);
        assert_eq!((place.y, place.height), (0., 1080.));
        view.scroll(0., 500.);
        assert_eq!((view.at(), view.place(2).y), (2, 0.));
        view.turn_to(3);
        view.single(false);
        assert_eq!(view.at(), 3);
    }

    #[test]
    fn it_goes_to_what_was_found_only_if_it_must() {
        let mut view = view(8);
        let part = |y| Points {
            x: 60.,
            y,
            width: 40.,
            height: 12.,
        };
        view.reveal(0, part(200.), 60.);
        assert_eq!(view.down(), 0.);
        view.reveal(4, part(200.), 60.);
        let y = view.place(4).y + 200. * view.zoom();
        assert!((y - 636. / 3.).abs() < 2., "{y}");
        assert_eq!(view.at(), 4);
    }

    #[test]
    fn very_long_ones_are_quick_and_exact() {
        let mut view = view(100_000);
        view.zoom_to(8., (0., 0.));
        view.turn_to(99_000);
        assert_eq!(view.place(99_000).y, 0.);
        assert_eq!(view.spot().page, 99_000);
    }

    #[test]
    fn nothing_is_fine() {
        let mut view = View::default();
        view.resize((100., 100.), 1.);
        view.scroll(1., 1.);
        view.turn_to(3);
        view.step(true, (0., 0.));
        assert_eq!((view.all(), view.on_page((1., 1.))), (0., None));
    }
}
