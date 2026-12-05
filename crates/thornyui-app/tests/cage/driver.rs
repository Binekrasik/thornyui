//! A Wayland client that plays the user: virtual devices, output configuration and toplevel
//! control.
use super::TIMEOUT;
use std::{
    collections::HashMap,
    fs::File,
    os::{fd::AsFd, unix::net::UnixDatagram},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle,
    backend::ObjectId,
    delegate_noop, event_created_child,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_pointer, wl_registry, wl_seat::WlSeat},
};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{
    zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1,
    zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1,
};
use wayland_protocols_wlr::{
    foreign_toplevel::v1::client::{
        zwlr_foreign_toplevel_handle_v1::{self, ZwlrForeignToplevelHandleV1},
        zwlr_foreign_toplevel_manager_v1::{self, ZwlrForeignToplevelManagerV1},
    },
    output_management::v1::client::{
        zwlr_output_configuration_head_v1::ZwlrOutputConfigurationHeadV1,
        zwlr_output_configuration_v1::{self, ZwlrOutputConfigurationV1},
        zwlr_output_head_v1::{self, ZwlrOutputHeadV1},
        zwlr_output_manager_v1::{self, ZwlrOutputManagerV1},
        zwlr_output_mode_v1::{self, ZwlrOutputModeV1},
    },
    virtual_pointer::v1::client::{
        zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1,
        zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1,
    },
};

pub(super) const KEY_ESC: u32 = 1;
pub(super) const KEY_BACKSPACE: u32 = 14;
pub(super) const KEY_TAB: u32 = 15;
pub(super) const KEY_ENTER: u32 = 28;
pub(super) const KEY_SPACE: u32 = 57;
pub(super) const KEY_HOME: u32 = 102;
pub(super) const KEY_UP: u32 = 103;
pub(super) const KEY_LEFT: u32 = 105;
pub(super) const KEY_END: u32 = 107;
pub(super) const KEY_DOWN: u32 = 108;
pub(super) const KEY_DELETE: u32 = 111;
const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const BTN_STYLUS: u32 = 0x14b;
const SHIFT_MASK: u32 = 1;
const CTRL_MASK: u32 = 4;
const XKB_V1: u32 = 1;
/// Sub-pixel steps per logical pixel in absolute pointer motion.
const PRECISION: f64 = 10.0;

const KEYMAP: &str = "xkb_keymap {
    xkb_keycodes { include \"evdev+aliases(qwerty)\" };
    xkb_types { include \"complete\" };
    xkb_compat { include \"complete\" };
    xkb_symbols { include \"pc+us+inet(evdev)\" };
};\n\0";

/// The evdev key code for `character` on a US layout, and whether it needs Shift.
pub(super) fn key_for(character: char) -> Option<(u32, bool)> {
    const ROWS: [(&str, u32); 4] = [
        ("1234567890", 2),
        ("qwertyuiop", 16),
        ("asdfghjkl", 30),
        ("zxcvbnm", 44),
    ];
    let lower = character.to_ascii_lowercase();
    let shift = character.is_ascii_uppercase();
    for (row, first) in ROWS {
        if let Some(index) = row.find(lower) {
            return Some((first + u32::try_from(index).ok()?, shift));
        }
    }
    match character {
        ' ' => Some((KEY_SPACE, false)),
        '.' => Some((52, false)),
        '>' => Some((52, true)),
        ',' => Some((51, false)),
        '!' => Some((2, true)),
        '-' => Some((12, false)),
        _ => None,
    }
}

struct Head {
    proxy: ZwlrOutputHeadV1,
    current_mode: Option<ObjectId>,
    scale: f64,
}

struct Toplevel {
    handle: ZwlrForeignToplevelHandleV1,
    title: String,
    app_id: String,
}

#[derive(Default)]
pub(super) struct State {
    heads: Vec<Head>,
    modes: HashMap<ObjectId, (i32, i32)>,
    serial: Option<u32>,
    configured: Option<Result<(), &'static str>>,
    toplevels: Vec<Toplevel>,
}

pub(super) struct Driver {
    queue: EventQueue<State>,
    state: State,
    seat: WlSeat,
    pointer: ZwlrVirtualPointerV1,
    keyboards: ZwpVirtualKeyboardManagerV1,
    keyboard: Option<ZwpVirtualKeyboardV1>,
    outputs: ZwlrOutputManagerV1,
    keymap: PathBuf,
    touch_sock: PathBuf,
    /// Sends to the virtual touchscreen and the virtual pen.
    touch_dgram: UnixDatagram,
    tablet_sock: PathBuf,
    /// Whether the virtual pen's tip is down.
    pen_down: bool,
    time: u32,
    /// The interfaces of the compositor's globals.
    interfaces: Vec<String>,
}

impl Driver {
    pub(super) fn connect(socket: &Path, runtime_dir: &Path) -> Result<Self, String> {
        let stream = std::os::unix::net::UnixStream::connect(socket)
            .map_err(|e| format!("could not connect to cage: {e}"))?;
        let connection = Connection::from_socket(stream).map_err(|e| e.to_string())?;
        let (globals, queue) =
            registry_queue_init::<State>(&connection).map_err(|e| e.to_string())?;
        let qh = queue.handle();
        let bind_error = |e: wayland_client::globals::BindError| {
            format!("cage lacks a protocol the test needs: {e}")
        };
        let seat: WlSeat = globals.bind(&qh, 1..=7, ()).map_err(bind_error)?;
        let pointers: ZwlrVirtualPointerManagerV1 =
            globals.bind(&qh, 1..=2, ()).map_err(bind_error)?;
        let keyboards: ZwpVirtualKeyboardManagerV1 =
            globals.bind(&qh, 1..=1, ()).map_err(bind_error)?;
        let outputs: ZwlrOutputManagerV1 = globals.bind(&qh, 1..=4, ()).map_err(bind_error)?;
        let _toplevels: ZwlrForeignToplevelManagerV1 =
            globals.bind(&qh, 1..=3, ()).map_err(bind_error)?;
        let interfaces = globals
            .contents()
            .with_list(|list| list.iter().map(|global| global.interface.clone()).collect());
        let pointer = pointers.create_virtual_pointer(Some(&seat), &qh, ());
        let touch_dgram = UnixDatagram::unbound().map_err(|e| e.to_string())?;
        let mut driver = Self {
            queue,
            state: State::default(),
            seat,
            pointer,
            keyboards,
            keyboard: None,
            outputs,
            keymap: runtime_dir.join("keymap.xkb"),
            touch_sock: runtime_dir.join("touch.sock"),
            touch_dgram,
            tablet_sock: runtime_dir.join("tablet.sock"),
            pen_down: false,
            time: 1,
            interfaces,
        };
        driver.sync()?;
        driver.sync()?;
        Ok(driver)
    }

    fn sync(&mut self) -> Result<(), String> {
        self.time += 10;
        self.queue
            .roundtrip(&mut self.state)
            .map(drop)
            .map_err(|e| format!("lost the connection to cage: {e}"))
    }

    /// The title of the toplevel with `app_id`.
    pub(super) fn toplevel(&mut self, app_id: &str) -> Result<String, String> {
        self.sync()?;
        self.state
            .toplevels
            .iter()
            .find(|toplevel| toplevel.app_id == app_id)
            .map(|toplevel| toplevel.title.clone())
            .ok_or_else(|| format!("no window with app ID {app_id:?}"))
    }

    /// Whether the compositor offers the protocol `interface`.
    pub(super) fn offers(&self, interface: &str) -> bool {
        self.interfaces.iter().any(|offered| offered == interface)
    }

    /// Waits for the toplevel with `app_id` to have the title `title`.
    pub(super) fn wait_title(&mut self, app_id: &str, title: &str) -> Result<(), String> {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            match self.toplevel(app_id) {
                Ok(current) if current == title => return Ok(()),
                Ok(current) if Instant::now() > deadline => {
                    return Err(format!(
                        "the compositor sees the title {current:?} for {app_id:?}, not {title:?}"
                    ));
                }
                Err(error) if Instant::now() > deadline => return Err(error),
                _ => std::thread::sleep(Duration::from_millis(20)),
            }
        }
    }

    /// Whether a toplevel with `app_id` is open.
    pub(super) fn has_toplevel(&mut self, app_id: &str) -> Result<bool, String> {
        self.sync()?;
        Ok(self
            .state
            .toplevels
            .iter()
            .any(|toplevel| toplevel.app_id == app_id))
    }

    pub(super) fn close(&mut self, app_id: &str) -> Result<(), String> {
        self.sync()?;
        let toplevel = self
            .state
            .toplevels
            .iter()
            .find(|toplevel| toplevel.app_id == app_id)
            .ok_or_else(|| format!("no window with app ID {app_id:?}"))?;
        toplevel.handle.close();
        self.sync()
    }

    pub(super) fn attach_keyboard(&mut self) -> Result<(), String> {
        std::fs::write(&self.keymap, KEYMAP).map_err(|e| e.to_string())?;
        let file = File::open(&self.keymap).map_err(|e| e.to_string())?;
        let keyboard = self
            .keyboards
            .create_virtual_keyboard(&self.seat, &self.queue.handle(), ());
        keyboard.keymap(
            XKB_V1,
            file.as_fd(),
            u32::try_from(KEYMAP.len()).map_err(|e| e.to_string())?,
        );
        self.keyboard = Some(keyboard);
        self.sync()
    }

    /// Presses and releases `code`, holding Shift if asked.
    pub(super) fn tap(&mut self, code: u32, shift: bool) -> Result<(), String> {
        self.tap_mods(code, shift, false)
    }

    /// Presses and releases `code`, holding Shift and/or Ctrl.
    pub(super) fn tap_mods(&mut self, code: u32, shift: bool, ctrl: bool) -> Result<(), String> {
        let keyboard = self.keyboard.as_ref().ok_or("no keyboard attached")?;
        let mask = if shift { SHIFT_MASK } else { 0 } | if ctrl { CTRL_MASK } else { 0 };
        if mask != 0 {
            keyboard.modifiers(mask, 0, 0, 0);
        }
        keyboard.key(self.time, code, 1);
        keyboard.key(self.time + 1, code, 0);
        if mask != 0 {
            keyboard.modifiers(0, 0, 0, 0);
        }
        self.sync()
    }

    /// Holds `code` down for `held`, then releases it.
    pub(super) fn hold(&mut self, code: u32, held: Duration) -> Result<(), String> {
        let keyboard = self.keyboard.as_ref().ok_or("no keyboard attached")?;
        keyboard.key(self.time, code, 1);
        self.sync()?;
        std::thread::sleep(held);
        let keyboard = self.keyboard.as_ref().ok_or("no keyboard attached")?;
        keyboard.key(self.time + 1, code, 0);
        self.sync()
    }

    /// Presses and releases the key for `character` with Shift and/or Ctrl held.
    pub(super) fn tap_char_mods(
        &mut self,
        character: char,
        shift: bool,
        ctrl: bool,
    ) -> Result<(), String> {
        let (code, needs_shift) =
            key_for(character).ok_or_else(|| format!("cannot type {character:?}"))?;
        self.tap_mods(code, shift || needs_shift, ctrl)
    }

    pub(super) fn type_text(&mut self, text: &str) -> Result<(), String> {
        for character in text.chars() {
            let (code, shift) =
                key_for(character).ok_or_else(|| format!("cannot type {character:?}"))?;
            self.tap(code, shift)?;
        }
        Ok(())
    }

    /// The output layout's size in logical pixels.
    fn layout_size(&self) -> Result<(f64, f64), String> {
        let head = self.state.heads.first().ok_or("cage reports no output")?;
        let mode = head
            .current_mode
            .as_ref()
            .and_then(|mode| self.state.modes.get(mode))
            .ok_or("the output has no current mode")?;
        Ok((
            f64::from(mode.0) / head.scale,
            f64::from(mode.1) / head.scale,
        ))
    }

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "positions are small, positive logical coordinates"
    )]
    pub(super) fn move_to(&mut self, x: f64, y: f64) -> Result<(), String> {
        let (width, height) = self.layout_size()?;
        let step = |value: f64| (value * PRECISION).round() as u32;
        self.pointer
            .motion_absolute(self.time, step(x), step(y), step(width), step(height));
        self.pointer.frame();
        self.sync()
    }

    fn button_code(&mut self, code: u32, pressed: bool) -> Result<(), String> {
        let state = if pressed {
            wl_pointer::ButtonState::Pressed
        } else {
            wl_pointer::ButtonState::Released
        };
        self.pointer.button(self.time, code, state);
        self.pointer.frame();
        self.sync()
    }

    pub(super) fn button(&mut self, pressed: bool) -> Result<(), String> {
        self.button_code(BTN_LEFT, pressed)
    }

    pub(super) fn click(&mut self) -> Result<(), String> {
        self.button(true)?;
        self.button(false)
    }

    /// Moves the pointer to `(x, y)` and clicks there.
    pub(super) fn click_at(&mut self, (x, y): (f64, f64)) -> Result<(), String> {
        self.move_to(x, y)?;
        self.click()
    }

    pub(super) fn right_click(&mut self) -> Result<(), String> {
        self.button_code(BTN_RIGHT, true)?;
        self.button_code(BTN_RIGHT, false)
    }

    /// Drags the pointer with the left button held from `from` to `to` in `steps` increments.
    pub(super) fn drag(
        &mut self,
        from: (f64, f64),
        to: (f64, f64),
        steps: usize,
    ) -> Result<(), String> {
        let steps = steps.max(1);
        self.move_to(from.0, from.1)?;
        self.button(true)?;
        for step in 1..=steps {
            #[expect(clippy::cast_precision_loss, reason = "small step counts")]
            let t = step as f64 / steps as f64;
            self.move_to(from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t)?;
        }
        self.button(false)
    }

    /// Sends a mouse wheel detent (`steps` > 0 scrolls down / right).
    pub(super) fn wheel(&mut self, axis: wl_pointer::Axis, steps: i32) -> Result<(), String> {
        self.pointer.axis_source(wl_pointer::AxisSource::Wheel);
        self.pointer
            .axis_discrete(self.time, axis, f64::from(steps) * 15.0, steps);
        self.pointer.frame();
        self.sync()
    }

    /// Sends a sequence of smooth finger/trackpad pixel deltas, optionally ending with `axis_stop`.
    pub(super) fn trackpad_scroll(
        &mut self,
        axis: wl_pointer::Axis,
        deltas: &[f64],
        stop: bool,
    ) -> Result<(), String> {
        for &delta in deltas {
            self.pointer.axis_source(wl_pointer::AxisSource::Finger);
            self.pointer.axis(self.time, axis, delta);
            self.pointer.frame();
            self.sync()?;
            std::thread::sleep(Duration::from_millis(12));
        }
        if stop {
            self.pointer.axis_source(wl_pointer::AxisSource::Finger);
            self.pointer.axis_stop(self.time, axis);
            self.pointer.frame();
            self.sync()?;
        }
        Ok(())
    }

    fn send_touch(&self, message: &str) -> Result<(), String> {
        self.touch_dgram
            .send_to(message.as_bytes(), &self.touch_sock)
            .map(drop)
            .map_err(|e| format!("could not send virtual touch {message:?}: {e}"))
    }

    pub(super) fn touch_down(&mut self, id: i32, (x, y): (f64, f64)) -> Result<(), String> {
        let (width, height) = self.layout_size()?;
        let (nx, ny) = (x / width, y / height);
        self.send_touch(&format!("D {id} {nx:.6} {ny:.6} {}", self.time))?;
        self.send_touch("F")?;
        self.sync()
    }

    pub(super) fn touch_motion(&mut self, id: i32, (x, y): (f64, f64)) -> Result<(), String> {
        let (width, height) = self.layout_size()?;
        let (nx, ny) = (x / width, y / height);
        self.send_touch(&format!("M {id} {nx:.6} {ny:.6} {}", self.time))?;
        self.send_touch("F")?;
        self.sync()
    }

    pub(super) fn touch_up(&mut self, id: i32) -> Result<(), String> {
        self.send_touch(&format!("U {id} {}", self.time))?;
        self.send_touch("F")?;
        self.sync()
    }

    pub(super) fn touch_tap(&mut self, pos: (f64, f64)) -> Result<(), String> {
        self.touch_down(0, pos)?;
        std::thread::sleep(Duration::from_millis(15));
        self.touch_up(0)
    }

    pub(super) fn touch_drag(
        &mut self,
        id: i32,
        from: (f64, f64),
        to: (f64, f64),
        steps: usize,
        release: bool,
    ) -> Result<(), String> {
        let steps = steps.max(1);
        self.touch_down(id, from)?;
        for step in 1..=steps {
            std::thread::sleep(Duration::from_millis(12));
            #[expect(clippy::cast_precision_loss, reason = "small step counts")]
            let t = step as f64 / steps as f64;
            self.touch_motion(
                id,
                (from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t),
            )?;
        }
        if release {
            std::thread::sleep(Duration::from_millis(8));
            self.touch_up(id)?;
        }
        Ok(())
    }

    fn send_pen(&mut self, message: &str) -> Result<(), String> {
        self.touch_dgram
            .send_to(message.as_bytes(), &self.tablet_sock)
            .map(drop)
            .map_err(|e| format!("could not send virtual pen {message:?}: {e}"))?;
        self.sync()
    }

    /// Moves the virtual pen to `(x, y)` in layout coordinates, bringing it into range of the
    /// surface there. It presses lightly while the tip is down and tilts a little.
    pub(super) fn pen_move(&mut self, (x, y): (f64, f64)) -> Result<(), String> {
        let pressure = if self.pen_down { 0.6 } else { 0.0 };
        self.send_pen(&format!("M {x:.3} {y:.3} {pressure} 12 -8"))
    }

    pub(super) fn pen_down(&mut self) -> Result<(), String> {
        self.pen_down = true;
        self.send_pen("D")
    }

    pub(super) fn pen_up(&mut self) -> Result<(), String> {
        self.pen_down = false;
        self.send_pen("U")
    }

    /// Presses or releases the pen's first barrel button.
    pub(super) fn pen_barrel(&mut self, pressed: bool) -> Result<(), String> {
        self.send_pen(&format!("B {BTN_STYLUS} {}", u8::from(pressed)))
    }

    /// Takes the pen out of range.
    pub(super) fn pen_out(&mut self) -> Result<(), String> {
        self.send_pen("O")
    }

    /// Hovers the pen over `pos`, then touches the tip down there and lifts it.
    pub(super) fn pen_tap(&mut self, pos: (f64, f64)) -> Result<(), String> {
        self.pen_move(pos)?;
        self.pen_down()?;
        std::thread::sleep(Duration::from_millis(15));
        self.pen_up()
    }

    /// Hovers the pen over `from`, puts the tip down and draws it to `to` in `steps` increments,
    /// lifting it at the end when `release` is set.
    pub(super) fn pen_drag(
        &mut self,
        from: (f64, f64),
        to: (f64, f64),
        steps: usize,
        release: bool,
    ) -> Result<(), String> {
        let steps = steps.max(1);
        self.pen_move(from)?;
        self.pen_down()?;
        for step in 1..=steps {
            std::thread::sleep(Duration::from_millis(12));
            #[expect(clippy::cast_precision_loss, reason = "small step counts")]
            let t = step as f64 / steps as f64;
            self.pen_move((from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t))?;
        }
        if release {
            std::thread::sleep(Duration::from_millis(8));
            self.pen_up()?;
        }
        Ok(())
    }

    /// Applies a new scale and/or custom mode to the only output, refreshing at the backend's
    /// default rate.
    pub(super) fn configure_output(
        &mut self,
        scale: Option<f64>,
        mode: Option<(i32, i32)>,
    ) -> Result<(), String> {
        self.configure_output_at(scale, mode.map(|(width, height)| (width, height, 0)))
    }

    /// Applies a new scale and/or custom mode, as width, height and refresh rate in mHz, to the
    /// only output.
    pub(super) fn configure_output_at(
        &mut self,
        scale: Option<f64>,
        mode: Option<(i32, i32, i32)>,
    ) -> Result<(), String> {
        self.sync()?;
        let serial = self
            .state
            .serial
            .ok_or("cage sent no output configuration")?;
        let head = &self
            .state
            .heads
            .first()
            .ok_or("cage reports no output")?
            .proxy;
        let qh = self.queue.handle();
        let configuration = self.outputs.create_configuration(serial, &qh, ());
        let head = configuration.enable_head(head, &qh, ());
        if let Some(scale) = scale {
            head.set_scale(scale);
        }
        if let Some((width, height, refresh)) = mode {
            head.set_custom_mode(width, height, refresh);
        }
        self.state.configured = None;
        configuration.apply();
        for _ in 0..100 {
            self.sync()?;
            if let Some(result) = self.state.configured.take() {
                configuration.destroy();
                self.sync()?;
                return result.map_err(|reason| format!("the output configuration {reason}"));
            }
        }
        Err("cage never answered the output configuration".to_owned())
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(State: ignore WlSeat);
delegate_noop!(State: ZwlrVirtualPointerManagerV1);
delegate_noop!(State: ZwlrVirtualPointerV1);
delegate_noop!(State: ZwpVirtualKeyboardManagerV1);
delegate_noop!(State: ZwpVirtualKeyboardV1);
delegate_noop!(State: ZwlrOutputConfigurationHeadV1);

impl Dispatch<ZwlrOutputManagerV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ZwlrOutputManagerV1,
        event: zwlr_output_manager_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_output_manager_v1::Event::Head { head } => state.heads.push(Head {
                proxy: head,
                current_mode: None,
                scale: 1.0,
            }),
            zwlr_output_manager_v1::Event::Done { serial } => state.serial = Some(serial),
            _ => {}
        }
    }

    event_created_child!(State, ZwlrOutputManagerV1, [
        zwlr_output_manager_v1::EVT_HEAD_OPCODE => (ZwlrOutputHeadV1, ()),
    ]);
}

impl Dispatch<ZwlrOutputHeadV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &ZwlrOutputHeadV1,
        event: zwlr_output_head_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(index) = state.heads.iter().position(|head| &head.proxy == proxy) else {
            return;
        };
        match event {
            zwlr_output_head_v1::Event::CurrentMode { mode } => {
                state.heads[index].current_mode = Some(mode.id());
            }
            zwlr_output_head_v1::Event::Scale { scale } => state.heads[index].scale = scale,
            zwlr_output_head_v1::Event::Finished => {
                state.heads.remove(index);
            }
            _ => {}
        }
    }

    event_created_child!(State, ZwlrOutputHeadV1, [
        zwlr_output_head_v1::EVT_MODE_OPCODE => (ZwlrOutputModeV1, ()),
    ]);
}

impl Dispatch<ZwlrOutputModeV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &ZwlrOutputModeV1,
        event: zwlr_output_mode_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_output_mode_v1::Event::Size { width, height } => {
                state.modes.insert(proxy.id(), (width, height));
            }
            zwlr_output_mode_v1::Event::Finished => {
                state.modes.remove(&proxy.id());
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwlrOutputConfigurationV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ZwlrOutputConfigurationV1,
        event: zwlr_output_configuration_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        state.configured = Some(match event {
            zwlr_output_configuration_v1::Event::Succeeded => Ok(()),
            zwlr_output_configuration_v1::Event::Failed => Err("failed"),
            zwlr_output_configuration_v1::Event::Cancelled => Err("was cancelled"),
            _ => return,
        });
    }
}

impl Dispatch<ZwlrForeignToplevelManagerV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ZwlrForeignToplevelManagerV1,
        event: zwlr_foreign_toplevel_manager_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwlr_foreign_toplevel_manager_v1::Event::Toplevel { toplevel } = event {
            state.toplevels.push(Toplevel {
                handle: toplevel,
                title: String::new(),
                app_id: String::new(),
            });
        }
    }

    event_created_child!(State, ZwlrForeignToplevelManagerV1, [
        zwlr_foreign_toplevel_manager_v1::EVT_TOPLEVEL_OPCODE => (ZwlrForeignToplevelHandleV1, ()),
    ]);
}

impl Dispatch<ZwlrForeignToplevelHandleV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &ZwlrForeignToplevelHandleV1,
        event: zwlr_foreign_toplevel_handle_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(index) = state
            .toplevels
            .iter()
            .position(|toplevel| &toplevel.handle == proxy)
        else {
            return;
        };
        match event {
            zwlr_foreign_toplevel_handle_v1::Event::Title { title } => {
                state.toplevels[index].title = title;
            }
            zwlr_foreign_toplevel_handle_v1::Event::AppId { app_id } => {
                state.toplevels[index].app_id = app_id;
            }
            zwlr_foreign_toplevel_handle_v1::Event::Closed => {
                state.toplevels.remove(index);
            }
            _ => {}
        }
    }
}
