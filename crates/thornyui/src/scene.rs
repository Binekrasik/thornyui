//! A display list of rounded boxes, images and text, drawn in order by the renderer.
//!
//! Positions are logical pixels; the scene's scale maps them to the target's physical pixels.
//! Later primitives draw over earlier ones.
//!
//! Everything lands on whole physical pixels, so edges and outlines are crisp at every scale.
//! [`Scene::aligned`] says how, and [`Scene::gliding`] leaves it out for what is moving.
use crate::{
    Rgba,
    geometry::{Bounds, whole_pixels},
    images::Image,
    shape::aligned,
    text::{ShapedGlyph, ShapedLine, TextLayout},
};
use std::sync::Arc;

/// The radius of each corner of a box, in logical pixels. Each is limited to half the box's
/// shorter side. [`shape`](crate::shape) describes the curve.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Corners {
    /// The top-left corner.
    pub top_left: f32,
    /// The top-right corner.
    pub top_right: f32,
    /// The bottom-right corner.
    pub bottom_right: f32,
    /// The bottom-left corner.
    pub bottom_left: f32,
}

impl Corners {
    /// Every corner rounded to `radius`.
    pub const fn all(radius: f32) -> Self {
        Self {
            top_left: radius,
            top_right: radius,
            bottom_right: radius,
            bottom_left: radius,
        }
    }

    /// Whether every corner has a radius of at least `radius`.
    pub(crate) fn at_least(self, radius: f32) -> bool {
        self.scaled(1.0).iter().all(|&corner| corner >= radius)
    }

    /// The radii in top-left, top-right, bottom-right, bottom-left order, scaled by `scale`.
    pub(crate) fn scaled(self, scale: f32) -> [f32; 4] {
        [
            self.top_left,
            self.top_right,
            self.bottom_right,
            self.bottom_left,
        ]
        .map(|radius| (radius * scale).max(0.0))
    }
}

impl From<f32> for Corners {
    fn from(radius: f32) -> Self {
        Self::all(radius)
    }
}

/// A fill that fades from a box's [`Quad::fill`] to another color along a direction.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LinearGradient {
    /// The color at the end of the gradient.
    pub end: Rgba,
    /// The direction from the start to the end in degrees: 0 runs left to right, 90 top to
    /// bottom.
    pub angle: f32,
}

impl LinearGradient {
    /// The unit direction of the gradient.
    pub(crate) fn direction(self) -> [f32; 2] {
        let radians = self.angle.to_radians();
        if radians.is_finite() {
            [radians.cos(), radians.sin()]
        } else {
            [1.0, 0.0]
        }
    }
}

/// A filled, optionally outlined, optionally rounded box.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Quad {
    /// Where the box sits.
    pub bounds: Bounds,
    /// Interior color, or the gradient's start color.
    pub fill: Rgba,
    /// Fades the interior from `fill` to another color.
    pub gradient: Option<LinearGradient>,
    /// Outline color, drawn inside the bounds over the fill.
    pub border_color: Rgba,
    /// Outline width in logical pixels, drawn as [`Scene::line_width`]; zero draws none.
    pub border_width: f32,
    /// Corner radii in logical pixels.
    pub corner_radii: Corners,
}

/// A soft shadow cast by a rounded box, drawn as a Gaussian blur computed in the shader.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Shadow {
    /// The box casting the shadow; the shadow spreads `blur` beyond it on every side.
    pub bounds: Bounds,
    /// Corner radius of the box in logical pixels.
    pub corner_radius: f32,
    /// How far the shadow fades out, in logical pixels: the blur's radius, three standard
    /// deviations.
    pub blur: f32,
    /// Shadow color at full strength.
    pub color: Rgba,
    /// Whether the box itself stays clear, so a translucent panel above is not darkened.
    pub hollow: bool,
}

/// Light falling on a rounded box: brightest at a point, fading out evenly around it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Glow {
    /// The box the light falls on. Nothing outside it is lit.
    pub bounds: Bounds,
    /// Corner radii of the box in logical pixels.
    pub corner_radii: Corners,
    /// Limits the light to an outline this wide inside the bounds, in logical pixels, as
    /// [`Quad::border`] draws one; zero lights the whole box.
    pub edge: f32,
    /// Where the light is brightest, horizontally. It may lie outside the box.
    pub x: f32,
    /// Where the light is brightest, vertically.
    pub y: f32,
    /// How far from there the light reaches, in logical pixels.
    pub radius: f32,
    /// The light's color where it is brightest.
    pub color: Rgba,
}

impl Quad {
    /// A box at `bounds` filled with `fill`.
    pub fn filled(bounds: impl Into<Bounds>, fill: Rgba) -> Self {
        Self {
            bounds: bounds.into(),
            fill,
            ..Self::default()
        }
    }

    /// The box with a `width` outline in `color`.
    #[must_use]
    pub const fn border(mut self, width: f32, color: Rgba) -> Self {
        self.border_width = width;
        self.border_color = color;
        self
    }

    /// The box with every corner rounded to `radius`.
    #[must_use]
    pub const fn rounded(mut self, radius: f32) -> Self {
        self.corner_radii = Corners::all(radius);
        self
    }

    /// The box with each corner rounded to its own radius.
    #[must_use]
    pub const fn corners(mut self, corners: Corners) -> Self {
        self.corner_radii = corners;
        self
    }

    /// The box filled with a gradient from its fill color to `end` at `angle` degrees; see
    /// [`LinearGradient`].
    #[must_use]
    pub const fn gradient(mut self, end: Rgba, angle: f32) -> Self {
        self.gradient = Some(LinearGradient { end, angle });
        self
    }
}

impl Glow {
    /// The part of the box within the light's reach.
    pub(crate) fn lit_area(&self) -> Bounds {
        let (x, y) = (self.x - self.radius, self.y - self.radius);
        self.bounds
            .intersect(Bounds::new(x, y, 2.0 * self.radius, 2.0 * self.radius))
    }
}

/// The region primitives draw in: a rectangle whose corners may be rounded.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Clip {
    pub(crate) bounds: Bounds,
    /// Corner radii in logical pixels.
    pub(crate) radii: Corners,
}

impl Clip {
    const EVERYTHING: Self = Self {
        bounds: Bounds::EVERYTHING,
        radii: Corners::all(0.0),
    };

    /// Whether every corner is square.
    pub(crate) fn is_square(&self) -> bool {
        self.radii.scaled(1.0).iter().all(|&radius| radius <= 0.0)
    }
}

/// One drawing command with the clip in force when it was added.
#[derive(Clone, Debug)]
pub(crate) enum Primitive {
    Quad {
        quad: Quad,
        clip: Clip,
    },
    Image {
        bounds: Bounds,
        clip: Clip,
        image: Arc<Image>,
        opacity: f32,
    },
    Mask {
        bounds: Bounds,
        clip: Clip,
        image: Arc<Image>,
        color: Rgba,
    },
    Shadow {
        shadow: Shadow,
        clip: Clip,
    },
    Glow {
        glow: Glow,
        clip: Clip,
    },
    /// Starts an opacity group: the primitives up to the matching [`Primitive::EndGroup`] draw
    /// together into transparent pixels over `bounds`, which then blend over what lies below
    /// at `opacity`. `bounds` covers every pixel the group draws and lies on whole physical
    /// pixels.
    BeginGroup {
        bounds: Bounds,
        opacity: f32,
    },
    /// Ends the innermost opacity group, repeating its bounds and opacity.
    EndGroup {
        bounds: Bounds,
        opacity: f32,
    },
}

impl Primitive {
    /// The logical area the primitive draws in at `scale`, cut by its clip.
    pub(crate) fn drawn_area(&self, scale: f32) -> Bounds {
        match self {
            Self::Quad { quad, clip } => quad.bounds.intersect(clip.bounds),
            Self::Shadow { shadow, clip } => shadow
                .bounds
                .inset(-shadow.blur, -shadow.blur)
                .intersect(clip.bounds),
            Self::Glow { glow, clip } => glow.lit_area().intersect(clip.bounds),
            Self::Image { bounds, clip, .. } | Self::Mask { bounds, clip, .. } => {
                snapped(*bounds, scale).intersect(clip.bounds)
            }
            Self::BeginGroup { bounds, .. } | Self::EndGroup { bounds, .. } => *bounds,
        }
    }
}

/// `bounds` with its corners moved to whole physical pixels, as the renderers place images.
pub(crate) fn snapped(bounds: Bounds, scale: f32) -> Bounds {
    bounds.snapped(scale)
}

/// The smallest bounds on whole physical pixels at `scale` that contain `bounds`. Edges that
/// floating point left just past a whole pixel count as being on it.
pub(crate) fn covering_pixels(bounds: Bounds, scale: f32) -> Bounds {
    const SLACK: f32 = 1.0e-3;
    let (left, top) = (
        (bounds.x * scale + SLACK).floor(),
        (bounds.y * scale + SLACK).floor(),
    );
    let (right, bottom) = (
        (bounds.right() * scale - SLACK).ceil(),
        (bounds.bottom() * scale - SLACK).ceil(),
    );
    Bounds::new(
        left / scale,
        top / scale,
        (right - left) / scale,
        (bottom - top) / scale,
    )
}

/// The smallest bounds containing both, ignoring empty ones.
fn union(a: Option<Bounds>, b: Bounds) -> Option<Bounds> {
    if b.is_empty() {
        return a;
    }
    Some(a.map_or(b, |a| {
        let (left, top) = (a.x.min(b.x), a.y.min(b.y));
        Bounds::new(
            left,
            top,
            a.right().max(b.right()) - left,
            a.bottom().max(b.bottom()) - top,
        )
    }))
}

impl PartialEq for Primitive {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Quad { quad: a, clip: ca }, Self::Quad { quad: b, clip: cb }) => {
                a == b && ca == cb
            }
            (
                Self::Image {
                    bounds: a,
                    clip: ca,
                    image: ia,
                    opacity: oa,
                },
                Self::Image {
                    bounds: b,
                    clip: cb,
                    image: ib,
                    opacity: ob,
                },
            ) => a == b && ca == cb && Arc::ptr_eq(ia, ib) && oa == ob,
            (
                Self::Mask {
                    bounds: a,
                    clip: ca,
                    image: ia,
                    color: ka,
                },
                Self::Mask {
                    bounds: b,
                    clip: cb,
                    image: ib,
                    color: kb,
                },
            ) => a == b && ca == cb && Arc::ptr_eq(ia, ib) && ka == kb,
            (
                Self::Shadow {
                    shadow: a,
                    clip: ca,
                },
                Self::Shadow {
                    shadow: b,
                    clip: cb,
                },
            ) => a == b && ca == cb,
            (Self::Glow { glow: a, clip: ca }, Self::Glow { glow: b, clip: cb }) => {
                a == b && ca == cb
            }
            (
                Self::BeginGroup {
                    bounds: a,
                    opacity: oa,
                },
                Self::BeginGroup {
                    bounds: b,
                    opacity: ob,
                },
            )
            | (
                Self::EndGroup {
                    bounds: a,
                    opacity: oa,
                },
                Self::EndGroup {
                    bounds: b,
                    opacity: ob,
                },
            ) => a == b && oa == ob,
            _ => false,
        }
    }
}

/// An ordered list of drawing commands for one frame.
///
/// Two scenes are equal when they draw the same primitives, in the same order and clips, at the
/// same scale. Images compare by identity, so scenes that draw equal pixels from separately
/// decoded images differ.
#[derive(Clone, Debug)]
pub struct Scene {
    scale: f32,
    primitives: Vec<Primitive>,
    clips: Vec<Clip>,
    /// Open opacity groups, innermost last: the index of each one's
    /// [`Primitive::BeginGroup`], or `None` for a fully opaque group that needs none.
    groups: Vec<Option<usize>>,
    /// Whether what is being added glides between pixels.
    gliding: bool,
}

impl PartialEq for Scene {
    fn eq(&self, other: &Self) -> bool {
        self.scale.to_bits() == other.scale.to_bits() && self.primitives == other.primitives
    }
}

impl Scene {
    /// An empty scene for a target with `scale` physical pixels per logical pixel.
    ///
    /// Scales that are not finite and positive become 1.
    pub fn new(scale: f32) -> Self {
        Self {
            scale: if scale.is_finite() && scale > 0.0 {
                scale
            } else {
                1.0
            },
            primitives: Vec::new(),
            clips: Vec::new(),
            groups: Vec::new(),
            gliding: false,
        }
    }

    /// Physical pixels per logical pixel.
    pub const fn scale(&self) -> f32 {
        self.scale
    }

    /// Removes every primitive and clip, keeping the allocation for the next frame.
    pub fn clear(&mut self) {
        self.primitives.clear();
        self.clips.clear();
        self.groups.clear();
    }

    /// The number of primitives added.
    pub fn len(&self) -> usize {
        self.primitives.len()
    }

    /// Whether nothing has been added.
    pub fn is_empty(&self) -> bool {
        self.primitives.is_empty()
    }

    /// Where a box at `bounds` with `corners` is drawn: on whole physical pixels.
    ///
    /// Everything added to the scene goes through this, which is [`aligned`] at the scene's scale. Widgets need it to place one shape by
    /// another, such as a knob in its track.
    pub fn aligned(&self, bounds: impl Into<Bounds>, corners: impl Into<Corners>) -> Bounds {
        if self.gliding {
            bounds.into()
        } else {
            aligned(bounds, corners, self.scale)
        }
    }

    /// The width a border or another line `width` logical pixels wide is drawn with: whole
    /// physical pixels, and at least one unless `width` is zero.
    pub fn line_width(&self, width: f32) -> f32 {
        if width > 0.0 {
            whole_pixels(width, self.scale)
        } else {
            0.0
        }
    }

    /// The box `by` inside of one drawn at `bounds` with `corners`, on whole pixels and equally
    /// far from every side: what a border that wide leaves free, or a knob in its track.
    /// [`Bounds::inset`] by the logical length can leave a gap or end up off the middle.
    pub fn inset(&self, bounds: impl Into<Bounds>, corners: impl Into<Corners>, by: f32) -> Bounds {
        let by = self.line_width(by);
        self.aligned(bounds, corners).inset(by, by)
    }

    /// Adds what `paint` draws. While `moves` is set, shapes stay between pixels, so they glide
    /// instead of stepping from pixel to pixel. Their edges are soft meanwhile, so clear `moves`
    /// once they rest.
    pub fn gliding(&mut self, moves: bool, paint: impl FnOnce(&mut Self)) {
        let outer = self.gliding;
        self.gliding |= moves;
        paint(self);
        self.gliding = outer;
    }

    /// Limits later primitives to `bounds`, within any clip already in force.
    pub fn push_clip(&mut self, bounds: impl Into<Bounds>) {
        self.push_rounded_clip(bounds, 0.0);
    }

    /// Limits later primitives to `bounds` with corners rounded to `radius`, within any clip
    /// already in force.
    ///
    /// Each corner of the new clip that sits on the same corner of the clip in force keeps the
    /// larger of the two radii there, so a scroll view in a rounded window stays rounded where
    /// it meets the window's corners. Elsewhere `radius` alone applies.
    pub fn push_rounded_clip(&mut self, bounds: impl Into<Bounds>, radius: f32) {
        let outer = self.current_clip();
        let radius = radius.max(0.0);
        let bounds = bounds.into();
        let bounds = if self.gliding {
            bounds
        } else if radius > 0.0 {
            self.aligned(bounds, radius)
        } else {
            bounds.snapped(self.scale)
        };
        let bounds = outer.bounds.intersect(bounds);
        let (o, b) = (outer.bounds, bounds);
        let same = |a: f32, b: f32| (a - b).abs() < 1.0e-3;
        let (left, top) = (same(b.x, o.x), same(b.y, o.y));
        let (right, bottom) = (same(b.right(), o.right()), same(b.bottom(), o.bottom()));
        let corner = |shared: bool, outer: f32| if shared { radius.max(outer) } else { radius };
        let radii = Corners {
            top_left: corner(left && top, outer.radii.top_left),
            top_right: corner(right && top, outer.radii.top_right),
            bottom_right: corner(right && bottom, outer.radii.bottom_right),
            bottom_left: corner(left && bottom, outer.radii.bottom_left),
        };
        self.clips.push(Clip { bounds, radii });
    }

    /// Restores the clip in force before the matching [`Scene::push_clip`].
    pub fn pop_clip(&mut self) {
        self.clips.pop();
    }

    /// Starts an opacity group: what is drawn until the matching [`Scene::pop_opacity`] draws as
    /// one picture that then blends over what lies below at `opacity`, from 0 to 1. Unlike
    /// fading each primitive, overlapping primitives in the group do not show through each
    /// other, as CSS `opacity` behaves. Groups nest, and their opacities multiply.
    ///
    /// A fully opaque group costs nothing, and a fully transparent one drops what is drawn in
    /// it.
    pub fn push_opacity(&mut self, opacity: f32) {
        let opacity = if opacity.is_nan() {
            1.0
        } else {
            opacity.clamp(0.0, 1.0)
        };
        if opacity >= 1.0 {
            self.groups.push(None);
            return;
        }
        self.groups.push(Some(self.primitives.len()));
        self.primitives.push(Primitive::BeginGroup {
            bounds: Bounds::default(),
            opacity,
        });
    }

    /// Ends the group the matching [`Scene::push_opacity`] started.
    pub fn pop_opacity(&mut self) {
        let Some(Some(begin)) = self.groups.pop() else {
            return;
        };
        let Some(&Primitive::BeginGroup { opacity, .. }) = self.primitives.get(begin) else {
            return;
        };
        let scale = self.scale;
        let area = self.primitives[begin + 1..]
            .iter()
            .fold(None, |area, primitive| {
                union(area, primitive.drawn_area(scale))
            });
        let Some(area) = area.filter(|_| opacity > 0.0) else {
            self.primitives.truncate(begin);
            return;
        };
        let bounds = covering_pixels(area, scale);
        self.primitives[begin] = Primitive::BeginGroup { bounds, opacity };
        self.primitives
            .push(Primitive::EndGroup { bounds, opacity });
    }

    /// The clip rectangle in force.
    pub fn clip(&self) -> Bounds {
        self.current_clip().bounds
    }

    fn current_clip(&self) -> Clip {
        self.clips.last().copied().unwrap_or(Clip::EVERYTHING)
    }

    /// Adds a box.
    pub fn quad(&mut self, quad: Quad) {
        let clip = self.current_clip();
        let quad = Quad {
            bounds: self.aligned(quad.bounds, quad.corner_radii),
            border_width: self.line_width(quad.border_width),
            ..quad
        };
        if quad.bounds.is_empty() || quad.bounds.intersect(clip.bounds).is_empty() {
            return;
        }
        self.primitives.push(Primitive::Quad { quad, clip });
    }

    /// Fills `bounds` with `color`.
    pub fn fill(&mut self, bounds: impl Into<Bounds>, color: Rgba) {
        self.quad(Quad::filled(bounds, color));
    }

    /// Where images are drawn, gliding or not: a soft edge would blur the whole picture.
    fn aligned_image(&self, bounds: Bounds) -> Bounds {
        if (bounds.width - bounds.height).abs() < 1.0e-3 && !bounds.is_empty() {
            bounds.sized_whole(self.scale)
        } else {
            bounds.snapped(self.scale)
        }
    }

    /// Draws `image` stretched over `bounds` at `opacity` from 0 to 1.
    pub fn image(&mut self, bounds: impl Into<Bounds>, image: &Arc<Image>, opacity: f32) {
        let (bounds, clip) = (self.aligned_image(bounds.into()), self.current_clip());
        if bounds.is_empty() || bounds.intersect(clip.bounds).is_empty() {
            return;
        }
        self.primitives.push(Primitive::Image {
            bounds,
            clip,
            image: Arc::clone(image),
            opacity: opacity.clamp(0.0, 1.0),
        });
    }

    /// Draws `color` through the alpha channel of `mask`, stretched over `bounds`.
    pub fn mask(&mut self, bounds: impl Into<Bounds>, mask: &Arc<Image>, color: Rgba) {
        let (bounds, clip) = (self.aligned_image(bounds.into()), self.current_clip());
        if bounds.is_empty() || bounds.intersect(clip.bounds).is_empty() {
            return;
        }
        self.primitives.push(Primitive::Mask {
            bounds,
            clip,
            image: Arc::clone(mask),
            color,
        });
    }

    /// Adds a soft shadow.
    pub fn shadow(&mut self, shadow: Shadow) {
        let clip = self.current_clip();
        let blur = if shadow.blur.is_finite() {
            shadow.blur.max(0.0)
        } else {
            0.0
        };
        let shadow = Shadow {
            bounds: self.aligned(shadow.bounds, shadow.corner_radius),
            ..shadow
        };
        let reach = shadow.bounds.inset(-blur, -blur);
        if shadow.bounds.is_empty() || reach.intersect(clip.bounds).is_empty() {
            return;
        }
        self.primitives.push(Primitive::Shadow {
            shadow: Shadow { blur, ..shadow },
            clip,
        });
    }

    /// Adds light falling on a box. A light whose position or radius is not finite, or that
    /// reaches nothing, adds nothing.
    pub fn glow(&mut self, glow: Glow) {
        let clip = self.current_clip();
        let glow = Glow {
            bounds: self.aligned(glow.bounds, glow.corner_radii),
            edge: self.line_width(glow.edge),
            ..glow
        };
        let finite = [glow.x, glow.y, glow.radius].iter().all(|v| v.is_finite());
        if !finite
            || glow.radius <= 0.0
            || glow.color.alpha <= 0.0
            || glow.lit_area().intersect(clip.bounds).is_empty()
        {
            return;
        }
        self.primitives.push(Primitive::Glow { glow, clip });
    }

    /// Draws a shaped line with its line box's top-left corner at `(x, y)`.
    ///
    /// The line box's origin snaps to the nearest physical pixel so glyphs stay sharp.
    pub fn text(&mut self, line: &ShapedLine, x: f32, y: f32, color: Rgba) {
        self.draw_glyphs(line.glyphs(), line.scale(), x, y, color);
    }

    /// Draws a laid-out text block with its top-left corner at `(x, y)`.
    ///
    /// The origin snaps to the nearest physical pixel so glyphs stay sharp.
    pub fn text_layout(&mut self, layout: &TextLayout, x: f32, y: f32, color: Rgba) {
        self.draw_glyphs(layout.glyphs(), layout.scale(), x, y, color);
    }

    fn draw_glyphs(&mut self, glyphs: &[ShapedGlyph], scale: f32, x: f32, y: f32, color: Rgba) {
        let (origin_x, origin_y) = ((x * scale).round(), (y * scale).round());
        for glyph in glyphs {
            let bounds = Bounds::new(
                (origin_x + physical(glyph.x)) / scale,
                (origin_y + physical(glyph.y)) / scale,
                crate::geometry::coordinate(glyph.image.width()) / scale,
                crate::geometry::coordinate(glyph.image.height()) / scale,
            );
            if glyph.mask {
                self.mask(bounds, &glyph.image, color);
            } else {
                self.image(bounds, &glyph.image, color.alpha);
            }
        }
    }

    pub(crate) fn primitives(&self) -> &[Primitive] {
        &self.primitives
    }
}

impl Default for Scene {
    fn default() -> Self {
        Self::new(1.0)
    }
}

#[expect(
    clippy::cast_precision_loss,
    reason = "glyph offsets stay far below f32's exact integer range"
)]
fn physical(value: i32) -> f32 {
    value as f32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::rgba;

    #[test]
    fn clips_nest_and_cull_hidden_primitives() {
        let mut scene = Scene::new(2.0);
        scene.push_clip(Bounds::new(0.0, 0.0, 10.0, 10.0));
        scene.push_clip(Bounds::new(5.0, 5.0, 10.0, 10.0));
        assert_eq!(scene.clip(), Bounds::new(5.0, 5.0, 5.0, 5.0));
        scene.fill(Bounds::new(20.0, 20.0, 4.0, 4.0), rgba(0xff00_00ff));
        assert!(scene.is_empty(), "outside the clip");
        scene.fill(Bounds::new(6.0, 6.0, 4.0, 4.0), rgba(0xff00_00ff));
        scene.pop_clip();
        scene.pop_clip();
        assert_eq!(scene.clip(), Bounds::EVERYTHING);
        assert_eq!(scene.len(), 1);
        scene.clear();
        assert!(scene.is_empty());
    }

    #[test]
    fn nested_clips_keep_the_rounding_of_corners_they_share() {
        let mut scene = Scene::new(1.0);
        scene.push_rounded_clip(Bounds::new(0.0, 0.0, 100.0, 100.0), 9.0);
        // A scroll view below a title bar shares only the window's bottom corners.
        scene.push_clip(Bounds::new(0.0, 40.0, 100.0, 60.0));
        let clip = scene.current_clip();
        assert_eq!(
            clip.radii,
            Corners {
                top_left: 0.0,
                top_right: 0.0,
                bottom_right: 9.0,
                bottom_left: 9.0,
            }
        );
        // A smaller rounded clip in the corner keeps the larger radius there.
        scene.push_rounded_clip(Bounds::new(50.0, 50.0, 50.0, 50.0), 4.0);
        let clip = scene.current_clip();
        assert_eq!(
            clip.radii,
            Corners {
                top_left: 4.0,
                top_right: 4.0,
                bottom_right: 9.0,
                bottom_left: 4.0,
            }
        );
        scene.pop_clip();
        scene.pop_clip();
        scene.push_clip(Bounds::new(10.0, 10.0, 20.0, 20.0));
        assert!(scene.current_clip().is_square(), "away from every corner");
    }

    /// `value` in physical pixels, which has to be a whole number.
    fn whole(value: f32, scale: f32) -> f32 {
        let pixels = value * scale;
        assert!((pixels - pixels.round()).abs() < 1.0e-3, "{pixels} pixels");
        pixels.round()
    }

    #[test]
    fn everything_lands_on_whole_pixels_at_every_scale() {
        // The scales compositors offer are multiples of 1/120.
        for steps in 120..=360_u16 {
            let scale = f32::from(steps) / 120.0;
            for at in 0..60_u16 {
                let (x, y) = (f32::from(at) * 1.5, f32::from(at) + 0.3);
                let mut scene = Scene::new(scale);
                let bounds = Bounds::new(x, y, 41.0, 28.0);
                scene.quad(
                    Quad::filled(bounds, rgba(0xffff_ffff))
                        .rounded(6.0)
                        .border(1.0, rgba(0xff)),
                );
                scene.push_rounded_clip(bounds, 6.0);
                scene.fill(bounds, rgba(0xffff_ffff));
                for primitive in scene.primitives() {
                    let Primitive::Quad { quad, clip } = primitive else {
                        panic!("only boxes were added");
                    };
                    assert_eq!(quad.bounds, scene.aligned(bounds, 6.0), "{scale} {at}");
                    let drawn = if clip.bounds == Bounds::EVERYTHING {
                        quad.bounds
                    } else {
                        clip.bounds
                    };
                    for edge in [drawn.x, drawn.y, drawn.right(), drawn.bottom()] {
                        whole(edge, scale);
                    }
                    whole(quad.border_width, scale);
                }
            }
        }
    }

    #[test]
    fn neighbors_meet_and_shapes_without_neighbors_keep_their_size() {
        for scale in [1.0, 1.1, 1.2, 1.25, 1.5, 1.75, 2.0, 2.25] {
            let scene = Scene::new(scale);
            let mut lines = Vec::new();
            for at in 0..40_u16 {
                let at = f32::from(at);
                let upper = scene.aligned(Bounds::new(0.0, at, 80.0, 28.0), 0.0);
                let lower = scene.aligned(Bounds::new(0.0, at + 28.0, 80.0, 28.0), 6.0);
                assert_eq!(
                    whole(upper.bottom(), scale),
                    whole(lower.y, scale),
                    "a seam at {at}, {scale}x"
                );
                let circle = scene.aligned(Bounds::new(at * 0.7, at, 18.0, 18.0), 9.0);
                assert_eq!(whole(circle.width, scale), whole(circle.height, scale));
                let checkbox = scene.aligned(Bounds::new(at * 0.7, at, 18.0, 18.0), 4.0);
                assert_eq!(checkbox.width.to_bits(), circle.width.to_bits());
                let line = scene.aligned(Bounds::new(0.0, at, 80.0, 1.0), 0.0);
                lines.push(whole(line.height, scale));
            }
            assert!(
                lines.windows(2).all(|pair| (pair[0] - pair[1]).abs() < 0.5),
                "lines of different thickness at {scale}x: {lines:?}"
            );
        }
    }

    #[test]
    fn what_is_inside_a_border_meets_it() {
        for scale in [1.0, 1.2, 1.25, 1.5, 1.75, 2.0] {
            let scene = Scene::new(scale);
            for at in 0..40_u16 {
                let outer = Bounds::new(f32::from(at), 7.0, 120.0, 60.0);
                let inner = scene.inset(outer, 10.0, 1.0);
                let outer = scene.aligned(outer, 10.0);
                let line = whole(scene.line_width(1.0), scale);
                assert!(line >= 1.0);
                assert_eq!(whole(inner.x, scale) - whole(outer.x, scale), line);
                assert_eq!(
                    whole(outer.right(), scale) - whole(inner.right(), scale),
                    line
                );
                // Drawing it doesn't move it again.
                assert_eq!(
                    whole(scene.aligned(inner, 9.0).x, scale),
                    whole(inner.x, scale)
                );
            }
        }
    }

    #[test]
    fn a_gliding_shape_stays_between_pixels_and_the_next_one_doesnt() {
        let mut scene = Scene::new(1.0);
        let bounds = Bounds::new(3.4, 5.0, 8.0, 8.0);
        scene.gliding(true, |scene| scene.fill(bounds, rgba(0xffff_ffff)));
        scene.fill(bounds, rgba(0xffff_ffff));
        let drawn: Vec<f32> = scene
            .primitives()
            .iter()
            .map(|primitive| primitive.drawn_area(1.0).x)
            .collect();
        assert_eq!(drawn, [3.4, 3.0]);
    }

    #[test]
    fn invalid_scales_become_one() {
        assert!((Scene::new(f32::NAN).scale() - 1.0).abs() < f32::EPSILON);
        assert!((Scene::new(-2.0).scale() - 1.0).abs() < f32::EPSILON);
        assert!((Scene::new(1.5).scale() - 1.5).abs() < f32::EPSILON);
    }

    #[test]
    fn scenes_with_the_same_primitives_are_equal() {
        let image = Arc::new(Image::from_rgba(1, 1, vec![255; 4]).expect("a valid image"));
        let paint = |scene: &mut Scene, image: &Arc<Image>| {
            scene.clear();
            scene.fill(Bounds::new(0.0, 0.0, 4.0, 4.0), rgba(0xff00_00ff));
            scene.image(Bounds::new(4.0, 0.0, 4.0, 4.0), image, 1.0);
        };
        let (mut a, mut b) = (Scene::new(2.0), Scene::new(2.0));
        paint(&mut a, &image);
        paint(&mut b, &image);
        assert_eq!(a, b);
        assert_ne!(a, Scene::new(2.0));
        let mut scaled = Scene::new(1.0);
        paint(&mut scaled, &image);
        assert_ne!(a, scaled, "another scale");
        let copy = Arc::new(Image::from_rgba(1, 1, vec![255; 4]).expect("a valid image"));
        paint(&mut b, &copy);
        assert_ne!(a, b, "images compare by identity");
        b.clear();
        b.fill(Bounds::new(0.0, 0.0, 4.0, 4.0), rgba(0x00ff_00ff));
        b.image(Bounds::new(4.0, 0.0, 4.0, 4.0), &image, 1.0);
        assert_ne!(a, b, "another color");
    }
}
