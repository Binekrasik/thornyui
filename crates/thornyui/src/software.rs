//! Draws scenes with the CPU, for machines without a working graphics device and for programs
//! that must not depend on one.
//!
//! The output matches what [`Renderer`](crate::Renderer) draws into a non-sRGB target: boxes
//! are the same signed-distance shapes with the same anti-aliasing, images are sampled
//! bilinearly, and colors blend as premultiplied sRGB values. It is a fallback: it costs a few
//! milliseconds for a typical window and grows with the area the scene covers.
use crate::{
    Rgba,
    geometry::Bounds,
    images::Image,
    scene::{Primitive, Quad, Scene},
};

/// The byte order of a pixel in an output buffer. Both are premultiplied and 8 bits a channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelOrder {
    /// Red, green, blue, alpha.
    Rgba,
    /// Blue, green, red, alpha: Wayland's and DRM's `ARGB8888` on little-endian machines.
    Bgra,
}

impl ChannelOrder {
    const fn red(self) -> usize {
        match self {
            Self::Rgba => 0,
            Self::Bgra => 2,
        }
    }

    const fn blue(self) -> usize {
        match self {
            Self::Rgba => 2,
            Self::Bgra => 0,
        }
    }
}

/// The largest side [`render`] draws, in pixels.
pub const MAX_SIDE: u32 = 16_384;

/// Draws `scene` over `background` into a new `width` × `height` image, or `None` when a side
/// is zero or above [`MAX_SIDE`].
pub fn render(scene: &Scene, width: u32, height: u32, background: Rgba) -> Option<Image> {
    let len = buffer_len(width, height)?;
    let mut pixels = vec![0; len];
    render_into(
        scene,
        width,
        height,
        background,
        &mut pixels,
        ChannelOrder::Rgba,
    )
    .then_some(())?;
    Image::from_premultiplied_rgba(width, height, pixels)
}

/// Draws `scene` over `background` into `out`, rows of `width` premultiplied pixels in `order`
/// from the top. Returns `false`, drawing nothing, when `out` does not hold exactly `width` ×
/// `height` pixels or a side is zero or above [`MAX_SIDE`].
pub fn render_into(
    scene: &Scene,
    width: u32,
    height: u32,
    background: Rgba,
    out: &mut [u8],
    order: ChannelOrder,
) -> bool {
    if buffer_len(width, height) != Some(out.len()) {
        return false;
    }
    let clear = premultiplied(background);
    for pixel in out.as_chunks_mut::<4>().0 {
        store(pixel, clear, order);
    }
    let mut canvas = Canvas {
        out,
        width,
        height,
        order,
        scale: scene.scale(),
    };
    for primitive in scene.primitives() {
        match primitive {
            Primitive::Quad { quad, clip } => canvas.quad(quad, *clip),
            Primitive::Image {
                bounds,
                clip,
                image,
                opacity,
            } => canvas.image(*bounds, *clip, image, *opacity),
            Primitive::Mask {
                bounds,
                clip,
                image,
                color,
            } => canvas.mask(*bounds, *clip, image, *color),
        }
    }
    true
}

fn buffer_len(width: u32, height: u32) -> Option<usize> {
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
        return None;
    }
    usize::try_from(u64::from(width) * u64::from(height) * 4).ok()
}

struct Canvas<'a> {
    out: &'a mut [u8],
    width: u32,
    height: u32,
    order: ChannelOrder,
    scale: f32,
}

/// The pixel columns or rows from `start` to `end`, physical coordinates, that lie in
/// `0..limit`. Pixels whose centers fall inside are drawn.
fn span(start: f32, end: f32, limit: u32) -> std::ops::Range<u32> {
    let clamp = |value: f32| {
        if value.is_nan() {
            0
        } else {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "clamped to 0..=limit first"
            )]
            let value = value.clamp(0.0, crate::geometry::coordinate(limit)) as u32;
            value
        }
    };
    clamp((start - 0.5).ceil())..clamp((end - 0.5).ceil())
}

impl Canvas<'_> {
    /// The physical pixels inside `bounds` and `clip` and the canvas, calling `paint` with each
    /// pixel's center relative to the physical top-left corner of `bounds`; `paint` returns the
    /// premultiplied color to draw over the pixel.
    fn each(&mut self, bounds: Bounds, clip: Bounds, mut paint: impl FnMut(f32, f32) -> [f32; 4]) {
        let scale = self.scale;
        let area = bounds.intersect(clip);
        if area.is_empty() {
            return;
        }
        let (left, top) = (bounds.x * scale, bounds.y * scale);
        let columns = span(area.x * scale, area.right() * scale, self.width);
        let rows = span(area.y * scale, area.bottom() * scale, self.height);
        let stride = self.width as usize;
        for y in rows {
            let center_y = crate::geometry::coordinate(y) + 0.5 - top;
            for x in columns.clone() {
                let center_x = crate::geometry::coordinate(x) + 0.5 - left;
                let color = paint(center_x, center_y);
                if color[3] <= 0.0 {
                    continue;
                }
                let index = (y as usize * stride + x as usize) * 4;
                let Some(pixel) = self
                    .out
                    .get_mut(index..index + 4)
                    .and_then(|pixel| pixel.as_chunks_mut::<4>().0.first_mut())
                else {
                    continue;
                };
                let below = load(*pixel, self.order);
                let keep = 1.0 - color[3];
                store(
                    pixel,
                    [
                        color[0] + below[0] * keep,
                        color[1] + below[1] * keep,
                        color[2] + below[2] * keep,
                        color[3] + below[3] * keep,
                    ],
                    self.order,
                );
            }
        }
    }

    fn quad(&mut self, quad: &Quad, clip: Bounds) {
        let scale = self.scale;
        let half = (
            quad.bounds.width * scale * 0.5,
            quad.bounds.height * scale * 0.5,
        );
        let radius = (quad.corner_radius * scale)
            .min(half.0.min(half.1))
            .max(0.0);
        let border = quad.border_width * scale;
        let fill = premultiplied(quad.fill);
        let border_color = premultiplied(quad.border_color);
        let inner_half = (half.0 - border, half.1 - border);
        let inner_radius = (radius - border).max(0.0);
        self.each(quad.bounds, clip, |x, y| {
            let point = (x - half.0, y - half.1);
            let outer = (0.5 - rounded_box(point, half, radius)).clamp(0.0, 1.0);
            if outer <= 0.0 {
                return [0.0; 4];
            }
            let filled = fill.map(|channel| channel * outer);
            if border <= 0.0 {
                return filled;
            }
            let inner = if inner_half.0 > 0.0 && inner_half.1 > 0.0 {
                (0.5 - rounded_box(point, inner_half, inner_radius)).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let edge = (outer - inner).max(0.0);
            let ring = border_color.map(|channel| channel * edge);
            let keep = 1.0 - ring[3];
            [
                ring[0] + filled[0] * keep,
                ring[1] + filled[1] * keep,
                ring[2] + filled[2] * keep,
                ring[3] + filled[3] * keep,
            ]
        });
    }

    fn image(&mut self, bounds: Bounds, clip: Bounds, image: &Image, opacity: f32) {
        let scale = self.scale;
        let size = (bounds.width * scale, bounds.height * scale);
        self.each(bounds, clip, |x, y| {
            sample(image, x / size.0, y / size.1).map(|channel| channel * opacity)
        });
    }

    fn mask(&mut self, bounds: Bounds, clip: Bounds, image: &Image, color: Rgba) {
        let scale = self.scale;
        let size = (bounds.width * scale, bounds.height * scale);
        let color = premultiplied(color);
        self.each(bounds, clip, |x, y| {
            let alpha = sample(image, x / size.0, y / size.1)[3];
            color.map(|channel| channel * alpha)
        });
    }
}

/// The signed distance from `point` to a box of `half` size centered on the origin with corners
/// of `radius`; negative inside.
fn rounded_box(point: (f32, f32), half: (f32, f32), radius: f32) -> f32 {
    let q = (
        point.0.abs() - half.0 + radius,
        point.1.abs() - half.1 + radius,
    );
    let outside = q.0.max(0.0).hypot(q.1.max(0.0));
    outside + q.0.max(q.1).min(0.0) - radius
}

/// The premultiplied color of `image` at `(u, v)`, from 0 to 1 across it, interpolated between
/// the four nearest pixels and clamped at the edges.
fn sample(image: &Image, u: f32, v: f32) -> [f32; 4] {
    let (width, height) = (image.width(), image.height());
    let column = u * crate::geometry::coordinate(width) - 0.5;
    let row = v * crate::geometry::coordinate(height) - 0.5;
    let (left, top) = (column.floor(), row.floor());
    let (across, down) = (column - left, row - top);
    let texel = |column: f32, row: f32| -> [f32; 4] {
        let clamp = |value: f32, limit: u32| {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "clamped to the image first"
            )]
            let value = value.clamp(0.0, crate::geometry::coordinate(limit - 1)) as u32;
            value
        };
        let [red, green, blue, alpha] = image
            .pixel(clamp(column, width), clamp(row, height))
            .unwrap_or([0; 4]);
        let alpha = f32::from(alpha) / 255.0;
        [
            f32::from(red) / 255.0 * alpha,
            f32::from(green) / 255.0 * alpha,
            f32::from(blue) / 255.0 * alpha,
            alpha,
        ]
    };
    let (top_left, top_right) = (texel(left, top), texel(left + 1.0, top));
    let (bottom_left, bottom_right) = (texel(left, top + 1.0), texel(left + 1.0, top + 1.0));
    std::array::from_fn(|channel| {
        let upper = top_left[channel] + (top_right[channel] - top_left[channel]) * across;
        let lower = bottom_left[channel] + (bottom_right[channel] - bottom_left[channel]) * across;
        upper + (lower - upper) * down
    })
}

fn premultiplied(color: Rgba) -> [f32; 4] {
    let alpha = color.alpha.clamp(0.0, 1.0);
    [
        color.red.clamp(0.0, 1.0) * alpha,
        color.green.clamp(0.0, 1.0) * alpha,
        color.blue.clamp(0.0, 1.0) * alpha,
        alpha,
    ]
}

fn load(pixel: [u8; 4], order: ChannelOrder) -> [f32; 4] {
    [
        f32::from(pixel[order.red()]) / 255.0,
        f32::from(pixel[1]) / 255.0,
        f32::from(pixel[order.blue()]) / 255.0,
        f32::from(pixel[3]) / 255.0,
    ]
}

fn store(pixel: &mut [u8; 4], color: [f32; 4], order: ChannelOrder) {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to 0..=1 before scaling"
    )]
    let byte = |channel: f32| (channel.clamp(0.0, 1.0) * 255.0).round() as u8;
    pixel[order.red()] = byte(color[0]);
    pixel[1] = byte(color[1]);
    pixel[order.blue()] = byte(color[2]);
    pixel[3] = byte(color[3]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::rgba;
    use std::sync::Arc;

    #[test]
    fn boxes_fill_their_pixels_and_respect_the_clip() {
        let mut scene = Scene::new(2.0);
        scene.fill(Bounds::new(1.0, 1.0, 2.0, 2.0), rgba(0xff00_00ff));
        scene.push_clip(Bounds::new(0.0, 0.0, 4.0, 0.5));
        scene.fill(Bounds::new(0.0, 0.0, 4.0, 4.0), rgba(0x0000_ffff));
        scene.pop_clip();
        let image = render(&scene, 8, 8, rgba(0x0000_0000)).expect("a valid size");
        assert_eq!(image.pixel(3, 3), Some([255, 0, 0, 255]), "inside the box");
        assert_eq!(image.pixel(1, 1), Some([0, 0, 0, 0]), "outside the box");
        assert_eq!(image.pixel(5, 0), Some([0, 0, 255, 255]), "inside the clip");
        assert_eq!(image.pixel(5, 1), Some([0, 0, 0, 0]), "below the clip");
    }

    #[test]
    fn rounded_corners_and_borders_are_anti_aliased() {
        let mut scene = Scene::new(1.0);
        scene.quad(
            Quad::filled(Bounds::new(0.0, 0.0, 20.0, 20.0), rgba(0xffff_ffff))
                .rounded(10.0)
                .border(2.0, rgba(0x0000_00ff)),
        );
        let image = render(&scene, 20, 20, rgba(0x0000_0000)).expect("a valid size");
        assert_eq!(
            image.pixel(0, 0).map(|p| p[3]),
            Some(0),
            "the corner is cut"
        );
        assert_eq!(image.pixel(10, 10), Some([255, 255, 255, 255]));
        assert_eq!(image.pixel(10, 1), Some([0, 0, 0, 255]), "the border");
        let edge = image.pixel(2, 3).expect("inside").map(u32::from);
        assert!(
            edge[3] > 0 && edge[3] < 255,
            "a partly covered pixel {edge:?}"
        );
    }

    #[test]
    fn translucent_colors_blend_over_the_background() {
        let mut scene = Scene::new(1.0);
        scene.fill(Bounds::new(0.0, 0.0, 1.0, 1.0), rgba(0xffff_ff80));
        let image = render(&scene, 1, 1, rgba(0x0000_00ff)).expect("a valid size");
        assert_eq!(image.pixel(0, 0), Some([128, 128, 128, 255]));
    }

    #[test]
    fn images_and_masks_draw_their_pixels() {
        let image = Arc::new(
            Image::from_rgba(2, 1, vec![255, 0, 0, 255, 0, 255, 0, 255]).expect("a valid image"),
        );
        let mut scene = Scene::new(1.0);
        scene.image(Bounds::new(0.0, 0.0, 2.0, 1.0), &image, 1.0);
        scene.mask(Bounds::new(0.0, 1.0, 2.0, 1.0), &image, rgba(0x0000_ffff));
        let drawn = render(&scene, 2, 2, rgba(0x0000_0000)).expect("a valid size");
        assert_eq!(drawn.pixel(0, 0), Some([255, 0, 0, 255]));
        assert_eq!(drawn.pixel(1, 0), Some([0, 255, 0, 255]));
        assert_eq!(drawn.pixel(0, 1), Some([0, 0, 255, 255]));
    }

    #[test]
    fn wrong_buffers_and_sizes_draw_nothing() {
        let scene = Scene::new(1.0);
        let mut small = [0_u8; 12];
        assert!(!render_into(
            &scene,
            2,
            2,
            Rgba::TRANSPARENT,
            &mut small,
            ChannelOrder::Bgra
        ));
        assert!(render(&scene, 0, 4, Rgba::TRANSPARENT).is_none());
        assert!(render(&scene, MAX_SIDE + 1, 1, Rgba::TRANSPARENT).is_none());
        let mut exact = [0_u8; 4];
        assert!(render_into(
            &scene,
            1,
            1,
            rgba(0x1020_30ff),
            &mut exact,
            ChannelOrder::Bgra
        ));
        assert_eq!(exact, [0x30, 0x20, 0x10, 0xff]);
    }
}
