//! Reusable controls and styling for wgpu applications.
//!
//! Controls paint into a [`Scene`], a display list that [`renderer::Renderer`] draws with wgpu
//! into any render target, such as a window surface, and [`renderer::Headless`] draws into CPU
//! images with no window at all, and [`software`] draws them with the CPU when there is no
//! graphics device. Applications own their state, layout, windows and input, and hit
//! test with [`Rect::contains`]. [`anim`] provides the easing curves, springs and animated
//! values to move things with, and [`menu`] lays out, animates and paints context menus.
//!
//! Geometry is in logical pixels unless a parameter name says `physical`; a scene's scale maps
//! one to the other. Colors are straight-alpha sRGB. Call the blocking icon decoders in [`images`]
//! off the render thread.
pub mod anim;
pub mod color;
pub mod controls;
pub mod fonts;
pub mod geometry;
pub mod glyphs;
pub mod images;
pub mod menu;
pub mod renderer;
pub mod scene;
pub mod shape;
pub mod software;
pub mod text;
pub mod theme;

pub use color::{Rgba, rgba};
pub use fonts::FONT_FAMILY;
pub use geometry::{Bounds, Rect};
pub use glyphs::{Glyph, Glyphs, Icon};
pub use images::Image;
pub use renderer::{Headless, Renderer};
pub use scene::{Corners, Glow, LinearGradient, Quad, Scene, Shadow};
pub use text::{
    Affinity, Direction, FontFamily, FontWeight, LineMetrics, TextAlign, TextLayout, TextStyle,
    TextSystem, TextWrap,
};
pub use theme::{Accent, ColorScheme, Theme, ThemeOptions, Transparency};
pub use wgpu;
