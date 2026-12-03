//! Matemáticas del motor.
//!
//! Usamos `glam` como implementación y lo reexportamos desde aquí. El resto
//! del motor depende solamente de `gn-math`, así que podemos cambiar la
//! implementación sin tocar los demás crates. No escribimos matemáticas
//! propias: `glam` está bien probado, es rápido y usa SIMD cuando puede.

pub use glam::*;

/// Alias de conveniencia: matrix/vector en column-major, igual que Vulkan.
pub type Mat4f = Mat4;
pub type Vec3f = Vec3;
pub type Vec4f = Vec4;
