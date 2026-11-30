//! Points and rectangles on the plane, in logical units.

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size {
    pub w: f64,
    pub h: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn new(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect { x, y, w, h }
    }

    pub fn centre(&self) -> Point {
        Point { x: self.x + self.w / 2.0, y: self.y + self.h / 2.0 }
    }

    pub fn contains(&self, p: Point) -> bool {
        p.x >= self.x && p.y >= self.y && p.x < self.x + self.w && p.y < self.y + self.h
    }

    /// The same rectangle, moved by `by`.
    pub fn moved(&self, by: Point) -> Rect {
        Rect { x: self.x + by.x, y: self.y + by.y, ..*self }
    }

    /// Smaller by `by` on every side.
    pub fn inset(&self, by: f64) -> Rect {
        Rect { x: self.x + by, y: self.y + by, w: (self.w - by * 2.0).max(0.0), h: (self.h - by * 2.0).max(0.0) }
    }
}

/// The direction a strip scrolls in. A monitor's rooms line up across it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Axis {
    #[default]
    Horizontal,
    Vertical,
}

impl Axis {
    pub fn across(self) -> Axis {
        match self {
            Axis::Horizontal => Axis::Vertical,
            Axis::Vertical => Axis::Horizontal,
        }
    }

    /// A rectangle's length along this axis, and across it.
    pub(crate) fn along(self, r: Rect) -> (f64, f64) {
        match self {
            Axis::Horizontal => (r.w, r.h),
            Axis::Vertical => (r.h, r.w),
        }
    }

    /// A rectangle from its place along and across this axis, inside `area`.
    pub(crate) fn rect(self, area: Rect, at: f64, len: f64, across_at: f64, across_len: f64) -> Rect {
        match self {
            Axis::Horizontal => Rect::new(area.x + at, area.y + across_at, len, across_len),
            Axis::Vertical => Rect::new(area.x + across_at, area.y + at, across_len, len),
        }
    }
}
