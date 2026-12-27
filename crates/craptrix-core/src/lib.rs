//! Project files, the patch compiler, the scene model and the CPU reference
//! sampler. No GPU or platform-specific code lives here.
//!
//! World space is right-handed, in metres, with Z up.

pub mod address;
pub mod arrange;
pub mod dmx;
mod emitters;
pub mod image;
pub mod layout;
pub mod patch;
pub mod project;
pub mod reference;
pub mod scene;

pub use image::{LinearImage, Rgba8Image};
pub use scene::{BlendMode, Pixel, Rect, Zone};
