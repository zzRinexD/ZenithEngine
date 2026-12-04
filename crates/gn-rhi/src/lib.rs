//! Interfaz de hardware de render sobre Vulkan.
//!
//! Todo el código `unsafe` del motor está confinado a este crate.

mod allocator;
mod context;
mod depth;
mod error;
mod renderer;
mod uniform;

pub mod pipeline;
pub mod shader_compile;

pub use allocator::{GpuAllocator, GpuBuffer};
pub use context::{Context, GpuInfo, HeapInfo};
pub use depth::{DepthImage, choose_depth_format, create_depth, destroy_depth};
pub use error::RhiError;
pub use pipeline::{CubePipeline, PushConstants, Vertex, cube_indices, cube_vertices};
pub use renderer::{CapturedImage, Renderer};
pub use uniform::CameraUniform;

/// Resultado de las operaciones del RHI.
pub type Result<T> = std::result::Result<T, RhiError>;
