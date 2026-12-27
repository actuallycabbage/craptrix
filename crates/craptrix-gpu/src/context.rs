use craptrix_core::Rgba8Image;

#[derive(Debug, thiserror::Error)]
pub enum GpuError {
    #[error("no usable GPU: {0}")]
    Adapter(#[from] wgpu::RequestAdapterError),
    #[error("could not open the GPU: {0}")]
    Device(#[from] wgpu::RequestDeviceError),
    #[error("GPU wait failed: {0}")]
    Poll(#[from] wgpu::PollError),
    #[error("could not map a readback buffer: {0}")]
    Map(#[from] wgpu::BufferAsyncError),
    #[error("could not read a mapped buffer: {0}")]
    MapRange(#[from] wgpu::MapRangeError),
    #[error("{width}x{height} video is empty or exceeds this GPU's limit of {limit}")]
    TextureSize { width: u32, height: u32, limit: u32 },
    #[error("the video frame is {input:?} but its target is {target:?}")]
    SizeMismatch {
        input: (u32, u32),
        target: (u32, u32),
    },
    #[error("{count} fixture pixels exceeds this GPU's limit of {limit}")]
    TooManyPixels { count: usize, limit: usize },
    #[error("no fixture pixels have been set")]
    NoPixels,
}

/// Cheap to clone; clones share the same device.
#[derive(Clone, Debug)]
pub struct GpuContext {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
}

impl GpuContext {
    /// Opens the fastest GPU without needing a window.
    pub fn headless() -> Result<Self, GpuError> {
        pollster::block_on(async {
            let instance =
                wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
            let adapter = instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::HighPerformance,
                    ..Default::default()
                })
                .await?;
            let (device, queue) = adapter
                .request_device(&wgpu::DeviceDescriptor {
                    label: Some("craptrix"),
                    ..Default::default()
                })
                .await?;
            Ok(Self {
                instance,
                adapter,
                device,
                queue,
            })
        })
    }

    pub(crate) fn check_texture_size(&self, width: u32, height: u32) -> Result<(), GpuError> {
        let limit = self.device.limits().max_texture_dimension_2d;
        if width == 0 || height == 0 || width.max(height) > limit {
            return Err(GpuError::TextureSize {
                width,
                height,
                limit,
            });
        }
        Ok(())
    }

    /// Uploads an image as an ordinary 8-bit video frame.
    pub fn upload(&self, image: &Rgba8Image) -> Result<wgpu::Texture, GpuError> {
        let mut texture = None;
        self.upload_into(
            &mut texture,
            &VideoFrame {
                width: image.width,
                height: image.height,
                bytes_per_row: image.width * 4,
                format: wgpu::TextureFormat::Rgba8Unorm,
                data: &image.data,
            },
        )
        .cloned()
    }

    /// Uploads a frame, reallocating `texture` only when its kind changes.
    pub fn upload_into<'a>(
        &self,
        texture: &'a mut Option<wgpu::Texture>,
        frame: &VideoFrame,
    ) -> Result<&'a wgpu::Texture, GpuError> {
        self.check_texture_size(frame.width, frame.height)?;
        let size = wgpu::Extent3d {
            width: frame.width,
            height: frame.height,
            depth_or_array_layers: 1,
        };
        let existing = texture
            .take()
            .filter(|t| t.size() == size && t.format() == frame.format);
        let texture = texture.insert(existing.unwrap_or_else(|| {
            self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("uploaded frame"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: frame.format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            })
        }));
        self.queue.write_texture(
            texture.as_image_copy(),
            frame.data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(frame.bytes_per_row),
                rows_per_image: None,
            },
            size,
        );
        // Starts the copy now, not when someone next needs the GPU.
        self.queue.submit([]);
        Ok(texture)
    }
}

/// A video frame in ordinary memory.
pub struct VideoFrame<'a> {
    pub width: u32,
    pub height: u32,
    pub bytes_per_row: u32,
    pub format: wgpu::TextureFormat,
    pub data: &'a [u8],
}
