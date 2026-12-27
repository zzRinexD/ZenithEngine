//! Descriptor compartido de una textura comprimida en bloques (BC1/BC3/BC7).
//!
//! Vive en `gn-core` para que `gn-assets` (productor) y `gn-rhi`
//! (consumidor) compartan el mismo tipo sin dependencia circular.

/// Formato de compresión de bloques de la textura.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompressedTextureFormat {
    /// BC1 (DXT1): 8 bytes por bloque 4x4, para texturas opacas.
    Bc1Srgb,
    /// BC3 (DXT5): 16 bytes por bloque 4x4, alpha por gradiente.
    Bc3Srgb,
    /// BC7: 16 bytes por bloque 4x4, alta calidad con alpha.
    Bc7Srgb,
}

/// Un nivel de mipmap comprimido.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompressedMip {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

/// Textura comprimida lista para subir a la GPU.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompressedTextureData {
    pub width: u32,
    pub height: u32,
    pub format: CompressedTextureFormat,
    pub mips: Vec<CompressedMip>,
}