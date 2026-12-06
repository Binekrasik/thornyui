//! Monochrome shell glyphs, rasterized per size as coverage masks and cached.
//!
//! Application icons keep their own colors and come from [`images`](crate::images); these glyphs
//! are drawn in one foreground color that the renderer applies, so one mask serves every color.
use crate::images::Image;
use std::{collections::VecDeque, sync::Arc};

const MAX_ENTRIES: usize = 256;

/// A bundled monochrome control glyph.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum Glyph {
    /// The Start button mark.
    Start,
    /// Magnifying glass for the search control.
    Search,
    /// Ellipsis for the overflow button.
    More,
    /// Window close.
    Close,
    /// Window minimize.
    Minimize,
    /// Window maximize.
    Maximize,
    /// Window restore.
    Restore,
    /// Add a pin.
    Pin,
    /// Remove a pin.
    Unpin,
    /// Submenu indicator in left-to-right languages.
    ChevronRight,
    /// Submenu indicator in right-to-left languages.
    ChevronLeft,
    /// Add an item.
    Plus,
    /// Rearrange an item.
    Move,
    /// Rename a label.
    Rename,
    /// Remove an item.
    Trash,
}

impl Glyph {
    fn svg(self) -> &'static [u8] {
        match self {
            Self::Start => include_bytes!("../assets/glyphs/start.svg"),
            Self::Search => include_bytes!("../assets/glyphs/search.svg"),
            Self::More => include_bytes!("../assets/glyphs/more.svg"),
            Self::Close => include_bytes!("../assets/glyphs/close.svg"),
            Self::Minimize => include_bytes!("../assets/glyphs/minimize.svg"),
            Self::Maximize => include_bytes!("../assets/glyphs/maximize.svg"),
            Self::Restore => include_bytes!("../assets/glyphs/restore.svg"),
            Self::Pin => include_bytes!("../assets/glyphs/pin.svg"),
            Self::Unpin => include_bytes!("../assets/glyphs/unpin.svg"),
            Self::ChevronRight => include_bytes!("../assets/glyphs/chevron-right.svg"),
            Self::ChevronLeft => include_bytes!("../assets/glyphs/chevron-left.svg"),
            Self::Plus => include_bytes!("../assets/glyphs/plus.svg"),
            Self::Move => include_bytes!("../assets/glyphs/move.svg"),
            Self::Rename => include_bytes!("../assets/glyphs/rename.svg"),
            Self::Trash => include_bytes!("../assets/glyphs/trash.svg"),
        }
    }
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
struct Key {
    glyph: Glyph,
    physical_size: u32,
}

/// A bounded cache of glyph masks; the oldest entries are dropped at capacity.
///
/// Keep one per application and draw its masks with
/// [`Scene::mask`](crate::scene::Scene::mask) or [`controls::glyph`](crate::controls::glyph).
#[derive(Default)]
pub struct Glyphs {
    entries: VecDeque<(Key, Arc<Image>)>,
}

impl Glyphs {
    /// An empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// The mask of `glyph` at `physical_size` pixels square, rasterizing on first use.
    ///
    /// Sizes are clamped to 1..=512. The mask is white with the glyph's coverage as alpha.
    ///
    /// # Panics
    /// Panics if a bundled glyph is malformed, which a unit test rules out.
    pub fn get(&mut self, glyph: Glyph, physical_size: u32) -> Arc<Image> {
        let key = Key {
            glyph,
            physical_size: physical_size.clamp(1, 512),
        };
        if let Some((_, image)) = self.entries.iter().find(|(entry, _)| *entry == key) {
            return Arc::clone(image);
        }
        let image = Arc::new(rasterize(key));
        if self.entries.len() >= MAX_ENTRIES {
            self.entries.pop_front();
        }
        self.entries.push_back((key, Arc::clone(&image)));
        image
    }
}

fn rasterize(key: Key) -> Image {
    let image =
        crate::images::svg_image(key.glyph.svg(), key.physical_size).expect("bundled glyph parses");
    let mut pixels = image.pixels().to_vec();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        *pixel = [255, 255, 255, pixel[3]];
    }
    Image::from_rgba(key.physical_size, key.physical_size, pixels).expect("same size as the SVG")
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Glyph; 15] = [
        Glyph::Start,
        Glyph::Search,
        Glyph::More,
        Glyph::Close,
        Glyph::Minimize,
        Glyph::Maximize,
        Glyph::Restore,
        Glyph::Pin,
        Glyph::Unpin,
        Glyph::ChevronRight,
        Glyph::ChevronLeft,
        Glyph::Plus,
        Glyph::Move,
        Glyph::Rename,
        Glyph::Trash,
    ];

    #[test]
    fn every_glyph_rasterizes_as_a_white_mask_with_visible_coverage() {
        for glyph in ALL {
            let image = rasterize(Key {
                glyph,
                physical_size: 24,
            });
            let pixels = image.pixels().as_chunks::<4>().0;
            assert!(pixels.iter().any(|p| p[3] > 0), "{glyph:?}");
            assert!(
                pixels.iter().all(|p| p[..3] == [255, 255, 255]),
                "{glyph:?} is a pure coverage mask"
            );
        }
    }

    #[test]
    fn the_cache_reuses_and_bounds_its_entries() {
        let mut glyphs = Glyphs::new();
        let first = glyphs.get(Glyph::Close, 16);
        assert!(Arc::ptr_eq(&first, &glyphs.get(Glyph::Close, 16)));
        for size in 1..=u32::try_from(MAX_ENTRIES).expect("small") {
            glyphs.get(Glyph::Plus, size);
        }
        assert_eq!(glyphs.entries.len(), MAX_ENTRIES);
        assert!(!Arc::ptr_eq(&first, &glyphs.get(Glyph::Close, 16)));
    }
}
