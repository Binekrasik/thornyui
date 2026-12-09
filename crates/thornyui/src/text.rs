//! Single-line and multi-line text shaping, layout, hit-testing and glyph rasterization.
use crate::{Bounds, fonts, images::Image, theme::LINE_HEIGHT};
use cosmic_text::{
    Align, Attrs, Buffer, CacheKey, Cursor as CosmicCursor, Family, FeatureTag, FontFeatures,
    FontSystem, Metrics, Shaping, SwashCache, SwashContent, Weight, Wrap, fontdb,
};
use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    ops::Range,
    sync::Arc,
};
use unicode_segmentation::UnicodeSegmentation;

const ELLIPSIS: &str = "…";
/// Longest input considered by [`single_line`], in characters, before control filtering.
pub const MAX_LABEL_CHARS: usize = 1024;
/// Most cached multi-line layouts kept in [`TextSystem`].
const MAX_LAYOUTS: usize = 512;
/// How many frames an unused cached layout stays before [`TextSystem::end_frame`] evicts it.
const LAYOUT_TTL_FRAMES: u64 = 4;
/// Most cached single lines kept in [`TextSystem`].
const MAX_LINES: usize = 4096;
/// How many frames an unused cached single line stays before [`TextSystem::end_frame`] evicts
/// it. Lines are small, and windows that keep their content between frames reuse them while other
/// windows draw.
const LINE_TTL_FRAMES: u64 = 240;
/// Width of the highlight drawn for a selected line break, in logical pixels.
const NEWLINE_HIGHLIGHT_WIDTH: f32 = 4.0;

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
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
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

/// How lines wrap when text exceeds a maximum width.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextWrap {
    /// Never wrap; lines break only on explicit newlines.
    None,
    /// Wrap at word boundaries.
    Word,
    /// Wrap at any glyph boundary.
    Glyph,
    /// Wrap at word boundaries, breaking long words that do not fit on one line.
    #[default]
    WordOrGlyph,
}

impl TextWrap {
    const fn to_cosmic(self) -> Wrap {
        match self {
            Self::None => Wrap::None,
            Self::Word => Wrap::Word,
            Self::Glyph => Wrap::Glyph,
            Self::WordOrGlyph => Wrap::WordOrGlyph,
        }
    }
}

/// Horizontal alignment of laid-out text within its available width.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextAlign {
    /// The start edge of the text's [`Direction`].
    #[default]
    Start,
    /// Centered within the available width.
    Center,
    /// The end edge of the text's [`Direction`].
    End,
}

impl TextAlign {
    const fn to_cosmic(self, direction: Direction) -> Align {
        match (self, direction) {
            (Self::Start, Direction::LeftToRight) | (Self::End, Direction::RightToLeft) => {
                Align::Left
            }
            (Self::Center, _) => Align::Center,
            (Self::End, Direction::LeftToRight) | (Self::Start, Direction::RightToLeft) => {
                Align::Right
            }
        }
    }
}

/// The typeface text is set in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FontFamily {
    /// The bundled typeface, [`FONT_FAMILY`](crate::FONT_FAMILY).
    #[default]
    Sans,
    /// The system's monospace typeface, the first that fontconfig's `monospace` alias prefers,
    /// or else the first installed monospaced family by name. Ligatures and contextual
    /// alternates are off, so every character draws as itself, as source code and plain text
    /// editors need. The first text set in it scans the system's fonts. A
    /// [`TextSystem::bundled_only`] system has no monospace typeface and sets it in the
    /// bundled one.
    Monospace,
}

/// Which side of a soft line wrap a caret at the wrap boundary belongs to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Affinity {
    /// At the end of the preceding visual line.
    Before,
    /// At the start of the following visual line.
    #[default]
    After,
}

impl Affinity {
    const fn from_cosmic(affinity: cosmic_text::Affinity) -> Self {
        match affinity {
            cosmic_text::Affinity::Before => Self::Before,
            cosmic_text::Affinity::After => Self::After,
        }
    }
}

/// Parameters controlling how [`TextSystem::layout_text`] shapes and wraps text.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    /// Font size in logical pixels.
    pub size: f32,
    /// Font weight.
    pub weight: FontWeight,
    /// Typeface.
    pub family: FontFamily,
    /// Line-wrapping rule.
    pub wrap: TextWrap,
    /// Horizontal alignment.
    pub align: TextAlign,
    /// Base inline direction for [`TextAlign::Start`] and [`TextAlign::End`].
    pub direction: Direction,
    /// Maximum number of visual lines to keep before truncating with an ellipsis.
    pub max_lines: Option<usize>,
    /// Line height as a multiple of [`size`](Self::size).
    pub line_height: f32,
}

impl TextStyle {
    /// A single-line style at `size` logical pixels.
    pub const fn single_line(size: f32, weight: FontWeight) -> Self {
        Self {
            size,
            weight,
            family: FontFamily::Sans,
            wrap: TextWrap::None,
            align: TextAlign::Start,
            direction: Direction::LeftToRight,
            max_lines: Some(1),
            line_height: LINE_HEIGHT,
        }
    }

    /// A wrapping multi-line style at `size` logical pixels.
    pub const fn multiline(size: f32, weight: FontWeight) -> Self {
        Self {
            size,
            weight,
            family: FontFamily::Sans,
            wrap: TextWrap::WordOrGlyph,
            align: TextAlign::Start,
            direction: Direction::LeftToRight,
            max_lines: None,
            line_height: LINE_HEIGHT,
        }
    }
}

/// Metrics of one visual line in a [`TextLayout`], in logical pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct LineMetrics {
    /// Top edge relative to the layout's origin.
    pub top: f32,
    /// Baseline Y offset relative to the layout's origin.
    pub baseline: f32,
    /// Line box height.
    pub height: f32,
    /// Rendered advance width of this visual line.
    pub width: f32,
    /// Byte range in the original text covered by this visual line (excluding trailing line break).
    pub range: Range<usize>,
    /// Zero-based paragraph (logical line) index.
    pub paragraph: usize,
    /// Whether this paragraph is right-to-left.
    pub rtl: bool,
}

/// A font weight from 100 (thin) to 900 (black).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FontWeight(pub u16);

impl FontWeight {
    /// Running text.
    pub const NORMAL: Self = Self(400);
    /// Labels and body text in controls.
    pub const MEDIUM: Self = Self(500);
    /// Headings and button labels.
    pub const SEMIBOLD: Self = Self(600);
    /// Strong emphasis.
    pub const BOLD: Self = Self(700);
}

/// Most rasterized glyphs kept. Past it, the least recently used quarter is dropped.
const MAX_GLYPHS: usize = 4096;

/// A rasterized glyph and its offset from the pen position, in physical pixels.
#[derive(Clone)]
struct Raster {
    image: Arc<Image>,
    left: i32,
    top: i32,
    mask: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct LayoutKey {
    text_hash: u64,
    text_len: usize,
    size_bits: u32,
    line_height_bits: u32,
    weight: FontWeight,
    family: FontFamily,
    wrap: TextWrap,
    align: TextAlign,
    direction: Direction,
    max_lines: Option<usize>,
    width_key: Option<u32>,
    scale_bits: u32,
}

/// A single line of text at one physical font size and weight.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct LineKey {
    text_hash: u64,
    text_len: usize,
    size_bits: u32,
    weight: FontWeight,
}

/// A shaped single line: its width at the key's size and, once a frame drew it, its glyphs.
struct CachedLine {
    text: String,
    width: f32,
    glyphs: Option<Arc<[ShapedGlyph]>>,
    last_used: u64,
}

struct CachedLayout {
    text: String,
    layout: Arc<TextLayout>,
    last_used: u64,
}

/// Whether a [`TextSystem`] draws with the system's fonts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SystemFonts {
    /// Only the bundled typeface, for good.
    Never,
    /// Not scanned yet: the first text the bundled typeface cannot draw scans them.
    Pending,
    /// Scanned and in the font database.
    Loaded,
}

/// Fonts, shaping and bounded caches of rasterized glyphs and laid-out text.
///
/// The caches make it worth keeping one per application.
pub struct TextSystem {
    fonts: FontSystem,
    system_fonts: SystemFonts,
    rasterizer: SwashCache,
    /// Rasterized glyphs and the frame each was last used in.
    glyphs: HashMap<CacheKey, (Option<Raster>, u64)>,
    layouts: HashMap<LayoutKey, CachedLayout>,
    lines: HashMap<LineKey, CachedLine>,
    frame: u64,
}

impl TextSystem {
    /// The bundled typeface plus the system's fonts, falling back through
    /// [`FONT_FALLBACKS`](crate::fonts::FONT_FALLBACKS).
    ///
    /// The system's fonts are scanned the first time text needs a character the bundled
    /// typeface lacks, or [`font_system_mut`](Self::font_system_mut) is called, because the
    /// scan reads every installed font file: tens of milliseconds and a few megabytes on a
    /// typical desktop. Text the bundled typeface covers never pays for it.
    pub fn new() -> Self {
        Self::with_system_fonts(SystemFonts::Pending)
    }

    /// Only the bundled typeface, so text draws the same on every machine.
    ///
    /// Characters the typeface lacks draw nothing. Suits tests and reproducible renders.
    pub fn bundled_only() -> Self {
        Self::with_system_fonts(SystemFonts::Never)
    }

    fn with_system_fonts(system_fonts: SystemFonts) -> Self {
        let mut db = fontdb::Database::new();
        db.set_sans_serif_family(crate::FONT_FAMILY);
        let locale = sys_locale::get_locale().unwrap_or_else(|| "en-US".to_owned());
        let mut fonts =
            FontSystem::new_with_locale_and_db_and_fallback(locale, db, fonts::ShellFallback);
        fonts::register(&mut fonts);
        Self {
            fonts,
            system_fonts,
            rasterizer: SwashCache::new(),
            glyphs: HashMap::new(),
            layouts: HashMap::new(),
            lines: HashMap::new(),
            frame: 0,
        }
    }

    /// The underlying font system, for loading more fonts.
    ///
    /// Scans the system's fonts first if [`TextSystem::new`] has not yet, so the database is
    /// complete.
    pub fn font_system_mut(&mut self) -> &mut FontSystem {
        self.load_system_fonts();
        &mut self.fonts
    }

    /// Scans the system's fonts into the database once, if this system uses them.
    ///
    /// The font system is built again around the grown database, because cosmic-text sorts
    /// fonts into fallback lists only when it is built. Font IDs stay the same, so cached
    /// glyphs, lines and layouts remain valid.
    fn load_system_fonts(&mut self) {
        if self.system_fonts != SystemFonts::Pending {
            return;
        }
        self.system_fonts = SystemFonts::Loaded;
        let placeholder = FontSystem::new_with_locale_and_db_and_fallback(
            String::new(),
            fontdb::Database::new(),
            fonts::ShellFallback,
        );
        let (locale, mut db) = std::mem::replace(&mut self.fonts, placeholder).into_locale_and_db();
        db.load_system_fonts();
        choose_monospace(&mut db);
        self.fonts =
            FontSystem::new_with_locale_and_db_and_fallback(locale, db, fonts::ShellFallback);
    }

    /// Advances the frame counter and evicts cached [`TextLayout`] entries that were not used
    /// recently.
    pub fn end_frame(&mut self) {
        self.frame = self.frame.wrapping_add(1);
        let cutoff = self.frame.saturating_sub(LAYOUT_TTL_FRAMES);
        self.layouts.retain(|_, entry| entry.last_used >= cutoff);
        let cutoff = self.frame.saturating_sub(LINE_TTL_FRAMES);
        self.lines.retain(|_, entry| entry.last_used >= cutoff);
    }

    /// The width of `text` at `size` logical pixels in the shell font and weight.
    pub fn measure(&mut self, text: &str, size: f32, weight: FontWeight) -> f32 {
        self.line(text, size, weight, false).0
    }

    /// Shapes `text` as one line at `size` logical pixels and rasterizes it at `scale` physical
    /// pixels per logical pixel.
    pub fn shape(&mut self, text: &str, size: f32, weight: FontWeight, scale: f32) -> ShapedLine {
        let scale = valid_scale(scale);
        let (width, glyphs) = self.line(text, size * scale, weight, true);
        ShapedLine {
            width: width / scale,
            height: size * LINE_HEIGHT,
            scale,
            glyphs: glyphs.unwrap_or_else(|| Arc::new([])),
        }
    }

    /// The width of `text` as one line at `size` pixels and, when `glyphs` is set, its glyphs
    /// rasterized at that size. Both come from the line cache when it has them.
    fn line(
        &mut self,
        text: &str,
        size: f32,
        weight: FontWeight,
        glyphs: bool,
    ) -> (f32, Option<Arc<[ShapedGlyph]>>) {
        let size = if size.is_finite() { size.max(1.0) } else { 1.0 };
        let mut hasher = DefaultHasher::new();
        text.hash(&mut hasher);
        let key = LineKey {
            text_hash: hasher.finish(),
            text_len: text.len(),
            size_bits: size.to_bits(),
            weight,
        };
        if let Some(entry) = self.lines.get_mut(&key)
            && entry.text == text
            && (!glyphs || entry.glyphs.is_some())
        {
            entry.last_used = self.frame;
            return (entry.width, entry.glyphs.clone());
        }
        let buffer = self.layout(text, size, weight);
        let mut placed = Vec::new();
        let mut width = 0.0_f32;
        for run in buffer.layout_runs() {
            width = width.max(run.line_w);
            if !glyphs {
                continue;
            }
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
        self.trim_glyphs();
        let placed: Option<Arc<[ShapedGlyph]>> = glyphs.then(|| placed.into());
        if self.lines.len() >= MAX_LINES {
            let cutoff = self.frame.saturating_sub(1);
            self.lines.retain(|_, entry| entry.last_used >= cutoff);
            if self.lines.len() >= MAX_LINES {
                self.lines.clear();
            }
        }
        self.lines.insert(
            key,
            CachedLine {
                text: text.to_owned(),
                width,
                glyphs: placed.clone(),
                last_used: self.frame,
            },
        );
        (width, placed)
    }

    /// Shapes, wraps and caches `text` according to `style`, constrained to `max_width` logical
    /// pixels (when `Some` and finite) and rasterized at `scale`.
    pub fn layout_text(
        &mut self,
        text: &str,
        style: &TextStyle,
        max_width: Option<f32>,
        scale: f32,
    ) -> Arc<TextLayout> {
        let scale = valid_scale(scale);
        let size = if style.size.is_finite() {
            style.size.max(1.0)
        } else {
            1.0
        };
        let line_mult = if style.line_height.is_finite() && style.line_height > 0.0 {
            style.line_height
        } else {
            LINE_HEIGHT
        };
        let max_width = max_width
            .filter(|w| w.is_finite() && *w >= 0.0)
            .map(|w| (w * scale).round() / scale);
        let key = layout_key(text, size, line_mult, style, max_width, scale);
        if let Some(entry) = self.layouts.get_mut(&key)
            && entry.text == text
        {
            entry.last_used = self.frame;
            return Arc::clone(&entry.layout);
        }

        let built = Arc::new(self.build_layout(text, size, line_mult, style, max_width, scale));
        if self.layouts.len() >= MAX_LAYOUTS {
            let cutoff = self.frame.saturating_sub(1);
            self.layouts.retain(|_, entry| entry.last_used >= cutoff);
            if self.layouts.len() >= MAX_LAYOUTS {
                self.layouts.clear();
            }
        }
        self.layouts.insert(
            key,
            CachedLayout {
                text: text.to_owned(),
                layout: Arc::clone(&built),
                last_used: self.frame,
            },
        );
        built
    }

    fn build_layout(
        &mut self,
        text: &str,
        size: f32,
        line_mult: f32,
        style: &TextStyle,
        max_width: Option<f32>,
        scale: f32,
    ) -> TextLayout {
        let physical_size = size * scale;
        let physical_line_height = physical_size * line_mult;
        let physical_width = max_width.map(|w| w * scale);
        let cosmic_align = style.align.to_cosmic(style.direction);

        let mut buffer = self.shape_buffer(
            text,
            physical_size,
            physical_line_height,
            (style.weight, style.family),
            style.wrap.to_cosmic(),
            cosmic_align,
            physical_width,
        );

        let mut truncated = false;
        let mut effective_text_len = text.len();

        if let Some(max_lines) = style.max_lines
            && max_lines > 0
            && let Some(clipped) = self.truncate_to_max_lines(
                text,
                &buffer,
                max_lines,
                size,
                style,
                max_width,
                physical_width,
            )
        {
            truncated = true;
            effective_text_len = clipped.len();
            buffer = self.shape_buffer(
                &clipped,
                physical_size,
                physical_line_height,
                (style.weight, style.family),
                style.wrap.to_cosmic(),
                cosmic_align,
                physical_width,
            );
        }

        let line_starts = compute_line_starts(&buffer);
        let line_lens: Vec<usize> = buffer.lines.iter().map(|line| line.text().len()).collect();
        let line_endings: Vec<usize> = buffer
            .lines
            .iter()
            .map(|line| line.ending().as_str().len())
            .collect();
        let logical_line_height = size * line_mult;
        let (lines, glyphs, width, height) = self.collect_runs(
            &buffer,
            &line_starts,
            scale,
            logical_line_height,
            style.direction.is_rtl(),
        );

        TextLayout {
            width,
            height,
            line_height: logical_line_height,
            scale,
            text_len: effective_text_len,
            truncated,
            lines,
            line_starts,
            line_lens,
            line_endings,
            glyphs,
            buffer,
        }
    }

    fn collect_runs(
        &mut self,
        buffer: &Buffer,
        line_starts: &[usize],
        scale: f32,
        logical_line_height: f32,
        rtl: bool,
    ) -> (Vec<LineMetrics>, Vec<ShapedGlyph>, f32, f32) {
        let mut lines = Vec::new();
        let mut glyphs = Vec::new();
        let mut width = 0.0_f32;
        let mut height = 0.0_f32;

        for run in buffer.layout_runs() {
            let base = line_starts.get(run.line_i).copied().unwrap_or(0);
            let (start, end) = if run.glyphs.is_empty() {
                (base, base)
            } else {
                let min_start = run.glyphs.iter().map(|g| g.start).min().unwrap_or(0);
                let max_end = run.glyphs.iter().map(|g| g.end).max().unwrap_or(min_start);
                (base + min_start, base + max_end)
            };
            let line_w = run.line_w / scale;
            let line_top = run.line_top / scale;
            let line_h = run.line_height / scale;
            width = width.max(line_w);
            height = height.max(line_top + line_h);
            lines.push(LineMetrics {
                top: line_top,
                baseline: run.line_y / scale,
                height: line_h,
                width: line_w,
                range: start..end,
                paragraph: run.line_i,
                rtl: run.rtl,
            });
            for glyph in run.glyphs {
                let physical = glyph.physical((0.0, run.line_y), 1.0);
                if let Some(raster) = self.raster(physical.cache_key) {
                    glyphs.push(ShapedGlyph {
                        image: raster.image,
                        x: physical.x + raster.left,
                        y: physical.y - raster.top,
                        mask: raster.mask,
                    });
                }
            }
        }

        self.trim_glyphs();
        if lines.is_empty() {
            height = logical_line_height;
            lines.push(LineMetrics {
                top: 0.0,
                baseline: logical_line_height * 0.8,
                height: logical_line_height,
                width: 0.0,
                range: 0..0,
                paragraph: 0,
                rtl,
            });
        }
        (lines, glyphs, width, height)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "internal helper truncating text to max_lines"
    )]
    fn truncate_to_max_lines(
        &mut self,
        text: &str,
        buffer: &Buffer,
        max_lines: usize,
        size: f32,
        style: &TextStyle,
        max_width: Option<f32>,
        physical_width: Option<f32>,
    ) -> Option<String> {
        let run_count = buffer.layout_runs().count();
        let single_line_overflow = max_lines == 1
            && style.wrap == TextWrap::None
            && physical_width.is_some_and(|w| {
                buffer
                    .layout_runs()
                    .next()
                    .is_some_and(|run| run.line_w > w + 0.5)
            });
        if run_count <= max_lines && !single_line_overflow {
            return None;
        }
        let line_starts = compute_line_starts(buffer);
        let target_index = (max_lines - 1).min(run_count.saturating_sub(1));
        let cut = buffer
            .layout_runs()
            .nth(target_index)
            .map_or((0, text.len()), |run| {
                let base = line_starts.get(run.line_i).copied().unwrap_or(0);
                // Glyphs of a right-to-left run come in visual order, so the first one is not
                // the run's first character.
                let run_start = run.glyphs.iter().map(|g| g.start).min().unwrap_or(0);
                let prefix_end = text.floor_char_boundary((base + run_start).min(text.len()));
                let rest_end = text.floor_char_boundary((base + run.text.len()).min(text.len()));
                (prefix_end, rest_end.max(prefix_end))
            });

        let mut clipped = text[..cut.0].to_owned();
        let tail_source = &text[cut.0..cut.1];
        let fitted_tail = if let Some(width) = max_width {
            fit_text(tail_source, width, |candidate| {
                self.measure(candidate, size, style.weight)
            })
        } else {
            format!("{tail_source}{ELLIPSIS}")
        };
        clipped.push_str(&fitted_tail);
        Some(clipped)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "internal helper constructing a cosmic-text Buffer"
    )]
    fn shape_buffer(
        &mut self,
        text: &str,
        physical_size: f32,
        physical_line_height: f32,
        (weight, family): (FontWeight, FontFamily),
        wrap: Wrap,
        align: Align,
        physical_width: Option<f32>,
    ) -> Buffer {
        let attrs = Attrs::new().weight(Weight(weight.0));
        let attrs = match family {
            FontFamily::Monospace if self.system_fonts != SystemFonts::Never => {
                self.load_system_fonts();
                let mut features = FontFeatures::new();
                features
                    .disable(FeatureTag::STANDARD_LIGATURES)
                    .disable(FeatureTag::CONTEXTUAL_LIGATURES)
                    .disable(FeatureTag::CONTEXTUAL_ALTERNATES);
                attrs.family(Family::Monospace).font_features(features)
            }
            FontFamily::Sans | FontFamily::Monospace => {
                attrs.family(Family::Name(crate::FONT_FAMILY))
            }
        };
        let mut buffer = Buffer::new(
            &mut self.fonts,
            Metrics::new(physical_size, physical_line_height),
        );
        buffer.set_wrap(wrap);
        buffer.set_size(physical_width, None);
        buffer.set_text(text, &attrs, Shaping::Advanced, Some(align));
        buffer.shape_until_scroll(&mut self.fonts, false);
        let missing = || {
            buffer
                .layout_runs()
                .any(|run| run.glyphs.iter().any(|glyph| glyph.glyph_id == 0))
        };
        if self.system_fonts == SystemFonts::Pending && missing() {
            // A character the bundled typeface lacks: shape again with the system's fonts.
            self.load_system_fonts();
            return self.shape_buffer(
                text,
                physical_size,
                physical_line_height,
                (weight, family),
                wrap,
                align,
                physical_width,
            );
        }
        buffer
    }

    fn layout(&mut self, text: &str, size: f32, weight: FontWeight) -> Buffer {
        let size = if size.is_finite() { size.max(1.0) } else { 1.0 };
        self.shape_buffer(
            text,
            size,
            size * LINE_HEIGHT,
            (weight, FontFamily::Sans),
            Wrap::None,
            Align::Left,
            None,
        )
    }

    /// Drops the least recently used quarter of the glyphs once there are more than
    /// [`MAX_GLYPHS`]. Glyphs on screen stay, because their lines and layouts hold their images.
    fn trim_glyphs(&mut self) {
        if self.glyphs.len() <= MAX_GLYPHS {
            return;
        }
        let mut ages: Vec<u64> = self.glyphs.values().map(|(_, used)| *used).collect();
        let quarter = ages.len() / 4;
        let (_, cutoff, _) = ages.select_nth_unstable(quarter);
        let cutoff = *cutoff;
        self.glyphs.retain(|_, (_, used)| *used > cutoff);
    }

    fn raster(&mut self, key: CacheKey) -> Option<Raster> {
        if let Some((cached, used)) = self.glyphs.get_mut(&key) {
            *used = self.frame;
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
        self.glyphs.insert(key, (raster.clone(), self.frame));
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
    glyphs: Arc<[ShapedGlyph]>,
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

/// A laid-out and rasterized block of single-line or multi-line text, ready for painting,
/// hit-testing, caret positioning and selection highlighting.
pub struct TextLayout {
    width: f32,
    height: f32,
    line_height: f32,
    scale: f32,
    text_len: usize,
    truncated: bool,
    lines: Vec<LineMetrics>,
    line_starts: Vec<usize>,
    line_lens: Vec<usize>,
    line_endings: Vec<usize>,
    glyphs: Vec<ShapedGlyph>,
    buffer: Buffer,
}

impl TextLayout {
    /// Widest visual line in logical pixels.
    pub const fn width(&self) -> f32 {
        self.width
    }

    /// Total height of all visual lines in logical pixels.
    pub const fn height(&self) -> f32 {
        self.height
    }

    /// Height of one line box in logical pixels.
    pub const fn line_height(&self) -> f32 {
        self.line_height
    }

    /// Physical pixels per logical pixel the glyphs were rasterized at.
    pub const fn scale(&self) -> f32 {
        self.scale
    }

    /// Metrics for every visual line, top to bottom.
    pub fn lines(&self) -> &[LineMetrics] {
        &self.lines
    }

    /// Number of visual lines.
    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    /// Whether [`TextStyle::max_lines`] truncated the text.
    pub const fn is_truncated(&self) -> bool {
        self.truncated
    }

    pub(crate) fn glyphs(&self) -> &[ShapedGlyph] {
        &self.glyphs
    }

    /// The byte offset and wrap affinity nearest to `(x, y)` in logical pixels relative to the
    /// layout's top-left corner.
    pub fn hit(&self, x: f32, y: f32) -> (usize, Affinity) {
        if self.lines.is_empty() {
            return (0, Affinity::After);
        }
        let clamped_y = y.clamp(
            self.lines[0].top + 0.5,
            (self.height - 0.5).max(self.lines[0].top + 0.5),
        );
        let px = x * self.scale;
        let py = clamped_y * self.scale;
        if let Some(cursor) = self.buffer.hit(px, py) {
            return (
                self.cursor_to_offset(cursor),
                Affinity::from_cosmic(cursor.affinity),
            );
        }
        let Some(line) = self
            .lines
            .iter()
            .find(|line| clamped_y >= line.top && clamped_y < line.top + line.height)
            .or_else(|| self.lines.last())
        else {
            return (0, Affinity::After);
        };
        if x <= 0.0 {
            (line.range.start, Affinity::After)
        } else {
            (line.range.end, Affinity::Before)
        }
    }

    /// The visual line index containing `(offset, affinity)`.
    pub fn line_for_offset(&self, offset: usize, affinity: Affinity) -> usize {
        let offset = offset.min(self.text_len);
        let paragraph = self.paragraph_for_offset(offset);
        let mut first_in_paragraph = None;
        let mut last_in_paragraph = None;
        for (idx, line) in self.lines.iter().enumerate() {
            if line.paragraph != paragraph {
                continue;
            }
            if first_in_paragraph.is_none() {
                first_in_paragraph = Some(idx);
            }
            last_in_paragraph = Some(idx);
            let inside = if affinity == Affinity::Before {
                offset > line.range.start && offset <= line.range.end
            } else {
                offset >= line.range.start && offset < line.range.end
            };
            if inside {
                return idx;
            }
        }
        for (idx, line) in self.lines.iter().enumerate() {
            if line.paragraph == paragraph && offset >= line.range.start && offset <= line.range.end
            {
                return idx;
            }
        }
        last_in_paragraph.or(first_in_paragraph).unwrap_or(0)
    }

    /// Logical bounds of a 1 px caret at `(offset, affinity)` relative to the layout's origin.
    pub fn caret_rect(&self, offset: usize, affinity: Affinity) -> Bounds {
        let offset = offset.min(self.text_len);
        let vis_idx = self.line_for_offset(offset, affinity);
        let line = &self.lines[vis_idx];
        let cursor = self.offset_to_cursor(offset, affinity);
        let x = self.buffer.layout_runs().nth(vis_idx).map_or(0.0, |run| {
            let fallback = if offset <= line.range.start {
                if run.rtl { run.line_w } else { 0.0 }
            } else if run.rtl {
                0.0
            } else {
                run.line_w
            };
            let px = run.cursor_position(&cursor).unwrap_or(fallback);
            px / self.scale
        });
        Bounds::new(x, line.top, 1.0, line.height)
    }

    /// Logical highlight rectangles covering the byte range `range`.
    pub fn selection_rects(&self, range: Range<usize>) -> Vec<Bounds> {
        let start = range.start.min(self.text_len);
        let end = range.end.min(self.text_len);
        if start >= end {
            return Vec::new();
        }
        let start_cursor = self.offset_to_cursor(start, Affinity::After);
        let end_cursor = self.offset_to_cursor(end, Affinity::Before);
        let mut rects = Vec::new();
        let runs: Vec<_> = self.buffer.layout_runs().collect();
        for (idx, run) in runs.iter().enumerate() {
            if run.line_i < start_cursor.line || run.line_i > end_cursor.line {
                continue;
            }
            let top = run.line_top / self.scale;
            let height = run.line_height / self.scale;
            let mut had_span = false;
            for (left, width) in run.highlight(start_cursor, end_cursor) {
                let x = left / self.scale;
                let w = width / self.scale;
                if w > 0.0 {
                    rects.push(Bounds::new(x, top, w, height));
                    had_span = true;
                }
            }
            let is_last_visual_of_para = runs
                .get(idx + 1)
                .is_none_or(|next| next.line_i != run.line_i);
            let para_start = self.line_starts.get(run.line_i).copied().unwrap_or(0);
            let para_len = self.line_lens.get(run.line_i).copied().unwrap_or(0);
            let para_ending = self.line_endings.get(run.line_i).copied().unwrap_or(0);
            let includes_newline =
                is_last_visual_of_para && para_ending > 0 && end > para_start + para_len;
            if includes_newline {
                let end_x = run.line_w / self.scale;
                if had_span
                    && let Some(last) = rects.last_mut()
                    && (last.right() - end_x).abs() < 1.0
                {
                    last.width += NEWLINE_HIGHLIGHT_WIDTH;
                } else {
                    rects.push(Bounds::new(end_x, top, NEWLINE_HIGHLIGHT_WIDTH, height));
                }
            }
        }
        rects
    }

    /// Moves a caret up (`delta_lines < 0`) or down (`delta_lines > 0`) by visual lines,
    /// preserving `preferred_x` when supplied. Returns `(new_offset, new_affinity, target_x)`.
    pub fn move_vertical(
        &self,
        offset: usize,
        affinity: Affinity,
        preferred_x: Option<f32>,
        delta_lines: isize,
    ) -> (usize, Affinity, f32) {
        let caret = self.caret_rect(offset, affinity);
        let target_x = preferred_x.unwrap_or(caret.x);
        if self.lines.is_empty() {
            return (0, Affinity::After, target_x);
        }
        let current = self.line_for_offset(offset, affinity);
        let target = current.checked_add_signed(delta_lines);
        match target {
            None => (0, Affinity::After, target_x),
            Some(idx) if idx >= self.lines.len() => (self.text_len, Affinity::Before, target_x),
            Some(idx) => {
                let line = &self.lines[idx];
                let (new_offset, new_affinity) = self.hit(target_x, line.top + line.height * 0.5);
                (new_offset, new_affinity, target_x)
            }
        }
    }

    /// Byte range of the visual line containing `(offset, affinity)`.
    pub fn visual_line_bounds(&self, offset: usize, affinity: Affinity) -> Range<usize> {
        let idx = self.line_for_offset(offset, affinity);
        self.lines.get(idx).map_or(0..0, |line| line.range.clone())
    }

    /// Byte range of the paragraph (logical line, excluding its trailing newline) containing
    /// `offset`.
    pub fn paragraph_bounds(&self, offset: usize) -> Range<usize> {
        let paragraph = self.paragraph_for_offset(offset.min(self.text_len));
        let start = self.line_starts.get(paragraph).copied().unwrap_or(0);
        let len = self.line_lens.get(paragraph).copied().unwrap_or(0);
        start..start + len
    }

    fn paragraph_for_offset(&self, offset: usize) -> usize {
        if self.line_starts.is_empty() {
            return 0;
        }
        self.line_starts
            .partition_point(|&start| start <= offset)
            .saturating_sub(1)
    }

    fn offset_to_cursor(&self, offset: usize, affinity: Affinity) -> CosmicCursor {
        let paragraph = self.paragraph_for_offset(offset);
        let start = self.line_starts.get(paragraph).copied().unwrap_or(0);
        let len = self.line_lens.get(paragraph).copied().unwrap_or(0);
        let index = offset.saturating_sub(start).min(len);
        let cosmic_affinity = match affinity {
            Affinity::Before => cosmic_text::Affinity::Before,
            Affinity::After => cosmic_text::Affinity::After,
        };
        CosmicCursor::new_with_affinity(paragraph, index, cosmic_affinity)
    }

    fn cursor_to_offset(&self, cursor: CosmicCursor) -> usize {
        let start = self.line_starts.get(cursor.line).copied().unwrap_or(0);
        let len = self.line_lens.get(cursor.line).copied().unwrap_or(0);
        (start + cursor.index.min(len)).min(self.text_len)
    }
}

fn valid_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    }
}

fn compute_line_starts(buffer: &Buffer) -> Vec<usize> {
    let mut starts = Vec::with_capacity(buffer.lines.len());
    let mut offset = 0;
    for line in &buffer.lines {
        starts.push(offset);
        offset += line.text().len() + line.ending().as_str().len();
    }
    starts
}

/// Points the database's monospace family at an installed monospaced family, when the one
/// fontconfig's aliases named is missing.
fn choose_monospace(db: &mut fontdb::Database) {
    let named = db.family_name(&Family::Monospace).to_owned();
    let has = |face: &fontdb::FaceInfo, name: &str| {
        face.families.iter().any(|(family, _)| family == name)
    };
    if db.faces().any(|face| has(face, &named)) {
        return;
    }
    let first = db
        .faces()
        .filter(|face| face.monospaced)
        .filter_map(|face| face.families.first().map(|(family, _)| family.clone()))
        .min();
    if let Some(family) = first {
        db.set_monospace_family(family);
    }
}

fn layout_key(
    text: &str,
    size: f32,
    line_mult: f32,
    style: &TextStyle,
    max_width: Option<f32>,
    scale: f32,
) -> LayoutKey {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    LayoutKey {
        text_hash: hasher.finish(),
        text_len: text.len(),
        size_bits: size.to_bits(),
        line_height_bits: line_mult.to_bits(),
        weight: style.weight,
        family: style.family,
        wrap: style.wrap,
        align: style.align,
        direction: style.direction,
        max_lines: style.max_lines,
        width_key: max_width.map(f32::to_bits),
        scale_bits: scale.to_bits(),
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
    // Cut between grapheme clusters, so an accent, a joined emoji or a Hangul syllable never
    // loses part of itself to the ellipsis.
    let ends: Vec<usize> = text
        .grapheme_indices(true)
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
    fn monospace_gives_every_character_the_same_advance_without_ligatures() {
        let mut text = TextSystem::new();
        let has_monospace = text
            .font_system_mut()
            .db()
            .faces()
            .any(|face| face.monospaced);
        if !has_monospace {
            return;
        }
        let style = TextStyle {
            family: FontFamily::Monospace,
            ..TextStyle::single_line(14.0, FontWeight::NORMAL)
        };
        let width = |text: &mut TextSystem, content: &str| {
            text.layout_text(content, &style, None, 1.0).width()
        };
        let narrow = width(&mut text, "iiii");
        assert!(narrow > 0.0);
        assert!((narrow - width(&mut text, "WWWW")).abs() < 0.5);
        // `->` and `fi` take a cell per character, as `ab` does.
        assert!((width(&mut text, "->") - width(&mut text, "ab")).abs() < 0.5);
        assert!((width(&mut text, "fi") - width(&mut text, "ab")).abs() < 0.5);
    }

    #[test]
    fn bundled_only_sets_monospace_in_the_bundled_typeface() {
        let mut text = TextSystem::bundled_only();
        let sans = TextStyle::single_line(14.0, FontWeight::NORMAL);
        let mono = TextStyle {
            family: FontFamily::Monospace,
            ..sans
        };
        let sans_width = text.layout_text("iiii", &sans, None, 1.0).width();
        let mono_width = text.layout_text("iiii", &mono, None, 1.0).width();
        assert!((sans_width - mono_width).abs() < 0.01);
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
    fn a_cut_label_keeps_grapheme_clusters_whole() {
        // "e" followed by a combining acute accent is one grapheme of two characters.
        let text = "cafe\u{301}s!";
        let cut = fit_text(text, 5.0, |candidate| {
            f32::from(u16::try_from(candidate.graphemes(true).count()).expect("short"))
        });
        assert_eq!(cut, "cafe\u{301}…");
        let narrow = fit_text(text, 4.0, |candidate| {
            f32::from(u16::try_from(candidate.graphemes(true).count()).expect("short"))
        });
        assert_eq!(narrow, "caf…");
    }

    #[test]
    fn right_to_left_text_truncates_to_whole_lines() {
        let mut text = TextSystem::bundled_only();
        let mut style = TextStyle::multiline(14.0, FontWeight::NORMAL);
        style.max_lines = Some(1);
        style.direction = Direction::RightToLeft;
        let sample = "שלום עולם זהו טקסט ארוך מאוד שצריך להיחתך בשורה אחת";
        let layout = text.layout_text(sample, &style, Some(60.0), 1.0);
        assert!(layout.line_count() <= 1, "lines {}", layout.line_count());
    }

    #[test]
    fn a_label_with_no_room_for_a_character_keeps_at_most_the_ellipsis() {
        assert_eq!(fit_text("wide", 1.0, char_width), ELLIPSIS);
        assert_eq!(fit_text("wide", 0.5, char_width), "");
    }

    #[test]
    fn single_lines_are_shaped_once_per_size() {
        let mut text = TextSystem::bundled_only();
        let width = text.measure("Cached", 14.0, FontWeight::NORMAL);
        assert!(width > 0.0);
        assert!((text.measure("Cached", 14.0, FontWeight::NORMAL) - width).abs() < f32::EPSILON);
        let a = text.shape("Cached", 14.0, FontWeight::NORMAL, 1.0);
        let b = text.shape("Cached", 14.0, FontWeight::NORMAL, 1.0);
        assert!((a.width() - width).abs() < f32::EPSILON);
        assert!(
            std::ptr::eq(a.glyphs(), b.glyphs()),
            "the second shape hits the cache"
        );
        let bold = text.shape("Cached", 14.0, FontWeight::BOLD, 1.0);
        assert!(
            !std::ptr::eq(a.glyphs(), bold.glyphs()),
            "weights are cached apart"
        );
        for _ in 0..=LINE_TTL_FRAMES + 1 {
            text.end_frame();
        }
        let c = text.shape("Cached", 14.0, FontWeight::NORMAL, 1.0);
        assert!(
            !std::ptr::eq(a.glyphs(), c.glyphs()),
            "unused lines are evicted"
        );
        assert_eq!(a.glyphs().len(), c.glyphs().len());
    }

    #[test]
    fn system_fonts_load_only_for_characters_the_bundled_font_lacks() {
        let mut text = TextSystem::new();
        let style = TextStyle::multiline(14.0, FontWeight::NORMAL);
        text.measure("Start menu", 14.0, FontWeight::NORMAL);
        text.layout_text("Settings, Files and Terminal", &style, Some(80.0), 1.0);
        assert_eq!(text.system_fonts, SystemFonts::Pending, "covered text");
        let faces = text.fonts.db().len();
        text.measure("日本語", 14.0, FontWeight::NORMAL);
        assert_eq!(text.system_fonts, SystemFonts::Loaded, "a missing glyph");
        assert!(text.fonts.db().len() >= faces);

        let mut later = TextSystem::new();
        later.layout_text("Ελληνικά and 日本語", &style, None, 1.0);
        assert_eq!(later.system_fonts, SystemFonts::Loaded, "a layout");
        let mut explicit = TextSystem::new();
        explicit.font_system_mut();
        assert_eq!(
            explicit.system_fonts,
            SystemFonts::Loaded,
            "the database asked for"
        );

        let mut bundled = TextSystem::bundled_only();
        bundled.measure("日本語", 14.0, FontWeight::NORMAL);
        bundled.font_system_mut();
        assert_eq!(bundled.system_fonts, SystemFonts::Never);
        assert_eq!(bundled.fonts.db().len(), faces, "only the bundled typeface");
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

    #[test]
    fn multiline_layout_wraps_hit_tests_and_selects() {
        let mut text = TextSystem::bundled_only();
        let content = "Hello world\nSecond line here\r\n\nFourth";
        let style = TextStyle::multiline(14.0, FontWeight::NORMAL);
        let layout = text.layout_text(content, &style, Some(90.0), 1.0);
        assert!(layout.line_count() >= 4, "got {}", layout.line_count());
        assert!(layout.width() <= 92.0, "width {}", layout.width());
        assert!(layout.height() >= layout.line_height() * 4.0 - 0.5);

        // Caret at start is at (0, 0)
        let start_caret = layout.caret_rect(0, Affinity::After);
        assert!(
            start_caret.x.abs() < 1.0 && start_caret.y.abs() < 1.0,
            "{start_caret:?}"
        );

        // Hit testing near caret returns that byte offset
        let fourth = content.find("Fourth").expect("Fourth");
        let fourth_caret = layout.caret_rect(fourth, Affinity::After);
        let (hit_off, _) = layout.hit(
            fourth_caret.x + 1.0,
            fourth_caret.y + fourth_caret.height * 0.5,
        );
        assert_eq!(hit_off, fourth);

        // Selection spanning multiple lines including an empty line yields multiple rects
        let rects = layout.selection_rects(0..content.len());
        assert!(rects.len() >= 4, "selection rects: {rects:?}");

        // Vertical navigation down from start moves to second line, and up returns to line 0
        let (next_offset, next_affinity, pref_x) =
            layout.move_vertical(0, Affinity::After, None, 1);
        assert!(next_offset > 0);
        let (back_offset, _, _) =
            layout.move_vertical(next_offset, next_affinity, Some(pref_x), -1);
        assert_eq!(back_offset, 0);

        // Paragraph bounds exclude trailing newline
        assert_eq!(layout.paragraph_bounds(2), 0..11);
        let second = content.find("Second").expect("Second");
        assert_eq!(
            layout.paragraph_bounds(second + 2),
            second..second + "Second line here".len()
        );
    }

    #[test]
    fn max_lines_truncates_and_cache_reuses_and_evicts() {
        let mut text = TextSystem::bundled_only();
        let mut style = TextStyle::multiline(14.0, FontWeight::NORMAL);
        style.max_lines = Some(2);
        let sample = "One two three four five six seven eight nine ten eleven twelve";
        let a = text.layout_text(sample, &style, Some(80.0), 2.0);
        assert!(a.is_truncated());
        assert!(a.line_count() <= 2, "lines {}", a.line_count());

        let b = text.layout_text(sample, &style, Some(80.0), 2.0);
        assert!(Arc::ptr_eq(&a, &b), "identical request hits cache");

        for _ in 0..=LAYOUT_TTL_FRAMES + 1 {
            text.end_frame();
        }
        let c = text.layout_text(sample, &style, Some(80.0), 2.0);
        assert!(!Arc::ptr_eq(&a, &c), "unused layout evicted after TTL");
    }
}
