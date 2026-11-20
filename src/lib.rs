//! Reusable controls and styling for GPUI applications.
//!
//! Applications compose the controls with their own state and event handlers.
//! Geometry is in logical pixels unless a parameter name says `physical`. Colors are straight-alpha
//! sRGB. Functions run on the GPUI main thread unless documented otherwise. Call the blocking icon
//! decoders in [`images`] on a background executor.
pub mod controls;
pub mod fonts;
pub mod geometry;
pub mod glyphs;
pub mod images;
pub mod shadow;
pub mod text;
pub mod theme;

pub use fonts::FONT_FAMILY;
pub use geometry::Rect;
pub use glyphs::Glyph;
pub use text::Direction;
pub use theme::{Accent, Theme, ThemeOptions, Transparency};
