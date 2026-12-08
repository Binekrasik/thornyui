//! Shell controls and the surfaces widgets are drawn from.
//!
//! Each function paints one control into a [`Scene`] at bounds the caller lays out, so these never
//! reach shell state. The caller tracks hover, press, selection and focus, hit tests with
//! [`Rect::contains`](crate::Rect::contains), and passes the result in [`ControlState`], or as
//! [`Levels`] when it fades between states. Sizes are logical pixels; glyphs and text rasterize at
//! the scene's scale.
//!
//! Controls are rounded tiles: a translucent fill with a faint edge and a soft sheen that lights
//! them from above, which flips into a shade while they are pressed.
use crate::{
    Glyph, Glyphs, Rgba,
    geometry::Bounds,
    images::Image,
    scene::{Quad, Scene, Shadow},
    text::{FontWeight, TextSystem, fit_text},
    theme::{
        CONTROL_RADIUS, FOCUS_WIDTH, GAP, LINE_HEIGHT, TEXT_CAPTION, TEXT_CONTROL, Theme, mix,
    },
};
use std::sync::Arc;

/// What the pointer and keyboard are doing to a control.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ControlState {
    /// The pointer is over the control.
    pub hovered: bool,
    /// The control is selected or active, such as the current tab.
    pub selected: bool,
    /// The control has keyboard focus.
    pub focused: bool,
}

/// How far a control is into hover and press, each from 0 to 1, for widgets that fade between
/// states.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Levels {
    /// How hovered the control looks.
    pub hover: f32,
    /// How pressed the control looks.
    pub press: f32,
}

impl From<ControlState> for Levels {
    fn from(state: ControlState) -> Self {
        Self {
            hover: f32::from(u8::from(state.hovered)),
            press: f32::from(u8::from(state.selected)),
        }
    }
}

/// The fill of a button-like surface.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tone {
    /// The translucent field fill, for most buttons.
    #[default]
    Neutral,
    /// The accent, for the main action of a view.
    Accent,
    /// The destructive color, for actions that cannot be undone.
    Destructive,
}

/// The opacity of the white sheen at the top of a resting neutral control.
const SHEEN: f32 = 0.06;
/// The opacity of the lighter top of an accent or destructive control.
const GLOSS: f32 = 0.14;
/// The opacity of the shade at the top of a pressed control.
const PRESSED_SHADE: f32 = 0.14;
/// How far a focus outline sits outside the shape it surrounds.
const FOCUS_GAP: f32 = 1.0;

fn faded(mut color: Rgba, level: f32) -> Rgba {
    color.alpha *= level.clamp(0.0, 1.0);
    color
}

fn radius() -> f32 {
    crate::geometry::coordinate(CONTROL_RADIUS)
}

/// A flat control: a selection overlay, a hover overlay and the focus ring as `state` asks.
///
/// Paint the control's content after this so it draws over the overlays, then
/// [`focus_ring`] again if the content covers the edges.
pub fn flat_control(
    scene: &mut Scene,
    bounds: impl Into<Bounds>,
    theme: &Theme,
    state: ControlState,
) {
    control_with_hover(scene, bounds.into(), theme, state, theme.hover);
}

/// A flat control whose hover overlay warns of a destructive action, such as closing a window.
pub fn destructive_control(
    scene: &mut Scene,
    bounds: impl Into<Bounds>,
    theme: &Theme,
    state: ControlState,
) {
    control_with_hover(scene, bounds.into(), theme, state, theme.destructive);
}

fn control_with_hover(
    scene: &mut Scene,
    bounds: Bounds,
    theme: &Theme,
    state: ControlState,
    hover: Rgba,
) {
    if state.selected {
        scene.quad(Quad::filled(bounds, theme.selected).rounded(radius()));
    }
    if state.hovered {
        scene.quad(Quad::filled(bounds, hover).rounded(radius()));
    }
    if state.focused {
        focus_ring(scene, bounds, theme);
    }
}

/// The 2 px keyboard focus outline inside the edges of a control with rounded corners.
pub fn focus_ring(scene: &mut Scene, bounds: impl Into<Bounds>, theme: &Theme) {
    scene.quad(
        Quad::filled(bounds, Rgba::TRANSPARENT)
            .border(crate::geometry::coordinate(FOCUS_WIDTH), theme.focus)
            .rounded(radius()),
    );
}

/// The 2 px keyboard focus outline around a shape at `shape` with corners of `corner_radius`,
/// drawn just outside it so it hides nothing of the control.
pub fn focus_outline(
    scene: &mut Scene,
    shape: impl Into<Bounds>,
    corner_radius: f32,
    theme: &Theme,
) {
    let width = crate::geometry::coordinate(FOCUS_WIDTH);
    let spread = FOCUS_GAP + width;
    scene.quad(
        Quad::filled(shape.into().inset(-spread, -spread), Rgba::TRANSPARENT)
            .border(width, theme.focus)
            .rounded(corner_radius + spread),
    );
}

/// The surface of a button: its fill in `tone`, a faint edge and a sheen from above, with the
/// hover and press `levels` faded in.
///
/// A disabled surface is a faint, flat tile whatever its tone. Draw the label over it.
pub fn button_surface(
    scene: &mut Scene,
    bounds: impl Into<Bounds>,
    theme: &Theme,
    tone: Tone,
    corner_radius: f32,
    levels: Levels,
    enabled: bool,
) {
    let bounds = bounds.into();
    if !enabled {
        scene.quad(
            Quad::filled(bounds, theme.disabled_fill)
                .border(1.0, theme.control_border)
                .rounded(corner_radius),
        );
        return;
    }
    let (hover, press) = (levels.hover.clamp(0.0, 1.0), levels.press.clamp(0.0, 1.0));
    let white = crate::color::rgba(0xffff_ffff);
    let black = crate::color::rgba(0x0000_00ff);
    match tone {
        Tone::Neutral => {
            scene.quad(
                Quad::filled(bounds, theme.field_fill)
                    .border(1.0, theme.control_border)
                    .rounded(corner_radius),
            );
            if hover > 0.0 {
                scene.quad(Quad::filled(bounds, faded(theme.hover, hover)).rounded(corner_radius));
            }
            if press > 0.0 {
                scene.quad(
                    Quad::filled(bounds, faded(theme.selected, press * 0.6)).rounded(corner_radius),
                );
            }
            sheen(scene, bounds, corner_radius, press);
        }
        Tone::Accent | Tone::Destructive => {
            let base = if tone == Tone::Accent {
                theme.accent
            } else {
                theme.destructive
            };
            scene.shadow(Shadow {
                bounds: Bounds::new(bounds.x, bounds.y + 1.0, bounds.width, bounds.height),
                corner_radius,
                blur: 6.0 * (1.0 - press * 0.5),
                color: faded(black, 0.3),
                hollow: true,
            });
            let lit = mix(base, white, hover * 0.1);
            let lit = mix(lit, black, press * 0.15);
            scene.quad(
                Quad::filled(bounds, mix(lit, white, GLOSS))
                    .gradient(lit, 90.0)
                    .border(1.0, faded(white, 0.12))
                    .rounded(corner_radius),
            );
            shade(scene, bounds, corner_radius, press);
        }
    }
}

/// The light from above on a neutral control, turning into a shade as `press` rises.
fn sheen(scene: &mut Scene, bounds: Bounds, corner_radius: f32, press: f32) {
    let light = faded(crate::color::rgba(0xffff_ffff), SHEEN * (1.0 - press));
    if light.alpha > 0.0 {
        scene.quad(
            Quad::filled(bounds, light)
                .gradient(faded(light, 0.0), 90.0)
                .rounded(corner_radius),
        );
    }
    shade(scene, bounds, corner_radius, press);
}

/// The shade over the upper part of a control held `press` of the way down.
fn shade(scene: &mut Scene, bounds: Bounds, corner_radius: f32, press: f32) {
    let shade = faded(crate::color::rgba(0x0000_00ff), PRESSED_SHADE * press);
    if shade.alpha > 0.0 {
        let top = Bounds::new(bounds.x, bounds.y, bounds.width, bounds.height * 0.6);
        scene.quad(
            Quad::filled(top, shade)
                .gradient(faded(shade, 0.0), 90.0)
                .corners(crate::scene::Corners {
                    top_left: corner_radius,
                    top_right: corner_radius,
                    bottom_right: 0.0,
                    bottom_left: 0.0,
                }),
        );
    }
}

/// The well of a text field: the field fill with a faint edge that turns to the focus color,
/// and a soft glow around it, as `focus` rises from 0 to 1; `hover` lightens it.
pub fn field_surface(
    scene: &mut Scene,
    bounds: impl Into<Bounds>,
    theme: &Theme,
    corner_radius: f32,
    levels: Levels,
    focus: f32,
) {
    let bounds = bounds.into();
    let focus = focus.clamp(0.0, 1.0);
    if focus > 0.0 {
        let spread = 3.0 * focus;
        scene.quad(
            Quad::filled(bounds.inset(-spread, -spread), Rgba::TRANSPARENT)
                .border(spread, faded(theme.accent, 0.3 * focus))
                .rounded(corner_radius + spread),
        );
    }
    let edge = crate::anim::lerp(theme.control_border, theme.focus, focus);
    scene.quad(
        Quad::filled(bounds, theme.field_fill)
            .border(1.0, edge)
            .rounded(corner_radius),
    );
    let hover = levels.hover.clamp(0.0, 1.0) * (1.0 - focus);
    if hover > 0.0 {
        scene.quad(Quad::filled(bounds, faded(theme.hover, hover * 0.5)).rounded(corner_radius));
    }
}

/// A translucent or opaque panel background with the fine outline.
pub fn panel_surface(
    scene: &mut Scene,
    bounds: impl Into<Bounds>,
    theme: &Theme,
    fill: Rgba,
    radius: u32,
) {
    scene.quad(
        Quad::filled(bounds, fill)
            .border(1.0, theme.outline)
            .rounded(crate::geometry::coordinate(radius)),
    );
}

/// A soft drop shadow behind a panel at `panel` with corners of `radius`, fading out `blur`
/// logical pixels past each edge. The panel's interior stays clear, so a translucent panel is
/// not darkened by its own shadow.
pub fn drop_shadow(scene: &mut Scene, panel: impl Into<Bounds>, radius: f32, blur: f32) {
    scene.shadow(Shadow {
        bounds: panel.into(),
        corner_radius: radius,
        blur,
        color: crate::color::rgba(0x0000_0040),
        hollow: true,
    });
}

/// A monochrome glyph drawn `size` logical pixels square, centered in `bounds`, in `color`.
pub fn glyph(
    scene: &mut Scene,
    glyphs: &mut Glyphs,
    glyph: Glyph,
    bounds: impl Into<Bounds>,
    size: u32,
    color: Rgba,
) {
    let bounds = bounds.into();
    let logical = crate::geometry::coordinate(size);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "glyph sizes are small and scale factors positive"
    )]
    let physical = (logical * scene.scale()).ceil() as u32;
    let mask = glyphs.get(glyph, physical.max(1));
    scene.mask(centered(bounds, logical, logical), &mask, color);
}

/// An application icon or any image, fitted to a `size` logical-pixel square centered in `bounds`.
pub fn app_icon(scene: &mut Scene, image: &Arc<Image>, bounds: impl Into<Bounds>, size: u32) {
    let logical = crate::geometry::coordinate(size);
    scene.image(centered(bounds.into(), logical, logical), image, 1.0);
}

/// One line of text at `size` before scaling, vertically centered in `bounds`.
///
/// Overflow ends in an ellipsis. The text aligns to the start edge of the theme's direction.
/// Callers sanitize untrusted text with [`single_line`](crate::text::single_line) first.
pub fn label(
    scene: &mut Scene,
    text: &mut TextSystem,
    theme: &Theme,
    bounds: impl Into<Bounds>,
    content: &str,
    size: f32,
    color: Rgba,
) {
    line(
        scene,
        text,
        theme,
        bounds.into(),
        content,
        size,
        FontWeight::MEDIUM,
        color,
        true,
    );
}

/// A section heading in the primary color at `size` before scaling, clipped to `bounds`.
pub fn heading(
    scene: &mut Scene,
    text: &mut TextSystem,
    theme: &Theme,
    bounds: impl Into<Bounds>,
    content: &str,
    size: f32,
) {
    line(
        scene,
        text,
        theme,
        bounds.into(),
        content,
        size,
        FontWeight::SEMIBOLD,
        theme.text_primary,
        false,
    );
}

#[expect(
    clippy::too_many_arguments,
    reason = "shared body of label and heading"
)]
fn line(
    scene: &mut Scene,
    text: &mut TextSystem,
    theme: &Theme,
    bounds: Bounds,
    content: &str,
    size: f32,
    weight: FontWeight,
    color: Rgba,
    truncate: bool,
) {
    let size = theme.text(size);
    let content = if truncate {
        fit_text(content, bounds.width, |candidate| {
            text.measure(candidate, size, weight)
        })
    } else {
        content.to_owned()
    };
    if content.is_empty() {
        return;
    }
    let shaped = text.shape(&content, size, weight, scene.scale());
    let x = if theme.is_rtl() {
        bounds.right() - shaped.width()
    } else {
        bounds.x
    };
    let y = bounds.y + (bounds.height - size * LINE_HEIGHT) / 2.0;
    scene.push_clip(bounds);
    scene.text(&shaped, x, y, color);
    scene.pop_clip();
}

/// The search field: its well and text, glowing in the focus color while `focused`.
///
/// Shows `placeholder` in the muted color while `query` is empty.
pub fn search_field(
    scene: &mut Scene,
    text: &mut TextSystem,
    theme: &Theme,
    bounds: impl Into<Bounds>,
    query: &str,
    placeholder: &str,
    focused: bool,
) {
    let bounds = bounds.into();
    let (content, color) = if query.is_empty() {
        (placeholder, theme.text_muted)
    } else {
        (query, theme.text_primary)
    };
    field_surface(
        scene,
        bounds,
        theme,
        radius(),
        Levels::default(),
        f32::from(u8::from(focused)),
    );
    label(
        scene,
        text,
        theme,
        bounds.inset(15.0, 0.0),
        content,
        TEXT_CONTROL,
        color,
    );
}

/// A tooltip for the control at `anchor`, drawn above it, or below when there is no room, and
/// kept inside `viewport`. Returns where it was drawn.
///
/// Show it after the pointer rests on the control for about 500 ms.
pub fn tooltip(
    scene: &mut Scene,
    text: &mut TextSystem,
    theme: &Theme,
    anchor: impl Into<Bounds>,
    content: &str,
    viewport: impl Into<Bounds>,
) -> Bounds {
    let (anchor, viewport) = (anchor.into(), viewport.into());
    let size = theme.text(TEXT_CAPTION);
    let width = (text.measure(content, size, FontWeight::MEDIUM).ceil() + 18.0).min(viewport.width);
    let height = crate::geometry::coordinate(theme.tooltip_height());
    let gap = crate::geometry::coordinate(GAP) / 2.0;
    let above = anchor.y - gap - height;
    let y = if above >= viewport.y {
        above
    } else {
        (anchor.bottom() + gap).min(viewport.bottom() - height)
    };
    let x = (anchor.x + (anchor.width - width) / 2.0)
        .min(viewport.right() - width)
        .max(viewport.x);
    let bounds = Bounds::new(x, y, width, height);
    scene.shadow(Shadow {
        bounds: Bounds::new(x, y + 2.0, width, height),
        corner_radius: radius(),
        blur: 10.0,
        color: crate::color::rgba(0x0000_0040),
        hollow: true,
    });
    scene.quad(
        Quad::filled(bounds, theme.menu_fill)
            .border(1.0, theme.outline)
            .rounded(radius()),
    );
    label(
        scene,
        text,
        theme,
        bounds.inset(9.0, 1.0),
        content,
        TEXT_CAPTION,
        theme.text_primary,
    );
    bounds
}

fn centered(bounds: Bounds, width: f32, height: f32) -> Bounds {
    Bounds::new(
        bounds.x + (bounds.width - width) / 2.0,
        bounds.y + (bounds.height - height) / 2.0,
        width,
        height,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ThemeOptions, scene::Primitive};

    #[test]
    fn control_state_adds_overlays_in_order() {
        let theme = Theme::new(ThemeOptions::default());
        let mut scene = Scene::new(1.0);
        let bounds = Bounds::new(0.0, 0.0, 40.0, 32.0);
        flat_control(&mut scene, bounds, &theme, ControlState::default());
        assert!(scene.is_empty());
        flat_control(
            &mut scene,
            bounds,
            &theme,
            ControlState {
                hovered: true,
                selected: true,
                focused: true,
            },
        );
        let colors: Vec<_> = scene
            .primitives()
            .iter()
            .map(|primitive| match primitive {
                Primitive::Quad { quad, .. } => (quad.fill, quad.border_width),
                _ => panic!("controls are boxes"),
            })
            .collect();
        assert_eq!(
            colors,
            [
                (theme.selected, 0.0),
                (theme.hover, 0.0),
                (Rgba::TRANSPARENT, 2.0)
            ]
        );
    }

    #[test]
    fn tooltips_stay_inside_the_viewport() {
        let theme = Theme::new(ThemeOptions::default());
        let mut text = TextSystem::bundled_only();
        let mut scene = Scene::new(1.0);
        let viewport = Bounds::new(0.0, 0.0, 300.0, 200.0);
        let below = tooltip(
            &mut scene,
            &mut text,
            &theme,
            Bounds::new(0.0, 0.0, 20.0, 20.0),
            "Close window",
            viewport,
        );
        assert!(below.y >= 20.0 && below.x >= 0.0, "{below:?}");
        let above = tooltip(
            &mut scene,
            &mut text,
            &theme,
            Bounds::new(290.0, 160.0, 10.0, 40.0),
            "Close window",
            viewport,
        );
        assert!(
            above.bottom() <= 160.0 && above.right() <= 300.0,
            "{above:?}"
        );
    }

    #[test]
    fn long_labels_are_cut_to_fit() {
        let theme = Theme::new(ThemeOptions::default());
        let mut text = TextSystem::bundled_only();
        let mut scene = Scene::new(1.0);
        let bounds = Bounds::new(10.0, 0.0, 60.0, 20.0);
        label(
            &mut scene,
            &mut text,
            &theme,
            bounds,
            "A label much wider than its box",
            TEXT_CONTROL,
            theme.text_primary,
        );
        assert!(!scene.is_empty());
        for primitive in scene.primitives() {
            let Primitive::Mask { bounds: glyph, .. } = primitive else {
                panic!("text draws masks");
            };
            assert!(glyph.x >= 9.0 && glyph.right() <= 71.0, "{glyph:?}");
        }
    }
}
