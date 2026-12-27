//! A minimal Syphon sender, shared by the test and the example.

use std::ptr::NonNull;

use craptrix_core::Rgba8Image;
use objc2::{
    rc::{Retained, autoreleasepool},
    runtime::ProtocolObject,
};
use objc2_metal::{
    MTLCommandBuffer, MTLCommandQueue, MTLCreateSystemDefaultDevice, MTLDevice, MTLOrigin,
    MTLPixelFormat, MTLRegion, MTLSize, MTLTexture, MTLTextureDescriptor, MTLTextureUsage,
};
use syphon_core::SyphonServer;

pub struct Sender {
    server: SyphonServer,
    queue: Retained<ProtocolObject<dyn MTLCommandQueue>>,
    texture: Retained<ProtocolObject<dyn MTLTexture>>,
    size: (u32, u32),
}

impl Sender {
    pub fn new(name: &str, width: u32, height: u32) -> Self {
        let device = MTLCreateSystemDefaultDevice().expect("a Metal GPU");
        // SAFETY: a plain 2D description with no mipmaps.
        let descriptor = unsafe {
            MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
                MTLPixelFormat::BGRA8Unorm,
                width as usize,
                height as usize,
                false,
            )
        };
        descriptor.setUsage(MTLTextureUsage::ShaderRead);
        Self {
            server: SyphonServer::new(name, width, height).expect("a Syphon server"),
            queue: device.newCommandQueue().expect("a command queue"),
            texture: device
                .newTextureWithDescriptor(&descriptor)
                .expect("a texture"),
            size: (width, height),
        }
    }

    pub fn publish(&self, image: &Rgba8Image) {
        assert_eq!((image.width, image.height), self.size);
        let bgra: Vec<u8> = image
            .data
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [p[2], p[1], p[0], p[3]])
            .collect();
        let region = MTLRegion {
            origin: MTLOrigin { x: 0, y: 0, z: 0 },
            size: MTLSize {
                width: image.width as usize,
                height: image.height as usize,
                depth: 1,
            },
        };
        autoreleasepool(|_| {
            // SAFETY: `bgra` covers the whole region, and the wait below means
            // the GPU is never still reading when we next write.
            unsafe {
                self.texture
                    .replaceRegion_mipmapLevel_withBytes_bytesPerRow(
                        region,
                        0,
                        NonNull::from(bgra.as_slice()).cast(),
                        image.width as usize * 4,
                    );
            }
            let commands = self.queue.commandBuffer().expect("a command buffer");
            // SAFETY: both objects are alive and belong to the server's device.
            unsafe {
                self.server.publish_metal_texture(
                    Retained::as_ptr(&self.texture).cast_mut().cast(),
                    Retained::as_ptr(&commands).cast_mut().cast(),
                );
            }
            commands.commit();
            commands.waitUntilCompleted();
        });
    }
}
