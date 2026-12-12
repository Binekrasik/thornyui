//! CPU images and bounded decoding of application icons and SVG data.
//!
//! The decoders block on file I/O and rasterization, so callers run them off the render thread.
//! Files are limited to [`FILE_LIMIT`] bytes and SVG references to other files are ignored.
use std::{
    fmt,
    io::Read,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

static NEXT_IMAGE_ID: AtomicU64 = AtomicU64::new(1);

/// A straight-alpha RGBA8 image with an identity the renderer caches its GPU copy under.
///
/// Images are immutable once made, so share them in an [`Arc`]. The renderer keeps a texture for
/// an image until the last `Arc` is dropped or the atlas needs the room.
pub struct Image {
    id: u64,
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

impl Image {
    /// Wraps `width` × `height` straight-alpha RGBA bytes, or `None` when the byte count differs
    /// from `width * height * 4` or a side is zero.
    pub fn from_rgba(width: u32, height: u32, pixels: Vec<u8>) -> Option<Self> {
        let expected = usize::try_from(u64::from(width) * u64::from(height) * 4).ok()?;
        (width > 0 && height > 0 && pixels.len() == expected).then(|| Self {
            id: NEXT_IMAGE_ID.fetch_add(1, Ordering::Relaxed),
            width,
            height,
            pixels,
        })
    }

    /// Like [`Image::from_rgba`] for premultiplied RGBA, which `resvg` and the renderer produce.
    pub fn from_premultiplied_rgba(width: u32, height: u32, mut pixels: Vec<u8>) -> Option<Self> {
        for pixel in pixels.as_chunks_mut::<4>().0 {
            let alpha = u16::from(pixel[3]);
            if alpha != 0 && alpha != 255 {
                for channel in &mut pixel[..3] {
                    *channel = u8::try_from((u16::from(*channel) * 255 + alpha / 2) / alpha)
                        .unwrap_or(u8::MAX);
                }
            }
        }
        Self::from_rgba(width, height, pixels)
    }

    /// A unique identity, distinct for every image made in this process.
    pub const fn id(&self) -> u64 {
        self.id
    }

    /// Width in pixels.
    pub const fn width(&self) -> u32 {
        self.width
    }

    /// Height in pixels.
    pub const fn height(&self) -> u32 {
        self.height
    }

    /// The straight-alpha RGBA bytes, row by row from the top.
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// The RGBA bytes of one pixel, or `None` outside the image.
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let start =
            usize::try_from((u64::from(y) * u64::from(self.width) + u64::from(x)) * 4).ok()?;
        self.pixels.get(start..start + 4)?.try_into().ok()
    }

    /// The image encoded as an RGBA PNG file.
    ///
    /// # Errors
    /// Forwards the encoder's error, which only an exhausted allocator produces.
    pub fn encode_png(&self) -> Result<Vec<u8>, png::EncodingError> {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, self.width, self.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(&self.pixels)?;
        writer.finish()?;
        Ok(bytes)
    }
}

impl fmt::Debug for Image {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Image")
            .field("id", &self.id)
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

/// Largest icon file read from disk, in bytes.
pub const FILE_LIMIT: u64 = 8 * 1_048_576;
/// Largest side of a PNG icon file, in pixels.
const PNG_MAX_SIDE: u32 = 2048;
/// Largest decoded icon side, in physical pixels.
pub const MAX_ICON_SIZE: u32 = 512;

/// Reads at most `limit` bytes of a regular file, or nothing when it is larger.
pub fn read_bounded(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let file = std::fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(limit.checked_add(1)?)
        .read_to_end(&mut bytes)
        .ok()?;
    (u64::try_from(bytes.len()).ok()? <= limit).then_some(bytes)
}

/// Decodes an SVG or PNG icon file into a square image of 1 to [`MAX_ICON_SIZE`] physical pixels.
pub fn load_icon(path: &Path, physical_size: u32) -> Option<Image> {
    if !(1..=MAX_ICON_SIZE).contains(&physical_size) {
        return None;
    }
    let bytes = read_bounded(path, FILE_LIMIT)?;
    if path.extension().is_some_and(|extension| extension == "svg") {
        svg_image(&bytes, physical_size)
    } else {
        Image::from_rgba(
            physical_size,
            physical_size,
            png_pixels(&bytes, physical_size)?,
        )
    }
}

/// Rasterizes SVG bytes into a square of 1 to [`MAX_ICON_SIZE`] pixels, ignoring external references.
pub fn svg_image(bytes: &[u8], physical_size: u32) -> Option<Image> {
    if !(1..=MAX_ICON_SIZE).contains(&physical_size)
        || u64::try_from(bytes.len()).ok()? > FILE_LIMIT
    {
        return None;
    }
    let options = resvg::usvg::Options {
        image_href_resolver: resvg::usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    };
    let tree = resvg::usvg::Tree::from_data(bytes, &options).ok()?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(physical_size, physical_size)?;
    let size = f32::from(u16::try_from(physical_size).ok()?);
    let scale = (size / tree.size().width()).min(size / tree.size().height());
    let transform = resvg::tiny_skia::Transform::from_scale(scale, scale).post_translate(
        (size - tree.size().width() * scale) / 2.0,
        (size - tree.size().height() * scale) / 2.0,
    );
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    Image::from_premultiplied_rgba(physical_size, physical_size, pixmap.take())
}

/// Decodes PNG bytes into straight-alpha RGBA fitted into a `physical_size` square.
fn png_pixels(bytes: &[u8], physical_size: u32) -> Option<Vec<u8>> {
    if !(1..=MAX_ICON_SIZE).contains(&physical_size) {
        return None;
    }
    let mut decoder = png::Decoder::new_with_limits(
        std::io::Cursor::new(bytes),
        png::Limits {
            bytes: 4 * 4 * usize::try_from(PNG_MAX_SIDE * PNG_MAX_SIDE).ok()?,
        },
    );
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let (width, height) = (reader.info().width, reader.info().height);
    if width == 0 || height == 0 || width > PNG_MAX_SIDE || height > PNG_MAX_SIDE {
        return None;
    }
    let mut raster = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut raster).ok()?;
    if info.color_type == png::ColorType::Indexed {
        return None;
    }
    let channels = info.color_type.samples();
    let source: Vec<[f32; 4]> = raster
        .get(..info.buffer_size())?
        .chunks_exact(channels)
        .take(usize::try_from(u64::from(width) * u64::from(height)).ok()?)
        .map(|color| {
            let rgba = match info.color_type {
                png::ColorType::Rgba => [color[0], color[1], color[2], color[3]],
                png::ColorType::Rgb => [color[0], color[1], color[2], 255],
                png::ColorType::GrayscaleAlpha => [color[0], color[0], color[0], color[1]],
                png::ColorType::Grayscale | png::ColorType::Indexed => {
                    [color[0], color[0], color[0], 255]
                }
            };
            premultiply(rgba)
        })
        .collect();
    let size = physical_size;
    let target_w = (size * width / width.max(height)).max(1);
    let target_h = (size * height / width.max(height)).max(1);
    let rows = resample_rows(&source, width, height, target_w)?;
    let scaled = resample_columns(&rows, target_w, height, target_h)?;
    let mut pixels = vec![0; usize::try_from(size * size * 4).ok()?];
    for y in 0..target_h {
        for x in 0..target_w {
            let color = scaled.get(usize::try_from(y * target_w + x).ok()?)?;
            let target = usize::try_from(
                ((y + (size - target_h) / 2) * size + x + (size - target_w) / 2) * 4,
            )
            .ok()?;
            pixels[target..target + 4].copy_from_slice(&straight(*color));
        }
    }
    Some(pixels)
}

/// Straight-alpha 8-bit RGBA as premultiplied channels from 0 to 1.
fn premultiply(rgba: [u8; 4]) -> [f32; 4] {
    let alpha = f32::from(rgba[3]) / 255.0;
    [
        f32::from(rgba[0]) / 255.0 * alpha,
        f32::from(rgba[1]) / 255.0 * alpha,
        f32::from(rgba[2]) / 255.0 * alpha,
        alpha,
    ]
}

/// Premultiplied channels from 0 to 1 as straight-alpha 8-bit RGBA.
fn straight(color: [f32; 4]) -> [u8; 4] {
    let byte = |value: f32| {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "the value is clamped to 0..=255 first"
        )]
        let byte = (value.clamp(0.0, 1.0) * 255.0).round() as u8;
        byte
    };
    let alpha = color[3].clamp(0.0, 1.0);
    let unpremultiply = |value: f32| if alpha > 0.0 { value / alpha } else { 0.0 };
    [
        byte(unpremultiply(color[0])),
        byte(unpremultiply(color[1])),
        byte(unpremultiply(color[2])),
        byte(alpha),
    ]
}

/// The weights of `from` source samples for each of `to` target samples along one axis.
///
/// Shrinking averages the source pixels each target pixel covers, weighted by how much of each
/// it covers, so detail blends instead of dropping out. Growing interpolates linearly between
/// the two nearest source pixels.
fn axis_weights(from: u32, to: u32) -> Vec<Vec<(usize, f32)>> {
    #[expect(
        clippy::cast_precision_loss,
        reason = "image sides are at most a few thousand pixels"
    )]
    let (from_f, to_f) = (from as f32, to as f32);
    let ratio = from_f / to_f;
    let last = usize::try_from(from.saturating_sub(1)).unwrap_or(0);
    (0..to)
        .map(|index| {
            #[expect(
                clippy::cast_precision_loss,
                reason = "image sides are at most a few thousand pixels"
            )]
            let index = index as f32;
            if ratio > 1.0 {
                let (start, end) = (index * ratio, (index + 1.0) * ratio);
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "the span lies inside the source row"
                )]
                let (first, past) = (start.floor() as usize, (end.ceil() as usize).min(last + 1));
                (first..past)
                    .map(|source| {
                        #[expect(
                            clippy::cast_precision_loss,
                            reason = "image sides are at most a few thousand pixels"
                        )]
                        let left = source as f32;
                        let covered = end.min(left + 1.0) - start.max(left);
                        (source, covered / ratio)
                    })
                    .filter(|(_, weight)| *weight > 0.0)
                    .collect()
            } else {
                let center = ((index + 0.5) * ratio - 0.5).clamp(0.0, from_f - 1.0);
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "the centre lies inside the source row"
                )]
                let left = center.floor() as usize;
                let right = (left + 1).min(last);
                #[expect(
                    clippy::cast_precision_loss,
                    reason = "image sides are at most a few thousand pixels"
                )]
                let fraction = center - left as f32;
                vec![(left, 1.0 - fraction), (right, fraction)]
            }
        })
        .collect()
}

/// Resizes every row of a `width` × `height` premultiplied image to `to` pixels.
fn resample_rows(source: &[[f32; 4]], width: u32, height: u32, to: u32) -> Option<Vec<[f32; 4]>> {
    let weights = axis_weights(width, to);
    let width = usize::try_from(width).ok()?;
    let mut out = Vec::with_capacity(weights.len() * usize::try_from(height).ok()?);
    for row in source.chunks_exact(width) {
        for taps in &weights {
            out.push(blend(
                taps.iter().map(|(index, weight)| (row[*index], *weight)),
            ));
        }
    }
    Some(out)
}

/// Resizes every column of a `width` × `height` premultiplied image to `to` pixels.
fn resample_columns(
    source: &[[f32; 4]],
    width: u32,
    height: u32,
    to: u32,
) -> Option<Vec<[f32; 4]>> {
    let weights = axis_weights(height, to);
    let width = usize::try_from(width).ok()?;
    let mut out = Vec::with_capacity(weights.len() * width);
    for taps in &weights {
        for x in 0..width {
            out.push(blend(
                taps.iter()
                    .map(|(index, weight)| (source[index * width + x], *weight)),
            ));
        }
    }
    Some(out)
}

fn blend(taps: impl Iterator<Item = ([f32; 4], f32)>) -> [f32; 4] {
    taps.fold([0.0; 4], |mut sum, (color, weight)| {
        for (total, channel) in sum.iter_mut().zip(color) {
            *total += channel * weight;
        }
        sum
    })
}

/// The generic window icon, drawn until an application icon is available.
///
/// # Panics
/// Never; the icon's fixed size matches its pixel count.
pub fn fallback_icon() -> Arc<Image> {
    const SIZE: usize = 26;
    let mut pixels = vec![0; SIZE * SIZE * 4];
    for y in 3..21 {
        for x in 2..22 {
            let rgba = if y < 8 {
                [45, 140, 215, 255]
            } else {
                [230, 230, 230, 255]
            };
            pixels[(y * SIZE + x) * 4..(y * SIZE + x + 1) * 4].copy_from_slice(&rgba);
        }
    }
    Arc::new(Image::from_rgba(26, 26, pixels).expect("fixed icon size"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_icons_preserve_aspect_and_stay_straight_alpha_rgba() {
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, 2, 1);
            encoder.set_color(png::ColorType::Rgba);
            let mut writer = encoder.write_header().expect("png header");
            writer
                .write_image_data(&[200, 100, 50, 128, 0, 0, 255, 255])
                .expect("png data");
        }
        let pixels = png_pixels(&bytes, 26).expect("decoded png");
        assert_eq!(&pixels[..4], &[0; 4]);
        assert_eq!(&pixels[6 * 26 * 4..6 * 26 * 4 + 4], &[200, 100, 50, 128]);
        assert_eq!(
            &pixels[(6 * 26 + 25) * 4..(6 * 26 + 26) * 4],
            &[0, 0, 255, 255]
        );
        assert!(png_pixels(b"invalid image", 26).is_none());
    }

    fn encode_rgba(width: u32, height: u32, pixels: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, width, height);
        encoder.set_color(png::ColorType::Rgba);
        let mut writer = encoder.write_header().expect("png header");
        writer.write_image_data(pixels).expect("png data");
        writer.finish().expect("png end");
        bytes
    }

    #[test]
    fn shrunk_png_icons_average_what_each_pixel_covers() {
        // Alternating opaque white and transparent columns halve into half-transparent white,
        // where sampling one source pixel per target pixel would keep only one of them.
        let pixels: Vec<u8> = (0..4 * 4)
            .flat_map(|index| {
                if index % 2 == 0 {
                    [255, 255, 255, 255]
                } else {
                    [0, 0, 0, 0]
                }
            })
            .collect();
        let shrunk = png_pixels(&encode_rgba(4, 4, &pixels), 2).expect("decoded png");
        for pixel in shrunk.as_chunks::<4>().0 {
            assert_eq!(pixel, &[255, 255, 255, 128]);
        }
        // A 3 → 2 shrink weighs the middle source column a third into each target pixel.
        let row = [255, 0, 0, 255, 0, 0, 255, 255, 0, 255, 0, 255];
        let shrunk = png_pixels(&encode_rgba(3, 1, &row), 2).expect("decoded png");
        assert_eq!(&shrunk[..4], &[170, 0, 85, 255]);
        assert_eq!(&shrunk[4..8], &[0, 170, 85, 255]);
    }

    #[test]
    fn icon_files_larger_than_a_mebibyte_load() {
        let size = 1024;
        let mut state = 0x9e37_79b9_u32;
        let pixels: Vec<u8> = (0..size * size)
            .flat_map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                let noise = state.to_le_bytes();
                [noise[0], noise[1], noise[2], 255]
            })
            .collect();
        let bytes = encode_rgba(size, size, &pixels);
        assert!(bytes.len() > 1_048_576);
        let path = std::env::temp_dir().join(format!("thornyui-icon-{}.png", std::process::id()));
        std::fs::write(&path, bytes).expect("write test icon");
        let icon = load_icon(&path, 24);
        std::fs::remove_file(path).expect("remove test icon");
        assert_eq!(
            icon.map(|icon| (icon.width(), icon.height())),
            Some((24, 24))
        );
    }

    #[test]
    fn invalid_svg_and_excess_size_are_rejected() {
        assert!(svg_image(b"<not svg", 24).is_none());
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"/>"#;
        for size in [0, MAX_ICON_SIZE + 1, u32::MAX] {
            assert!(svg_image(svg, size).is_none());
            assert!(png_pixels(b"", size).is_none());
        }
        let root = std::env::temp_dir().join(format!("thornyui-read-{}", std::process::id()));
        std::fs::write(&root, [0_u8; 32]).expect("write test file");
        assert!(read_bounded(&root, 31).is_none());
        assert_eq!(
            read_bounded(&root, 32).expect("file at the limit").len(),
            32
        );
        std::fs::remove_file(root).expect("remove test file");
    }

    #[test]
    fn the_fallback_icon_is_the_expected_size() {
        let image = fallback_icon();
        assert_eq!((image.width(), image.height()), (26, 26));
        assert_eq!(image.pixel(2, 3), Some([45, 140, 215, 255]));
        assert_eq!(image.pixel(26, 0), None);
    }

    #[test]
    fn images_check_their_size_and_unpremultiply() {
        assert!(Image::from_rgba(2, 2, vec![0; 15]).is_none());
        assert!(Image::from_rgba(0, 0, Vec::new()).is_none());
        let image = Image::from_premultiplied_rgba(1, 1, vec![64, 32, 0, 128]).expect("1x1");
        assert_eq!(image.pixels(), &[128, 64, 0, 128]);
        let other = Image::from_rgba(1, 1, vec![0; 4]).expect("1x1");
        assert_ne!(image.id(), other.id());
    }

    #[test]
    fn images_encode_as_png() {
        let image = Image::from_rgba(2, 1, vec![1, 2, 3, 4, 5, 6, 7, 8]).expect("2x1");
        let bytes = image.encode_png().expect("encoded");
        let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
        let mut reader = decoder.read_info().expect("png header");
        let mut raster = vec![0; reader.output_buffer_size().expect("buffer size")];
        reader.next_frame(&mut raster).expect("png frame");
        assert_eq!(raster, image.pixels());
    }
}
