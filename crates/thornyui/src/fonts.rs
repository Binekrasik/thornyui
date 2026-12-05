//! The bundled shell font and its fallbacks.
use cosmic_text::{Fallback, FontSystem, PlatformFallback, fontdb};
use std::sync::Arc;

/// Family name of the bundled typeface.
pub const FONT_FAMILY: &str = "Instrument Sans";
/// System fonts tried for glyphs the bundled typeface lacks.
pub const FONT_FALLBACKS: [&str; 4] = [
    "Noto Sans",
    "Noto Sans Arabic",
    "Noto Sans Hebrew",
    "DejaVu Sans",
];

static INSTRUMENT_SANS: &[u8] = include_bytes!("../assets/fonts/InstrumentSans.ttf");

/// Adds the bundled typeface to a font database.
pub fn register(fonts: &mut FontSystem) {
    fonts
        .db_mut()
        .load_font_source(fontdb::Source::Binary(Arc::new(INSTRUMENT_SANS)));
}

static PLATFORM: PlatformFallback = PlatformFallback;

/// Tries [`FONT_FALLBACKS`] before the platform's own lists.
pub(crate) struct ShellFallback;

impl Fallback for ShellFallback {
    fn common_fallback(&self) -> &[&'static str] {
        &FONT_FALLBACKS
    }

    fn forbidden_fallback(&self) -> &[&'static str] {
        PLATFORM.forbidden_fallback()
    }

    fn script_fallback(&self, script: unicode_script::Script, locale: &str) -> &[&'static str] {
        PLATFORM.script_fallback(script, locale)
    }
}
