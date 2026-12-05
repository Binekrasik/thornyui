//! A display list of rounded boxes, images and text, drawn in order by the renderer.
//!
//! Positions are logical pixels; the scene's scale maps them to the target's physical pixels.
//! Later primitives draw over earlier ones.
use crate::{
    Rgba,
    geometry::Bounds,
    images::Image,
    text::{ShapedGlyph, ShapedLine, TextLayout},
};
use std::sync::Arc;

/// A filled, optionally outlined, optionally rounded box.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Quad {
    /// Where the box sits.
    pub bounds: Bounds,
    /// Interior color.
    pub fill: Rgba,
    /// Outline color, drawn inside the bounds over the fill.
    pub border_color: Rgba,
    /// Outline width in logical pixels; zero draws none.
    pub border_width: f32,
    /// Corner radius in logical pixels, limited to half the shorter side.
    pub corner_radius: f32,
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

    /// The box with corners rounded to `radius`.
    #[must_use]
    pub const fn rounded(mut self, radius: f32) -> Self {
        self.corner_radius = radius;
        self
    }
}

/// One drawing command with the clip in force when it was added.
#[derive(Clone, Debug)]
pub(crate) enum Primitive {
    Quad {
        quad: Quad,
        clip: Bounds,
    },
    Image {
        bounds: Bounds,
        clip: Bounds,
        image: Arc<Image>,
        opacity: f32,
    },
    Mask {
        bounds: Bounds,
        clip: Bounds,
        image: Arc<Image>,
        color: Rgba,
    },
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
    clips: Vec<Bounds>,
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
    }

    /// The number of primitives added.
    pub fn len(&self) -> usize {
        self.primitives.len()
    }

    /// Whether nothing has been added.
    pub fn is_empty(&self) -> bool {
        self.primitives.is_empty()
    }

    /// Limits later primitives to `bounds`, within any clip already in force.
    pub fn push_clip(&mut self, bounds: impl Into<Bounds>) {
        let clip = self.clip().intersect(bounds.into());
        self.clips.push(clip);
    }

    /// Restores the clip in force before the matching [`Scene::push_clip`].
    pub fn pop_clip(&mut self) {
        self.clips.pop();
    }

    /// The clip in force.
    pub fn clip(&self) -> Bounds {
        self.clips.last().copied().unwrap_or(Bounds::EVERYTHING)
    }

    /// Adds a box.
    pub fn quad(&mut self, quad: Quad) {
        let clip = self.clip();
        if quad.bounds.is_empty() || quad.bounds.intersect(clip).is_empty() {
            return;
        }
        self.primitives.push(Primitive::Quad { quad, clip });
    }

    /// Fills `bounds` with `color`.
    pub fn fill(&mut self, bounds: impl Into<Bounds>, color: Rgba) {
        self.quad(Quad::filled(bounds, color));
    }

    /// Draws `image` stretched over `bounds` at `opacity` from 0 to 1.
    pub fn image(&mut self, bounds: impl Into<Bounds>, image: &Arc<Image>, opacity: f32) {
        let (bounds, clip) = (bounds.into(), self.clip());
        if bounds.is_empty() || bounds.intersect(clip).is_empty() {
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
        let (bounds, clip) = (bounds.into(), self.clip());
        if bounds.is_empty() || bounds.intersect(clip).is_empty() {
            return;
        }
        self.primitives.push(Primitive::Mask {
            bounds,
            clip,
            image: Arc::clone(mask),
            color,
        });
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
