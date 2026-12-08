//! Monochrome icons, rasterized per size as coverage masks and cached.
//!
//! An [`Icon`] is an SVG drawn in one foreground color that the renderer applies, so one mask
//! serves every color. [`Glyph`] names the icons bundled with ThornyUI; applications make their
//! own with [`Icon::new`] from SVG files they embed. Application icons that keep their own colors
//! come from [`images`](crate::images) instead.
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
    /// A check mark, the tick of a checkbox.
    Check,
    /// An open eye: shows hidden text, such as a password.
    Eye,
    /// A crossed-out eye: hides text again.
    EyeOff,
    /// A chevron pointing up: collapses a section.
    ChevronUp,
    /// A chevron pointing down: expands a section or opens a list.
    ChevronDown,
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
            Self::Check => include_bytes!("../assets/glyphs/check.svg"),
            Self::Eye => include_bytes!("../assets/glyphs/eye.svg"),
            Self::EyeOff => include_bytes!("../assets/glyphs/eye-off.svg"),
            Self::ChevronUp => include_bytes!("../assets/glyphs/chevron-up.svg"),
            Self::ChevronDown => include_bytes!("../assets/glyphs/chevron-down.svg"),
        }
    }

    /// The glyph as an [`Icon`].
    pub fn icon(self) -> Icon {
        Icon {
            name: self.name(),
            svg: self.svg(),
        }
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Search => "search",
            Self::More => "more",
            Self::Close => "close",
            Self::Minimize => "minimize",
            Self::Maximize => "maximize",
            Self::Restore => "restore",
            Self::Pin => "pin",
            Self::Unpin => "unpin",
            Self::ChevronRight => "chevron-right",
            Self::ChevronLeft => "chevron-left",
            Self::Plus => "plus",
            Self::Move => "move",
            Self::Rename => "rename",
            Self::Trash => "trash",
            Self::Check => "check",
            Self::Eye => "eye",
            Self::EyeOff => "eye-off",
            Self::ChevronUp => "chevron-up",
            Self::ChevronDown => "chevron-down",
        }
    }
}

/// A monochrome icon: a square SVG whose coverage becomes a mask drawn in any color.
///
/// Embed the SVG so it lives as long as the program: `Icon::new("bell",
/// include_bytes!("bell.svg"))`. Icons compare by name and by the SVG's address, so two icons
/// made from the same embedded file are the same icon.
#[derive(Clone, Copy, Debug)]
pub struct Icon {
    name: &'static str,
    svg: &'static [u8],
}

impl Icon {
    /// An icon called `name`, for logs and automation, drawn from the SVG document `svg`.
    pub const fn new(name: &'static str, svg: &'static [u8]) -> Self {
        Self { name, svg }
    }

    /// The icon's name.
    pub const fn name(self) -> &'static str {
        self.name
    }

    fn address(self) -> (usize, usize) {
        (self.svg.as_ptr().addr(), self.svg.len())
    }
}

impl PartialEq for Icon {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name && self.address() == other.address()
    }
}

impl Eq for Icon {}

impl std::hash::Hash for Icon {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.name.hash(state);
        self.address().hash(state);
    }
}

impl From<Glyph> for Icon {
    fn from(glyph: Glyph) -> Self {
        glyph.icon()
    }
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
struct Key {
    icon: Icon,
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
        self.icon(glyph.icon(), physical_size)
            .expect("bundled glyphs parse")
    }

    /// The mask of `icon` at `physical_size` pixels square, rasterizing on first use, or `None`
    /// when its SVG does not parse.
    ///
    /// Sizes are clamped to 1..=512. The mask is white with the icon's coverage as alpha.
    pub fn icon(&mut self, icon: impl Into<Icon>, physical_size: u32) -> Option<Arc<Image>> {
        let key = Key {
            icon: icon.into(),
            physical_size: physical_size.clamp(1, 512),
        };
        if let Some((_, image)) = self.entries.iter().find(|(entry, _)| *entry == key) {
            return Some(Arc::clone(image));
        }
        let image = Arc::new(rasterize(key)?);
        if self.entries.len() >= MAX_ENTRIES {
            self.entries.pop_front();
        }
        self.entries.push_back((key, Arc::clone(&image)));
        Some(image)
    }
}

fn rasterize(key: Key) -> Option<Image> {
    let image = crate::images::svg_image(key.icon.svg, key.physical_size)?;
    let mut pixels = image.pixels().to_vec();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        *pixel = [255, 255, 255, pixel[3]];
    }
    Image::from_rgba(image.width(), image.height(), pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Glyph; 20] = [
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
        Glyph::Check,
        Glyph::Eye,
        Glyph::EyeOff,
        Glyph::ChevronUp,
        Glyph::ChevronDown,
    ];

    #[test]
    fn every_glyph_rasterizes_as_a_white_mask_with_visible_coverage() {
        for glyph in ALL {
            let image = rasterize(Key {
                icon: glyph.icon(),
                physical_size: 24,
            })
            .expect("a bundled glyph");
            let pixels = image.pixels().as_chunks::<4>().0;
            assert!(pixels.iter().any(|p| p[3] > 0), "{glyph:?}");
            assert!(
                pixels.iter().all(|p| p[..3] == [255, 255, 255]),
                "{glyph:?} is a pure coverage mask"
            );
        }
    }

    #[test]
    fn application_icons_rasterize_and_bad_ones_are_none() {
        static BELL: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><circle cx="12" cy="12" r="8"/></svg>"#;
        let mut glyphs = Glyphs::new();
        let bell = Icon::new("bell", BELL);
        let mask = glyphs.icon(bell, 16).expect("a valid SVG");
        assert_eq!(mask.pixel(8, 8), Some([255, 255, 255, 255]));
        assert!(Arc::ptr_eq(&mask, &glyphs.icon(bell, 16).expect("cached")));
        assert!(glyphs.icon(Icon::new("broken", b"not svg"), 16).is_none());
        assert_eq!(Icon::from(Glyph::Close), Glyph::Close.icon());
        assert_ne!(Glyph::Close.icon(), Glyph::Plus.icon());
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
