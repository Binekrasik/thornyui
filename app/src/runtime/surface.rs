//! One open window: its Wayland role object, wgpu surface, widget tree and frame state.
use super::{gpu::Target, icon::IconBuffers};
use crate::{
    event::Cursor,
    settings::{Icon, LayerSettings, PopupPlacement, WindowId, WindowKind},
    ui::{Size, Ui},
    window::WindowState,
};
use smithay_client_toolkit::shell::{
    WaylandSurface,
    wlr_layer::LayerSurface,
    xdg::{popup::Popup, window::Window as XdgWindow},
};
use std::{num::NonZeroU32, time::Instant};
use thornyui::{Bounds, Rgba, Scene};
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_protocols::wp::{
    fractional_scale::v1::client::wp_fractional_scale_v1::WpFractionalScaleV1,
    viewporter::client::wp_viewport::WpViewport,
};

/// The Wayland object that gives a window its role. Dropping it destroys the surface.
pub(super) enum Role {
    Toplevel(XdgWindow),
    Popup(Popup),
    Layer(LayerSurface),
}

impl Role {
    pub(super) fn wl_surface(&self) -> &WlSurface {
        match self {
            Self::Toplevel(window) => window.wl_surface(),
            Self::Popup(popup) => popup.wl_surface(),
            Self::Layer(layer) => layer.wl_surface(),
        }
    }

    pub(super) const fn kind(&self) -> WindowKind {
        match self {
            Self::Toplevel(_) => WindowKind::Toplevel,
            Self::Popup(_) => WindowKind::Popup,
            Self::Layer(_) => WindowKind::Layer,
        }
    }
}

/// Kind-specific settings a window keeps so actions can change them.
pub(super) enum Shape {
    /// A toplevel and the size limits the application set for it.
    Toplevel {
        min_size: Option<Size>,
        max_size: Option<Size>,
    },
    Popup {
        placement: PopupPlacement,
        grab: bool,
    },
    Layer(LayerSettings),
}

/// Physical pixels per logical pixel, as the compositor last told the window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Scale {
    /// A whole number, applied with `wl_surface.set_buffer_scale`.
    Integer(i32),
    /// A fraction in 120ths, applied with a viewport.
    Fractional(u32),
}

impl Scale {
    pub(super) fn factor(self) -> f32 {
        match self {
            #[expect(
                clippy::cast_precision_loss,
                reason = "integer scales are small whole numbers"
            )]
            Self::Integer(scale) => scale.max(1) as f32,
            #[expect(
                clippy::cast_precision_loss,
                reason = "fractional scales are small multiples of 1/120"
            )]
            Self::Fractional(scale) => scale.max(1) as f32 / 120.0,
        }
    }
}

/// What the surface last committed about scaling, so it is only sent when it changes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Applied {
    pub(super) buffer_scale: i32,
    pub(super) destination: Option<(u32, u32)>,
    /// The physical size of the part of the buffer to show, when the buffer is larger.
    pub(super) source: Option<(u32, u32)>,
}

/// The scenes a window paints, kept so that a frame that changes nothing is not drawn.
pub(super) struct Frames {
    /// The scene of the last frame drawn.
    pub(super) scene: Scene,
    /// The scene the next frame paints into, swapped with `scene` when it is presented.
    pub(super) spare: Scene,
    /// The color the last presented frame was cleared to, or `None` when `scene` is not what
    /// the window shows.
    pub(super) presented: Option<Rgba>,
}

impl Default for Frames {
    fn default() -> Self {
        Self {
            scene: Scene::new(1.0),
            spare: Scene::new(1.0),
            presented: None,
        }
    }
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "independent flags of one window's frame and decoration state"
)]
pub(super) struct Window<M> {
    /// The wgpu surface, dropped before the role object destroys the `wl_surface`.
    pub(super) target: Option<Target>,
    pub(super) viewport: Option<WpViewport>,
    pub(super) fractional: Option<WpFractionalScaleV1>,
    pub(super) icon_buffers: Option<IconBuffers>,
    pub(super) role: Role,
    pub(super) shape: Shape,
    pub(super) parent: Option<WindowId>,
    pub(super) ui: Ui<M>,
    pub(super) frames: Frames,
    pub(super) state: WindowState,
    /// The logical size the window asks for where the compositor lets it choose.
    pub(super) requested: Size,
    /// The size the last toplevel configure set, where the window has to take it. A toplevel
    /// that cannot be resized keeps its own size unless it is maximized, fullscreen or tiled.
    pub(super) suggested: (Option<NonZeroU32>, Option<NonZeroU32>),
    /// Whether the last toplevel configure tiled the window against any edge.
    pub(super) tiled: bool,
    /// Whether the compositor is resizing the toplevel interactively, as its last configure
    /// said.
    pub(super) resizing: bool,
    /// The logical size of the last configure, once the first one arrived.
    pub(super) size: Option<(u32, u32)>,
    pub(super) scale: Scale,
    pub(super) applied: Applied,
    pub(super) transparent: bool,
    /// Whether the window last asked the compositor to draw its decorations.
    pub(super) compositor_decorated: bool,
    /// The icon last sent to the compositor.
    pub(super) icon: Option<Icon>,
    /// Whether a frame callback is outstanding; the next frame waits for it.
    pub(super) frame_pending: bool,
    /// When the current frame callback was requested, for stalled-callback animation fallback.
    pub(super) frame_requested_at: Option<Instant>,
    /// Whether the window should draw a frame as soon as it may.
    pub(super) dirty: bool,
    /// Whether the next frame answers a configure or a new scale. It draws without waiting for
    /// the frame callback, because compositors resizing a window wait for that frame before they
    /// send the next size.
    pub(super) respond: bool,
    pub(super) cursor: Cursor,
    pub(super) named: Vec<(String, Bounds)>,
    /// The last named bounds written to the automation log (emitted once animations settle).
    pub(super) logged_named: Vec<(String, Bounds)>,
    /// A popup's position relative to its parent, as last configured.
    pub(super) position: Option<(i32, i32)>,
}

impl<M> Window<M> {
    pub(super) fn wl_surface(&self) -> &WlSurface {
        self.role.wl_surface()
    }

    pub(super) const fn kind(&self) -> WindowKind {
        self.role.kind()
    }

    pub(super) const fn grabs(&self) -> bool {
        matches!(self.shape, Shape::Popup { grab: true, .. })
    }

    /// The physical size of the next frame.
    pub(super) fn physical_size(&self) -> Option<(u32, u32)> {
        let (width, height) = self.size?;
        let scale = self.scale.factor();
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss,
            reason = "window sizes are small positive numbers"
        )]
        let physical = |extent: u32| (extent as f32 * scale).round() as u32;
        Some((physical(width), physical(height)))
    }
}

impl<M> Drop for Window<M> {
    fn drop(&mut self) {
        self.target = None;
        if let Some(viewport) = self.viewport.take() {
            viewport.destroy();
        }
        if let Some(fractional) = self.fractional.take() {
            fractional.destroy();
        }
    }
}
