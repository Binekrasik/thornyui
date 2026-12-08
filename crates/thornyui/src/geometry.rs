//! Logical-pixel rectangles shared by layout, hit testing and drawing.

/// A rectangle in logical pixels. Every value is whole and non-negative.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rect {
    /// Left edge.
    pub x: u32,
    /// Top edge.
    pub y: u32,
    /// Width; zero means an empty rectangle.
    pub width: u32,
    /// Height; zero means an empty rectangle.
    pub height: u32,
}

impl Rect {
    /// A rectangle from its edges and size.
    pub const fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// The right edge, saturating at `u32::MAX`.
    pub const fn right(self) -> u32 {
        self.x.saturating_add(self.width)
    }

    /// The bottom edge, saturating at `u32::MAX`.
    pub const fn bottom(self) -> u32 {
        self.y.saturating_add(self.height)
    }

    /// Whether the rectangle has no area.
    pub const fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// Whether the point lies inside the rectangle; the right and bottom edges are outside.
    pub fn contains(self, x: f32, y: f32) -> bool {
        !self.is_empty()
            && x >= coordinate(self.x)
            && y >= coordinate(self.y)
            && x < coordinate(self.right())
            && y < coordinate(self.bottom())
    }

    /// The rectangle moved by `(dx, dy)` and clipped to non-negative space.
    #[must_use]
    pub fn offset(self, dx: i32, dy: i32) -> Self {
        Self {
            x: self.x.saturating_add_signed(dx),
            y: self.y.saturating_add_signed(dy),
            ..self
        }
    }

    /// The part of this rectangle inside `bounds`, empty at the nearest edge when they do not meet.
    #[must_use]
    pub fn clamped_to(self, bounds: Self) -> Self {
        let x = self.x.clamp(bounds.x, bounds.right());
        let y = self.y.clamp(bounds.y, bounds.bottom());
        Self {
            x,
            y,
            width: self.right().clamp(x, bounds.right()) - x,
            height: self.bottom().clamp(y, bounds.bottom()) - y,
        }
    }

    /// This rectangle reflected across a container `width` wide, for right-to-left layouts.
    #[must_use]
    pub const fn mirrored(self, width: u32) -> Self {
        Self {
            x: width.saturating_sub(self.right()),
            ..self
        }
    }

    /// The rectangle as drawing bounds.
    pub fn to_bounds(self) -> Bounds {
        Bounds::new(
            coordinate(self.x),
            coordinate(self.y),
            coordinate(self.width),
            coordinate(self.height),
        )
    }

    /// The rectangle moved up by `scroll` logical pixels.
    ///
    /// The top may become negative, so a clip cuts rows that are partly scrolled out instead of
    /// pinning them to its edge.
    pub fn scrolled(self, scroll: u32) -> Bounds {
        let bounds = self.to_bounds();
        Bounds {
            y: bounds.y - coordinate(scroll),
            ..bounds
        }
    }
}

impl From<Rect> for Bounds {
    fn from(rect: Rect) -> Self {
        rect.to_bounds()
    }
}

/// A drawing rectangle in logical pixels; edges may be fractional or negative.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Bounds {
    /// Left edge.
    pub x: f32,
    /// Top edge.
    pub y: f32,
    /// Width; zero or less means an empty rectangle.
    pub width: f32,
    /// Height; zero or less means an empty rectangle.
    pub height: f32,
}

impl Bounds {
    /// Bounds that contain every point a scene can draw.
    pub const EVERYTHING: Self = Self {
        x: -1.0e9,
        y: -1.0e9,
        width: 2.0e9,
        height: 2.0e9,
    };

    /// Bounds from their edges and size.
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// The right edge.
    pub fn right(self) -> f32 {
        self.x + self.width
    }

    /// The bottom edge.
    pub fn bottom(self) -> f32 {
        self.y + self.height
    }

    /// Whether the bounds have no area.
    pub fn is_empty(self) -> bool {
        self.width <= 0.0 || self.height <= 0.0
    }

    /// Whether the point lies inside; the right and bottom edges are outside.
    pub fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }

    /// The overlap of both bounds, empty when they do not meet.
    #[must_use]
    pub fn intersect(self, other: Self) -> Self {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        Self {
            x,
            y,
            width: (self.right().min(other.right()) - x).max(0.0),
            height: (self.bottom().min(other.bottom()) - y).max(0.0),
        }
    }

    /// The bounds shrunk by `horizontal` on the left and right and `vertical` on the top and bottom.
    #[must_use]
    pub fn inset(self, horizontal: f32, vertical: f32) -> Self {
        Self {
            x: self.x + horizontal,
            y: self.y + vertical,
            width: (self.width - 2.0 * horizontal).max(0.0),
            height: (self.height - 2.0 * vertical).max(0.0),
        }
    }

    /// The bounds with each edge moved to the nearest whole physical pixel at `scale`, so
    /// translucent boxes that share an edge meet without a lighter or darker seam.
    #[must_use]
    pub fn snapped(self, scale: f32) -> Self {
        let (left, top) = ((self.x * scale).round(), (self.y * scale).round());
        let (right, bottom) = (
            (self.right() * scale).round(),
            (self.bottom() * scale).round(),
        );
        Self::new(
            left / scale,
            top / scale,
            (right - left) / scale,
            (bottom - top) / scale,
        )
    }
}

/// Converts a whole layout value to `f32`, exact for every coordinate a layout produces.
#[expect(
    clippy::cast_precision_loss,
    reason = "layout values stay far below f32's 2^24 exact integer range"
)]
pub const fn coordinate(value: u32) -> f32 {
    value as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapped_neighbors_share_a_whole_pixel_edge() {
        // Two 19.5 px lines of text, one under the other, at scale 1 and 1.5.
        for scale in [1.0, 1.5] {
            let first = Bounds::new(3.2, 10.0, 50.0, 19.5).snapped(scale);
            let second = Bounds::new(3.2, 29.5, 50.0, 19.5).snapped(scale);
            assert!(
                (first.bottom() - second.y).abs() < 1e-4,
                "{first:?} {second:?}"
            );
            for edge in [first.x, first.y, first.bottom(), second.bottom()] {
                let physical = edge * scale;
                assert!(
                    (physical - physical.round()).abs() < 1e-4,
                    "{edge} at {scale}"
                );
            }
        }
    }

    #[test]
    fn containment_excludes_the_far_edges() {
        let rect = Rect::new(10, 20, 30, 40);
        assert!(rect.contains(10.0, 20.0));
        assert!(rect.contains(39.5, 59.5));
        assert!(!rect.contains(40.0, 30.0));
        assert!(!rect.contains(20.0, 60.0));
        assert!(!Rect::new(10, 20, 0, 40).contains(10.0, 20.0));
    }

    #[test]
    fn clamping_keeps_a_rectangle_inside_on_both_axes() {
        let bounds = Rect::new(10, 20, 30, 40);
        assert_eq!(
            Rect::new(0, 0, 100, 100).clamped_to(bounds),
            bounds,
            "shrinks to fit"
        );
        assert_eq!(
            Rect::new(15, 25, 5, 5).clamped_to(bounds),
            Rect::new(15, 25, 5, 5),
            "stays when already inside"
        );
        let outside = Rect::new(100, 100, 5, 5).clamped_to(bounds);
        assert!(outside.is_empty());
        assert!(outside.right() <= bounds.right() && outside.bottom() <= bounds.bottom());
    }

    #[test]
    fn mirroring_reflects_across_the_container() {
        assert_eq!(
            Rect::new(0, 3, 44, 9).mirrored(200),
            Rect::new(156, 3, 44, 9)
        );
        assert_eq!(Rect::new(192, 0, 8, 9).mirrored(200), Rect::new(0, 0, 8, 9));
    }

    #[test]
    fn scrolling_may_move_bounds_above_the_origin() {
        assert_eq!(
            Rect::new(4, 10, 20, 30).scrolled(25),
            Bounds::new(4.0, -15.0, 20.0, 30.0)
        );
    }

    #[test]
    fn bounds_intersect_and_inset() {
        let a = Bounds::new(0.0, 0.0, 10.0, 10.0);
        assert_eq!(
            a.intersect(Bounds::new(5.0, -5.0, 10.0, 10.0)),
            Bounds::new(5.0, 0.0, 5.0, 5.0)
        );
        assert!(a.intersect(Bounds::new(20.0, 0.0, 5.0, 5.0)).is_empty());
        assert_eq!(a.inset(2.0, 3.0), Bounds::new(2.0, 3.0, 6.0, 4.0));
        assert!(a.contains(0.0, 9.5) && !a.contains(10.0, 5.0));
    }

    #[test]
    fn offset_never_goes_negative() {
        assert_eq!(Rect::new(3, 4, 5, 6).offset(-10, 2), Rect::new(0, 6, 5, 6));
    }
}
