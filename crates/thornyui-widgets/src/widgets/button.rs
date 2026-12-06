use super::{TextAlign, draw_line};
use crate::{
    event::{Event, Key, PointerButton},
    ui::{EventCx, LayoutCx, PaintCx, Size, Status, Widget},
};
use thornyui::{
    Rgba, controls::flat_control, geometry::coordinate, rgba, text::FontWeight, theme::TEXT_CONTROL,
};

const PADDING: f32 = 12.0;
const MIN_WIDTH: f32 = 64.0;

/// A push button with a text label.
///
/// It activates on a primary click released over it, and on Enter or Space while focused. A
/// button with no [`on_press`](Button::on_press) message is disabled.
#[derive(Clone, Debug)]
pub struct Button<M> {
    label: String,
    on_press: Option<M>,
    primary: bool,
}

/// A disabled button labeled `label`; give it a message with [`Button::on_press`].
pub fn button<M>(label: impl Into<String>) -> Button<M> {
    Button {
        label: thornyui::text::single_line(&label.into()),
        on_press: None,
        primary: false,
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
        self.primary = true;
        self
    }

    fn enabled(&self) -> bool {
        self.on_press.is_some()
    }
}

impl<M: Clone + 'static> Widget<M> for Button<M> {
    fn measure(&mut self, cx: &mut LayoutCx<'_>, available: Size) -> Size {
        let theme = cx.theme();
        let label = cx
            .text()
            .measure(&self.label, theme.text(TEXT_CONTROL), FontWeight::MEDIUM)
            .ceil();
        Size::new(
            (label + 2.0 * PADDING).max(MIN_WIDTH).min(available.width),
            coordinate(theme.control_height()),
        )
    }

    fn paint(&self, cx: &mut PaintCx<'_>) {
        let theme = cx.theme();
        let bounds = cx.bounds();
        let (mut fill, mut label) = if self.primary {
            (theme.accent, on_color(theme.accent))
        } else {
            (theme.tile_fill, theme.text_primary)
        };
        if !self.enabled() {
            fill.alpha *= 0.5;
            label = theme.text_secondary;
            label.alpha *= 0.5;
        }
        cx.scene().fill(bounds, fill);
        if self.enabled() {
            let state = cx.control_state();
            flat_control(cx.scene(), bounds, theme, state);
        }
        draw_line(
            cx,
            bounds.inset(PADDING, 0.0),
            &self.label,
            TEXT_CONTROL,
            FontWeight::MEDIUM,
            label,
            TextAlign::Center,
        );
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

/// Near-black or white, whichever reads better on `background`.
fn on_color(background: Rgba) -> Rgba {
    let linear = |channel: f32| {
        if channel <= 0.040_45 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    };
    let luminance = 0.2126 * linear(background.red)
        + 0.7152 * linear(background.green)
        + 0.0722 * linear(background.blue);
    if luminance > 0.18 {
        rgba(0x1c1c_1cff)
    } else {
        rgba(0xffff_ffff)
    }
}
