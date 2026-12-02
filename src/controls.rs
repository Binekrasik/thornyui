//! Flat, rectangular shell controls.
//!
//! Each function paints one control into a [`Scene`] at bounds the caller lays out, so these never
//! reach shell state. The caller tracks hover, press, selection and focus, hit tests with
//! [`Rect::contains`](crate::Rect::contains), and passes the result in [`ControlState`]. Sizes are
//! logical pixels; glyphs and text rasterize at the scene's scale.
use crate::{
    Glyph, Glyphs, Rgba,
    geometry::Bounds,
    images::Image,
    scene::{Quad, Scene},
    text::{FontWeight, TextSystem, fit_text},
    theme::{FOCUS_WIDTH, GAP, LINE_HEIGHT, TEXT_CAPTION, TEXT_CONTROL, Theme},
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
        scene.fill(bounds, theme.selected);
    }
    if state.hovered {
        scene.fill(bounds, hover);
    }
    if state.focused {
        focus_ring(scene, bounds, theme);
    }
}

/// The 2 px inset keyboard focus outline.
pub fn focus_ring(scene: &mut Scene, bounds: impl Into<Bounds>, theme: &Theme) {
    scene.quad(
        Quad::filled(bounds, Rgba::TRANSPARENT)
            .border(crate::geometry::coordinate(FOCUS_WIDTH), theme.focus),
    );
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

/// A soft drop shadow from [`Shadows`](crate::shadow::Shadows) behind a panel at `panel`.
///
/// `blur` must be the value the shadow image was made with; the image extends that far past each
/// edge of the panel.
pub fn drop_shadow(scene: &mut Scene, panel: impl Into<Bounds>, shadow: &Arc<Image>, blur: u16) {
    let panel = panel.into();
    let blur = f32::from(blur);
    scene.image(
        Bounds::new(
            panel.x - blur,
            panel.y - blur,
            panel.width + 2.0 * blur,
            panel.height + 2.0 * blur,
        ),
        shadow,
        1.0,
    );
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
        FontWeight::NORMAL,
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
        FontWeight::MEDIUM,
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

/// The search field: its fill and text, with the keyboard focus outline while `focused`.
///
/// Shows `placeholder` in the secondary color while `query` is empty.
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
        (placeholder, theme.text_secondary)
    } else {
        (query, theme.text_primary)
    };
    scene.fill(bounds, theme.tile_fill);
    label(
        scene,
        text,
        theme,
        bounds.inset(12.0, 0.0),
        content,
        TEXT_CONTROL,
        color,
    );
    if focused {
        focus_ring(scene, bounds, theme);
    }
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
    let width = (text.measure(content, size, FontWeight::NORMAL).ceil() + 18.0).min(viewport.width);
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
    scene.quad(Quad::filled(bounds, theme.menu_fill).border(1.0, theme.outline));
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
