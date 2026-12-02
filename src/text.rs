//! Single-line text shaping, measurement and glyph rasterization.
use crate::{fonts, images::Image, theme::LINE_HEIGHT};
use cosmic_text::{
    Align, Attrs, Buffer, CacheKey, Family, FontSystem, Metrics, Shaping, SwashCache, SwashContent,
    Weight, Wrap, fontdb,
};
use std::{collections::HashMap, sync::Arc};

const ELLIPSIS: &str = "…";
/// Longest input considered by [`single_line`], in characters, before control filtering.
pub const MAX_LABEL_CHARS: usize = 1024;

/// Removes control characters and limits `text` to [`MAX_LABEL_CHARS`] before filtering.
///
/// The shaper lays out control characters as line breaks; shell labels are always one line.
pub fn single_line(text: &str) -> String {
    text.chars()
        .take(MAX_LABEL_CHARS)
        .filter(|character| !character.is_control())
        .collect()
}

/// The inline direction of the shell's language.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Direction {
    /// English and other left-to-right languages.
    #[default]
    LeftToRight,
    /// Arabic, Hebrew and other right-to-left languages.
    RightToLeft,
}

impl Direction {
    /// Whether this is [`Direction::RightToLeft`].
    pub const fn is_rtl(self) -> bool {
        matches!(self, Self::RightToLeft)
    }
}

/// A font weight from 100 (thin) to 900 (black).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FontWeight(pub u16);

impl FontWeight {
    /// Body text.
    pub const NORMAL: Self = Self(400);
    /// Headings and emphasis.
    pub const MEDIUM: Self = Self(500);
    /// Strong emphasis.
    pub const BOLD: Self = Self(700);
}

/// Most rasterized glyphs kept before the cache starts over.
const MAX_GLYPHS: usize = 4096;

/// A rasterized glyph and its offset from the pen position, in physical pixels.
#[derive(Clone)]
struct Raster {
    image: Arc<Image>,
    left: i32,
    top: i32,
    mask: bool,
}

/// Fonts, shaping and a bounded cache of rasterized glyphs.
///
/// Building one scans the system's fonts, which takes a moment, so keep one per application.
pub struct TextSystem {
    fonts: FontSystem,
    rasterizer: SwashCache,
    glyphs: HashMap<CacheKey, Option<Raster>>,
}

impl TextSystem {
    /// The system's fonts plus the bundled typeface, falling back through
    /// [`FONT_FALLBACKS`](crate::fonts::FONT_FALLBACKS).
    pub fn new() -> Self {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        Self::with_database(db)
    }

    /// Only the bundled typeface, so text draws the same on every machine.
    ///
    /// Characters the typeface lacks draw nothing. Suits tests and reproducible renders.
    pub fn bundled_only() -> Self {
        Self::with_database(fontdb::Database::new())
    }

    fn with_database(mut db: fontdb::Database) -> Self {
        db.set_sans_serif_family(crate::FONT_FAMILY);
        let locale = sys_locale::get_locale().unwrap_or_else(|| "en-US".to_owned());
        let mut fonts =
            FontSystem::new_with_locale_and_db_and_fallback(locale, db, fonts::ShellFallback);
        fonts::register(&mut fonts);
        Self {
            fonts,
            rasterizer: SwashCache::new(),
            glyphs: HashMap::new(),
        }
    }

    /// The underlying font system, for loading more fonts.
    pub fn font_system_mut(&mut self) -> &mut FontSystem {
        &mut self.fonts
    }

    /// The width of `text` at `size` logical pixels in the shell font and weight.
    pub fn measure(&mut self, text: &str, size: f32, weight: FontWeight) -> f32 {
        let buffer = self.layout(text, size, weight);
        buffer
            .layout_runs()
            .map(|run| run.line_w)
            .fold(0.0, f32::max)
    }

    /// Shapes `text` as one line at `size` logical pixels and rasterizes it at `scale` physical
    /// pixels per logical pixel.
    pub fn shape(&mut self, text: &str, size: f32, weight: FontWeight, scale: f32) -> ShapedLine {
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        let buffer = self.layout(text, size * scale, weight);
        let mut placed = Vec::new();
        let mut width = 0.0_f32;
        for run in buffer.layout_runs() {
            width = width.max(run.line_w);
            for glyph in run.glyphs {
                let physical = glyph.physical((0.0, run.line_y), 1.0);
                if let Some(raster) = self.raster(physical.cache_key) {
                    placed.push(ShapedGlyph {
                        image: raster.image,
                        x: physical.x + raster.left,
                        y: physical.y - raster.top,
                        mask: raster.mask,
                    });
                }
            }
        }
        if self.glyphs.len() > MAX_GLYPHS {
            self.glyphs.clear();
        }
        ShapedLine {
            width: width / scale,
            height: size * LINE_HEIGHT,
            scale,
            glyphs: placed,
        }
    }

    fn layout(&mut self, text: &str, size: f32, weight: FontWeight) -> Buffer {
        let size = if size.is_finite() { size.max(1.0) } else { 1.0 };
        let mut buffer = Buffer::new(&mut self.fonts, Metrics::new(size, size * LINE_HEIGHT));
        buffer.set_wrap(Wrap::None);
        buffer.set_size(None, None);
        let attrs = Attrs::new()
            .family(Family::Name(crate::FONT_FAMILY))
            .weight(Weight(weight.0));
        buffer.set_text(text, &attrs, Shaping::Advanced, Some(Align::Left));
        buffer.shape_until_scroll(&mut self.fonts, false);
        buffer
    }

    fn raster(&mut self, key: CacheKey) -> Option<Raster> {
        if let Some(cached) = self.glyphs.get(&key) {
            return cached.clone();
        }
        let raster = self
            .rasterizer
            .get_image_uncached(&mut self.fonts, key)
            .and_then(|swash| {
                let (width, height) = (swash.placement.width, swash.placement.height);
                let (pixels, mask) = match swash.content {
                    SwashContent::Mask => (
                        swash
                            .data
                            .iter()
                            .flat_map(|&coverage| [255, 255, 255, coverage])
                            .collect(),
                        true,
                    ),
                    SwashContent::Color => (swash.data, false),
                    SwashContent::SubpixelMask => (
                        swash
                            .data
                            .as_chunks::<4>()
                            .0
                            .iter()
                            .flat_map(|pixel| {
                                let coverage =
                                    pixel[..3].iter().map(|&c| u16::from(c)).sum::<u16>() / 3;
                                [255, 255, 255, u8::try_from(coverage).unwrap_or(u8::MAX)]
                            })
                            .collect(),
                        true,
                    ),
                };
                let image = if mask {
                    Image::from_rgba(width, height, pixels)
                } else {
                    Image::from_premultiplied_rgba(width, height, pixels)
                }?;
                Some(Raster {
                    image: Arc::new(image),
                    left: swash.placement.left,
                    top: swash.placement.top,
                    mask,
                })
            });
        self.glyphs.insert(key, raster.clone());
        raster
    }
}

impl Default for TextSystem {
    fn default() -> Self {
        Self::new()
    }
}

/// A shaped line of text, ready for [`Scene::text`](crate::scene::Scene::text).
#[derive(Clone)]
pub struct ShapedLine {
    width: f32,
    height: f32,
    scale: f32,
    glyphs: Vec<ShapedGlyph>,
}

impl ShapedLine {
    /// Advance width in logical pixels.
    pub const fn width(&self) -> f32 {
        self.width
    }

    /// Line box height in logical pixels; the baseline sits inside it as the font places it.
    pub const fn height(&self) -> f32 {
        self.height
    }

    /// The physical pixels per logical pixel the glyphs were rasterized at.
    pub const fn scale(&self) -> f32 {
        self.scale
    }

    pub(crate) fn glyphs(&self) -> &[ShapedGlyph] {
        &self.glyphs
    }
}

/// One rasterized glyph, positioned in physical pixels from the line box's top-left corner.
#[derive(Clone)]
pub(crate) struct ShapedGlyph {
    pub(crate) image: Arc<Image>,
    pub(crate) x: i32,
    pub(crate) y: i32,
    /// Whether `image` is coverage drawn in the text color, rather than a color glyph.
    pub(crate) mask: bool,
}

/// Shortens `text` to `width` with a trailing ellipsis and returns it whole when it fits.
///
/// Many truncations drop the whitespace before their ellipsis, pulling it against the previous
/// word. This keeps the text's last character, whitespace or not.
pub fn fit_text(text: &str, width: f32, mut measure: impl FnMut(&str) -> f32) -> String {
    if measure(text) <= width {
        return text.to_owned();
    }
    let mut fits = |end: usize| {
        let mut candidate = text[..end].to_owned();
        candidate.push_str(ELLIPSIS);
        (measure(&candidate) <= width).then_some(candidate)
    };
    let ends: Vec<usize> = text
        .char_indices()
        .map(|(index, _)| index)
        .skip(1)
        .collect();
    let widest = ends.partition_point(|end| fits(*end).is_some());
    // Kerning can make widths non-monotonic near the limit, so confirm the prefix that gets kept.
    ends[..widest]
        .iter()
        .rev()
        .find_map(|end| fits(*end))
        .or_else(|| fits(0))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn char_width(text: &str) -> f32 {
        f32::from(u16::try_from(text.chars().count()).expect("short test text"))
    }

    #[test]
    fn single_line_keeps_the_first_1024_characters_before_removing_control_characters() {
        assert_eq!(single_line("first\nsecond\t\0"), "firstsecond");
        let mut raw = "\n".repeat(MAX_LABEL_CHARS);
        raw.push_str("past the limit");
        assert_eq!(single_line(&raw), "");
    }

    #[test]
    fn a_label_that_fits_stays_whole() {
        assert_eq!(fit_text("short", 5.0, char_width), "short");
    }

    #[test]
    fn a_cut_label_keeps_the_space_before_its_ellipsis() {
        assert_eq!(fit_text("that long", 6.0, char_width), "that …");
    }

    #[test]
    fn a_label_with_no_room_for_a_character_keeps_at_most_the_ellipsis() {
        assert_eq!(fit_text("wide", 1.0, char_width), ELLIPSIS);
        assert_eq!(fit_text("wide", 0.5, char_width), "");
    }

    #[test]
    fn the_bundled_font_shapes_and_measures_text() {
        let mut text = TextSystem::bundled_only();
        let short = text.measure("Start", 14.0, FontWeight::NORMAL);
        let long = text.measure("Start menu", 14.0, FontWeight::NORMAL);
        assert!(short > 20.0 && long > short, "{short} {long}");
        let line = text.shape("Start", 14.0, FontWeight::NORMAL, 2.0);
        assert!(
            (line.width() - short).abs() < 1.0,
            "{} {short}",
            line.width()
        );
        assert_eq!(line.glyphs().len(), 5);
        assert!(line.glyphs().iter().all(|glyph| glyph.mask));
        let bottom = line
            .glyphs()
            .iter()
            .map(|glyph| glyph.y + i32::try_from(glyph.image.height()).expect("small"))
            .max()
            .expect("glyphs");
        assert!(
            bottom <= 37,
            "glyphs stay inside the 2× line box, bottom at {bottom}"
        );
        assert!(text.measure("", 14.0, FontWeight::NORMAL) < f32::EPSILON);
    }

    #[test]
    fn shaped_lines_start_at_the_line_origin() {
        let mut text = TextSystem::bundled_only();
        let line = text.shape("abc", 14.0, FontWeight::MEDIUM, 1.0);
        let left = line
            .glyphs()
            .iter()
            .map(|glyph| glyph.x)
            .min()
            .expect("glyphs");
        assert!((0..3).contains(&left), "{left}");
    }
}
