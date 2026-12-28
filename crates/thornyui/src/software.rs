//! Draws scenes with the CPU, for machines without a working graphics device and for programs
//! that must not depend on one.
//!
//! The output matches what [`Renderer`](crate::Renderer) draws into a non-sRGB target: boxes,
//! gradients, rounded clips, shadows and glows use the same signed-distance and Gaussian formulas with
//! the same anti-aliasing, images are sampled bilinearly, and colors blend as premultiplied sRGB
//! values.
//!
//! Its cost grows with the area it draws: under a millisecond for a typical window on a desktop
//! processor, less where whole boxes cover pixels opaquely. [`damage`] and [`render_region`]
//! redraw only the pixels that changed since an earlier scene, which costs little more than
//! the changed area.
use crate::{
    Rgba,
    geometry::{Bounds, Rect},
    images::Image,
    scene::{Clip, Glow, Primitive, Quad, Scene, Shadow, snapped},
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
    let everything = Rect::new(0, 0, width, height);
    render_region(scene, width, height, background, out, order, everything)
}

/// [`render_into`] for the pixels inside `region` only, physical pixels from the top-left
/// corner; the rest of `out` keeps what it holds. The part of `region` outside the image is
/// ignored.
///
/// When `out` holds another scene drawn at the same size, drawing [`damage`] between the two
/// scenes leaves the same pixels as drawing the whole new scene, at a cost that grows with the
/// region's area instead of the image's.
pub fn render_region(
    scene: &Scene,
    width: u32,
    height: u32,
    background: Rgba,
    out: &mut [u8],
    order: ChannelOrder,
    region: Rect,
) -> bool {
    Canvas::new(out, width, height, order, scene.scale(), region, true)
        .is_some_and(|mut canvas| canvas.draw(scene, background))
}

/// The physical pixels of a `width` × `height` image that may differ between drawing `before`
/// and drawing `after`, or `None` when both draw the same pixels.
///
/// Primitives that both scenes start or end with in common draw the same; the others' areas,
/// cut by their clips, make up the damage. Scenes at different scales damage everything. The
/// result is a covering rectangle, so changes far apart damage what lies between them too.
pub fn damage(before: &Scene, after: &Scene, width: u32, height: u32) -> Option<Rect> {
    let everything = Rect::new(0, 0, width, height);
    if before.scale().to_bits() != after.scale().to_bits() {
        return (!everything.is_empty()).then_some(everything);
    }
    let (old, new) = (before.primitives(), after.primitives());
    let prefix = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let (old, new) = (&old[prefix..], &new[prefix..]);
    let suffix = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let changed = old[..old.len() - suffix]
        .iter()
        .chain(&new[..new.len() - suffix]);
    let scale = after.scale();
    let mut area: Option<(u32, u32, u32, u32)> = None;
    for primitive in changed {
        let Some(pixels) = pixel_area(primitive.drawn_area(scale), scale, everything) else {
            continue;
        };
        area = Some(area.map_or(pixels, |(left, top, right, bottom)| {
            (
                left.min(pixels.0),
                top.min(pixels.1),
                right.max(pixels.2),
                bottom.max(pixels.3),
            )
        }));
    }
    area.map(|(left, top, right, bottom)| Rect::new(left, top, right - left, bottom - top))
}

/// The physical pixels, as left, top, right and bottom edges inside `limit`, that a primitive
/// drawing in logical `area` may touch, or `None` when there are none.
fn pixel_area(area: Bounds, scale: f32, limit: Rect) -> Option<(u32, u32, u32, u32)> {
    let edge = |value: f32, low: u32, high: u32| {
        let value = value.clamp(
            crate::geometry::coordinate(low),
            crate::geometry::coordinate(high),
        );
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped to low..=high first"
        )]
        let value = value as u32;
        value
    };
    if area.is_empty() || !area.x.is_finite() || !area.y.is_finite() {
        return None;
    }
    let left = edge((area.x * scale).floor(), limit.x, limit.right());
    let right = edge((area.right() * scale).ceil(), limit.x, limit.right());
    let top = edge((area.y * scale).floor(), limit.y, limit.bottom());
    let bottom = edge((area.bottom() * scale).ceil(), limit.y, limit.bottom());
    (left < right && top < bottom).then_some((left, top, right, bottom))
}

fn buffer_len(width: u32, height: u32) -> Option<usize> {
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
        return None;
    }
    usize::try_from(u64::from(width) * u64::from(height) * 4).ok()
}

struct Canvas<'a> {
    out: &'a mut [u8],
    /// Pixels per row of `out`.
    width: u32,
    /// The pixels this pass draws; it is inside the image.
    region: Rect,
    order: ChannelOrder,
    scale: f32,
    /// Whether to take the shortcuts for opaque pixels, solid boxes and unscaled masks. Off,
    /// every pixel goes through the general formulas, which tests compare the shortcuts with.
    fast: bool,
}

/// An opacity group being drawn: the pixels it covers and what they held before it.
struct Group {
    rows: std::ops::Range<u32>,
    columns: std::ops::Range<u32>,
    /// The covered pixels before the group, row by row.
    below: Vec<[u8; 4]>,
    opacity: f32,
}

/// The pixel columns or rows from `start` to `end`, physical coordinates, that lie in
/// `low..high`. Pixels whose centers fall inside are drawn.
fn span(start: f32, end: f32, low: u32, high: u32) -> std::ops::Range<u32> {
    let clamp = |value: f32| {
        if value.is_nan() {
            low
        } else {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "clamped to low..=high first"
            )]
            let value = value.clamp(
                crate::geometry::coordinate(low),
                crate::geometry::coordinate(high),
            ) as u32;
            value
        }
    };
    clamp((start - 0.5).ceil())..clamp((end - 0.5).ceil())
}

impl<'a> Canvas<'a> {
    /// A canvas over `out`, a `width` × `height` image, drawing inside `region`; `None` when
    /// `out` has the wrong length or a side is zero or above [`MAX_SIDE`].
    fn new(
        out: &'a mut [u8],
        width: u32,
        height: u32,
        order: ChannelOrder,
        scale: f32,
        region: Rect,
        fast: bool,
    ) -> Option<Self> {
        (buffer_len(width, height) == Some(out.len())).then(|| Self {
            out,
            width,
            region: region.clamped_to(Rect::new(0, 0, width, height)),
            order,
            scale,
            fast,
        })
    }

    /// Clears the region to `background` and draws `scene` in it.
    fn draw(&mut self, scene: &Scene, background: Rgba) -> bool {
        let clear = bytes(premultiplied(background), self.order);
        let (rows, columns) = (
            self.region.y..self.region.bottom(),
            self.region.x..self.region.right(),
        );
        for y in rows {
            self.row(y, &columns).fill(clear);
        }
        let mut groups = Vec::new();
        for primitive in scene.primitives() {
            match primitive {
                Primitive::BeginGroup { bounds, opacity } => {
                    groups.push(self.begin_group(*bounds, *opacity));
                }
                Primitive::EndGroup { .. } => {
                    if let Some(group) = groups.pop() {
                        self.end_group(group);
                    }
                }
                Primitive::Quad { quad, clip } => self.quad(quad, *clip),
                Primitive::Shadow { shadow, clip } => self.shadow(shadow, *clip),
                Primitive::Glow { glow, clip } => self.glow(glow, *clip),
                Primitive::Image {
                    bounds,
                    clip,
                    image,
                    opacity,
                } => self.image(*bounds, *clip, image, *opacity),
                Primitive::Mask {
                    bounds,
                    clip,
                    image,
                    color,
                } => self.mask(*bounds, *clip, image, *color),
            }
        }
        true
    }

    /// Starts drawing an opacity group over `bounds`: keeps the pixels there and clears them,
    /// so the group draws into transparent pixels.
    fn begin_group(&mut self, bounds: Bounds, opacity: f32) -> Group {
        let Some((rows, columns)) = self.pixels(bounds) else {
            return Group {
                rows: 0..0,
                columns: 0..0,
                below: Vec::new(),
                opacity,
            };
        };
        let mut below = Vec::with_capacity(rows.len() * columns.len());
        for y in rows.clone() {
            let row = self.row(y, &columns);
            below.extend_from_slice(row);
            row.fill([0; 4]);
        }
        Group {
            rows,
            columns,
            below,
            opacity,
        }
    }

    /// Blends what the group drew over the pixels it kept, at its opacity.
    fn end_group(&mut self, group: Group) {
        let order = self.order;
        let mut below = group.below.chunks_exact(group.columns.len().max(1));
        for y in group.rows {
            let (row, kept) = (self.row(y, &group.columns), below.next().unwrap_or(&[]));
            for (pixel, &kept) in row.iter_mut().zip(kept) {
                let drawn = load(*pixel, order).map(|channel| channel * group.opacity);
                *pixel = kept;
                blend(pixel, drawn, order);
            }
        }
    }

    /// The rows and columns of the region's pixels whose centers lie in `area`, logical
    /// coordinates; `None` when there are none.
    fn pixels(&self, area: Bounds) -> Option<(std::ops::Range<u32>, std::ops::Range<u32>)> {
        if area.is_empty() {
            return None;
        }
        let scale = self.scale;
        let region = self.region;
        let columns = span(
            area.x * scale,
            area.right() * scale,
            region.x,
            region.right(),
        );
        let rows = span(
            area.y * scale,
            area.bottom() * scale,
            region.y,
            region.bottom(),
        );
        (!columns.is_empty() && !rows.is_empty()).then_some((rows, columns))
    }

    /// The pixels of row `y` in `columns`, which lie inside the image.
    fn row(&mut self, y: u32, columns: &std::ops::Range<u32>) -> &mut [[u8; 4]] {
        let stride = self.width as usize;
        let start = (y as usize * stride + columns.start as usize) * 4;
        let end = start + columns.len() * 4;
        self.out
            .get_mut(start..end)
            .map_or(&mut [], |row| row.as_chunks_mut::<4>().0)
    }

    /// The physical pixels inside `bounds` and `clip` and the region, calling `paint` with each
    /// pixel's center relative to the physical top-left corner of `bounds`; `paint` returns the
    /// premultiplied color to draw over the pixel.
    fn each(&mut self, bounds: Bounds, clip: Clip, mut paint: impl FnMut(f32, f32) -> [f32; 4]) {
        let scale = self.scale;
        let clip_radii = clip.radii.scaled(scale);
        let rounded = !clip.is_square();
        let clip_half = (
            clip.bounds.width * scale * 0.5,
            clip.bounds.height * scale * 0.5,
        );
        let clip_center = (
            clip.bounds.x * scale + clip_half.0,
            clip.bounds.y * scale + clip_half.1,
        );
        let Some((rows, columns)) = self.pixels(bounds.intersect(clip.bounds)) else {
            return;
        };
        let (left, top) = (bounds.x * scale, bounds.y * scale);
        let order = self.order;
        for y in rows {
            let center_y = crate::geometry::coordinate(y) + 0.5;
            let row = self.row(y, &columns);
            for (x, pixel) in columns.clone().zip(row) {
                let center_x = crate::geometry::coordinate(x) + 0.5;
                let mut color = paint(center_x - left, center_y - top);
                if rounded && color[3] > 0.0 {
                    let offset = (center_x - clip_center.0, center_y - clip_center.1);
                    let inside = coverage(offset, clip_half, clip_radii);
                    color = color.map(|channel| channel * inside);
                }
                blend(pixel, color, order);
            }
        }
    }

    fn quad(&mut self, quad: &Quad, clip: Clip) {
        let scale = self.scale;
        let half = (
            quad.bounds.width * scale * 0.5,
            quad.bounds.height * scale * 0.5,
        );
        let radii = quad.corner_radii.scaled(scale);
        let border = quad.border_width * scale;
        let fill = premultiplied(quad.fill);
        let gradient = quad
            .gradient
            .map(|gradient| (premultiplied(gradient.end), gradient.direction()));
        let border_color = premultiplied(quad.border_color);
        let paint = move |x: f32, y: f32| {
            let point = (x - half.0, y - half.1);
            let outer = coverage(point, half, radii);
            if outer <= 0.0 {
                return [0.0; 4];
            }
            let color = gradient.map_or(fill, |(end, [dx, dy])| {
                let reach = (dx.abs() * half.0 + dy.abs() * half.1).max(0.001);
                let t = ((point.0 * dx + point.1 * dy) / reach * 0.5 + 0.5).clamp(0.0, 1.0);
                std::array::from_fn(|i| fill[i] + (end[i] - fill[i]) * t)
            });
            let filled = color.map(|channel| channel * outer);
            if border <= 0.0 {
                return filled;
            }
            let edge = (outer - inner_coverage(point, half, radii, border)).max(0.0);
            let ring = border_color.map(|channel| channel * edge);
            let keep = 1.0 - ring[3];
            [
                ring[0] + filled[0] * keep,
                ring[1] + filled[1] * keep,
                ring[2] + filled[2] * keep,
                ring[3] + filled[3] * keep,
            ]
        };
        if self.fast && quad.gradient.is_none() && clip.is_square() {
            self.solid_quad(quad.bounds, clip, (fill, border.max(0.0), radii), paint);
        } else {
            self.each(quad.bounds, clip, paint);
        }
    }

    /// A box of one color without a rounded clip: what [`Canvas::each`] draws with `paint`,
    /// the box's general formula, with the formula skipped where it certainly gives `fill`.
    ///
    /// Inside the box's `border`, a pixel whose center lies at least one pixel inside the
    /// border's inner edge, and at least one pixel beyond the reach of a corner's radius along
    /// either axis, has a signed distance of -1 or less to the inner edge and so to the outer
    /// one. Both coverages are exactly 1, no border shows, and the pixel takes the fill as it
    /// is. Only the rim, the border and the corners run the formula.
    fn solid_quad(
        &mut self,
        bounds: Bounds,
        clip: Clip,
        (fill, border, radii): ([f32; 4], f32, [f32; 4]),
        paint: impl Fn(f32, f32) -> [f32; 4],
    ) {
        let scale = self.scale;
        let Some((rows, columns)) = self.pixels(bounds.intersect(clip.bounds)) else {
            return;
        };
        let size = (bounds.width * scale, bounds.height * scale);
        let inner = (size.0 - 2.0 * border, size.1 - 2.0 * border);
        let limit = (inner.0.min(inner.1) * 0.5).max(0.0);
        let [top_left, top_right, bottom_right, bottom_left] =
            radii.map(|radius| (radius - border).clamp(0.0, limit));
        let opaque = (fill[3] >= 1.0).then(|| bytes(fill, self.order));
        let (left, top) = (bounds.x * scale, bounds.y * scale);
        let order = self.order;
        for y in rows {
            let center_y = crate::geometry::coordinate(y) + 0.5 - top;
            let from_edge = (center_y - border).min(size.1 - border - center_y);
            let (left_radius, right_radius) = if center_y < size.1 * 0.5 {
                (top_left, top_right)
            } else {
                (bottom_left, bottom_right)
            };
            let inset = |radius: f32| {
                border
                    + if from_edge >= radius + 1.0 {
                        1.0
                    } else {
                        radius + 1.0
                    }
            };
            let whole = if from_edge >= 1.0 && inner.0 > 0.0 {
                inset(left_radius)..=size.0 - inset(right_radius)
            } else {
                f32::INFINITY..=f32::NEG_INFINITY
            };
            let row = self.row(y, &columns);
            for (x, pixel) in columns.clone().zip(row) {
                let center_x = crate::geometry::coordinate(x) + 0.5 - left;
                if whole.contains(&center_x) {
                    match opaque {
                        Some(bytes) => *pixel = bytes,
                        None => blend(pixel, fill, order),
                    }
                } else {
                    blend(pixel, paint(center_x, center_y), order);
                }
            }
        }
    }

    fn shadow(&mut self, shadow: &Shadow, clip: Clip) {
        let scale = self.scale;
        let margin = shadow.blur * scale;
        let half = (
            shadow.bounds.width * scale * 0.5,
            shadow.bounds.height * scale * 0.5,
        );
        let radius = (shadow.corner_radius * scale).clamp(0.0, half.0.min(half.1));
        let sigma = (margin / 3.0).max(0.001);
        let color = premultiplied(shadow.color);
        let reach = shadow.bounds.inset(-shadow.blur, -shadow.blur);
        self.each(reach, clip, |x, y| {
            let point = (x - margin - half.0, y - margin - half.1);
            let mut strength = blurred_box(point, half, radius, sigma);
            if shadow.hollow {
                strength *= 1.0 - coverage(point, half, [radius; 4]);
            }
            color.map(|channel| channel * strength)
        });
    }

    fn glow(&mut self, glow: &Glow, clip: Clip) {
        let scale = self.scale;
        let half = (
            glow.bounds.width * scale * 0.5,
            glow.bounds.height * scale * 0.5,
        );
        let radii = glow.corner_radii.scaled(scale);
        let edge = glow.edge * scale;
        let light = (
            (glow.x - glow.bounds.x) * scale,
            (glow.y - glow.bounds.y) * scale,
        );
        let radius = glow.radius * scale;
        let color = premultiplied(glow.color);
        self.each(glow.bounds, clip, |x, y| {
            let (dx, dy) = ((x - light.0) / radius, (y - light.1) / radius);
            let level = (1.0 - (dx * dx + dy * dy)).max(0.0);
            if level <= 0.0 {
                return [0.0; 4];
            }
            let point = (x - half.0, y - half.1);
            let mut covered = coverage(point, half, radii);
            if edge > 0.0 {
                covered = (covered - inner_coverage(point, half, radii, edge)).max(0.0);
            }
            color.map(|channel| channel * level * level * covered)
        });
    }

    fn image(&mut self, bounds: Bounds, clip: Clip, image: &Image, opacity: f32) {
        let scale = self.scale;
        let bounds = snapped(bounds, scale);
        let size = (bounds.width * scale, bounds.height * scale);
        self.each(bounds, clip, |x, y| {
            sample(image, x / size.0, y / size.1).map(|channel| channel * opacity)
        });
    }

    fn mask(&mut self, bounds: Bounds, clip: Clip, image: &Image, color: Rgba) {
        let scale = self.scale;
        let bounds = snapped(bounds, scale);
        let size = (bounds.width * scale, bounds.height * scale);
        let color = premultiplied(color);
        let unscaled =
            |extent: f32, pixels: u32| (extent - crate::geometry::coordinate(pixels)).abs() < 0.01;
        if self.fast
            && clip.is_square()
            && unscaled(size.0, image.width())
            && unscaled(size.1, image.height())
        {
            self.unscaled_mask(bounds, clip, image, color);
            return;
        }
        self.each(bounds, clip, |x, y| {
            let alpha = sample(image, x / size.0, y / size.1)[3];
            color.map(|channel| channel * alpha)
        });
    }

    /// A mask drawn at its own size on whole pixels, as glyphs and icons are: each pixel takes
    /// the alpha of the image pixel under it, which is what sampling at the pixel's center
    /// gives. An opaque color whose channels are whole 8-bit values blends in integers, which
    /// round to the same bytes as the general formulas.
    fn unscaled_mask(&mut self, bounds: Bounds, clip: Clip, image: &Image, color: [f32; 4]) {
        let Some((rows, columns)) = self.pixels(bounds.intersect(clip.bounds)) else {
            return;
        };
        let pixels = image.pixels();
        let width = image.width() as usize;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "snapped bounds lie on whole pixels inside f32's exact integer range"
        )]
        let (left, top) = (
            (bounds.x * self.scale).round() as i64,
            (bounds.y * self.scale).round() as i64,
        );
        let exact = (color[3] >= 1.0).then(|| whole_bytes(color)).flatten();
        let order = self.order;
        for y in rows {
            let Ok(image_y) = usize::try_from(i64::from(y) - top) else {
                continue;
            };
            let row = self.row(y, &columns);
            for (x, pixel) in columns.clone().zip(row) {
                let Some(alpha) = usize::try_from(i64::from(x) - left)
                    .ok()
                    .filter(|&image_x| image_x < width)
                    .and_then(|image_x| pixels.get((image_y * width + image_x) * 4 + 3))
                    .copied()
                else {
                    continue;
                };
                match (alpha, exact) {
                    (0, _) => {}
                    (255, Some(color)) => *pixel = bytes_in(color, order),
                    (_, Some(color)) => blend_bytes(pixel, color, alpha, order),
                    (_, None) => {
                        let alpha = f32::from(alpha) / 255.0;
                        blend(pixel, color.map(|channel| channel * alpha), order);
                    }
                }
            }
        }
    }
}

/// How much of the pixel at `point`, relative to the center of a box of `half` size with
/// corner `radii` (top left, top right, bottom right, bottom left), the box covers.
fn coverage(point: (f32, f32), half: (f32, f32), radii: [f32; 4]) -> f32 {
    let [top_left, top_right, bottom_right, bottom_left] = radii;
    let radius = match (point.0 < 0.0, point.1 < 0.0) {
        (true, true) => top_left,
        (false, true) => top_right,
        (false, false) => bottom_right,
        (true, false) => bottom_left,
    };
    let radius = radius.clamp(0.0, half.0.min(half.1).max(0.0));
    (0.5 - rounded_box(point, half, radius)).clamp(0.0, 1.0)
}

/// [`coverage`] of what a border of `width` leaves inside the box.
fn inner_coverage(point: (f32, f32), half: (f32, f32), radii: [f32; 4], width: f32) -> f32 {
    let inner = (half.0 - width, half.1 - width);
    if inner.0 <= 0.0 || inner.1 <= 0.0 {
        return 0.0;
    }
    coverage(point, inner, radii.map(|radius| (radius - width).max(0.0)))
}

/// A rounded box of `half` size blurred by a Gaussian of `sigma`, at `point` from its center:
/// exact across x, sampled four times across y. The renderer's shader computes the same.
fn blurred_box(point: (f32, f32), half: (f32, f32), radius: f32, sigma: f32) -> f32 {
    let gaussian = |x: f32| (-(x * x) / (2.0 * sigma * sigma)).exp() / (2.506_628_3 * sigma);
    let erf = |value: f32| {
        let a = value.abs();
        let x = 1.0 + (0.278_393 + (0.230_389 + 0.078_108 * (a * a)) * a) * a;
        let x = x * x;
        value.signum() - value.signum() / (x * x)
    };
    let row = |x: f32, y: f32| {
        let delta = (half.1 - radius - y.abs()).min(0.0);
        let curved = half.0 - radius + (radius * radius - delta * delta).max(0.0).sqrt();
        let scale = std::f32::consts::FRAC_1_SQRT_2 / sigma;
        let low = 0.5 + 0.5 * erf((x - curved) * scale);
        let high = 0.5 + 0.5 * erf((x + curved) * scale);
        high - low
    };
    let start = (-3.0 * sigma).clamp(point.1 - half.1, point.1 + half.1);
    let end = (3.0 * sigma).clamp(point.1 - half.1, point.1 + half.1);
    let step = (end - start) / 4.0;
    (0..4)
        .map(|i| {
            let y = start + step * (crate::geometry::coordinate(i) + 0.5);
            row(point.0, point.1 - y) * gaussian(y) * step
        })
        .sum()
}

/// The signed distance from `point` to a box of `half` size centered on the origin with corners
/// of `radius`; negative inside.
fn rounded_box(point: (f32, f32), half: (f32, f32), radius: f32) -> f32 {
    let q = (
        point.0.abs() - half.0 + radius,
        point.1.abs() - half.1 + radius,
    );
    let (x, y) = (q.0.max(0.0), q.1.max(0.0));
    // The renderer's shader takes the same square root; `hypot` costs a library call.
    let outside = (x * x + y * y).sqrt();
    outside + q.0.max(q.1).min(0.0) - radius
}

/// The premultiplied color of `image` at `(u, v)`, from 0 to 1 across it, interpolated between
/// the four nearest pixels. Outside the image is transparent, as the renderer's atlas pads each
/// image with a transparent border.
fn sample(image: &Image, u: f32, v: f32) -> [f32; 4] {
    let (width, height) = (image.width(), image.height());
    let column = u * crate::geometry::coordinate(width) - 0.5;
    let row = v * crate::geometry::coordinate(height) - 0.5;
    let (left, top) = (column.floor(), row.floor());
    let (across, down) = (column - left, row - top);
    let texel = |column: f32, row: f32| -> [f32; 4] {
        let inside = |value: f32, limit: u32| {
            (value >= 0.0 && value < crate::geometry::coordinate(limit)).then(|| {
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "checked to lie in the image first"
                )]
                let value = value as u32;
                value
            })
        };
        let [red, green, blue, alpha] = inside(column, width)
            .zip(inside(row, height))
            .and_then(|(x, y)| image.pixel(x, y))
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

/// Draws premultiplied `color` over `pixel`: nothing when it is transparent, the color itself
/// when it is opaque.
fn blend(pixel: &mut [u8; 4], color: [f32; 4], order: ChannelOrder) {
    if color[3] <= 0.0 {
        return;
    }
    if color[3] >= 1.0 {
        store(pixel, color, order);
        return;
    }
    let below = load(*pixel, order);
    let keep = 1.0 - color[3];
    store(
        pixel,
        [
            color[0] + below[0] * keep,
            color[1] + below[1] * keep,
            color[2] + below[2] * keep,
            color[3] + below[3] * keep,
        ],
        order,
    );
}

/// Draws an opaque `color`, red, green, blue and alpha bytes, at `coverage` 255ths over
/// `pixel`, rounding like [`blend`]. Each channel is `(color × coverage + below × (255 −
/// coverage)) / 255`, an integer over 255, which is never halfway between two bytes, so the
/// float formulas round to the same byte.
fn blend_bytes(pixel: &mut [u8; 4], color: [u8; 4], coverage: u8, order: ChannelOrder) {
    let (cover, keep) = (u32::from(coverage), 255 - u32::from(coverage));
    let below = [pixel[order.red()], pixel[1], pixel[order.blue()], pixel[3]];
    let mixed: [u8; 4] = std::array::from_fn(|i| {
        let value = (u32::from(color[i]) * cover + u32::from(below[i]) * keep + 127) / 255;
        u8::try_from(value).unwrap_or(u8::MAX)
    });
    *pixel = bytes_in(mixed, order);
}

/// The bytes of premultiplied `color` when every channel is a whole number of 255ths.
fn whole_bytes(color: [f32; 4]) -> Option<[u8; 4]> {
    let mut whole = [0; 4];
    for (byte, channel) in whole.iter_mut().zip(color) {
        let scaled = channel * 255.0;
        if !(0.0..=255.0).contains(&scaled) || (scaled - scaled.round()).abs() > 1e-4 {
            return None;
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "checked to lie in 0..=255 first"
        )]
        let value = scaled.round() as u8;
        *byte = value;
    }
    Some(whole)
}

/// The pixel [`store`] writes for `color`.
fn bytes(color: [f32; 4], order: ChannelOrder) -> [u8; 4] {
    let mut pixel = [0; 4];
    store(&mut pixel, color, order);
    pixel
}

/// Red, green, blue and alpha bytes laid out in `order`.
fn bytes_in(rgba: [u8; 4], order: ChannelOrder) -> [u8; 4] {
    let mut pixel = [0; 4];
    pixel[order.red()] = rgba[0];
    pixel[1] = rgba[1];
    pixel[order.blue()] = rgba[2];
    pixel[3] = rgba[3];
    pixel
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
    // Adding a half and truncating rounds these non-negative values like `round`, which costs a
    // library call on x86-64.
    let byte = |channel: f32| (channel.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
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
    fn corners_gradients_and_rounded_clips_shape_the_fill() {
        let mut scene = Scene::new(1.0);
        scene.quad(
            Quad::filled(Bounds::new(0.0, 0.0, 20.0, 20.0), rgba(0xff00_00ff))
                .corners(crate::scene::Corners {
                    top_left: 10.0,
                    ..crate::scene::Corners::default()
                })
                .gradient(rgba(0x0000_ffff), 0.0),
        );
        let image = render(&scene, 20, 20, rgba(0x0000_0000)).expect("a valid size");
        assert_eq!(
            image.pixel(0, 0).map(|p| p[3]),
            Some(0),
            "the rounded corner"
        );
        assert_eq!(
            image.pixel(19, 0).map(|p| p[3]),
            Some(255),
            "a square corner"
        );
        let left = image.pixel(1, 10).expect("inside");
        let right = image.pixel(18, 10).expect("inside");
        assert!(left[0] > 200 && left[2] < 50, "starts red: {left:?}");
        assert!(right[2] > 200 && right[0] < 50, "ends blue: {right:?}");

        let mut clipped = Scene::new(1.0);
        clipped.push_rounded_clip(Bounds::new(0.0, 0.0, 20.0, 20.0), 10.0);
        clipped.fill(Bounds::new(0.0, 0.0, 20.0, 20.0), rgba(0xffff_ffff));
        clipped.pop_clip();
        let image = render(&clipped, 20, 20, rgba(0x0000_0000)).expect("a valid size");
        assert_eq!(image.pixel(0, 0).map(|p| p[3]), Some(0), "clipped away");
        assert_eq!(image.pixel(10, 10), Some([255, 255, 255, 255]));
    }

    #[test]
    fn shadows_fade_out_and_hollow_ones_keep_the_box_clear() {
        let shadow = Shadow {
            bounds: Bounds::new(10.0, 10.0, 20.0, 20.0),
            corner_radius: 4.0,
            blur: 6.0,
            color: rgba(0x0000_00ff),
            hollow: false,
        };
        let mut scene = Scene::new(1.0);
        scene.shadow(shadow);
        let image = render(&scene, 40, 40, rgba(0x0000_0000)).expect("a valid size");
        let alpha = |x, y| image.pixel(x, y).map_or(0, |p| p[3]);
        assert!(alpha(20, 20) > 240, "solid in the middle");
        assert!(
            alpha(10, 20) > 100 && alpha(10, 20) < 160,
            "half at the edge"
        );
        assert!(alpha(5, 20) < alpha(8, 20), "fades outwards");
        assert_eq!(alpha(2, 20), 0, "gone beyond the blur");

        let mut hollow = Scene::new(1.0);
        hollow.shadow(Shadow {
            hollow: true,
            ..shadow
        });
        let image = render(&hollow, 40, 40, rgba(0x0000_0000)).expect("a valid size");
        assert_eq!(
            image.pixel(20, 20).map(|p| p[3]),
            Some(0),
            "the box stays clear"
        );
        assert!(
            image.pixel(8, 20).is_some_and(|p| p[3] > 0),
            "the shadow around it"
        );
    }

    #[test]
    fn glows_fade_out_around_their_light_and_stay_in_the_box() {
        let glow = Glow {
            bounds: Bounds::new(10.0, 10.0, 40.0, 20.0),
            corner_radii: crate::scene::Corners::all(6.0),
            edge: 0.0,
            x: 20.0,
            y: 12.0,
            radius: 20.0,
            color: rgba(0xffff_ffff),
        };
        let draw = |glow| {
            let mut scene = Scene::new(1.0);
            scene.glow(glow);
            render(&scene, 60, 40, rgba(0x0000_0000)).expect("a valid size")
        };
        let alpha = |image: &Image, x, y| image.pixel(x, y).map_or(0, |p| p[3]);
        let whole = draw(glow);
        assert!(alpha(&whole, 20, 12) > 250, "brightest at the light");
        assert!(alpha(&whole, 30, 12) < alpha(&whole, 25, 12));
        assert_eq!(alpha(&whole, 41, 12), 0, "gone past its radius");
        assert_eq!(alpha(&whole, 20, 9), 0, "nothing outside the box");
        assert_eq!(alpha(&whole, 10, 10), 0, "nor in its corners");
        let edge = draw(Glow { edge: 2.0, ..glow });
        assert_eq!(alpha(&edge, 20, 10), alpha(&whole, 20, 10));
        assert_eq!(alpha(&edge, 20, 11), alpha(&whole, 20, 11));
        assert_eq!(alpha(&edge, 20, 12), 0, "only the outline is lit");

        let mut scene = Scene::new(1.0);
        for dark in [
            Glow { x: -30.0, ..glow },
            Glow {
                y: f32::NAN,
                ..glow
            },
            Glow {
                radius: 0.0,
                ..glow
            },
        ] {
            scene.glow(dark);
        }
        assert!(scene.is_empty(), "light that reaches nothing");
    }

    /// `scene` drawn over an opaque gray, with or without the shortcuts.
    fn drawn(scene: &Scene, width: u32, height: u32, fast: bool) -> Vec<u8> {
        let mut out = vec![0; buffer_len(width, height).expect("a valid size")];
        let everything = Rect::new(0, 0, width, height);
        let mut canvas = Canvas::new(
            &mut out,
            width,
            height,
            ChannelOrder::Bgra,
            scene.scale(),
            everything,
            fast,
        )
        .expect("a valid buffer");
        assert!(canvas.draw(scene, rgba(0x4060_80ff)));
        out
    }

    /// Boxes, rounded boxes and glyph-like masks in every shortcut's cases, over a gradient so
    /// blending shows, at `scale`.
    fn shortcut_scene(scale: f32) -> Scene {
        varied_scene(&glyph(), scale, (3.3, 0x00ff_00ff), true)
    }

    /// An 8 × 6 mask with every coverage step.
    fn glyph() -> Arc<Image> {
        let ramp: Vec<u8> = (0..48_u8)
            .flat_map(|i| [255, 255, 255, i.wrapping_mul(37)])
            .collect();
        Arc::new(Image::from_rgba(8, 6, ramp).expect("a valid mask"))
    }

    /// [`shortcut_scene`] drawing `glyph`, with its second box at `x` in `color`, and its
    /// rounded yellow box only when `rounded`.
    fn varied_scene(
        glyph: &Arc<Image>,
        scale: f32,
        (x, color): (f32, u32),
        rounded: bool,
    ) -> Scene {
        let mut scene = Scene::new(scale);
        scene.quad(
            Quad::filled(Bounds::new(0.0, 0.0, 64.0, 48.0), rgba(0x1020_30ff))
                .gradient(rgba(0xe0c0_a0ff), 45.0),
        );
        scene.fill(Bounds::new(2.0, 2.0, 20.0, 10.0), rgba(0xff00_00ff));
        scene.fill(Bounds::new(x, 13.7, 17.4, 9.2), rgba(color));
        scene.fill(Bounds::new(24.5, 2.25, 0.4, 20.0), rgba(0x0000_ffff));
        scene.fill(Bounds::new(4.0, 25.0, 30.0, 12.0), rgba(0x3366_cc80));
        if rounded {
            scene.quad(
                Quad::filled(Bounds::new(30.2, 3.1, 30.0, 20.0), rgba(0xffcc_00ff)).rounded(6.5),
            );
        }
        scene.quad(
            Quad::filled(Bounds::new(36.0, 26.0, 24.0, 18.0), rgba(0x8844_ccb0)).corners(
                crate::scene::Corners {
                    top_left: 9.0,
                    top_right: 0.0,
                    bottom_right: 3.0,
                    bottom_left: 40.0,
                },
            ),
        );
        scene.quad(Quad::filled(Bounds::new(10.0, 40.0, 4.0, 4.0), rgba(0xffff_ffff)).rounded(2.0));
        scene.quad(
            Quad::filled(Bounds::new(2.0, 30.0, 26.0, 16.0), rgba(0xeeee_eeff))
                .border(1.0, rgba(0x0000_0040))
                .rounded(5.0),
        );
        scene.quad(
            Quad::filled(Bounds::new(44.2, 2.4, 18.0, 12.0), rgba(0x1122_3399))
                .border(2.5, rgba(0xff88_00ff)),
        );
        scene.quad(
            Quad::filled(Bounds::new(50.0, 38.0, 7.0, 7.0), rgba(0x00ff_00ff))
                .border(4.0, rgba(0xff00_ff80))
                .rounded(3.0),
        );
        scene.push_clip(Bounds::new(5.0, 5.0, 50.0, 30.0));
        scene.fill(Bounds::new(0.0, 30.0, 64.0, 18.0), rgba(0x0000_00c0));
        for (x, color) in [(6.0, 0xffff_ffff), (16.0, 0x2040_60ff), (26.0, 0xffff_ff99)] {
            scene.mask(
                Bounds::new(x, 8.0, 8.0 / scale, 6.0 / scale),
                glyph,
                rgba(color),
            );
        }
        scene.mask(Bounds::new(40.0, 8.0, 12.0, 9.0), glyph, rgba(0xffff_ffff));
        scene.pop_clip();
        scene
    }

    #[test]
    fn shortcuts_draw_what_the_general_formulas_draw() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let scene = shortcut_scene(scale);
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "a small test image"
            )]
            let (width, height) = ((64.0 * scale) as u32, (48.0 * scale) as u32);
            let (fast, general) = (
                drawn(&scene, width, height, true),
                drawn(&scene, width, height, false),
            );
            let different = fast
                .as_chunks::<4>()
                .0
                .iter()
                .zip(general.as_chunks::<4>().0)
                .position(|(a, b)| a != b);
            assert_eq!(
                different, None,
                "the first differing pixel at scale {scale}"
            );
        }
    }

    #[test]
    fn redrawing_the_damage_matches_drawing_everything() {
        let (width, height) = (96, 72);
        let glyph = glyph();
        let base = varied_scene(&glyph, 1.5, (3.3, 0x00ff_00ff), true);
        let recolored = varied_scene(&glyph, 1.5, (3.3, 0xff00_ffff), true);
        let moved = varied_scene(&glyph, 1.5, (10.8, 0x00ff_00ff), true);
        let removed = varied_scene(&glyph, 1.5, (3.3, 0x00ff_00ff), false);
        let mut added = base.clone();
        added.quad(Quad::filled(Bounds::new(12.0, 12.0, 6.0, 6.0), rgba(0x00ff_ffff)).rounded(2.0));
        let mut rescaled = shortcut_scene(1.25);
        rescaled.fill(Bounds::new(0.0, 0.0, 1.0, 1.0), rgba(0xffff_ffff));
        for after in [&recolored, &added, &removed, &moved, &rescaled, &base] {
            let mut out = drawn(&base, width, height, true);
            let damage = damage(&base, after, width, height);
            if let Some(region) = damage {
                assert!(render_region(
                    after,
                    width,
                    height,
                    rgba(0x4060_80ff),
                    &mut out,
                    ChannelOrder::Bgra,
                    region
                ));
            }
            assert!(
                out == drawn(after, width, height, true),
                "redrawing {damage:?} left other pixels than drawing everything"
            );
        }
        assert_eq!(damage(&base, &base, width, height), None);
        let region = damage(&base, &recolored, width, height).expect("a change");
        assert_eq!(
            region,
            Rect::new(4, 20, 28, 15),
            "the recolored box at 1.5x"
        );
        assert_eq!(
            damage(&base, &rescaled, width, height),
            Some(Rect::new(0, 0, width, height))
        );
    }

    /// A backdrop with a faded group of overlapping boxes, one nested group inside, and a box
    /// at `x` in the outer group at `opacity`.
    fn grouped_scene(opacity: f32, x: f32) -> Scene {
        let mut scene = Scene::new(1.5);
        scene.quad(
            Quad::filled(Bounds::new(0.0, 0.0, 64.0, 48.0), rgba(0x1020_30ff))
                .gradient(rgba(0xe0c0_a0ff), 45.0),
        );
        scene.push_opacity(opacity);
        scene.fill(Bounds::new(4.0, 4.0, 30.0, 20.0), rgba(0xff00_00ff));
        scene.quad(Quad::filled(Bounds::new(x, 10.3, 20.0, 14.0), rgba(0x00ff_00c0)).rounded(4.0));
        scene.push_opacity(0.6);
        scene.fill(Bounds::new(20.0, 30.0, 20.0, 10.0), rgba(0x0000_ffff));
        scene.pop_opacity();
        scene.pop_opacity();
        scene.fill(Bounds::new(50.0, 40.0, 6.0, 6.0), rgba(0xffff_ffff));
        scene
    }

    #[test]
    fn groups_blend_their_drawing_at_their_opacity() {
        let mut flat = Scene::new(1.0);
        flat.fill(Bounds::new(0.0, 0.0, 4.0, 4.0), rgba(0x0000_00ff));
        flat.fill(Bounds::new(0.0, 0.0, 2.0, 4.0), rgba(0xff00_0080));
        let mut grouped = Scene::new(1.0);
        grouped.fill(Bounds::new(0.0, 0.0, 4.0, 4.0), rgba(0x0000_00ff));
        grouped.push_opacity(0.5);
        grouped.fill(Bounds::new(0.0, 0.0, 2.0, 4.0), rgba(0xff00_00ff));
        grouped.pop_opacity();
        // One box in a group fades exactly like the box with that alpha.
        assert_eq!(drawn(&flat, 4, 4, true), drawn(&grouped, 4, 4, true));
        // Groups cover whole pixels and repeat themselves at the end.
        let scene = grouped_scene(0.5, 8.0);
        let groups: Vec<_> = scene
            .primitives()
            .iter()
            .filter_map(|primitive| match primitive {
                Primitive::BeginGroup { bounds, opacity } => Some((*bounds, *opacity)),
                _ => None,
            })
            .collect();
        assert_eq!(
            groups,
            [
                (Bounds::new(4.0, 4.0, 36.0, 36.0), 0.5),
                (Bounds::new(20.0, 30.0, 20.0, 10.0), 0.6)
            ]
        );
        assert!(matches!(
            scene.primitives().last(),
            Some(Primitive::Quad { .. })
        ));
    }

    #[test]
    fn groups_take_the_same_shortcuts_and_redraw_their_damage() {
        let (width, height) = (96, 72);
        let base = grouped_scene(0.5, 8.0);
        assert!(
            drawn(&base, width, height, true) == drawn(&base, width, height, false),
            "shortcuts inside groups"
        );
        for after in [
            grouped_scene(0.8, 8.0),
            grouped_scene(0.5, 14.6),
            base.clone(),
        ] {
            let mut out = drawn(&base, width, height, true);
            if let Some(region) = damage(&base, &after, width, height) {
                assert!(render_region(
                    &after,
                    width,
                    height,
                    rgba(0x4060_80ff),
                    &mut out,
                    ChannelOrder::Bgra,
                    region
                ));
            }
            assert!(out == drawn(&after, width, height, true), "redrawn damage");
        }
        assert_eq!(
            damage(&base, &grouped_scene(0.8, 8.0), width, height),
            Some(Rect::new(6, 6, 54, 54)),
            "a new opacity damages the group"
        );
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
