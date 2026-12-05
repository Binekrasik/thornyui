//! Draws a [`Scene`] with wgpu, into any render target or headlessly into an [`Image`].
//!
//! [`Renderer`] works with a device and texture the application owns, such as a window surface's
//! current texture. [`Headless`] owns its device and returns frames as CPU images, for tests,
//! thumbnails and screenshots.
//!
//! Colors blend as sRGB values, matching the theme's contrast math. Images live in texture atlas
//! pages; an image's texture is freed once its last [`Arc`] is dropped, or sooner when a page needs
//! the room and the image was not drawn in the current frame.
use crate::{
    Rgba,
    geometry::Bounds,
    images::Image,
    scene::{Primitive, Scene},
};
use std::{
    collections::HashMap,
    fmt,
    sync::{Arc, Weak, mpsc},
};

/// Floats per instance: bounds, clip, color, border color, texture coordinates, parameters.
const INSTANCE_FLOATS: usize = 24;
const INSTANCE_BYTES: u64 = (INSTANCE_FLOATS * 4) as u64;
const MIN_PAGE_SIZE: u32 = 2048;
const KIND_BOX: f32 = 0.0;
const KIND_IMAGE: f32 = 1.0;
const KIND_MASK: f32 = 2.0;

/// Draws scenes into textures of one format on one device.
pub struct Renderer {
    format: wgpu::TextureFormat,
    pipeline: wgpu::RenderPipeline,
    globals: wgpu::Buffer,
    globals_group: wgpu::BindGroup,
    page_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    instances: wgpu::Buffer,
    atlas: Atlas,
    frame: u64,
}

impl Renderer {
    /// Builds the pipeline for render targets of `format`.
    ///
    /// Non-sRGB formats such as `Rgba8Unorm` or `Bgra8Unorm` store the blended sRGB values as
    /// they are; sRGB formats get the same colors after the hardware's encoding.
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let globals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("thornyui globals"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let page_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("thornyui atlas page"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline = pipeline(device, format, &[&globals_layout, &page_layout]);
        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("thornyui globals"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let globals_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("thornyui globals"),
            layout: &globals_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: globals.as_entire_binding(),
            }],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("thornyui atlas sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..wgpu::SamplerDescriptor::default()
        });
        let instances = instance_buffer(device, 256);
        let mut renderer = Self {
            format,
            pipeline,
            globals,
            globals_group,
            page_layout,
            sampler,
            instances,
            atlas: Atlas::default(),
            frame: 0,
        };
        renderer.add_page(device, MIN_PAGE_SIZE);
        renderer
    }

    /// The render target format this renderer was built for.
    pub const fn format(&self) -> wgpu::TextureFormat {
        self.format
    }

    /// Draws `scene` into the `width` × `height` pixels at the top-left corner of `target`, a view
    /// of a texture in this renderer's format at least that large, and submits the work to
    /// `queue`.
    ///
    /// `clear` replaces the target's contents first; `None` draws over them. Images too large for
    /// the device's textures are skipped.
    #[expect(
        clippy::too_many_arguments,
        reason = "the device, queue and target belong to the caller and change between frames"
    )]
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &wgpu::TextureView,
        width: u32,
        height: u32,
        scene: &Scene,
        clear: Option<Rgba>,
    ) -> wgpu::SubmissionIndex {
        self.frame += 1;
        let (data, batches) = self.prepare(device, queue, scene);
        let needed = data.len() / INSTANCE_FLOATS;
        if needed as u64 * INSTANCE_BYTES > self.instances.size() {
            self.instances = instance_buffer(device, needed.next_power_of_two());
        }
        if !data.is_empty() {
            queue.write_buffer(&self.instances, 0, bytemuck::cast_slice(&data));
        }
        let srgb = if self.format.is_srgb() { 1.0 } else { 0.0 };
        let globals = [
            crate::geometry::coordinate(width.max(1)),
            crate::geometry::coordinate(height.max(1)),
            srgb,
            0.0,
        ];
        queue.write_buffer(&self.globals, 0, bytemuck::cast_slice(&globals));

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("thornyui frame"),
        });
        {
            let load = clear.map_or(wgpu::LoadOp::Load, |color| {
                let [red, green, blue, alpha] = color.to_array().map(f64::from);
                let mut clear = wgpu::Color {
                    r: red * alpha,
                    g: green * alpha,
                    b: blue * alpha,
                    a: alpha,
                };
                if self.format.is_srgb() {
                    let linear = |c: f64| {
                        if c <= 0.04045 {
                            c / 12.92
                        } else {
                            ((c + 0.055) / 1.055).powf(2.4)
                        }
                    };
                    clear.r = linear(red) * alpha;
                    clear.g = linear(green) * alpha;
                    clear.b = linear(blue) * alpha;
                }
                wgpu::LoadOp::Clear(clear)
            });
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("thornyui pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            #[expect(
                clippy::cast_precision_loss,
                reason = "texture sizes are far below 2^24"
            )]
            pass.set_viewport(
                0.0,
                0.0,
                width.max(1) as f32,
                height.max(1) as f32,
                0.0,
                1.0,
            );
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.globals_group, &[]);
            pass.set_vertex_buffer(0, self.instances.slice(..));
            for batch in &batches {
                pass.set_bind_group(1, &self.atlas.pages[batch.page].group, &[]);
                pass.draw(0..4, batch.start..batch.end);
            }
        }
        let index = queue.submit([encoder.finish()]);
        self.atlas.purge_dropped();
        index
    }

    /// Converts the scene into instance data and draw batches, uploading new images.
    fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
    ) -> (Vec<f32>, Vec<Batch>) {
        let scale = scene.scale();
        let max_side = device.limits().max_texture_dimension_2d;
        let mut data = Vec::with_capacity(scene.len() * INSTANCE_FLOATS);
        let mut batches: Vec<Batch> = Vec::new();
        for primitive in scene.primitives() {
            let (instance, page) = match primitive {
                Primitive::Quad { quad, clip } => (
                    Instance {
                        bounds: physical(quad.bounds, scale),
                        clip: *clip,
                        color: quad.fill,
                        border_color: quad.border_color,
                        uv: [0.0; 4],
                        params: [
                            quad.corner_radius * scale,
                            quad.border_width * scale,
                            KIND_BOX,
                        ],
                    },
                    None,
                ),
                Primitive::Image {
                    bounds,
                    clip,
                    image,
                    opacity,
                } => {
                    let Some((page, uv)) = self.upload(device, queue, image, max_side) else {
                        continue;
                    };
                    let color = Rgba {
                        alpha: *opacity,
                        ..Rgba::TRANSPARENT
                    };
                    (
                        textured(*bounds, *clip, color, uv, KIND_IMAGE, scale),
                        Some(page),
                    )
                }
                Primitive::Mask {
                    bounds,
                    clip,
                    image,
                    color,
                } => {
                    let Some((page, uv)) = self.upload(device, queue, image, max_side) else {
                        continue;
                    };
                    (
                        textured(*bounds, *clip, *color, uv, KIND_MASK, scale),
                        Some(page),
                    )
                }
            };
            instance.write(&mut data, scale);
            let index = u32::try_from(data.len() / INSTANCE_FLOATS - 1).unwrap_or(u32::MAX);
            // Boxes join any run; images join a run on their page or one that samples nothing yet.
            match (batches.last_mut(), page) {
                (Some(batch), None) => batch.end = index + 1,
                (Some(batch), Some(page)) if batch.page == page || !batch.textured => {
                    batch.page = page;
                    batch.textured = true;
                    batch.end = index + 1;
                }
                (_, page) => batches.push(Batch {
                    page: page.unwrap_or(0),
                    textured: page.is_some(),
                    start: index,
                    end: index + 1,
                }),
            }
        }
        (data, batches)
    }

    /// The atlas page and texture coordinates of `image`, uploading it when missing.
    fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        image: &Arc<Image>,
        max_side: u32,
    ) -> Option<(usize, [f32; 4])> {
        if let Some(entry) = self.atlas.entries.get_mut(&image.id()) {
            entry.last_used = self.frame;
            return Some((entry.page, entry.uv));
        }
        let padded = (
            image.width().checked_add(2)?,
            image.height().checked_add(2)?,
        );
        if padded.0 > max_side || padded.1 > max_side {
            return None;
        }
        let size = etagere::size2(i32::try_from(padded.0).ok()?, i32::try_from(padded.1).ok()?);
        let allocation = (0..self.atlas.pages.len())
            .find_map(|page| self.atlas.allocate(page, size, self.frame))
            .or_else(|| {
                let page_side = padded
                    .0
                    .max(padded.1)
                    .next_power_of_two()
                    .clamp(MIN_PAGE_SIZE.min(max_side), max_side);
                let page = self.add_page(device, page_side);
                self.atlas.allocate(page, size, self.frame)
            })?;
        let (page, allocation) = allocation;
        let origin = allocation.rectangle.min;
        let (x, y) = (u32::try_from(origin.x).ok()?, u32::try_from(origin.y).ok()?);
        let page_ref = &self.atlas.pages[page];
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &page_ref.texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            &padded_premultiplied(image),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded.0 * 4),
                rows_per_image: Some(padded.1),
            },
            wgpu::Extent3d {
                width: padded.0,
                height: padded.1,
                depth_or_array_layers: 1,
            },
        );
        let extent = crate::geometry::coordinate(page_ref.side);
        let uv = [
            crate::geometry::coordinate(x + 1) / extent,
            crate::geometry::coordinate(y + 1) / extent,
            crate::geometry::coordinate(x + 1 + image.width()) / extent,
            crate::geometry::coordinate(y + 1 + image.height()) / extent,
        ];
        self.atlas.entries.insert(
            image.id(),
            Entry {
                page,
                alloc: allocation.id,
                uv,
                image: Arc::downgrade(image),
                last_used: self.frame,
            },
        );
        Some((page, uv))
    }

    fn add_page(&mut self, device: &wgpu::Device, side: u32) -> usize {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("thornyui atlas page"),
            size: wgpu::Extent3d {
                width: side,
                height: side,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("thornyui atlas page"),
            layout: &self.page_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        let edge = i32::try_from(side).unwrap_or(i32::MAX);
        self.atlas.pages.push(Page {
            texture,
            group,
            side,
            allocator: etagere::AtlasAllocator::new(etagere::size2(edge, edge)),
        });
        self.atlas.pages.len() - 1
    }

    /// The number of images with a texture, for diagnostics.
    pub fn cached_images(&self) -> usize {
        self.atlas.entries.len()
    }
}

fn pipeline(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    layouts: &[&wgpu::BindGroupLayout; 2],
) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("thornyui shader"),
        source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("thornyui pipeline layout"),
        bind_group_layouts: &[Some(layouts[0]), Some(layouts[1])],
        immediate_size: 0,
    });
    let attributes = wgpu::vertex_attr_array![
        0 => Float32x4,
        1 => Float32x4,
        2 => Float32x4,
        3 => Float32x4,
        4 => Float32x4,
        5 => Float32x4,
    ];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("thornyui pipeline"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: INSTANCE_BYTES,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &attributes,
            })],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleStrip,
            ..wgpu::PrimitiveState::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn instance_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("thornyui instances"),
        size: capacity.max(1) as u64 * INSTANCE_BYTES,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// The image's premultiplied pixels inside a one-pixel transparent border, so filtering at its
/// edges never reads a neighbor in the atlas.
fn padded_premultiplied(image: &Image) -> Vec<u8> {
    let width = image.width() as usize;
    let padded_width = width + 2;
    let mut out = vec![0; padded_width * (image.height() as usize + 2) * 4];
    for (row, source) in image.pixels().chunks_exact(width * 4).enumerate() {
        let start = ((row + 1) * padded_width + 1) * 4;
        for (target, pixel) in out[start..start + width * 4]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(source.as_chunks::<4>().0)
        {
            let alpha = u16::from(pixel[3]);
            let premultiply =
                |c: u8| u8::try_from((u16::from(c) * alpha + 127) / 255).unwrap_or(255);
            *target = [
                premultiply(pixel[0]),
                premultiply(pixel[1]),
                premultiply(pixel[2]),
                pixel[3],
            ];
        }
    }
    out
}

fn physical(bounds: Bounds, scale: f32) -> Bounds {
    Bounds::new(
        bounds.x * scale,
        bounds.y * scale,
        bounds.width * scale,
        bounds.height * scale,
    )
}

/// An image instance with its corners snapped to whole physical pixels.
fn textured(
    bounds: Bounds,
    clip: Bounds,
    color: Rgba,
    uv: [f32; 4],
    kind: f32,
    scale: f32,
) -> Instance {
    let bounds = physical(bounds, scale);
    let (left, top) = (bounds.x.round(), bounds.y.round());
    let (right, bottom) = (bounds.right().round(), bounds.bottom().round());
    Instance {
        bounds: Bounds::new(left, top, right - left, bottom - top),
        clip,
        color,
        border_color: Rgba::TRANSPARENT,
        uv,
        params: [0.0, 0.0, kind],
    }
}

/// One primitive as the shader reads it. `bounds` is physical; `clip` is still logical.
struct Instance {
    bounds: Bounds,
    clip: Bounds,
    color: Rgba,
    border_color: Rgba,
    uv: [f32; 4],
    params: [f32; 3],
}

impl Instance {
    fn write(&self, data: &mut Vec<f32>, scale: f32) {
        let clip = physical(self.clip, scale);
        data.extend_from_slice(&[
            self.bounds.x,
            self.bounds.y,
            self.bounds.width,
            self.bounds.height,
            clip.x,
            clip.y,
            clip.right(),
            clip.bottom(),
        ]);
        data.extend_from_slice(&self.color.to_array());
        data.extend_from_slice(&self.border_color.to_array());
        data.extend_from_slice(&self.uv);
        data.extend_from_slice(&self.params);
        data.push(0.0);
    }
}

/// A run of instances drawn with one atlas page bound.
struct Batch {
    page: usize,
    /// Whether an instance in the run samples the page, so the page cannot change.
    textured: bool,
    start: u32,
    end: u32,
}

struct Page {
    texture: wgpu::Texture,
    group: wgpu::BindGroup,
    side: u32,
    allocator: etagere::AtlasAllocator,
}

struct Entry {
    page: usize,
    alloc: etagere::AllocId,
    uv: [f32; 4],
    image: Weak<Image>,
    last_used: u64,
}

#[derive(Default)]
struct Atlas {
    pages: Vec<Page>,
    entries: HashMap<u64, Entry>,
}

impl Atlas {
    /// Allocates in `page`, evicting that page's images not drawn this frame when it is full.
    fn allocate(
        &mut self,
        page: usize,
        size: etagere::Size,
        frame: u64,
    ) -> Option<(usize, etagere::Allocation)> {
        if let Some(allocation) = self.pages[page].allocator.allocate(size) {
            return Some((page, allocation));
        }
        let stale: Vec<u64> = self
            .entries
            .iter()
            .filter(|(_, entry)| entry.page == page && entry.last_used < frame)
            .map(|(id, _)| *id)
            .collect();
        if stale.is_empty() {
            return None;
        }
        for id in stale {
            self.remove(id);
        }
        self.pages[page]
            .allocator
            .allocate(size)
            .map(|allocation| (page, allocation))
    }

    fn remove(&mut self, id: u64) {
        if let Some(entry) = self.entries.remove(&id) {
            self.pages[entry.page].allocator.deallocate(entry.alloc);
        }
    }

    /// Frees the textures of images nobody holds any more.
    fn purge_dropped(&mut self) {
        let dropped: Vec<u64> = self
            .entries
            .iter()
            .filter(|(_, entry)| entry.image.strong_count() == 0)
            .map(|(id, _)| *id)
            .collect();
        for id in dropped {
            self.remove(id);
        }
    }
}

/// Why a headless renderer could not start or read a frame back.
#[derive(Debug)]
pub enum HeadlessError {
    /// No graphics adapter is available.
    Adapter(wgpu::RequestAdapterError),
    /// The adapter refused to create a device.
    Device(wgpu::RequestDeviceError),
    /// A frame side is zero or larger than the device's texture limit.
    InvalidSize {
        /// Requested width in pixels.
        width: u32,
        /// Requested height in pixels.
        height: u32,
        /// Largest side the device supports.
        max_side: u32,
    },
    /// The rendered frame could not be read back.
    Readback(String),
}

impl fmt::Display for HeadlessError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Adapter(error) => write!(f, "no graphics adapter: {error}"),
            Self::Device(error) => write!(f, "could not create a graphics device: {error}"),
            Self::InvalidSize {
                width,
                height,
                max_side,
            } => write!(
                f,
                "{width} × {height} is outside 1..={max_side} pixels per side"
            ),
            Self::Readback(reason) => write!(f, "could not read the frame back: {reason}"),
        }
    }
}

impl std::error::Error for HeadlessError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Adapter(error) => Some(error),
            Self::Device(error) => Some(error),
            Self::InvalidSize { .. } | Self::Readback(_) => None,
        }
    }
}

/// A renderer with its own device that draws scenes into CPU images, with no window or display.
pub struct Headless {
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: Renderer,
    adapter: wgpu::AdapterInfo,
}

impl Headless {
    /// Opens the default graphics adapter, honoring wgpu's `WGPU_BACKEND` and
    /// `WGPU_ADAPTER_NAME` environment variables.
    ///
    /// # Errors
    /// Returns an error when no adapter or device is available.
    pub fn new() -> Result<Self, HeadlessError> {
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapter = pollster::block_on(wgpu::util::initialize_adapter_from_env_or_default(
            &instance, None,
        ))
        .map_err(HeadlessError::Adapter)?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("thornyui headless"),
            required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
            ..wgpu::DeviceDescriptor::default()
        }))
        .map_err(HeadlessError::Device)?;
        let renderer = Renderer::new(&device, wgpu::TextureFormat::Rgba8Unorm);
        Ok(Self {
            device,
            queue,
            renderer,
            adapter: adapter.get_info(),
        })
    }

    /// The adapter the frames are drawn on.
    pub const fn adapter(&self) -> &wgpu::AdapterInfo {
        &self.adapter
    }

    /// The renderer, for diagnostics such as [`Renderer::cached_images`].
    pub const fn renderer(&self) -> &Renderer {
        &self.renderer
    }

    /// Draws `scene` over `background` into a `width` × `height` physical-pixel image.
    ///
    /// # Errors
    /// Returns an error when a side is zero, exceeds the device's limit, or the frame cannot be
    /// read back.
    pub fn render(
        &mut self,
        scene: &Scene,
        width: u32,
        height: u32,
        background: Rgba,
    ) -> Result<Image, HeadlessError> {
        let max_side = self.device.limits().max_texture_dimension_2d;
        if width == 0 || height == 0 || width > max_side || height > max_side {
            return Err(HeadlessError::InvalidSize {
                width,
                height,
                max_side,
            });
        }
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("thornyui headless target"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.renderer.render(
            &self.device,
            &self.queue,
            &view,
            width,
            height,
            scene,
            Some(background),
        );

        let row = width * 4;
        let stride =
            row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("thornyui readback"),
            size: u64::from(stride) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("thornyui readback"),
            });
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(stride),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit([encoder.finish()]);

        let (sender, receiver) = mpsc::channel();
        readback.map_async(wgpu::MapMode::Read, .., move |result| {
            let _ = sender.send(result);
        });
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|error| HeadlessError::Readback(error.to_string()))?;
        receiver
            .recv()
            .map_err(|error| HeadlessError::Readback(error.to_string()))?
            .map_err(|error| HeadlessError::Readback(error.to_string()))?;
        let mut pixels = Vec::with_capacity(row as usize * height as usize);
        {
            let mapped = readback
                .get_mapped_range(..)
                .map_err(|error| HeadlessError::Readback(error.to_string()))?;
            for line in mapped.chunks_exact(stride as usize) {
                pixels.extend_from_slice(&line[..row as usize]);
            }
        }
        readback.unmap();
        Image::from_premultiplied_rgba(width, height, pixels)
            .ok_or_else(|| HeadlessError::Readback("unexpected frame size".to_owned()))
    }
}
