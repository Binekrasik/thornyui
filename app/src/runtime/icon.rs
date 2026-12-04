//! Window icons for `xdg_toplevel_icon_v1`: images scaled to the compositor's sizes in shared
//! memory buffers.
use crate::settings::Icon;
use smithay_client_toolkit::shm::{Shm, raw::RawPool};
use thornyui::Image;
use wayland_client::{
    Dispatch, QueueHandle,
    protocol::{wl_buffer::WlBuffer, wl_shm},
};
use wayland_protocols::xdg::toplevel_icon::v1::client::{
    xdg_toplevel_icon_manager_v1::XdgToplevelIconManagerV1, xdg_toplevel_icon_v1::XdgToplevelIconV1,
};

/// The largest icon side sent to the compositor, in pixels.
const MAX_SIZE: u32 = 512;
/// The most samples per axis taken for one icon pixel when shrinking an image.
const MAX_SAMPLES: u32 = 8;

/// The shared memory behind an icon. The compositor may read the buffers for as long as the
/// icon is set, so they live until the window's icon changes or the window closes.
pub(super) struct IconBuffers {
    buffers: Vec<WlBuffer>,
    _pool: Option<RawPool>,
}

impl Drop for IconBuffers {
    fn drop(&mut self) {
        for buffer in &self.buffers {
            buffer.destroy();
        }
    }
}

/// The square sizes to draw `icon` at: the compositor's preferences, or else each image's own
/// size.
pub(super) fn sizes(icon: &Icon, preferred: &[i32]) -> Vec<u32> {
    let mut sizes: Vec<u32> = if preferred.is_empty() {
        icon.images()
            .iter()
            .map(|image| image.width().max(image.height()))
            .collect()
    } else {
        preferred
            .iter()
            .filter_map(|&size| u32::try_from(size).ok())
            .collect()
    };
    sizes.retain(|&size| size > 0);
    for size in &mut sizes {
        *size = (*size).min(MAX_SIZE);
    }
    sizes.sort_unstable();
    sizes.dedup();
    sizes
}

/// Builds `icon` for the toplevel icon protocol: its name and a buffer per size.
pub(super) fn create<D>(
    icon: &Icon,
    preferred: &[i32],
    manager: &XdgToplevelIconManagerV1,
    shm: &Shm,
    qh: &QueueHandle<D>,
) -> (XdgToplevelIconV1, IconBuffers)
where
    D: Dispatch<XdgToplevelIconV1, ()> + Dispatch<WlBuffer, ()> + 'static,
{
    let proxy = manager.create_icon(qh, ());
    if let Some(name) = icon.name() {
        proxy.set_name(name.to_owned());
    }
    let images: Vec<(u32, Vec<u8>)> = sizes(icon, preferred)
        .into_iter()
        .filter_map(|size| Some((size, argb(pick(icon.images(), size)?, size))))
        .collect();
    let total: usize = images.iter().map(|(_, pixels)| pixels.len()).sum();
    let mut buffers = Vec::new();
    let mut pool = None;
    if total > 0 {
        match RawPool::new(total, shm) {
            Ok(mut raw) => {
                let mut offset = 0;
                for (size, pixels) in &images {
                    raw.mmap()[offset..offset + pixels.len()].copy_from_slice(pixels);
                    let (Ok(side), Ok(start), Ok(stride)) = (
                        i32::try_from(*size),
                        i32::try_from(offset),
                        i32::try_from(size * 4),
                    ) else {
                        continue;
                    };
                    let buffer = raw.create_buffer(
                        start,
                        side,
                        side,
                        stride,
                        wl_shm::Format::Argb8888,
                        (),
                        qh,
                    );
                    proxy.add_buffer(&buffer, 1);
                    buffers.push(buffer);
                    offset += pixels.len();
                }
                pool = Some(raw);
            }
            Err(error) => log::warn!("could not share the window icon's pixels: {error}"),
        }
    }
    (
        proxy,
        IconBuffers {
            buffers,
            _pool: pool,
        },
    )
}

/// The image to draw a `size` icon from: the smallest at least that large, or the largest.
fn pick(images: &[std::sync::Arc<Image>], size: u32) -> Option<&Image> {
    let longest = |image: &Image| image.width().max(image.height());
    images
        .iter()
        .filter(|image| longest(image) >= size)
        .min_by_key(|image| longest(image))
        .or_else(|| images.iter().max_by_key(|image| longest(image)))
        .map(AsRef::as_ref)
}

/// `image` fitted into a `size` square, centered, as premultiplied little-endian ARGB8888,
/// which is the byte order B, G, R, A.
pub(super) fn argb(image: &Image, size: u32) -> Vec<u8> {
    let (width, height) = (image.width(), image.height());
    let square = width.max(height);
    // Where the image sits in the square, in image pixels.
    let (left, top) = ((square - width) / 2, (square - height) / 2);
    let step = f64::from(square) / f64::from(size);
    let samples = square.div_ceil(size).clamp(1, MAX_SAMPLES);
    let mut out = Vec::with_capacity(size as usize * size as usize * 4);
    for y in 0..size {
        for x in 0..size {
            let mut sum = [0.0_f64; 4];
            for sy in 0..samples {
                for sx in 0..samples {
                    let px = (f64::from(x) + (f64::from(sx) + 0.5) / f64::from(samples)) * step;
                    let py = (f64::from(y) + (f64::from(sy) + 0.5) / f64::from(samples)) * step;
                    #[expect(
                        clippy::cast_possible_truncation,
                        clippy::cast_sign_loss,
                        reason = "sample positions are small and positive"
                    )]
                    let (px, py) = (px as u32, py as u32);
                    let pixel = px
                        .checked_sub(left)
                        .zip(py.checked_sub(top))
                        .and_then(|(ix, iy)| image.pixel(ix, iy))
                        .unwrap_or([0; 4]);
                    let alpha = f64::from(pixel[3]) / 255.0;
                    sum[0] += f64::from(pixel[0]) * alpha;
                    sum[1] += f64::from(pixel[1]) * alpha;
                    sum[2] += f64::from(pixel[2]) * alpha;
                    sum[3] += f64::from(pixel[3]);
                }
            }
            let count = f64::from(samples * samples);
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "averages of bytes stay within 0..=255"
            )]
            let channel = |value: f64| (value / count).round().clamp(0.0, 255.0) as u8;
            out.extend_from_slice(&[
                channel(sum[2]),
                channel(sum[1]),
                channel(sum[0]),
                channel(sum[3]),
            ]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{argb, sizes};
    use crate::settings::Icon;
    use thornyui::Image;

    fn solid(width: u32, height: u32, color: [u8; 4]) -> Image {
        let pixels = color.repeat((width * height) as usize);
        Image::from_rgba(width, height, pixels).expect("valid image")
    }

    #[test]
    fn sizes_follow_the_compositor_or_the_images() {
        let icon = Icon::image(solid(48, 48, [255; 4])).with_image(solid(16, 8, [255; 4]));
        assert_eq!(sizes(&icon, &[]), vec![16, 48]);
        assert_eq!(sizes(&icon, &[64, 32, 32, 0]), vec![32, 64]);
        assert_eq!(sizes(&icon, &[4096]), vec![512]);
        assert_eq!(sizes(&Icon::named("x"), &[]), Vec::<u32>::new());
    }

    #[test]
    fn pixels_are_premultiplied_bgra() {
        let image = solid(4, 4, [200, 100, 50, 128]);
        let out = argb(&image, 2);
        assert_eq!(out.len(), 2 * 2 * 4);
        let [b, g, r, a] = [out[0], out[1], out[2], out[3]];
        assert_eq!(a, 128);
        assert!(r.abs_diff(100) <= 1 && g.abs_diff(50) <= 1 && b.abs_diff(25) <= 1);
    }

    #[test]
    fn wide_images_are_centered_on_a_square() {
        let image = solid(4, 2, [255, 0, 0, 255]);
        let out = argb(&image, 4);
        let alpha = |x: usize, y: usize| out[(y * 4 + x) * 4 + 3];
        assert_eq!(alpha(0, 0), 0);
        assert_eq!(alpha(0, 1), 255);
        assert_eq!(alpha(3, 2), 255);
        assert_eq!(alpha(3, 3), 0);
    }
}
