//! Draws a [`Scene`] with wgpu, into any render target or headlessly into an [`Image`].
//!
//! [`Renderer`] works with a device and texture the application owns, such as a window surface's
//! current texture. [`Headless`] owns its device and returns frames as CPU images, for tests,
//! thumbnails and screenshots.
//!
//! Colors blend as sRGB values, matching the theme's contrast math. Images live in RGBA texture
//! atlas pages and masks, such as glyphs, in single-channel pages a quarter of the size. An
//! image's texture is freed once its last [`Arc`] is dropped, or sooner when a page needs the
//! room and the image was not drawn in the current frame, and a page left empty is freed too.
use crate::{
    Rgba,
    geometry::Bounds,
    images::Image,
    scene::{Glow, Primitive, Scene, Shadow},
};
use std::{
    collections::HashMap,
    fmt,
    sync::{Arc, Weak, mpsc},
};

/// Floats per instance: bounds, clip, color, border color, texture coordinates, parameters,
/// corner radii, gradient end color, gradient and shadow flags and clip corner radii.
const INSTANCE_FLOATS: usize = 40;
const INSTANCE_BYTES: u64 = (INSTANCE_FLOATS * 4) as u64;
const MIN_PAGE_SIZE: u32 = 2048;
const KIND_BOX: f32 = 0.0;
const KIND_IMAGE: f32 = 1.0;
const KIND_MASK: f32 = 2.0;
const KIND_SHADOW: f32 = 3.0;
const KIND_GLOW: f32 = 4.0;

/// Draws scenes into textures of one format on one device.
pub struct Renderer {
    format: wgpu::TextureFormat,
    pipeline: wgpu::RenderPipeline,
    globals: wgpu::Buffer,
    globals_group: wgpu::BindGroup,
    page_layout: wgpu::BindGroupLayout,
    /// The layout of the globals, kept for the opacity group pipeline.
    globals_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    instances: wgpu::Buffer,
    atlas: Atlas,
    frame: u64,
    /// What opacity groups draw with, made when a scene first has one.
    groups: Option<GroupTargets>,
}

/// The offscreen textures opacity groups draw into, one per nesting level, and the pipeline
/// that draws into them. They hold blended sRGB values in `Rgba8Unorm`, like atlas images, so a
/// finished group composites onto its parent like an image.
struct GroupTargets {
    pipeline: wgpu::RenderPipeline,
    globals: wgpu::Buffer,
    globals_group: wgpu::BindGroup,
    levels: Vec<GroupTarget>,
}

struct GroupTarget {
    view: wgpu::TextureView,
    group: wgpu::BindGroup,
    width: u32,
    height: u32,
}

/// Which texture a render pass draws into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PassTarget {
    /// The caller's target.
    Frame,
    /// The opacity group texture of this nesting level.
    Group(usize),
}

/// A render pass: its target, whether it starts by clearing, and the instances it draws.
struct Pass {
    target: PassTarget,
    clear: bool,
    batches: Vec<Batch>,
}

impl Pass {
    /// Adds the instance at `index`, which samples `source` if anything. Boxes join any run;
    /// images join a run on their texture or one that samples nothing yet.
    fn push(&mut self, index: u32, source: Option<Source>) {
        match (self.batches.last_mut(), source) {
            (Some(batch), None) => batch.end = index + 1,
            (Some(batch), Some(source)) if batch.source == source || !batch.textured => {
                batch.source = source;
                batch.textured = true;
                batch.end = index + 1;
            }
            (_, source) => self.batches.push(Batch {
                source: source.unwrap_or(Source::Page(0)),
                textured: source.is_some(),
                start: index,
                end: index + 1,
            }),
        }
    }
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
            globals_layout,
            sampler,
            instances,
            atlas: Atlas::default(),
            frame: 0,
            groups: None,
        };
        renderer.add_page(device, MIN_PAGE_SIZE, false);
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
        let depth = group_depth(scene);
        if depth > 0 {
            self.prepare_groups(device, depth, width.max(1), height.max(1));
        }
        let (data, passes) = self.prepare(device, queue, scene);
        let needed = data.len() / INSTANCE_FLOATS;
        if needed as u64 * INSTANCE_BYTES > self.instances.size() {
            self.instances = instance_buffer(device, needed.next_power_of_two());
        }
        if !data.is_empty() {
            queue.write_buffer(&self.instances, 0, bytemuck::cast_slice(&data));
        }
        let srgb = if self.format.is_srgb() { 1.0 } else { 0.0 };
        let viewport = [
            crate::geometry::coordinate(width.max(1)),
            crate::geometry::coordinate(height.max(1)),
        ];
        queue.write_buffer(
            &self.globals,
            0,
            bytemuck::cast_slice(&[viewport[0], viewport[1], srgb, 0.0]),
        );
        if let Some(groups) = &self.groups {
            queue.write_buffer(
                &groups.globals,
                0,
                bytemuck::cast_slice(&[viewport[0], viewport[1], 0.0, 0.0]),
            );
        }

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("thornyui frame"),
        });
        self.encode(&mut encoder, &passes, target, clear, viewport);
        let index = queue.submit([encoder.finish()]);
        self.atlas.purge_dropped();
        self.atlas.reclaim_empty_pages();
        index
    }

    /// Records `passes` into `encoder`: the frame passes into `target`, cleared to `clear` by
    /// the first, and the opacity group passes into their textures.
    fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        passes: &[Pass],
        target: &wgpu::TextureView,
        clear: Option<Rgba>,
        viewport: [f32; 2],
    ) {
        let mut frame_cleared = false;
        for pass in passes {
            let (view, pipeline, globals, load) = match pass.target {
                PassTarget::Frame => {
                    let load = if frame_cleared {
                        wgpu::LoadOp::Load
                    } else {
                        frame_cleared = true;
                        clear.map_or(wgpu::LoadOp::Load, |color| {
                            wgpu::LoadOp::Clear(clear_color(color, self.format.is_srgb()))
                        })
                    };
                    if pass.batches.is_empty() && matches!(load, wgpu::LoadOp::Load) {
                        continue;
                    }
                    (target, &self.pipeline, &self.globals_group, load)
                }
                PassTarget::Group(level) => {
                    let Some(groups) = &self.groups else {
                        continue;
                    };
                    let Some(level) = groups.levels.get(level) else {
                        continue;
                    };
                    let load = if pass.clear {
                        wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                    } else if pass.batches.is_empty() {
                        continue;
                    } else {
                        wgpu::LoadOp::Load
                    };
                    (&level.view, &groups.pipeline, &groups.globals_group, load)
                }
            };
            let mut render = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("thornyui pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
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
            render.set_viewport(0.0, 0.0, viewport[0], viewport[1], 0.0, 1.0);
            render.set_pipeline(pipeline);
            render.set_bind_group(0, globals, &[]);
            render.set_vertex_buffer(0, self.instances.slice(..));
            for batch in &pass.batches {
                let group = match batch.source {
                    Source::Page(page) => self
                        .atlas
                        .pages
                        .get(page)
                        .and_then(Option::as_ref)
                        .map(|page| &page.group),
                    Source::Group(level) => self
                        .groups
                        .as_ref()
                        .and_then(|groups| groups.levels.get(level))
                        .map(|level| &level.group),
                };
                let Some(group) = group else {
                    continue;
                };
                render.set_bind_group(1, group, &[]);
                render.draw(0..4, batch.start..batch.end);
            }
        }
    }

    /// Converts the scene into instance data and draw batches, uploading new images.
    fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
    ) -> (Vec<f32>, Vec<Pass>) {
        let scale = scene.scale();
        let max_side = device.limits().max_texture_dimension_2d;
        let mut data = Vec::with_capacity(scene.len() * INSTANCE_FLOATS);
        let mut passes = vec![Pass {
            target: PassTarget::Frame,
            clear: true,
            batches: Vec::new(),
        }];
        // The open groups' nesting levels, innermost last.
        let mut open: Vec<usize> = Vec::new();
        for primitive in scene.primitives() {
            let (instance, source) = match primitive {
                Primitive::BeginGroup { .. } => {
                    let level = open.len();
                    open.push(level);
                    passes.push(Pass {
                        target: PassTarget::Group(level),
                        clear: true,
                        batches: Vec::new(),
                    });
                    continue;
                }
                Primitive::EndGroup { bounds, opacity } => {
                    let Some(level) = open.pop() else {
                        continue;
                    };
                    passes.push(Pass {
                        target: open
                            .last()
                            .map_or(PassTarget::Frame, |&l| PassTarget::Group(l)),
                        clear: false,
                        batches: Vec::new(),
                    });
                    let Some(instance) = self.group_composite(level, *bounds, *opacity, scale)
                    else {
                        continue;
                    };
                    (instance, Some(Source::Group(level)))
                }
                Primitive::Quad { quad, clip } => (box_instance(quad, clip, scale), None),
                Primitive::Shadow { shadow, clip } => (shadow_instance(shadow, clip, scale), None),
                Primitive::Glow { glow, clip } => (glow_instance(glow, clip, scale), None),
                Primitive::Image {
                    bounds,
                    clip,
                    image,
                    opacity,
                } => {
                    let Some((page, uv)) = self.upload(device, queue, image, max_side, false)
                    else {
                        continue;
                    };
                    let color = Rgba {
                        alpha: *opacity,
                        ..Rgba::TRANSPARENT
                    };
                    (
                        textured(*bounds, clip, color, uv, KIND_IMAGE, scale),
                        Some(Source::Page(page)),
                    )
                }
                Primitive::Mask {
                    bounds,
                    clip,
                    image,
                    color,
                } => {
                    let Some((page, uv)) = self.upload(device, queue, image, max_side, true) else {
                        continue;
                    };
                    (
                        textured(*bounds, clip, *color, uv, KIND_MASK, scale),
                        Some(Source::Page(page)),
                    )
                }
            };
            instance.write(&mut data, scale);
            let index = u32::try_from(data.len() / INSTANCE_FLOATS - 1).unwrap_or(u32::MAX);
            if let Some(pass) = passes.last_mut() {
                pass.push(index, source);
            }
        }
        (data, passes)
    }

    /// The instance that blends the finished opacity group of nesting `level` over `bounds` at
    /// `opacity` onto what lies below it.
    fn group_composite(
        &self,
        level: usize,
        bounds: Bounds,
        opacity: f32,
        scale: f32,
    ) -> Option<Instance> {
        let target = self.groups.as_ref()?.levels.get(level)?;
        let (width, height) = (
            crate::geometry::coordinate(target.width),
            crate::geometry::coordinate(target.height),
        );
        let area = physical(bounds, scale);
        let uv = [
            area.x.round() / width,
            area.y.round() / height,
            area.right().round() / width,
            area.bottom().round() / height,
        ];
        let color = Rgba {
            alpha: opacity,
            ..Rgba::TRANSPARENT
        };
        let everything = crate::scene::Clip {
            bounds: Bounds::EVERYTHING,
            radii: crate::scene::Corners::all(0.0),
        };
        Some(textured(bounds, &everything, color, uv, KIND_IMAGE, scale))
    }

    /// Makes sure `depth` levels of opacity group textures of at least `width` × `height`
    /// exist, with the pipeline that draws into them.
    fn prepare_groups(&mut self, device: &wgpu::Device, depth: usize, width: u32, height: u32) {
        let globals_layout = &self.globals_layout;
        let groups = self.groups.get_or_insert_with(|| {
            let pipeline = pipeline(
                device,
                wgpu::TextureFormat::Rgba8Unorm,
                &[globals_layout, &self.page_layout],
            );
            let globals = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("thornyui group globals"),
                size: 16,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let globals_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("thornyui group globals"),
                layout: globals_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: globals.as_entire_binding(),
                }],
            });
            GroupTargets {
                pipeline,
                globals,
                globals_group,
                levels: Vec::new(),
            }
        });
        let fits = |level: &GroupTarget| level.width >= width && level.height >= height;
        if groups.levels.len() >= depth && groups.levels.iter().all(fits) {
            return;
        }
        let (width, height) = groups.levels.iter().fold((width, height), |(w, h), level| {
            (w.max(level.width), h.max(level.height))
        });
        let levels = depth.max(groups.levels.len());
        groups.levels = (0..levels)
            .map(|_| {
                let texture = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("thornyui opacity group"),
                    size: wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                });
                let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("thornyui opacity group"),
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
                GroupTarget {
                    view,
                    group,
                    width,
                    height,
                }
            })
            .collect();
    }

    /// The atlas page and texture coordinates of `image`, uploading it when missing.
    fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        image: &Arc<Image>,
        max_side: u32,
        mask: bool,
    ) -> Option<(usize, [f32; 4])> {
        if let Some(entry) = self.atlas.entries.get_mut(&(image.id(), mask)) {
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
        let candidates: Vec<usize> = self
            .atlas
            .pages
            .iter()
            .enumerate()
            .filter(|(_, page)| page.as_ref().is_some_and(|page| page.mask == mask))
            .map(|(index, _)| index)
            .collect();
        let allocation = candidates
            .into_iter()
            .find_map(|page| self.atlas.allocate(page, size, self.frame))
            .or_else(|| {
                let page_side = padded
                    .0
                    .max(padded.1)
                    .next_power_of_two()
                    .clamp(MIN_PAGE_SIZE.min(max_side), max_side);
                let page = self.add_page(device, page_side, mask);
                self.atlas.allocate(page, size, self.frame)
            })?;
        let (page, allocation) = allocation;
        let origin = allocation.rectangle.min;
        let (x, y) = (u32::try_from(origin.x).ok()?, u32::try_from(origin.y).ok()?);
        let page_ref = self.atlas.pages.get(page)?.as_ref()?;
        let (pixels, texel_bytes) = if mask {
            (padded_coverage(image), 1)
        } else {
            (padded_premultiplied(image), 4)
        };
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &page_ref.texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            &pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded.0 * texel_bytes),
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
            (image.id(), mask),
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

    /// Adds an atlas page of `side` pixels, single-channel for masks, in a free slot.
    fn add_page(&mut self, device: &wgpu::Device, side: u32, mask: bool) -> usize {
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
            format: if mask {
                wgpu::TextureFormat::R8Unorm
            } else {
                wgpu::TextureFormat::Rgba8Unorm
            },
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
        let page = Some(Page {
            texture,
            group,
            side,
            mask,
            allocator: etagere::AtlasAllocator::new(etagere::size2(edge, edge)),
        });
        if let Some(free) = self.atlas.pages.iter().position(Option::is_none) {
            self.atlas.pages[free] = page;
            free
        } else {
            self.atlas.pages.push(page);
            self.atlas.pages.len() - 1
        }
    }

    /// The number of atlas pages holding textures, for diagnostics.
    pub fn atlas_pages(&self) -> usize {
        self.atlas.pages.iter().flatten().count()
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
        6 => Float32x4,
        7 => Float32x4,
        8 => Float32x4,
        9 => Float32x4,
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

/// How deeply the scene's opacity groups nest.
fn group_depth(scene: &Scene) -> usize {
    let (mut depth, mut deepest) = (0_usize, 0_usize);
    for primitive in scene.primitives() {
        match primitive {
            Primitive::BeginGroup { .. } => {
                depth += 1;
                deepest = deepest.max(depth);
            }
            Primitive::EndGroup { .. } => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    deepest
}

/// The clear color for a target, premultiplied and, for sRGB targets, decoded to linear.
fn clear_color(color: Rgba, srgb: bool) -> wgpu::Color {
    let [red, green, blue, alpha] = color.to_array().map(f64::from);
    let linear = |c: f64| {
        if !srgb {
            c
        } else if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    wgpu::Color {
        r: linear(red) * alpha,
        g: linear(green) * alpha,
        b: linear(blue) * alpha,
        a: alpha,
    }
}

fn instance_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("thornyui instances"),
        size: capacity.max(1) as u64 * INSTANCE_BYTES,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// The image's alpha channel inside a one-pixel transparent border, for a single-channel page.
fn padded_coverage(image: &Image) -> Vec<u8> {
    let width = image.width() as usize;
    let padded_width = width + 2;
    let mut out = vec![0; padded_width * (image.height() as usize + 2)];
    for (row, source) in image.pixels().chunks_exact(width * 4).enumerate() {
        let start = (row + 1) * padded_width + 1;
        for (target, pixel) in out[start..start + width]
            .iter_mut()
            .zip(source.as_chunks::<4>().0)
        {
            *target = pixel[3];
        }
    }
    out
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
    clip: &crate::scene::Clip,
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
        clip: clip.bounds,
        clip_radii: clip.radii.scaled(scale),
        color,
        border_color: Rgba::TRANSPARENT,
        uv,
        border_width: 0.0,
        kind,
        margin: 0.0,
        radii: [0.0; 4],
        end_color: Rgba::TRANSPARENT,
        extra: [0.0; 4],
    }
}

/// A box instance.
fn box_instance(quad: &crate::scene::Quad, clip: &crate::scene::Clip, scale: f32) -> Instance {
    let gradient = quad.gradient;
    Instance {
        bounds: physical(quad.bounds, scale),
        clip: clip.bounds,
        clip_radii: clip.radii.scaled(scale),
        color: quad.fill,
        border_color: quad.border_color,
        uv: [0.0; 4],
        border_width: quad.border_width * scale,
        kind: KIND_BOX,
        margin: 0.0,
        radii: quad.corner_radii.scaled(scale),
        end_color: gradient.map_or(Rgba::TRANSPARENT, |g| g.end),
        extra: gradient.map_or([0.0; 4], |g| {
            let [x, y] = g.direction();
            [x, y, 1.0, 0.0]
        }),
    }
}

/// A shadow instance: the box grown by the blur on every side.
fn shadow_instance(shadow: &Shadow, clip: &crate::scene::Clip, scale: f32) -> Instance {
    let margin = shadow.blur * scale;
    let bounds = physical(shadow.bounds, scale).inset(-margin, -margin);
    Instance {
        bounds,
        clip: clip.bounds,
        clip_radii: clip.radii.scaled(scale),
        color: shadow.color,
        border_color: Rgba::TRANSPARENT,
        uv: [0.0; 4],
        border_width: 0.0,
        kind: KIND_SHADOW,
        margin,
        radii: [shadow.corner_radius.max(0.0) * scale; 4],
        end_color: Rgba::TRANSPARENT,
        extra: [0.0, 0.0, 0.0, if shadow.hollow { 1.0 } else { 0.0 }],
    }
}

/// A glow instance: the whole box, with the light's place in it.
fn glow_instance(glow: &Glow, clip: &crate::scene::Clip, scale: f32) -> Instance {
    let bounds = physical(glow.bounds, scale);
    Instance {
        bounds,
        clip: clip.bounds,
        clip_radii: clip.radii.scaled(scale),
        color: glow.color,
        border_color: Rgba::TRANSPARENT,
        uv: [0.0; 4],
        border_width: glow.edge * scale,
        kind: KIND_GLOW,
        margin: 0.0,
        radii: glow.corner_radii.scaled(scale),
        end_color: Rgba::TRANSPARENT,
        extra: [
            glow.x * scale - bounds.x,
            glow.y * scale - bounds.y,
            glow.radius * scale,
            0.0,
        ],
    }
}

/// One primitive as the shader reads it. `bounds` is physical; `clip` is still logical.
struct Instance {
    bounds: Bounds,
    clip: Bounds,
    /// Physical corner radii of the clip.
    clip_radii: [f32; 4],
    color: Rgba,
    border_color: Rgba,
    uv: [f32; 4],
    border_width: f32,
    kind: f32,
    /// How far a shadow's quad reaches beyond its box, in physical pixels.
    margin: f32,
    radii: [f32; 4],
    end_color: Rgba,
    extra: [f32; 4],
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
        data.extend_from_slice(&[self.border_width, self.kind, 0.0, self.margin]);
        data.extend_from_slice(&self.radii);
        data.extend_from_slice(&self.end_color.to_array());
        data.extend_from_slice(&self.extra);
        data.extend_from_slice(&self.clip_radii);
    }
}

/// The texture a batch samples.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    /// An atlas page.
    Page(usize),
    /// The opacity group texture of a nesting level.
    Group(usize),
}

/// A run of instances drawn with one texture bound.
struct Batch {
    source: Source,
    /// Whether an instance in the run samples the texture, so it cannot change.
    textured: bool,
    start: u32,
    end: u32,
}

struct Page {
    texture: wgpu::Texture,
    group: wgpu::BindGroup,
    side: u32,
    /// Whether the page is single-channel and holds masks.
    mask: bool,
    allocator: etagere::AtlasAllocator,
}

struct Entry {
    page: usize,
    alloc: etagere::AllocId,
    uv: [f32; 4],
    image: Weak<Image>,
    last_used: u64,
}

/// Atlas pages and the images in them, keyed by image identity and whether it is a mask. The
/// first page is never freed, so boxes always have a page to bind.
#[derive(Default)]
struct Atlas {
    pages: Vec<Option<Page>>,
    entries: HashMap<(u64, bool), Entry>,
}

impl Atlas {
    /// Allocates in `page`, evicting that page's images not drawn this frame when it is full.
    fn allocate(
        &mut self,
        page: usize,
        size: etagere::Size,
        frame: u64,
    ) -> Option<(usize, etagere::Allocation)> {
        if let Some(allocation) = self.pages.get_mut(page)?.as_mut()?.allocator.allocate(size) {
            return Some((page, allocation));
        }
        let stale: Vec<(u64, bool)> = self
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
        self.pages
            .get_mut(page)?
            .as_mut()?
            .allocator
            .allocate(size)
            .map(|allocation| (page, allocation))
    }

    fn remove(&mut self, id: (u64, bool)) {
        if let Some(entry) = self.entries.remove(&id)
            && let Some(Some(page)) = self.pages.get_mut(entry.page)
        {
            page.allocator.deallocate(entry.alloc);
        }
    }

    /// Frees every page but the first that holds no image.
    fn reclaim_empty_pages(&mut self) {
        for (index, page) in self.pages.iter_mut().enumerate().skip(1) {
            if page.is_some() && !self.entries.values().any(|entry| entry.page == index) {
                *page = None;
            }
        }
    }

    /// Frees the textures of images nobody holds any more.
    fn purge_dropped(&mut self) {
        let dropped: Vec<(u64, bool)> = self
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
#[non_exhaustive]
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
