//! Interfaz de hardware de render sobre Vulkan.
//!
//! Todo el código `unsafe` del motor está confinado a este crate.

mod context;
mod error;
mod renderer;

pub use context::{Context, GpuInfo, HeapInfo};
pub use error::RhiError;
pub use renderer::Renderer;

/// Resultado de las operaciones del RHI.
pub type Result<T> = std::result::Result<T, RhiError>;
