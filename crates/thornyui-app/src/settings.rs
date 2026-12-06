//! What kind of surface each window is and how it opens: toplevels, popups and layer surfaces.
//!
//! An application opens windows with [`run`](crate::run) and
//! [`AppContext::open`](crate::AppContext::open), passing one of:
//!
//! - [`ToplevelSettings`]: an ordinary window the compositor manages, with a title, an icon and
//!   decorations. A toplevel with a [`parent`](ToplevelSettings::parent) is a dialog for it.
//! - [`PopupSettings`]: a menu, tooltip or dropdown placed next to a rectangle in another window.
//! - [`LayerSettings`]: a shell surface on the wlr layer shell, such as a panel, dock, wallpaper
//!   or notification, anchored to the edges of an output.
//! - [`LockSettings`]: a lock screen on one output. Opening the first one locks the session
//!   through `ext-session-lock-v1`; closing the last one unlocks it.
//!
//! Every window gets its own [`WindowId`], widget tree, theme, size, scale and frames. The
//! [`App`](crate::App) builds each window's content and details from its state and the id.
pub use thornyui_widgets::WindowKind;

use std::{fmt, ops::BitOr, sync::Arc};
use thornyui::{Bounds, Image};
use thornyui_widgets::{Overflow, Size};

/// Identifies one window of the application for as long as it is open.
///
/// Ids are never reused within a process. The window [`run`](crate::run) opens is
/// [`WindowId::MAIN`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WindowId(pub(crate) u64);

impl WindowId {
    /// The window [`run`](crate::run) opens first.
    pub const MAIN: Self = Self(1);

    /// The id as a number, unique within the process.
    pub const fn get(self) -> u64 {
        self.0
    }
}

impl fmt::Display for WindowId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// How to open a window; see the [module documentation](self).
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum WindowSettings {
    /// An ordinary application window.
    Toplevel(ToplevelSettings),
    /// A popup next to a rectangle in another window.
    Popup(PopupSettings),
    /// A layer shell surface.
    Layer(LayerSettings),
    /// A lock screen surface.
    Lock(LockSettings),
}

impl WindowSettings {
    /// The kind of surface these settings open.
    pub const fn kind(&self) -> WindowKind {
        match self {
            Self::Toplevel(_) => WindowKind::Toplevel,
            Self::Popup(_) => WindowKind::Popup,
            Self::Layer(_) => WindowKind::Layer,
            Self::Lock(_) => WindowKind::Lock,
        }
    }

    /// The window that must stay open for this one to exist: a popup's parent. Closing the
    /// parent closes the popup first.
    pub const fn owner(&self) -> Option<WindowId> {
        match self {
            Self::Popup(popup) => Some(popup.parent),
            Self::Toplevel(_) | Self::Layer(_) | Self::Lock(_) => None,
        }
    }
}

impl Default for WindowSettings {
    fn default() -> Self {
        Self::Toplevel(ToplevelSettings::default())
    }
}

impl From<ToplevelSettings> for WindowSettings {
    fn from(settings: ToplevelSettings) -> Self {
        Self::Toplevel(settings)
    }
}

impl From<PopupSettings> for WindowSettings {
    fn from(settings: PopupSettings) -> Self {
        Self::Popup(settings)
    }
}

impl From<LayerSettings> for WindowSettings {
    fn from(settings: LayerSettings) -> Self {
        Self::Layer(settings)
    }
}

impl From<LockSettings> for WindowSettings {
    fn from(settings: LockSettings) -> Self {
        Self::Lock(settings)
    }
}

/// How a lock screen surface opens.
///
/// The first lock surface locks the session: the compositor hides every other window, sends
/// all input to the lock surfaces and keeps the session locked even if the application dies,
/// until it unlocks. Open one lock surface per output, usually from
/// [`AppContext::outputs`](crate::AppContext::outputs); outputs without one show nothing.
/// Closing the last lock surface unlocks the session. A compositor that refuses the lock, for
/// example because another client holds one, closes the lock surfaces.
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LockSettings {
    /// The name of the output to cover, such as `"eDP-1"`, or `None` for the first output.
    pub output: Option<String>,
}

impl LockSettings {
    /// A lock surface on the output named `output`, or the first output.
    pub fn new(output: Option<String>) -> Self {
        Self { output }
    }
}

/// How an ordinary application window opens.
///
/// The title and icon come from [`App::title`](crate::App::title) and
/// [`App::icon`](crate::App::icon), and the decorations from
/// [`App::decorations`](crate::App::decorations), so they can follow the application's state.
#[derive(Clone, Debug, PartialEq)]
pub struct ToplevelSettings {
    /// Logical size requested before the compositor decides.
    pub size: Size,
    /// Smallest logical size the window may be resized to.
    pub min_size: Option<Size>,
    /// Largest logical size the window may be resized to.
    pub max_size: Option<Size>,
    /// The Wayland application ID, which should match the application's `.desktop` file name.
    /// Windows of one application usually share it.
    pub app_id: Option<String>,
    /// Whether the user may resize the window. A window that cannot be resized stays at `size`:
    /// the runtime asks the compositor to keep it there, and its title bar shows no maximize
    /// button or resize borders. [`WindowAction::SetResizable`](crate::WindowAction) changes it
    /// later.
    pub resizable: bool,
    /// A window this one belongs to, such as the main window of a dialog. Compositors keep a
    /// dialog above its parent and may center it there.
    pub parent: Option<WindowId>,
    /// Whether the window's background is transparent where the view paints nothing; see
    /// [`LayerSettings::transparent`].
    pub transparent: bool,
    /// Whether the compositor blurs what is behind a transparent window; see
    /// [`LayerSettings::blur`].
    pub blur: bool,
}

impl Default for ToplevelSettings {
    fn default() -> Self {
        Self {
            size: Size::new(800.0, 600.0),
            min_size: None,
            max_size: None,
            app_id: None,
            resizable: true,
            parent: None,
            transparent: false,
            blur: false,
        }
    }
}

/// A point on a rectangle, or the direction from it, for placing popups.
///
/// As an anchor it picks the point on the anchor rectangle the popup attaches to; as a gravity
/// it picks the direction the popup extends from that point.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PopupEdge {
    /// The center.
    #[default]
    Center,
    /// The middle of the top edge, or upwards.
    Top,
    /// The middle of the bottom edge, or downwards.
    Bottom,
    /// The middle of the left edge, or leftwards.
    Left,
    /// The middle of the right edge, or rightwards.
    Right,
    /// The top left corner, or up and to the left.
    TopLeft,
    /// The top right corner, or up and to the right.
    TopRight,
    /// The bottom left corner, or down and to the left.
    BottomLeft,
    /// The bottom right corner, or down and to the right.
    BottomRight,
}

/// What the compositor may do when a popup would not fit on the output.
#[expect(
    clippy::struct_excessive_bools,
    reason = "each field is an independent adjustment"
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PopupConstraints {
    /// Move the popup sideways until it fits.
    pub slide_x: bool,
    /// Move the popup up or down until it fits.
    pub slide_y: bool,
    /// Mirror the anchor and gravity horizontally.
    pub flip_x: bool,
    /// Mirror the anchor and gravity vertically.
    pub flip_y: bool,
    /// Make the popup narrower.
    pub resize_x: bool,
    /// Make the popup shorter.
    pub resize_y: bool,
}

impl Default for PopupConstraints {
    /// Flipping first, then sliding; never resizing.
    fn default() -> Self {
        Self {
            slide_x: true,
            slide_y: true,
            flip_x: true,
            flip_y: true,
            resize_x: false,
            resize_y: false,
        }
    }
}

/// Where a popup goes relative to its parent window. The compositor has the final say and
/// reports the result as [`AppEvent::Moved`](crate::AppEvent::Moved) and
/// [`AppEvent::Resized`](crate::AppEvent::Resized).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PopupPlacement {
    /// The rectangle in the parent window the popup belongs to, such as the button that opened
    /// it, in the parent's logical coordinates. It must have a nonzero size.
    pub anchor_rect: Bounds,
    /// The popup's logical size.
    pub size: Size,
    /// The point on `anchor_rect` the popup attaches to.
    pub anchor: PopupEdge,
    /// The direction the popup extends from the anchor point.
    pub gravity: PopupEdge,
    /// A logical offset from the anchor point.
    pub offset: (f32, f32),
    /// How the compositor may adjust a popup that would not fit.
    pub constraints: PopupConstraints,
    /// Whether the compositor moves the popup again when the parent moves or resizes.
    pub reactive: bool,
}

impl PopupPlacement {
    /// A popup of `size` below `anchor_rect`, aligned with its left edge, like a menu under a
    /// button.
    pub fn below(anchor_rect: Bounds, size: Size) -> Self {
        Self {
            anchor_rect,
            size,
            anchor: PopupEdge::BottomLeft,
            gravity: PopupEdge::BottomRight,
            offset: (0.0, 0.0),
            constraints: PopupConstraints::default(),
            reactive: true,
        }
    }

    /// A popup of `size` above `anchor_rect`, aligned with its left edge, like a menu over a
    /// panel at the bottom of the screen.
    pub fn above(anchor_rect: Bounds, size: Size) -> Self {
        Self {
            anchor: PopupEdge::TopLeft,
            gravity: PopupEdge::TopRight,
            ..Self::below(anchor_rect, size)
        }
    }
}

/// How a popup opens.
#[derive(Clone, Debug, PartialEq)]
pub struct PopupSettings {
    /// The window the popup belongs to: a toplevel, a layer surface or another popup.
    pub parent: WindowId,
    /// Where the popup goes.
    pub placement: PopupPlacement,
    /// Whether the popup takes the keyboard and closes when the user clicks anywhere else or
    /// presses Escape, as menus do. A grab needs a recent click or key press, so open grabbing
    /// popups in response to input. Without a grab the popup is a passive tooltip.
    pub grab: bool,
    /// Whether the popup's background is transparent where the view paints nothing; see
    /// [`LayerSettings::transparent`].
    pub transparent: bool,
    /// Whether the popup scrolls its view when it is taller than the popup, or the view fills
    /// the popup; see [`Overflow`].
    pub overflow: Overflow,
}

impl PopupSettings {
    /// A grabbing popup on `parent` at `placement` whose view fills it.
    pub const fn new(parent: WindowId, placement: PopupPlacement) -> Self {
        Self {
            parent,
            placement,
            grab: true,
            transparent: false,
            overflow: Overflow::Clip,
        }
    }
}

/// The stacking layer of a layer surface, from bottom to top.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Layer {
    /// Below everything, such as a wallpaper.
    Background,
    /// Below ordinary windows, such as a desktop with icons.
    Bottom,
    /// Above ordinary windows, such as a panel or dock.
    #[default]
    Top,
    /// Above everything including fullscreen windows, such as a lock screen or notification.
    Overlay,
}

/// The output edges a layer surface is anchored to. Combine them with `|`.
///
/// A surface anchored to two opposite edges stretches between them when its size along that
/// axis is zero, and is centered between them otherwise. A surface anchored to no edge is
/// centered on the output.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Anchor(u8);

impl Anchor {
    /// No edge: centered.
    pub const NONE: Self = Self(0);
    /// The top edge.
    pub const TOP: Self = Self(1);
    /// The bottom edge.
    pub const BOTTOM: Self = Self(2);
    /// The left edge.
    pub const LEFT: Self = Self(4);
    /// The right edge.
    pub const RIGHT: Self = Self(8);
    /// All four edges.
    pub const ALL: Self = Self(15);

    /// Whether every edge of `other` is in `self`.
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub(crate) const fn bits(self) -> u8 {
        self.0
    }
}

impl BitOr for Anchor {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// Logical distances from the output's edges.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Margin {
    /// From the top edge.
    pub top: i32,
    /// From the right edge.
    pub right: i32,
    /// From the bottom edge.
    pub bottom: i32,
    /// From the left edge.
    pub left: i32,
}

impl Margin {
    /// The same margin on every side.
    pub const fn all(margin: i32) -> Self {
        Self {
            top: margin,
            right: margin,
            bottom: margin,
            left: margin,
        }
    }
}

/// Whether a layer surface receives keyboard input.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum KeyboardInteractivity {
    /// Never; for panels and wallpapers without text input.
    #[default]
    None,
    /// Always, taking the keyboard from every other window while it is shown on the top or
    /// overlay layer; for lock screens and launchers.
    Exclusive,
    /// When the user clicks it, as with ordinary windows.
    OnDemand,
}

/// How a layer shell surface opens.
///
/// Layer surfaces need the `zwlr_layer_shell_v1` protocol, which most wlroots-based
/// compositors, KDE and others offer. Where it is missing, opening one reports
/// [`AppEvent::Closed`](crate::AppEvent::Closed) for it.
#[derive(Clone, Debug, PartialEq)]
pub struct LayerSettings {
    /// The stacking layer.
    pub layer: Layer,
    /// The output edges the surface sticks to.
    pub anchor: Anchor,
    /// The logical size. Zero along an axis stretches the surface between the edges it is
    /// anchored to on that axis; the surface must then be anchored to both.
    pub size: Size,
    /// The logical band along the anchored edge that ordinary windows keep clear, such as a
    /// panel's height. Zero lets windows extend under the surface; -1 also ignores other
    /// surfaces' bands.
    pub exclusive_zone: i32,
    /// Logical distances from the anchored edges.
    pub margin: Margin,
    /// Whether the surface takes keyboard input.
    pub keyboard: KeyboardInteractivity,
    /// What the surface is for, such as `"panel"` or `"notifications"`; compositors may treat
    /// namespaces differently.
    pub namespace: String,
    /// The name of the output to show the surface on, such as `"eDP-1"`, or `None` for the
    /// compositor's choice.
    pub output: Option<String>,
    /// Whether the background is transparent where the view paints nothing, so the surface can
    /// have rounded corners or float over the desktop. The view's widgets still paint their own
    /// fills. Off by default: the window clears to the theme's panel fill.
    pub transparent: bool,
    /// Whether the compositor blurs what is behind the surface, for frosted panels and docks.
    /// It needs `transparent` and the `ext-background-effect-v1` protocol; without it the
    /// surface stays clear.
    pub blur: bool,
    /// The parts of the surface that take pointer and touch input, in logical coordinates, or
    /// `None` for all of it. An empty list lets every click through to what is below, as a
    /// notification bubble's shadow or an on-screen display should.
    pub input_region: Option<Vec<Bounds>>,
}

impl Default for LayerSettings {
    fn default() -> Self {
        Self {
            layer: Layer::Top,
            anchor: Anchor::NONE,
            size: Size::new(400.0, 300.0),
            exclusive_zone: 0,
            margin: Margin::default(),
            keyboard: KeyboardInteractivity::None,
            namespace: String::from("thornyui"),
            output: None,
            transparent: false,
            blur: false,
            input_region: None,
        }
    }
}

impl LayerSettings {
    /// A bar of `thickness` along `edge`, stretched across the output, that keeps windows clear
    /// of it. `edge` is one of [`Anchor::TOP`], [`Anchor::BOTTOM`], [`Anchor::LEFT`] and
    /// [`Anchor::RIGHT`].
    pub fn bar(edge: Anchor, thickness: f32) -> Self {
        let horizontal = edge == Anchor::TOP || edge == Anchor::BOTTOM;
        let (anchor, size) = if horizontal {
            (
                edge | Anchor::LEFT | Anchor::RIGHT,
                Size::new(0.0, thickness),
            )
        } else {
            (
                edge | Anchor::TOP | Anchor::BOTTOM,
                Size::new(thickness, 0.0),
            )
        };
        #[expect(
            clippy::cast_possible_truncation,
            reason = "bar thicknesses are small logical sizes"
        )]
        let exclusive_zone = thickness.round() as i32;
        Self {
            layer: Layer::Top,
            anchor,
            size,
            exclusive_zone,
            namespace: String::from("panel"),
            ..Self::default()
        }
    }
}

/// A window icon: a name from the icon theme, pixel images, or both.
///
/// Compositors show it in task bars, switchers and title bars. Toplevel icons need the
/// `xdg_toplevel_icon_v1` protocol; where it is missing the compositor finds the icon from the
/// window's app ID instead. Images are scaled to the sizes the compositor asks for, so one
/// large square image is enough.
#[derive(Clone, Debug, Default)]
pub struct Icon {
    name: Option<String>,
    images: Vec<Arc<Image>>,
}

impl Icon {
    /// The icon named `name` in the icon theme, such as `"utilities-terminal"`.
    pub fn named(name: impl Into<String>) -> Self {
        Self {
            name: Some(name.into()),
            images: Vec::new(),
        }
    }

    /// An icon drawn from `image`. Non-square images are centered on a transparent square.
    pub fn image(image: impl Into<Arc<Image>>) -> Self {
        Self {
            name: None,
            images: vec![image.into()],
        }
    }

    /// An icon from `width` × `height` straight-alpha RGBA pixels, or `None` when the byte
    /// count does not match.
    pub fn from_rgba(width: u32, height: u32, pixels: Vec<u8>) -> Option<Self> {
        Image::from_rgba(width, height, pixels).map(Self::image)
    }

    /// Adds another image, such as a version drawn for small sizes. The compositor's sizes are
    /// filled from the closest image at least as large, or the largest.
    #[must_use]
    pub fn with_image(mut self, image: impl Into<Arc<Image>>) -> Self {
        self.images.push(image.into());
        self
    }

    /// Adds a theme name to an icon made from images, for compositors that prefer names.
    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// The theme name, if any.
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// The images, in the order they were added.
    pub fn images(&self) -> &[Arc<Image>] {
        &self.images
    }
}

impl PartialEq for Icon {
    /// Icons are equal with the same name and the same images: the same image, or one of the
    /// same size and pixels, so an app that builds its icon afresh for every
    /// [`App::icon`](crate::App::icon) call does not send it again each time.
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
            && self.images.len() == other.images.len()
            && self.images.iter().zip(&other.images).all(|(a, b)| {
                a.id() == b.id()
                    || (a.width() == b.width()
                        && a.height() == b.height()
                        && a.pixels() == b.pixels())
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(color: [u8; 4]) -> Arc<Image> {
        Arc::new(Image::from_rgba(2, 2, color.repeat(4)).expect("a valid image"))
    }

    #[test]
    fn icons_compare_by_name_and_pixels() {
        let red = Icon::image(solid([255, 0, 0, 255]));
        assert_eq!(red, red.clone());
        assert_eq!(red, Icon::image(solid([255, 0, 0, 255])));
        assert_ne!(red, Icon::image(solid([0, 0, 255, 255])));
        assert_ne!(red, red.clone().with_name("red"));
        assert_ne!(red, red.clone().with_image(solid([255, 0, 0, 255])));
        assert_eq!(Icon::named("terminal"), Icon::named("terminal"));
    }

    #[test]
    fn anchors_combine() {
        let top_bar = Anchor::TOP | Anchor::LEFT | Anchor::RIGHT;
        assert!(top_bar.contains(Anchor::TOP | Anchor::LEFT));
        assert!(!top_bar.contains(Anchor::BOTTOM));
        assert_eq!((top_bar | Anchor::BOTTOM), Anchor::ALL);
        assert!(Anchor::ALL.contains(Anchor::NONE));
    }

    #[test]
    fn bars_stretch_along_their_edge_and_reserve_their_thickness() {
        let top = LayerSettings::bar(Anchor::TOP, 32.4);
        assert_eq!(top.anchor, Anchor::TOP | Anchor::LEFT | Anchor::RIGHT);
        assert_eq!(top.size, Size::new(0.0, 32.4));
        assert_eq!(top.exclusive_zone, 32);
        let left = LayerSettings::bar(Anchor::LEFT, 48.0);
        assert_eq!(left.anchor, Anchor::LEFT | Anchor::TOP | Anchor::BOTTOM);
        assert_eq!(left.size, Size::new(48.0, 0.0));
    }

    #[test]
    fn placements_open_below_or_above_their_anchor() {
        let button = Bounds::new(10.0, 20.0, 60.0, 30.0);
        let below = PopupPlacement::below(button, Size::new(100.0, 80.0));
        assert_eq!(
            (below.anchor, below.gravity),
            (PopupEdge::BottomLeft, PopupEdge::BottomRight)
        );
        let above = PopupPlacement::above(button, Size::new(100.0, 80.0));
        assert_eq!(
            (above.anchor, above.gravity),
            (PopupEdge::TopLeft, PopupEdge::TopRight)
        );
        assert_eq!(above.anchor_rect, button);
    }

    #[test]
    fn settings_report_their_kind_and_owner() {
        let popup = PopupSettings::new(
            WindowId(3),
            PopupPlacement::below(Bounds::default(), Size::default()),
        );
        let popup = WindowSettings::from(popup);
        assert_eq!(popup.kind(), WindowKind::Popup);
        assert_eq!(popup.owner(), Some(WindowId(3)));
        assert_eq!(WindowSettings::default().kind(), WindowKind::Toplevel);
        assert_eq!(WindowSettings::from(LayerSettings::default()).owner(), None);
    }
}
