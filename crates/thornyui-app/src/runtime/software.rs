//! Presents frames drawn with the CPU through shared memory buffers.
//!
//! Each window keeps up to [`MAX_BUFFERS`] buffers of one size in one pool. A frame draws into a
//! buffer the compositor has released, so it never waits; when all are still held, the frame is
//! tried again shortly.
//!
//! A frame redraws only what changed. Each buffer remembers which part of it differs from the
//! last presented frame: nothing for the buffer that frame drew into, and for the others what
//! the frames since they were drawn changed. A frame redraws that part plus what it changes
//! itself, the [`damage`] between its scene and the last one, and tells the compositor which
//! part changed. New buffers, new sizes and frames after a failed one redraw everything.
//!
//! While the compositor resizes a window interactively, the buffers keep room to grow (see
//! [`slack`]) and each frame draws into their top-left corner, so most sizes the
//! resize passes through reuse them; the caller crops them with the window's viewport. Once the
//! resize ends, the next frame goes into a new pool of buffers of the exact size.
use super::slack;
use smithay_client_toolkit::shm::{
    Shm,
    slot::{Buffer, SlotPool},
};
use thornyui::{
    Rect, Rgba, Scene,
    software::{ChannelOrder, MAX_SIDE, damage, render_region},
};
use wayland_client::protocol::{wl_shm, wl_surface::WlSurface};

/// The most buffers a window draws into in turn.
const MAX_BUFFERS: usize = 3;

/// The part of a buffer, or of the window, that differs from the last presented frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stale {
    Nothing,
    Region(Rect),
    Everything,
}

impl Stale {
    /// The smallest part covering both.
    fn union(self, other: Self) -> Self {
        match (self, other) {
            (Self::Nothing, stale) | (stale, Self::Nothing) => stale,
            (Self::Everything, _) | (_, Self::Everything) => Self::Everything,
            (Self::Region(a), Self::Region(b)) => {
                let (left, top) = (a.x.min(b.x), a.y.min(b.y));
                let (right, bottom) = (a.right().max(b.right()), a.bottom().max(b.bottom()));
                Self::Region(Rect::new(left, top, right - left, bottom - top))
            }
        }
    }

    /// The rectangle this covers in a frame of `size`, or `None` for nothing.
    fn rect(self, size: (u32, u32)) -> Option<Rect> {
        match self {
            Self::Nothing => None,
            Self::Region(rect) => Some(rect),
            Self::Everything => Some(Rect::new(0, 0, size.0, size.1)),
        }
    }
}

/// A buffer and the part of it that differs from the last presented frame.
struct Slot {
    buffer: Buffer,
    stale: Stale,
}

/// A window's shared memory buffers, all of one size.
pub(super) struct Buffers {
    pool: SlotPool,
    slots: Vec<Slot>,
    /// The physical size of each buffer, at least `content`.
    allocated: (u32, u32),
    /// The physical size each frame draws, at the top-left corner of the buffers.
    content: (u32, u32),
    /// Whether `content` changed since the last presented frame, which then shows nothing of
    /// what the window shows.
    resized: bool,
}

impl Buffers {
    /// The physical size each frame draws.
    pub(super) const fn size(&self) -> (u32, u32) {
        self.content
    }

    /// Whether the buffers are larger than the frames, so the compositor has to be told which
    /// part of them to show.
    pub(super) const fn cropped(&self) -> bool {
        self.content.0 != self.allocated.0 || self.content.1 != self.allocated.1
    }
}

/// Matches `buffers` to frames of `physical` size, keeping room to grow with `slack`, the buffer
/// scale of a window being resized interactively. Returns `false` when shared memory failed or
/// the size is too large; the caller tries again later.
pub(super) fn resize(
    buffers: &mut Option<Buffers>,
    shm: &Shm,
    physical: (u32, u32),
    slack: Option<u32>,
) -> bool {
    if physical.0 == 0 || physical.1 == 0 || physical.0 > MAX_SIDE || physical.1 > MAX_SIDE {
        log::warn!(
            "a {}x{} window cannot be drawn with the CPU",
            physical.0,
            physical.1
        );
        return false;
    }
    let allocated = buffers.as_ref().map(|current| current.allocated);
    let Some(size) = slack::buffer_size(physical, allocated, slack, MAX_SIDE) else {
        if let Some(current) = buffers.as_mut()
            && current.content != physical
        {
            current.content = physical;
            current.resized = true;
        }
        return true;
    };
    // Mid-resize, the pool stays and grows as needed; buffers the compositor still holds give
    // their memory back once it releases them. Otherwise a new pool fits the new size exactly.
    if let (Some(current), Some(_)) = (buffers.as_mut(), slack) {
        current.slots.clear();
        current.allocated = size;
        current.content = physical;
        current.resized = true;
        return true;
    }
    let Some(len) = buffer_len(size) else {
        return false;
    };
    match SlotPool::new(len, shm) {
        Ok(pool) => {
            *buffers = Some(Buffers {
                pool,
                slots: Vec::new(),
                allocated: size,
                content: physical,
                resized: true,
            });
            true
        }
        Err(error) => {
            log::warn!("could not allocate shared memory for a window: {error}");
            false
        }
    }
}

/// The bytes one buffer of `size` takes.
fn buffer_len((width, height): (u32, u32)) -> Option<usize> {
    usize::try_from(width)
        .ok()?
        .checked_mul(4)?
        .checked_mul(usize::try_from(height).ok()?)
}

/// Draws `scene` over `clear` into a free buffer, attaches it to `surface`, damages what changed
/// and commits it. `previous` is the scene the window shows, drawn over the same `clear`, or
/// `None` when that is unknown and everything has to be drawn.
///
/// Returns `false` when no buffer is free or shared memory failed; the caller tries again later.
pub(super) fn present(
    buffers: &mut Buffers,
    surface: &WlSurface,
    scene: &Scene,
    previous: Option<&Scene>,
    clear: Rgba,
) -> bool {
    let (width, height) = buffers.allocated;
    let (Ok(buffer_width), Ok(buffer_height)) = (i32::try_from(width), i32::try_from(height))
    else {
        return false;
    };
    let Some(stride) = buffer_width.checked_mul(4) else {
        return false;
    };
    let content = buffers.content;
    let changed = match previous {
        Some(previous) if !buffers.resized => {
            damage(previous, scene, content.0, content.1).map_or(Stale::Nothing, Stale::Region)
        }
        _ => Stale::Everything,
    };
    let free = buffers
        .slots
        .iter()
        .position(|slot| slot.buffer.canvas(&mut buffers.pool).is_some());
    let index = match free {
        Some(index) => index,
        None if buffers.slots.len() < MAX_BUFFERS => {
            match buffers.pool.create_buffer(
                buffer_width,
                buffer_height,
                stride,
                wl_shm::Format::Argb8888,
            ) {
                Ok((buffer, _)) => {
                    buffers.slots.push(Slot {
                        buffer,
                        stale: Stale::Everything,
                    });
                    buffers.slots.len() - 1
                }
                Err(error) => {
                    log::warn!("could not create a shared memory buffer: {error}");
                    return false;
                }
            }
        }
        None => return false,
    };
    let Some(slot) = buffers.slots.get(index) else {
        return false;
    };
    let Some(canvas) = slot.buffer.canvas(&mut buffers.pool) else {
        return false;
    };
    if let Some(region) = slot.stale.union(changed).rect(content)
        && !render_region(
            scene,
            width,
            height,
            clear,
            canvas,
            ChannelOrder::Bgra,
            region,
        )
    {
        log::warn!("could not draw a {width}x{height} window with the CPU");
        return false;
    }
    if let Err(error) = slot.buffer.attach_to(surface) {
        log::debug!("could not attach a shared memory buffer: {error:?}");
        return false;
    }
    // A commit that damages nothing may get no frame callback, which the next frame waits for,
    // so a frame that changes nothing damages everything.
    let damaged = changed
        .rect(content)
        .unwrap_or(Rect::new(0, 0, content.0, content.1));
    let to_i32 = |value: u32| i32::try_from(value).unwrap_or(i32::MAX);
    surface.damage_buffer(
        to_i32(damaged.x),
        to_i32(damaged.y),
        to_i32(damaged.width),
        to_i32(damaged.height),
    );
    surface.commit();
    buffers.resized = false;
    for (other, slot) in buffers.slots.iter_mut().enumerate() {
        slot.stale = if other == index {
            Stale::Nothing
        } else {
            slot.stale.union(changed)
        };
    }
    true
}

#[cfg(test)]
mod tests {
    use super::{Rect, Stale};

    #[test]
    fn stale_parts_grow_to_cover_each_other() {
        let a = Stale::Region(Rect::new(10, 10, 5, 5));
        let b = Stale::Region(Rect::new(2, 12, 4, 10));
        assert_eq!(a.union(b), Stale::Region(Rect::new(2, 10, 13, 12)));
        assert_eq!(a.union(Stale::Nothing), a);
        assert_eq!(Stale::Nothing.union(b), b);
        assert_eq!(a.union(Stale::Everything), Stale::Everything);
        assert_eq!(Stale::Everything.rect((4, 3)), Some(Rect::new(0, 0, 4, 3)));
        assert_eq!(Stale::Nothing.rect((4, 3)), None);
    }
}
