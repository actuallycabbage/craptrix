use std::sync::{
    Arc,
    mpsc::{self, Receiver},
};

use crate::{GpuContext, GpuError, SourceTexture};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const MAX_SIDE: u32 = 1024;

/// A small, display-encoded picture of a source, for user interfaces.
///
/// It is in ordinary memory, so that a window can use a GPU device of its own.
/// Sharing ours goes wrong: resizing a window fails if anyone else submits
/// work to its device meanwhile.
#[derive(Clone)]
pub struct Preview {
    /// Four bytes per pixel, a new one for every picture.
    pub rgba: Arc<Vec<u8>>,
    pub size: (u32, u32),
}

/// Makes previews of one source, a frame behind.
pub struct PreviewRenderer {
    gpu: GpuContext,
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    target: Option<Target>,
}

struct Target {
    size: (u32, u32),
    texture: wgpu::Texture,
    buffer: wgpu::Buffer,
    /// Bytes from one row to the next, which the GPU wants to be round.
    stride: u32,
    /// Says when the picture on its way has arrived.
    pending: Option<Receiver<Result<(), wgpu::BufferAsyncError>>>,
}

impl PreviewRenderer {
    pub fn new(gpu: &GpuContext) -> Self {
        let device = &gpu.device;
        let shader = device.create_shader_module(wgpu::include_wgsl!("preview.wgsl"));
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty,
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("preview"),
            entries: &[
                entry(
                    0,
                    wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                ),
                entry(
                    1,
                    wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                ),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("preview"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("preview"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("fullscreen"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("encode"),
                compilation_options: Default::default(),
                targets: &[Some(FORMAT.into())],
            }),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("preview"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        Self {
            gpu: gpu.clone(),
            layout,
            pipeline,
            sampler,
            target: None,
        }
    }

    /// Starts on a picture of `source`, unless the last one is still on its way.
    pub fn render(&mut self, source: &SourceTexture) {
        let device = &self.gpu.device;
        let (width, height) = source.size();
        let shrink = (width.max(height) as f32 / MAX_SIDE as f32).max(1.0);
        let fit = |side: u32| ((side as f32 / shrink).round() as u32).max(1);
        let size = (fit(width), fit(height));
        self.target.take_if(|target| target.size != size);
        let target = self.target.get_or_insert_with(|| Target::new(device, size));
        if target.pending.is_some() {
            return;
        }
        let view = target.texture.create_view(&Default::default());
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("preview"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&source.view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("preview"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.draw(0..3, 0..1);
        }
        encoder.copy_texture_to_buffer(
            target.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &target.buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(target.stride),
                    rows_per_image: None,
                },
            },
            target.texture.size(),
        );
        self.gpu.queue.submit([encoder.finish()]);
        let (sender, receiver) = mpsc::channel();
        target
            .buffer
            .map_async(wgpu::MapMode::Read, .., move |result| {
                // Nobody is waiting any more if the size has changed.
                let _ = sender.send(result);
            });
        target.pending = Some(receiver);
    }

    /// The picture last started on, once, as soon as it is there.
    pub fn finished(&mut self) -> Result<Option<Preview>, GpuError> {
        let Some(target) = &mut self.target else {
            return Ok(None);
        };
        let Some(pending) = &target.pending else {
            return Ok(None);
        };
        self.gpu.device.poll(wgpu::PollType::Poll)?;
        let Ok(result) = pending.try_recv() else {
            return Ok(None);
        };
        target.pending = None;
        result?;
        let row = target.size.0 as usize * 4;
        let mut rgba = Vec::with_capacity(row * target.size.1 as usize);
        {
            let data = target.buffer.get_mapped_range(..)?;
            for line in data.chunks_exact(target.stride as usize) {
                rgba.extend_from_slice(&line[..row]);
            }
        }
        target.buffer.unmap();
        Ok(Some(Preview {
            rgba: Arc::new(rgba),
            size: target.size,
        }))
    }
}

impl Target {
    fn new(device: &wgpu::Device, size: (u32, u32)) -> Self {
        let stride = (size.0 * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        Self {
            size,
            texture: device.create_texture(&wgpu::TextureDescriptor {
                label: Some("preview"),
                size: wgpu::Extent3d {
                    width: size.0,
                    height: size.1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            }),
            buffer: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("preview"),
                size: u64::from(stride) * u64::from(size.1),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            }),
            stride,
            pending: None,
        }
    }
}
