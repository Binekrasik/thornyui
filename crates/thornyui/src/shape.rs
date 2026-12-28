//! The rounded box that every renderer draws, and how much of a pixel it covers.
//!
//! Corners are halfway between a circle's and a squircle's: the curve eases into the straight
//! edges instead of starting at once, so a corner reaches [`SMOOTH_REACH`] times its radius along
//! each edge. Where a box has no room for that, such as at the ends of a pill, the corner turns
//! into a circle's as the room runs out, so a box rounded to half its side is a circle.
//!
//! `shader.wgsl` computes the same. Compositors that cut windows or blur to a panel's shape need
//! the same formulas, or the panel's corners stick out of it.
use crate::{geometry::Bounds, scene::Corners};

/// How far a corner reaches along each edge, as a multiple of its radius.
pub const SMOOTH_REACH: f32 = 1.6;
/// The exponent of a corner's superellipse with room for its whole reach: 2 is a circle and 4 a
/// squircle.
pub const SMOOTH_EXPONENT: f32 = 3.0;
/// How far a corner's edge fades across a pixel. An edge that fades across all of it, as the
/// exact area gives, makes a thin outline look wider along its curves than along its sides.
/// Circles and the ends of pills without an outline have no sides to compare with, and take the
/// exact area.
pub const CURVE_SOFTNESS: f32 = 0.5;

/// The thickest a square-cornered box can be, in physical pixels, and still count as a line.
const LINE: f32 = 3.0;

/// `bounds` with `corners` moved onto whole physical pixels at `scale`.
///
/// Boxes snap edge by edge, so neighbours that share an edge still meet. Circles, pills, rounded
/// squares and thin lines have no neighbours to meet. Their size is rounded by itself instead, so
/// equal ones stay equal, circles stay round and hairlines equally thin.
pub fn aligned(bounds: impl Into<Bounds>, corners: impl Into<Corners>, scale: f32) -> Bounds {
    let (bounds, corners) = (bounds.into(), corners.into());
    if bounds.is_empty() {
        return bounds;
    }
    let whole = bounds.sized_whole(scale);
    let round = corners.at_least(bounds.width.min(bounds.height) * 0.5 - 1.0e-3);
    let square = (bounds.width - bounds.height).abs() < 1.0e-3;
    if round || (square && corners.at_least(f32::MIN_POSITIVE)) {
        return whole;
    }
    let snapped = bounds.snapped(scale);
    let is_line = |length: f32| length * scale < LINE;
    let (x, width) = if is_line(bounds.width) {
        (whole.x, whole.width)
    } else {
        (snapped.x, snapped.width)
    };
    let (y, height) = if is_line(bounds.height) {
        (whole.y, whole.height)
    } else {
        (snapped.y, snapped.height)
    };
    Bounds::new(x, y, width, height)
}

/// How far a corner of `radius` reaches along the edges of a box whose shorter side is `side`.
/// Outside the squares of this size in its corners, the box is a plain rectangle.
pub fn corner_reach(radius: f32, side: f32) -> f32 {
    let limit = (side * 0.5).max(0.0);
    (radius.clamp(0.0, limit) * SMOOTH_REACH).min(limit)
}

/// The curve of one corner.
#[derive(Clone, Copy, Debug)]
struct Corner {
    reach: f32,
    /// From 0 for a circle's corner to 1 for one with room for its whole reach.
    smoothing: f32,
}

impl Corner {
    fn new(radius: f32, side: f32) -> Self {
        let reach = corner_reach(radius, side);
        let radius = radius.clamp(0.0, (side * 0.5).max(0.0));
        let smoothing = if radius > 0.0 {
            (reach / radius - 1.0) / (SMOOTH_REACH - 1.0)
        } else {
            0.0
        };
        Self { reach, smoothing }
    }
}

/// Where a pixel lies on an edge.
#[derive(Clone, Copy, Debug)]
struct Edge {
    /// Distance to the edge, negative inside.
    distance: f32,
    /// The absolute components of the edge's unit normal, the larger one first.
    normal: (f32, f32),
    /// How much of the exact area gives way to an edge [`CURVE_SOFTNESS`] wide, from 0 to 1.
    sharpness: f32,
}

impl Edge {
    /// The edge as an outline's, which is equally sharp along every curve.
    fn outlined(self) -> Self {
        let curved = self.normal.1 > 0.0;
        Self {
            sharpness: if curved { 1.0 } else { 0.0 },
            ..self
        }
    }

    /// How much of a pixel counts as on the inner side of the edge moved `inward`.
    fn covered(self, inward: f32) -> f32 {
        let area = self.area(inward);
        let sharp = (0.5 - (self.distance + inward) / CURVE_SOFTNESS).clamp(0.0, 1.0);
        area + (sharp - area) * self.sharpness
    }

    /// How much of a pixel lies on the inner side of the edge moved `inward`: the exact area of
    /// a unit square cut by a straight line.
    fn area(self, inward: f32) -> f32 {
        let distance = self.distance + inward;
        let (a, b) = self.normal;
        let away = distance.abs();
        // Beyond this the line misses the pixel altogether.
        let reach = f32::midpoint(a, b);
        let outside = if away >= reach {
            0.0
        } else if away <= (a - b) * 0.5 {
            0.5 - away / a
        } else {
            let left = reach - away;
            left * left / (2.0 * a * b)
        };
        if distance > 0.0 {
            outside
        } else {
            1.0 - outside
        }
    }
}

/// A box with rounded corners, in physical pixels. Points count from its top-left corner.
#[derive(Clone, Copy, Debug)]
pub struct RoundedBox {
    half: (f32, f32),
    /// Top left, top right, bottom right, bottom left.
    corners: [Corner; 4],
}

impl RoundedBox {
    /// A `width` × `height` box with corners rounded to `radii`, all in physical pixels.
    pub fn new(width: f32, height: f32, radii: impl Into<Corners>) -> Self {
        Self::from_radii(width, height, radii.into().scaled(1.0))
    }

    /// [`RoundedBox::new`] with the radii as [`Corners::scaled`] gives them.
    pub(crate) fn from_radii(width: f32, height: f32, radii: [f32; 4]) -> Self {
        let side = width.min(height);
        Self {
            half: (width * 0.5, height * 0.5),
            corners: radii.map(|radius| Corner::new(radius, side)),
        }
    }

    fn edge(&self, x: f32, y: f32) -> Edge {
        let (x, y) = (x - self.half.0, y - self.half.1);
        let [top_left, top_right, bottom_right, bottom_left] = self.corners;
        let Corner { reach, smoothing } = match (x < 0.0, y < 0.0) {
            (true, true) => top_left,
            (false, true) => top_right,
            (false, false) => bottom_right,
            (true, false) => bottom_left,
        };
        let q = (x.abs() - self.half.0 + reach, y.abs() - self.half.1 + reach);
        let (long, short) = (q.0.max(q.1), q.0.min(q.1));
        if short <= 0.0 {
            return Edge {
                distance: long - reach,
                normal: (1.0, 0.0),
                sharpness: 0.0,
            };
        }
        // The superellipse's implicit function over the length of its gradient, which is the
        // distance close to the curve. Toward the middle, where the gradient says nothing about
        // it, the distance runs into the straight edges'.
        let exponent = 2.0 + (SMOOTH_EXPONENT - 2.0) * smoothing;
        let t = short / long;
        let slope = t.powf(exponent - 1.0);
        let sum = 1.0 + slope * t;
        let steepness = (1.0 + slope * slope).sqrt();
        let gradient = steepness / sum.powf(1.0 - 1.0 / exponent);
        let from_center = long * sum.powf(1.0 / exponent);
        let near = (from_center / reach.max(1.0e-3)).min(1.0);
        Edge {
            distance: (from_center - reach) / (1.0 + (gradient - 1.0) * near),
            normal: (1.0 / steepness, slope / steepness),
            sharpness: smoothing,
        }
    }

    /// The distance from the point to the edge, negative inside. It is exact along the straight
    /// edges and close to the corners' curves.
    pub fn distance(&self, x: f32, y: f32) -> f32 {
        self.edge(x, y).distance
    }

    /// How much of the pixel centered at the point the box covers, from 0 to 1.
    pub fn coverage(&self, x: f32, y: f32) -> f32 {
        self.edge(x, y).covered(0.0)
    }

    /// [`RoundedBox::coverage`], and how much of the pixel lies inside a border `width` wide.
    /// The border is equally wide along the curves.
    pub fn coverage_inside(&self, x: f32, y: f32, width: f32) -> (f32, f32) {
        let mut edge = self.edge(x, y);
        if width > 0.0 {
            edge = edge.outlined();
        }
        (edge.covered(0.0), edge.covered(width))
    }

    /// How far each corner reaches along the edges: top left, top right, bottom right, bottom
    /// left.
    pub(crate) fn reaches(&self) -> [f32; 4] {
        self.corners.map(|corner| corner.reach)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The share of the pixel at the point that lies in the box, counted on a fine grid by the
    /// superellipse's own definition.
    fn counted(half: f32, reach: f32, exponent: f32, x: f32, y: f32) -> f32 {
        const STEPS: u16 = 64;
        let mut inside = 0.0;
        for row in 0..STEPS {
            for column in 0..STEPS {
                let offset = |step: u16| (f32::from(step) + 0.5) / f32::from(STEPS) - 0.5;
                let q = |at: f32| ((at - half).abs() - half + reach).max(0.0) / reach;
                let (qx, qy) = (q(x + offset(column)), q(y + offset(row)));
                if qx.powf(exponent) + qy.powf(exponent) <= 1.0 {
                    inside += 1.0;
                }
            }
        }
        inside / f32::from(STEPS * STEPS)
    }

    #[test]
    fn corners_follow_the_superellipse() {
        for (side, radius) in [(80.0, 7.2), (80.0, 12.0), (34.0, 6.0), (90.0, 24.0)] {
            let shape = RoundedBox::new(side, side, radius);
            let reach = radius * SMOOTH_REACH;
            let (mut row, mut worst) = (0.5, (0.0_f32, 0.0, 0.0));
            while row < reach {
                let mut column = 0.5;
                while column < reach {
                    let area = counted(side / 2.0, reach, SMOOTH_EXPONENT, column, row);
                    let off = (shape.edge(column, row).area(0.0) - area).abs();
                    if off > worst.0 {
                        worst = (off, column, row);
                    }
                    column += 1.0;
                }
                row += 1.0;
            }
            assert!(worst.0 < 0.05, "{side} {radius}: off by {worst:?}");
        }
    }

    #[test]
    fn a_box_rounded_to_half_its_side_is_a_circle() {
        for diameter in [5.0_f32, 14.0, 31.0] {
            let shape = RoundedBox::new(diameter, diameter, diameter);
            for (x, y) in [(0.5, 0.5), (1.5, 2.5), (3.5, 0.5), (2.5, 4.5)] {
                let center = diameter / 2.0;
                let exact = (x - center).hypot(y - center) - center;
                assert!((shape.distance(x, y) - exact).abs() < 1e-3, "{diameter}");
            }
        }
        // A pill's ends are half circles, however long it is.
        let pill = RoundedBox::new(100.0, 10.0, 5.0);
        assert!((pill.distance(0.5, 0.5) - ((4.5_f32).hypot(4.5) - 5.0)).abs() < 1e-3);
    }

    #[test]
    fn corners_turn_into_circles_gradually_as_a_box_gets_narrower() {
        let mut last = None;
        for tenths in 100..400_u16 {
            let width = f32::from(tenths) / 10.0;
            let depth = RoundedBox::new(width, 100.0, 5.0).distance(1.5, 1.5);
            if let Some(last) = last.replace(depth) {
                assert!(
                    (depth - last).abs() < 0.02,
                    "a jump at {width}: {last} {depth}"
                );
            }
        }
    }

    #[test]
    fn a_border_is_as_wide_along_the_curves_as_along_the_edges() {
        for width in [1.0, 2.0, 3.0] {
            let shape = RoundedBox::new(100.0, 100.0, 12.0);
            // Along the diagonal through the corner, in steps much finer than a pixel.
            let step = 0.01;
            let mut thickness = 0.0;
            let mut at = 0.0;
            while at < 40.0 {
                let distance = shape.distance(at, at);
                if (-width..=0.0).contains(&distance) {
                    thickness += step * std::f32::consts::SQRT_2;
                }
                at += step;
            }
            assert!((thickness - width).abs() < 0.06, "{width}: {thickness}");
        }
    }

    #[test]
    fn an_outline_looks_no_wider_along_its_curves() {
        // A corner of a panel, of a card's outline and of a pill.
        for (side, radius, width) in [(80.0, 12.0, 1.0), (80.0, 9.6, 2.0), (30.0, 15.0, 1.0)] {
            let shape = RoundedBox::new(side, side, radius);
            // Pixels the outline shows in, those it takes without any smoothing, and those that
            // the exact area lights.
            let (mut lit, mut needed, mut touched) = (0.0, 0.0, 0.0);
            let (mut light, mut area) = (0.0, 0.0);
            for row in 0..15_u8 {
                for column in 0..15_u8 {
                    let (x, y) = (f32::from(column) + 0.5, f32::from(row) + 0.5);
                    let (outer, inner) = shape.coverage_inside(x, y, width);
                    let edge = shape.edge(x, y);
                    lit += f32::from(u8::from(outer - inner > 0.05));
                    needed += f32::from(u8::from((-width..0.0).contains(&edge.distance)));
                    let exact = edge.area(0.0) - edge.area(width);
                    touched += f32::from(u8::from(exact > 0.05));
                    light += outer - inner;
                    area += exact;
                }
            }
            assert!(
                lit - needed < (touched - needed) * 0.6,
                "{radius}: {lit} pixels for {needed}, and {touched} by area"
            );
            assert!(
                (light / area - 1.0).abs() < 0.08,
                "{radius}: {light} {area}"
            );
        }
    }

    #[test]
    fn square_corners_and_whole_edges_are_exact() {
        let shape = RoundedBox::new(20.0, 10.0, 0.0);
        for (x, y, inside) in [(0.5, 0.5, 1.0), (19.5, 9.5, 1.0), (20.5, 9.5, 0.0)] {
            assert!((shape.coverage(x, y) - inside).abs() < 1e-6, "{x} {y}");
        }
        let rounded = RoundedBox::new(60.0, 60.0, 8.0);
        let (outer, inner) = rounded.coverage_inside(30.0, 0.5, 1.0);
        assert!((outer - 1.0).abs() < 1e-6 && inner < 1e-6, "one whole row");
        let (outer, inner) = rounded.coverage_inside(30.0, 1.5, 1.0);
        assert!((outer - 1.0).abs() < 1e-6 && (inner - 1.0).abs() < 1e-6);
    }
}
