use super::{TextAlign, draw_icon, draw_line, levels};
use crate::{
    event::{Event, Key, PointerButton},
    ui::{EventCx, LayoutCx, PaintCx, Size, Status, Widget},
};
use thornyui::{
    Bounds, Icon, Rgba,
    controls::{Tone, button_surface},
    geometry::coordinate,
    text::FontWeight,
    theme::{CONTROL_RADIUS, TEXT_CONTROL},
};

/// Space between a button's edges and its content.
const PADDING: f32 = 16.0;
/// The narrowest a button with a label gets.
const MIN_WIDTH: f32 = 64.0;
/// The side of a button's icon.
const ICON: f32 = 20.0;
/// The side of a compact button's icon.
const COMPACT_ICON: f32 = 16.0;
/// Space between a button's icon and its label.
const ICON_GAP: f32 = 10.0;

/// A push button with a label, an icon, or both.
///
/// It activates on a primary click released over it, and on Enter or Space while focused. A
/// button with no [`on_press`](Button::on_press) message is disabled. It brightens under the
/// pointer and while focused by keyboard, and brightens further while held down.
#[derive(Clone, Debug)]
pub struct Button<M> {
    label: String,
    icon: Option<Icon>,
    on_press: Option<M>,
    tone: Tone,
    compact: bool,
}

/// A disabled button labeled `label`; give it a message with [`Button::on_press`].
pub fn button<M>(label: impl Into<String>) -> Button<M> {
    Button {
        label: thornyui::text::single_line(&label.into()),
        icon: None,
        on_press: None,
        tone: Tone::Neutral,
        compact: false,
    }
}

/// A disabled square button showing only `icon`, such as a [`Glyph`](thornyui::Glyph) or an
/// application [`Icon`]; give it a message with [`Button::on_press`] and an automation name
/// that says what it does.
pub fn icon_button<M>(icon: impl Into<Icon>) -> Button<M> {
    Button {
        label: String::new(),
        icon: Some(icon.into()),
        on_press: None,
        tone: Tone::Neutral,
        compact: false,
    }
}

impl<M> Button<M> {
    /// The message sent each time the button activates, which enables it.
    #[must_use]
    pub fn on_press(mut self, message: M) -> Self {
        self.on_press = Some(message);
        self
    }

    /// Fills the button with the accent color, for the main action of a view.
    #[must_use]
    pub const fn primary(mut self) -> Self {
        self.tone = Tone::Accent;
        self
    }

    /// Fills the button with the destructive color, for an action that cannot be undone.
    #[must_use]
    pub const fn destructive(mut self) -> Self {
        self.tone = Tone::Destructive;
        self
    }

    /// Draws no fill or edge until the button is hovered or focused, for icons in a dense panel.
    #[must_use]
    pub const fn plain(mut self) -> Self {
        self.tone = Tone::Plain;
        self
    }

    /// Makes the button shorter and its icon smaller, for dense panels.
    #[must_use]
    pub const fn compact(mut self) -> Self {
        self.compact = true;
        self
    }

    /// Shows `icon` before the label.
    #[must_use]
    pub fn icon(mut self, icon: impl Into<Icon>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    fn enabled(&self) -> bool {
        self.on_press.is_some()
    }

    const fn icon_side(&self) -> f32 {
        if self.compact { COMPACT_ICON } else { ICON }
    }

    /// The colors of the label and icon.
    fn foreground(&self, theme: &thornyui::Theme) -> Rgba {
        if !self.enabled() {
            return theme.text_disabled;
        }
        match self.tone {
            Tone::Neutral | Tone::Plain => theme.text_primary,
            Tone::Accent => theme.on_accent,
            Tone::Destructive => thornyui::rgba(0xffff_ffff),
        }
    }
}

impl<M: Clone + 'static> Widget<M> for Button<M> {
    fn measure(&mut self, cx: &mut LayoutCx<'_>, available: Size) -> Size {
        let theme = cx.theme();
        let height = coordinate(if self.compact {
            theme.compact_control_height()
        } else {
            theme.control_height()
        });
        if self.label.is_empty() {
            return Size::new(height.min(available.width), height);
        }
        let label = cx
            .text()
            .measure(&self.label, theme.text(TEXT_CONTROL), FontWeight::SEMIBOLD)
            .ceil();
        let icon = if self.icon.is_some() {
            self.icon_side() + ICON_GAP
        } else {
            0.0
        };
        Size::new(
            (label + icon + 2.0 * PADDING)
                .max(MIN_WIDTH)
                .min(available.width),
            height,
        )
    }

    fn paint(&self, cx: &mut PaintCx<'_>) {
        let theme = cx.theme();
        let bounds = cx.bounds();
        let enabled = self.enabled();
        let levels = levels(cx);
        let side = self.icon_side();
        let radius = coordinate(CONTROL_RADIUS);
        button_surface(
            cx.scene(),
            bounds,
            theme,
            self.tone,
            radius,
            levels,
            enabled,
        );
        let color = self.foreground(theme);
        let content = bounds.inset(PADDING, 0.0);
        match (self.icon, self.label.is_empty()) {
            (Some(icon), true) => {
                let (scene, glyphs) = cx.scene_and_glyphs();
                draw_icon(scene, glyphs, icon, bounds, side, color);
            }
            (Some(icon), false) => {
                let label = cx
                    .text()
                    .measure(&self.label, theme.text(TEXT_CONTROL), FontWeight::SEMIBOLD)
                    .ceil();
                let width = (side + ICON_GAP + label).min(content.width);
                let start = content.x + (content.width - width) / 2.0;
                let (icon_x, label_x) = if theme.is_rtl() {
                    (start + width - side, start)
                } else {
                    (start, start + side + ICON_GAP)
                };
                let (scene, glyphs) = cx.scene_and_glyphs();
                let icon_box = Bounds::new(icon_x, bounds.y, side, bounds.height);
                draw_icon(scene, glyphs, icon, icon_box, side, color);
                let label_box = Bounds::new(
                    label_x,
                    bounds.y,
                    (width - side - ICON_GAP).max(0.0),
                    bounds.height,
                );
                draw_line(
                    cx,
                    label_box,
                    &self.label,
                    TEXT_CONTROL,
                    FontWeight::SEMIBOLD,
                    color,
                    TextAlign::Center,
                );
            }
            (None, _) => draw_line(
                cx,
                content,
                &self.label,
                TEXT_CONTROL,
                FontWeight::SEMIBOLD,
                color,
                TextAlign::Center,
            ),
        }
    }

    fn event(&mut self, cx: &mut EventCx<'_, M>, event: &Event) -> Status {
        let Some(message) = &self.on_press else {
            return Status::Ignored;
        };
        match event {
            Event::PointerPressed {
                button: PointerButton::Left,
                ..
            } => {
                cx.request_paint();
                Status::Handled
            }
            Event::PointerReleased {
                x,
                y,
                button: PointerButton::Left,
            } => {
                if cx.bounds().contains(*x, *y) {
                    cx.emit(message.clone());
                }
                cx.request_paint();
                Status::Handled
            }
            Event::Key(key)
                if key.pressed
                    && !key.repeat
                    && !key.modifiers.command()
                    && matches!(key.key, Key::Enter | Key::Space) =>
            {
                cx.emit(message.clone());
                Status::Handled
            }
            _ => Status::Ignored,
        }
    }

    fn interactive(&self) -> bool {
        self.enabled()
    }

    fn focusable(&self) -> bool {
        self.enabled()
    }
}
