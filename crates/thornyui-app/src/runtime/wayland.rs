//! The Wayland event handlers: smithay-client-toolkit's handler traits and the protocols it does
//! not cover.
use super::{
    IconManager, State, keyboard,
    seat::{Seat, TextInput},
    surface::Scale,
    transfer::TEXT_MIMES,
};
use crate::{
    app::App,
    event::{Input, PointerButton, ScrollSource, ScrollUnit},
    settings::WindowId,
};
use smithay_client_toolkit::{
    activation::{ActivationHandler, RequestData},
    compositor::CompositorHandler,
    data_device_manager::{
        WritePipe,
        data_device::DataDeviceHandler,
        data_offer::{DataOfferHandler, DragOffer},
        data_source::DataSourceHandler,
    },
    delegate_activation, delegate_compositor, delegate_data_device, delegate_keyboard,
    delegate_layer, delegate_output, delegate_pointer, delegate_primary_selection,
    delegate_registry, delegate_seat, delegate_session_lock, delegate_shm, delegate_touch,
    delegate_xdg_popup, delegate_xdg_shell, delegate_xdg_window,
    output::{OutputHandler, OutputState},
    primary_selection::{
        device::PrimarySelectionDeviceHandler, selection::PrimarySelectionSourceHandler,
    },
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        Capability, SeatHandler, SeatState,
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers},
        pointer::{AxisScroll, PointerEvent, PointerEventKind, PointerHandler, ThemeSpec},
        touch::TouchHandler,
    },
    session_lock::{
        SessionLock, SessionLockHandler, SessionLockSurface, SessionLockSurfaceConfigure,
    },
    shell::{
        WaylandSurface,
        wlr_layer::{LayerShellHandler, LayerSurface, LayerSurfaceConfigure},
        xdg::{
            popup::{Popup, PopupConfigure, PopupHandler},
            window::{Window, WindowConfigure, WindowHandler},
        },
    },
    shm::{Shm, ShmHandler},
};
use wayland_client::{
    Connection, Dispatch, QueueHandle,
    protocol::{
        wl_buffer::WlBuffer,
        wl_data_device::WlDataDevice,
        wl_data_device_manager::DndAction,
        wl_data_source::WlDataSource,
        wl_keyboard::WlKeyboard,
        wl_output::WlOutput,
        wl_pointer::{self, WlPointer},
        wl_seat::WlSeat,
        wl_surface::WlSurface,
        wl_touch::WlTouch,
    },
};
use wayland_protocols::{
    ext::background_effect::v1::client::{
        ext_background_effect_manager_v1::ExtBackgroundEffectManagerV1,
        ext_background_effect_surface_v1::ExtBackgroundEffectSurfaceV1,
    },
    wp::{
        fractional_scale::v1::client::{
            wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
            wp_fractional_scale_v1::{self, WpFractionalScaleV1},
        },
        primary_selection::zv1::client::{
            zwp_primary_selection_device_v1::ZwpPrimarySelectionDeviceV1,
            zwp_primary_selection_source_v1::ZwpPrimarySelectionSourceV1,
        },
        text_input::zv3::client::{
            zwp_text_input_manager_v3::ZwpTextInputManagerV3,
            zwp_text_input_v3::{self, ZwpTextInputV3},
        },
        viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
    },
    xdg::toplevel_icon::v1::client::{
        xdg_toplevel_icon_manager_v1::{self, XdgToplevelIconManagerV1},
        xdg_toplevel_icon_v1::XdgToplevelIconV1,
    },
};

/// Linux input event codes for pointer buttons.
const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const BTN_MIDDLE: u32 = 0x112;

const fn pointer_button(code: u32) -> PointerButton {
    match code {
        BTN_LEFT => PointerButton::Left,
        BTN_RIGHT => PointerButton::Right,
        BTN_MIDDLE => PointerButton::Middle,
        _ => PointerButton::Other,
    }
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "surface coordinates are small logical positions"
)]
const fn position((x, y): (f64, f64)) -> Input {
    Input::PointerMoved {
        x: x as f32,
        y: y as f32,
    }
}

impl<A: App> State<A> {
    fn seat_index(&self, seat: &WlSeat) -> Option<usize> {
        self.seats.iter().position(|entry| entry.handle == *seat)
    }

    /// The index of `seat`, which is added with its data devices and tablets when it is new.
    fn add_seat(&mut self, seat: WlSeat) -> usize {
        if let Some(index) = self.seat_index(&seat) {
            return index;
        }
        let mut entry = Seat::new(seat);
        if let Some(manager) = &self.globals.data_device_manager {
            entry.data_device = Some(manager.get_data_device(&self.qh, &entry.handle));
        }
        if let Some(manager) = &self.globals.primary_selection {
            entry.primary_device = Some(manager.get_selection_device(&self.qh, &entry.handle));
        }
        self.seats.push(entry);
        let index = self.seats.len() - 1;
        self.ensure_tablet_seat(index);
        log::debug!("seat {index} added");
        index
    }

    fn keyboard_seat(&self, keyboard: &WlKeyboard) -> Option<usize> {
        self.seats
            .iter()
            .position(|seat| seat.keyboard.as_ref() == Some(keyboard))
    }

    fn pointer_seat(&self, pointer: &WlPointer) -> Option<usize> {
        self.seats.iter().position(|seat| {
            seat.pointer
                .as_ref()
                .is_some_and(|ours| ours.pointer() == pointer)
        })
    }

    fn touch_seat(&self, touch: &WlTouch) -> Option<usize> {
        self.seats
            .iter()
            .position(|seat| seat.touch.as_ref() == Some(touch))
    }

    fn data_device_seat(&self, device: &WlDataDevice) -> Option<usize> {
        self.seats.iter().position(|seat| {
            seat.data_device
                .as_ref()
                .is_some_and(|ours| ours.inner() == device)
        })
    }

    /// Records the serial of a press on `seat`, which becomes the seat that grabs and offers.
    fn pressed_on(&mut self, seat: usize, serial: u32) {
        if let Some(entry) = self.seats.get_mut(seat) {
            entry.serial = Some(serial);
            self.active_seat = Some(seat);
        }
    }

    /// Tells `id` whether any seat's keyboard is on it.
    fn refocus(&mut self, id: WindowId) {
        let focused = self
            .seats
            .iter()
            .any(|seat| seat.keyboard_focus == Some(id));
        self.focus(id, focused);
    }

    /// The compositor closed `id`, a popup it dismissed or a layer surface it removed.
    fn closed_by_compositor(&mut self, id: WindowId) {
        self.host.closed(id);
        self.apply_requests();
    }

    /// A key of `seat` went down, repeated or went up in the window it focuses, or in the menu
    /// open over that window.
    fn key(&mut self, seat: usize, event: &KeyEvent, pressed: bool, repeat: bool) {
        let Some(entry) = self.seats.get(seat) else {
            return;
        };
        let Some(focused) = entry.keyboard_focus else {
            return;
        };
        let event = keyboard::key_event(event, pressed, repeat, entry.modifiers);
        let id = self.key_target(focused);
        self.input(id, Input::Key(event));
    }
}

impl<A: App> CompositorHandler for State<A> {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &WlSurface,
        factor: i32,
    ) {
        let Some(id) = self.window_for(surface) else {
            return;
        };
        let fractional = self
            .windows
            .get(&id)
            .is_some_and(|window| window.fractional.is_some());
        if !fractional {
            self.set_scale(id, Scale::Integer(factor));
        }
    }

    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: wayland_client::protocol::wl_output::Transform,
    ) {
    }

    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, surface: &WlSurface, _: u32) {
        if let Some(window) = self
            .window_for(surface)
            .and_then(|id| self.windows.get_mut(&id))
        {
            window.frame_pending = false;
            window.frame_requested_at = None;
        }
    }

    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: &WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: &WlOutput,
    ) {
    }
}

impl<A: App> OutputHandler for State<A> {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.globals.outputs
    }

    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, output: WlOutput) {
        self.output_updated(&output);
    }

    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, output: WlOutput) {
        self.output_updated(&output);
    }

    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, output: WlOutput) {
        self.output_gone(&output);
    }
}

impl<A: App> WindowHandler for State<A> {
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, window: &Window) {
        if let Some(id) = self.window_for(window.wl_surface()) {
            self.request_close(id);
        }
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        window: &Window,
        configure: WindowConfigure,
        _: u32,
    ) {
        if let Some(id) = self.window_for(window.wl_surface()) {
            self.configure_toplevel(id, &configure);
        }
    }
}

impl<A: App> PopupHandler for State<A> {
    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        popup: &Popup,
        config: PopupConfigure,
    ) {
        if let Some(id) = self.window_for(popup.wl_surface()) {
            let (x, y) = config.position;
            self.configure_popup(id, x, y, config.width, config.height);
        }
    }

    fn done(&mut self, _: &Connection, _: &QueueHandle<Self>, popup: &Popup) {
        if let Some(id) = self.window_for(popup.wl_surface()) {
            log::debug!("window {id} dismissed by the compositor");
            self.closed_by_compositor(id);
        }
    }
}

impl<A: App> LayerShellHandler for State<A> {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        if let Some(id) = self.window_for(layer.wl_surface()) {
            log::debug!("window {id} removed by the compositor");
            self.closed_by_compositor(id);
        }
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _: u32,
    ) {
        if let Some(id) = self.window_for(layer.wl_surface()) {
            let (width, height) = configure.new_size;
            self.configure_layer(id, width, height);
        }
    }
}

impl<A: App> SessionLockHandler for State<A> {
    fn locked(&mut self, _: &Connection, _: &QueueHandle<Self>, _: SessionLock) {
        self.locked();
    }

    fn finished(&mut self, _: &Connection, _: &QueueHandle<Self>, _: SessionLock) {
        self.lock_finished();
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: SessionLockSurface,
        configure: SessionLockSurfaceConfigure,
        _: u32,
    ) {
        if let Some(id) = self.window_for(surface.wl_surface()) {
            let (width, height) = configure.new_size;
            self.configure_lock(id, width, height);
        }
    }
}

impl<A: App> ActivationHandler for State<A> {
    type RequestData = RequestData;

    fn new_token(&mut self, token: String, data: &RequestData) {
        self.activation_token(token, data.surface.as_ref());
    }
}

impl<A: App> SeatHandler for State<A> {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.globals.seats
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, seat: WlSeat) {
        self.add_seat(seat);
    }

    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: WlSeat,
        capability: Capability,
    ) {
        // Seats that existed when the runtime started never pass through `new_seat`.
        let index = self.add_seat(seat.clone());
        let Some(entry) = self.seats.get_mut(index) else {
            return;
        };
        match capability {
            Capability::Keyboard if entry.keyboard.is_none() => {
                let keyboard = self.globals.seats.get_keyboard_with_repeat(
                    qh,
                    &seat,
                    None,
                    self.loop_handle.clone(),
                    Box::new(|state, keyboard, event| {
                        if let Some(seat) = state.keyboard_seat(keyboard) {
                            state.key(seat, &event, true, true);
                        }
                    }),
                );
                match keyboard {
                    Ok(keyboard) => entry.keyboard = Some(keyboard),
                    Err(error) => log::warn!("could not use the keyboard: {error}"),
                }
                if entry.text_input.is_none()
                    && let Some(manager) = &self.globals.text_input
                {
                    entry.text_input = Some(TextInput::new(manager.get_text_input(&seat, qh, ())));
                }
            }
            Capability::Pointer if entry.pointer.is_none() => {
                let surface = self.globals.compositor.create_surface(qh);
                let pointer = self.globals.seats.get_pointer_with_theme(
                    qh,
                    &seat,
                    self.globals.shm.wl_shm(),
                    surface,
                    ThemeSpec::default(),
                );
                match pointer {
                    Ok(pointer) => entry.pointer = Some(pointer),
                    Err(error) => log::warn!("could not use the pointer: {error}"),
                }
            }
            Capability::Touch if entry.touch.is_none() => {
                match self.globals.seats.get_touch(qh, &seat) {
                    Ok(touch) => entry.touch = Some(touch),
                    Err(error) => log::warn!("could not use touch: {error}"),
                }
            }
            _ => {}
        }
    }

    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        seat: WlSeat,
        capability: Capability,
    ) {
        let Some(index) = self.seat_index(&seat) else {
            return;
        };
        let entry = &mut self.seats[index];
        match capability {
            Capability::Keyboard => {
                if let Some(keyboard) = entry.keyboard.take() {
                    keyboard.release();
                }
                if let Some(text_input) = entry.text_input.take() {
                    text_input.proxy.destroy();
                }
                entry.keys_down.clear();
                if let Some(id) = entry.keyboard_focus.take() {
                    self.refocus(id);
                }
            }
            Capability::Pointer => {
                entry.pointer = None;
                if let Some(id) = entry.pointer_focus.take() {
                    self.input(id, Input::PointerLeft);
                }
            }
            Capability::Touch => {
                if let Some(touch) = entry.touch.take() {
                    touch.release();
                }
                let mut windows: Vec<WindowId> =
                    entry.touch_focus.drain().map(|(_, id)| id).collect();
                windows.sort_unstable();
                windows.dedup();
                for id in windows {
                    self.input(id, Input::TouchCancel);
                }
            }
            _ => {}
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, seat: WlSeat) {
        let Some(index) = self.seat_index(&seat) else {
            return;
        };
        self.release_tools(index);
        let entry = self.seats.remove(index);
        self.active_seat = match self.active_seat {
            Some(active) if active == index => None,
            Some(active) if active > index => Some(active - 1),
            other => other,
        };
        if let Some(id) = entry.keyboard_focus {
            self.refocus(id);
        }
        if let Some(id) = entry.pointer_focus {
            self.input(id, Input::PointerLeft);
        }
        log::debug!("seat {index} removed");
    }
}

impl<A: App> KeyboardHandler for State<A> {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        keyboard: &WlKeyboard,
        surface: &WlSurface,
        _: u32,
        keys: &[u32],
        _: &[Keysym],
    ) {
        let (Some(seat), Some(id)) = (self.keyboard_seat(keyboard), self.window_for(surface))
        else {
            return;
        };
        let entry = &mut self.seats[seat];
        entry.keys_down = keys.to_vec();
        let previous = entry.keyboard_focus.replace(id);
        if let Some(previous) = previous
            && previous != id
        {
            self.refocus(previous);
        }
        self.refocus(id);
    }

    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        keyboard: &WlKeyboard,
        surface: &WlSurface,
        _: u32,
    ) {
        let (Some(seat), Some(id)) = (self.keyboard_seat(keyboard), self.window_for(surface))
        else {
            return;
        };
        let entry = &mut self.seats[seat];
        if entry.keyboard_focus == Some(id) {
            entry.keyboard_focus = None;
            entry.keys_down.clear();
        }
        self.refocus(id);
    }

    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        keyboard: &WlKeyboard,
        serial: u32,
        event: KeyEvent,
    ) {
        let Some(seat) = self.keyboard_seat(keyboard) else {
            return;
        };
        self.pressed_on(seat, serial);
        let entry = &mut self.seats[seat];
        let repeat = entry.keys_down.contains(&event.raw_code);
        if !repeat {
            entry.keys_down.push(event.raw_code);
        }
        self.key(seat, &event, true, repeat);
    }

    fn repeat_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        keyboard: &WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        if let Some(seat) = self.keyboard_seat(keyboard) {
            self.key(seat, &event, true, true);
        }
    }

    fn release_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        keyboard: &WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        let Some(seat) = self.keyboard_seat(keyboard) else {
            return;
        };
        self.seats[seat]
            .keys_down
            .retain(|code| *code != event.raw_code);
        self.key(seat, &event, false, false);
    }

    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        keyboard: &WlKeyboard,
        _: u32,
        modifiers: Modifiers,
        _: RawModifiers,
        _: u32,
    ) {
        let Some(seat) = self.keyboard_seat(keyboard) else {
            return;
        };
        let entry = &mut self.seats[seat];
        entry.modifiers = keyboard::modifiers(modifiers);
        let modifiers = entry.modifiers;
        if let Some(id) = entry.keyboard_focus {
            self.input(id, Input::Modifiers(modifiers));
        }
    }
}

impl<A: App> PointerHandler for State<A> {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        pointer: &WlPointer,
        events: &[PointerEvent],
    ) {
        let Some(seat) = self.pointer_seat(pointer) else {
            return;
        };
        for event in events {
            let Some(id) = self.window_for(&event.surface) else {
                continue;
            };
            match event.kind {
                PointerEventKind::Enter { .. } => {
                    if let Some(entry) = self.seats.get_mut(seat) {
                        entry.pointer_focus = Some(id);
                        entry.cursor = None;
                    }
                    self.input(id, position(event.position));
                }
                PointerEventKind::Leave { .. } => {
                    if let Some(entry) = self.seats.get_mut(seat)
                        && entry.pointer_focus == Some(id)
                    {
                        entry.pointer_focus = None;
                    }
                    self.input(id, Input::PointerLeft);
                }
                PointerEventKind::Motion { .. } => {
                    #[expect(
                        clippy::cast_possible_truncation,
                        reason = "surface coordinates are small logical positions"
                    )]
                    self.queue_pointer_motion(id, event.position.0 as f32, event.position.1 as f32);
                }
                PointerEventKind::Press { button, serial, .. } => {
                    self.pressed_on(seat, serial);
                    self.press(seat, id, pointer_button(button));
                }
                PointerEventKind::Release { button, .. } => {
                    self.release(seat, id, pointer_button(button));
                }
                PointerEventKind::Axis {
                    time,
                    horizontal,
                    vertical,
                    source,
                } => {
                    let scroll = axis_input(horizontal, vertical, source, time);
                    self.input(id, scroll);
                }
            }
        }
    }
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "Wayland axis deltas and discrete steps are small numbers"
)]
fn axis_input(
    horizontal: AxisScroll,
    vertical: AxisScroll,
    source: Option<wl_pointer::AxisSource>,
    time_ms: u32,
) -> Input {
    let scroll_source = match source {
        Some(wl_pointer::AxisSource::Finger) => ScrollSource::Finger,
        Some(wl_pointer::AxisSource::Wheel | wl_pointer::AxisSource::WheelTilt) | None => {
            ScrollSource::Wheel
        }
        Some(_) => ScrollSource::Continuous,
    };
    let (unit, delta_x, delta_y) = if scroll_source == ScrollSource::Wheel {
        if horizontal.value120 != 0 || vertical.value120 != 0 {
            (
                ScrollUnit::Lines,
                horizontal.value120 as f32 / 120.0,
                vertical.value120 as f32 / 120.0,
            )
        } else if horizontal.discrete != 0 || vertical.discrete != 0 {
            (
                ScrollUnit::Lines,
                horizontal.discrete as f32,
                vertical.discrete as f32,
            )
        } else {
            (
                ScrollUnit::Pixels,
                horizontal.absolute as f32,
                vertical.absolute as f32,
            )
        }
    } else {
        (
            ScrollUnit::Pixels,
            horizontal.absolute as f32,
            vertical.absolute as f32,
        )
    };
    Input::Scroll {
        delta_x,
        delta_y,
        unit,
        source: scroll_source,
        stop_x: horizontal.stop,
        stop_y: vertical.stop,
        time_ms,
    }
}

impl<A: App> TouchHandler for State<A> {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "touch surface coordinates are small logical positions"
    )]
    fn down(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        touch: &WlTouch,
        serial: u32,
        time: u32,
        surface: WlSurface,
        id: i32,
        position: (f64, f64),
    ) {
        let Some(seat) = self.touch_seat(touch) else {
            return;
        };
        self.pressed_on(seat, serial);
        let Some(window_id) = self.window_for(&surface) else {
            return;
        };
        if self.dismiss_popups_outside(window_id) {
            return;
        }
        if let Some(entry) = self.seats.get_mut(seat) {
            entry.touch_focus.insert(id, window_id);
        }
        self.input(
            window_id,
            Input::TouchDown {
                id,
                x: position.0 as f32,
                y: position.1 as f32,
                time_ms: time,
            },
        );
    }

    fn up(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        touch: &WlTouch,
        _: u32,
        time: u32,
        id: i32,
    ) {
        let window = self
            .touch_seat(touch)
            .and_then(|seat| self.seats.get_mut(seat))
            .and_then(|entry| entry.touch_focus.remove(&id));
        if let Some(window_id) = window {
            self.input(window_id, Input::TouchUp { id, time_ms: time });
        }
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "touch surface coordinates are small logical positions"
    )]
    fn motion(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        touch: &WlTouch,
        time: u32,
        id: i32,
        position: (f64, f64),
    ) {
        let window = self
            .touch_seat(touch)
            .and_then(|seat| self.seats.get(seat))
            .and_then(|entry| entry.touch_focus.get(&id).copied());
        if let Some(window_id) = window {
            self.queue_touch_motion(window_id, id, position.0 as f32, position.1 as f32, time);
        }
    }

    fn shape(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlTouch,
        _: i32,
        _: f64,
        _: f64,
    ) {
    }

    fn orientation(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlTouch, _: i32, _: f64) {}

    fn cancel(&mut self, _: &Connection, _: &QueueHandle<Self>, touch: &WlTouch) {
        let Some(seat) = self.touch_seat(touch) else {
            return;
        };
        let mut windows: Vec<WindowId> = self.seats[seat]
            .touch_focus
            .drain()
            .map(|(_, id)| id)
            .collect();
        windows.sort_unstable();
        windows.dedup();
        for window_id in windows {
            self.input(window_id, Input::TouchCancel);
        }
    }
}

impl<A: App> DataDeviceHandler for State<A> {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        device: &WlDataDevice,
        _: f64,
        _: f64,
        surface: &WlSurface,
    ) {
        let offer = self
            .data_device_seat(device)
            .and_then(|seat| self.seats.get(seat))
            .and_then(|entry| entry.data_device.as_ref())
            .and_then(|device| device.data().drag_offer());
        if let (Some(id), Some(offer)) = (self.window_for(surface), offer) {
            self.drag_entered(id, offer);
        }
    }

    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {
        self.drag_left();
    }

    fn motion(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice, _: f64, _: f64) {}

    fn selection(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {}

    fn drop_performed(&mut self, _: &Connection, _: &QueueHandle<Self>, device: &WlDataDevice) {
        let offer = self
            .data_device_seat(device)
            .and_then(|seat| self.seats.get(seat))
            .and_then(|entry| entry.data_device.as_ref())
            .and_then(|device| device.data().drag_offer());
        self.dropped(offer);
    }
}

impl<A: App> DataOfferHandler for State<A> {
    fn source_actions(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &mut DragOffer,
        _: DndAction,
    ) {
    }

    fn selected_action(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &mut DragOffer,
        _: DndAction,
    ) {
    }
}

impl<A: App> DataSourceHandler for State<A> {
    fn accept_mime(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlDataSource,
        _: Option<String>,
    ) {
    }

    fn send_request(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        source: &WlDataSource,
        mime: String,
        pipe: WritePipe,
    ) {
        let ours = self.seats.iter().any(|seat| {
            seat.copy_source
                .as_ref()
                .is_some_and(|ours| ours.inner() == source)
        });
        if ours
            && TEXT_MIMES.contains(&mime.as_str())
            && let Some(bytes) = self.transfers.clipboard.clone()
        {
            self.send(pipe, bytes);
        }
    }

    fn cancelled(&mut self, _: &Connection, _: &QueueHandle<Self>, source: &WlDataSource) {
        for seat in &mut self.seats {
            if seat
                .copy_source
                .as_ref()
                .is_some_and(|ours| ours.inner() == source)
            {
                seat.copy_source = None;
            }
        }
    }

    fn dnd_dropped(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource) {}

    fn dnd_finished(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource) {}

    fn action(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource, _: DndAction) {}
}

impl<A: App> PrimarySelectionDeviceHandler for State<A> {
    fn selection(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &ZwpPrimarySelectionDeviceV1,
    ) {
    }
}

impl<A: App> PrimarySelectionSourceHandler for State<A> {
    fn send_request(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        source: &ZwpPrimarySelectionSourceV1,
        mime: String,
        pipe: WritePipe,
    ) {
        let ours = self.seats.iter().any(|seat| {
            seat.primary_source
                .as_ref()
                .is_some_and(|ours| ours.inner() == source)
        });
        if ours
            && TEXT_MIMES.contains(&mime.as_str())
            && let Some(bytes) = self.transfers.primary.clone()
        {
            self.send(pipe, bytes);
        }
    }

    fn cancelled(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        source: &ZwpPrimarySelectionSourceV1,
    ) {
        for seat in &mut self.seats {
            if seat
                .primary_source
                .as_ref()
                .is_some_and(|ours| ours.inner() == source)
            {
                seat.primary_source = None;
            }
        }
    }
}

impl<A: App> ShmHandler for State<A> {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.globals.shm
    }
}

impl<A: App> ProvidesRegistryState for State<A> {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.globals.registry
    }

    registry_handlers![OutputState, SeatState];
}

delegate_compositor!(@<A: App> State<A>);
delegate_output!(@<A: App> State<A>);
delegate_shm!(@<A: App> State<A>);
delegate_seat!(@<A: App> State<A>);
delegate_keyboard!(@<A: App> State<A>);
delegate_pointer!(@<A: App> State<A>);
delegate_touch!(@<A: App> State<A>);
delegate_data_device!(@<A: App> State<A>);
delegate_primary_selection!(@<A: App> State<A>);
delegate_session_lock!(@<A: App> State<A>);
delegate_activation!(@<A: App> State<A>);
delegate_xdg_shell!(@<A: App> State<A>);
delegate_xdg_window!(@<A: App> State<A>);
delegate_xdg_popup!(@<A: App> State<A>);
delegate_layer!(@<A: App> State<A>);
delegate_registry!(@<A: App> State<A>);

impl<A: App> Dispatch<XdgToplevelIconManagerV1, ()> for State<A> {
    fn event(
        state: &mut Self,
        _: &XdgToplevelIconManagerV1,
        event: xdg_toplevel_icon_manager_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(IconManager { sizes, pending, .. }) = &mut state.globals.icons else {
            return;
        };
        match event {
            xdg_toplevel_icon_manager_v1::Event::IconSize { size } => pending.push(size),
            xdg_toplevel_icon_manager_v1::Event::Done => {
                let changed = *sizes != *pending;
                *sizes = std::mem::take(pending);
                log::debug!("the compositor prefers icon sizes {sizes:?}");
                if changed {
                    state.resend_icons();
                }
            }
            _ => {}
        }
    }
}

impl<A: App> Dispatch<XdgToplevelIconV1, ()> for State<A> {
    fn event(
        _: &mut Self,
        _: &XdgToplevelIconV1,
        _: <XdgToplevelIconV1 as wayland_client::Proxy>::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl<A: App> Dispatch<WlBuffer, ()> for State<A> {
    fn event(
        _: &mut Self,
        _: &WlBuffer,
        _: <WlBuffer as wayland_client::Proxy>::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl<A: App> Dispatch<WpFractionalScaleManagerV1, ()> for State<A> {
    fn event(
        _: &mut Self,
        _: &WpFractionalScaleManagerV1,
        _: <WpFractionalScaleManagerV1 as wayland_client::Proxy>::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl<A: App> Dispatch<WpFractionalScaleV1, WindowId> for State<A> {
    fn event(
        state: &mut Self,
        _: &WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        id: &WindowId,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            state.set_scale(*id, Scale::Fractional(scale));
        }
    }
}

impl<A: App> Dispatch<WpViewporter, ()> for State<A> {
    fn event(
        _: &mut Self,
        _: &WpViewporter,
        _: <WpViewporter as wayland_client::Proxy>::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl<A: App> Dispatch<WpViewport, ()> for State<A> {
    fn event(
        _: &mut Self,
        _: &WpViewport,
        _: <WpViewport as wayland_client::Proxy>::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl<A: App> Dispatch<ZwpTextInputManagerV3, ()> for State<A> {
    fn event(
        _: &mut Self,
        _: &ZwpTextInputManagerV3,
        _: <ZwpTextInputManagerV3 as wayland_client::Proxy>::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl<A: App> Dispatch<ZwpTextInputV3, ()> for State<A> {
    fn event(
        state: &mut Self,
        proxy: &ZwpTextInputV3,
        event: zwp_text_input_v3::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(seat) = state.seats.iter().position(|seat| {
            seat.text_input
                .as_ref()
                .is_some_and(|text_input| text_input.proxy == *proxy)
        }) else {
            return;
        };
        let window = match &event {
            zwp_text_input_v3::Event::Enter { surface } => state.window_for(surface),
            _ => None,
        };
        let Some(text_input) = state.seats[seat].text_input.as_mut() else {
            return;
        };
        match event {
            zwp_text_input_v3::Event::Enter { .. } => text_input.entered(window),
            zwp_text_input_v3::Event::Leave { .. } => {
                if let Some(id) = text_input.left() {
                    state.input(id, Input::Preedit(String::new()));
                }
            }
            zwp_text_input_v3::Event::PreeditString { text, .. } => text_input.preedit = text,
            zwp_text_input_v3::Event::CommitString { text } => text_input.commit = text,
            zwp_text_input_v3::Event::Done { .. } => state.text_input_done(seat),
            _ => {}
        }
    }
}

impl<A: App> Dispatch<ExtBackgroundEffectManagerV1, ()> for State<A> {
    fn event(
        _: &mut Self,
        _: &ExtBackgroundEffectManagerV1,
        _: <ExtBackgroundEffectManagerV1 as wayland_client::Proxy>::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl<A: App> Dispatch<ExtBackgroundEffectSurfaceV1, ()> for State<A> {
    fn event(
        _: &mut Self,
        _: &ExtBackgroundEffectSurfaceV1,
        _: <ExtBackgroundEffectSurfaceV1 as wayland_client::Proxy>::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
