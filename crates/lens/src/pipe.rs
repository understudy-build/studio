//! Standalone GPU finish and BT.709 `NV12`/`YUV420p` packing pipeline for external RGBA8 streams
//! (such as headless Chrome, `WebGL`, or Playwright frame captures).

use crate::post::{DEFAULT_CA_STRENGTH, ExternalOverlay, Finish, FrameInfo, PostChain};
use crate::{
    GpuContext, LensError, YuvFormat, make_simple_pipeline, samp_entry, shaders, tex_entry,
};

/// Configuration for [`PipeEngine`].
#[derive(Debug, Clone, Copy)]
pub struct PipeConfig {
    pub width: u32,
    pub height: u32,
    pub finish: Finish,
    /// Enable subtle radial chromatic aberration (defaults to `false` for crisp external UI frames).
    pub chromatic_aberration: bool,
}

/// Per-frame upload handle passed into [`PipeEngine::render_stream_yuv_with`].
#[derive(Debug)]
pub struct PipeFrameUpdater<'a> {
    device: &'a wgpu::Device,
    queue: &'a wgpu::Queue,
    src_tex: &'a wgpu::Texture,
    dims: (u32, u32),
    overlay: &'a mut Option<ExternalOverlay>,
}

impl PipeFrameUpdater<'_> {
    #[must_use]
    pub const fn dimensions(&self) -> (u32, u32) {
        self.dims
    }

    /// Uploads packed sRGB RGBA8 bytes (`width * height * 4`) for the current input frame.
    ///
    /// # Errors
    ///
    /// Returns [`LensError::TextureUpdate`] if `rgba.len()` does not match `width * height * 4`.
    pub fn upload_rgba(&mut self, rgba: &[u8]) -> Result<(), LensError> {
        write_rgba_to_texture(self.queue, self.src_tex, self.dims, rgba)
    }

    /// Uploads a straight-alpha sRGB RGBA8 overlay frame composited after film finish.
    ///
    /// # Errors
    ///
    /// Returns [`LensError::TextureUpdate`] if the overlay was not enabled or buffer size mismatches.
    pub fn update_overlay_rgba(&mut self, rgba: &[u8], dims: (u32, u32)) -> Result<(), LensError> {
        let ext = self.overlay.as_mut().ok_or_else(|| {
            LensError::TextureUpdate(
                "overlay is not enabled; call PipeEngine::enable_overlay() first".to_owned(),
            )
        })?;
        ext.write_rgba(self.device, self.queue, rgba, dims)
    }
}

/// GPU post-finish and BT.709 `YUV420p`/`NV12` encoder front-end for external RGBA8 streams.
#[derive(Debug)]
pub struct PipeEngine {
    device: wgpu::Device,
    queue: wgpu::Queue,
    dims: (u32, u32),
    src_tex: wgpu::Texture,
    blit_pipeline: wgpu::RenderPipeline,
    blit_bg: wgpu::BindGroup,
    overlay: Option<ExternalOverlay>,
    post: PostChain,
}

impl PipeEngine {
    /// Creates a standalone pipe engine on `gpu` for `config.width` x `config.height` RGBA8 frames.
    ///
    /// # Errors
    ///
    /// Returns [`LensError::TextureUpdate`] if dimensions are smaller than `32x32`.
    pub fn new(gpu: GpuContext, config: PipeConfig) -> Result<Self, LensError> {
        if config.width < 32 || config.height < 32 {
            return Err(LensError::TextureUpdate(format!(
                "pipe dimensions must be at least 32x32 (got {}x{})",
                config.width, config.height
            )));
        }
        let GpuContext { device, queue } = gpu;
        let dims = (config.width, config.height);
        let lin_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("pipe-linear"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let src_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("pipe-input"),
            size: wgpu::Extent3d {
                width: dims.0,
                height: dims.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let src_view = src_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pipe-blit-bgl"),
            entries: &[
                tex_entry(0, wgpu::ShaderStages::FRAGMENT, true),
                samp_entry(1, wgpu::ShaderStages::FRAGMENT),
            ],
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pipe-blit-pl"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pipe-blit-wgsl"),
            source: wgpu::ShaderSource::Wgsl(shaders::PIPE_BLIT_WGSL.into()),
        });
        let blit_pipeline =
            make_simple_pipeline(&device, &pl, &shader, wgpu::TextureFormat::Rgba16Float);
        let blit_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pipe-blit-bg"),
            layout: &bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&src_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&lin_sampler),
                },
            ],
        });
        let mut post = PostChain::new(&device, &lin_sampler, dims.0, dims.1, config.finish, None);
        post.set_ca_strength(if config.chromatic_aberration {
            DEFAULT_CA_STRENGTH
        } else {
            0.0
        });
        Ok(Self {
            device,
            queue,
            dims,
            src_tex,
            blit_pipeline,
            blit_bg,
            overlay: None,
            post,
        })
    }

    #[must_use]
    pub const fn dimensions(&self) -> (u32, u32) {
        self.dims
    }

    #[must_use]
    pub const fn can_pack_yuv(&self) -> bool {
        self.post.can_pack_yuv()
    }

    /// Enables a post-finish straight-alpha sRGB overlay layer composited over every piped frame.
    pub fn enable_overlay(&mut self) {
        if self.overlay.is_none() {
            let ext = ExternalOverlay::new(&self.device, self.dims);
            self.post.set_overlay_view(&self.device, ext.view());
            self.overlay = Some(ext);
        }
    }

    /// Uploads a straight-alpha sRGB RGBA8 overlay frame, enabling the overlay layer if needed.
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

    /// Processes a single RGBA8 frame through finish + optional overlay and returns finished RGBA8.
    ///
    /// # Errors
    ///
    /// Returns [`LensError`] if `rgba.len()` mismatches or GPU readback fails.
    pub fn render_rgba(&mut self, frame_index: u32, rgba: &[u8]) -> Result<Vec<u8>, LensError> {
        write_rgba_to_texture(&self.queue, &self.src_tex, self.dims, rgba)?;
        let info = FrameInfo {
            frame_index,
            depth_of_field: false,
        };
        let overlay = &mut self.overlay;
        let pipeline = &self.blit_pipeline;
        let bg = &self.blit_bg;
        self.post
            .render_rgba(&self.device, &self.queue, info, |enc, target| {
                if let Some(ext) = overlay.as_mut() {
                    ext.encode_if_dirty(enc);
                }
                encode_pipe_blit(pipeline, bg, enc, target);
            })
    }

    /// Pipelined 4-slot GPU finish + BT.709 `YUV420p`/`NV12` packing over an iterator of frames.
    ///
    /// # Errors
    ///
    /// Returns [`LensError`] if dimensions are incompatible with GPU YUV packing, `prepare` or
    /// `on_frame` fails, or GPU readback fails.
    pub fn render_stream_yuv_with<T, I, P, F>(
        &mut self,
        items: I,
        format: YuvFormat,
        mut prepare: P,
        on_frame: F,
    ) -> Result<(), LensError>
    where
        I: IntoIterator<Item = T>,
        P: FnMut(&mut PipeFrameUpdater<'_>, &T) -> Result<u32, LensError>,
        F: FnMut(u32, &[u8]) -> Result<(), LensError>,
    {
        let device = &self.device;
        let queue = &self.queue;
        let src_tex = &self.src_tex;
        let dims = self.dims;
        let overlay = &mut self.overlay;
        let pipeline = &self.blit_pipeline;
        let bg = &self.blit_bg;
        self.post.render_stream_yuv(
            device,
            queue,
            items,
            format,
            |item, enc, target| {
                let frame_index = {
                    let mut updater = PipeFrameUpdater {
                        device,
                        queue,
                        src_tex,
                        dims,
                        overlay,
                    };
                    prepare(&mut updater, item)?
                };
                if let Some(ext) = overlay.as_mut() {
                    ext.encode_if_dirty(enc);
                }
                encode_pipe_blit(pipeline, bg, enc, target);
                Ok(FrameInfo {
                    frame_index,
                    depth_of_field: false,
                })
            },
            on_frame,
        )
    }
}

fn write_rgba_to_texture(
    queue: &wgpu::Queue,
    tex: &wgpu::Texture,
    dims: (u32, u32),
    rgba: &[u8],
) -> Result<(), LensError> {
    let expected = (dims.0 as usize) * (dims.1 as usize) * 4;
    if rgba.len() != expected {
        return Err(LensError::TextureUpdate(format!(
            "expected {expected} RGBA bytes for {}x{} frame, got {}",
            dims.0,
            dims.1,
            rgba.len()
        )));
    }
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: tex,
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
    Ok(())
}

fn encode_pipe_blit(
    pipeline: &wgpu::RenderPipeline,
    bg: &wgpu::BindGroup,
    enc: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
) {
    let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("pipe-blit-pass"),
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
    rp.set_pipeline(pipeline);
    rp.set_bind_group(0, bg, &[]);
    rp.draw(0..3, 0..1);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Tone;

    #[test]
    fn pipes_rgba_to_bt709_nv12_and_preserves_clean_srgb_colors() {
        let mut engine = PipeEngine::new(
            GpuContext::new().unwrap(),
            PipeConfig {
                width: 160,
                height: 90,
                finish: Finish {
                    grain_strength: 0.0,
                    halation: 0.0,
                    vignette: 0.0,
                    tone: Tone::Neutral,
                },
                chromatic_aberration: false,
            },
        )
        .unwrap();
        assert!(engine.can_pack_yuv());

        let frame: Vec<u8> = [120_u8, 120, 120, 255].repeat(160 * 90);
        let out_rgba = engine.render_rgba(0, &frame).unwrap();
        assert!(out_rgba[0].abs_diff(120) <= 2, "clean neutral roundtrip");

        let mut frames_seen = 0_u32;
        engine
            .render_stream_yuv_with(
                0..4_u32,
                YuvFormat::Nv12,
                |updater, &idx| {
                    updater.upload_rgba(&frame)?;
                    Ok(idx)
                },
                |idx, nv12| {
                    assert_eq!(idx, frames_seen);
                    assert_eq!(nv12.len(), 160 * 90 * 3 / 2);
                    frames_seen += 1;
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(frames_seen, 4);
    }
}
