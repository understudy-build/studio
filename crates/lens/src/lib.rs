//! Headless `wgpu` optical renderer for photographing and filming software on real screens and 3D
//! stages.

pub mod hdri;
mod pipe;
mod post;
mod shader_pass;
mod shaders;
mod stage;

use std::io::Write;

use bytemuck::{Pod, Zeroable};
use image::RgbaImage;
use thiserror::Error;
use understudy_build_device::{ChassisFinish, Cutout, DeviceSpec, FormFactor};
use understudy_build_optics::{CameraState, ThemeMode};

pub use hdri::{HdriError, HdriImage};

use post::{ExternalOverlay, FrameInfo, PostChain};

pub use pipe::{PipeConfig, PipeEngine, PipeFormat, PipeFrameUpdater};
pub use post::{Finish, Tone};
pub use stage::{StageEngine, StageImageUpdater};

#[derive(Debug, Error)]
pub enum LensError {
    #[error("no suitable GPU adapter found for headless wgpu rendering")]
    NoAdapter,
    #[error("failed to create wgpu device: {0}")]
    DeviceRequest(String),
    #[error("GPU readback failed: {0}")]
    Readback(String),
    #[error("texture update failed: {0}")]
    TextureUpdate(String),
    #[error("custom shader error: {0}")]
    Shader(String),
    #[error("HDRI error: {0}")]
    Hdri(#[from] HdriError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum YuvFormat {
    /// Planar BT.709 TV-range YUV420p (`Y`, then `U`, then `V`).
    Planar420,
    /// Semi-planar BT.709 TV-range NV12 (`Y`, then interleaved `UV`), native to VideoToolbox.
    Nv12,
}

impl YuvFormat {
    #[must_use]
    pub const fn ffmpeg_pix_fmt(self) -> &'static str {
        match self {
            Self::Planar420 => "yuv420p",
            Self::Nv12 => "nv12",
        }
    }
}

/// Reusable headless wgpu device + queue so callers can initialize GPU context in parallel with
/// CPU asset decoding.
#[derive(Debug, Clone)]
pub struct GpuContext {
    device: wgpu::Device,
    queue: wgpu::Queue,
}

impl GpuContext {
    /// Requests a headless `wgpu` adapter and logical device synchronously.
    ///
    /// # Errors
    ///
    /// Returns [`LensError::NoAdapter`] if no GPU adapter is available or
    /// [`LensError::DeviceRequest`] if device creation fails.
    pub fn new() -> Result<Self, LensError> {
        pollster::block_on(Self::new_async())
    }

    async fn new_async() -> Result<Self, LensError> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: None,
                force_fallback_adapter: false,
                apply_limit_buckets: false,
            })
            .await
            .map_err(|err| LensError::DeviceRequest(err.to_string()))?;

        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("understudy-lens-device"),
                required_features: wgpu::Features::empty(),
                required_limits: adapter.limits(),
                ..Default::default()
            })
            .await
            .map_err(|e| LensError::DeviceRequest(e.to_string()))?;

        Ok(Self { device, queue })
    }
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
    env_rot_cs: [f32; 4],
    dof_params: [f32; 4],
    chassis_dims: [f32; 4],
    chassis_extra: [f32; 4],
    trackpad_dims: [f32; 4],
    cutout_params: [f32; 4],
    cutout_extra: [f32; 4],
    fx_cursor: [f32; 4],
    fx_ripple: [f32; 4],
    fx_spotlight: [f32; 4],
    fx_spot_params: [f32; 4],
    comp_pos: [f32; 4],
    comp_rot: [f32; 4],
    comp_screen: [f32; 4],
    comp_bezel: [f32; 4],
    comp_corners: [f32; 4],
    comp_cutout: [f32; 4],
    comp_cutout2: [f32; 4],
}

/// Secondary 3D hardware device placed beside the primary device for multi-device framing.
#[derive(Debug, Clone)]
pub struct CompanionConfig {
    pub device: DeviceSpec,
    pub page_image: RgbaImage,
    /// Optional `[x, y, z]` world-space center offset in metres; `None` auto-places beside the
    /// primary device on the desk plane.
    pub offset_m: Option<[f32; 3]>,
    pub yaw_rad: f32,
    pub tilt_rad: f32,
}

#[derive(Debug, Clone, Copy)]
struct CompanionGpuParams {
    pos: [f32; 4],
    rot: [f32; 4],
    screen: [f32; 4],
    bezel: [f32; 4],
    corners: [f32; 4],
    cutout: [f32; 4],
    cutout2: [f32; 4],
}

impl Default for CompanionGpuParams {
    fn default() -> Self {
        Self {
            pos: [0.0; 4],
            rot: [1.0, 0.0, 1.0, 0.0],
            screen: [0.0; 4],
            bezel: [0.0; 4],
            corners: [0.0; 4],
            cutout: [0.0; 4],
            cutout2: [0.0; 4],
        }
    }
}

#[derive(Debug)]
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

/// Mutable handle passed to per-frame streaming callbacks so callers can push live video or
/// frame-sequence pixels onto [`LensEngine`]'s screen texture and optional sRGB overlay between
/// GPU submissions.
#[derive(Debug)]
pub struct PageUpdater<'a> {
    device: &'a wgpu::Device,
    queue: &'a wgpu::Queue,
    page_tex: &'a mut MipTexture,
    overlay: &'a mut Option<ExternalOverlay>,
}

impl PageUpdater<'_> {
    #[must_use]
    pub const fn dimensions(&self) -> (u32, u32) {
        self.page_tex.dimensions()
    }

    /// Uploads packed RGBA8 pixels (`width * height * 4` bytes) to the screen texture's mip 0.
    ///
    /// # Errors
    ///
    /// Returns [`LensError::TextureUpdate`] if `rgba.len()` does not match `width * height * 4`.
    pub fn update_rgba(&mut self, rgba: &[u8]) -> Result<(), LensError> {
        self.page_tex.write_rgba(self.queue, rgba)
    }

    /// Uploads an `RgbaImage` to the screen texture, resizing cleanly if dimensions differ.
    ///
    /// # Errors
    ///
    /// Returns [`LensError::TextureUpdate`] if the upload fails.
    pub fn update_image(&mut self, img: &RgbaImage) -> Result<(), LensError> {
        self.page_tex.write_image(self.queue, img)
    }

    /// Uploads a straight-alpha sRGB RGBA8 overlay frame to be composited over the finished
    /// picture. Requires [`LensEngine::enable_overlay`] to have been called first.
    ///
    /// # Errors
    ///
    /// Returns [`LensError::TextureUpdate`] if the overlay was not enabled or buffer size mismatches.
    pub fn update_overlay_rgba(&mut self, rgba: &[u8], dims: (u32, u32)) -> Result<(), LensError> {
        let ext = self.overlay.as_mut().ok_or_else(|| {
            LensError::TextureUpdate(
                "overlay is not enabled; call LensEngine::enable_overlay() first".to_owned(),
            )
        })?;
        ext.write_rgba(self.device, self.queue, rgba, dims)
    }
}

#[derive(Debug)]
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
    lid_tilt_rad: f32,
    hdri_rot_cos: f32,
    hdri_rot_sin: f32,
    lid_tilt_cos: f32,
    lid_tilt_sin: f32,
    hdri_lod_bias: f32,
    hdri_exposure: f32,
    glare: f32,
    screen_brightness: f32,

    mip_gen: MipGenerator,
    page_tex: MipTexture,
    chrome_tex: MipTexture,
    hdri_view: wgpu::TextureView,
    desk_tex: MipTexture,
    comp_page_tex: MipTexture,
    comp_params: CompanionGpuParams,
    aniso_sampler: wgpu::Sampler,
    hdri_sampler: wgpu::Sampler,
    desk_sampler: wgpu::Sampler,
    overlay: Option<ExternalOverlay>,
    scene_pipeline: wgpu::RenderPipeline,
    scene_bgl: wgpu::BindGroupLayout,
    scene_ubuf: wgpu::Buffer,
    scene_bg: wgpu::BindGroup,
    post: PostChain,
}

impl LensEngine {
    /// Creates a new headless GPU context and initializes the optical rendering pipeline.
    ///
    /// # Errors
    ///
    /// Returns [`LensError`] if GPU initialization fails.
    pub fn new(config: LensConfig) -> Result<Self, LensError> {
        let gpu = GpuContext::new()?;
        Self::new_with_gpu(gpu, config)
    }

    /// Initializes the optical rendering pipeline using an existing [`GpuContext`].
    ///
    /// # Errors
    ///
    /// Returns [`LensError`] if pipeline or resource initialization fails.
    #[expect(
        clippy::too_many_lines,
        reason = "sequential GPU sampler, texture upload, bind-group, and pipeline initialization"
    )]
    pub fn new_with_gpu(gpu: GpuContext, config: LensConfig) -> Result<Self, LensError> {
        let GpuContext { device, queue } = gpu;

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
            anisotropy_clamp: 8,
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
            anisotropy_clamp: 8,
            ..Default::default()
        });

        // Mipmap generator shared for initial static uploads and per-frame dynamic screen updates
        let mip_gen = MipGenerator::new(&device, wgpu::TextureFormat::Rgba8Unorm, "lens-mip");
        let mip_rgba16f_pipeline = make_simple_pipeline(
            &device,
            &mip_gen.pipeline_layout(&device),
            &MipGenerator::shader(&device),
            wgpu::TextureFormat::Rgba16Float,
        );

        let mut init_enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("static-tex-init"),
        });

        let page_tex = mip_gen.upload_rgba8(
            &device,
            &queue,
            &mut init_enc,
            &config.page_image,
            "page-tex",
            wgpu::TextureFormat::Rgba8Unorm,
        );
        let chrome_img = config
            .chrome_image
            .unwrap_or_else(|| RgbaImage::from_pixel(2, 2, image::Rgba([20, 20, 22, 255])));
        let chrome_tex = mip_gen.upload_rgba8(
            &device,
            &queue,
            &mut init_enc,
            &chrome_img,
            "chrome-tex",
            wgpu::TextureFormat::Rgba8Unorm,
        );
        let hdri_lod_bias = config.hdri.lod_bias;
        let hdri_tex = upload_hdri_mipmapped(
            &device,
            &queue,
            &mut init_enc,
            &mip_rgba16f_pipeline,
            &mip_gen.bgl,
            &mip_gen.sampler,
            &config.hdri,
        );
        let desk_fallback;
        let desk_img = match &config.desk_image {
            Some(img) => img,
            None if config.render_chassis => {
                desk_fallback = synthetic_walnut_desk(256, 256);
                &desk_fallback
            }
            None => {
                desk_fallback = RgbaImage::from_pixel(2, 2, image::Rgba([40, 32, 26, 255]));
                &desk_fallback
            }
        };
        let desk_tex = mip_gen.upload_rgba8(
            &device,
            &queue,
            &mut init_enc,
            desk_img,
            "desk-tex",
            wgpu::TextureFormat::Rgba8Unorm,
        );
        let comp_dummy = RgbaImage::from_pixel(2, 2, image::Rgba([20, 20, 24, 255]));
        let comp_page_tex = mip_gen.upload_rgba8(
            &device,
            &queue,
            &mut init_enc,
            &comp_dummy,
            "comp-page-tex",
            wgpu::TextureFormat::Rgba8Unorm,
        );
        queue.submit([init_enc.finish()]);

        let w = config.width.max(32);
        let h = config.height.max(32);
        let halation = match config.theme {
            ThemeMode::Dark => 0.045,
            ThemeMode::Light => 0.0,
        };
        let post = PostChain::new(
            &device,
            &lin_sampler,
            w,
            h,
            Finish {
                grain_strength: config.grain_strength,
                halation,
                vignette: 0.18,
                tone: Tone::Film,
            },
            None,
        );

        // Uniform buffers
        let scene_ubuf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("scene-ubuf"),
            size: size_of::<SceneUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // Pass 1: Scene -> scene_col[0] (linear RGB + signed CoC in .a)
        let scene_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("scene-wgsl"),
            source: wgpu::ShaderSource::Wgsl(shaders::SCENE_WGSL.into()),
        });
        let scene_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("scene-bgl"),
            entries: &[
                uniform_entry(0, wgpu::ShaderStages::FRAGMENT),
                tex_entry(1, wgpu::ShaderStages::FRAGMENT, true),
                tex_entry(2, wgpu::ShaderStages::FRAGMENT, true),
                tex_entry(3, wgpu::ShaderStages::FRAGMENT, true),
                tex_entry(4, wgpu::ShaderStages::FRAGMENT, true),
                samp_entry(5, wgpu::ShaderStages::FRAGMENT),
                samp_entry(6, wgpu::ShaderStages::FRAGMENT),
                samp_entry(7, wgpu::ShaderStages::FRAGMENT),
                tex_entry(8, wgpu::ShaderStages::FRAGMENT, true),
            ],
        });
        let scene_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("scene-pl"),
            bind_group_layouts: &[Some(&scene_bgl)],
            immediate_size: 0,
        });
        let scene_pipeline = make_simple_pipeline(
            &device,
            &scene_pl,
            &scene_shader,
            wgpu::TextureFormat::Rgba16Float,
        );

        let hdri_view = hdri_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let scene_bg = build_scene_bind_group(
            &device,
            &scene_bgl,
            &scene_ubuf,
            page_tex.view(),
            chrome_tex.view(),
            &hdri_view,
            desk_tex.view(),
            comp_page_tex.view(),
            &aniso_sampler,
            &hdri_sampler,
            &desk_sampler,
        );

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
            lid_tilt_rad: config.lid_tilt_rad,
            hdri_rot_cos: config.hdri_rot_rad.cos(),
            hdri_rot_sin: config.hdri_rot_rad.sin(),
            lid_tilt_cos: config.lid_tilt_rad.cos(),
            lid_tilt_sin: config.lid_tilt_rad.sin(),
            hdri_lod_bias,
            hdri_exposure: config.hdri_exposure,
            glare: config.glare,
            screen_brightness: config.screen_brightness,
            mip_gen,
            page_tex,
            chrome_tex,
            hdri_view,
            desk_tex,
            comp_page_tex,
            comp_params: CompanionGpuParams::default(),
            aniso_sampler,
            hdri_sampler,
            desk_sampler,
            overlay: None,
            scene_pipeline,
            scene_bgl,
            scene_ubuf,
            scene_bg,
            post,
        })
    }

    #[must_use]
    pub const fn dimensions(&self) -> (u32, u32) {
        self.post.dimensions()
    }

    #[must_use]
    pub const fn page_dimensions(&self) -> (u32, u32) {
        self.page_tex.dimensions()
    }

    #[must_use]
    pub const fn can_pack_yuv(&self) -> bool {
        self.post.can_pack_yuv()
    }

    /// Uploads new RGBA8 screen pixels (`page_w * page_h * 4` bytes) in place and queues GPU
    /// mipmap regeneration for the next frame.
    ///
    /// # Errors
    ///
    /// Returns [`LensError::TextureUpdate`] if `rgba.len()` does not match the screen texture size.
    pub fn update_page_rgba(&mut self, rgba: &[u8]) -> Result<(), LensError> {
        self.page_tex.write_rgba(&self.queue, rgba)
    }

    /// Uploads a new screen image in place, resizing if its dimensions differ from the screen
    /// texture, and queues GPU mipmap regeneration for the next frame.
    ///
    /// # Errors
    ///
    /// Returns [`LensError::TextureUpdate`] if the upload fails.
    pub fn update_page_image(&mut self, img: &RgbaImage) -> Result<(), LensError> {
        self.page_tex.write_image(&self.queue, img)
    }

    fn write_scene_uniforms(&self, cam: &CameraState) -> FrameInfo {
        let cfg = SceneUniformParams {
            spec: self.spec,
            width: self.width,
            height: self.height,
            page_height_pt: self.page_height_pt,
            include_chrome: self.include_chrome,
            render_chassis: self.render_chassis,
            finish: self.finish,
            lid_tilt_rad: self.lid_tilt_rad,
            hdri_rot_cos: self.hdri_rot_cos,
            hdri_rot_sin: self.hdri_rot_sin,
            lid_tilt_cos: self.lid_tilt_cos,
            lid_tilt_sin: self.lid_tilt_sin,
            hdri_lod_bias: self.hdri_lod_bias,
            hdri_exposure: self.hdri_exposure,
            glare: self.glare,
            screen_brightness: self.screen_brightness,
            comp: self.comp_params,
        };
        write_scene_uniforms_to(&cfg, &self.queue, &self.scene_ubuf, cam)
    }

    /// Attaches a secondary 3D hardware device (e.g. an iPhone beside a MacBook Pro or Studio
    /// Display) sharing the same optical camera, DoF plane, HDRI reflections, and desk surface.
    pub fn set_companion(&mut self, companion: &CompanionConfig) {
        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("comp-tex-init"),
            });
        self.comp_page_tex = self.mip_gen.upload_rgba8(
            &self.device,
            &self.queue,
            &mut enc,
            &companion.page_image,
            "comp-page-tex",
            wgpu::TextureFormat::Rgba8Unorm,
        );
        self.queue.submit([enc.finish()]);
        self.comp_params = compute_companion_params(&self.spec, self.lid_tilt_rad, companion);
        self.scene_bg = build_scene_bind_group(
            &self.device,
            &self.scene_bgl,
            &self.scene_ubuf,
            self.page_tex.view(),
            self.chrome_tex.view(),
            &self.hdri_view,
            self.desk_tex.view(),
            self.comp_page_tex.view(),
            &self.aniso_sampler,
            &self.hdri_sampler,
            &self.desk_sampler,
        );
    }

    /// Enables a post-finish straight-alpha sRGB overlay layer (e.g. transparent Chrome HUD)
    /// composited after film tone, vignette, and grain.
    pub fn enable_overlay(&mut self) {
        if self.overlay.is_none() {
            let ext = ExternalOverlay::new(&self.device, self.post.dimensions());
            self.post.set_overlay_view(&self.device, ext.view());
            self.overlay = Some(ext);
        }
    }

    /// Uploads a straight-alpha sRGB RGBA8 overlay frame to be composited after film finish,
    /// enabling the overlay layer automatically if not yet active.
    ///
    /// # Errors
    ///
    /// Returns [`LensError::TextureUpdate`] if `rgba.len()` does not match `dims.0 * dims.1 * 4`.
    pub fn update_overlay_rgba(&mut self, rgba: &[u8], dims: (u32, u32)) -> Result<(), LensError> {
        self.enable_overlay();
        if let Some(ext) = &mut self.overlay {
            ext.write_rgba(&self.device, &self.queue, rgba, dims)?;
        }
        Ok(())
    }

    /// Uploads an `RgbaImage` as the post-finish sRGB overlay frame.
    ///
    /// # Errors
    ///
    /// Returns [`LensError::TextureUpdate`] if dimensions are zero.
    pub fn update_overlay_image(&mut self, img: &RgbaImage) -> Result<(), LensError> {
        self.update_overlay_rgba(img.as_raw(), img.dimensions())
    }

    /// Renders one frame on the GPU and returns packed `width * height * 4` RGBA8 bytes.
    ///
    /// # Errors
    ///
    /// Returns [`LensError::Readback`] if GPU staging buffer readback fails.
    pub fn render_rgba(&mut self, cam: &CameraState) -> Result<Vec<u8>, LensError> {
        let frame = self.write_scene_uniforms(cam);
        let device = &self.device;
        let queue = &self.queue;
        let mip_gen = &self.mip_gen;
        let page_tex = &mut self.page_tex;
        let overlay = &mut self.overlay;
        let scene_pipeline = &self.scene_pipeline;
        let scene_bg = &self.scene_bg;
        self.post.render_rgba(device, queue, frame, |enc, target| {
            page_tex.regenerate_if_dirty(device, enc, mip_gen);
            if let Some(ext) = overlay.as_mut() {
                ext.encode_if_dirty(enc);
            }
            encode_scene_pass(scene_pipeline, scene_bg, enc, target);
        })
    }

    /// Pipelined 4-buffered GPU render outputting fused BT.709 TV-range YUV420p or NV12 frames
    /// directly (`width * height * 3 / 2` contiguous bytes per frame, zero `final_tex` roundtrip).
    ///
    /// # Errors
    ///
    /// Returns [`LensError`] if dimensions are incompatible with GPU YUV packing, readback fails,
    /// or `on_frame` returns an error.
    pub fn render_stream_yuv<I, F>(
        &mut self,
        cameras: I,
        format: YuvFormat,
        on_frame: F,
    ) -> Result<(), LensError>
    where
        I: IntoIterator<Item = CameraState>,
        F: FnMut(u32, &[u8]) -> Result<(), LensError>,
    {
        self.render_stream_yuv_with(cameras, format, |_updater, cam| Ok(cam.clone()), on_frame)
    }

    /// Pipelined 4-buffered GPU render allowing callers to update the live screen texture (for
    /// example from a video clip or frame sequence) right before each frame is encoded.
    ///
    /// # Errors
    ///
    /// Returns [`LensError`] if dimensions are incompatible with GPU YUV packing, `prepare` or
    /// `on_frame` returns an error, or readback fails.
    pub fn render_stream_yuv_with<T, I, P, F>(
        &mut self,
        items: I,
        format: YuvFormat,
        mut prepare: P,
        on_frame: F,
    ) -> Result<(), LensError>
    where
        I: IntoIterator<Item = T>,
        P: FnMut(&mut PageUpdater<'_>, &T) -> Result<CameraState, LensError>,
        F: FnMut(u32, &[u8]) -> Result<(), LensError>,
    {
        let device = &self.device;
        let queue = &self.queue;
        let mip_gen = &self.mip_gen;
        let page_tex = &mut self.page_tex;
        let overlay = &mut self.overlay;
        let scene_pipeline = &self.scene_pipeline;
        let scene_bg = &self.scene_bg;
        let scene_ubuf = &self.scene_ubuf;
        let spec = self.spec;
        let dims = (self.width, self.height);
        let cfg = SceneUniformParams {
            spec,
            width: dims.0,
            height: dims.1,
            page_height_pt: self.page_height_pt,
            include_chrome: self.include_chrome,
            render_chassis: self.render_chassis,
            finish: self.finish,
            lid_tilt_rad: self.lid_tilt_rad,
            hdri_rot_cos: self.hdri_rot_cos,
            hdri_rot_sin: self.hdri_rot_sin,
            lid_tilt_cos: self.lid_tilt_cos,
            lid_tilt_sin: self.lid_tilt_sin,
            hdri_lod_bias: self.hdri_lod_bias,
            hdri_exposure: self.hdri_exposure,
            glare: self.glare,
            screen_brightness: self.screen_brightness,
            comp: self.comp_params,
        };
        self.post.render_stream_yuv(
            device,
            queue,
            items,
            format,
            |item, enc, target| {
                let cam = {
                    let mut updater = PageUpdater {
                        device,
                        queue,
                        page_tex,
                        overlay,
                    };
                    prepare(&mut updater, item)?
                };
                page_tex.regenerate_if_dirty(device, enc, mip_gen);
                if let Some(ext) = overlay.as_mut() {
                    ext.encode_if_dirty(enc);
                }
                let frame = write_scene_uniforms_to(&cfg, queue, scene_ubuf, &cam);
                encode_scene_pass(scene_pipeline, scene_bg, enc, target);
                Ok(frame)
            },
            on_frame,
        )
    }

    /// Renders one frame on the GPU and returns it as an `RgbaImage`.
    ///
    /// # Errors
    ///
    /// Returns [`LensError::Readback`] if GPU readback fails or buffer dimensions do not match.
    pub fn render_image(&mut self, cam: &CameraState) -> Result<RgbaImage, LensError> {
        let raw = self.render_rgba(cam)?;
        RgbaImage::from_raw(self.width, self.height, raw)
            .ok_or_else(|| LensError::Readback("rendered RGBA buffer size mismatch".to_owned()))
    }
}

/// Converts packed RGBA8 bytes into packed RGB24 and writes them to `writer` (e.g. `ffmpeg` stdin).
///
/// # Errors
///
/// Returns any I/O error raised while writing to `writer`.
pub fn write_rgb24<W: Write>(
    rgba: &[u8],
    scratch: &mut Vec<u8>,
    writer: &mut W,
) -> std::io::Result<()> {
    scratch.clear();
    scratch.reserve((rgba.len() / 4) * 3);
    for px in rgba.as_chunks::<4>().0 {
        scratch.push(px[0]);
        scratch.push(px[1]);
        scratch.push(px[2]);
    }
    writer.write_all(scratch)
}

fn synthetic_walnut_desk(width: u32, height: u32) -> RgbaImage {
    let mut img = RgbaImage::new(width, height);
    for y in 0..height {
        let coord_v = y as f32 / height as f32;
        for x in 0..width {
            let coord_u = x as f32 / width as f32;
            let wave =
                (coord_v * 38.0 + (coord_u * std::f32::consts::TAU).sin() * 1.4).sin() * 0.5 + 0.5;
            let fine = ((coord_v * 180.0 + coord_u * 12.0).sin() * 0.5 + 0.5) * 0.15;
            let tone = 0.24 + wave * 0.10 + fine;
            let red = (tone * 255.0 * 1.05).clamp(0.0, 255.0) as u8;
            let green = (tone * 255.0 * 0.78).clamp(0.0, 255.0) as u8;
            let blue = (tone * 255.0 * 0.58).clamp(0.0, 255.0) as u8;
            img.put_pixel(x, y, image::Rgba([red, green, blue, 255]));
        }
    }
    img
}

pub(crate) fn mip_count(w: u32, h: u32) -> u32 {
    (w.max(h) as f32).log2().floor() as u32 + 1
}

pub(crate) const fn uniform_entry(
    binding: u32,
    visibility: wgpu::ShaderStages,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

pub(crate) const fn tex_entry(
    binding: u32,
    visibility: wgpu::ShaderStages,
    filterable: bool,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

pub(crate) const fn storage_tex_entry(
    binding: u32,
    format: wgpu::TextureFormat,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::StorageTexture {
            access: wgpu::StorageTextureAccess::WriteOnly,
            format,
            view_dimension: wgpu::TextureViewDimension::D2,
        },
        count: None,
    }
}

pub(crate) const fn samp_entry(
    binding: u32,
    visibility: wgpu::ShaderStages,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}

pub(crate) fn make_simple_pipeline(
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

#[derive(Clone, Copy)]
struct SceneUniformParams {
    spec: DeviceSpec,
    width: u32,
    height: u32,
    page_height_pt: f32,
    include_chrome: bool,
    render_chassis: bool,
    finish: ChassisFinish,
    lid_tilt_rad: f32,
    hdri_rot_cos: f32,
    hdri_rot_sin: f32,
    lid_tilt_cos: f32,
    lid_tilt_sin: f32,
    hdri_lod_bias: f32,
    hdri_exposure: f32,
    glare: f32,
    screen_brightness: f32,
    comp: CompanionGpuParams,
}

const fn encode_cutout(cutout: Cutout) -> ([f32; 4], f32) {
    match cutout {
        Cutout::None | Cutout::BezelCamera { .. } => ([0.0; 4], 0.0),
        Cutout::Notch {
            width_mm,
            height_mm,
            bottom_radius_mm,
            camera_diameter_mm,
        } => (
            [
                1.0,
                width_mm * 0.001,
                height_mm * 0.001,
                bottom_radius_mm * 0.001,
            ],
            camera_diameter_mm * 0.001,
        ),
        Cutout::DynamicIsland {
            center_x_mm,
            center_y_mm,
            width_mm,
            height_mm,
        } => (
            [
                2.0,
                width_mm * 0.001,
                height_mm * 0.001,
                center_x_mm * 0.001,
            ],
            center_y_mm * 0.001,
        ),
        Cutout::Capsule {
            width_mm,
            height_mm,
            top_inset_mm,
        } => (
            [
                3.0,
                width_mm * 0.001,
                height_mm * 0.001,
                top_inset_mm * 0.001,
            ],
            0.0,
        ),
        Cutout::CameraHole {
            center_x_mm,
            center_y_mm,
            diameter_mm,
        } => (
            [4.0, diameter_mm * 0.001, 0.0, center_x_mm * 0.001],
            center_y_mm * 0.001,
        ),
    }
}

const fn shell_kind_code(ff: FormFactor) -> f32 {
    match ff {
        FormFactor::Laptop => 0.0,
        FormFactor::Display => 1.0,
        FormFactor::Phone => 2.0,
        FormFactor::Tablet => 3.0,
        FormFactor::Foldable => 4.0,
    }
}

fn compute_companion_params(
    primary: &DeviceSpec,
    primary_tilt_rad: f32,
    comp: &CompanionConfig,
) -> CompanionGpuParams {
    let cs = comp.device.screen_m();
    let cc = comp.device.case_m();
    let cb = comp.device.bezel_m();
    let body_thick_m = comp.device.body_thickness_mm() * 0.001;
    let (cutout, cy) = encode_cutout(comp.device.cutout);

    let offset = comp.offset_m.unwrap_or_else(|| {
        let primary_case = primary.case_m();
        let primary_screen = primary.screen_m();
        let primary_bezel = primary.bezel_m();
        let ct = primary_tilt_rad.cos();
        let ly_hinge = -(primary_screen.height * 0.5 + primary_bezel.bottom + primary.edge_m());
        let hinge_y = ly_hinge * ct;
        let y_desk = match primary.form_factor {
            FormFactor::Laptop => {
                let base_t = primary
                    .laptop_chassis_mm
                    .map_or(0.011, |c| c.base_thickness_mm * 0.001);
                hinge_y - 0.0005 - base_t - 0.0018
            }
            FormFactor::Display => hinge_y - 0.088,
            FormFactor::Phone | FormFactor::Tablet | FormFactor::Foldable => hinge_y - 0.002,
        };
        let x = primary_case.width * 0.5 + cc.width * 0.5 + 0.032;
        let y = y_desk + cc.height * 0.5 * comp.tilt_rad.cos() + 0.002;
        let z = match primary.form_factor {
            FormFactor::Laptop => 0.08,
            FormFactor::Display => 0.05,
            FormFactor::Phone | FormFactor::Tablet | FormFactor::Foldable => 0.02,
        };
        [x, y, z]
    });

    CompanionGpuParams {
        pos: [offset[0], offset[1], offset[2], 1.0],
        rot: [
            comp.yaw_rad.cos(),
            comp.yaw_rad.sin(),
            comp.tilt_rad.cos(),
            comp.tilt_rad.sin(),
        ],
        screen: [cs.width, cs.height, cc.width, cc.height],
        bezel: [cb.top, cb.bottom, comp.device.edge_m(), body_thick_m],
        corners: [
            comp.device.screen_corner_mm.top * 0.001,
            comp.device.screen_corner_mm.bottom * 0.001,
            comp.device.case_corner_mm.top * 0.001,
            comp.device.case_corner_mm.bottom * 0.001,
        ],
        cutout,
        cutout2: [cy, shell_kind_code(comp.device.form_factor), 0.0, 0.0],
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "constructs the 9-binding scene bind group for LensEngine"
)]
fn build_scene_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    ubuf: &wgpu::Buffer,
    page: &wgpu::TextureView,
    chrome: &wgpu::TextureView,
    hdri: &wgpu::TextureView,
    desk: &wgpu::TextureView,
    comp_page: &wgpu::TextureView,
    aniso_sampler: &wgpu::Sampler,
    hdri_sampler: &wgpu::Sampler,
    desk_sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("scene-bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: ubuf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(page),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(chrome),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(hdri),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(desk),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::Sampler(aniso_sampler),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: wgpu::BindingResource::Sampler(hdri_sampler),
            },
            wgpu::BindGroupEntry {
                binding: 7,
                resource: wgpu::BindingResource::Sampler(desk_sampler),
            },
            wgpu::BindGroupEntry {
                binding: 8,
                resource: wgpu::BindingResource::TextureView(comp_page),
            },
        ],
    })
}

#[expect(
    clippy::too_many_lines,
    reason = "packs camera, device shell, cutout, screen FX, and companion uniforms into SceneUniforms"
)]
fn write_scene_uniforms_to(
    cfg: &SceneUniformParams,
    queue: &wgpu::Queue,
    scene_ubuf: &wgpu::Buffer,
    cam: &CameraState,
) -> FrameInfo {
    let screen = cfg.spec.screen_m();
    let lid = cfg.spec.case_m();
    let bezel = cfg.spec.bezel_m();
    let page_view_h = cfg.spec.page_viewport_pt(cfg.include_chrome).height;
    let chrome_frac = cfg.spec.chrome_fraction(cfg.include_chrome);

    let finish_mode = match cfg.finish {
        ChassisFinish::SpaceBlack => 0.0,
        ChassisFinish::Silver => 1.0,
    };
    let (chassis_dims, chassis_extra, trackpad_dims) = match cfg.spec.laptop_chassis_mm {
        Some(c) if cfg.render_chassis => (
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
        _ => (
            [0.0; 4],
            [0.0; 4],
            [0.0, 0.0, 0.0, if cfg.render_chassis { 1.0 } else { 0.0 }],
        ),
    };

    let s1 = cam.focus_dist_m.max(cam.focal_len_m + 0.015);
    let coc_scale = (cam.focal_len_m * cam.focal_len_m) / (cam.f_number * (s1 - cam.focal_len_m))
        * (cfg.height as f32 / 0.024);
    let max_blur_px = cfg.width as f32 * 0.024;

    let (cutout_params, cutout_cy) = encode_cutout(cfg.spec.cutout);
    let fx = cam.screen_fx;
    let scene_u = SceneUniforms {
        cam_pos: [
            cam.cam_pos[0],
            cam.cam_pos[1],
            cam.cam_pos[2],
            cam.tan_half_vfov,
        ],
        cam_right: [
            cam.cam_right[0],
            cam.cam_right[1],
            cam.cam_right[2],
            cfg.width as f32,
        ],
        cam_up: [
            cam.cam_up[0],
            cam.cam_up[1],
            cam.cam_up[2],
            cfg.height as f32,
        ],
        cam_fwd: [
            cam.cam_fwd[0],
            cam.cam_fwd[1],
            cam.cam_fwd[2],
            cfg.lid_tilt_rad,
        ],
        screen_dims: [screen.width, screen.height, lid.width, lid.height],
        bezel_dims: [bezel.top, bezel.bottom, cfg.spec.edge_m(), chrome_frac],
        corners: [
            cfg.spec.screen_corner_mm.top * 0.001,
            cfg.spec.screen_corner_mm.bottom * 0.001,
            cfg.spec.case_corner_mm.top * 0.001,
            cfg.spec.case_corner_mm.bottom * 0.001,
        ],
        page_params: [
            cam.scroll_pt,
            page_view_h,
            cfg.page_height_pt,
            cfg.screen_brightness,
        ],
        env_params: [cfg.hdri_lod_bias, cfg.hdri_exposure, cfg.glare, finish_mode],
        env_rot_cs: [
            cfg.hdri_rot_cos,
            cfg.hdri_rot_sin,
            cfg.lid_tilt_cos,
            cfg.lid_tilt_sin,
        ],
        dof_params: [s1, coc_scale, max_blur_px, 0.0],
        chassis_dims,
        chassis_extra,
        trackpad_dims,
        cutout_params,
        cutout_extra: [
            cutout_cy,
            shell_kind_code(cfg.spec.form_factor),
            cfg.spec.body_thickness_mm() * 0.001,
            0.0,
        ],
        fx_cursor: [fx.cursor_u, fx.cursor_v, fx.cursor_opacity, fx.cursor_scale],
        fx_ripple: [fx.ripple_u, fx.ripple_v, fx.ripple_progress, 0.075],
        fx_spotlight: fx.spotlight_rect,
        fx_spot_params: [fx.spotlight_dim, fx.spotlight_radius, 0.0, 0.0],
        comp_pos: cfg.comp.pos,
        comp_rot: cfg.comp.rot,
        comp_screen: cfg.comp.screen,
        comp_bezel: cfg.comp.bezel,
        comp_corners: cfg.comp.corners,
        comp_cutout: cfg.comp.cutout,
        comp_cutout2: cfg.comp.cutout2,
    };
    queue.write_buffer(scene_ubuf, 0, bytemuck::bytes_of(&scene_u));
    FrameInfo {
        frame_index: cam.frame_index,
        depth_of_field: coc_scale != 0.0,
    }
}

fn encode_scene_pass(
    scene_pipeline: &wgpu::RenderPipeline,
    scene_bg: &wgpu::BindGroup,
    enc: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
) {
    let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("scene-pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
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
    rp.set_pipeline(scene_pipeline);
    rp.set_bind_group(0, scene_bg, &[]);
    rp.draw(0..3, 0..1);
}

#[derive(Debug)]
pub(crate) struct MipGenerator {
    pipeline: wgpu::RenderPipeline,
    bgl: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
}

impl MipGenerator {
    pub(crate) fn new(device: &wgpu::Device, format: wgpu::TextureFormat, label: &str) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(label),
            source: wgpu::ShaderSource::Wgsl(shaders::MIPMAP_WGSL.into()),
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some(label),
            entries: &[
                tex_entry(0, wgpu::ShaderStages::FRAGMENT, true),
                samp_entry(1, wgpu::ShaderStages::FRAGMENT),
            ],
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some(label),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let pipeline = make_simple_pipeline(device, &pl, &shader, format);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("mip-linear-clamp"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        Self {
            pipeline,
            bgl,
            sampler,
        }
    }

    fn pipeline_layout(&self, device: &wgpu::Device) -> wgpu::PipelineLayout {
        device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mip-aux-pl"),
            bind_group_layouts: &[Some(&self.bgl)],
            immediate_size: 0,
        })
    }

    fn shader(device: &wgpu::Device) -> wgpu::ShaderModule {
        device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mipmap-aux-wgsl"),
            source: wgpu::ShaderSource::Wgsl(shaders::MIPMAP_WGSL.into()),
        })
    }

    pub(crate) fn upload_rgba8(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        enc: &mut wgpu::CommandEncoder,
        img: &RgbaImage,
        label: &str,
        format: wgpu::TextureFormat,
    ) -> MipTexture {
        let (w, h) = img.dimensions();
        let mips = mip_count(w, h);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: mips,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let full_view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mip_views: Vec<_> = (0..mips)
            .map(|l| {
                texture.create_view(&wgpu::TextureViewDescriptor {
                    base_mip_level: l,
                    mip_level_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        let mut tex = MipTexture {
            texture,
            full_view,
            mip_views,
            width: w,
            height: h,
            dirty: false,
        };
        drop(tex.write_rgba(queue, img.as_raw()));
        tex.regenerate_if_dirty(device, enc, self);
        tex
    }
}

#[derive(Debug)]
pub(crate) struct MipTexture {
    texture: wgpu::Texture,
    full_view: wgpu::TextureView,
    mip_views: Vec<wgpu::TextureView>,
    width: u32,
    height: u32,
    dirty: bool,
}

impl MipTexture {
    pub(crate) const fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub(crate) const fn view(&self) -> &wgpu::TextureView {
        &self.full_view
    }

    pub(crate) fn write_rgba(&mut self, queue: &wgpu::Queue, rgba: &[u8]) -> Result<(), LensError> {
        let expected = (self.width as usize) * (self.height as usize) * 4;
        if rgba.len() != expected {
            return Err(LensError::TextureUpdate(format!(
                "expected {expected} RGBA bytes for {}x{} texture, got {}",
                self.width,
                self.height,
                rgba.len()
            )));
        }
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(self.width * 4),
                rows_per_image: Some(self.height),
            },
            wgpu::Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
        );
        self.dirty = true;
        Ok(())
    }

    pub(crate) fn write_image(
        &mut self,
        queue: &wgpu::Queue,
        img: &RgbaImage,
    ) -> Result<(), LensError> {
        if img.dimensions() == (self.width, self.height) {
            self.write_rgba(queue, img.as_raw())
        } else {
            let resized = image::imageops::resize(
                img,
                self.width,
                self.height,
                image::imageops::FilterType::Triangle,
            );
            self.write_rgba(queue, resized.as_raw())
        }
    }

    pub(crate) fn regenerate_if_dirty(
        &mut self,
        device: &wgpu::Device,
        enc: &mut wgpu::CommandEncoder,
        mip_gen: &MipGenerator,
    ) {
        if !self.dirty {
            return;
        }
        generate_mipmaps_with_views(
            device,
            enc,
            &mip_gen.pipeline,
            &mip_gen.bgl,
            &mip_gen.sampler,
            &self.mip_views,
        );
        self.dirty = false;
    }
}

fn upload_hdri_mipmapped(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    enc: &mut wgpu::CommandEncoder,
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
    generate_mipmaps_with_views(device, enc, mip_pipeline, mip_bgl, sampler, &views);
    tex
}

#[cfg(test)]
mod tests {
    use super::*;
    use understudy_build_device::DeviceId;
    use understudy_build_optics::{
        EasingKind, HandheldSpec, ParamCurve, ShotList, ShotSpec, Timeline,
    };

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "GPU integration test covering base render, live page update, and post-finish sRGB overlay"
    )]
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
            page_fps: None,
            page_loop: false,
            page_start_sec: 0.0,
            hdri_path: None,
            companion: None,
            shots: vec![ShotSpec {
                name: "test".to_owned(),
                move_label: "Still".to_owned(),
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
                pointer: None,
                spotlight: None,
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
        let center = img.get_pixel(160, 60)[0];
        let dark = img.get_pixel(160, 160)[0];
        assert!(
            center > dark + 80,
            "expected bright center ({center}) > dark ({dark})"
        );

        // Verify live screen texture update changes rendered screen pixels on GPU
        let green_page = RgbaImage::from_pixel(512, 512, image::Rgba([20, 220, 40, 255]));
        engine
            .update_page_rgba(green_page.as_raw())
            .expect("live page update");
        let img_updated = engine.render_image(&tl.frame(0).unwrap()).expect("render2");
        let px = img_updated.get_pixel(160, 120).0;
        assert!(
            px[1] > px[0] + 60,
            "expected updated screen to turn green: {px:?}"
        );

        // Verify transparent post-finish sRGB overlay composites cleanly without film tone/vignette
        let mut hud = RgbaImage::from_pixel(320, 180, image::Rgba([0, 0, 0, 0]));
        for y in 0..24 {
            for x in 0..48 {
                hud.put_pixel(x, y, image::Rgba([255, 90, 54, 255]));
            }
        }
        engine.update_overlay_image(&hud).expect("overlay upload");
        let img_hud = engine.render_image(&tl.frame(0).unwrap()).expect("render3");
        let badge = img_hud.get_pixel(10, 10).0;
        assert!(
            badge[0] >= 253 && badge[1].abs_diff(90) <= 2 && badge[2].abs_diff(54) <= 2,
            "opaque sRGB overlay should bypass film tone/vignette/grain: {badge:?}"
        );
        let passthrough = img_hud.get_pixel(160, 120).0;
        assert!(
            passthrough[1] > passthrough[0] + 60,
            "transparent region should preserve underlying green screen: {passthrough:?}"
        );
    }

    #[test]
    fn renders_full_3d_laptop_chassis_and_desk_on_headless_gpu() {
        use understudy_build_optics::{PhotoRecipe, PhotoRecipeOptions};
        let page = RgbaImage::from_pixel(256, 256, image::Rgba([28, 28, 32, 255]));
        let tl = Timeline::build(PhotoRecipe::DeskThreeQuarter.into_shot_list(
            PhotoRecipeOptions {
                device: DeviceId::MacbookPro14,
                width: 320,
                height: 214,
                page_height_pt: 893.0,
                domain: None,
                theme: ThemeMode::Dark,
                include_chrome: false,
                scroll_pt: 0.0,
            },
        ))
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

        let img = engine
            .render_image(&tl.frame(0).unwrap())
            .expect("3d render");
        assert_eq!(img.dimensions(), (320, 214));
        let sum: u64 = img
            .pixels()
            .map(|p| u64::from(p[0]) + u64::from(p[1]) + u64::from(p[2]))
            .sum();
        assert!(sum > 100_000, "expected non-trivial 3D render");
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "GPU integration test covering iPhone 3D shell, Studio Display stand, companion framing, and 3D screen FX"
    )]
    fn renders_iphone_and_studio_display_3d_shells_and_multi_device_companion() {
        use understudy_build_optics::{
            PhotoRecipe, PhotoRecipeOptions, ScreenPointerSpec, ScreenSpotlightSpec,
        };

        // 1. iPhone 18 Pro 3D shell with Dynamic Island cutout
        let bright = RgbaImage::from_pixel(256, 512, image::Rgba([230, 230, 235, 255]));
        let phone_tl =
            Timeline::build(PhotoRecipe::FullDevice.into_shot_list(PhotoRecipeOptions {
                device: DeviceId::Iphone18Pro,
                width: 240,
                height: 320,
                page_height_pt: 874.0,
                domain: None,
                theme: ThemeMode::Light,
                include_chrome: false,
                scroll_pt: 0.0,
            }))
            .unwrap();
        let mut phone_engine = LensEngine::new(LensConfig {
            device: phone_tl.device(),
            page_image: bright,
            chrome_image: None,
            desk_image: None,
            hdri: HdriImage::synthetic_studio(64, 32),
            width: 240,
            height: 320,
            page_height_pt: 874.0,
            include_chrome: false,
            render_chassis: true,
            finish: ChassisFinish::Silver,
            theme: ThemeMode::Light,
            lid_tilt_rad: 6_f32.to_radians(),
            hdri_rot_rad: 2.0,
            hdri_exposure: 0.7,
            glare: 0.08,
            screen_brightness: 0.94,
            grain_strength: 0.0,
        })
        .expect("iphone gpu init");
        let phone_img = phone_engine
            .render_image(&phone_tl.frame(0).unwrap())
            .expect("iphone render");
        assert_eq!(phone_img.dimensions(), (240, 320));

        // 2. Studio Display + companion iPhone 18 Pro + 3D screen pointer/spotlight
        let mut list = PhotoRecipe::FullDevice.into_shot_list(PhotoRecipeOptions {
            device: DeviceId::StudioDisplay,
            width: 320,
            height: 180,
            page_height_pt: 1440.0,
            domain: None,
            theme: ThemeMode::Dark,
            include_chrome: false,
            scroll_pt: 0.0,
        });
        list.shots[0].pointer = Some(ScreenPointerSpec {
            u: ParamCurve::Const(0.5),
            v: ParamCurve::Const(0.5),
            opacity: ParamCurve::Const(1.0),
            scale: 1.2,
            click_at: Some(0.0),
            ripple_duration_sec: 0.5,
        });
        list.shots[0].spotlight = Some(ScreenSpotlightSpec {
            rect: [0.3, 0.3, 0.7, 0.7],
            dim: ParamCurve::Const(0.6),
            radius: 0.02,
        });
        let display_tl = Timeline::build(list).unwrap();
        let desktop_page = RgbaImage::from_pixel(256, 144, image::Rgba([40, 90, 210, 255]));
        let mobile_page = RgbaImage::from_pixel(128, 256, image::Rgba([240, 70, 50, 255]));
        let mut display_engine = LensEngine::new(LensConfig {
            device: display_tl.device(),
            page_image: desktop_page,
            chrome_image: None,
            desk_image: None,
            hdri: HdriImage::synthetic_studio(64, 32),
            width: 320,
            height: 180,
            page_height_pt: 1440.0,
            include_chrome: false,
            render_chassis: true,
            finish: ChassisFinish::Silver,
            theme: ThemeMode::Dark,
            lid_tilt_rad: 0.0,
            hdri_rot_rad: 1.85,
            hdri_exposure: 0.7,
            glare: 0.08,
            screen_brightness: 0.94,
            grain_strength: 0.0,
        })
        .expect("studio display gpu init");
        display_engine.set_companion(&CompanionConfig {
            device: DeviceId::Iphone18Pro.spec(),
            page_image: mobile_page,
            offset_m: None,
            yaw_rad: (-16.0_f32).to_radians(),
            tilt_rad: 8.0_f32.to_radians(),
        });
        let pair_img = display_engine
            .render_image(&display_tl.frame(0).unwrap())
            .expect("multi-device render");
        assert_eq!(pair_img.dimensions(), (320, 180));
        // Right side should show warm reddish pixels from the companion iPhone screen
        let saw_companion = (200..310).any(|x| {
            (70..160).any(|y| {
                let p = pair_img.get_pixel(x, y).0;
                p[0] > 140 && p[0] > p[2].saturating_add(60)
            })
        });
        assert!(
            saw_companion,
            "expected companion iPhone screen visible to the right of Studio Display"
        );
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "end-to-end GPU test verifying both YUV420p and NV12 plane layouts"
    )]
    fn streams_bt709_yuv420p_and_nv12_frames_with_valid_planes() {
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
            page_fps: None,
            page_loop: false,
            page_start_sec: 0.0,
            hdri_path: None,
            companion: None,
            shots: vec![ShotSpec {
                name: "yuv".to_owned(),
                move_label: "Still".to_owned(),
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
                pointer: None,
                spotlight: None,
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

        assert!(engine.can_pack_yuv());
        let expected_len = 320 * 180 * 3 / 2;
        let cams: Vec<_> = (0..tl.total_frames())
            .map(|i| tl.frame(i).unwrap())
            .collect();

        for fmt in [YuvFormat::Planar420, YuvFormat::Nv12] {
            let mut count = 0_u32;
            engine
                .render_stream_yuv(cams.clone(), fmt, |idx, bytes| {
                    assert_eq!(idx, count);
                    assert_eq!(bytes.len(), expected_len);
                    let y_mid = bytes[90 * 320 + 160];
                    let (u_mid, v_mid) = match fmt {
                        YuvFormat::Planar420 => (
                            bytes[320 * 180 + 45 * 160 + 80],
                            bytes[320 * 180 + 160 * 90 + 45 * 160 + 80],
                        ),
                        YuvFormat::Nv12 => {
                            let off = 320 * 180 + 45 * 320 + 80 * 2;
                            (bytes[off], bytes[off + 1])
                        }
                    };
                    assert!((16..=235).contains(&y_mid), "Y out of TV range: {y_mid}");
                    assert!(
                        (118..=138).contains(&u_mid),
                        "neutral grey U drifted ({fmt:?}): {u_mid}"
                    );
                    assert!(
                        (118..=138).contains(&v_mid),
                        "neutral grey V drifted ({fmt:?}): {v_mid}"
                    );
                    count += 1;
                    Ok(())
                })
                .expect("yuv stream");
            assert_eq!(count, tl.total_frames());
        }
    }
}
