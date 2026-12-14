//! Scene-agnostic post chain: mip pyramid, half-resolution optical DoF, film finish, and
//! readback as RGBA8 or GPU-packed BT.709 YUV.
//!
//! A scene pass writes linear RGB into `.rgb`. Frames with depth of field also carry the signed
//! circle of confusion in `.a` (negative in front of the focus plane, positive behind it).
//! Everything after that pass is shared by every scene the engine can draw.

use std::collections::VecDeque;
use std::sync::{OnceLock, mpsc};

use bytemuck::{Pod, Zeroable};

use crate::{
    LensError, YuvFormat, make_simple_pipeline, samp_entry, shaders, storage_tex_entry, tex_entry,
    uniform_entry,
};

const SCENE_MIPS: u32 = 6;
const RING_SLOTS: usize = 4;
pub(crate) const DEFAULT_CA_STRENGTH: f32 = 0.0018;

/// Film-finish settings fixed for the life of an engine.
#[derive(Debug, Clone, Copy)]
pub struct Finish {
    pub grain_strength: f32,
    pub halation: f32,
    /// How much the corners darken (0 = none).
    pub vignette: f32,
    pub tone: Tone,
}

/// The highlight response of the finish.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// A soft shoulder above 0.8, a warm tint and a lifted black: a photographed look.
    Film,
    /// Colors pass through unchanged, so brand colors land exactly.
    Neutral,
}

impl Tone {
    const fn uniform(self) -> f32 {
        match self {
            Self::Film => 1.0,
            Self::Neutral => 0.0,
        }
    }
}

/// What the post chain needs to know about one frame.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FrameInfo {
    pub frame_index: u32,
    pub depth_of_field: bool,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct DofHalfUniforms {
    full_res: [f32; 2],
    half_res: [f32; 2],
    frame_seed: f32,
    _pad: [f32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct FinishRgbaUniforms {
    res: [f32; 2],
    frame_seed: f32,
    grain_strength: f32,
    halation: f32,
    vignette: f32,
    tone: f32,
    ca_strength: f32,
    depth_of_field: u32,
    _pad: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct FinishPackUniforms {
    res: [f32; 2],
    frame_seed: f32,
    grain_strength: f32,
    halation: f32,
    width: u32,
    height: u32,
    u_word_offset: u32,
    v_word_offset: u32,
    packed_nv12: u32,
    vignette: f32,
    tone: f32,
    ca_strength: f32,
    _pad0: f32,
    _pad1: f32,
    _pad2: f32,
}

#[derive(Debug)]
struct YuvPacker {
    sharp: OnceLock<wgpu::ComputePipeline>,
    optical: OnceLock<wgpu::ComputePipeline>,
    bgl: wgpu::BindGroupLayout,
    ubuf: wgpu::Buffer,
    bg: wgpu::BindGroup,
    gpu_buf: wgpu::Buffer,
    staging_ring: [wgpu::Buffer; RING_SLOTS],
    frame_bytes: u64,
    u_word_offset: u32,
    v_word_offset: u32,
}

impl YuvPacker {
    // Each invocation finishes 16 pixels. Specialize the blur branch out of the inner
    // loop and compile only the variants the stream actually uses.
    fn pipeline(&self, device: &wgpu::Device, depth_of_field: bool) -> &wgpu::ComputePipeline {
        let slot = if depth_of_field {
            &self.optical
        } else {
            &self.sharp
        };
        slot.get_or_init(|| {
            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("finish-pack-wgsl"),
                source: wgpu::ShaderSource::Wgsl(shaders::FINISH_PACK_WGSL.into()),
            });
            let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("finish-pack-pl"),
                bind_group_layouts: &[Some(&self.bgl)],
                immediate_size: 0,
            });
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("finish-and-pack"),
                layout: Some(&pl),
                module: &shader,
                entry_point: Some("finish_and_pack"),
                compilation_options: wgpu::PipelineCompilationOptions {
                    constants: &[("depth_of_field", f64::from(depth_of_field))],
                    ..Default::default()
                },
                cache: None,
            })
        })
    }
}

#[derive(Debug)]
struct RgbaReadback {
    final_tex: wgpu::Texture,
    final_view: wgpu::TextureView,
    staging_buf: wgpu::Buffer,
    padded_bytes_per_row: u32,
}

impl RgbaReadback {
    fn new(device: &wgpu::Device, (w, h): (u32, u32)) -> Self {
        let final_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("final-tex"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let final_view = final_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_bytes_per_row = (w * 4).div_ceil(align) * align;
        let staging_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback-staging"),
            size: u64::from(padded_bytes_per_row * h),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        Self {
            final_tex,
            final_view,
            staging_buf,
            padded_bytes_per_row,
        }
    }
}

#[derive(Debug)]
pub(crate) struct PostChain {
    width: u32,
    height: u32,
    half_width: u32,
    half_height: u32,
    finish: Finish,
    ca_strength: f32,

    scene_col_tex: wgpu::Texture,
    target: wgpu::TextureView,
    scene_col_full_view: wgpu::TextureView,
    dof_half_view: wgpu::TextureView,
    lin_sampler: wgpu::Sampler,
    downsample_bgl: wgpu::BindGroupLayout,
    downsample_pipeline: OnceLock<wgpu::ComputePipeline>,
    downsample_bg: wgpu::BindGroup,
    dof_half_bgl: wgpu::BindGroupLayout,
    dof_half_pipeline: OnceLock<wgpu::ComputePipeline>,
    dof_half_ubuf: wgpu::Buffer,
    dof_half_bg: wgpu::BindGroup,
    finish_rgba_pipeline: OnceLock<wgpu::RenderPipeline>,
    finish_rgba_bgl: wgpu::BindGroupLayout,
    finish_rgba_ubuf: wgpu::Buffer,
    finish_rgba_bg: wgpu::BindGroup,

    overlay: wgpu::TextureView,
    // At 4K either output path owns about 60 MiB of targets and staging buffers.
    // Allocate each on its first use and keep it for subsequent frames.
    rgba: OnceLock<RgbaReadback>,
    yuv_packer: OnceLock<YuvPacker>,
}

impl PostChain {
    /// `overlay` is a premultiplied sRGB layer, the size of the output, laid over the finished
    /// picture; `None` means no overlay.
    #[expect(
        clippy::too_many_lines,
        reason = "sequential GPU texture, compute mipmap, DoF, finish, and staging-buffer setup"
    )]
    pub(crate) fn new(
        device: &wgpu::Device,
        lin_sampler: &wgpu::Sampler,
        width: u32,
        height: u32,
        finish: Finish,
        overlay: Option<&wgpu::TextureView>,
    ) -> Self {
        // Textures start zeroed, so this one is fully transparent.
        let no_overlay = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("no-overlay"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba16Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
            .create_view(&wgpu::TextureViewDescriptor::default());
        let overlay = overlay.unwrap_or(&no_overlay);
        let w = width.max(32);
        let h = height.max(32);
        let half_w = (w / 2).max(1);
        let half_h = (h / 2).max(1);

        let scene_col_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("scene-col"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: SCENE_MIPS,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let mip_views: Vec<wgpu::TextureView> = (0..SCENE_MIPS)
            .map(|level| {
                scene_col_tex.create_view(&wgpu::TextureViewDescriptor {
                    base_mip_level: level,
                    mip_level_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        let scene_col_full_view =
            scene_col_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let dof_half_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("dof-half"),
            size: wgpu::Extent3d {
                width: half_w,
                height: half_h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let dof_half_view = dof_half_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let dof_half_ubuf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("dof-half-ubuf"),
            size: size_of::<DofHalfUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let finish_rgba_ubuf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("finish-rgba-ubuf"),
            size: size_of::<FinishRgbaUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // Single-pass compute mipmap downsampler (mip0 -> mips 1..5), compiled lazily on first use.
        let downsample_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("downsample-bgl"),
            entries: &[
                tex_entry(0, wgpu::ShaderStages::COMPUTE, false),
                storage_tex_entry(1, wgpu::TextureFormat::Rgba16Float),
                storage_tex_entry(2, wgpu::TextureFormat::Rgba16Float),
                storage_tex_entry(3, wgpu::TextureFormat::Rgba16Float),
                storage_tex_entry(4, wgpu::TextureFormat::Rgba16Float),
                storage_tex_entry(5, wgpu::TextureFormat::Rgba16Float),
            ],
        });
        let downsample_entries: Vec<wgpu::BindGroupEntry<'_>> = mip_views
            .iter()
            .enumerate()
            .map(|(i, view)| wgpu::BindGroupEntry {
                binding: i as u32,
                resource: wgpu::BindingResource::TextureView(view),
            })
            .collect();
        let downsample_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("downsample-bg"),
            layout: &downsample_bgl,
            entries: &downsample_entries,
        });

        // Half-resolution compute optical DoF -> dof_half_tex, compiled lazily on first use.
        let dof_half_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("dof-half-bgl"),
            entries: &[
                uniform_entry(0, wgpu::ShaderStages::COMPUTE),
                tex_entry(1, wgpu::ShaderStages::COMPUTE, true),
                samp_entry(2, wgpu::ShaderStages::COMPUTE),
                storage_tex_entry(3, wgpu::TextureFormat::Rgba16Float),
            ],
        });
        let dof_half_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("dof-half-bg"),
            layout: &dof_half_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: dof_half_ubuf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&scene_col_full_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(lin_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&dof_half_view),
                },
            ],
        });

        // RGBA single-frame path: composite + halation + film finish -> final_tex (compiled lazily).
        let finish_rgba_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("finish-rgba-bgl"),
            entries: &[
                uniform_entry(0, wgpu::ShaderStages::FRAGMENT),
                tex_entry(1, wgpu::ShaderStages::FRAGMENT, true),
                tex_entry(2, wgpu::ShaderStages::FRAGMENT, true),
                samp_entry(3, wgpu::ShaderStages::FRAGMENT),
                tex_entry(4, wgpu::ShaderStages::FRAGMENT, false),
            ],
        });
        let finish_rgba_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("finish-rgba-bg"),
            layout: &finish_rgba_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: finish_rgba_ubuf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&scene_col_full_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&dof_half_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(lin_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(overlay),
                },
            ],
        });

        #[expect(
            clippy::expect_used,
            reason = "SCENE_MIPS is constant 5, so mip_views always contains mip 0"
        )]
        let target = mip_views.into_iter().next().expect("mip 0");

        Self {
            width: w,
            height: h,
            half_width: half_w,
            half_height: half_h,
            finish,
            ca_strength: DEFAULT_CA_STRENGTH,
            scene_col_tex,
            target,
            scene_col_full_view,
            dof_half_view,
            lin_sampler: lin_sampler.clone(),
            downsample_bgl,
            downsample_pipeline: OnceLock::new(),
            downsample_bg,
            dof_half_bgl,
            dof_half_pipeline: OnceLock::new(),
            dof_half_ubuf,
            dof_half_bg,
            finish_rgba_pipeline: OnceLock::new(),
            finish_rgba_bgl,
            finish_rgba_ubuf,
            finish_rgba_bg,
            overlay: overlay.clone(),
            rgba: OnceLock::new(),
            yuv_packer: OnceLock::new(),
        }
    }

    pub(crate) const fn set_ca_strength(&mut self, ca_strength: f32) {
        self.ca_strength = ca_strength;
    }

    /// Rebinds the post-finish sRGB overlay texture view for both RGBA and YUV paths.
    pub(crate) fn set_overlay_view(&mut self, device: &wgpu::Device, overlay: &wgpu::TextureView) {
        self.finish_rgba_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("finish-rgba-bg"),
            layout: &self.finish_rgba_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.finish_rgba_ubuf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&self.scene_col_full_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&self.dof_half_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&self.lin_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(overlay),
                },
            ],
        });
        self.overlay = overlay.clone();
        if let Some(packer) = self.yuv_packer.get_mut() {
            packer.bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("finish-pack-bg"),
                layout: &packer.bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: packer.ubuf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&self.scene_col_full_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&self.dof_half_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::Sampler(&self.lin_sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: packer.gpu_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: wgpu::BindingResource::TextureView(overlay),
                    },
                ],
            });
        }
    }

    pub(crate) const fn scene_texture(&self) -> &wgpu::Texture {
        &self.scene_col_tex
    }

    pub(crate) const fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub(crate) const fn can_pack_yuv(&self) -> bool {
        self.width.is_multiple_of(8) && self.height.is_multiple_of(2)
    }

    fn write_dof_uniforms(&self, queue: &wgpu::Queue, frame: FrameInfo) {
        if !frame.depth_of_field {
            return;
        }
        let dof_u = DofHalfUniforms {
            full_res: [self.width as f32, self.height as f32],
            half_res: [self.half_width as f32, self.half_height as f32],
            frame_seed: (frame.frame_index + 1) as f32,
            _pad: [0.0; 3],
        };
        queue.write_buffer(&self.dof_half_ubuf, 0, bytemuck::bytes_of(&dof_u));
    }

    fn downsample_pipeline(&self, device: &wgpu::Device) -> &wgpu::ComputePipeline {
        self.downsample_pipeline.get_or_init(|| {
            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("downsample-mips-wgsl"),
                source: wgpu::ShaderSource::Wgsl(shaders::DOWNSAMPLE_MIPS_WGSL.into()),
            });
            let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("downsample-pl"),
                bind_group_layouts: &[Some(&self.downsample_bgl)],
                immediate_size: 0,
            });
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("downsample-mips"),
                layout: Some(&pl),
                module: &shader,
                entry_point: Some("downsample"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                cache: None,
            })
        })
    }

    fn dof_half_pipeline(&self, device: &wgpu::Device) -> &wgpu::ComputePipeline {
        self.dof_half_pipeline.get_or_init(|| {
            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("dof-half-wgsl"),
                source: wgpu::ShaderSource::Wgsl(shaders::DOF_HALF_WGSL.into()),
            });
            let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("dof-half-pl"),
                bind_group_layouts: &[Some(&self.dof_half_bgl)],
                immediate_size: 0,
            });
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("dof-half-pipeline"),
                layout: Some(&pl),
                module: &shader,
                entry_point: Some("dof_half"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                cache: None,
            })
        })
    }

    fn finish_rgba_pipeline(&self, device: &wgpu::Device) -> &wgpu::RenderPipeline {
        self.finish_rgba_pipeline.get_or_init(|| {
            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("finish-rgba-wgsl"),
                source: wgpu::ShaderSource::Wgsl(shaders::FINISH_RGBA_WGSL.into()),
            });
            let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("finish-rgba-pl"),
                bind_group_layouts: &[Some(&self.finish_rgba_bgl)],
                immediate_size: 0,
            });
            make_simple_pipeline(device, &pl, &shader, wgpu::TextureFormat::Rgba8Unorm)
        })
    }

    fn encode_mips_and_dof(
        &self,
        device: &wgpu::Device,
        enc: &mut wgpu::CommandEncoder,
        frame: FrameInfo,
    ) {
        // Halation also samples the pyramid, including on frames without optical blur.
        if frame.depth_of_field || self.finish.halation > 0.0 {
            let pipeline = self.downsample_pipeline(device);
            let mut cp = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("downsample-mips-pass"),
                timestamp_writes: None,
            });
            cp.set_pipeline(pipeline);
            cp.set_bind_group(0, &self.downsample_bg, &[]);
            cp.dispatch_workgroups(
                self.half_width.div_ceil(16),
                self.half_height.div_ceil(16),
                1,
            );
        }
        if frame.depth_of_field {
            let pipeline = self.dof_half_pipeline(device);
            let mut cp = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("dof-half-pass"),
                timestamp_writes: None,
            });
            cp.set_pipeline(pipeline);
            cp.set_bind_group(0, &self.dof_half_bg, &[]);
            cp.dispatch_workgroups(
                self.half_width.div_ceil(16),
                self.half_height.div_ceil(16),
                1,
            );
        }
    }

    /// Renders one frame and returns packed `width * height * 4` RGBA8 bytes. `scene` writes its
    /// uniforms and records its pass into the target it is handed.
    pub(crate) fn render_rgba(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: FrameInfo,
        scene: impl FnOnce(&mut wgpu::CommandEncoder, &wgpu::TextureView),
    ) -> Result<Vec<u8>, LensError> {
        let rgba = self
            .rgba
            .get_or_init(|| RgbaReadback::new(device, self.dimensions()));
        self.write_dof_uniforms(queue, frame);
        let finish_u = FinishRgbaUniforms {
            res: [self.width as f32, self.height as f32],
            frame_seed: (frame.frame_index + 1) as f32,
            grain_strength: self.finish.grain_strength,
            halation: self.finish.halation,
            vignette: self.finish.vignette,
            tone: self.finish.tone.uniform(),
            ca_strength: self.ca_strength,
            depth_of_field: u32::from(frame.depth_of_field),
            _pad: 0,
        };
        queue.write_buffer(&self.finish_rgba_ubuf, 0, bytemuck::bytes_of(&finish_u));

        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("lens-rgba-enc"),
        });
        scene(&mut enc, &self.target);
        self.encode_mips_and_dof(device, &mut enc, frame);
        let finish_rgba_pipeline = self.finish_rgba_pipeline(device);
        {
            let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("finish-rgba-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &rgba.final_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            rp.set_pipeline(finish_rgba_pipeline);
            rp.set_bind_group(0, &self.finish_rgba_bg, &[]);
            rp.draw(0..3, 0..1);
        };
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &rgba.final_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &rgba.staging_buf,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(rgba.padded_bytes_per_row),
                    rows_per_image: Some(self.height),
                },
            },
            wgpu::Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
        );

        let sub = queue.submit([enc.finish()]);
        let slice = rgba.staging_buf.slice(..);
        let (tx, rx) = mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            drop(tx.send(res));
        });
        drop(device.poll(wgpu::PollType::Wait {
            submission_index: sub,
            timeout: None,
        }));
        rx.recv()
            .map_err(|e| LensError::Readback(e.to_string()))?
            .map_err(|e| LensError::Readback(e.to_string()))?;

        let mapped = slice
            .get_mapped_range()
            .map_err(|e| LensError::Readback(e.to_string()))?;
        let unpadded = (self.width * 4) as usize;
        let padded = rgba.padded_bytes_per_row as usize;
        let out = if padded == unpadded {
            mapped.to_vec()
        } else {
            let mut out = Vec::with_capacity(unpadded * self.height as usize);
            for row in mapped.chunks_exact(padded) {
                out.extend_from_slice(&row[..unpadded]);
            }
            out
        };
        drop(mapped);
        rgba.staging_buf.unmap();
        Ok(out)
    }

    /// Pipelined 4-buffered render of fused BT.709 TV-range YUV420p or NV12 frames
    /// (`width * height * 3 / 2` bytes each). For every item, `scene` writes its uniforms, records
    /// its pass into the target it is handed, and returns the frame's [`FrameInfo`].
    #[expect(
        clippy::too_many_lines,
        reason = "pipelined 4-slot GPU ring submission and staging readback loop"
    )]
    pub(crate) fn render_stream_yuv<T, I, S, F>(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        items: I,
        format: YuvFormat,
        mut scene: S,
        mut on_frame: F,
    ) -> Result<(), LensError>
    where
        I: IntoIterator<Item = T>,
        S: FnMut(&T, &mut wgpu::CommandEncoder, &wgpu::TextureView) -> Result<FrameInfo, LensError>,
        F: FnMut(u32, &[u8]) -> Result<(), LensError>,
    {
        struct InFlight {
            slot: usize,
            frame_index: u32,
            sub: Option<wgpu::SubmissionIndex>,
            rx: mpsc::Receiver<Result<(), wgpu::BufferAsyncError>>,
        }

        if !self.can_pack_yuv() {
            return Err(LensError::Readback(format!(
                "YUV GPU packing requires width%8==0 and height%2==0 (got {}x{})",
                self.width, self.height
            )));
        }
        let packer = self
            .yuv_packer
            .get_or_init(|| build_yuv_packer(device, self));
        let packed_nv12 = match format {
            YuvFormat::Planar420 => 0_u32,
            YuvFormat::Nv12 => 1_u32,
        };

        let drain = |item: InFlight, emit: &mut F| -> Result<(), LensError> {
            drop(device.poll(wgpu::PollType::Wait {
                submission_index: item.sub,
                timeout: None,
            }));
            item.rx
                .recv()
                .map_err(|e| LensError::Readback(e.to_string()))?
                .map_err(|e| LensError::Readback(e.to_string()))?;
            let staging = &packer.staging_ring[item.slot];
            {
                let mapped = staging
                    .slice(..)
                    .get_mapped_range()
                    .map_err(|e| LensError::Readback(e.to_string()))?;
                emit(item.frame_index, &mapped)?;
            };
            staging.unmap();
            Ok(())
        };

        let mut in_flight: VecDeque<InFlight> = VecDeque::with_capacity(RING_SLOTS);
        let mut next_slot = 0_usize;
        for item in items {
            if in_flight.len() == RING_SLOTS
                && let Some(oldest) = in_flight.pop_front()
            {
                drain(oldest, &mut on_frame)?;
            }
            let slot = next_slot;
            next_slot = (next_slot + 1) % RING_SLOTS;

            let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("lens-yuv-enc"),
            });
            let frame = scene(&item, &mut enc, &self.target)?;
            self.write_dof_uniforms(queue, frame);
            let pack_u = FinishPackUniforms {
                res: [self.width as f32, self.height as f32],
                frame_seed: (frame.frame_index + 1) as f32,
                grain_strength: self.finish.grain_strength,
                halation: self.finish.halation,
                width: self.width,
                height: self.height,
                u_word_offset: packer.u_word_offset,
                v_word_offset: packer.v_word_offset,
                packed_nv12,
                vignette: self.finish.vignette,
                tone: self.finish.tone.uniform(),
                ca_strength: self.ca_strength,
                _pad0: 0.0,
                _pad1: 0.0,
                _pad2: 0.0,
            };
            queue.write_buffer(&packer.ubuf, 0, bytemuck::bytes_of(&pack_u));
            self.encode_mips_and_dof(device, &mut enc, frame);
            {
                let mut cp = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("finish-pack-yuv-pass"),
                    timestamp_writes: None,
                });
                cp.set_pipeline(packer.pipeline(device, frame.depth_of_field));
                cp.set_bind_group(0, &packer.bg, &[]);
                cp.dispatch_workgroups(
                    (self.width / 8).div_ceil(16),
                    (self.height / 2).div_ceil(8),
                    1,
                );
            };
            enc.copy_buffer_to_buffer(
                &packer.gpu_buf,
                0,
                &packer.staging_ring[slot],
                0,
                packer.frame_bytes,
            );

            let sub = queue.submit([enc.finish()]);
            let (tx, rx) = mpsc::channel();
            packer.staging_ring[slot]
                .slice(..)
                .map_async(wgpu::MapMode::Read, move |res| {
                    drop(tx.send(res));
                });
            in_flight.push_back(InFlight {
                slot,
                frame_index: frame.frame_index,
                sub,
                rx,
            });
        }
        while let Some(item) = in_flight.pop_front() {
            drain(item, &mut on_frame)?;
        }
        Ok(())
    }
}

fn build_yuv_packer(device: &wgpu::Device, post: &PostChain) -> YuvPacker {
    let (w, h) = post.dimensions();
    let y_bytes = u64::from(w * h);
    let uv_bytes = u64::from((w / 2) * (h / 2));
    let frame_bytes = y_bytes + uv_bytes * 2;
    let u_word_offset = (y_bytes / 4) as u32;
    let v_word_offset = ((y_bytes + uv_bytes) / 4) as u32;

    let ubuf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("finish-pack-ubuf"),
        size: size_of::<FinishPackUniforms>() as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let gpu_buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("pack-yuv-gpu"),
        size: frame_bytes,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let staging_ring = std::array::from_fn(|i| {
        const LABELS: [&str; RING_SLOTS] = [
            "pack-yuv-stage-0",
            "pack-yuv-stage-1",
            "pack-yuv-stage-2",
            "pack-yuv-stage-3",
        ];
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(LABELS[i]),
            size: frame_bytes,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        })
    });

    let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("finish-pack-bgl"),
        entries: &[
            uniform_entry(0, wgpu::ShaderStages::COMPUTE),
            tex_entry(1, wgpu::ShaderStages::COMPUTE, true),
            tex_entry(2, wgpu::ShaderStages::COMPUTE, true),
            samp_entry(3, wgpu::ShaderStages::COMPUTE),
            wgpu::BindGroupLayoutEntry {
                binding: 4,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: false },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            tex_entry(5, wgpu::ShaderStages::COMPUTE, false),
        ],
    });
    let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("finish-pack-bg"),
        layout: &bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: ubuf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&post.scene_col_full_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(&post.dof_half_view),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::Sampler(&post.lin_sampler),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: gpu_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::TextureView(&post.overlay),
            },
        ],
    });

    YuvPacker {
        sharp: OnceLock::new(),
        optical: OnceLock::new(),
        bgl,
        ubuf,
        bg,
        gpu_buf,
        staging_ring,
        frame_bytes,
        u_word_offset,
        v_word_offset,
    }
}

/// GPU compositor for an external straight-alpha sRGB RGBA8 overlay (e.g. rendered by Chrome)
/// converted to premultiplied sRGB at the output resolution for [`PostChain`] compositing after
/// film finish.
#[derive(Debug)]
pub(crate) struct ExternalOverlay {
    src_tex: wgpu::Texture,
    src_dims: (u32, u32),
    dst_view: wgpu::TextureView,
    pipeline: wgpu::RenderPipeline,
    bgl: wgpu::BindGroupLayout,
    bg: wgpu::BindGroup,
    sampler: wgpu::Sampler,
    dirty: bool,
}

impl ExternalOverlay {
    pub(crate) fn new(device: &wgpu::Device, out_dims: (u32, u32)) -> Self {
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ext-overlay-samp"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ext-overlay-bgl"),
            entries: &[
                tex_entry(0, wgpu::ShaderStages::FRAGMENT, true),
                samp_entry(1, wgpu::ShaderStages::FRAGMENT),
            ],
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ext-overlay-pl"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ext-overlay-wgsl"),
            source: wgpu::ShaderSource::Wgsl(shaders::OVERLAY_PREMULT_WGSL.into()),
        });
        let pipeline = make_simple_pipeline(device, &pl, &shader, wgpu::TextureFormat::Rgba16Float);
        let dst_view = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("ext-overlay-dst"),
                size: wgpu::Extent3d {
                    width: out_dims.0.max(1),
                    height: out_dims.1.max(1),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba16Float,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
            .create_view(&wgpu::TextureViewDescriptor::default());
        let (src_tex, bg) = Self::create_src(device, &bgl, &sampler, (1, 1));
        Self {
            src_tex,
            src_dims: (1, 1),
            dst_view,
            pipeline,
            bgl,
            bg,
            sampler,
            dirty: false,
        }
    }

    fn create_src(
        device: &wgpu::Device,
        bgl: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        dims: (u32, u32),
    ) -> (wgpu::Texture, wgpu::BindGroup) {
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ext-overlay-src"),
            size: wgpu::Extent3d {
                width: dims.0.max(1),
                height: dims.1.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ext-overlay-bg"),
            layout: bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        });
        (tex, bg)
    }

    pub(crate) const fn view(&self) -> &wgpu::TextureView {
        &self.dst_view
    }

    pub(crate) fn write_rgba(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        rgba: &[u8],
        dims: (u32, u32),
    ) -> Result<(), LensError> {
        let expected = (dims.0 as usize) * (dims.1 as usize) * 4;
        if dims.0 == 0 || dims.1 == 0 || rgba.len() != expected {
            return Err(LensError::TextureUpdate(format!(
                "expected {expected} RGBA bytes for {}x{} overlay, got {}",
                dims.0,
                dims.1,
                rgba.len()
            )));
        }
        if self.src_dims != dims {
            let (tex, bg) = Self::create_src(device, &self.bgl, &self.sampler, dims);
            self.src_tex = tex;
            self.bg = bg;
            self.src_dims = dims;
        }
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.src_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(dims.0 * 4),
                rows_per_image: Some(dims.1),
            },
            wgpu::Extent3d {
                width: dims.0,
                height: dims.1,
                depth_or_array_layers: 1,
            },
        );
        self.dirty = true;
        Ok(())
    }

    pub(crate) fn encode_if_dirty(&mut self, enc: &mut wgpu::CommandEncoder) {
        if !self.dirty {
            return;
        }
        let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ext-overlay-premult"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.dst_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        rp.set_pipeline(&self.pipeline);
        rp.set_bind_group(0, &self.bg, &[]);
        rp.draw(0..3, 0..1);
        self.dirty = false;
    }
}
