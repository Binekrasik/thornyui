//! Presents frames drawn with the CPU through shared memory buffers.
//!
//! Each window keeps up to [`MAX_BUFFERS`] buffers of its size in one pool. A frame draws into a
//! buffer the compositor has released, so it never waits; when all are still held, the frame is
//! tried again shortly.
use smithay_client_toolkit::shm::{
    Shm,
    slot::{Buffer, SlotPool},
};
use thornyui::{
    Rgba, Scene,
    software::{ChannelOrder, render_into},
};
use wayland_client::protocol::{wl_shm, wl_surface::WlSurface};

/// The most buffers a window draws into in turn.
const MAX_BUFFERS: usize = 3;

/// A window's shared memory buffers, all of one size.
pub(super) struct Buffers {
    pool: SlotPool,
    slots: Vec<Buffer>,
    size: (u32, u32),
}

impl Buffers {
    /// The physical size of the buffers.
    pub(super) const fn size(&self) -> (u32, u32) {
        self.size
    }
}

/// Draws `scene` over `clear` into a free buffer of `physical` size, attaches it to `surface`,
/// damages and commits it. Returns `false` when no buffer is free or shared memory failed; the
/// caller tries again later.
pub(super) fn present(
    buffers: &mut Option<Buffers>,
    shm: &Shm,
    surface: &WlSurface,
    physical: (u32, u32),
    scene: &Scene,
    clear: Rgba,
) -> bool {
    let (Ok(width), Ok(height)) = (i32::try_from(physical.0), i32::try_from(physical.1)) else {
        return false;
    };
    let Some(stride) = width.checked_mul(4) else {
        return false;
    };
    let Some(len) = usize::try_from(stride)
        .ok()
        .zip(usize::try_from(height).ok())
        .and_then(|(stride, height)| stride.checked_mul(height))
    else {
        return false;
    };
    if buffers
        .as_ref()
        .is_none_or(|current| current.size != physical)
    {
        *buffers = match SlotPool::new(len, shm) {
            Ok(pool) => Some(Buffers {
                pool,
                slots: Vec::new(),
                size: physical,
            }),
            Err(error) => {
                log::warn!("could not allocate shared memory for a window: {error}");
                return false;
            }
        };
    }
    let Some(state) = buffers.as_mut() else {
        return false;
    };
    let free = state
        .slots
        .iter()
        .position(|buffer| buffer.canvas(&mut state.pool).is_some());
    let index = match free {
        Some(index) => index,
        None if state.slots.len() < MAX_BUFFERS => {
            match state
                .pool
                .create_buffer(width, height, stride, wl_shm::Format::Argb8888)
            {
                Ok((buffer, _)) => {
                    state.slots.push(buffer);
                    state.slots.len() - 1
                }
                Err(error) => {
                    log::warn!("could not create a shared memory buffer: {error}");
                    return false;
                }
            }
        }
        None => return false,
    };
    let Some(buffer) = state.slots.get(index) else {
        return false;
    };
    let Some(canvas) = buffer.canvas(&mut state.pool) else {
        return false;
    };
    if !render_into(
        scene,
        physical.0,
        physical.1,
        clear,
        canvas,
        ChannelOrder::Bgra,
    ) {
        log::warn!(
            "a {}x{} window is too large to draw with the CPU",
            physical.0,
            physical.1
        );
        return false;
    }
    if let Err(error) = buffer.attach_to(surface) {
        log::debug!("could not attach a shared memory buffer: {error:?}");
        return false;
    }
    surface.damage_buffer(0, 0, width, height);
    surface.commit();
    true
}
