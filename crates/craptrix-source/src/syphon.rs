//! Syphon input for macOS.
//!
//! Syphon learns about senders through the main thread's event loop. A windowed
//! app already runs one; anything else must call [`run_main_loop`] regularly.

use std::time::{Duration, Instant};

use craptrix_gpu::{GpuContext, Ingest, InputOptions, SourceTexture};
use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_core_foundation::{CFRunLoop, kCFRunLoopDefaultMode};
use objc2_metal::{MTLPixelFormat, MTLResource, MTLTexture, MTLTextureType};
use syphon_core::{Frame, SyphonClient, SyphonServerDirectory};
use wgpu::hal::{CopyExtent, api::Metal, metal};

pub use syphon_core::ServerInfo;

use crate::{FrameState, SourceError, VideoSource, target_for};

const RETRY_INTERVAL: Duration = Duration::from_millis(500);
/// How long a sender must be silent before a newer namesake can replace it.
const STALL_TIME: Duration = Duration::from_secs(1);

/// Every sender known right now. The first call only asks senders to announce
/// themselves, so expect nothing until the main loop has run for a moment.
pub fn servers() -> Vec<ServerInfo> {
    SyphonServerDirectory::servers()
}

/// Handles main-thread events for `duration`. Call from the main thread.
pub fn run_main_loop(duration: Duration) {
    let end = Instant::now() + duration;
    loop {
        let left = end.saturating_duration_since(Instant::now());
        // SAFETY: reading an immutable constant provided by the OS.
        let mode = unsafe { kCFRunLoopDefaultMode };
        CFRunLoop::run_in_mode(mode, left.as_secs_f64(), false);
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return;
        }
        // With nothing registered yet the loop returns at once; don't spin.
        std::thread::sleep(left.min(Duration::from_millis(5)));
    }
}

/// Follows a sender by name, reconnecting if it goes away and comes back.
///
/// A sender that crashes never says goodbye: Syphon keeps listing it, and the
/// connection still claims to be valid. Silence alone proves nothing either,
/// since a paused sender is silent too. So a silent sender is only dropped once
/// another with the same names has appeared since we connected.
pub struct SyphonSource {
    gpu: GpuContext,
    /// Matches a server name or an application name. `None` takes any sender.
    wanted: Option<String>,
    pub options: InputOptions,
    client: Option<SyphonClient>,
    next_attempt: Instant,
    last_frame: Instant,
    /// Senders that were already listed when we connected.
    known: Vec<String>,
    target: Option<SourceTexture>,
}

impl SyphonSource {
    pub fn new(gpu: &GpuContext, wanted: Option<String>, options: InputOptions) -> Self {
        Self {
            gpu: gpu.clone(),
            wanted,
            options,
            client: None,
            next_attempt: Instant::now(),
            last_frame: Instant::now(),
            known: Vec::new(),
            target: None,
        }
    }

    pub fn server(&self) -> Option<&ServerInfo> {
        self.client.as_ref().map(SyphonClient::server_info)
    }

    /// Limits how often we go through the list of senders.
    fn may_search(&mut self) -> bool {
        let now = Instant::now();
        let due = now >= self.next_attempt;
        if due {
            self.next_attempt = now + RETRY_INTERVAL;
        }
        due
    }

    fn was_replaced(&mut self) -> bool {
        if self.last_frame.elapsed() < STALL_TIME || !self.may_search() {
            return false;
        }
        let Some(current) = self.server() else {
            return false;
        };
        servers().iter().any(|server| {
            server.name == current.name
                && server.app_name == current.app_name
                && !self.known.contains(&server.uuid)
        })
    }

    fn connect(&mut self) -> Option<SyphonClient> {
        let servers = servers();
        // The last match is the newest; earlier ones may have crashed.
        let found = servers.iter().rfind(|server| {
            self.wanted
                .as_ref()
                .is_none_or(|name| server.name == *name || server.app_name == *name)
        })?;
        self.known = servers.iter().map(|server| server.uuid.clone()).collect();
        self.last_frame = Instant::now();
        // A sender can vanish between being listed and connected to. That is
        // no different from not finding it, so just try again later.
        SyphonClient::connect_by_info(found).ok()
    }
}

impl VideoSource for SyphonSource {
    fn update(&mut self, ingest: &Ingest) -> Result<FrameState, SourceError> {
        if self.client.as_ref().is_some_and(|c| !c.is_connected()) {
            self.client = None;
        }
        if self.was_replaced() || (self.client.is_none() && self.may_search()) {
            self.client = self.connect();
        }
        let Some(client) = &self.client else {
            return Ok(FrameState::Disconnected);
        };
        let Some(frame) = client.try_receive()? else {
            return Ok(FrameState::Unchanged);
        };
        self.last_frame = Instant::now();
        let (width, height) = (frame.width, frame.height);
        let input = import(&self.gpu.device, frame)?;
        let target = target_for(&mut self.target, ingest, width, height)?;
        ingest.run(&input, self.options, target)?;
        Ok(FrameState::New)
    }

    fn texture(&self) -> Option<&SourceTexture> {
        self.target.as_ref()
    }
}

/// Wraps Syphon's shared texture as a wgpu texture without copying it.
///
/// Reading it from wgpu's own queue is what keeps this simple: a blit on some
/// other Metal queue would need explicit fences to be ordered with our work.
fn import(device: &wgpu::Device, frame: Frame) -> Result<wgpu::Texture, SourceError> {
    let unsupported = |what: &str| SourceError::Unsupported(what.to_owned());
    let pointer = frame
        .metal_texture_ptr()
        .cast::<ProtocolObject<dyn MTLTexture>>();
    // SAFETY: `frame` holds a live id<MTLTexture>, and we add our own retain.
    let raw = unsafe { Retained::retain(pointer) }
        .ok_or_else(|| unsupported("Syphon returned an empty frame"))?;

    // Syphon always uses the system default GPU. On Macs with more than one,
    // wgpu may have picked another, and the texture would be unusable there.
    {
        // SAFETY: the device is only borrowed for the comparison.
        let hal = unsafe { device.as_hal::<Metal>() }
            .ok_or_else(|| unsupported("Syphon needs wgpu's Metal backend"))?;
        if Retained::as_ptr(hal.raw_device()) != Retained::as_ptr(&raw.device()) {
            return Err(unsupported(
                "Syphon and craptrix are using different GPUs on this Mac",
            ));
        }
    }

    let format = match raw.pixelFormat() {
        MTLPixelFormat::BGRA8Unorm => wgpu::TextureFormat::Bgra8Unorm,
        MTLPixelFormat::RGBA8Unorm => wgpu::TextureFormat::Rgba8Unorm,
        MTLPixelFormat::RGBA16Float => wgpu::TextureFormat::Rgba16Float,
        other => {
            return Err(SourceError::Unsupported(format!(
                "Syphon sent an unsupported pixel format ({other:?})"
            )));
        }
    };
    let (width, height) = (frame.width, frame.height);
    // SAFETY: the texture is a live 2D, single-level texture on this device
    // with this format and size. Keeping `frame` in the drop callback holds
    // on to the shared surface until the GPU has finished with it.
    unsafe {
        let texture = metal::Device::texture_from_raw(
            raw,
            format,
            MTLTextureType::Type2D,
            1,
            1,
            CopyExtent {
                width,
                height,
                depth: 1,
            },
            Some(Box::new(move || drop(frame))),
        );
        Ok(device.create_texture_from_hal::<Metal>(
            texture,
            &wgpu::TextureDescriptor {
                label: Some("syphon frame"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            wgpu::TextureUses::RESOURCE,
        ))
    }
}
