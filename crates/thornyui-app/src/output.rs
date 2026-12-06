//! Monitors: what the host knows about each connected output.
use std::fmt;

/// Identifies one monitor for as long as it stays connected.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OutputId(pub(crate) u64);

impl fmt::Display for OutputId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// A connected monitor.
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Output {
    /// The monitor's identity while it is connected.
    pub id: OutputId,
    /// The connector name, such as `DP-1`, which [`LayerSettings::output`](crate::LayerSettings::output)
    /// uses to pick a monitor.
    pub name: Option<String>,
    /// A description for people, such as the make and model.
    pub description: Option<String>,
    /// The manufacturer.
    pub make: String,
    /// The model.
    pub model: String,
    /// The top-left corner in the compositor's global logical space.
    pub position: (i32, i32),
    /// The size in logical pixels, after scaling and rotation.
    pub logical_size: Option<(i32, i32)>,
    /// The size of the current mode in physical pixels.
    pub physical_size: (i32, i32),
    /// The screen's physical size in millimeters, when the monitor reports it.
    pub size_mm: (i32, i32),
    /// The refresh rate of the current mode in millihertz.
    pub refresh_millihertz: i32,
    /// The integer scale the compositor suggests for clients that do not do fractional scaling.
    pub scale: i32,
}

/// A monitor that came, changed or went, for [`App::output_event`](crate::App::output_event).
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum OutputEvent {
    /// A monitor was connected.
    Added(Output),
    /// A monitor's mode, scale, position or name changed.
    Changed(Output),
    /// A monitor was disconnected; windows on it may have closed or moved.
    Removed(OutputId),
}
