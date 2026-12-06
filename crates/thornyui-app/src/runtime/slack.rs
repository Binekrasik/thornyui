//! Room to grow for a window's buffers while the compositor resizes it interactively.
//!
//! Replacing a window's buffers on every size a drag passes through costs more than drawing most
//! frames: a swapchain waits for the GPU to go idle, and shared memory buffers are unmapped and
//! mapped again. During an interactive resize the buffers are larger than the window instead,
//! and the window's viewport crops them to the part each frame draws.

/// How much larger than the window the buffers grow while the window is resized interactively,
/// in buffer pixels per buffer scale.
const SLACK: u32 = 256;

/// The buffer size `content`-sized frames need, or `None` when the `allocated` size will do.
///
/// With `slack`, the buffer scale of a window being resized interactively, the buffers keep or
/// grow to up to [`SLACK`] buffer pixels per scale larger than the frames in each direction, so
/// most sizes the resize passes through reuse them. Grown sides are multiples of the buffer
/// scale and never exceed `max` unless the frame does. Without `slack`, the buffers match the
/// frames exactly.
pub(super) fn buffer_size(
    (width, height): (u32, u32),
    allocated: Option<(u32, u32)>,
    slack: Option<u32>,
    max: u32,
) -> Option<(u32, u32)> {
    let Some(scale) = slack else {
        return (allocated != Some((width, height))).then_some((width, height));
    };
    let step = SLACK.saturating_mul(scale.max(1));
    let fits = |extent: u32, allocated: u32| extent <= allocated && allocated - extent <= 2 * step;
    if allocated.is_some_and(|(w, h)| fits(width, w) && fits(height, h)) {
        return None;
    }
    let grown = |extent: u32| {
        let grown = extent.div_ceil(step).saturating_add(1).saturating_mul(step);
        if grown <= max { grown } else { extent }
    };
    Some((grown(width), grown(height)))
}

#[cfg(test)]
mod tests {
    use super::{SLACK, buffer_size};

    #[test]
    fn buffers_match_frames_unless_resized_interactively() {
        assert_eq!(buffer_size((640, 480), None, None, 8192), Some((640, 480)));
        assert_eq!(buffer_size((640, 480), Some((640, 480)), None, 8192), None);
        assert_eq!(
            buffer_size((640, 480), Some((1024, 768)), None, 8192),
            Some((640, 480))
        );
    }

    #[test]
    fn buffers_keep_room_to_grow_while_resized_interactively() {
        // Rounded up to the step, in multiples of the buffer scale, plus one more step.
        assert_eq!(
            buffer_size((640, 480), None, Some(1), 8192),
            Some((4 * SLACK, 3 * SLACK))
        );
        assert_eq!(
            buffer_size((640, 480), None, Some(2), 8192),
            Some((6 * SLACK, 4 * SLACK))
        );
        // Sizes that fit reuse the buffers; growing past it or shrinking far below it does not.
        assert_eq!(
            buffer_size((640, 480), Some((640, 480)), Some(1), 8192),
            None
        );
        let allocated = Some((3 * SLACK, 3 * SLACK));
        assert_eq!(buffer_size((700, 600), allocated, Some(1), 8192), None);
        assert_eq!(buffer_size((260, 300), allocated, Some(1), 8192), None);
        assert_eq!(
            buffer_size((800, 600), allocated, Some(1), 8192),
            Some((5 * SLACK, 4 * SLACK))
        );
        assert_eq!(
            buffer_size((200, 600), allocated, Some(1), 8192),
            Some((2 * SLACK, 4 * SLACK))
        );
        // Never past the largest side.
        assert_eq!(
            buffer_size((8000, 600), None, Some(1), 8192),
            Some((8000, 4 * SLACK))
        );
    }
}
