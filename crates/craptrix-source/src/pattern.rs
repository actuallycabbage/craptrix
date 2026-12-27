use std::time::Instant;

use craptrix_core::{Rgba8Image, project::Look};
use craptrix_gpu::{GpuContext, Ingest, InputOptions, SourceTexture};

use crate::{FrameState, SourceError, VideoSource, target_for};

const WIDTH: u32 = 640;
const HEIGHT: u32 = 360;

/// A moving picture, for working without any video software running.
pub struct PatternSource {
    gpu: GpuContext,
    started: Instant,
    /// It goes all the way around, so moving it along never shows a seam.
    still: Rgba8Image,
    seconds_per_cycle: f32,
    target: Option<SourceTexture>,
}

impl PatternSource {
    pub fn new(gpu: &GpuContext, look: Look) -> Self {
        let (still, seconds_per_cycle) = match look {
            Look::Rainbow => (Rgba8Image::rainbow(WIDTH, HEIGHT, 0.0), 8.0),
            Look::Discs => (Rgba8Image::discs(WIDTH, HEIGHT), 24.0),
        };
        Self {
            gpu: gpu.clone(),
            started: Instant::now(),
            still,
            seconds_per_cycle,
            target: None,
        }
    }
}

impl VideoSource for PatternSource {
    fn update(&mut self, ingest: &Ingest) -> Result<FrameState, SourceError> {
        let phase = (self.started.elapsed().as_secs_f32() / self.seconds_per_cycle).fract();
        let mut image = self.still.clone();
        let gone = (phase * WIDTH as f32) as usize * 4;
        let (rows, _) = image.data.as_chunks_mut::<{ WIDTH as usize * 4 }>();
        for row in rows {
            row.rotate_left(gone);
        }
        let frame = self.gpu.upload(&image)?;
        let target = target_for(&mut self.target, ingest, WIDTH, HEIGHT)?;
        ingest.run(&frame, InputOptions::default(), target)?;
        Ok(FrameState::New)
    }

    fn texture(&self) -> Option<&SourceTexture> {
        self.target.as_ref()
    }
}
