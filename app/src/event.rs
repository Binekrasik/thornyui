//! Input as widgets and applications see it, independent of the windowing library.
//!
//! Positions are logical pixels from the window's top-left corner.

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
    /// Whether this press repeats because the key is held.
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
    /// A key went down or up.
    Key(KeyEvent),
    /// An input method committed text.
    Commit(String),
    /// An input method's uncommitted text changed. Empty text clears it.
    Preedit(String),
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
    /// A key event for the focused widget.
    Key(KeyEvent),
    /// Text to insert, typed or committed by an input method.
    Text(String),
    /// The input method's uncommitted text for the focused widget. Empty text clears it.
    Preedit(String),
    /// The widget received keyboard focus.
    FocusGained,
    /// The widget lost keyboard focus.
    FocusLost,
}
