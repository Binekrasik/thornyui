//! Visual tokens: palette, materials, spacing and type scale.
//!
//! [`Theme::new`] turns the user's appearance preferences into concrete values. It performs no
//! I/O, and comparing two themes compares what they draw.
//!
//! The look is glassy and quiet: surfaces are a deep neutral tint over a blurred backdrop with a
//! hairline outline, controls are translucent tiles with a faint edge and a soft sheen, and the
//! accent marks only what is on or chosen.
use crate::color::{Rgba, rgba};
use crate::text::Direction;

/// How strongly panels tint the blurred backdrop.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Transparency {
    /// The lightest tint that keeps labels readable.
    #[default]
    Translucent,
    /// A heavier tint for busy backgrounds.
    Strong,
    /// Fully opaque panels with no backdrop filtering.
    Opaque,
}

/// Whether surfaces are dark with light text or light with dark text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColorScheme {
    /// Dark surfaces, light text.
    #[default]
    Dark,
    /// Light surfaces, dark text.
    Light,
}

/// A user accent color as `0xRRGGBB`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Accent(pub u32);

impl Default for Accent {
    fn default() -> Self {
        Self(0x41_5ad9)
    }
}

/// Appearance preferences that select a [`Theme`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ThemeOptions {
    /// Dark or light surfaces.
    pub scheme: ColorScheme,
    /// Panel tint strength. High contrast forces opaque panels.
    pub transparency: Transparency,
    /// Opaque fills with clear outlines and maximum foreground contrast.
    pub high_contrast: bool,
    /// Accent for active indicators and selected emphasis.
    pub accent: Accent,
    /// Taller rows and controls for touch.
    pub large_targets: bool,
    /// Text size in percent, 100 to 200; other values are clamped.
    pub text_percent: u16,
    /// Inline direction of the shell's language.
    pub direction: Direction,
}

/// Concrete design tokens. Colors are straight-alpha sRGB.
#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    /// Dark or light surfaces.
    pub scheme: ColorScheme,
    /// The panels' tint strength after high contrast applies.
    pub transparency: Transparency,
    /// Whether high contrast is on.
    pub high_contrast: bool,
    /// Accent for whatever is on or chosen: checked boxes, switches, sliders and primary
    /// buttons.
    pub accent: Rgba,
    /// Taskbar background.
    pub strip_fill: Rgba,
    /// Window, Start and preview panel background.
    pub panel_fill: Rgba,
    /// Context menu and dialog background, heavier than panels for dense labels.
    pub menu_fill: Rgba,
    /// A card: a group of controls set apart from the panel it sits on.
    pub card_fill: Rgba,
    /// A client-drawn title bar over the window background.
    pub title_bar_fill: Rgba,
    /// The fine outline around detached panels, cards and windows.
    pub outline: Rgba,
    /// Primary text and icons.
    pub text_primary: Rgba,
    /// Secondary labels that still have to read well.
    pub text_secondary: Rgba,
    /// Placeholders, hints and the labels of disabled toggles.
    pub text_muted: Rgba,
    /// The labels of disabled buttons.
    pub text_disabled: Rgba,
    /// Flat overlay for hover.
    pub hover: Rgba,
    /// Flat overlay for selection and press, distinct from hover.
    pub selected: Rgba,
    /// Keyboard focus outline.
    pub focus: Rgba,
    /// Destructive hover fill, reserved for close actions.
    pub destructive: Rgba,
    /// Neutral running-window underline.
    pub running_mark: Rgba,
    /// Static tile fill.
    pub tile_fill: Rgba,
    /// The resting fill of buttons and text fields.
    pub field_fill: Rgba,
    /// The faint edge around buttons, text fields and disabled marks.
    pub control_border: Rgba,
    /// The fill of disabled buttons, marks and tracks.
    pub disabled_fill: Rgba,
    /// The resting fill of controls such as an unchecked box or the track of a switch, slider or
    /// progress bar.
    pub control_fill: Rgba,
    /// The knob of a switch that is on and the thumb of a slider.
    pub knob: Rgba,
    /// The knob of a switch that is off.
    pub knob_off: Rgba,
    /// The knob of a disabled switch.
    pub knob_disabled: Rgba,
    /// Text and marks drawn over the accent, such as a checkbox's tick.
    pub on_accent: Rgba,
    /// Positive status, such as a finished task.
    pub success: Rgba,
    /// Cautionary status that does not block the user.
    pub warning: Rgba,
    /// Inline direction of the shell's language.
    pub direction: Direction,
    text_percent: u16,
    large_targets: bool,
}

const fn with_alpha(rgb: u32, alpha: u8) -> u32 {
    (rgb << 8) | alpha as u32
}

/// Alpha of a material tint over the blurred backdrop.
const TRANSLUCENT_PANEL_ALPHA: u8 = 0xe6;
const STRONG_PANEL_ALPHA: u8 = 0xf2;
const MENU_ALPHA: u8 = 0xf2;
const NEUTRAL_TINT: u32 = 0x20_2020;
const NEUTRAL_TINT_LIGHT: u32 = 0xf3_f3f3;
/// Contrast a focus outline keeps against the panel it is drawn on, as WCAG asks of focus
/// indicators.
const FOCUS_CONTRAST: f32 = 3.0;

/// The colors that differ between schemes and contrast levels.
struct Palette {
    tint: u32,
    text_primary: Rgba,
    text_secondary: Rgba,
    text_muted: Rgba,
    text_disabled: Rgba,
    outline: Rgba,
    card_fill: Rgba,
    title_bar_fill: Rgba,
    hover: Rgba,
    selected: Rgba,
    running_mark: Rgba,
    field_fill: Rgba,
    control_border: Rgba,
    disabled_fill: Rgba,
    control_fill: Rgba,
    knob_off: Rgba,
    knob_disabled: Rgba,
    success: Rgba,
    warning: Rgba,
}

impl Palette {
    fn new(scheme: ColorScheme, high_contrast: bool) -> Self {
        match (scheme, high_contrast) {
            (ColorScheme::Dark, false) => Self {
                tint: NEUTRAL_TINT,
                text_primary: rgba(0xffff_ffff),
                text_secondary: rgba(0xb4b4_b4ff),
                text_muted: rgba(0xffff_ff80),
                text_disabled: rgba(0xffff_ff59),
                outline: rgba(0x6060_6040),
                card_fill: rgba(0xffff_ff05),
                title_bar_fill: rgba(0xffff_ff08),
                hover: rgba(0xffff_ff14),
                selected: rgba(0xffff_ff26),
                running_mark: rgba(0xffff_ff7a),
                field_fill: rgba(0x5050_5040),
                control_border: rgba(0xffff_ff0d),
                disabled_fill: rgba(0x5050_500d),
                control_fill: rgba(0x5050_5080),
                knob_off: rgba(0xb3b3_b3ff),
                knob_disabled: rgba(0x6161_61ff),
                success: rgba(0x6ccb_5fff),
                warning: rgba(0xfcd1_16ff),
            },
            (ColorScheme::Dark, true) => Self {
                tint: 0x00_0000,
                text_primary: rgba(0xffff_ffff),
                text_secondary: rgba(0xffff_ffff),
                text_muted: rgba(0xffff_ffd9),
                text_disabled: rgba(0xffff_ff99),
                outline: rgba(0xffff_ffff),
                card_fill: rgba(0x0000_00ff),
                title_bar_fill: rgba(0x0000_00ff),
                hover: rgba(0xffff_ff33),
                selected: rgba(0xffff_ff4d),
                running_mark: rgba(0xffff_ffff),
                field_fill: rgba(0x0000_00ff),
                control_border: rgba(0xffff_ffff),
                disabled_fill: rgba(0x0000_00ff),
                control_fill: rgba(0xffff_ff66),
                knob_off: rgba(0xffff_ffff),
                knob_disabled: rgba(0x9999_99ff),
                success: rgba(0x7fff_7fff),
                warning: rgba(0xffff_00ff),
            },
            (ColorScheme::Light, false) => Self {
                tint: NEUTRAL_TINT_LIGHT,
                text_primary: rgba(0x1b1b_1bff),
                text_secondary: rgba(0x5555_55ff),
                text_muted: rgba(0x0000_0080),
                text_disabled: rgba(0x0000_0059),
                outline: rgba(0x0000_0021),
                card_fill: rgba(0xffff_ff99),
                title_bar_fill: rgba(0xffff_ff80),
                hover: rgba(0x0000_000f),
                selected: rgba(0x0000_001f),
                running_mark: rgba(0x0000_0073),
                field_fill: rgba(0xffff_ffb3),
                control_border: rgba(0x0000_0017),
                disabled_fill: rgba(0x0000_0008),
                control_fill: rgba(0x0000_0024),
                knob_off: rgba(0xffff_ffff),
                knob_disabled: rgba(0xeaea_eaff),
                success: rgba(0x0f7b_0fff),
                warning: rgba(0x9d5d_00ff),
            },
            (ColorScheme::Light, true) => Self {
                tint: 0xff_ffff,
                text_primary: rgba(0x0000_00ff),
                text_secondary: rgba(0x0000_00ff),
                text_muted: rgba(0x0000_00d9),
                text_disabled: rgba(0x0000_0099),
                outline: rgba(0x0000_00ff),
                card_fill: rgba(0xffff_ffff),
                title_bar_fill: rgba(0xffff_ffff),
                hover: rgba(0x0000_003d),
                selected: rgba(0x0000_005c),
                running_mark: rgba(0x0000_00ff),
                field_fill: rgba(0xffff_ffff),
                control_border: rgba(0x0000_00ff),
                disabled_fill: rgba(0xffff_ffff),
                control_fill: rgba(0x0000_0066),
                knob_off: rgba(0xffff_ffff),
                knob_disabled: rgba(0x6666_66ff),
                success: rgba(0x0050_00ff),
                warning: rgba(0x6b3e_00ff),
            },
        }
    }
}

/// Black or white, whichever reads better over `background`.
fn readable_over(background: Rgba) -> Rgba {
    let luminance = relative_luminance(background);
    // White wins when its contrast, 1.05 / (L + 0.05), beats black's, (L + 0.05) / 0.05.
    if (luminance + 0.05) * (luminance + 0.05) < 1.05 * 0.05 {
        rgba(0xffff_ffff)
    } else {
        rgba(0x0000_00ff)
    }
}

/// WCAG relative luminance of an opaque sRGB color.
pub fn relative_luminance(color: Rgba) -> f32 {
    let linear = |channel: f32| {
        if channel <= 0.040_45 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(color.red) + 0.7152 * linear(color.green) + 0.0722 * linear(color.blue)
}

/// The WCAG contrast ratio between two opaque colors, from 1 to 21.
pub fn contrast_ratio(a: Rgba, b: Rgba) -> f32 {
    let (a, b) = (relative_luminance(a), relative_luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// `color` mixed toward `toward` by `amount`, from 0 (unchanged) to 1, keeping its alpha.
pub fn mix(color: Rgba, toward: Rgba, amount: f32) -> Rgba {
    let amount = amount.clamp(0.0, 1.0);
    let channel = |from: f32, to: f32| from + (to - from) * amount;
    Rgba {
        red: channel(color.red, toward.red),
        green: channel(color.green, toward.green),
        blue: channel(color.blue, toward.blue),
        alpha: color.alpha,
    }
}

/// `color` lightened or darkened, whichever moves it away from `background`, just far enough
/// to reach `ratio` against it.
fn with_contrast(color: Rgba, background: Rgba, ratio: f32) -> Rgba {
    let toward = readable_over(background);
    let mut step = 0.0;
    let mut adjusted = color;
    while step < 1.0 && contrast_ratio(adjusted, background) < ratio {
        step += 0.05;
        adjusted = mix(color, toward, step);
    }
    adjusted
}

impl Theme {
    /// Builds the tokens for `options`.
    pub fn new(options: ThemeOptions) -> Self {
        let transparency = if options.high_contrast {
            Transparency::Opaque
        } else {
            options.transparency
        };
        let (panel_alpha, menu_alpha) = match transparency {
            Transparency::Translucent => (TRANSLUCENT_PANEL_ALPHA, MENU_ALPHA),
            Transparency::Strong => (STRONG_PANEL_ALPHA, STRONG_PANEL_ALPHA),
            Transparency::Opaque => (0xff, 0xff),
        };
        let palette = Palette::new(options.scheme, options.high_contrast);
        let panel_fill = rgba(with_alpha(palette.tint, panel_alpha));
        let menu_fill = rgba(with_alpha(palette.tint, menu_alpha));
        let accent = rgba(with_alpha(options.accent.0 & 0x00ff_ffff, 0xff));
        let focus = if options.high_contrast {
            palette.text_primary
        } else {
            with_contrast(accent, rgba(with_alpha(palette.tint, 0xff)), FOCUS_CONTRAST)
        };
        Self {
            scheme: options.scheme,
            transparency,
            high_contrast: options.high_contrast,
            accent,
            strip_fill: panel_fill,
            panel_fill,
            menu_fill,
            card_fill: palette.card_fill,
            title_bar_fill: palette.title_bar_fill,
            outline: palette.outline,
            text_primary: palette.text_primary,
            text_secondary: palette.text_secondary,
            text_muted: palette.text_muted,
            text_disabled: palette.text_disabled,
            hover: palette.hover,
            selected: palette.selected,
            focus,
            destructive: rgba(0xff00_00ff),
            running_mark: palette.running_mark,
            tile_fill: palette.field_fill,
            field_fill: palette.field_fill,
            control_border: palette.control_border,
            disabled_fill: palette.disabled_fill,
            control_fill: palette.control_fill,
            knob: rgba(0xffff_ffff),
            knob_off: palette.knob_off,
            knob_disabled: palette.knob_disabled,
            on_accent: readable_over(accent),
            success: palette.success,
            warning: palette.warning,
            direction: options.direction,
            text_percent: options.text_percent.clamp(100, 200),
            large_targets: options.large_targets,
        }
    }

    /// Scales a type-scale size by the text size preference.
    pub fn text(&self, size: f32) -> f32 {
        size * f32::from(self.text_percent) / 100.0
    }

    /// Keeps the selected material when blur is available, otherwise uses opaque panel fills.
    #[must_use]
    pub fn with_blur_available(&self, available: bool) -> Self {
        let mut theme = self.clone();
        if !available {
            theme.transparency = Transparency::Opaque;
            theme.strip_fill.alpha = 1.0;
            theme.panel_fill.alpha = 1.0;
            theme.menu_fill.alpha = 1.0;
        }
        theme
    }

    /// Whole logical pixels a line of `size` text occupies at the current text scale.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "scaled type sizes are small and positive"
    )]
    pub fn line_height(&self, size: f32) -> u32 {
        (self.text(size) * LINE_HEIGHT).ceil() as u32
    }

    /// `base`, or a line of `size` text plus `padding` when that needs more room.
    fn fitted(&self, base: u32, size: f32, padding: u32) -> u32 {
        base.max(self.line_height(size) + padding)
    }

    /// Height of a button or menu row, growing with the text size.
    pub fn control_height(&self) -> u32 {
        let base = if self.large_targets { 44 } else { 36 };
        self.fitted(base, TEXT_CONTROL, 12)
    }

    /// Height of a single-line text field, growing with the text size.
    pub fn field_height(&self) -> u32 {
        let base = if self.large_targets { 48 } else { 42 };
        self.fitted(base, TEXT_CONTROL, 22)
    }

    /// Height of a client-drawn title bar, growing with the text size.
    pub fn title_bar_height(&self) -> u32 {
        let base = if self.large_targets { 52 } else { 44 };
        self.fitted(base, TEXT_CONTROL, 20)
    }

    /// Height of a Start application row, growing with the text size.
    pub fn app_row_height(&self) -> u32 {
        let base = if self.large_targets { 48 } else { 40 };
        self.fitted(base, TEXT_CONTROL, 16)
    }

    /// Height of a section or list heading row.
    pub fn heading_height(&self) -> u32 {
        self.control_height().max(self.line_height(TEXT_GROUP) + 8)
    }

    /// Height of the Start search field.
    pub fn search_height(&self) -> u32 {
        self.fitted(40, TEXT_CONTROL, 16)
    }

    /// Height of the narrow Start layout's tabs.
    pub fn tab_height(&self) -> u32 {
        self.fitted(36, TEXT_CONTROL, 12)
    }

    /// Height of a tile group's title row.
    pub fn group_title_height(&self) -> u32 {
        self.fitted(28, TEXT_GROUP, 4)
    }

    /// Height of a window picker card's title row.
    pub fn picker_title_height(&self) -> u32 {
        self.fitted(28, TEXT_CAPTION, 4)
    }

    /// Height of a taskbar tooltip.
    pub fn tooltip_height(&self) -> u32 {
        self.fitted(26, TEXT_CAPTION, 8)
    }

    /// Height of an inline status or tile notice.
    pub fn notice_height(&self) -> u32 {
        self.fitted(20, TEXT_CAPTION, 4)
    }

    /// `base` widened in proportion to the text size, for menus whose labels grow with it.
    pub fn scaled_width(&self, base: u32) -> u32 {
        base.saturating_mul(u32::from(self.text_percent)) / 100
    }

    /// Whether the time and the date fit one above the other in a bar `bar_height` tall.
    ///
    /// At large text sizes the date moves to the clock's tooltip and accessible name.
    pub fn clock_fits_two_lines(&self, bar_height: u32) -> bool {
        self.line_height(TEXT_CONTROL) + self.line_height(TEXT_CAPTION) <= bar_height
    }

    /// Whether the shell's language runs right to left.
    pub const fn is_rtl(&self) -> bool {
        self.direction.is_rtl()
    }
}

/// Spacing base unit.
pub const SPACE_UNIT: u32 = 4;
/// Standard gap between related controls.
pub const GAP: u32 = 8;
/// Panel padding when compact.
pub const PADDING_COMPACT: u32 = 12;
/// Panel padding.
pub const PADDING: u32 = 16;
/// Caption text size.
pub const TEXT_CAPTION: f32 = 13.0;
/// Body and control label text size.
pub const TEXT_CONTROL: f32 = 15.0;
/// Group heading text size.
pub const TEXT_GROUP: f32 = 16.0;
/// Major heading text size.
pub const TEXT_MAJOR: f32 = 20.0;
/// First-level heading text size, for the title of a view.
pub const TEXT_TITLE_1: f32 = 28.0;
/// Second-level heading text size.
pub const TEXT_TITLE_2: f32 = 24.0;
/// Third-level heading text size, for sections and dialog titles.
pub const TEXT_TITLE_3: f32 = 20.0;
/// Outer corner radius of Start and preview panels and dialogs.
pub const PANEL_RADIUS: u32 = 10;
/// Corner radius of cards that group controls.
pub const CARD_RADIUS: u32 = 15;
/// Corner radius of buttons, text fields, checkboxes and hover overlays.
pub const CONTROL_RADIUS: u32 = 5;
/// Line height of shell labels as a multiple of their text size.
pub const LINE_HEIGHT: f32 = 1.3;
/// Keyboard focus outline width.
pub const FOCUS_WIDTH: u32 = 2;

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance([red, green, blue]: [f32; 3]) -> f32 {
        let linear = |c: f32| {
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(red) + 0.7152 * linear(green) + 0.0722 * linear(blue)
    }

    fn opaque(color: Rgba) -> [f32; 3] {
        [color.red, color.green, color.blue]
    }

    fn over_white(tint: Rgba) -> [f32; 3] {
        let blend = |c: f32| c * tint.alpha + (1.0 - tint.alpha);
        [blend(tint.red), blend(tint.green), blend(tint.blue)]
    }

    fn contrast(a: [f32; 3], b: [f32; 3]) -> f32 {
        let (light, dark) = (
            luminance(a).max(luminance(b)),
            luminance(a).min(luminance(b)),
        );
        (light + 0.05) / (dark + 0.05)
    }

    #[test]
    fn every_material_meets_text_contrast_over_a_white_backdrop() {
        for transparency in [
            Transparency::Translucent,
            Transparency::Strong,
            Transparency::Opaque,
        ] {
            let theme = Theme::new(ThemeOptions {
                transparency,
                ..ThemeOptions::default()
            });
            for fill in [theme.strip_fill, theme.panel_fill, theme.menu_fill] {
                let composite = over_white(fill);
                assert!(
                    contrast(opaque(theme.text_primary), composite) >= 4.5,
                    "{transparency:?}"
                );
                assert!(
                    contrast(opaque(theme.text_secondary), composite) >= 4.5,
                    "{transparency:?}"
                );
            }
        }
    }

    #[test]
    fn every_scheme_meets_text_contrast_over_any_backdrop() {
        let over = |tint: Rgba, backdrop: f32| {
            let blend = |c: f32| c * tint.alpha + backdrop * (1.0 - tint.alpha);
            [blend(tint.red), blend(tint.green), blend(tint.blue)]
        };
        for scheme in [ColorScheme::Dark, ColorScheme::Light] {
            for high_contrast in [false, true] {
                for transparency in [
                    Transparency::Translucent,
                    Transparency::Strong,
                    Transparency::Opaque,
                ] {
                    let theme = Theme::new(ThemeOptions {
                        scheme,
                        transparency,
                        high_contrast,
                        ..ThemeOptions::default()
                    });
                    // Light panels are checked over black, dark ones over white: the worst case.
                    let backdrop = if scheme == ColorScheme::Light {
                        0.0
                    } else {
                        1.0
                    };
                    for fill in [theme.panel_fill, theme.menu_fill] {
                        let composite = over(fill, backdrop);
                        for text in [theme.text_primary, theme.text_secondary] {
                            let ratio = contrast(opaque(text), composite);
                            assert!(
                                ratio >= 4.5,
                                "{scheme:?} {high_contrast} {transparency:?}: {ratio}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn marks_over_the_accent_stay_readable() {
        for accent in [
            0x41_5ad9, 0xe1_a042, 0x00_5fb8, 0xff_ffff, 0x00_0000, 0x7f_7f7f,
        ] {
            let theme = Theme::new(ThemeOptions {
                accent: Accent(accent),
                ..ThemeOptions::default()
            });
            let ratio = contrast(opaque(theme.on_accent), opaque(theme.accent));
            assert!(ratio >= 4.5, "{accent:06x}: {ratio}");
        }
    }

    #[test]
    fn unavailable_blur_changes_only_the_panel_material() {
        let theme = Theme::new(ThemeOptions::default());
        let fallback = theme.with_blur_available(false);
        assert_eq!(fallback.transparency, Transparency::Opaque);
        for fill in [fallback.strip_fill, fallback.panel_fill, fallback.menu_fill] {
            assert!((fill.alpha - 1.0).abs() < f32::EPSILON);
        }
        assert_eq!(theme.with_blur_available(true), theme);
        assert_eq!(fallback.text_primary, theme.text_primary);
        assert_eq!(fallback.control_height(), theme.control_height());
    }

    #[test]
    fn high_contrast_forces_opaque_panels() {
        let theme = Theme::new(ThemeOptions {
            transparency: Transparency::Translucent,
            high_contrast: true,
            ..ThemeOptions::default()
        });
        assert_eq!(theme.transparency, Transparency::Opaque);
        assert!((theme.panel_fill.alpha - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn text_scale_is_clamped_and_applied() {
        let theme = Theme::new(ThemeOptions {
            text_percent: 150,
            ..ThemeOptions::default()
        });
        assert!((theme.text(TEXT_CONTROL) - 22.5).abs() < f32::EPSILON);
        let small = Theme::new(ThemeOptions {
            text_percent: 10,
            ..ThemeOptions::default()
        });
        assert!((small.text(TEXT_CONTROL) - TEXT_CONTROL).abs() < f32::EPSILON);
    }

    #[test]
    fn controls_grow_so_scaled_text_fits_and_stay_put_at_the_default_size() {
        let default = Theme::new(ThemeOptions::default());
        assert_eq!(default.control_height(), 36);
        assert_eq!(default.field_height(), 42);
        assert_eq!(default.title_bar_height(), 44);
        assert_eq!(default.app_row_height(), 40);
        assert_eq!(default.search_height(), 40);
        let large = Theme::new(ThemeOptions {
            text_percent: 200,
            ..ThemeOptions::default()
        });
        let line = large.line_height(TEXT_CONTROL);
        assert!(
            line >= 39,
            "30 px text needs a taller line than 36 px rows offer"
        );
        assert!(large.control_height() >= line);
        assert!(large.field_height() >= line);
        assert!(large.title_bar_height() >= line);
        assert!(large.app_row_height() >= line);
        assert!(large.search_height() >= line);
        assert!(large.tab_height() >= line);
        assert!(large.picker_title_height() >= large.line_height(TEXT_CAPTION));
        assert!(large.group_title_height() >= large.line_height(TEXT_GROUP));
        assert!(large.tooltip_height() >= large.line_height(TEXT_CAPTION));
        assert_eq!(large.scaled_width(248), 496);
    }

    #[test]
    fn the_clock_keeps_two_lines_until_they_would_clip() {
        let fits = |percent| {
            Theme::new(ThemeOptions {
                text_percent: percent,
                ..ThemeOptions::default()
            })
            .clock_fits_two_lines(44)
        };
        assert!(fits(100));
        assert!(fits(110));
        assert!(!fits(200));
    }

    #[test]
    fn large_targets_change_row_heights() {
        let compact = Theme::new(ThemeOptions::default());
        assert_eq!(compact.control_height(), 36);
        let large = Theme::new(ThemeOptions {
            large_targets: true,
            ..ThemeOptions::default()
        });
        assert_eq!(large.control_height(), 44);
    }

    #[test]
    fn focus_outlines_stand_out_from_the_panel_for_any_accent() {
        for scheme in [ColorScheme::Dark, ColorScheme::Light] {
            for accent in [
                0x41_5ad9, 0xe1_a042, 0x20_2020, 0xf3_f3f3, 0x00_0000, 0xff_ffff,
            ] {
                let theme = Theme::new(ThemeOptions {
                    scheme,
                    accent: Accent(accent),
                    ..ThemeOptions::default()
                });
                let mut panel = theme.panel_fill;
                panel.alpha = 1.0;
                let ratio = contrast_ratio(theme.focus, panel);
                assert!(ratio >= FOCUS_CONTRAST, "{scheme:?} {accent:06x}: {ratio}");
            }
        }
    }

    #[test]
    fn mixing_moves_channels_and_keeps_alpha() {
        let half = mix(rgba(0x0000_0080), rgba(0xffff_ffff), 0.5);
        assert!(
            (half.red - 0.5).abs() < 1e-6 && (half.alpha - rgba(0x0000_0080).alpha).abs() < 1e-6
        );
        assert_eq!(
            mix(rgba(0x1234_56ff), rgba(0xffff_ffff), 0.0),
            rgba(0x1234_56ff)
        );
    }
}
