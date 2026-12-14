//! Raster scene pass for a [`Stage`]. Sharp frames draw directly into the [`PostChain`] input.
//! With depth of field, color and signed blur radius blend separately by coverage, then a pack
//! pass combines them. The flat overlay goes over the finished picture.

use bytemuck::{Pod, Zeroable};
use image::RgbaImage;
use understudy_build_stage::{Assets, Frame, Paint, Side, SpritePaint, Stage};

use crate::post::{Finish, FrameInfo, PostChain};
use crate::shader_pass::CustomShader;
use crate::{
    GpuContext, LensError, MipGenerator, MipTexture, YuvFormat, make_simple_pipeline, samp_entry,
    shaders, tex_entry, uniform_entry,
};

const COC_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R16Float;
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
    shape: [f32; 4],
    extra: [f32; 4],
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

/// Mutable handle passed to per-frame streaming callbacks so callers can update dynamic video or
/// frame-sequence textures on [`StageEngine`] between GPU submissions.
#[derive(Debug)]
pub struct StageImageUpdater<'a> {
    queue: &'a wgpu::Queue,
    textures: &'a mut [MipTexture],
}

impl StageImageUpdater<'_> {
    #[must_use]
    pub fn image_dimensions(&self, index: usize) -> Option<(u32, u32)> {
        self.textures.get(index).map(MipTexture::dimensions)
    }

    /// Uploads packed RGBA8 pixels (`w * h * 4` bytes) into texture slot `index`.
    ///
    /// # Errors
    ///
    /// Returns [`LensError::TextureUpdate`] if `index` is out of range or `rgba.len()` does not
    /// match the slot's dimensions.
    pub fn update_rgba(&mut self, index: usize, rgba: &[u8]) -> Result<(), LensError> {
        let tex = self
            .textures
            .get_mut(index)
            .ok_or_else(|| LensError::TextureUpdate(format!("image index {index} out of range")))?;
        tex.write_rgba(self.queue, rgba)
    }

    /// Uploads an `RgbaImage` into texture slot `index`, resizing cleanly if dimensions differ.
    ///
    /// # Errors
    ///
    /// Returns [`LensError::TextureUpdate`] if `index` is out of range.
    pub fn update_image(&mut self, index: usize, img: &RgbaImage) -> Result<(), LensError> {
        let tex = self
            .textures
            .get_mut(index)
            .ok_or_else(|| LensError::TextureUpdate(format!("image index {index} out of range")))?;
        tex.write_image(self.queue, img)
    }
}

#[derive(Debug)]
struct StageRaster {
    mip_gen: MipGenerator,
    textures: Vec<MipTexture>,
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
}

#[derive(Debug)]
pub struct StageEngine {
    device: wgpu::Device,
    queue: wgpu::Queue,
    post: PostChain,
    /// `None` for pure-shader stages with no surfaces or overlays, skipping 4 raster pipelines
    /// and 45+ `MiB` of unused render targets.
    raster: Option<StageRaster>,
    shader: Option<CustomShader>,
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

        let custom_shader = assets
            .shader
            .as_ref()
            .map(|prepared| {
                CustomShader::new(&device, prepared, (w, h), !stage.surfaces.is_empty())
            })
            .transpose()?;

        if custom_shader.is_some() && stage.surfaces.is_empty() && assets.max_sprites() == 0 {
            let post = PostChain::new(&device, &lin_sampler, w, h, finish, None);
            return Ok(Self {
                device,
                queue,
                post,
                raster: None,
                shader: custom_shader,
                background: stage.background.linear(),
                size: [w as f32, h as f32],
                scratch: Scratch::default(),
            });
        }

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
        let mip_gen = MipGenerator::new(&device, TEXTURE_FORMAT, "stage-mip");
        let mut init_enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("stage-tex-init"),
        });
        let textures: Vec<MipTexture> = assets
            .images
            .iter()
            .map(|img| {
                mip_gen.upload_rgba8(
                    &device,
                    &queue,
                    &mut init_enc,
                    img,
                    "stage-image",
                    TEXTURE_FORMAT,
                )
            })
            .collect();
        let blank_tex = mip_gen.upload_rgba8(
            &device,
            &queue,
            &mut init_enc,
            &RgbaImage::from_pixel(1, 1, image::Rgba([255, 255, 255, 0])),
            "stage-blank",
            TEXTURE_FORMAT,
        );
        queue.submit([init_enc.finish()]);
        let blank = blank_tex.view();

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
                let detail = b.detail.map_or(blank, |d| textures[d].view());
                triple(
                    textures[b.previous].view(),
                    textures[b.current].view(),
                    detail,
                    &surface_sampler,
                )
            })
            .collect();
        let image_bgs = textures
            .iter()
            .map(|t| triple(t.view(), t.view(), blank, &lin_sampler))
            .collect();
        let blank_bg = triple(blank, blank, blank, &surface_sampler);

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
                format: COC_FORMAT,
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
        let coc_view = target("stage-coc", COC_FORMAT);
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
            raster: Some(StageRaster {
                mip_gen,
                textures,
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
            }),
            shader: custom_shader,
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

    #[must_use]
    pub fn image_dimensions(&self, index: usize) -> Option<(u32, u32)> {
        self.raster
            .as_ref()?
            .textures
            .get(index)
            .map(MipTexture::dimensions)
    }

    /// Uploads packed RGBA8 pixels (`w * h * 4` bytes) into texture slot `index` and schedules
    /// GPU mipmap regeneration on the next render pass.
    ///
    /// # Errors
    ///
    /// Returns [`LensError::TextureUpdate`] if `index` is out of range or `rgba.len()` does not
    /// match the slot's dimensions.
    pub fn update_image_rgba(&mut self, index: usize, rgba: &[u8]) -> Result<(), LensError> {
        let tex = self
            .raster
            .as_mut()
            .and_then(|r| r.textures.get_mut(index))
            .ok_or_else(|| LensError::TextureUpdate(format!("image index {index} out of range")))?;
        tex.write_rgba(&self.queue, rgba)
    }

    /// Uploads an `RgbaImage` into texture slot `index`, resizing cleanly if dimensions differ.
    ///
    /// # Errors
    ///
    /// Returns [`LensError::TextureUpdate`] if `index` is out of range.
    pub fn update_image(&mut self, index: usize, img: &RgbaImage) -> Result<(), LensError> {
        let tex = self
            .raster
            .as_mut()
            .and_then(|r| r.textures.get_mut(index))
            .ok_or_else(|| LensError::TextureUpdate(format!("image index {index} out of range")))?;
        tex.write_image(&self.queue, img)
    }

    /// Renders one frame and returns packed `width * height * 4` RGBA8 bytes.
    ///
    /// # Errors
    ///
    /// Returns [`LensError::Readback`] if GPU staging buffer readback fails.
    pub fn render_rgba(&mut self, frame: &Frame) -> Result<Vec<u8>, LensError> {
        let device = &self.device;
        let queue = &self.queue;
        let shader = &mut self.shader;
        let Some(raster) = &mut self.raster else {
            let info = FrameInfo {
                frame_index: frame.index,
                depth_of_field: depth_of_field(frame),
            };
            return self.post.render_rgba(device, queue, info, |enc, target| {
                if let Some(custom) = shader.as_mut() {
                    custom.prepare_frame(device, queue, frame, enc);
                    custom.encode_fragment(enc, target);
                }
            });
        };

        let mut scratch = std::mem::take(&mut self.scratch);
        let info = write_stage_uniforms(
            queue,
            &raster.view_ubuf,
            &raster.quads,
            &raster.sprites,
            self.background,
            self.size,
            frame,
            &mut scratch,
        );
        self.scratch = scratch;
        let mip_gen = &raster.mip_gen;
        let textures = &mut raster.textures;
        let pass_ctx = StagePassRefs {
            surface_pipeline: &raster.surface_pipeline,
            sprite_pipeline: &raster.sprite_pipeline,
            pack_pipeline: &raster.pack_pipeline,
            view_bg: &raster.view_bg,
            quads: &raster.quads,
            sprites: &raster.sprites,
            binding_bgs: &raster.binding_bgs,
            image_bgs: &raster.image_bgs,
            blank_bg: &raster.blank_bg,
            pack_bg: &raster.pack_bg,
            color_view: &raster.color_view,
            coc_view: &raster.coc_view,
            depth_view: &raster.depth_view,
            overlay_view: &raster.overlay_view,
            background: self.background,
        };
        self.post.render_rgba(device, queue, info, |enc, target| {
            for tex in textures.iter_mut() {
                tex.regenerate_if_dirty(device, enc, mip_gen);
            }
            if let Some(custom) = shader.as_mut() {
                custom.prepare_frame(device, queue, frame, enc);
            }
            pass_ctx.encode_surfaces(frame, shader.as_ref(), enc, target);
            pass_ctx.encode_overlay(frame, enc);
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
        self.render_stream_yuv_with(
            frames,
            format,
            |_updater, frame| Ok(frame.clone()),
            on_frame,
        )
    }

    /// Pipelined GPU render allowing callers to update dynamic surface or overlay textures before
    /// each frame is encoded.
    ///
    /// # Errors
    ///
    /// Returns [`LensError`] if dimensions are incompatible with GPU YUV packing, `prepare` or
    /// `on_frame` fails, or readback fails.
    #[expect(
        clippy::too_many_lines,
        reason = "handles both pure-shader and rasterized multi-surface streaming with disjoint borrows"
    )]
    pub fn render_stream_yuv_with<T, I, P, F>(
        &mut self,
        items: I,
        format: YuvFormat,
        mut prepare: P,
        on_frame: F,
    ) -> Result<(), LensError>
    where
        I: IntoIterator<Item = T>,
        P: FnMut(&mut StageImageUpdater<'_>, &T) -> Result<Frame, LensError>,
        F: FnMut(u32, &[u8]) -> Result<(), LensError>,
    {
        let device = &self.device;
        let queue = &self.queue;
        let shader = &mut self.shader;
        let Some(raster) = &mut self.raster else {
            let mut empty_textures: [MipTexture; 0] = [];
            return self.post.render_stream_yuv(
                device,
                queue,
                items,
                format,
                |item, enc, target| {
                    let frame = {
                        let mut updater = StageImageUpdater {
                            queue,
                            textures: &mut empty_textures,
                        };
                        prepare(&mut updater, item)?
                    };
                    if let Some(custom) = shader.as_mut() {
                        custom.prepare_frame(device, queue, &frame, enc);
                        custom.encode_fragment(enc, target);
                    }
                    Ok(FrameInfo {
                        frame_index: frame.index,
                        depth_of_field: depth_of_field(&frame),
                    })
                },
                on_frame,
            );
        };

        let mut scratch = std::mem::take(&mut self.scratch);
        let mip_gen = &raster.mip_gen;
        let textures = &mut raster.textures;
        let view_ubuf = &raster.view_ubuf;
        let quads = &raster.quads;
        let sprites = &raster.sprites;
        let background = self.background;
        let size = self.size;
        let pass_ctx = StagePassRefs {
            surface_pipeline: &raster.surface_pipeline,
            sprite_pipeline: &raster.sprite_pipeline,
            pack_pipeline: &raster.pack_pipeline,
            view_bg: &raster.view_bg,
            quads,
            sprites,
            binding_bgs: &raster.binding_bgs,
            image_bgs: &raster.image_bgs,
            blank_bg: &raster.blank_bg,
            pack_bg: &raster.pack_bg,
            color_view: &raster.color_view,
            coc_view: &raster.coc_view,
            depth_view: &raster.depth_view,
            overlay_view: &raster.overlay_view,
            background,
        };
        // The targets survive submissions. A held card can keep its pixels while a cursor
        // moves over it. The post chain still runs each frame for grain and aperture jitter.
        let mut previous: Option<Frame> = None;
        let result = self.post.render_stream_yuv(
            device,
            queue,
            items,
            format,
            |item, enc, target| {
                let frame = {
                    let mut updater = StageImageUpdater { queue, textures };
                    prepare(&mut updater, item)?
                };
                for tex in textures.iter_mut().filter(|tex| tex.dirty) {
                    // A video update changes the image behind an otherwise identical binding.
                    previous = None;
                    tex.regenerate_if_dirty(device, enc, mip_gen);
                }
                let info = write_stage_uniforms(
                    queue,
                    view_ubuf,
                    quads,
                    sprites,
                    background,
                    size,
                    &frame,
                    &mut scratch,
                );
                let has_shader = shader.is_some();
                if let Some(custom) = shader.as_mut() {
                    custom.prepare_frame(device, queue, &frame, enc);
                }
                if has_shader
                    || previous
                        .as_ref()
                        .is_none_or(|last| last.view != frame.view || last.quads != frame.quads)
                {
                    pass_ctx.encode_surfaces(&frame, shader.as_ref(), enc, target);
                }
                if previous
                    .as_ref()
                    .is_none_or(|last| last.sprites != frame.sprites)
                {
                    pass_ctx.encode_overlay(&frame, enc);
                }
                previous = Some(frame);
                Ok(info)
            },
            on_frame,
        );
        self.scratch = scratch;
        result
    }
}

struct StagePassRefs<'a> {
    surface_pipeline: &'a wgpu::RenderPipeline,
    sprite_pipeline: &'a wgpu::RenderPipeline,
    pack_pipeline: &'a wgpu::RenderPipeline,
    view_bg: &'a wgpu::BindGroup,
    quads: &'a Blocks,
    sprites: &'a Blocks,
    binding_bgs: &'a [wgpu::BindGroup],
    image_bgs: &'a [wgpu::BindGroup],
    blank_bg: &'a wgpu::BindGroup,
    pack_bg: &'a wgpu::BindGroup,
    color_view: &'a wgpu::TextureView,
    coc_view: &'a wgpu::TextureView,
    depth_view: &'a wgpu::TextureView,
    overlay_view: &'a wgpu::TextureView,
    background: [f32; 3],
}

fn depth_of_field(frame: &Frame) -> bool {
    frame.view.coc_scale != 0.0 && frame.view.max_blur_px != 0.0
}

impl StagePassRefs<'_> {
    fn encode_surfaces(
        &self,
        frame: &Frame,
        shader: Option<&CustomShader>,
        enc: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
    ) {
        let [r, g, b] = self.background.map(f64::from);
        let far_coc = f64::from(frame.view.coc_scale.min(frame.view.max_blur_px));
        // Without defocus the finish ignores alpha, so draw straight into its input.
        let blur = depth_of_field(frame);
        let color = if blur { self.color_view } else { target };

        if let Some(custom) = shader {
            if frame.quads.is_empty() {
                custom.encode_fragment(enc, target);
                return;
            }
            custom.encode_backdrop(enc, color, self.coc_view, blur);
        }

        let color_att = if shader.is_some() {
            load_attachment(color, true)
        } else {
            attachment(color, wgpu::Color { r, g, b, a: 1.0 })
        };
        let coc_att = if shader.is_some() {
            load_attachment(self.coc_view, blur)
        } else {
            let mut coc = attachment(
                self.coc_view,
                wgpu::Color {
                    r: far_coc,
                    ..wgpu::Color::BLACK
                },
            );
            if !blur {
                coc.ops.store = wgpu::StoreOp::Discard;
            }
            coc
        };
        {
            let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("stage-pass"),
                color_attachments: &[Some(color_att), Some(coc_att)],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: self.depth_view,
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
            rp.set_pipeline(self.surface_pipeline);
            rp.set_bind_group(0, self.view_bg, &[]);
            for (i, q) in frame.quads.iter().enumerate() {
                if q.opacity <= 0.0 {
                    continue;
                }
                let tex_bg = match q.paint {
                    Paint::Texture(binding_idx) => &self.binding_bgs[binding_idx],
                    Paint::Color(_) => self.blank_bg,
                };
                rp.set_bind_group(1, &self.quads.bg, &[self.quads.offset(i)]);
                rp.set_bind_group(2, tex_bg, &[]);
                rp.draw(0..6, 0..1);
            }
        }
        if !blur {
            return;
        }
        let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("stage-pack"),
            color_attachments: &[Some(attachment(target, wgpu::Color::BLACK))],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        rp.set_pipeline(self.pack_pipeline);
        rp.set_bind_group(0, self.pack_bg, &[]);
        rp.draw(0..3, 0..1);
    }

    fn encode_overlay(&self, frame: &Frame, enc: &mut wgpu::CommandEncoder) {
        let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("stage-overlay"),
            color_attachments: &[Some(attachment(
                self.overlay_view,
                wgpu::Color::TRANSPARENT,
            ))],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        rp.set_pipeline(self.sprite_pipeline);
        for (i, s) in frame.sprites.iter().enumerate() {
            let tex_bg = match s.paint {
                SpritePaint::Image(img) => &self.image_bgs[img],
                SpritePaint::Color(_)
                | SpritePaint::Ripple { .. }
                | SpritePaint::Spotlight { .. } => self.blank_bg,
            };
            rp.set_bind_group(0, &self.sprites.bg, &[self.sprites.offset(i)]);
            rp.set_bind_group(1, tex_bg, &[]);
            rp.draw(0..6, 0..1);
        }
    }
}

const fn attachment(
    view: &wgpu::TextureView,
    clear: wgpu::Color,
) -> wgpu::RenderPassColorAttachment<'_> {
    wgpu::RenderPassColorAttachment {
        view,
        depth_slice: None,
        resolve_target: None,
        ops: wgpu::Operations {
            load: wgpu::LoadOp::Clear(clear),
            store: wgpu::StoreOp::Store,
        },
    }
}

const fn load_attachment(
    view: &wgpu::TextureView,
    store: bool,
) -> wgpu::RenderPassColorAttachment<'_> {
    wgpu::RenderPassColorAttachment {
        view,
        depth_slice: None,
        resolve_target: None,
        ops: wgpu::Operations {
            load: wgpu::LoadOp::Load,
            store: if store {
                wgpu::StoreOp::Store
            } else {
                wgpu::StoreOp::Discard
            },
        },
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "packs per-frame stage view, quad, and sprite uniform buffers with disjoint borrows"
)]
fn write_stage_uniforms(
    queue: &wgpu::Queue,
    view_ubuf: &wgpu::Buffer,
    quads: &Blocks,
    sprites: &Blocks,
    background: [f32; 3],
    size: [f32; 2],
    frame: &Frame,
    scratch: &mut Scratch,
) -> FrameInfo {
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
    queue.write_buffer(view_ubuf, 0, bytemuck::bytes_of(&view_u));

    scratch.quads.clear();
    scratch.quads.extend(frame.quads.iter().map(|q| {
        let (color, textured) = match q.paint {
            Paint::Color(c) => (c, 0.0),
            Paint::Texture(_) => (background, 1.0),
        };
        let len = |a: [f32; 3]| (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
        let (edge_rgb, edge_w) = q.edge.unwrap_or(([0.0; 3], 0.0));
        let (wipe, caret) = q.wipe.map_or(([0.0; 4], [0.0; 4]), |wipe| {
            let wipe_dir = match wipe.from {
                Side::Right => 1.0,
                Side::Left => -1.0,
            };
            let (rgb, width, glow, glow_radius) = wipe.caret.unwrap_or(([0.0; 3], 0.0, 0.0, 0.0));
            (
                [wipe.boundary, wipe_dir, width, glow_radius],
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
    quads.write(queue, &scratch.quads, &mut scratch.bytes);

    scratch.sprites.clear();
    scratch.sprites.extend(frame.sprites.iter().map(|s| {
        let (color, mode, shape, extra) = match s.paint {
            SpritePaint::Color(c) => (c, 0.0, [0.0; 4], [0.0; 4]),
            SpritePaint::Image(_) => ([0.0; 3], 1.0, [0.0; 4], [0.0; 4]),
            SpritePaint::Ripple {
                color,
                radius_px,
                width_px,
            } => (color, 2.0, [radius_px, width_px, 0.0, 0.0], [0.0; 4]),
            SpritePaint::Spotlight {
                color,
                hole,
                radius_px,
                feather_px,
            } => (color, 3.0, hole, [radius_px, feather_px, 0.0, 0.0]),
        };
        SpriteUniforms {
            rect: s.rect,
            color: [color[0], color[1], color[2], mode],
            params: [s.opacity, s.blur_px, size[0], size[1]],
            shape,
            extra,
        }
    }));
    sprites.write(queue, &scratch.sprites, &mut scratch.bytes);

    FrameInfo {
        frame_index: frame.index,
        depth_of_field: depth_of_field(frame),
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

    #[test]
    fn sharp_frames_match_the_optical_path_after_focus_and_overlay_changes() {
        let stage: Stage = serde_json::from_str(
            r##"{
                "width": 168, "height": 96, "duration_sec": 1, "background": "#000000",
                "camera": { "target": [0, 0, 0], "distance": 10, "elevation_deg": 0 },
                "surfaces": [{ "name": "card", "size": [6, 3], "position": [0, 0, 0],
                               "opacity": 0.75, "color": "#ffffff" }],
                "overlay": [{ "type": "rect", "color": "#ff0000", "rect": [0, 0, 20, 20] }]
            }"##,
        )
        .unwrap();
        let assets = stage.prepare(Path::new("."), 1.0).unwrap();
        let finish = Finish {
            grain_strength: 0.0,
            halation: 0.3,
            vignette: 0.0,
            tone: Tone::Neutral,
        };
        let mut engine =
            StageEngine::new(GpuContext::new().unwrap(), &stage, &assets, finish).unwrap();
        let sharp = stage.frame(0, &assets);
        let mut optical = sharp.clone();
        // A nonzero aperture below the blur threshold exercises the full optical path.
        optical.view.coc_scale = 0.001;
        let mut blurred = sharp.clone();
        blurred.view.coc_scale = 20.0;
        blurred.view.focus = 5.0;
        let mut bare = sharp.clone();
        bare.sprites.clear();

        let reference = engine.render_rgba(&optical).unwrap();
        assert!(reference != engine.render_rgba(&blurred).unwrap());
        assert!(reference == engine.render_rgba(&sharp).unwrap());
        assert!(reference == engine.render_rgba(&optical).unwrap());

        for format in [YuvFormat::Planar420, YuvFormat::Nv12] {
            let mut output = Vec::new();
            let frames = [&optical, &blurred, &sharp, &bare, &bare, &sharp];
            engine
                .render_stream_yuv(frames.into_iter().cloned(), format, |_, pixels| {
                    output.push(pixels.to_vec());
                    Ok(())
                })
                .unwrap();
            assert_eq!(output.len(), frames.len());
            assert!(output[0] != output[1]);
            assert!(output[0] == output[2]);
            assert!(output[2] != output[3]);
            assert!(output[3] == output[4]);
            assert!(output[0] == output[5]);
        }
    }

    #[test]
    fn updates_dynamic_sequence_surface_texture_across_frames_on_gpu() {
        let dir = std::env::temp_dir().join(format!("studio-stage-dyn-{}", std::process::id()));
        drop(std::fs::remove_dir_all(&dir));
        let seq_dir = dir.join("frames");
        std::fs::create_dir_all(&seq_dir).unwrap();
        RgbaImage::from_pixel(64, 64, image::Rgba([240, 20, 20, 255]))
            .save(seq_dir.join("0000.png"))
            .unwrap();
        RgbaImage::from_pixel(64, 64, image::Rgba([20, 240, 20, 255]))
            .save(seq_dir.join("0001.png"))
            .unwrap();

        let stage: Stage = serde_json::from_str(
            r##"{
                "width": 320, "height": 180, "fps": 10, "duration_sec": 0.2,
                "background": "#000000",
                "camera": { "target": [0, 0, 0], "distance": 10, "elevation_deg": 0 },
                "surfaces": [{
                    "name": "clip",
                    "size": [6, 3],
                    "position": [0, 0, 0],
                    "textures": [{ "src": "frames", "fps": 10 }]
                }]
            }"##,
        )
        .unwrap();
        let assets = stage.prepare(&dir, 1.0).unwrap();
        assert!(assets.has_dynamic_media());

        let finish = Finish {
            grain_strength: 0.0,
            halation: 0.0,
            vignette: 0.0,
            tone: Tone::Neutral,
        };
        let mut engine =
            StageEngine::new(GpuContext::new().unwrap(), &stage, &assets, finish).unwrap();
        let img0 = engine.render_image(&stage.frame(0, &assets)).unwrap();
        for (idx, img) in assets.sample_dynamic_at(0.15).unwrap() {
            engine.update_image(idx, &img).unwrap();
        }
        let img1 = engine.render_image(&stage.frame(1, &assets)).unwrap();

        let c0 = img0.get_pixel(160, 90).0;
        let c1 = img1.get_pixel(160, 90).0;
        assert!(c0[0] > 200 && c0[1] < 50, "frame 0 should be red: {c0:?}");
        assert!(c1[1] > 200 && c1[0] < 50, "frame 1 should be green: {c1:?}");

        let mut luma = Vec::new();
        engine
            .render_stream_yuv_with(
                0..2,
                YuvFormat::Planar420,
                |updater, &index| {
                    for (slot, image) in assets.sample_dynamic_at(index as f32 * 0.15).unwrap() {
                        updater.update_image(slot, &image)?;
                    }
                    Ok(stage.frame(index, &assets))
                },
                |_, pixels| {
                    luma.push(pixels[90 * 320 + 160]);
                    Ok(())
                },
            )
            .unwrap();
        assert!(luma[0] < 100 && luma[1] > 130, "red to green: {luma:?}");

        drop(std::fs::remove_dir_all(&dir));
    }

    #[test]
    fn composites_transparent_chrome_overlay_layer_in_srgb_after_finish() {
        let dir = std::env::temp_dir().join(format!("studio-stage-hud-{}", std::process::id()));
        drop(std::fs::remove_dir_all(&dir));
        let hud_dir = dir.join("hud");
        std::fs::create_dir_all(&hud_dir).unwrap();

        let mut f0 = RgbaImage::from_pixel(320, 180, image::Rgba([0, 0, 0, 0]));
        for y in 0..32 {
            for x in 0..64 {
                f0.put_pixel(x, y, image::Rgba([255, 90, 54, 255]));
            }
        }
        f0.save(hud_dir.join("0000.png")).unwrap();

        let mut f1 = RgbaImage::from_pixel(320, 180, image::Rgba([0, 0, 0, 0]));
        for y in 0..32 {
            for x in 0..64 {
                f1.put_pixel(x, y, image::Rgba([30, 200, 255, 255]));
            }
        }
        f1.save(hud_dir.join("0001.png")).unwrap();

        let stage: Stage = serde_json::from_str(
            r##"{
                "width": 320, "height": 180, "fps": 10, "duration_sec": 0.2,
                "background": "#000000",
                "camera": { "target": [0, 0, 0], "distance": 10, "elevation_deg": 0 },
                "surfaces": [{ "name": "card", "size": [6, 3], "position": [0, 0, 0], "color": "#204080" }],
                "overlay": [{ "type": "layer", "src": "hud", "fps": 10 }]
            }"##,
        )
        .unwrap();
        let assets = stage.prepare(&dir, 1.0).unwrap();
        assert!(assets.has_dynamic_media());

        // Use heavy film tone + vignette + grain to confirm the overlay layer is unaffected.
        let finish = Finish {
            grain_strength: 0.04,
            halation: 0.05,
            vignette: 0.5,
            tone: Tone::Film,
        };
        let mut engine =
            StageEngine::new(GpuContext::new().unwrap(), &stage, &assets, finish).unwrap();
        let img0 = engine.render_image(&stage.frame(0, &assets)).unwrap();
        for (idx, img) in assets.sample_dynamic_at(0.15).unwrap() {
            engine.update_image(idx, &img).unwrap();
        }
        let img1 = engine.render_image(&stage.frame(1, &assets)).unwrap();

        let p0 = img0.get_pixel(12, 12).0;
        let p1 = img1.get_pixel(12, 12).0;
        assert!(
            p0[0] >= 253 && p0[1].abs_diff(90) <= 2 && p0[2].abs_diff(54) <= 2,
            "frame 0 HUD pixel should land in exact sRGB: {p0:?}"
        );
        assert!(
            p1[0].abs_diff(30) <= 2 && p1[1].abs_diff(200) <= 2 && p1[2] >= 253,
            "frame 1 HUD pixel should advance to cyan in exact sRGB: {p1:?}"
        );

        drop(std::fs::remove_dir_all(&dir));
    }

    #[test]
    fn renders_spotlight_cursor_and_click_ripple_on_gpu() {
        let stage: Stage = serde_json::from_str(
            r##"{
                "width": 320, "height": 180, "fps": 10, "duration_sec": 1.0,
                "background": "#ffffff",
                "camera": { "target": [0, 0, 0], "distance": 10, "elevation_deg": 0 },
                "surfaces": [{ "name": "bg", "size": [20, 12], "position": [0, 0, 0], "color": "#f0f0f0" }],
                "overlay": [
                    { "type": "spotlight", "rect": [100, 40, 120, 100], "dim": 0.7, "radius": 8, "feather": 2 },
                    { "type": "cursor", "x": [[0, 160], [1, 160]], "y": 90, "size": 24,
                      "clicks": [{ "at": 0.1, "duration_sec": 0.5, "radius": 36, "width": 4, "color": "#ff5a36" }] }
                ]
            }"##,
        )
        .unwrap();
        stage.validate().unwrap();
        let assets = stage.prepare(Path::new("."), 1.0).unwrap();
        let finish = Finish {
            grain_strength: 0.0,
            halation: 0.0,
            vignette: 0.0,
            tone: Tone::Neutral,
        };
        let mut engine =
            StageEngine::new(GpuContext::new().unwrap(), &stage, &assets, finish).unwrap();
        let img = engine.render_image(&stage.frame(2, &assets)).unwrap();

        let outside = img.get_pixel(20, 20).0;
        let inside = img.get_pixel(125, 65).0;
        assert!(
            outside[0] < 100 && inside[0] > 210,
            "spotlight should dim outside ({outside:?}) and preserve lit region ({inside:?})"
        );
        // Check that cursor + ripple left visible dark/accent pixels around (160, 90)
        let mut saw_accent = false;
        let mut saw_cursor = false;
        for y in 65..120 {
            for x in 135..195 {
                let p = img.get_pixel(x, y).0;
                if p[0] > 180 && p[0] > p[2].saturating_add(50) {
                    saw_accent = true;
                }
                if p[0] < 60 && p[1] < 60 && p[2] < 60 {
                    saw_cursor = true;
                }
            }
        }
        assert!(saw_cursor, "expected cursor arrow pixels around (160, 90)");
        assert!(
            saw_accent,
            "expected orange click ripple pixels around (160, 90)"
        );
    }

    #[test]
    fn renders_custom_wgsl_shader_with_camera_params_dof_and_surface_compositing() {
        let dir = std::env::temp_dir().join(format!("studio-wgsl-frag-{}", std::process::id()));
        drop(std::fs::remove_dir_all(&dir));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("sky.wgsl"),
            "
struct Studio {
  position: vec4<f32>,
  right: vec4<f32>,
  up: vec4<f32>,
  forward: vec4<f32>,
  dof: vec4<f32>,
  timing: vec4<f32>,
  pool: vec4<f32>,
  params: array<vec4<f32>, 16>,
};
@group(0) @binding(0) var<uniform> studio: Studio;

@fragment fn fs_main(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
  // Draw a bright vertical bar on the left side controlled by param[0].x and a signed CoC in param[0].y.
  let bar = select(0.0, 1.0, uv.x > 0.15 && uv.x < 0.25 && uv.y > 0.25 && uv.y < 0.75);
  let red = studio.params[0].x * bar;
  let blue = select(0.05, 0.5, studio.position.z > 0.0);
  let coc = studio.params[0].y;
  return vec4<f32>(red, 0.0, blue, coc);
}
",
        )
        .unwrap();

        let stage: Stage = serde_json::from_str(
            r##"{
                "width": 160, "height": 96, "fps": 10, "duration_sec": 0.3,
                "background": "#000000",
                "camera": { "target": [0, 0, 0], "distance": 10, "elevation_deg": 0, "aperture": 0.02 },
                "shader": {
                    "src": "sky.wgsl",
                    "params": [[0.2, 0.9, 0.9], [0.0, 0.0, 12.0]]
                },
                "surfaces": [{ "name": "card", "size": [3, 2], "position": [2.2, 0, 0], "color": "#00ff00" }],
                "overlay": [{ "type": "rect", "color": "#ffffff", "rect": [0, 0, 10, 10] }]
            }"##,
        )
        .unwrap();
        stage.validate().unwrap();
        let assets = stage.prepare(&dir, 1.0).unwrap();
        let finish = Finish {
            grain_strength: 0.0,
            halation: 0.0,
            vignette: 0.0,
            tone: Tone::Neutral,
        };
        let mut engine =
            StageEngine::new(GpuContext::new().unwrap(), &stage, &assets, finish).unwrap();

        let img0 = engine.render_image(&stage.frame(0, &assets)).unwrap();
        let img1 = engine.render_image(&stage.frame(1, &assets)).unwrap();
        let img2 = engine.render_image(&stage.frame(2, &assets)).unwrap();

        // Param 0 drives shader red intensity across frames 0 -> 1.
        assert!(
            img1.get_pixel(32, 48)[0] > img0.get_pixel(32, 48)[0] + 60,
            "animated shader param should brighten bar: f0={:?} f1={:?}",
            img0.get_pixel(32, 48).0,
            img1.get_pixel(32, 48).0,
        );
        // Camera position uniform is visible to the shader (blue backdrop).
        assert!(
            img1.get_pixel(10, 48)[2] > 140,
            "shader should read camera position uniform: {:?}",
            img1.get_pixel(10, 48).0,
        );
        // Surface quad composites on top of the custom shader pass on the right side.
        assert!(
            img1.get_pixel(115, 48)[1] > 220,
            "green stage surface should composite above shader: {:?}",
            img1.get_pixel(115, 48).0,
        );
        // Overlay draws above both shader and surface.
        assert!(
            img1.get_pixel(4, 4)[0] > 240 && img1.get_pixel(4, 4)[1] > 240,
            "overlay should composite above shader and surfaces: {:?}",
            img1.get_pixel(4, 4).0,
        );
        // Signed CoC in shader alpha blurs the bar outward into x=20 on frame 2.
        assert!(
            img2.get_pixel(20, 48)[0] > img1.get_pixel(20, 48)[0] + 20,
            "shader alpha CoC should drive optical DoF blur: sharp={:?} blur={:?}",
            img1.get_pixel(20, 48).0,
            img2.get_pixel(20, 48).0,
        );

        drop(std::fs::remove_dir_all(&dir));
    }

    #[test]
    fn steps_stateful_compute_shader_deterministically_for_stream_and_random_access() {
        let dir = std::env::temp_dir().join(format!("studio-wgsl-comp-{}", std::process::id()));
        drop(std::fs::remove_dir_all(&dir));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("sim.wgsl"),
            "
struct Studio {
  position: vec4<f32>,
  right: vec4<f32>,
  up: vec4<f32>,
  forward: vec4<f32>,
  dof: vec4<f32>,
  timing: vec4<f32>,
  pool: vec4<f32>,
  params: array<vec4<f32>, 16>,
};
@group(0) @binding(0) var<uniform> studio: Studio;
@group(0) @binding(1) var<storage, read_write> state: array<f32>;
@group(0) @binding(2) var<storage, read> state_in: array<f32>;

@compute @workgroup_size(1)
fn cs_main() {
  state[0] = state[0] + studio.timing.y;
}

@fragment fn fs_main(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
  let acc = clamp(state_in[0], 0.0, 1.0);
  return vec4<f32>(acc, 0.0, uv.x * 0.0, 0.0);
}
",
        )
        .unwrap();

        // 10 fps -> dt = 0.1s; warmup 2 frames + 2 substeps/frame ->
        // frame 0 has 3*0.1 = 0.3, frame 3 has 6*0.1 = 0.6.
        let stage: Stage = serde_json::from_str(
            r##"{
                "width": 160, "height": 96, "fps": 10, "duration_sec": 0.4,
                "background": "#000000",
                "camera": { "target": [0, 0, 0], "distance": 10, "elevation_deg": 0 },
                "shader": {
                    "src": "sim.wgsl",
                    "compute": {
                        "workgroups": [1, 1, 1],
                        "state_floats": 16,
                        "substeps": 2,
                        "warmup_frames": 2
                    }
                },
                "surfaces": []
            }"##,
        )
        .unwrap();
        stage.validate().unwrap();
        let assets = stage.prepare(&dir, 1.0).unwrap();
        let finish = Finish {
            grain_strength: 0.0,
            halation: 0.0,
            vignette: 0.0,
            tone: Tone::Neutral,
        };
        let mut engine =
            StageEngine::new(GpuContext::new().unwrap(), &stage, &assets, finish).unwrap();

        // Sequential stepping: 0, 1, 2, 3
        let seq0 = engine.render_image(&stage.frame(0, &assets)).unwrap();
        let _seq1 = engine.render_image(&stage.frame(1, &assets)).unwrap();
        let _seq2 = engine.render_image(&stage.frame(2, &assets)).unwrap();
        let seq3 = engine.render_image(&stage.frame(3, &assets)).unwrap();

        // Random-access backward jump back to frame 3 must reset, warmup, catch up, and match!
        let rand3 = engine.render_image(&stage.frame(3, &assets)).unwrap();
        let r0 = seq0.get_pixel(80, 48)[0];
        let r3 = seq3.get_pixel(80, 48)[0];
        let rr3 = rand3.get_pixel(80, 48)[0];
        assert!(
            r3 > r0 + 30,
            "stateful compute should accumulate across frames: f0={r0} f3={r3}"
        );
        assert!(
            r3.abs_diff(rr3) <= 1,
            "random-access catch-up must match sequential stream: seq={r3} rand={rr3}"
        );

        // Streaming YUV also steps sequentially without skipping frames when shader is active.
        let mut yuv_frames = Vec::new();
        let frames: Vec<_> = (0..4).map(|i| stage.frame(i, &assets)).collect();
        engine
            .render_stream_yuv(frames, YuvFormat::Nv12, |_, bytes| {
                yuv_frames.push(bytes.to_vec());
                Ok(())
            })
            .unwrap();
        assert_eq!(yuv_frames.len(), 4);
        assert_ne!(
            yuv_frames[0], yuv_frames[3],
            "streamed stateful shader frames must advance"
        );

        drop(std::fs::remove_dir_all(&dir));
    }

    #[test]
    fn rejects_invalid_wgsl_shader_with_typed_error() {
        let dir = std::env::temp_dir().join(format!("studio-wgsl-bad-{}", std::process::id()));
        drop(std::fs::remove_dir_all(&dir));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("broken.wgsl"), "fn not_valid_wgsl( { ???").unwrap();

        let stage: Stage = serde_json::from_str(
            r#"{
                "width": 160, "height": 96, "fps": 10, "duration_sec": 0.1,
                "camera": { "target": [0, 0, 0], "distance": 10, "elevation_deg": 0 },
                "shader": { "src": "broken.wgsl" },
                "surfaces": []
            }"#,
        )
        .unwrap();
        let assets = stage.prepare(&dir, 1.0).unwrap();
        let finish = Finish {
            grain_strength: 0.0,
            halation: 0.0,
            vignette: 0.0,
            tone: Tone::Neutral,
        };
        let err = StageEngine::new(GpuContext::new().unwrap(), &stage, &assets, finish)
            .expect_err("broken WGSL must fail cleanly");
        assert!(
            matches!(err, LensError::Shader(_)),
            "unexpected error: {err}"
        );

        drop(std::fs::remove_dir_all(&dir));
    }
}
