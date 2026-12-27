use bytemuck::{Pod, Zeroable};

use crate::{GpuContext, GpuError};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// How the incoming video encodes brightness.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Encoding {
    #[default]
    Srgb,
    Gamma(f32),
    Linear,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct InputOptions {
    pub encoding: Encoding,
    /// For senders whose first row is the bottom of the picture.
    pub flip_y: bool,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct OptionsUniform {
    encoding: u32,
    gamma: f32,
    flip_y: u32,
    _pad: u32,
}

impl From<InputOptions> for OptionsUniform {
    fn from(options: InputOptions) -> Self {
        let (encoding, gamma) = match options.encoding {
            Encoding::Linear => (0, 1.0),
            Encoding::Srgb => (1, 1.0),
            Encoding::Gamma(gamma) => (2, gamma),
        };
        Self {
            encoding,
            gamma,
            flip_y: options.flip_y as u32,
            _pad: 0,
        }
    }
}

/// Our own copy of a source's latest frame: linear light, with every mip.
pub struct SourceTexture {
    texture: wgpu::Texture,
    pub(crate) view: wgpu::TextureView,
    options: wgpu::Buffer,
    mip_views: Vec<wgpu::TextureView>,
    /// `downsample_groups[n]` reads mip n in order to write mip n + 1.
    downsample_groups: Vec<wgpu::BindGroup>,
}

impl SourceTexture {
    pub fn size(&self) -> (u32, u32) {
        (self.texture.width(), self.texture.height())
    }

    pub fn texture(&self) -> &wgpu::Texture {
        &self.texture
    }
}

/// Converts video frames into [`SourceTexture`]s.
pub struct Ingest {
    gpu: GpuContext,
    layout: wgpu::BindGroupLayout,
    decode: wgpu::RenderPipeline,
    downsample: wgpu::RenderPipeline,
    downsample_even: wgpu::RenderPipeline,
}

impl Ingest {
    pub fn new(gpu: &GpuContext) -> Self {
        let device = &gpu.device;
        let shader = device.create_shader_module(wgpu::include_wgsl!("ingest.wgsl"));
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ingest"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ingest"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |entry_point| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry_point),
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
                    entry_point: Some(entry_point),
                    compilation_options: Default::default(),
                    targets: &[Some(FORMAT.into())],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        Self {
            decode: pipeline("decode"),
            downsample: pipeline("downsample"),
            downsample_even: pipeline("downsample_even"),
            gpu: gpu.clone(),
            layout,
        }
    }

    /// Allocates a target for frames of this size. Reuse it between frames.
    pub fn create_target(&self, width: u32, height: u32) -> Result<SourceTexture, GpuError> {
        self.gpu.check_texture_size(width, height)?;
        let device = &self.gpu.device;
        let mip_level_count = width.max(height).ilog2() + 1;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("source"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let options = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("input options"),
            size: size_of::<OptionsUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mip_views: Vec<_> = (0..mip_level_count)
            .map(|level| {
                texture.create_view(&wgpu::TextureViewDescriptor {
                    base_mip_level: level,
                    mip_level_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        let downsample_groups = mip_views[..mip_views.len() - 1]
            .iter()
            .map(|view| self.bind(view, &options))
            .collect();
        Ok(SourceTexture {
            view: texture.create_view(&Default::default()),
            texture,
            options,
            mip_views,
            downsample_groups,
        })
    }

    /// Copies `input` into `target` and rebuilds its mips. Only needed when the
    /// source has a new frame. `input` needs `TEXTURE_BINDING` usage, and a
    /// non-sRGB format so that `options.encoding` is the only decoding applied.
    pub fn run(
        &self,
        input: &wgpu::Texture,
        options: InputOptions,
        target: &SourceTexture,
    ) -> Result<(), GpuError> {
        let input_size = (input.width(), input.height());
        if input_size != target.size() {
            return Err(GpuError::SizeMismatch {
                input: input_size,
                target: target.size(),
            });
        }
        self.gpu.queue.write_buffer(
            &target.options,
            0,
            bytemuck::bytes_of(&OptionsUniform::from(options)),
        );
        let decode_group = self.bind(&input.create_view(&Default::default()), &target.options);

        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        fill(
            &mut encoder,
            &self.decode,
            &decode_group,
            &target.mip_views[0],
        );
        let (width, height) = target.size();
        let targets = target.downsample_groups.iter().zip(&target.mip_views[1..]);
        for (level, (group, view)) in targets.enumerate() {
            let even = |size: u32| (size >> level).max(1).is_multiple_of(2);
            let pipeline = if even(width) && even(height) {
                &self.downsample_even
            } else {
                &self.downsample
            };
            fill(&mut encoder, pipeline, group, view);
        }
        self.gpu.queue.submit([encoder.finish()]);
        Ok(())
    }

    fn bind(&self, input: &wgpu::TextureView, options: &wgpu::Buffer) -> wgpu::BindGroup {
        self.gpu
            .device
            .create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ingest"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(input),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: options.as_entire_binding(),
                    },
                ],
            })
    }
}

fn fill(
    encoder: &mut wgpu::CommandEncoder,
    pipeline: &wgpu::RenderPipeline,
    group: &wgpu::BindGroup,
    target: &wgpu::TextureView,
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("ingest"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, group, &[]);
    pass.draw(0..3, 0..1);
}
