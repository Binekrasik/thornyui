//! Pens and other tools on graphics tablets and pen displays, through `zwp_tablet_v2`.
//!
//! Each tool reports its events in frames. A frame becomes, in order, a
//! [`Input::StylusMoved`] when the tool came into range or moved, a [`Input::StylusDown`], barrel
//! button changes, a [`Input::StylusUp`] and a [`Input::StylusLeft`] when it went out of range.
//! Tablet pads (the buttons, rings and strips on the tablet itself) are accepted and ignored.
use super::State;
use crate::{
    app::App,
    event::{Cursor, Input, PointerButton, Stylus, StylusTool},
    settings::WindowId,
    window::ResizeEdge,
};
use smithay_client_toolkit::globals::GlobalData;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum, event_created_child};
use wayland_protocols::wp::{
    cursor_shape::v1::client::wp_cursor_shape_device_v1::{Shape, WpCursorShapeDeviceV1},
    tablet::zv2::client::{
        zwp_tablet_manager_v2::ZwpTabletManagerV2,
        zwp_tablet_pad_group_v2::{self, ZwpTabletPadGroupV2},
        zwp_tablet_pad_ring_v2::ZwpTabletPadRingV2,
        zwp_tablet_pad_strip_v2::ZwpTabletPadStripV2,
        zwp_tablet_pad_v2::{self, ZwpTabletPadV2},
        zwp_tablet_seat_v2::{self, ZwpTabletSeatV2},
        zwp_tablet_tool_v2::{self, ButtonState, Type, ZwpTabletToolV2},
        zwp_tablet_v2::{self, ZwpTabletV2},
    },
};

/// Linux input event codes for the buttons on a stylus barrel.
const BTN_STYLUS: u32 = 0x14b;
const BTN_STYLUS2: u32 = 0x14c;

/// The largest value of the pressure axis.
const PRESSURE_MAX: f32 = 65535.0;

/// One tablet tool the compositor announced.
pub(super) struct Tool {
    proxy: ZwpTabletToolV2,
    /// Sets the tool's cursor by name, when the compositor has `wp_cursor_shape_manager_v1`.
    shape: Option<WpCursorShapeDeviceV1>,
    /// The window the tool is in range of.
    focus: Option<WindowId>,
    /// The serial of the last `proximity_in`, which setting the cursor needs.
    proximity_serial: u32,
    /// The cursor last set, or `None` after the tool entered a surface.
    cursor: Option<Cursor>,
    position: (f32, f32),
    stylus: Stylus,
    /// Whether the tip or a button went down only to dismiss popups, so that its release is
    /// dropped too.
    swallow: bool,
    frame: Frame,
}

/// What a tool reported since its last frame.
#[expect(
    clippy::struct_excessive_bools,
    reason = "each field is an independent event of the frame"
)]
#[derive(Default)]
struct Frame {
    /// The tool came into range of this window.
    entered: Option<WindowId>,
    moved: bool,
    down: bool,
    up: bool,
    buttons: Vec<(PointerButton, bool)>,
    left: bool,
}

impl Tool {
    /// The window the tool is in range of.
    pub(super) const fn focus(&self) -> Option<WindowId> {
        self.focus
    }

    /// Forgets `window`, which closed.
    pub(super) fn forget(&mut self, window: WindowId) {
        if self.focus == Some(window) {
            self.focus = None;
            self.cursor = None;
            self.swallow = false;
        }
    }

    /// Shows `cursor` for the tool, unless it already shows it.
    pub(super) fn set_cursor(&mut self, cursor: Cursor) {
        if self.cursor == Some(cursor) {
            return;
        }
        self.cursor = Some(cursor);
        if let Some(shape) = &self.shape {
            shape.set_shape(self.proximity_serial, cursor_shape(cursor));
        }
    }

    fn release(&self) {
        if let Some(shape) = &self.shape {
            shape.destroy();
        }
        self.proxy.destroy();
    }
}

const fn stylus_tool(tool_type: Type) -> StylusTool {
    match tool_type {
        Type::Pen => StylusTool::Pen,
        Type::Eraser => StylusTool::Eraser,
        Type::Brush => StylusTool::Brush,
        Type::Pencil => StylusTool::Pencil,
        Type::Airbrush => StylusTool::Airbrush,
        _ => StylusTool::Other,
    }
}

const fn barrel_button(code: u32) -> PointerButton {
    match code {
        BTN_STYLUS => PointerButton::Right,
        BTN_STYLUS2 => PointerButton::Middle,
        _ => PointerButton::Other,
    }
}

const fn cursor_shape(cursor: Cursor) -> Shape {
    match cursor {
        Cursor::Text => Shape::Text,
        Cursor::Pointer => Shape::Pointer,
        Cursor::Resize(edge) => match edge {
            ResizeEdge::Top => Shape::NResize,
            ResizeEdge::Bottom => Shape::SResize,
            ResizeEdge::Left => Shape::WResize,
            ResizeEdge::Right => Shape::EResize,
            ResizeEdge::TopLeft => Shape::NwResize,
            ResizeEdge::TopRight => Shape::NeResize,
            ResizeEdge::BottomLeft => Shape::SwResize,
            ResizeEdge::BottomRight => Shape::SeResize,
        },
        Cursor::Move => Shape::Move,
        Cursor::Grab => Shape::Grab,
        Cursor::Grabbing => Shape::Grabbing,
        Cursor::NotAllowed => Shape::NotAllowed,
        Cursor::Crosshair => Shape::Crosshair,
        Cursor::ColumnResize => Shape::ColResize,
        Cursor::RowResize => Shape::RowResize,
        Cursor::Progress => Shape::Progress,
        _ => Shape::Default,
    }
}

impl<A: App> State<A> {
    /// Asks for the tablets of `seat` once both the seat and the tablet manager are known.
    pub(super) fn ensure_tablet_seat(&mut self, seat: usize) {
        let Some(entry) = self.seats.get_mut(seat) else {
            return;
        };
        if entry.tablets.is_some() {
            return;
        }
        if let Some(manager) = &self.globals.tablet {
            entry.tablets = Some(manager.get_tablet_seat(&entry.handle, &self.qh, ()));
        }
    }

    /// Tells every window a tool of `seat` is in range of that it left, and forgets the tools.
    pub(super) fn release_tools(&mut self, seat: usize) {
        let Some(entry) = self.seats.get_mut(seat) else {
            return;
        };
        let tools = std::mem::take(&mut entry.tools);
        let tablets = entry.tablets.take();
        for tool in tools {
            if let Some(id) = tool.focus {
                self.input(id, Input::StylusLeft);
            }
            tool.release();
        }
        if let Some(tablet_seat) = tablets {
            tablet_seat.destroy();
        }
    }

    /// The seat `proxy` belongs to.
    fn tool_seat(&self, proxy: &ZwpTabletToolV2) -> Option<usize> {
        self.seats
            .iter()
            .position(|seat| seat.tools.iter().any(|tool| tool.proxy == *proxy))
    }

    fn tool_mut(&mut self, proxy: &ZwpTabletToolV2) -> Option<&mut Tool> {
        self.seats
            .iter_mut()
            .flat_map(|seat| seat.tools.iter_mut())
            .find(|tool| tool.proxy == *proxy)
    }

    /// Delivers what `proxy` reported since its last frame.
    fn tool_frame(&mut self, proxy: &ZwpTabletToolV2, time_ms: u32) {
        let Some(tool) = self.tool_mut(proxy) else {
            return;
        };
        let frame = std::mem::take(&mut tool.frame);
        if let Some(id) = frame.entered {
            tool.focus = Some(id);
        }
        let Some(id) = tool.focus else {
            return;
        };
        let (x, y) = tool.position;
        let stylus = tool.stylus;
        if frame.entered.is_some() || frame.moved {
            self.input(
                id,
                Input::StylusMoved {
                    x,
                    y,
                    stylus,
                    time_ms,
                },
            );
        }
        if frame.down {
            let dismissed = self.dismiss_popups_outside(id);
            if self.swallow_press(proxy, dismissed) {
                self.input(id, Input::StylusDown { time_ms });
            }
        }
        for (button, pressed) in frame.buttons {
            let deliver = if pressed {
                let dismissed = self.dismiss_popups_outside(id);
                self.swallow_press(proxy, dismissed)
            } else {
                self.swallow_release(proxy)
            };
            if deliver {
                self.input(id, Input::StylusButton { button, pressed });
            }
        }
        if frame.up && self.swallow_release(proxy) {
            self.input(id, Input::StylusUp { time_ms });
        }
        if frame.left {
            if let Some(tool) = self.tool_mut(proxy) {
                tool.focus = None;
                tool.cursor = None;
                tool.swallow = false;
            }
            self.input(id, Input::StylusLeft);
        }
    }

    /// Records a press that `dismissed` popups, or one made while an earlier press is swallowed,
    /// and returns whether the press reaches the window.
    fn swallow_press(&mut self, proxy: &ZwpTabletToolV2, dismissed: bool) -> bool {
        let Some(tool) = self.tool_mut(proxy) else {
            return false;
        };
        tool.swallow |= dismissed;
        !tool.swallow
    }

    /// Returns whether a release reaches the window, ending a swallowed press instead if there is
    /// one.
    fn swallow_release(&mut self, proxy: &ZwpTabletToolV2) -> bool {
        self.tool_mut(proxy)
            .is_some_and(|tool| !std::mem::take(&mut tool.swallow))
    }
}

impl<A: App> Dispatch<ZwpTabletManagerV2, ()> for State<A> {
    fn event(
        _: &mut Self,
        _: &ZwpTabletManagerV2,
        _: <ZwpTabletManagerV2 as Proxy>::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl<A: App> Dispatch<ZwpTabletSeatV2, ()> for State<A> {
    fn event(
        state: &mut Self,
        tablet_seat: &ZwpTabletSeatV2,
        event: zwp_tablet_seat_v2::Event,
        (): &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let zwp_tablet_seat_v2::Event::ToolAdded { id } = event {
            let Some(seat) = state
                .seats
                .iter_mut()
                .find(|seat| seat.tablets.as_ref() == Some(tablet_seat))
            else {
                id.destroy();
                return;
            };
            let shape = state
                .globals
                .cursor_shape
                .as_ref()
                .map(|manager| manager.get_tablet_tool_v2(&id, qh, GlobalData));
            seat.tools.push(Tool {
                proxy: id,
                shape,
                focus: None,
                proximity_serial: 0,
                cursor: None,
                position: (0.0, 0.0),
                stylus: Stylus::default(),
                swallow: false,
                frame: Frame::default(),
            });
        }
    }

    event_created_child!(Self, ZwpTabletSeatV2, [
        zwp_tablet_seat_v2::EVT_TABLET_ADDED_OPCODE => (ZwpTabletV2, ()),
        zwp_tablet_seat_v2::EVT_TOOL_ADDED_OPCODE => (ZwpTabletToolV2, ()),
        zwp_tablet_seat_v2::EVT_PAD_ADDED_OPCODE => (ZwpTabletPadV2, ()),
    ]);
}

impl<A: App> Dispatch<ZwpTabletV2, ()> for State<A> {
    fn event(
        _: &mut Self,
        tablet: &ZwpTabletV2,
        event: zwp_tablet_v2::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwp_tablet_v2::Event::Removed = event {
            tablet.destroy();
        }
    }
}

impl<A: App> Dispatch<ZwpTabletToolV2, ()> for State<A> {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        reason = "surface coordinates, tilt angles and pressure are small numbers"
    )]
    fn event(
        state: &mut Self,
        proxy: &ZwpTabletToolV2,
        event: zwp_tablet_tool_v2::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwp_tablet_tool_v2::Event;
        if let Event::Removed = event {
            let Some(seat) = state.tool_seat(proxy) else {
                return;
            };
            let tools = &mut state.seats[seat].tools;
            let Some(index) = tools.iter().position(|t| t.proxy == *proxy) else {
                return;
            };
            let tool = tools.remove(index);
            if let Some(id) = tool.focus {
                state.input(id, Input::StylusLeft);
            }
            tool.release();
            return;
        }
        if let Event::Frame { time } = event {
            state.tool_frame(proxy, time);
            return;
        }
        let window = match &event {
            Event::ProximityIn { surface, .. } => state.window_for(surface),
            _ => None,
        };
        if let Event::Down { serial }
        | Event::Button {
            serial,
            state: WEnum::Value(ButtonState::Pressed),
            ..
        } = event
            && let Some(seat) = state.tool_seat(proxy)
        {
            state.seats[seat].serial = Some(serial);
            state.active_seat = Some(seat);
        }
        let Some(tool) = state.tool_mut(proxy) else {
            return;
        };
        match event {
            Event::Type {
                tool_type: WEnum::Value(tool_type),
            } => tool.stylus.tool = stylus_tool(tool_type),
            Event::ProximityIn { serial, .. } => {
                tool.proximity_serial = serial;
                tool.cursor = None;
                tool.frame.entered = window;
            }
            Event::ProximityOut => tool.frame.left = true,
            Event::Down { .. } => tool.frame.down = true,
            Event::Up => tool.frame.up = true,
            Event::Motion { x, y } => {
                tool.position = (x as f32, y as f32);
                tool.frame.moved = true;
            }
            Event::Pressure { pressure } => {
                tool.stylus.pressure = pressure as f32 / PRESSURE_MAX;
                tool.frame.moved = true;
            }
            Event::Tilt { tilt_x, tilt_y } => {
                tool.stylus.tilt_x = tilt_x as f32;
                tool.stylus.tilt_y = tilt_y as f32;
                tool.frame.moved = true;
            }
            Event::Button {
                button,
                state: WEnum::Value(button_state),
                ..
            } => tool
                .frame
                .buttons
                .push((barrel_button(button), button_state == ButtonState::Pressed)),
            _ => {}
        }
    }
}

impl<A: App> Dispatch<ZwpTabletPadV2, ()> for State<A> {
    fn event(
        _: &mut Self,
        pad: &ZwpTabletPadV2,
        event: zwp_tablet_pad_v2::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwp_tablet_pad_v2::Event::Removed = event {
            pad.destroy();
        }
    }

    event_created_child!(Self, ZwpTabletPadV2, [
        zwp_tablet_pad_v2::EVT_GROUP_OPCODE => (ZwpTabletPadGroupV2, ()),
    ]);
}

impl<A: App> Dispatch<ZwpTabletPadGroupV2, ()> for State<A> {
    fn event(
        _: &mut Self,
        _: &ZwpTabletPadGroupV2,
        _: zwp_tablet_pad_group_v2::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }

    event_created_child!(Self, ZwpTabletPadGroupV2, [
        zwp_tablet_pad_group_v2::EVT_RING_OPCODE => (ZwpTabletPadRingV2, ()),
        zwp_tablet_pad_group_v2::EVT_STRIP_OPCODE => (ZwpTabletPadStripV2, ()),
    ]);
}

impl<A: App> Dispatch<ZwpTabletPadRingV2, ()> for State<A> {
    fn event(
        _: &mut Self,
        _: &ZwpTabletPadRingV2,
        _: <ZwpTabletPadRingV2 as Proxy>::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl<A: App> Dispatch<ZwpTabletPadStripV2, ()> for State<A> {
    fn event(
        _: &mut Self,
        _: &ZwpTabletPadStripV2,
        _: <ZwpTabletPadStripV2 as Proxy>::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
