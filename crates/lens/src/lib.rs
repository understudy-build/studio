pub mod hdri;
mod shaders;

use std::collections::VecDeque;
use std::io::Write;
use std::sync::mpsc;

use bytemuck::{Pod, Zeroable};
use image::RgbaImage;
use thiserror::Error;
use understudy_build_device::{ChassisFinish, DeviceSpec};
use understudy_build_optics::{CameraState, ThemeMode};

pub use hdri::{HdriError, HdriImage};

#[derive(Debug, Error)]
pub enum LensError {
    #[error("no suitable GPU adapter found for headless wgpu rendering")]
    NoAdapter,
    #[error("failed to create wgpu device: {0}")]
    DeviceRequest(String),
    #[error("GPU readback failed: {0}")]
    Readback(String),
    #[error("HDRI error: {0}")]
    Hdri(#[from] HdriError),
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SceneUniforms {
    cam_pos: [f32; 4],
    cam_right: [f32; 4],
    cam_up: [f32; 4],
    cam_fwd: [f32; 4],
    screen_dims: [f32; 4],
    bezel_dims: [f32; 4],
    corners: [f32; 4],
    page_params: [f32; 4],
    env_params: [f32; 4],
    chassis_dims: [f32; 4],
    chassis_extra: [f32; 4],
    trackpad_dims: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct DofUniforms {
    res: [f32; 2],
    focus_dist: f32,
    f_number: f32,
    focal_len: f32,
    max_blur_px: f32,
    frame_seed: f32,
    halation: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct FinishUniforms {
    res: [f32; 2],
    frame_seed: f32,
    grain_strength: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PackParams {
    width: u32,
    height: u32,
    u_word_offset: u32,
    v_word_offset: u32,
}

const RING_SLOTS: usize = 3;

struct YuvPacker {
    pack_y_pipeline: wgpu::ComputePipeline,
    pack_uv_pipeline: wgpu::ComputePipeline,
    pack_bg: wgpu::BindGroup,
    gpu_buf: wgpu::Buffer,
    staging_ring: [wgpu::Buffer; RING_SLOTS],
    frame_bytes: u64,
}

pub struct LensConfig {
    pub device: DeviceSpec,
    pub page_image: RgbaImage,
    pub chrome_image: Option<RgbaImage>,
    pub desk_image: Option<RgbaImage>,
    pub hdri: HdriImage,
    pub width: u32,
    pub height: u32,
    pub page_height_pt: f32,
    pub include_chrome: bool,
    pub render_chassis: bool,
    pub finish: ChassisFinish,
    pub theme: ThemeMode,
    pub lid_tilt_rad: f32,
    pub hdri_rot_rad: f32,
    pub hdri_exposure: f32,
    pub glare: f32,
    pub screen_brightness: f32,
    pub grain_strength: f32,
}

pub struct LensEngine {
    device: wgpu::Device,
    queue: wgpu::Queue,
    spec: DeviceSpec,
    width: u32,
    height: u32,
    page_height_pt: f32,
    include_chrome: bool,
    render_chassis: bool,
    finish: ChassisFinish,
    theme: ThemeMode,
    lid_tilt_rad: f32,
    hdri_rot_rad: f32,
    hdri_exposure: f32,
    glare: f32,
    screen_brightness: f32,
    grain_strength: f32,

    scene_pipeline: wgpu::RenderPipeline,
    dof_pipeline: wgpu::RenderPipeline,
    finish_pipeline: wgpu::RenderPipeline,
    mip_rgba8_pipeline: wgpu::RenderPipeline,
    mip_rgba16f_pipeline: wgpu::RenderPipeline,
    mip_bgl: wgpu::BindGroupLayout,
    lin_sampler: wgpu::Sampler,

    scene_ubuf: wgpu::Buffer,
    dof_ubuf: wgpu::Buffer,
    finish_ubuf: wgpu::Buffer,

    scene_bg: wgpu::BindGroup,
    dof_bg: wgpu::BindGroup,
    finish_bg: wgpu::BindGroup,

    scene_col_tex: wgpu::Texture,
    scene_col_mip_views: Vec<wgpu::TextureView>,
    scene_col_mip_bgs: Vec<wgpu::BindGroup>,
    scene_depth_view: wgpu::TextureView,
    dof_view: wgpu::TextureView,
    final_tex: wgpu::Texture,
    final_view: wgpu::TextureView,

    staging_buf: wgpu::Buffer,
    padded_bytes_per_row: u32,
    yuv_packer: Option<YuvPacker>,
}

impl LensEngine {
    pub fn new(config: LensConfig) -> Result<Self, LensError> {
        pollster::block_on(Self::new_async(config))
    }

    async fn new_async(config: LensConfig) -> Result<Self, LensError> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: None,
                force_fallback_adapter: false,
                apply_limit_buckets: false,
            })
            .await
            .map_err(|_| LensError::NoAdapter)?;

        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("understudy-lens-device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::downlevel_defaults()
                    .using_resolution(adapter.limits()),
                ..Default::default()
            })
            .await
            .map_err(|e| LensError::DeviceRequest(e.to_string()))?;

        let lin_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("linear-clamp"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        let aniso_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("aniso-clamp"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: 16,
            ..Default::default()
        });

        let hdri_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("hdri-repeat"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        let desk_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("desk-repeat-aniso"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: 16,
            ..Default::default()
        });

        // Mipmap blit pipeline (used for static textures once and scene color every frame)
        let mip_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mipmap-wgsl"),
            source: wgpu::ShaderSource::Wgsl(shaders::MIPMAP_WGSL.into()),
        });
        let mip_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mip-bgl"),
            entries: &[
                tex_entry(0, wgpu::TextureSampleType::Float { filterable: true }),
                samp_entry(1, wgpu::SamplerBindingType::Filtering),
            ],
        });
        let mip_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mip-pl"),
            bind_group_layouts: &[Some(&mip_bgl)],
            immediate_size: 0,
        });
        let mip_rgba8_pipeline =
            make_simple_pipeline(&device, &mip_pl, &mip_shader, wgpu::TextureFormat::Rgba8Unorm);
        let mip_rgba16f_pipeline = make_simple_pipeline(
            &device,
            &mip_pl,
            &mip_shader,
            wgpu::TextureFormat::Rgba16Float,
        );

        // Upload static textures + build full hardware mip chains
        let page_tex = upload_rgba8_mipmapped(
            &device,
            &queue,
            &mip_rgba8_pipeline,
            &mip_bgl,
            &lin_sampler,
            &config.page_image,
            "page-tex",
        );
        let chrome_fallback;
        let chrome_img = match &config.chrome_image {
            Some(img) => img,
            None => {
                chrome_fallback = RgbaImage::from_pixel(4, 4, image::Rgba([20, 20, 22, 255]));
                &chrome_fallback
            }
        };
        let chrome_tex = upload_rgba8_mipmapped(
            &device,
            &queue,
            &mip_rgba8_pipeline,
            &mip_bgl,
            &lin_sampler,
            chrome_img,
            "chrome-tex",
        );
        let hdri_tex = upload_hdri_mipmapped(
            &device,
            &queue,
            &mip_rgba16f_pipeline,
            &mip_bgl,
            &lin_sampler,
            &config.hdri,
        );
        let desk_fallback;
        let desk_img = match &config.desk_image {
            Some(img) => img,
            None => {
                desk_fallback = synthetic_walnut_desk(256, 256);
                &desk_fallback
            }
        };
        let desk_tex = upload_rgba8_mipmapped(
            &device,
            &queue,
            &mip_rgba8_pipeline,
            &mip_bgl,
            &lin_sampler,
            desk_img,
            "desk-tex",
        );

        // Render targets: cap scene_col mip chain at 6 levels (max DoF/halation sample LOD is 4.6)
        let w = config.width;
        let h = config.height;
        let scene_mips = mip_count(w, h).min(6);
        let scene_col_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("scene-col"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: scene_mips,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let scene_col_mip_views: Vec<wgpu::TextureView> = (0..scene_mips)
            .map(|level| {
                scene_col_tex.create_view(&wgpu::TextureViewDescriptor {
                    base_mip_level: level,
                    mip_level_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        let scene_col_mip_bgs: Vec<wgpu::BindGroup> = (1..scene_col_mip_views.len())
            .map(|level| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: None,
                    layout: &mip_bgl,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(
                                &scene_col_mip_views[level - 1],
                            ),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(&lin_sampler),
                        },
                    ],
                })
            })
            .collect();
        let scene_col_full_view = scene_col_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let scene_depth_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("scene-depth"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let scene_depth_view = scene_depth_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let dof_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("dof-tex"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let dof_view = dof_tex.create_view(&wgpu::TextureViewDescriptor::default());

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
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let final_view = final_tex.create_view(&wgpu::TextureViewDescriptor::default());

        // Uniform buffers
        let scene_ubuf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("scene-ubuf"),
            size: std::mem::size_of::<SceneUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let dof_ubuf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("dof-ubuf"),
            size: std::mem::size_of::<DofUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let finish_ubuf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("finish-ubuf"),
            size: std::mem::size_of::<FinishUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // Pass 1: Scene
        let scene_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("scene-wgsl"),
            source: wgpu::ShaderSource::Wgsl(shaders::SCENE_WGSL.into()),
        });
        let scene_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("scene-bgl"),
            entries: &[
                uniform_entry(0),
                tex_entry(1, wgpu::TextureSampleType::Float { filterable: true }),
                tex_entry(2, wgpu::TextureSampleType::Float { filterable: true }),
                tex_entry(3, wgpu::TextureSampleType::Float { filterable: true }),
                tex_entry(4, wgpu::TextureSampleType::Float { filterable: true }),
                samp_entry(5, wgpu::SamplerBindingType::Filtering),
                samp_entry(6, wgpu::SamplerBindingType::Filtering),
                samp_entry(7, wgpu::SamplerBindingType::Filtering),
            ],
        });
        let scene_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("scene-pl"),
            bind_group_layouts: &[Some(&scene_bgl)],
            immediate_size: 0,
        });
        let scene_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("scene-pipeline"),
            layout: Some(&scene_pl),
            vertex: wgpu::VertexState {
                module: &scene_shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &scene_shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[
                    Some(wgpu::ColorTargetState {
                        format: wgpu::TextureFormat::Rgba16Float,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    }),
                    Some(wgpu::ColorTargetState {
                        format: wgpu::TextureFormat::R32Float,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    }),
                ],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let page_view = page_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let chrome_view = chrome_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let hdri_view = hdri_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let desk_view = desk_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let scene_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("scene-bg"),
            layout: &scene_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: scene_ubuf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&page_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&chrome_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&hdri_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&desk_view),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::Sampler(&aniso_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::Sampler(&hdri_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::Sampler(&desk_sampler),
                },
            ],
        });

        // Pass 2: Optical DoF
        let dof_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("dof-wgsl"),
            source: wgpu::ShaderSource::Wgsl(shaders::DOF_WGSL.into()),
        });
        let dof_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("dof-bgl"),
            entries: &[
                uniform_entry(0),
                tex_entry(1, wgpu::TextureSampleType::Float { filterable: true }),
                tex_entry(2, wgpu::TextureSampleType::Float { filterable: false }),
                samp_entry(3, wgpu::SamplerBindingType::Filtering),
            ],
        });
        let dof_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("dof-pl"),
            bind_group_layouts: &[Some(&dof_bgl)],
            immediate_size: 0,
        });
        let dof_pipeline =
            make_simple_pipeline(&device, &dof_pl, &dof_shader, wgpu::TextureFormat::Rgba16Float);
        let dof_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("dof-bg"),
            layout: &dof_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: dof_ubuf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&scene_col_full_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&scene_depth_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&lin_sampler),
                },
            ],
        });

        // Pass 3: Film Finish
        let finish_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("finish-wgsl"),
            source: wgpu::ShaderSource::Wgsl(shaders::FINISH_WGSL.into()),
        });
        let finish_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("finish-bgl"),
            entries: &[
                uniform_entry(0),
                tex_entry(1, wgpu::TextureSampleType::Float { filterable: true }),
                samp_entry(2, wgpu::SamplerBindingType::Filtering),
            ],
        });
        let finish_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("finish-pl"),
            bind_group_layouts: &[Some(&finish_bgl)],
            immediate_size: 0,
        });
        let finish_pipeline = make_simple_pipeline(
            &device,
            &finish_pl,
            &finish_shader,
            wgpu::TextureFormat::Rgba8Unorm,
        );
        let finish_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("finish-bg"),
            layout: &finish_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: finish_ubuf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&dof_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&lin_sampler),
                },
            ],
        });

        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_bytes_per_row = (w * 4).div_ceil(align) * align;
        let staging_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback-staging"),
            size: (padded_bytes_per_row * h) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let yuv_packer = if w.is_multiple_of(8) && h.is_multiple_of(2) {
            Some(build_yuv_packer(&device, &queue, &final_view, w, h))
        } else {
            None
        };

        Ok(Self {
            device,
            queue,
            spec: config.device,
            width: w,
            height: h,
            page_height_pt: config.page_height_pt,
            include_chrome: config.include_chrome,
            render_chassis: config.render_chassis,
            finish: config.finish,
            theme: config.theme,
            lid_tilt_rad: config.lid_tilt_rad,
            hdri_rot_rad: config.hdri_rot_rad,
            hdri_exposure: config.hdri_exposure,
            glare: config.glare,
            screen_brightness: config.screen_brightness,
            grain_strength: config.grain_strength,
            scene_pipeline,
            dof_pipeline,
            finish_pipeline,
            mip_rgba8_pipeline,
            mip_rgba16f_pipeline,
            mip_bgl,
            lin_sampler,
            scene_ubuf,
            dof_ubuf,
            finish_ubuf,
            scene_bg,
            dof_bg,
            finish_bg,
            scene_col_tex,
            scene_col_mip_views,
            scene_col_mip_bgs,
            scene_depth_view,
            dof_view,
            final_tex,
            final_view,
            staging_buf,
            padded_bytes_per_row,
            yuv_packer,
        })
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn can_pack_yuv420(&self) -> bool {
        self.yuv_packer.is_some()
    }

    fn write_frame_uniforms(&self, cam: &CameraState) {
        let screen = self.spec.screen_m();
        let lid = self.spec.case_m();
        let bezel = self.spec.bezel_m();
        let page_view_h = self.spec.page_viewport_pt(self.include_chrome).height;
        let chrome_frac = self.spec.chrome_fraction(self.include_chrome);

        let finish_mode = match self.finish {
            ChassisFinish::SpaceBlack => 0.0,
            ChassisFinish::Silver => 1.0,
        };
        let (chassis_dims, chassis_extra, trackpad_dims) = match self.spec.laptop_chassis_mm {
            Some(c) if self.render_chassis => (
                [
                    c.base_width_mm * 0.001,
                    c.base_depth_mm * 0.001,
                    c.base_thickness_mm * 0.001,
                    c.lid_thickness_mm * 0.001,
                ],
                [
                    c.base_corner_mm * 0.001,
                    c.keyboard_width_mm * 0.001,
                    c.keyboard_depth_mm * 0.001,
                    c.keyboard_hinge_offset_mm * 0.001,
                ],
                [
                    c.trackpad_width_mm * 0.001,
                    c.trackpad_depth_mm * 0.001,
                    c.trackpad_front_offset_mm * 0.001,
                    1.0,
                ],
            ),
            _ => ([0.0; 4], [0.0; 4], [0.0, 0.0, 0.0, if self.render_chassis { 1.0 } else { 0.0 }]),
        };

        let scene_u = SceneUniforms {
            cam_pos: [cam.cam_pos[0], cam.cam_pos[1], cam.cam_pos[2], cam.tan_half_vfov],
            cam_right: [cam.cam_right[0], cam.cam_right[1], cam.cam_right[2], self.width as f32],
            cam_up: [cam.cam_up[0], cam.cam_up[1], cam.cam_up[2], self.height as f32],
            cam_fwd: [cam.cam_fwd[0], cam.cam_fwd[1], cam.cam_fwd[2], self.lid_tilt_rad],
            screen_dims: [screen.width, screen.height, lid.width, lid.height],
            bezel_dims: [bezel.top, bezel.bottom, self.spec.edge_m(), chrome_frac],
            corners: [
                self.spec.screen_corner_mm.top * 0.001,
                self.spec.screen_corner_mm.bottom * 0.001,
                self.spec.case_corner_mm.top * 0.001,
                self.spec.case_corner_mm.bottom * 0.001,
            ],
            page_params: [
                cam.scroll_pt,
                page_view_h,
                self.page_height_pt,
                self.screen_brightness,
            ],
            env_params: [self.hdri_rot_rad, self.hdri_exposure, self.glare, finish_mode],
            chassis_dims,
            chassis_extra,
            trackpad_dims,
        };
        let halation = match self.theme {
            ThemeMode::Dark => 0.045,
            ThemeMode::Light => 0.0,
        };
        let dof_u = DofUniforms {
            res: [self.width as f32, self.height as f32],
            focus_dist: cam.focus_dist_m,
            f_number: cam.f_number,
            focal_len: cam.focal_len_m,
            max_blur_px: self.width as f32 * 0.024,
            frame_seed: (cam.frame_index + 1) as f32,
            halation,
        };
        let finish_u = FinishUniforms {
            res: [self.width as f32, self.height as f32],
            frame_seed: (cam.frame_index + 1) as f32,
            grain_strength: self.grain_strength,
        };

        self.queue
            .write_buffer(&self.scene_ubuf, 0, bytemuck::bytes_of(&scene_u));
        self.queue
            .write_buffer(&self.dof_ubuf, 0, bytemuck::bytes_of(&dof_u));
        self.queue
            .write_buffer(&self.finish_ubuf, 0, bytemuck::bytes_of(&finish_u));
    }

    fn encode_render_passes(&self, enc: &mut wgpu::CommandEncoder) {
        // Pass 1: Scene -> (scene_col[0], scene_depth)
        {
            let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("scene-pass"),
                color_attachments: &[
                    Some(wgpu::RenderPassColorAttachment {
                        view: &self.scene_col_mip_views[0],
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                    Some(wgpu::RenderPassColorAttachment {
                        view: &self.scene_depth_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: 3.0,
                                g: 0.0,
                                b: 0.0,
                                a: 1.0,
                            }),
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                ],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            rp.set_pipeline(&self.scene_pipeline);
            rp.set_bind_group(0, &self.scene_bg, &[]);
            rp.draw(0..3, 0..1);
        }

        // Cached mipmap chain for scene_col (zero per-frame bind-group allocations)
        for (idx, bg) in self.scene_col_mip_bgs.iter().enumerate() {
            let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("mip-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.scene_col_mip_views[idx + 1],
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
            rp.set_pipeline(&self.mip_rgba16f_pipeline);
            rp.set_bind_group(0, bg, &[]);
            rp.draw(0..3, 0..1);
        }

        // Pass 2: Adaptive Optical DoF + Dark-UI halation
        {
            let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("dof-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.dof_view,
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
            rp.set_pipeline(&self.dof_pipeline);
            rp.set_bind_group(0, &self.dof_bg, &[]);
            rp.draw(0..3, 0..1);
        }

        // Pass 3: Film Finish -> Rgba8Unorm
        {
            let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("finish-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.final_view,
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
            rp.set_pipeline(&self.finish_pipeline);
            rp.set_bind_group(0, &self.finish_bg, &[]);
            rp.draw(0..3, 0..1);
        }
    }

    /// Renders one frame on the GPU and returns packed `width * height * 4` RGBA8 bytes.
    pub fn render_rgba(&mut self, cam: &CameraState) -> Result<Vec<u8>, LensError> {
        self.write_frame_uniforms(cam);

        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("lens-frame-enc"),
            });
        self.encode_render_passes(&mut enc);

        // Copy final_tex -> staging_buf
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &self.final_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &self.staging_buf,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.padded_bytes_per_row),
                    rows_per_image: Some(self.height),
                },
            },
            wgpu::Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
        );

        let sub = self.queue.submit([enc.finish()]);
        let slice = self.staging_buf.slice(..);
        let (tx, rx) = mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = self.device.poll(wgpu::PollType::Wait {
            submission_index: sub,
            timeout: None,
        });
        rx.recv()
            .map_err(|e| LensError::Readback(e.to_string()))?
            .map_err(|e| LensError::Readback(e.to_string()))?;

        let mapped = slice
            .get_mapped_range()
            .map_err(|e| LensError::Readback(e.to_string()))?;
        let unpadded = (self.width * 4) as usize;
        let padded = self.padded_bytes_per_row as usize;
        let mut out = vec![0u8; unpadded * self.height as usize];
        for y in 0..self.height as usize {
            let src_start = y * padded;
            let dst_start = y * unpadded;
            out[dst_start..dst_start + unpadded]
                .copy_from_slice(&mapped[src_start..src_start + unpadded]);
        }
        drop(mapped);
        self.staging_buf.unmap();
        let _ = &self.scene_col_tex;
        let _ = &self.mip_rgba8_pipeline;
        let _ = &self.mip_bgl;
        let _ = &self.lin_sampler;
        Ok(out)
    }

    /// Pipelined 3-buffered GPU render outputting packed BT.709 TV-range YUV420p frames directly
    /// (`width * height * 3 / 2` contiguous bytes per frame, zero CPU color conversion or unpadding).
    pub fn render_stream_yuv420<I, F>(&mut self, cameras: I, mut on_frame: F) -> Result<(), LensError>
    where
        I: IntoIterator<Item = CameraState>,
        F: FnMut(u32, &[u8]) -> Result<(), LensError>,
    {
        let packer = self.yuv_packer.as_ref().ok_or_else(|| {
            LensError::Readback(format!(
                "YUV420p GPU packing requires width%8==0 and height%2==0 (got {}x{})",
                self.width, self.height
            ))
        })?;
        let frame_bytes = packer.frame_bytes;
        let w = self.width;
        let h = self.height;

        struct InFlight {
            slot: usize,
            frame_index: u32,
            sub: Option<wgpu::SubmissionIndex>,
            rx: mpsc::Receiver<Result<(), wgpu::BufferAsyncError>>,
        }
        let mut in_flight: VecDeque<InFlight> = VecDeque::with_capacity(RING_SLOTS);
        let mut next_slot = 0usize;

        for cam in cameras {
            if in_flight.len() == RING_SLOTS {
                let item = in_flight.pop_front().expect("ring full");
                let _ = self.device.poll(wgpu::PollType::Wait {
                    submission_index: item.sub,
                    timeout: None,
                });
                item.rx
                    .recv()
                    .map_err(|e| LensError::Readback(e.to_string()))?
                    .map_err(|e| LensError::Readback(e.to_string()))?;
                let staging = &self.yuv_packer.as_ref().unwrap().staging_ring[item.slot];
                {
                    let mapped = staging
                        .slice(..)
                        .get_mapped_range()
                        .map_err(|e| LensError::Readback(e.to_string()))?;
                    on_frame(item.frame_index, &mapped)?;
                }
                staging.unmap();
            }

            let slot = next_slot;
            next_slot = (next_slot + 1) % RING_SLOTS;

            self.write_frame_uniforms(&cam);
            let mut enc = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("lens-yuv-enc"),
                });
            self.encode_render_passes(&mut enc);

            let pkr = self.yuv_packer.as_ref().unwrap();
            {
                let mut cp = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("pack-yuv420-pass"),
                    timestamp_writes: None,
                });
                cp.set_bind_group(0, &pkr.pack_bg, &[]);
                cp.set_pipeline(&pkr.pack_y_pipeline);
                cp.dispatch_workgroups((w / 4).div_ceil(16), h.div_ceil(16), 1);
                cp.set_pipeline(&pkr.pack_uv_pipeline);
                cp.dispatch_workgroups((w / 8).div_ceil(16), (h / 2).div_ceil(16), 1);
            }
            enc.copy_buffer_to_buffer(&pkr.gpu_buf, 0, &pkr.staging_ring[slot], 0, frame_bytes);

            let sub = self.queue.submit([enc.finish()]);
            let (tx, rx) = mpsc::channel();
            pkr.staging_ring[slot]
                .slice(..)
                .map_async(wgpu::MapMode::Read, move |res| {
                    let _ = tx.send(res);
                });
            in_flight.push_back(InFlight {
                slot,
                frame_index: cam.frame_index,
                sub,
                rx,
            });
        }

        while let Some(item) = in_flight.pop_front() {
            let _ = self.device.poll(wgpu::PollType::Wait {
                submission_index: item.sub,
                timeout: None,
            });
            item.rx
                .recv()
                .map_err(|e| LensError::Readback(e.to_string()))?
                .map_err(|e| LensError::Readback(e.to_string()))?;
            let staging = &self.yuv_packer.as_ref().unwrap().staging_ring[item.slot];
            {
                let mapped = staging
                    .slice(..)
                    .get_mapped_range()
                    .map_err(|e| LensError::Readback(e.to_string()))?;
                on_frame(item.frame_index, &mapped)?;
            }
            staging.unmap();
        }

        Ok(())
    }

    pub fn render_image(&mut self, cam: &CameraState) -> Result<RgbaImage, LensError> {
        let raw = self.render_rgba(cam)?;
        Ok(RgbaImage::from_raw(self.width, self.height, raw).expect("dimensions match"))
    }
}

/// Converts packed RGBA8 bytes into packed RGB24 and writes them to `writer` (e.g. `ffmpeg` stdin).
pub fn write_rgb24(rgba: &[u8], scratch: &mut Vec<u8>, writer: &mut impl Write) -> std::io::Result<()> {
    scratch.clear();
    scratch.reserve((rgba.len() / 4) * 3);
    for px in rgba.as_chunks::<4>().0 {
        scratch.push(px[0]);
        scratch.push(px[1]);
        scratch.push(px[2]);
    }
    writer.write_all(scratch)
}

fn build_yuv_packer(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    final_view: &wgpu::TextureView,
    w: u32,
    h: u32,
) -> YuvPacker {
    let y_bytes = (w * h) as u64;
    let uv_bytes = ((w / 2) * (h / 2)) as u64;
    let frame_bytes = y_bytes + uv_bytes * 2;
    let params = PackParams {
        width: w,
        height: h,
        u_word_offset: (y_bytes / 4) as u32,
        v_word_offset: ((y_bytes + uv_bytes) / 4) as u32,
    };
    let ubuf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("pack-yuv-ubuf"),
        size: std::mem::size_of::<PackParams>() as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&ubuf, 0, bytemuck::bytes_of(&params));

    let gpu_buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("pack-yuv-gpu"),
        size: frame_bytes,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let staging_ring = std::array::from_fn(|i| {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(if i == 0 {
                "pack-yuv-stage-0"
            } else if i == 1 {
                "pack-yuv-stage-1"
            } else {
                "pack-yuv-stage-2"
            }),
            size: frame_bytes,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        })
    });

    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("pack-yuv420-wgsl"),
        source: wgpu::ShaderSource::Wgsl(shaders::PACK_YUV420_WGSL.into()),
    });
    let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("pack-yuv-bgl"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: false },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
        ],
    });
    let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("pack-yuv-pl"),
        bind_group_layouts: &[Some(&bgl)],
        immediate_size: 0,
    });
    let pack_y_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("pack-y"),
        layout: Some(&pl),
        module: &shader,
        entry_point: Some("pack_y"),
        compilation_options: wgpu::PipelineCompilationOptions::default(),
        cache: None,
    });
    let pack_uv_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("pack-uv"),
        layout: Some(&pl),
        module: &shader,
        entry_point: Some("pack_uv"),
        compilation_options: wgpu::PipelineCompilationOptions::default(),
        cache: None,
    });
    let pack_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("pack-yuv-bg"),
        layout: &bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: ubuf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(final_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: gpu_buf.as_entire_binding(),
            },
        ],
    });

    YuvPacker {
        pack_y_pipeline,
        pack_uv_pipeline,
        pack_bg,
        gpu_buf,
        staging_ring,
        frame_bytes,
    }
}

fn synthetic_walnut_desk(width: u32, height: u32) -> RgbaImage {
    let mut img = RgbaImage::new(width, height);
    for y in 0..height {
        let v = y as f32 / height as f32;
        for x in 0..width {
            let u = x as f32 / width as f32;
            let wave = (v * 38.0 + (u * std::f32::consts::TAU).sin() * 1.4).sin() * 0.5 + 0.5;
            let fine = ((v * 180.0 + u * 12.0).sin() * 0.5 + 0.5) * 0.15;
            let tone = 0.24 + wave * 0.10 + fine;
            let r = (tone * 255.0 * 1.05).clamp(0.0, 255.0) as u8;
            let g = (tone * 255.0 * 0.78).clamp(0.0, 255.0) as u8;
            let b = (tone * 255.0 * 0.58).clamp(0.0, 255.0) as u8;
            img.put_pixel(x, y, image::Rgba([r, g, b, 255]));
        }
    }
    img
}

fn mip_count(w: u32, h: u32) -> u32 {
    (w.max(h) as f32).log2().floor() as u32 + 1
}

fn uniform_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn tex_entry(binding: u32, sample_type: wgpu::TextureSampleType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn samp_entry(binding: u32, ty: wgpu::SamplerBindingType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(ty),
        count: None,
    }
}

fn make_simple_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("fullscreen-pipeline"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

fn generate_mipmaps_with_views(
    device: &wgpu::Device,
    enc: &mut wgpu::CommandEncoder,
    pipeline: &wgpu::RenderPipeline,
    bgl: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    views: &[wgpu::TextureView],
) {
    for level in 1..views.len() {
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&views[level - 1]),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        });
        let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("mip-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &views[level],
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
        rp.set_pipeline(pipeline);
        rp.set_bind_group(0, &bg, &[]);
        rp.draw(0..3, 0..1);
    }
}

fn upload_rgba8_mipmapped(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    mip_pipeline: &wgpu::RenderPipeline,
    mip_bgl: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    img: &RgbaImage,
    label: &str,
) -> wgpu::Texture {
    let (w, h) = img.dimensions();
    let mips = mip_count(w, h);
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: mips,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        img.as_raw(),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(w * 4),
            rows_per_image: Some(h),
        },
        wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
    );
    let views: Vec<_> = (0..mips)
        .map(|l| {
            tex.create_view(&wgpu::TextureViewDescriptor {
                base_mip_level: l,
                mip_level_count: Some(1),
                ..Default::default()
            })
        })
        .collect();
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    generate_mipmaps_with_views(device, &mut enc, mip_pipeline, mip_bgl, sampler, &views);
    queue.submit([enc.finish()]);
    tex
}

fn upload_hdri_mipmapped(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    mip_pipeline: &wgpu::RenderPipeline,
    mip_bgl: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    hdri: &HdriImage,
) -> wgpu::Texture {
    let (w, h) = (hdri.width, hdri.height);
    let mips = mip_count(w, h);
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("hdri-tex"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: mips,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        bytemuck::cast_slice(&hdri.rgba16f),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(w * 8),
            rows_per_image: Some(h),
        },
        wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
    );
    let views: Vec<_> = (0..mips)
        .map(|l| {
            tex.create_view(&wgpu::TextureViewDescriptor {
                base_mip_level: l,
                mip_level_count: Some(1),
                ..Default::default()
            })
        })
        .collect();
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    generate_mipmaps_with_views(device, &mut enc, mip_pipeline, mip_bgl, sampler, &views);
    queue.submit([enc.finish()]);
    tex
}

#[cfg(test)]
mod tests {
    use super::*;
    use understudy_build_device::DeviceId;
    use understudy_build_optics::{EasingKind, HandheldSpec, ParamCurve, ShotList, ShotSpec, Timeline};

    #[test]
    fn renders_non_empty_frame_on_headless_gpu() {
        let mut page = RgbaImage::from_pixel(512, 512, image::Rgba([20, 20, 22, 255]));
        for y in 120..220 {
            for x in 100..400 {
                page.put_pixel(x, y, image::Rgba([236, 236, 234, 255]));
            }
        }
        let spec = DeviceId::MacbookPro14.spec();
        let tl = Timeline::build(ShotList {
            device: DeviceId::MacbookPro14,
            width: 320,
            height: 180,
            fps: 30,
            vfov_deg: 36.0,
            lid_tilt_deg: None,
            page_height_pt: 893.0,
            include_chrome: false,
            domain: None,
            theme: ThemeMode::Dark,
            hdri_rot_rad: 3.65,
            hdri_exposure: 0.65,
            glare: 0.09,
            screen_brightness: 0.94,
            handheld: HandheldSpec {
                enabled: false,
                ..Default::default()
            },
            page_image: None,
            hdri_path: None,
            shots: vec![ShotSpec {
                name: "test".to_string(),
                move_label: "Still".to_string(),
                duration_sec: 1.0,
                aim_u: ParamCurve::Const(0.0),
                aim_v: ParamCurve::Const(0.0),
                focus_u: ParamCurve::Const(0.0),
                focus_v: ParamCurve::Const(0.0),
                yaw_deg: ParamCurve::Const(0.0),
                pitch_deg: None,
                dist_scale: ParamCurve::Const(0.9),
                dist_in_screen_heights: None,
                f_number: ParamCurve::Const(2.8),
                scroll_pt: ParamCurve::Const(0.0),
                roll_deg: ParamCurve::Const(0.0),
                easing: EasingKind::Linear,
                rack_window: None,
                align_top: false,
                clamp_to_screen: true,
            }],
        })
        .unwrap();

        let mut engine = LensEngine::new(LensConfig {
            device: spec,
            page_image: page,
            chrome_image: None,
            desk_image: None,
            hdri: HdriImage::synthetic_studio(64, 32),
            width: 320,
            height: 180,
            page_height_pt: 893.0,
            include_chrome: false,
            render_chassis: false,
            finish: ChassisFinish::SpaceBlack,
            theme: ThemeMode::Dark,
            lid_tilt_rad: tl.lid_tilt_rad(),
            hdri_rot_rad: 3.65,
            hdri_exposure: 0.65,
            glare: 0.09,
            screen_brightness: 0.94,
            grain_strength: 0.026,
        })
        .expect("headless wgpu init");

        let img = engine.render_image(&tl.frame(0).unwrap()).expect("render");
        assert_eq!(img.dimensions(), (320, 180));
        // Center white block must render significantly brighter than dark background
        let center = img.get_pixel(160, 60)[0];
        let dark = img.get_pixel(160, 160)[0];
        assert!(center > dark + 80, "expected bright center ({center}) > dark ({dark})");
    }

    #[test]
    fn renders_full_3d_laptop_chassis_and_desk_on_headless_gpu() {
        use understudy_build_optics::{PhotoRecipe, PhotoRecipeOptions};
        let page = RgbaImage::from_pixel(256, 256, image::Rgba([28, 28, 32, 255]));
        let tl = Timeline::build(PhotoRecipe::DeskThreeQuarter.into_shot_list(PhotoRecipeOptions {
            device: DeviceId::MacbookPro14,
            width: 320,
            height: 214,
            page_height_pt: 893.0,
            domain: None,
            theme: ThemeMode::Dark,
            include_chrome: false,
            scroll_pt: 0.0,
        }))
        .unwrap();

        let mut engine = LensEngine::new(LensConfig {
            device: tl.device(),
            page_image: page,
            chrome_image: None,
            desk_image: None,
            hdri: HdriImage::synthetic_studio(64, 32),
            width: 320,
            height: 214,
            page_height_pt: 893.0,
            include_chrome: false,
            render_chassis: true,
            finish: ChassisFinish::Silver,
            theme: ThemeMode::Dark,
            lid_tilt_rad: tl.lid_tilt_rad(),
            hdri_rot_rad: 3.65,
            hdri_exposure: 0.72,
            glare: 0.09,
            screen_brightness: 0.94,
            grain_strength: 0.02,
        })
        .expect("3d chassis gpu init");

        let img = engine.render_image(&tl.frame(0).unwrap()).expect("3d render");
        assert_eq!(img.dimensions(), (320, 214));
        // Confirm non-black image rendered across laptop/desk/backdrop
        let sum: u64 = img.pixels().map(|p| p[0] as u64 + p[1] as u64 + p[2] as u64).sum();
        assert!(sum > 100_000, "expected non-trivial 3D render");
    }

    #[test]
    fn streams_bt709_yuv420p_frames_with_valid_planes() {
        let page = RgbaImage::from_pixel(256, 256, image::Rgba([140, 140, 140, 255]));
        let tl = Timeline::build(ShotList {
            device: DeviceId::MacbookPro14,
            width: 320,
            height: 180,
            fps: 30,
            vfov_deg: 36.0,
            lid_tilt_deg: None,
            page_height_pt: 893.0,
            include_chrome: false,
            domain: None,
            theme: ThemeMode::Dark,
            hdri_rot_rad: 3.65,
            hdri_exposure: 0.65,
            glare: 0.0,
            screen_brightness: 0.94,
            handheld: HandheldSpec {
                enabled: false,
                ..Default::default()
            },
            page_image: None,
            hdri_path: None,
            shots: vec![ShotSpec {
                name: "yuv".to_string(),
                move_label: "Still".to_string(),
                duration_sec: 0.2,
                aim_u: ParamCurve::Const(0.0),
                aim_v: ParamCurve::Const(0.0),
                focus_u: ParamCurve::Const(0.0),
                focus_v: ParamCurve::Const(0.0),
                yaw_deg: ParamCurve::Const(0.0),
                pitch_deg: None,
                dist_scale: ParamCurve::Const(0.9),
                dist_in_screen_heights: None,
                f_number: ParamCurve::Const(2.8),
                scroll_pt: ParamCurve::Const(0.0),
                roll_deg: ParamCurve::Const(0.0),
                easing: EasingKind::Linear,
                rack_window: None,
                align_top: false,
                clamp_to_screen: true,
            }],
        })
        .unwrap();

        let mut engine = LensEngine::new(LensConfig {
            device: tl.device(),
            page_image: page,
            chrome_image: None,
            desk_image: None,
            hdri: HdriImage::synthetic_studio(64, 32),
            width: 320,
            height: 180,
            page_height_pt: 893.0,
            include_chrome: false,
            render_chassis: false,
            finish: ChassisFinish::SpaceBlack,
            theme: ThemeMode::Dark,
            lid_tilt_rad: tl.lid_tilt_rad(),
            hdri_rot_rad: 3.65,
            hdri_exposure: 0.65,
            glare: 0.0,
            screen_brightness: 0.94,
            grain_strength: 0.0,
        })
        .expect("gpu init");

        assert!(engine.can_pack_yuv420());
        let expected_len = 320 * 180 * 3 / 2;
        let cams: Vec<_> = (0..tl.total_frames()).map(|i| tl.frame(i).unwrap()).collect();
        let mut count = 0u32;
        engine
            .render_stream_yuv420(cams, |idx, bytes| {
                assert_eq!(idx, count);
                assert_eq!(bytes.len(), expected_len);
                let y_mid = bytes[90 * 320 + 160];
                let u_mid = bytes[320 * 180 + 45 * 160 + 80];
                let v_mid = bytes[320 * 180 + 160 * 90 + 45 * 160 + 80];
                assert!((16..=235).contains(&y_mid), "Y out of TV range: {y_mid}");
                assert!((118..=138).contains(&u_mid), "neutral grey U drifted: {u_mid}");
                assert!((118..=138).contains(&v_mid), "neutral grey V drifted: {v_mid}");
                count += 1;
                Ok(())
            })
            .expect("yuv stream");
        assert_eq!(count, tl.total_frames());
    }
}
