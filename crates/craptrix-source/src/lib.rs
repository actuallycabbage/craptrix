//! Live video inputs.

pub mod ndi;
mod pattern;
#[cfg(target_os = "macos")]
pub mod syphon;

use craptrix_gpu::{GpuError, Ingest, SourceTexture};

pub use ndi::NdiSource;
pub use pattern::PatternSource;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameState {
    New,
    Unchanged,
    /// Nothing is sending. The last frame, if any, is still available.
    Disconnected,
}

#[derive(Debug, thiserror::Error)]
pub enum SourceError {
    #[error(transparent)]
    Gpu(#[from] GpuError),
    #[cfg(target_os = "macos")]
    #[error("Syphon: {0}")]
    Syphon(#[from] syphon_core::SyphonError),
    #[error("{0}")]
    Unsupported(String),
}

pub trait VideoSource: Send {
    /// Takes in the newest frame if there is one. Never waits for the sender.
    fn update(&mut self, ingest: &Ingest) -> Result<FrameState, SourceError>;

    /// The latest frame. Replaced by a new texture if the sender resizes.
    fn texture(&self) -> Option<&SourceTexture>;
}

/// Reallocates `target` only when the frame size changes.
fn target_for<'a>(
    target: &'a mut Option<SourceTexture>,
    ingest: &Ingest,
    width: u32,
    height: u32,
) -> Result<&'a SourceTexture, GpuError> {
    let fresh = match target.take() {
        Some(existing) if existing.size() == (width, height) => existing,
        _ => ingest.create_target(width, height)?,
    };
    Ok(target.insert(fresh))
}
