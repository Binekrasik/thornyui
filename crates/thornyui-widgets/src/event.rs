//! Input as widgets and applications see it, independent of the windowing library.
//!
//! Positions are logical pixels from the window's top-left corner.
use crate::ui::WidgetId;
use std::time::Instant;
use thornyui::Bounds;

/// How a scroll delta is measured.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScrollUnit {
    /// Scroll amount in logical lines (for example, mouse wheel detents).
    Lines,
    /// Scroll amount in logical pixels (for example, trackpad two-finger scroll).
    Pixels,
}

/// Which physical input device produced a scroll event.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScrollSource {
    /// A mouse scroll wheel (discrete notches or high-resolution wheel).
    Wheel,
    /// Fingers on a trackpad; supports kinetic coasting and animated overscroll.
    Finger,
    /// A continuous device such as a trackpoint.
    Continuous,
}

/// Which kind of device a pointer interaction came from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PointerKind {
    /// A mouse or trackpad pointer.
    #[default]
    Mouse,
    /// A finger on a touchscreen.
    Touch,
    /// A pen or other tool on a graphics tablet or pen display.
    Stylus,
}

/// The physical tool a stylus event came from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum StylusTool {
    /// The writing end of a pen.
    #[default]
    Pen,
    /// The eraser end of a pen, or a separate eraser.
    Eraser,
    /// A brush-shaped tool.
    Brush,
    /// A pencil-shaped tool.
    Pencil,
    /// An airbrush-shaped tool.
    Airbrush,
    /// A puck, lens cursor or any other tool.
    Other,
}

/// What a stylus reports alongside its position.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stylus {
    /// The tool in use.
    pub tool: StylusTool,
    /// How hard the tip presses, from 0 (hovering or no pressure axis) to 1 (full pressure).
    pub pressure: f32,
    /// The tool's tilt along the window's horizontal axis in degrees, positive toward the right.
    pub tilt_x: f32,
    /// The tool's tilt along the window's vertical axis in degrees, positive toward the bottom.
    pub tilt_y: f32,
}

/// A scroll event delivered to a widget.
///
/// While Shift is held, wheel and continuous scrolling arrive with the axes swapped, so a vertical
/// wheel scrolls horizontally. Trackpad finger scrolling is never swapped.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollEvent {
    /// Pointer horizontal position in window coordinates.
    pub x: f32,
    /// Pointer vertical position in window coordinates.
    pub y: f32,
    /// Horizontal scroll delta (positive scrolls content right / moves viewport right).
    pub delta_x: f32,
    /// Vertical scroll delta (positive scrolls content down / moves viewport down).
    pub delta_y: f32,
    /// Whether `delta_x` and `delta_y` are in lines or logical pixels.
    pub unit: ScrollUnit,
    /// The device that produced the scroll.
    pub source: ScrollSource,
    /// Whether horizontal finger scrolling stopped (fingers lifted).
    pub stop_x: bool,
    /// Whether vertical finger scrolling stopped (fingers lifted).
    pub stop_y: bool,
    /// Compositor event timestamp in milliseconds, if available.
    pub time_ms: u32,
}

/// A key, after the keyboard layout has been applied.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    /// Return or keypad Enter.
    Enter,
    /// Tab.
    Tab,
    /// The space bar.
    Space,
    /// Backspace.
    Backspace,
    /// Forward delete.
    Delete,
    /// Escape.
    Escape,
    /// Left arrow.
    ArrowLeft,
    /// Right arrow.
    ArrowRight,
    /// Up arrow.
    ArrowUp,
    /// Down arrow.
    ArrowDown,
    /// Home.
    Home,
    /// End.
    End,
    /// Page Up.
    PageUp,
    /// Page Down.
    PageDown,
    /// A key that produces a character in the current layout, such as `"a"` or `"A"` with Shift.
    Character(String),
    /// Any other key.
    Other,
}

/// Modifier keys held during an event.
#[expect(
    clippy::struct_excessive_bools,
    reason = "each field is an independent key"
)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Modifiers {
    /// Either Shift key.
    pub shift: bool,
    /// Either Control key.
    pub control: bool,
    /// Either Alt key.
    pub alt: bool,
    /// The Super or Windows key.
    pub logo: bool,
}

impl Modifiers {
    /// Whether a modifier that turns keys into shortcuts is held: Control, Alt or Super.
    pub const fn command(self) -> bool {
        self.control || self.alt || self.logo
    }
}

/// A key press or release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    /// The key.
    pub key: Key,
    /// Whether the key went down; `false` for a release.
    pub pressed: bool,
    /// Whether this press repeats because the key is held. Commands that should run once per
    /// press, such as saving, ignore presses where this is `true`.
    pub repeat: bool,
    /// The text the key types, if any, before shortcuts are considered.
    pub text: Option<String>,
    /// Modifiers held at the time.
    pub modifiers: Modifiers,
}

impl KeyEvent {
    /// A press of `key` with no modifiers that types `text`.
    pub fn press(key: Key, text: Option<&str>) -> Self {
        Self {
            key,
            pressed: true,
            repeat: false,
            text: text.map(str::to_owned),
            modifiers: Modifiers::default(),
        }
    }

    /// The printable text this press types, or `None` for releases, shortcuts and control
    /// characters.
    pub fn typed_text(&self) -> Option<&str> {
        let text = self.text.as_deref()?;
        let printable = self.pressed
            && !self.modifiers.command()
            && !text.is_empty()
            && !text.chars().any(char::is_control);
        printable.then_some(text)
    }
}

/// A pointer button.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PointerButton {
    /// The primary button.
    Left,
    /// The secondary button.
    Right,
    /// The wheel button.
    Middle,
    /// Any other button.
    Other,
}

/// The pointer image a widget asks for while the pointer is over it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Cursor {
    /// The arrow.
    #[default]
    Default,
    /// The I-beam over editable text.
    Text,
    /// The hand over links.
    Pointer,
    /// The arrows for resizing a window from an edge or corner.
    Resize(crate::window::ResizeEdge),
}

/// What the window system reports, in the form the [`Ui`](crate::Ui) consumes.
#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    /// The pointer moved to `(x, y)` inside the window.
    PointerMoved {
        /// Horizontal position.
        x: f32,
        /// Vertical position.
        y: f32,
    },
    /// The pointer left the window.
    PointerLeft,
    /// A pointer button went down or up at the last pointer position.
    PointerButton {
        /// The button.
        button: PointerButton,
        /// Whether it went down.
        pressed: bool,
    },
    /// A scroll gesture or wheel tick at the current pointer position.
    Scroll {
        /// Horizontal scroll delta (positive moves the viewport right).
        delta_x: f32,
        /// Vertical scroll delta (positive moves the viewport down).
        delta_y: f32,
        /// Whether the deltas are in lines or logical pixels.
        unit: ScrollUnit,
        /// The device that produced the scroll.
        source: ScrollSource,
        /// Whether horizontal continuous scrolling stopped.
        stop_x: bool,
        /// Whether vertical continuous scrolling stopped.
        stop_y: bool,
        /// Event timestamp in milliseconds.
        time_ms: u32,
    },
    /// A finger touched down on the window.
    TouchDown {
        /// Touch point identifier.
        id: i32,
        /// Horizontal position.
        x: f32,
        /// Vertical position.
        y: f32,
        /// Event timestamp in milliseconds.
        time_ms: u32,
    },
    /// A touch point moved.
    TouchMotion {
        /// Touch point identifier.
        id: i32,
        /// Horizontal position.
        x: f32,
        /// Vertical position.
        y: f32,
        /// Event timestamp in milliseconds.
        time_ms: u32,
    },
    /// A touch point lifted.
    TouchUp {
        /// Touch point identifier.
        id: i32,
        /// Event timestamp in milliseconds.
        time_ms: u32,
    },
    /// All active touch points were cancelled by the window system.
    TouchCancel,
    /// A stylus came into range of the window or moved, hovering or touching it. The first
    /// event after [`Input::StylusLeft`] brings the stylus into range.
    StylusMoved {
        /// Horizontal position.
        x: f32,
        /// Vertical position.
        y: f32,
        /// The tool, pressure and tilt.
        stylus: Stylus,
        /// Event timestamp in milliseconds.
        time_ms: u32,
    },
    /// The stylus tip touched the window at the last stylus position.
    StylusDown {
        /// Event timestamp in milliseconds.
        time_ms: u32,
    },
    /// The stylus tip lifted off the window.
    StylusUp {
        /// Event timestamp in milliseconds.
        time_ms: u32,
    },
    /// A button on the stylus barrel went down or up at the last stylus position.
    StylusButton {
        /// The button: [`PointerButton::Right`] for the first barrel button,
        /// [`PointerButton::Middle`] for the second.
        button: PointerButton,
        /// Whether it went down.
        pressed: bool,
    },
    /// The stylus left the window or went out of the tablet's range.
    StylusLeft,
    /// A key went down or up.
    Key(KeyEvent),
    /// An input method committed text.
    Commit(String),
    /// An input method's uncommitted text changed. Empty text clears it.
    Preedit(String),
    /// Clipboard text delivered in response to a paste request.
    Paste {
        /// The widget that requested the paste, or `None` for the currently focused widget.
        target: Option<WidgetId>,
        /// The pasted text.
        text: String,
    },
    /// The window gained or lost keyboard focus.
    WindowFocused(bool),
    /// The held modifiers changed.
    Modifiers(Modifiers),
}

/// What a widget receives.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The pointer moved while over the widget, or anywhere while the widget holds the pointer.
    PointerMoved {
        /// Horizontal position.
        x: f32,
        /// Vertical position.
        y: f32,
    },
    /// A button went down over the widget. The widget holds the pointer until the release.
    PointerPressed {
        /// Horizontal position.
        x: f32,
        /// Vertical position.
        y: f32,
        /// The button.
        button: PointerButton,
        /// 1 for a single click, 2 for the second press of a double click, and so on. Presses
        /// count together when they hit the same widget with the same button close in time and
        /// place.
        clicks: u32,
    },
    /// A button went up after a press on the widget, wherever the pointer is now.
    PointerReleased {
        /// Horizontal position.
        x: f32,
        /// Vertical position.
        y: f32,
        /// The button.
        button: PointerButton,
    },
    /// The press ended without a release, for example because the pointer left the window or
    /// the window lost focus. The widget should forget the press.
    PointerCancelled,
    /// The widget stopped being the one under the pointer or the hovering stylus: it moved onto
    /// another widget, which may be one of this widget's descendants, or left the window. A
    /// widget that tracks hover in its own state, such as a scrollbar, should forget it.
    PointerLeft,
    /// A scroll gesture or mouse wheel tick over the widget or its descendants.
    Scroll(ScrollEvent),
    /// A touch or stylus drag began over the widget or its descendants. A scroll container that
    /// returns [`Status::Handled`](crate::Status::Handled) takes the drag: it receives the rest of
    /// it, and the press it started with is cancelled.
    DragScrollStart {
        /// Current horizontal position.
        x: f32,
        /// Current vertical position.
        y: f32,
        /// Initial horizontal displacement since the finger or tip went down.
        dx: f32,
        /// Initial vertical displacement since the finger or tip went down.
        dy: f32,
        /// Event timestamp in milliseconds.
        time_ms: u32,
    },
    /// A drag the widget took with [`Event::DragScrollStart`] moved.
    DragScrollMove {
        /// Current horizontal position.
        x: f32,
        /// Current vertical position.
        y: f32,
        /// Horizontal step since the previous event.
        dx: f32,
        /// Vertical step since the previous event.
        dy: f32,
        /// Event timestamp in milliseconds.
        time_ms: u32,
    },
    /// A drag the widget took ended because the finger or tip lifted.
    DragScrollEnd {
        /// Event timestamp in milliseconds.
        time_ms: u32,
    },
    /// A drag the widget took was cancelled.
    DragScrollCancel,
    /// An animation tick requested with [`EventCx::request_animation_frame`](crate::EventCx::request_animation_frame).
    AnimationFrame {
        /// The current animation timestamp.
        now: Instant,
    },
    /// A key event for the focused widget.
    Key(KeyEvent),
    /// Text to insert, typed or committed by an input method.
    Text(String),
    /// The input method's uncommitted text for the focused widget. Empty text clears it.
    Preedit(String),
    /// Clipboard text to paste at the caret.
    Paste(String),
    /// The widget received keyboard focus.
    FocusGained,
    /// The widget lost keyboard focus.
    FocusLost,
    /// Tab moved keyboard focus to a descendant that occupies `bounds`, in window coordinates as
    /// last laid out. A scroll container jumps without animation just far enough to show as much
    /// of it as fits and returns [`Status::Handled`](crate::Status::Handled) if it moved. The
    /// window sends this to each container around the focused widget, innermost first.
    Reveal(Bounds),
}
