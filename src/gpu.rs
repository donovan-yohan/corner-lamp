use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;
use wgpu::*;

use crate::{Result, scene::Uniforms};

const ART_FORMAT: TextureFormat = TextureFormat::Rgba8Unorm;

pub fn instance() -> Instance {
    Instance::new(InstanceDescriptor::new_without_display_handle())
}

pub struct Gpu {
    pub device: Device,
    pub queue: Queue,
    pub info: AdapterInfo,
    lamp: RenderPipeline,
    uniform: Buffer,
    lamp_bind: BindGroup,
    blit: ShaderModule,
    blit_bind_layout: BindGroupLayout,
    blit_layout: PipelineLayout,
    sampler: Sampler,
}

impl Gpu {
    pub fn adapter(instance: &Instance, surface: Option<&Surface<'_>>) -> Result<Adapter> {
        Ok(pollster::block_on(instance.request_adapter(
            &RequestAdapterOptions {
                power_preference: PowerPreference::LowPower,
                compatible_surface: surface,
                ..Default::default()
            },
        ))?)
    }

    pub fn new(adapter: &Adapter) -> Result<Self> {
        let (device, queue) =
            pollster::block_on(adapter.request_device(&DeviceDescriptor::default()))?;
        Self::from_device(adapter, device, queue)
    }

    pub fn from_device(adapter: &Adapter, device: Device, queue: Queue) -> Result<Self> {
        let validation = device.push_error_scope(ErrorFilter::Validation);
        let lamp_shader = shader(&device, "v6 optical model", include_str!("lamp.wgsl"));
        let lamp = pipeline(
            &device,
            "lamp base",
            &lamp_shader,
            "fs_lamp",
            None,
            ART_FORMAT,
        );
        let uniform = device.create_buffer(&BufferDescriptor {
            label: Some("lamp scene uniforms"),
            size: size_of::<Uniforms>() as u64,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let lamp_bind = device.create_bind_group(&BindGroupDescriptor {
            label: None,
            layout: &lamp.get_bind_group_layout(0),
            entries: &[BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            }],
        });
        let blit = shader(&device, "base scene output", include_str!("blit.wgsl"));
        let blit_bind_layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("base scene texture input"),
            entries: &[
                BindGroupLayoutEntry {
                    binding: 0,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Texture {
                        sample_type: TextureSampleType::Float { filterable: true },
                        view_dimension: TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                BindGroupLayoutEntry {
                    binding: 1,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Sampler(SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let blit_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&blit_bind_layout)],
            immediate_size: 0,
        });
        let sampler = device.create_sampler(&SamplerDescriptor {
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..Default::default()
        });
        if let Some(err) = pollster::block_on(validation.pop()) {
            return Err(err.into());
        }
        Ok(Self {
            device,
            queue,
            info: adapter.get_info(),
            lamp,
            uniform,
            lamp_bind,
            blit,
            blit_bind_layout,
            blit_layout,
            sampler,
        })
    }

    pub fn new_base(&self, size: [u32; 2]) -> Base {
        let target = Target::new(
            &self.device,
            "pre-overlay lamp",
            size,
            TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_SRC,
        );
        let bind = self.device.create_bind_group(&BindGroupDescriptor {
            label: None,
            layout: &self.blit_bind_layout,
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: BindingResource::TextureView(&target.view),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        Base { target, bind }
    }

    pub fn draw_lamp(&self, encoder: &mut CommandEncoder, base: &Base, uniforms: &Uniforms) {
        self.queue
            .write_buffer(&self.uniform, 0, bytemuck::bytes_of(uniforms));
        triangle(encoder, &base.target.view, &self.lamp, &self.lamp_bind);
    }

    pub fn encoder(&self) -> CommandEncoder {
        self.device
            .create_command_encoder(&CommandEncoderDescriptor {
                label: Some("lamp frame"),
            })
    }

    fn blit_pipeline(&self, entry: &str, format: TextureFormat) -> RenderPipeline {
        pipeline(
            &self.device,
            "lamp base output",
            &self.blit,
            entry,
            Some(&self.blit_layout),
            format,
        )
    }
}

pub struct Base {
    pub target: Target,
    bind: BindGroup,
}

pub struct Target {
    texture: Texture,
    pub view: TextureView,
    pub size: [u32; 2],
}

impl Target {
    pub(crate) fn new(
        device: &Device,
        label: &str,
        size: [u32; 2],
        more_usage: TextureUsages,
    ) -> Self {
        let texture = device.create_texture(&TextureDescriptor {
            label: Some(label),
            size: extent(size),
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: ART_FORMAT,
            usage: TextureUsages::RENDER_ATTACHMENT | more_usage,
            view_formats: &[],
        });
        let view = texture.create_view(&TextureViewDescriptor::default());
        Self {
            texture,
            view,
            size,
        }
    }
}

pub struct FeedCapture {
    pipeline: RenderPipeline,
    target: Target,
    pub readback: Readback,
    pub source_extent: [u32; 2],
}

impl FeedCapture {
    pub fn new(gpu: &Gpu, size: [u32; 2]) -> Result<Self> {
        let validation = gpu.device.push_error_scope(ErrorFilter::Validation);
        let pipeline = gpu.blit_pipeline("feed", ART_FORMAT);
        let target = Target::new(
            &gpu.device,
            "feed downsample",
            size,
            TextureUsages::COPY_SRC,
        );
        let readback = Readback::new(&gpu.device, size);
        if let Some(err) = pollster::block_on(validation.pop()) {
            return Err(err.into());
        }
        Ok(Self {
            pipeline,
            target,
            readback,
            source_extent: [1, 1],
        })
    }

    pub fn encode(&mut self, encoder: &mut CommandEncoder, base: &Base) {
        // Associate dimensions with the pixels being queued, not the window at readback time.
        self.source_extent = base.target.size;
        triangle(encoder, &self.target.view, &self.pipeline, &base.bind);
        self.readback.copy(encoder, &self.target);
    }
}

type MapReceiver = Receiver<std::result::Result<(), BufferAsyncError>>;

pub struct Readback {
    buffer: Buffer,
    stride: u32,
    size: [u32; 2],
    pending: Option<MapReceiver>,
}

impl Readback {
    pub fn new(device: &Device, size: [u32; 2]) -> Self {
        let stride = (size[0] * 4).next_multiple_of(COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = device.create_buffer(&BufferDescriptor {
            label: Some("pre-overlay RGB staging"),
            size: u64::from(stride) * u64::from(size[1]),
            usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        Self {
            buffer,
            stride,
            size,
            pending: None,
        }
    }

    pub fn copy(&self, encoder: &mut CommandEncoder, target: &Target) {
        debug_assert_eq!(target.size, self.size);
        debug_assert!(self.pending.is_none());
        encoder.copy_texture_to_buffer(
            target.texture.as_image_copy(),
            TexelCopyBufferInfo {
                buffer: &self.buffer,
                layout: TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.stride),
                    rows_per_image: None,
                },
            },
            extent(self.size),
        );
    }

    pub fn pending(&self) -> bool {
        self.pending.is_some()
    }

    pub fn begin(&mut self) {
        debug_assert!(self.pending.is_none());
        let (tx, rx) = mpsc::channel();
        self.buffer.map_async(MapMode::Read, .., move |status| {
            let _ = tx.send(status);
        });
        self.pending = Some(rx);
    }

    pub fn try_rgb(&mut self) -> Result<Option<Vec<u8>>> {
        let Some(pending) = &self.pending else {
            return Ok(None);
        };
        let result = match pending.try_recv() {
            Err(TryRecvError::Empty) => return Ok(None),
            other => other,
        };
        self.pending = None;
        result??;
        let view = self.buffer.get_mapped_range(..)?;
        let [w, h] = self.size.map(|n| n as usize);
        let mut rgb = Vec::with_capacity(w * h * 3);
        for row in view.chunks_exact(self.stride as usize).take(h) {
            for pixel in row[..w * 4].as_chunks::<4>().0 {
                rgb.extend_from_slice(&pixel[..3]);
            }
        }
        drop(view);
        self.buffer.unmap();
        Ok(Some(rgb))
    }

    pub fn wait_rgb(&mut self, device: &Device, submission: SubmissionIndex) -> Result<Vec<u8>> {
        device.poll(PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(Duration::from_secs(3)),
        })?;
        self.try_rgb()?
            .ok_or_else(|| "GPU readback incomplete".into())
    }
}

fn extent(size: [u32; 2]) -> Extent3d {
    Extent3d {
        width: size[0],
        height: size[1],
        depth_or_array_layers: 1,
    }
}

fn shader(device: &Device, label: &str, source: &'static str) -> ShaderModule {
    device.create_shader_module(ShaderModuleDescriptor {
        label: Some(label),
        source: ShaderSource::Wgsl(source.into()),
    })
}

fn pipeline(
    device: &Device,
    label: &str,
    shader: &ShaderModule,
    entry: &str,
    layout: Option<&PipelineLayout>,
    format: TextureFormat,
) -> RenderPipeline {
    device.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some(label),
        layout,
        vertex: VertexState {
            module: shader,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(FragmentState {
            module: shader,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            targets: &[Some(ColorTargetState {
                format,
                blend: None,
                write_mask: ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn triangle(
    encoder: &mut CommandEncoder,
    output: &TextureView,
    pipeline: &RenderPipeline,
    bind: &BindGroup,
) {
    let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
        color_attachments: &[Some(RenderPassColorAttachment {
            view: output,
            depth_slice: None,
            resolve_target: None,
            ops: Operations {
                load: LoadOp::Clear(Color::BLACK),
                store: StoreOp::Store,
            },
        })],
        ..Default::default()
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, bind, &[]);
    pass.draw(0..3, 0..1);
}
