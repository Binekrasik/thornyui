//! Monitors as the compositor announces them, reported to the host.
use super::State;
use crate::{
    app::App,
    output::{Output, OutputId},
};
use smithay_client_toolkit::output::OutputInfo;
use std::collections::HashMap;
use wayland_client::{Proxy, backend::ObjectId, protocol::wl_output::WlOutput};

/// The identities given to the connected outputs.
#[derive(Default)]
pub(super) struct Outputs {
    ids: HashMap<ObjectId, OutputId>,
    next: u64,
}

impl Outputs {
    fn id(&mut self, output: &WlOutput) -> OutputId {
        *self.ids.entry(output.id()).or_insert_with(|| {
            self.next += 1;
            OutputId(self.next)
        })
    }
}

/// The host's description of an output from what the compositor said about it.
fn describe(id: OutputId, info: &OutputInfo) -> Output {
    let mode = info.modes.iter().find(|mode| mode.current);
    Output {
        id,
        name: info.name.clone(),
        description: info.description.clone(),
        make: info.make.clone(),
        model: info.model.clone(),
        position: info.logical_position.unwrap_or(info.location),
        logical_size: info.logical_size,
        physical_size: mode.map_or((0, 0), |mode| mode.dimensions),
        size_mm: info.physical_size,
        refresh_millihertz: mode.map_or(0, |mode| mode.refresh_rate),
        scale: info.scale_factor,
    }
}

impl<A: App> State<A> {
    /// The compositor announced `output` or changed it.
    pub(super) fn output_updated(&mut self, output: &WlOutput) {
        let Some(info) = self.globals.outputs.info(output) else {
            return;
        };
        let id = self.outputs.id(output);
        self.host.output_changed(describe(id, &info));
        self.apply_requests();
    }

    /// `output` was disconnected.
    pub(super) fn output_gone(&mut self, output: &WlOutput) {
        if let Some(id) = self.outputs.ids.remove(&output.id()) {
            self.host.output_removed(id);
            self.apply_requests();
        }
    }
}
