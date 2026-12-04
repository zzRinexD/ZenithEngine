//! Interfaz de hardware de render sobre Vulkan.
//!
//! Todo el código `unsafe` del motor está confinado a este crate.

mod allocator;
mod context;
mod error;
mod renderer;

pub mod pipeline;
pub mod shader_compile;

pub use allocator::{GpuAllocator, GpuBuffer};
pub use context::{Context, GpuInfo, HeapInfo};
pub use error::RhiError;
pub use pipeline::{TRIANGLE_VERTICES, TrianglePipeline, Vertex};
pub use renderer::{CapturedImage, Renderer};

/// Resultado de las operaciones del RHI.
pub type Result<T> = std::result::Result<T, RhiError>;
