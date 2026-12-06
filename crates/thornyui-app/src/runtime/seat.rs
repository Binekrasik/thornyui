//! Seats: each set of keyboard, pointer, touchscreen and tablets, with its own focus.
//!
//! A compositor may announce several seats, for example one per user at a shared kiosk or a
//! second keyboard and mouse pair. Every seat has its own keyboard focus, pointer, touch points,
//! clipboard serial and input method. Input from any of them reaches the window it is over or
//! focused on; the seat that delivered the last input lends its serial to popup grabs, window
//! moves and clipboard offers.
use super::tablet::Tool;
use crate::{
    event::{Cursor, Modifiers},
    settings::WindowId,
};
use smithay_client_toolkit::{
    data_device_manager::{data_device::DataDevice, data_source::CopyPasteSource},
    primary_selection::{device::PrimarySelectionDevice, selection::PrimarySelectionSource},
    seat::pointer::ThemedPointer,
};
use std::collections::HashMap;
use thornyui::Bounds;
use wayland_client::protocol::{wl_keyboard::WlKeyboard, wl_seat::WlSeat, wl_touch::WlTouch};
use wayland_protocols::wp::{
    tablet::zv2::client::zwp_tablet_seat_v2::ZwpTabletSeatV2,
    text_input::zv3::client::zwp_text_input_v3::{self, ZwpTextInputV3},
};

/// An input method connection for a seat.
pub(super) struct TextInput {
    pub(super) proxy: ZwpTextInputV3,
    /// The window the input method is attached to.
    pub(super) focus: Option<WindowId>,
    enabled: bool,
    multiline: bool,
    area: Option<Bounds>,
    pub(super) preedit: Option<String>,
    pub(super) commit: Option<String>,
}

impl TextInput {
    pub(super) const fn new(proxy: ZwpTextInputV3) -> Self {
        Self {
            proxy,
            focus: None,
            enabled: false,
            multiline: false,
            area: None,
            preedit: None,
            commit: None,
        }
    }

    /// Enables the input method while `area` holds a text field's caret, tells it whether the
    /// field takes several lines, and moves its candidate window to the caret.
    pub(super) fn sync(&mut self, area: Option<Bounds>, multiline: bool) {
        if area == self.area && area.is_some() == self.enabled && multiline == self.multiline {
            return;
        }
        let proxy = &self.proxy;
        let enabled_changed = area.is_some() != self.enabled;
        if enabled_changed {
            self.enabled = area.is_some();
            if self.enabled {
                proxy.enable();
            } else {
                proxy.disable();
            }
        }
        if self.enabled && (enabled_changed || multiline != self.multiline) {
            let hint = if multiline {
                zwp_text_input_v3::ContentHint::Multiline
            } else {
                zwp_text_input_v3::ContentHint::None
            };
            proxy.set_content_type(hint, zwp_text_input_v3::ContentPurpose::Normal);
            self.multiline = multiline;
        }
        if let Some(area) = area {
            proxy.set_cursor_rectangle(
                super::windows::round(area.x),
                super::windows::round(area.y),
                super::windows::round(area.width),
                super::windows::round(area.height),
            );
        }
        self.area = area;
        proxy.commit();
    }

    /// The input method attached to `window`; it starts disabled.
    pub(super) fn entered(&mut self, window: Option<WindowId>) {
        self.focus = window;
        self.enabled = false;
        self.area = None;
    }

    /// The input method detached; returns the window it was attached to.
    pub(super) fn left(&mut self) -> Option<WindowId> {
        if self.enabled {
            self.enabled = false;
            self.proxy.disable();
            self.proxy.commit();
        }
        self.area = None;
        self.focus.take()
    }

    /// Detaches from `window`, which closed.
    fn forget(&mut self, window: WindowId) {
        if self.focus == Some(window) {
            self.focus = None;
            if self.enabled {
                self.enabled = false;
                self.area = None;
                self.proxy.disable();
                self.proxy.commit();
            }
        }
    }
}

/// One seat's devices and where they point.
pub(super) struct Seat {
    pub(super) handle: WlSeat,
    pub(super) keyboard: Option<WlKeyboard>,
    pub(super) pointer: Option<ThemedPointer>,
    pub(super) touch: Option<WlTouch>,
    pub(super) data_device: Option<DataDevice>,
    pub(super) primary_device: Option<PrimarySelectionDevice>,
    pub(super) copy_source: Option<CopyPasteSource>,
    pub(super) primary_source: Option<PrimarySelectionSource>,
    pub(super) text_input: Option<TextInput>,
    pub(super) keyboard_focus: Option<WindowId>,
    /// The raw codes of the keys held down in the focused window. A press of a key already
    /// down is a repeat: compositors forward an input method's repeats as plain presses.
    pub(super) keys_down: Vec<u32>,
    pub(super) pointer_focus: Option<WindowId>,
    pub(super) touch_focus: HashMap<i32, WindowId>,
    /// The seat's tablets and their tools.
    pub(super) tablets: Option<ZwpTabletSeatV2>,
    pub(super) tools: Vec<Tool>,
    pub(super) modifiers: Modifiers,
    /// The serial of the last button, touch, stylus or key press, which grabs, moves and
    /// clipboard need.
    pub(super) serial: Option<u32>,
    /// The cursor last shown, or `None` after the pointer entered a surface.
    pub(super) cursor: Option<Cursor>,
    /// Whether the next button release belongs to a press that only dismissed popups.
    pub(super) swallow_release: bool,
}

impl Seat {
    pub(super) fn new(handle: WlSeat) -> Self {
        Self {
            handle,
            keyboard: None,
            pointer: None,
            touch: None,
            data_device: None,
            primary_device: None,
            copy_source: None,
            primary_source: None,
            text_input: None,
            keyboard_focus: None,
            keys_down: Vec::new(),
            pointer_focus: None,
            touch_focus: HashMap::new(),
            tablets: None,
            tools: Vec::new(),
            modifiers: Modifiers::default(),
            serial: None,
            cursor: None,
            swallow_release: false,
        }
    }

    /// Forgets `window`, which closed, wherever this seat pointed at it.
    pub(super) fn forget(&mut self, window: WindowId) {
        if self.keyboard_focus == Some(window) {
            self.keyboard_focus = None;
            self.keys_down.clear();
        }
        if self.pointer_focus == Some(window) {
            self.pointer_focus = None;
            self.cursor = None;
        }
        self.touch_focus.retain(|_, focus| *focus != window);
        for tool in &mut self.tools {
            tool.forget(window);
        }
        if let Some(text_input) = &mut self.text_input {
            text_input.forget(window);
        }
    }
}
