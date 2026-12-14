//! Custom WGSL fragment and optional stateful compute pass executed on the shared `wgpu` device
//! directly into Studio's linear HDR + signed CoC stage target.

use bytemuck::{Pod, Zeroable};
use understudy_build_stage::{Frame, PreparedShader};

use crate::{LensError, shaders, tex_entry};

const COC_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R16Float;
const TARGET_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct StageShaderUniforms {
    position: [f32; 4],
    right: [f32; 4],
    up: [f32; 4],
    forward: [f32; 4],
    dof: [f32; 4],
    timing: [f32; 4],
    pool: [f32; 4],
    params: [[f32; 4]; 16],
}

#[derive(Debug)]
struct CustomCompute {
    pipeline: wgpu::ComputePipeline,
    bgl: wgpu::BindGroupLayout,
    bg: wgpu::BindGroup,
    state_buf: wgpu::Buffer,
    workgroups: [u32; 3],
    substeps: u32,
    warmup_frames: u32,
    last_frame: Option<u32>,
}

#[derive(Debug)]
struct BackdropUnpack {
    view: wgpu::TextureView,
    pipeline: wgpu::RenderPipeline,
    bg: wgpu::BindGroup,
}

#[derive(Debug)]
pub(crate) struct CustomShader {
    ubuf: wgpu::Buffer,
    stride: u64,
    capacity: usize,
    frag_bgl: wgpu::BindGroupLayout,
    frag_pipeline: wgpu::RenderPipeline,
    frag_bg: wgpu::BindGroup,
    backdrop: Option<BackdropUnpack>,
    size: [f32; 2],
    compute: Option<CustomCompute>,
    final_offset: u32,
    scratch: Vec<u8>,
}

impl CustomShader {
    #[expect(
        clippy::too_many_lines,
        reason = "sequential GPU validation-scoped WGSL shader, compute, and optional unpack pipeline setup"
    )]
    pub(crate) fn new(
        device: &wgpu::Device,
        prepared: &PreparedShader,
        dims: (u32, u32),
        has_surfaces: bool,
    ) -> Result<Self, LensError> {
        let align = u64::from(device.limits().min_uniform_buffer_offset_alignment);
        let u_size = size_of::<StageShaderUniforms>() as u64;
        let stride = u_size.div_ceil(align) * align;
        let initial_capacity = prepared
            .compute
            .as_ref()
            .map_or(1, |c| (c.warmup_frames as usize + 4) * c.substeps as usize)
            .max(1);
        let ubuf = create_uniform_buffer(device, stride, initial_capacity);

        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let user_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("stage-custom-wgsl"),
            source: wgpu::ShaderSource::Wgsl(prepared.source.as_str().into()),
        });
        let vs_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("stage-shader-vs-wgsl"),
            source: wgpu::ShaderSource::Wgsl(shaders::STAGE_SHADER_VS_WGSL.into()),
        });

        let (compute, frag_bgl, frag_bg) = prepared.compute.as_ref().map_or_else(
            || {
                let frag_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: Some("stage-shader-frag-bgl"),
                    entries: &[dynamic_uniform_entry(0, wgpu::ShaderStages::FRAGMENT)],
                });
                let frag_bg = make_frag_bg(device, &frag_bgl, &ubuf, None);
                (None, frag_bgl, frag_bg)
            },
            |comp| {
                let state_bytes = u64::from(comp.state_floats) * 4;
                let state_buf = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("stage-shader-state"),
                    size: state_bytes,
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let comp_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: Some("stage-shader-comp-bgl"),
                    entries: &[
                        dynamic_uniform_entry(0, wgpu::ShaderStages::COMPUTE),
                        storage_buf_entry(1, wgpu::ShaderStages::COMPUTE, false),
                    ],
                });
                let comp_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("stage-shader-comp-pl"),
                    bind_group_layouts: &[Some(&comp_bgl)],
                    immediate_size: 0,
                });
                let comp_pipeline =
                    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                        label: Some("stage-shader-compute"),
                        layout: Some(&comp_pl),
                        module: &user_module,
                        entry_point: Some(comp.entry.as_str()),
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                        cache: None,
                    });
                let comp_bg = make_comp_bg(device, &comp_bgl, &ubuf, &state_buf);
                let frag_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: Some("stage-shader-frag-bgl"),
                    entries: &[
                        dynamic_uniform_entry(0, wgpu::ShaderStages::FRAGMENT),
                        storage_buf_entry(2, wgpu::ShaderStages::FRAGMENT, true),
                    ],
                });
                let frag_bg = make_frag_bg(device, &frag_bgl, &ubuf, Some(&state_buf));
                (
                    Some(CustomCompute {
                        pipeline: comp_pipeline,
                        bgl: comp_bgl,
                        bg: comp_bg,
                        state_buf,
                        workgroups: comp.workgroups,
                        substeps: comp.substeps,
                        warmup_frames: comp.warmup_frames,
                        last_frame: None,
                    }),
                    frag_bgl,
                    frag_bg,
                )
            },
        );

        let frag_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("stage-shader-frag-pl"),
            bind_group_layouts: &[Some(&frag_bgl)],
            immediate_size: 0,
        });
        let frag_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("stage-shader-frag"),
            layout: Some(&frag_pl),
            vertex: wgpu::VertexState {
                module: &vs_module,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &user_module,
                entry_point: Some(prepared.entry.as_str()),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: TARGET_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        if let Some(err) = pollster::block_on(scope.pop()) {
            return Err(LensError::Shader(err.to_string()));
        }

        let backdrop = has_surfaces.then(|| build_backdrop_unpack(device, dims));

        Ok(Self {
            ubuf,
            stride,
            capacity: initial_capacity,
            frag_bgl,
            frag_pipeline,
            frag_bg,
            backdrop,
            size: [dims.0 as f32, dims.1 as f32],
            compute,
            final_offset: 0,
            scratch: Vec::new(),
        })
    }

    fn ensure_capacity(&mut self, device: &wgpu::Device, needed: usize) {
        if needed <= self.capacity {
            return;
        }
        let next = needed.next_power_of_two();
        self.ubuf = create_uniform_buffer(device, self.stride, next);
        self.capacity = next;
        if let Some(comp) = &mut self.compute {
            comp.bg = make_comp_bg(device, &comp.bgl, &self.ubuf, &comp.state_buf);
            self.frag_bg = make_frag_bg(device, &self.frag_bgl, &self.ubuf, Some(&comp.state_buf));
        } else {
            self.frag_bg = make_frag_bg(device, &self.frag_bgl, &self.ubuf, None);
        }
    }

    /// Packs all required step uniforms in one buffer upload and records every compute dispatch in
    /// one compute pass on `enc` — zero extra command buffers or `queue.submit` calls.
    pub(crate) fn prepare_frame(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &Frame,
        enc: &mut wgpu::CommandEncoder,
    ) {
        let Some(comp) = &self.compute else {
            let u = build_uniforms(frame, self.size, frame.time, frame.dt, frame.index as f32);
            queue.write_buffer(&self.ubuf, 0, bytemuck::bytes_of(&u));
            self.final_offset = 0;
            return;
        };

        let substeps = comp.substeps;
        let warmup_frames = comp.warmup_frames;
        let last_frame = comp.last_frame;
        let step_dt = frame.dt / substeps as f32;

        // Forward jumps step directly from the existing GPU state instead of resetting from 0.
        let (reset, start_frame) = match last_frame {
            Some(prev) if frame.index > prev => (false, prev + 1),
            _ => (true, 0),
        };
        let warmup_steps = if reset {
            warmup_frames as usize * substeps as usize
        } else {
            0
        };
        let frame_steps = (frame.index - start_frame + 1) as usize * substeps as usize;
        let total_steps = warmup_steps + frame_steps;

        self.ensure_capacity(device, total_steps);
        let stride = self.stride as usize;
        self.scratch.clear();
        self.scratch.resize(stride * total_steps, 0);

        let mut slot = 0_usize;
        if reset {
            for w in 0..warmup_frames {
                let base_t = -((warmup_frames - w) as f32) * frame.dt;
                for sub in 0..substeps {
                    let t = base_t + sub as f32 * step_dt;
                    let u = build_uniforms(frame, self.size, t, step_dt, 0.0);
                    write_slot(&mut self.scratch, slot, stride, &u);
                    slot += 1;
                }
            }
        }
        for f in start_frame..=frame.index {
            let base_t = f as f32 * frame.dt;
            for sub in 0..substeps {
                let t = base_t + sub as f32 * step_dt;
                let u = build_uniforms(frame, self.size, t, step_dt, f as f32);
                write_slot(&mut self.scratch, slot, stride, &u);
                slot += 1;
            }
        }

        queue.write_buffer(&self.ubuf, 0, &self.scratch);
        self.final_offset = ((total_steps - 1) * stride) as u32;

        if let Some(compute) = &mut self.compute {
            if reset {
                enc.clear_buffer(&compute.state_buf, 0, None);
            }
            {
                let mut cp = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("stage-shader-compute-pass"),
                    timestamp_writes: None,
                });
                cp.set_pipeline(&compute.pipeline);
                for i in 0..total_steps {
                    cp.set_bind_group(0, &compute.bg, &[(i * stride) as u32]);
                    cp.dispatch_workgroups(
                        compute.workgroups[0],
                        compute.workgroups[1],
                        compute.workgroups[2],
                    );
                }
            }
            compute.last_frame = Some(frame.index);
        }
    }

    /// Renders the custom fragment shader directly into `target` (`Rgba16Float`: linear RGB + CoC).
    pub(crate) fn encode_fragment(
        &self,
        enc: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
    ) {
        let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("stage-shader-frag-pass"),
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
        rp.set_pipeline(&self.frag_pipeline);
        rp.set_bind_group(0, &self.frag_bg, &[self.final_offset]);
        rp.draw(0..3, 0..1);
    }

    /// Renders the custom fragment shader behind surfaces. When `store_coc` is `false` (sharp
    /// frames without depth of field), draws directly into `color_target` with zero unpack copy.
    pub(crate) fn encode_backdrop(
        &self,
        enc: &mut wgpu::CommandEncoder,
        color_target: &wgpu::TextureView,
        coc_target: &wgpu::TextureView,
        store_coc: bool,
    ) {
        if !store_coc {
            self.encode_fragment(enc, color_target);
            return;
        }
        let Some(backdrop) = &self.backdrop else {
            self.encode_fragment(enc, color_target);
            return;
        };
        self.encode_fragment(enc, &backdrop.view);
        let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("stage-shader-unpack-pass"),
            color_attachments: &[
                Some(wgpu::RenderPassColorAttachment {
                    view: color_target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                }),
                Some(wgpu::RenderPassColorAttachment {
                    view: coc_target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                }),
            ],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        rp.set_pipeline(&backdrop.pipeline);
        rp.set_bind_group(0, &backdrop.bg, &[]);
        rp.draw(0..3, 0..1);
    }
}

fn write_slot(scratch: &mut [u8], slot: usize, stride: usize, u: &StageShaderUniforms) {
    let at = slot * stride;
    scratch[at..at + size_of::<StageShaderUniforms>()].copy_from_slice(bytemuck::bytes_of(u));
}

fn create_uniform_buffer(device: &wgpu::Device, stride: u64, count: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("stage-shader-ubuf"),
        size: stride * count.max(1) as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn make_comp_bg(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    ubuf: &wgpu::Buffer,
    state_buf: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("stage-shader-comp-bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: ubuf,
                    offset: 0,
                    size: wgpu::BufferSize::new(size_of::<StageShaderUniforms>() as u64),
                }),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: state_buf.as_entire_binding(),
            },
        ],
    })
}

fn make_frag_bg(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    ubuf: &wgpu::Buffer,
    state_buf: Option<&wgpu::Buffer>,
) -> wgpu::BindGroup {
    let u_entry = wgpu::BindGroupEntry {
        binding: 0,
        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
            buffer: ubuf,
            offset: 0,
            size: wgpu::BufferSize::new(size_of::<StageShaderUniforms>() as u64),
        }),
    };
    state_buf.map_or_else(
        || {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("stage-shader-frag-bg"),
                layout,
                entries: std::slice::from_ref(&u_entry),
            })
        },
        |state| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("stage-shader-frag-bg"),
                layout,
                entries: &[
                    u_entry.clone(),
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: state.as_entire_binding(),
                    },
                ],
            })
        },
    )
}

fn build_backdrop_unpack(device: &wgpu::Device, dims: (u32, u32)) -> BackdropUnpack {
    let view = device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("stage-shader-target"),
            size: wgpu::Extent3d {
                width: dims.0,
                height: dims.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: TARGET_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
        .create_view(&wgpu::TextureViewDescriptor::default());
    let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("stage-shader-unpack-bgl"),
        entries: &[tex_entry(0, wgpu::ShaderStages::FRAGMENT, false)],
    });
    let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("stage-shader-unpack-bg"),
        layout: &bgl,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(&view),
        }],
    });
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("stage-shader-unpack-wgsl"),
        source: wgpu::ShaderSource::Wgsl(shaders::STAGE_SHADER_UNPACK_WGSL.into()),
    });
    let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("stage-shader-unpack-pl"),
        bind_group_layouts: &[Some(&bgl)],
        immediate_size: 0,
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("stage-shader-unpack"),
        layout: Some(&pl),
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
            targets: &[
                Some(wgpu::ColorTargetState {
                    format: TARGET_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                }),
                Some(wgpu::ColorTargetState {
                    format: COC_FORMAT,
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
    BackdropUnpack { view, pipeline, bg }
}

fn build_uniforms(
    frame: &Frame,
    size: [f32; 2],
    time: f32,
    dt: f32,
    frame_index: f32,
) -> StageShaderUniforms {
    let v = &frame.view;
    let (pool_center, pool_radius) = v.pool.unwrap_or(([0.0; 3], 0.0));
    let mut params = [[0.0_f32; 4]; 16];
    for (idx, &val) in frame.shader_params.iter().take(64).enumerate() {
        params[idx / 4][idx % 4] = val;
    }
    StageShaderUniforms {
        position: [v.position[0], v.position[1], v.position[2], v.tan_half_vfov],
        right: [v.right[0], v.right[1], v.right[2], v.aspect],
        up: [v.up[0], v.up[1], v.up[2], v.near],
        forward: [v.forward[0], v.forward[1], v.forward[2], v.far],
        dof: [v.focus, v.coc_scale, v.max_blur_px, frame_index],
        timing: [time, dt, size[0], size[1]],
        pool: [pool_center[0], pool_center[1], pool_center[2], pool_radius],
        params,
    }
}

const fn dynamic_uniform_entry(
    binding: u32,
    visibility: wgpu::ShaderStages,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: true,
            min_binding_size: wgpu::BufferSize::new(size_of::<StageShaderUniforms>() as u64),
        },
        count: None,
    }
}

const fn storage_buf_entry(
    binding: u32,
    visibility: wgpu::ShaderStages,
    read_only: bool,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}
