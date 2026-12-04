//! The Wayland event handlers: smithay-client-toolkit's handler traits and the protocols it does
//! not cover.
use super::{IconManager, State, TextInput, keyboard, surface::Scale};
use crate::{
    app::App,
    event::{Input, PointerButton},
    settings::WindowId,
};
use smithay_client_toolkit::{
    compositor::CompositorHandler,
    delegate_compositor, delegate_keyboard, delegate_layer, delegate_output, delegate_pointer,
    delegate_registry, delegate_seat, delegate_shm, delegate_xdg_popup, delegate_xdg_shell,
    delegate_xdg_window,
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        Capability, SeatHandler, SeatState,
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers},
        pointer::{PointerEvent, PointerEventKind, PointerHandler, ThemeSpec},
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
        wl_buffer::WlBuffer, wl_keyboard::WlKeyboard, wl_output::WlOutput, wl_pointer::WlPointer,
        wl_seat::WlSeat, wl_surface::WlSurface,
    },
};
use wayland_protocols::{
    wp::{
        fractional_scale::v1::client::{
            wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
            wp_fractional_scale_v1::{self, WpFractionalScaleV1},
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

    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlOutput) {}

    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlOutput) {}

    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlOutput) {}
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
            self.close(id);
        }
    }
}

impl<A: App> LayerShellHandler for State<A> {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        if let Some(id) = self.window_for(layer.wl_surface()) {
            log::debug!("window {id} removed by the compositor");
            self.close(id);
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

impl<A: App> SeatHandler for State<A> {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.globals.seats
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, seat: WlSeat) {
        if self.seat.handle.is_none() {
            self.seat.handle = Some(seat);
        }
    }

    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: WlSeat,
        capability: Capability,
    ) {
        // Seats that existed when the runtime started never pass through `new_seat`.
        if self.seat.handle.is_none() {
            self.seat.handle = Some(seat.clone());
        }
        if self.seat.handle.as_ref() != Some(&seat) {
            return;
        }
        match capability {
            Capability::Keyboard if self.seat.keyboard.is_none() => {
                let keyboard = self.globals.seats.get_keyboard_with_repeat(
                    qh,
                    &seat,
                    None,
                    self.loop_handle.clone(),
                    Box::new(|state, _, event| state.key(&event, true, true)),
                );
                match keyboard {
                    Ok(keyboard) => self.seat.keyboard = Some(keyboard),
                    Err(error) => log::warn!("could not use the keyboard: {error}"),
                }
                if self.seat.text_input.is_none()
                    && let Some(manager) = &self.globals.text_input
                {
                    self.seat.text_input = Some(TextInput {
                        proxy: manager.get_text_input(&seat, qh, ()),
                        focus: None,
                        enabled: false,
                        area: None,
                        preedit: None,
                        commit: None,
                    });
                }
            }
            Capability::Pointer if self.seat.pointer.is_none() => {
                let surface = self.globals.compositor.create_surface(qh);
                let pointer = self.globals.seats.get_pointer_with_theme(
                    qh,
                    &seat,
                    self.globals.shm.wl_shm(),
                    surface,
                    ThemeSpec::default(),
                );
                match pointer {
                    Ok(pointer) => self.seat.pointer = Some(pointer),
                    Err(error) => log::warn!("could not use the pointer: {error}"),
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
        if self.seat.handle.as_ref() != Some(&seat) {
            return;
        }
        match capability {
            Capability::Keyboard => {
                if let Some(keyboard) = self.seat.keyboard.take() {
                    keyboard.release();
                }
                if let Some(text_input) = self.seat.text_input.take() {
                    text_input.proxy.destroy();
                }
                if let Some(id) = self.seat.keyboard_focus.take() {
                    self.focus(id, false);
                }
            }
            Capability::Pointer => {
                self.seat.pointer = None;
                if let Some(id) = self.seat.pointer_focus.take() {
                    self.input(id, Input::PointerLeft);
                }
            }
            _ => {}
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, seat: WlSeat) {
        if self.seat.handle.as_ref() == Some(&seat) {
            self.seat = super::Seat::default();
        }
    }
}

impl<A: App> State<A> {
    /// A key went down, repeated or went up in the focused window, or in the menu open over
    /// it.
    fn key(&mut self, event: &KeyEvent, pressed: bool, repeat: bool) {
        let Some(focused) = self.seat.keyboard_focus else {
            return;
        };
        let id = self.key_target(focused);
        let event = keyboard::key_event(event, pressed, repeat, self.seat.modifiers);
        self.input(id, Input::Key(event));
    }
}

impl<A: App> KeyboardHandler for State<A> {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        surface: &WlSurface,
        _: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
        let Some(id) = self.window_for(surface) else {
            return;
        };
        if let Some(previous) = self.seat.keyboard_focus.replace(id)
            && previous != id
        {
            self.focus(previous, false);
        }
        self.focus(id, true);
    }

    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        surface: &WlSurface,
        _: u32,
    ) {
        let Some(id) = self.window_for(surface) else {
            return;
        };
        if self.seat.keyboard_focus == Some(id) {
            self.seat.keyboard_focus = None;
        }
        self.focus(id, false);
    }

    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        serial: u32,
        event: KeyEvent,
    ) {
        self.seat.serial = Some(serial);
        self.key(&event, true, false);
    }

    fn repeat_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        self.key(&event, true, true);
    }

    fn release_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        self.key(&event, false, false);
    }

    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        modifiers: Modifiers,
        _: RawModifiers,
        _: u32,
    ) {
        self.seat.modifiers = keyboard::modifiers(modifiers);
        if let Some(id) = self.seat.keyboard_focus {
            self.input(id, Input::Modifiers(self.seat.modifiers));
        }
    }
}

impl<A: App> PointerHandler for State<A> {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlPointer,
        events: &[PointerEvent],
    ) {
        for event in events {
            let Some(id) = self.window_for(&event.surface) else {
                continue;
            };
            match event.kind {
                PointerEventKind::Enter { .. } => {
                    self.seat.pointer_focus = Some(id);
                    self.seat.cursor = None;
                    self.input(id, position(event.position));
                }
                PointerEventKind::Leave { .. } => {
                    if self.seat.pointer_focus == Some(id) {
                        self.seat.pointer_focus = None;
                    }
                    self.input(id, Input::PointerLeft);
                }
                PointerEventKind::Motion { .. } => self.input(id, position(event.position)),
                PointerEventKind::Press { button, serial, .. } => {
                    self.seat.serial = Some(serial);
                    self.press(id, pointer_button(button));
                }
                PointerEventKind::Release { button, .. } => {
                    self.release(id, pointer_button(button));
                }
                PointerEventKind::Axis { .. } => {}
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
        _: &ZwpTextInputV3,
        event: zwp_text_input_v3::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwp_text_input_v3::Event::Enter { surface } => {
                let id = state.window_for(&surface);
                if let Some(text_input) = &mut state.seat.text_input {
                    text_input.focus = id;
                    text_input.enabled = false;
                    text_input.area = None;
                }
            }
            zwp_text_input_v3::Event::Leave { .. } => {
                if let Some(text_input) = &mut state.seat.text_input {
                    let focus = text_input.focus.take();
                    if text_input.enabled {
                        text_input.enabled = false;
                        text_input.proxy.disable();
                        text_input.proxy.commit();
                    }
                    if let Some(id) = focus {
                        state.input(id, Input::Preedit(String::new()));
                    }
                }
            }
            zwp_text_input_v3::Event::PreeditString { text, .. } => {
                if let Some(text_input) = &mut state.seat.text_input {
                    text_input.preedit = text;
                }
            }
            zwp_text_input_v3::Event::CommitString { text } => {
                if let Some(text_input) = &mut state.seat.text_input {
                    text_input.commit = text;
                }
            }
            zwp_text_input_v3::Event::Done { .. } => state.text_input_done(),
            _ => {}
        }
    }
}
