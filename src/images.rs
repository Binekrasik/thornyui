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
pub const FILE_LIMIT: u64 = 1_048_576;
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
            bytes: 8 * 1024 * 1024,
        },
    );
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let (width, height) = (reader.info().width, reader.info().height);
    if width == 0 || height == 0 || width > 1024 || height > 1024 {
        return None;
    }
    let mut raster = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut raster).ok()?;
    let channels = info.color_type.samples();
    let size = physical_size;
    let mut pixels = vec![0; usize::try_from(size * size * 4).ok()?];
    let target_w = (size * width / width.max(height)).max(1);
    let target_h = (size * height / width.max(height)).max(1);
    for y in 0..target_h {
        for x in 0..target_w {
            let source = usize::try_from((y * height / target_h) * width + x * width / target_w)
                .ok()?
                * channels;
            let color = raster.get(source..source + channels)?;
            let rgba = match info.color_type {
                png::ColorType::Rgba => [color[0], color[1], color[2], color[3]],
                png::ColorType::Rgb => [color[0], color[1], color[2], 255],
                png::ColorType::GrayscaleAlpha => [color[0], color[0], color[0], color[1]],
                png::ColorType::Grayscale => [color[0], color[0], color[0], 255],
                png::ColorType::Indexed => return None,
            };
            let target = usize::try_from(
                ((y + (size - target_h) / 2) * size + x + (size - target_w) / 2) * 4,
            )
            .ok()?;
            pixels[target..target + 4].copy_from_slice(&rgba);
        }
    }
    Some(pixels)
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
