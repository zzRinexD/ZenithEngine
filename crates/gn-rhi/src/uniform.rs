//! UBO de cámara/escena (std140) y su verificación de layout.

use std::mem::{offset_of, size_of};

/// Cámara por frame en vuelo. `#[repr(C)]` + `bytemuck::Pod`.
/// Layout std140 esperado: view@0, proj@64, view_proj@128, camera_pos@192, size 208.
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct CameraUniform {
    pub view: [f32; 16],
    pub proj: [f32; 16],
    pub view_proj: [f32; 16],
    pub camera_pos: [f32; 4],
}

impl CameraUniform {
    pub const SIZE: usize = size_of::<Self>();
    pub const OFFSET_VIEW: usize = offset_of!(Self, view);
    pub const OFFSET_PROJ: usize = offset_of!(Self, proj);
    pub const OFFSET_VIEW_PROJ: usize = offset_of!(Self, view_proj);
    pub const OFFSET_CAMERA_POS: usize = offset_of!(Self, camera_pos);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn std140_layout_matches_shader() {
        assert_eq!(CameraUniform::SIZE, 208);
        assert_eq!(CameraUniform::OFFSET_VIEW, 0);
        assert_eq!(CameraUniform::OFFSET_PROJ, 64);
        assert_eq!(CameraUniform::OFFSET_VIEW_PROJ, 128);
        assert_eq!(CameraUniform::OFFSET_CAMERA_POS, 192);
        // Alineamiento de 16 bytes en todos los campos.
        for offset in [
            CameraUniform::OFFSET_VIEW,
            CameraUniform::OFFSET_PROJ,
            CameraUniform::OFFSET_VIEW_PROJ,
            CameraUniform::OFFSET_CAMERA_POS,
        ] {
            assert_eq!(offset % 16, 0);
        }
    }
}
