use std::sync::mpsc;

use bytemuck::{Pod, Zeroable};
use craptrix_core::{BlendMode, Pixel, Zone};

use crate::{GpuContext, GpuError, SourceTexture};

const WORKGROUP_SIZE: u32 = 64; // Must match sample.wgsl.
const READBACK_SLOTS: usize = 3;

/// Enough to keep thin diagonal pixels accurate: at 16, a 400x5 texel pixel at
/// 45 degrees was off by up to 31% of full brightness. See the `accuracy` example.
const DEFAULT_MAX_TAPS: u32 = 64;

/// A zone and the video that fills it.
#[derive(Clone, Copy)]
pub struct ZoneDraw<'a> {
    pub zone: &'a Zone,
    pub source: &'a SourceTexture,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Submission {
    /// The frame number that will appear in [`SampledFrame::frame`].
    Submitted(u64),
    /// Every readback buffer is in flight. Skip this frame; don't queue it.
    Busy,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SampledFrame {
    pub frame: u64,
    /// The generation passed to [`Sampler::set_pixels`] for these pixels.
    pub generation: u64,
    /// Linear RGB multiplied by coverage, then coverage, in pixel order.
    pub colors: Vec<[f32; 4]>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GpuPixel {
    center: [f32; 4],
    half_u: [f32; 4],
    half_v: [f32; 4],
}

impl From<&Pixel> for GpuPixel {
    fn from(p: &Pixel) -> Self {
        Self {
            center: p.center.extend(1.0).to_array(),
            half_u: p.half_u.extend(0.0).to_array(),
            half_v: p.half_v.extend(0.0).to_array(),
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ZoneUniform {
    world_to_uv: [[f32; 4]; 4],
    crop_min: [f32; 2],
    crop_max: [f32; 2],
    opacity: f32,
    blend: u32,
    pixel_count: u32,
    max_taps: u32,
}

struct PixelSet {
    generation: u64,
    count: u32,
    pixels: wgpu::Buffer,
    colors: wgpu::Buffer,
}

struct InFlight {
    frame: u64,
    generation: u64,
    mapped: mpsc::Receiver<Result<(), wgpu::BufferAsyncError>>,
    buffer: wgpu::Buffer,
}

#[derive(Default)]
struct Slot {
    in_flight: Option<InFlight>,
    /// An idle buffer kept for reuse.
    spare: Option<wgpu::Buffer>,
}

/// Averages video over fixture pixels and reads the colours back without
/// stalling the caller.
pub struct Sampler {
    gpu: GpuContext,
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::ComputePipeline,
    video_sampler: wgpu::Sampler,
    uniforms: wgpu::Buffer,
    uniform_stride: u64,
    pixel_set: Option<PixelSet>,
    slots: [Slot; READBACK_SLOTS],
    next_frame: u64,
    last_submission: Option<wgpu::SubmissionIndex>,
    /// Most video samples taken per fixture pixel, per zone.
    pub max_taps: u32,
}

impl Sampler {
    pub fn new(gpu: &GpuContext) -> Self {
        let device = &gpu.device;
        let shader = device.create_shader_module(wgpu::include_wgsl!("sample.wgsl"));
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty,
            count: None,
        };
        let buffer = |ty| wgpu::BindingType::Buffer {
            ty,
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sample"),
            entries: &[
                entry(
                    0,
                    buffer(wgpu::BufferBindingType::Storage { read_only: true }),
                ),
                entry(
                    1,
                    buffer(wgpu::BufferBindingType::Storage { read_only: false }),
                ),
                entry(2, buffer(wgpu::BufferBindingType::Uniform)),
                entry(
                    3,
                    wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                ),
                entry(
                    4,
                    wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                ),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sample"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("sample"),
            layout: Some(&pipeline_layout),
            module: &shader,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let video_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("video"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let uniform_stride = (size_of::<ZoneUniform>() as u64)
            .next_multiple_of(device.limits().min_uniform_buffer_offset_alignment as u64);
        Self {
            uniforms: uniform_buffer(device, uniform_stride),
            gpu: gpu.clone(),
            layout,
            pipeline,
            video_sampler,
            uniform_stride,
            pixel_set: None,
            slots: Default::default(),
            next_frame: 0,
            last_submission: None,
            max_taps: DEFAULT_MAX_TAPS,
        }
    }

    /// Replaces the fixture pixels. `generation` is handed back with every
    /// frame sampled from them, so results can be matched to the right patch.
    pub fn set_pixels(&mut self, generation: u64, pixels: &[Pixel]) -> Result<(), GpuError> {
        if pixels.is_empty() {
            self.pixel_set = None;
            return Ok(());
        }
        let device = &self.gpu.device;
        let limits = device.limits();
        let by_binding = limits.max_storage_buffer_binding_size as usize / size_of::<GpuPixel>();
        let by_dispatch =
            limits.max_compute_workgroups_per_dimension as usize * WORKGROUP_SIZE as usize;
        let limit = by_binding.min(by_dispatch);
        if pixels.len() > limit {
            return Err(GpuError::TooManyPixels {
                count: pixels.len(),
                limit,
            });
        }

        let data: Vec<GpuPixel> = pixels.iter().map(GpuPixel::from).collect();
        let bytes: &[u8] = bytemuck::cast_slice(&data);
        let pixel_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pixels"),
            size: bytes.len() as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.gpu.queue.write_buffer(&pixel_buffer, 0, bytes);
        let colors = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("colors"),
            size: (pixels.len() * size_of::<[f32; 4]>()) as u64,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.pixel_set = Some(PixelSet {
            generation,
            count: pixels.len() as u32,
            pixels: pixel_buffer,
            colors,
        });
        Ok(())
    }

    /// Starts sampling. Zones are blended in order, first at the bottom.
    pub fn submit(&mut self, zones: &[ZoneDraw]) -> Result<Submission, GpuError> {
        let set = self.pixel_set.as_ref().ok_or(GpuError::NoPixels)?;
        let Some(slot) = self.slots.iter_mut().find(|s| s.in_flight.is_none()) else {
            return Ok(Submission::Busy);
        };
        let device = &self.gpu.device;

        let needed = self.uniform_stride * zones.len() as u64;
        if self.uniforms.size() < needed {
            self.uniforms = uniform_buffer(device, needed);
        }

        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.clear_buffer(&set.colors, 0, None);
        for (i, draw) in zones.iter().enumerate() {
            let offset = i as u64 * self.uniform_stride;
            let uniform = ZoneUniform {
                world_to_uv: draw.zone.world_to_uv().to_cols_array_2d(),
                crop_min: draw.zone.crop.min.to_array(),
                crop_max: draw.zone.crop.max.to_array(),
                opacity: draw.zone.opacity,
                blend: match draw.zone.blend {
                    BlendMode::Over => 0,
                    BlendMode::Add => 1,
                },
                pixel_count: set.count,
                max_taps: self.max_taps.max(1),
            };
            self.gpu
                .queue
                .write_buffer(&self.uniforms, offset, bytemuck::bytes_of(&uniform));
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("sample"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: set.pixels.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: set.colors.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &self.uniforms,
                            offset,
                            size: wgpu::BufferSize::new(size_of::<ZoneUniform>() as u64),
                        }),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(&draw.source.view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::Sampler(&self.video_sampler),
                    },
                ],
            });
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(set.count.div_ceil(WORKGROUP_SIZE), 1, 1);
        }

        let size = set.colors.size();
        let buffer = slot
            .spare
            .take()
            .filter(|b| b.size() == size)
            .unwrap_or_else(|| {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("readback"),
                    size,
                    usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            });
        encoder.copy_buffer_to_buffer(&set.colors, 0, &buffer, 0, size);
        self.last_submission = Some(self.gpu.queue.submit([encoder.finish()]));

        let (sender, mapped) = mpsc::channel();
        buffer.map_async(wgpu::MapMode::Read, .., move |result| {
            // The receiver is gone if the sampler was dropped first.
            let _ = sender.send(result);
        });
        let frame = self.next_frame;
        self.next_frame += 1;
        slot.in_flight = Some(InFlight {
            frame,
            generation: set.generation,
            mapped,
            buffer,
        });
        Ok(Submission::Submitted(frame))
    }

    /// Returns the newest finished frame, if any, discarding older ones.
    pub fn poll_latest(&mut self) -> Result<Option<SampledFrame>, GpuError> {
        self.gpu.device.poll(wgpu::PollType::Poll)?;
        self.collect()
    }

    /// Like [`Self::poll_latest`], but waits for our submitted work to finish.
    /// Anything others have submitted since doesn't hold us up.
    pub fn wait_latest(&mut self) -> Result<Option<SampledFrame>, GpuError> {
        self.gpu.device.poll(wgpu::PollType::Wait {
            submission_index: self.last_submission.clone(),
            timeout: None,
        })?;
        self.collect()
    }

    fn collect(&mut self) -> Result<Option<SampledFrame>, GpuError> {
        let mut latest: Option<SampledFrame> = None;
        for slot in &mut self.slots {
            let Some(result) = slot
                .in_flight
                .as_ref()
                .and_then(|pending| pending.mapped.try_recv().ok())
            else {
                continue;
            };
            let Some(done) = slot.in_flight.take() else {
                continue;
            };
            result?;
            if latest.as_ref().is_none_or(|l| l.frame < done.frame) {
                let view = done.buffer.get_mapped_range(..)?;
                latest = Some(SampledFrame {
                    frame: done.frame,
                    generation: done.generation,
                    colors: bytemuck::pod_collect_to_vec(&view),
                });
            }
            done.buffer.unmap();
            slot.spare = Some(done.buffer);
        }
        Ok(latest)
    }
}

fn uniform_buffer(device: &wgpu::Device, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("zones"),
        size,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}
