//! Raster scene pass for a [`Stage`]: textured, rounded quads with a depth buffer. Color and blur
//! radius render into two targets with ordinary alpha blending, then a pack pass hands the shared
//! [`PostChain`] linear color plus a signed circle of confusion. The flat overlay renders into its
//! own layer, which the post chain lays over the finished picture.

use bytemuck::{Pod, Zeroable};
use image::RgbaImage;
use understudy_build_stage::{Assets, Frame, Paint, Side, SpritePaint, Stage};

use crate::post::{Finish, FrameInfo, PostChain};
use crate::{
    GpuContext, LensError, YuvFormat, make_simple_pipeline, samp_entry, shaders, tex_entry,
    uniform_entry, upload_rgba8_mipmapped,
};

const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const TEXTURE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
const TARGET_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ViewUniforms {
    position: [f32; 4],
    right: [f32; 4],
    up: [f32; 4],
    forward: [f32; 4],
    dof: [f32; 4],
    pool: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct QuadUniforms {
    center: [f32; 4],
    half_u: [f32; 4],
    half_v: [f32; 4],
    color: [f32; 4],
    edge: [f32; 4],
    wipe: [f32; 4],
    caret: [f32; 4],
    detail: [f32; 4],
    extra: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct SpriteUniforms {
    rect: [f32; 4],
    color: [f32; 4],
    params: [f32; 4],
}

/// A uniform buffer of fixed-stride blocks addressed with dynamic offsets.
#[derive(Debug)]
struct Blocks {
    buf: wgpu::Buffer,
    bg: wgpu::BindGroup,
    stride: u64,
}

impl Blocks {
    fn new<T: Pod>(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        count: usize,
        label: &str,
    ) -> Self {
        let align = u64::from(device.limits().min_uniform_buffer_offset_alignment);
        let size = size_of::<T>() as u64;
        let stride = size.div_ceil(align) * align;
        let buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: stride * count.max(1) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &buf,
                    offset: 0,
                    size: wgpu::BufferSize::new(size),
                }),
            }],
        });
        Self { buf, bg, stride }
    }

    fn layout<T>(device: &wgpu::Device, label: &str) -> wgpu::BindGroupLayout {
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some(label),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: wgpu::BufferSize::new(size_of::<T>() as u64),
                },
                count: None,
            }],
        })
    }

    /// Writes `items` into consecutive blocks with one upload.
    fn write<T: Pod>(&self, queue: &wgpu::Queue, items: &[T], scratch: &mut Vec<u8>) {
        if items.is_empty() {
            return;
        }
        scratch.clear();
        scratch.resize(self.stride as usize * items.len(), 0);
        for (i, item) in items.iter().enumerate() {
            let at = i * self.stride as usize;
            scratch[at..at + size_of::<T>()].copy_from_slice(bytemuck::bytes_of(item));
        }
        queue.write_buffer(&self.buf, 0, scratch);
    }

    const fn offset(&self, i: usize) -> u32 {
        (i as u64 * self.stride) as u32
    }
}

#[derive(Debug, Default)]
struct Scratch {
    quads: Vec<QuadUniforms>,
    sprites: Vec<SpriteUniforms>,
    bytes: Vec<u8>,
}

#[derive(Debug)]
pub struct StageEngine {
    device: wgpu::Device,
    queue: wgpu::Queue,
    post: PostChain,
    surface_pipeline: wgpu::RenderPipeline,
    sprite_pipeline: wgpu::RenderPipeline,
    pack_pipeline: wgpu::RenderPipeline,
    view_ubuf: wgpu::Buffer,
    view_bg: wgpu::BindGroup,
    quads: Blocks,
    sprites: Blocks,
    /// One per [`Assets::bindings`] entry.
    binding_bgs: Vec<wgpu::BindGroup>,
    /// One per image, for overlay sprites.
    image_bgs: Vec<wgpu::BindGroup>,
    blank_bg: wgpu::BindGroup,
    pack_bg: wgpu::BindGroup,
    color_view: wgpu::TextureView,
    coc_view: wgpu::TextureView,
    depth_view: wgpu::TextureView,
    overlay_view: wgpu::TextureView,
    background: [f32; 3],
    size: [f32; 2],
    scratch: Scratch,
}

impl StageEngine {
    /// Initializes the GPU pipelines and uploads every prepared texture for `stage`.
    ///
    /// # Errors
    ///
    /// Returns [`LensError`] if GPU initialization fails.
    #[expect(
        clippy::too_many_lines,
        reason = "sequential GPU texture upload, uniform allocation, and surface/sprite/pack pipeline setup"
    )]
    pub fn new(
        gpu: GpuContext,
        stage: &Stage,
        assets: &Assets,
        finish: Finish,
    ) -> Result<Self, LensError> {
        let GpuContext { device, queue } = gpu;
        let (w, h) = (stage.width.max(32), stage.height.max(32));

        let lin_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("stage-linear-clamp"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        // Surfaces are often seen at grazing angles (pages lying on a floor).
        let surface_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("stage-surface-aniso"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: 16,
            ..Default::default()
        });

        // Upload every image with gamma-correct mips (blits into an sRGB target).
        let mip_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("stage-mipmap-wgsl"),
            source: wgpu::ShaderSource::Wgsl(shaders::MIPMAP_WGSL.into()),
        });
        let mip_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("stage-mip-bgl"),
            entries: &[
                tex_entry(0, wgpu::ShaderStages::FRAGMENT, true),
                samp_entry(1, wgpu::ShaderStages::FRAGMENT),
            ],
        });
        let mip_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("stage-mip-pl"),
            bind_group_layouts: &[Some(&mip_bgl)],
            immediate_size: 0,
        });
        let mip_pipeline = make_simple_pipeline(&device, &mip_pl, &mip_shader, TEXTURE_FORMAT);
        let mut init_enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("stage-tex-init"),
        });
        let mut upload = |img: &RgbaImage, label: &str| {
            upload_rgba8_mipmapped(
                &device,
                &queue,
                &mut init_enc,
                &mip_pipeline,
                &mip_bgl,
                &lin_sampler,
                img,
                label,
                TEXTURE_FORMAT,
            )
            .create_view(&wgpu::TextureViewDescriptor::default())
        };
        let views: Vec<wgpu::TextureView> = assets
            .images
            .iter()
            .map(|img| upload(img, "stage-image"))
            .collect();
        let blank = upload(
            &RgbaImage::from_pixel(1, 1, image::Rgba([255, 255, 255, 0])),
            "stage-blank",
        );
        queue.submit([init_enc.finish()]);

        // Texture triples: previous image (wipes), current image, detail patch.
        let tex_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("stage-tex-bgl"),
            entries: &[
                tex_entry(0, wgpu::ShaderStages::FRAGMENT, true),
                tex_entry(1, wgpu::ShaderStages::FRAGMENT, true),
                tex_entry(2, wgpu::ShaderStages::FRAGMENT, true),
                samp_entry(3, wgpu::ShaderStages::FRAGMENT),
            ],
        });
        let triple = |prev: &wgpu::TextureView,
                      cur: &wgpu::TextureView,
                      detail: &wgpu::TextureView,
                      sampler: &wgpu::Sampler| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("stage-tex-bg"),
                layout: &tex_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(prev),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(cur),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(detail),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::Sampler(sampler),
                    },
                ],
            })
        };
        let binding_bgs = assets
            .bindings
            .iter()
            .map(|b| {
                let detail = b.detail.map_or(&blank, |d| &views[d]);
                triple(
                    &views[b.previous],
                    &views[b.current],
                    detail,
                    &surface_sampler,
                )
            })
            .collect();
        let image_bgs = views
            .iter()
            .map(|v| triple(v, v, &blank, &lin_sampler))
            .collect();
        let blank_bg = triple(&blank, &blank, &blank, &surface_sampler);

        let view_ubuf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("stage-view-ubuf"),
            size: size_of::<ViewUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let view_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("stage-view-bgl"),
            entries: &[uniform_entry(
                0,
                wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
            )],
        });
        let view_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("stage-view-bg"),
            layout: &view_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: view_ubuf.as_entire_binding(),
            }],
        });
        let quad_bgl = Blocks::layout::<QuadUniforms>(&device, "stage-quad-bgl");
        let quads =
            Blocks::new::<QuadUniforms>(&device, &quad_bgl, stage.surfaces.len(), "stage-quads");
        let sprite_bgl = Blocks::layout::<SpriteUniforms>(&device, "stage-sprite-bgl");
        let sprites = Blocks::new::<SpriteUniforms>(
            &device,
            &sprite_bgl,
            assets.max_sprites(),
            "stage-sprites",
        );

        // Both targets blend "over" by coverage, so blur radius fades with color.
        let over = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::SrcAlpha,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
        };
        let targets = [
            Some(wgpu::ColorTargetState {
                format: TARGET_FORMAT,
                blend: Some(over),
                write_mask: wgpu::ColorWrites::ALL,
            }),
            Some(wgpu::ColorTargetState {
                format: TARGET_FORMAT,
                blend: Some(over),
                write_mask: wgpu::ColorWrites::ALL,
            }),
        ];
        let pipeline = |label: &str, source: &str, layouts: &[Option<&wgpu::BindGroupLayout>]| {
            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            });
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: layouts,
                immediate_size: 0,
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &targets,
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let surface_pipeline = pipeline(
            "stage-surfaces",
            shaders::STAGE_WGSL,
            &[Some(&view_bgl), Some(&quad_bgl), Some(&tex_bgl)],
        );
        let sprite_pipeline = {
            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("stage-sprites"),
                source: wgpu::ShaderSource::Wgsl(shaders::SPRITE_WGSL.into()),
            });
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("stage-sprites"),
                bind_group_layouts: &[Some(&sprite_bgl), Some(&tex_bgl)],
                immediate_size: 0,
            });
            let premultiplied = wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            };
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("stage-sprites"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: TARGET_FORMAT,
                        blend: Some(wgpu::BlendState {
                            color: premultiplied,
                            alpha: premultiplied,
                        }),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };

        let target = |label: &str, format: wgpu::TextureFormat| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width: w,
                        height: h,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                })
                .create_view(&wgpu::TextureViewDescriptor::default())
        };
        let color_view = target("stage-color", TARGET_FORMAT);
        let coc_view = target("stage-coc", TARGET_FORMAT);
        let depth_view = target("stage-depth", DEPTH_FORMAT);
        let overlay_view = target("stage-overlay", TARGET_FORMAT);

        let pack_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("stage-pack-bgl"),
            entries: &[
                tex_entry(0, wgpu::ShaderStages::FRAGMENT, false),
                tex_entry(1, wgpu::ShaderStages::FRAGMENT, false),
            ],
        });
        let pack_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("stage-pack-bg"),
            layout: &pack_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&color_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&coc_view),
                },
            ],
        });
        let pack_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("stage-pack-wgsl"),
            source: wgpu::ShaderSource::Wgsl(shaders::STAGE_PACK_WGSL.into()),
        });
        let pack_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("stage-pack-pl"),
            bind_group_layouts: &[Some(&pack_bgl)],
            immediate_size: 0,
        });
        let pack_pipeline = make_simple_pipeline(&device, &pack_pl, &pack_shader, TARGET_FORMAT);

        let post = PostChain::new(&device, &lin_sampler, w, h, finish, Some(&overlay_view));

        Ok(Self {
            device,
            queue,
            post,
            surface_pipeline,
            sprite_pipeline,
            pack_pipeline,
            view_ubuf,
            view_bg,
            quads,
            sprites,
            binding_bgs,
            image_bgs,
            blank_bg,
            pack_bg,
            color_view,
            coc_view,
            depth_view,
            overlay_view,
            background: stage.background.linear(),
            size: [w as f32, h as f32],
            scratch: Scratch::default(),
        })
    }

    #[must_use]
    pub const fn dimensions(&self) -> (u32, u32) {
        self.post.dimensions()
    }

    #[must_use]
    pub const fn can_pack_yuv(&self) -> bool {
        self.post.can_pack_yuv()
    }

    fn write_uniforms(&self, frame: &Frame, scratch: &mut Scratch) -> FrameInfo {
        let v = &frame.view;
        let (pool_center, pool_radius) = v.pool.unwrap_or(([0.0; 3], 0.0));
        let view_u = ViewUniforms {
            position: [v.position[0], v.position[1], v.position[2], v.tan_half_vfov],
            right: [v.right[0], v.right[1], v.right[2], v.aspect],
            up: [v.up[0], v.up[1], v.up[2], v.near],
            forward: [v.forward[0], v.forward[1], v.forward[2], v.far],
            dof: [v.focus, v.coc_scale, v.max_blur_px, 0.0],
            pool: [pool_center[0], pool_center[1], pool_center[2], pool_radius],
        };
        self.queue
            .write_buffer(&self.view_ubuf, 0, bytemuck::bytes_of(&view_u));

        scratch.quads.clear();
        scratch.quads.extend(frame.quads.iter().map(|q| {
            let (color, textured) = match q.paint {
                Paint::Color(c) => (c, 0.0),
                Paint::Texture(_) => (self.background, 1.0),
            };
            let len = |a: [f32; 3]| (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
            let (edge_rgb, edge_w) = q.edge.unwrap_or(([0.0; 3], 0.0));
            let (wipe, caret) = q.wipe.map_or(([0.0; 4], [0.0; 4]), |wipe| {
                let side = match wipe.from {
                    Side::Right => 1.0,
                    Side::Left => -1.0,
                };
                let (rgb, width, glow, glow_radius) =
                    wipe.caret.unwrap_or(([0.0; 3], 0.0, 0.0, 0.0));
                (
                    [wipe.boundary, side, width, glow_radius],
                    [rgb[0], rgb[1], rgb[2], glow],
                )
            });
            let (dim, spread) = q.pool.unwrap_or((0.0, 1.0));
            QuadUniforms {
                center: [q.center[0], q.center[1], q.center[2], q.opacity],
                half_u: [q.half_u[0], q.half_u[1], q.half_u[2], q.corner_radius],
                half_v: [q.half_v[0], q.half_v[1], q.half_v[2], q.feather],
                color: [color[0], color[1], color[2], textured],
                edge: [edge_rgb[0], edge_rgb[1], edge_rgb[2], edge_w],
                wipe,
                caret,
                detail: q.detail.unwrap_or([0.0; 4]),
                extra: [dim, spread, 2.0 * len(q.half_u), 2.0 * len(q.half_v)],
            }
        }));
        self.quads
            .write(&self.queue, &scratch.quads, &mut scratch.bytes);

        scratch.sprites.clear();
        scratch.sprites.extend(frame.sprites.iter().map(|s| {
            let (color, textured) = match s.paint {
                SpritePaint::Color(c) => (c, 0.0),
                SpritePaint::Image(_) => ([0.0; 3], 1.0),
            };
            SpriteUniforms {
                rect: s.rect,
                color: [color[0], color[1], color[2], textured],
                params: [s.opacity, s.blur_px, self.size[0], self.size[1]],
            }
        }));
        self.sprites
            .write(&self.queue, &scratch.sprites, &mut scratch.bytes);

        FrameInfo {
            frame_index: frame.index,
            max_blur_px: v.max_blur_px,
        }
    }

    fn encode_scene(
        &self,
        frame: &Frame,
        enc: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
    ) {
        let [r, g, b] = self.background.map(f64::from);
        // Past every surface the scene is at infinite depth, where the blur reaches coc_scale.
        let far_coc = f64::from(frame.view.coc_scale.min(frame.view.max_blur_px));
        let attachment = |view, clear| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(clear),
                    store: wgpu::StoreOp::Store,
                },
            })
        };
        {
            let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("stage-pass"),
                color_attachments: &[
                    attachment(&self.color_view, wgpu::Color { r, g, b, a: 1.0 }),
                    attachment(
                        &self.coc_view,
                        wgpu::Color {
                            r: far_coc,
                            g: 0.0,
                            b: 0.0,
                            a: 1.0,
                        },
                    ),
                ],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            rp.set_pipeline(&self.surface_pipeline);
            rp.set_bind_group(0, &self.view_bg, &[]);
            for (i, q) in frame.quads.iter().enumerate() {
                if q.opacity <= 0.0 {
                    continue;
                }
                let tex_bg = match q.paint {
                    Paint::Texture(binding_idx) => &self.binding_bgs[binding_idx],
                    Paint::Color(_) => &self.blank_bg,
                };
                rp.set_bind_group(1, &self.quads.bg, &[self.quads.offset(i)]);
                rp.set_bind_group(2, tex_bg, &[]);
                rp.draw(0..6, 0..1);
            }
        }
        {
            let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("stage-overlay"),
                color_attachments: &[attachment(&self.overlay_view, wgpu::Color::TRANSPARENT)],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            rp.set_pipeline(&self.sprite_pipeline);
            for (i, s) in frame.sprites.iter().enumerate() {
                let tex_bg = match s.paint {
                    SpritePaint::Image(img) => &self.image_bgs[img],
                    SpritePaint::Color(_) => &self.blank_bg,
                };
                rp.set_bind_group(0, &self.sprites.bg, &[self.sprites.offset(i)]);
                rp.set_bind_group(1, tex_bg, &[]);
                rp.draw(0..6, 0..1);
            }
        }
        let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("stage-pack"),
            color_attachments: &[attachment(target, wgpu::Color::BLACK)],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        rp.set_pipeline(&self.pack_pipeline);
        rp.set_bind_group(0, &self.pack_bg, &[]);
        rp.draw(0..3, 0..1);
    }

    /// Renders one frame and returns packed `width * height * 4` RGBA8 bytes.
    ///
    /// # Errors
    ///
    /// Returns [`LensError::Readback`] if GPU staging buffer readback fails.
    pub fn render_rgba(&mut self, frame: &Frame) -> Result<Vec<u8>, LensError> {
        let mut scratch = std::mem::take(&mut self.scratch);
        let info = self.write_uniforms(frame, &mut scratch);
        self.scratch = scratch;
        self.post
            .render_rgba(&self.device, &self.queue, info, |enc, target| {
                self.encode_scene(frame, enc, target);
            })
    }

    /// Renders one frame and returns it as an `RgbaImage`.
    ///
    /// # Errors
    ///
    /// Returns [`LensError::Readback`] if GPU readback fails or buffer dimensions do not match.
    pub fn render_image(&mut self, frame: &Frame) -> Result<RgbaImage, LensError> {
        let (w, h) = self.dimensions();
        let raw = self.render_rgba(frame)?;
        RgbaImage::from_raw(w, h, raw)
            .ok_or_else(|| LensError::Readback("rendered RGBA buffer size mismatch".to_owned()))
    }

    /// Pipelined GPU render of BT.709 TV-range YUV420p or NV12 frames.
    ///
    /// # Errors
    ///
    /// Returns [`LensError`] if dimensions are incompatible with GPU YUV packing, readback fails,
    /// or `on_frame` returns an error.
    pub fn render_stream_yuv<I, F>(
        &mut self,
        frames: I,
        format: YuvFormat,
        on_frame: F,
    ) -> Result<(), LensError>
    where
        I: IntoIterator<Item = Frame>,
        F: FnMut(u32, &[u8]) -> Result<(), LensError>,
    {
        let mut scratch = std::mem::take(&mut self.scratch);
        let result = self.post.render_stream_yuv(
            &self.device,
            &self.queue,
            frames,
            format,
            |frame, enc, target| {
                let info = self.write_uniforms(frame, &mut scratch);
                self.encode_scene(frame, enc, target);
                info
            },
            on_frame,
        );
        self.scratch = scratch;
        result
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::Tone;

    #[test]
    fn draws_rounded_surfaces_under_the_overlay() {
        // A white 6 x 3 card facing the camera on black, with a red square in the corner of the
        // screen. At distance 10 and 35 mm the frame spans about 10.3 x 5.8 world units.
        let stage: Stage = serde_json::from_str(
            r##"{
                "width": 320, "height": 180, "duration_sec": 1, "background": "#000000",
                "camera": { "target": [0, 0, 0], "distance": 10, "elevation_deg": 0 },
                "surfaces": [{ "name": "card", "size": [6, 3], "position": [0, 0, 0],
                               "corner_radius": 1.4, "color": "#ffffff" }],
                "overlay": [{ "type": "rect", "color": "#ff0000", "rect": [0, 0, 40, 40] }]
            }"##,
        )
        .unwrap();
        let assets = stage.prepare(Path::new("."), 1.0).unwrap();
        let finish = Finish {
            grain_strength: 0.0,
            halation: 0.0,
            vignette: 0.0,
            tone: Tone::Neutral,
        };
        let mut engine =
            StageEngine::new(GpuContext::new().unwrap(), &stage, &assets, finish).unwrap();
        let img = engine.render_image(&stage.frame(0, &assets)).unwrap();

        let px = |x, y| img.get_pixel(x, y).0;
        assert!(
            px(160, 90)[0] > 240,
            "card center is white: {:?}",
            px(160, 90)
        );
        assert!(
            px(245, 90)[0] > 240,
            "inside the right edge is white: {:?}",
            px(245, 90)
        );
        assert!(
            px(250, 46)[0] < 40,
            "the rounded corner is cut away: {:?}",
            px(250, 46)
        );
        let red = px(10, 10);
        assert!(red[0] > 240 && red[1] < 30, "overlay draws on top: {red:?}");
    }
}
