//! UBO de cámara/escena (std140) y su verificación de layout.

use std::mem::{offset_of, size_of};

/// Cámara + luz por frame en vuelo. `#[repr(C)]` + `bytemuck::Pod`.
/// Layout std140: view@0, proj@64, view_proj@128, camera_pos@192,
/// light_dir@208, light_color@224, ambient_intensity@240, size 256.
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct CameraUniform {
    pub view: [f32; 16],
    pub proj: [f32; 16],
    pub view_proj: [f32; 16],
    pub camera_pos: [f32; 4],
    /// Dirección de propagación de la luz (mundo).
    pub light_dir: [f32; 4],
    /// Color lineal de la luz.
    pub light_color: [f32; 4],
    /// x=ambiente, y=intensidad, z=habilitada, w=padding.
    pub ambient_intensity: [f32; 4],
}

impl CameraUniform {
    pub const SIZE: usize = size_of::<Self>();
    pub const OFFSET_VIEW: usize = offset_of!(Self, view);
    pub const OFFSET_PROJ: usize = offset_of!(Self, proj);
    pub const OFFSET_VIEW_PROJ: usize = offset_of!(Self, view_proj);
    pub const OFFSET_CAMERA_POS: usize = offset_of!(Self, camera_pos);
    pub const OFFSET_LIGHT_DIR: usize = offset_of!(Self, light_dir);
    pub const OFFSET_LIGHT_COLOR: usize = offset_of!(Self, light_color);
    pub const OFFSET_AMBIENT_INTENSITY: usize = offset_of!(Self, ambient_intensity);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn std140_layout_matches_shader() {
        assert_eq!(CameraUniform::SIZE, 256);
        assert_eq!(CameraUniform::OFFSET_VIEW, 0);
        assert_eq!(CameraUniform::OFFSET_PROJ, 64);
        assert_eq!(CameraUniform::OFFSET_VIEW_PROJ, 128);
        assert_eq!(CameraUniform::OFFSET_CAMERA_POS, 192);
        assert_eq!(CameraUniform::OFFSET_LIGHT_DIR, 208);
        assert_eq!(CameraUniform::OFFSET_LIGHT_COLOR, 224);
        assert_eq!(CameraUniform::OFFSET_AMBIENT_INTENSITY, 240);
        for offset in [
            CameraUniform::OFFSET_VIEW,
            CameraUniform::OFFSET_PROJ,
            CameraUniform::OFFSET_VIEW_PROJ,
            CameraUniform::OFFSET_CAMERA_POS,
            CameraUniform::OFFSET_LIGHT_DIR,
            CameraUniform::OFFSET_LIGHT_COLOR,
            CameraUniform::OFFSET_AMBIENT_INTENSITY,
        ] {
            assert_eq!(offset % 16, 0);
        }
    }
}
