//! Interfaz de hardware de render sobre Vulkan.
//!
//! Todo el código `unsafe` del motor está confinado a este crate.

mod allocator;
mod context;
mod depth;
mod error;
mod renderer;
mod texture;
mod uniform;

pub mod pipeline;
pub mod shader_compile;

pub use allocator::{GpuAllocator, GpuBuffer};
pub use context::{Context, GpuInfo, HeapInfo};
pub use depth::{DepthImage, choose_depth_format, create_depth, destroy_depth};
pub use error::RhiError;
pub use pipeline::{CubePipeline, PushConstants, Vertex, cube_indices, cube_vertices};
pub use renderer::{CapturedImage, Renderer};
pub use texture::{
    Texture, create_sampler, create_texture, destroy_texture, mip_level_count, procedural_pixels,
    supports_linear_blit,
};
pub use uniform::CameraUniform;

/// Resultado de las operaciones del RHI.
pub type Result<T> = std::result::Result<T, RhiError>;
