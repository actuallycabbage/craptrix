//! Video in, one averaged colour per fixture pixel out.
//!
//! [`Ingest`] turns a video frame into a linear-light mip chain, and
//! [`Sampler`] averages it over each pixel's footprint and reads it back.

mod context;
mod ingest;
mod preview;
mod sampler;

pub use context::{GpuContext, GpuError, VideoFrame};
pub use ingest::{Encoding, Ingest, InputOptions, SourceTexture};
pub use preview::{Preview, PreviewRenderer};
pub use sampler::{SampledFrame, Sampler, Submission, ZoneDraw};
