//! UBO de cámara/escena (std140) y su verificación de layout.

use std::mem::{offset_of, size_of};

/// Máximo de luces direccionales que suma el shader (4e, D105): el
/// array fijo del UBO. Con más luces en la llamada se usan las
/// primeras 8 y el renderer avisa una vez en el log.
pub const MAX_DIRECTIONAL_LIGHTS: usize = 8;

/// Cámara + luz + sombras por frame en vuelo. `#[repr(C)]` + `bytemuck::Pod`.
/// Layout std140: view@0, proj@64, view_proj@128, camera_pos@192,
/// lights_dir@208 (8 vec4), lights_color@336 (8 vec4, w=intensidad),
/// ambient_intensity@464, light_view_proj@480, shadow_params@544,
/// shadow_pcf@560, size 576. (4e: antes había una sola luz en
/// 208/224 y el UBO medía 352 B; ver D105.)
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct CameraUniform {
    pub view: [f32; 16],
    pub proj: [f32; 16],
    pub view_proj: [f32; 16],
    pub camera_pos: [f32; 4],
    /// Direcciones de propagación de las luces (mundo); solo valen
    /// las primeras `ambient_intensity.y`.
    pub lights_dir: [[f32; 4]; MAX_DIRECTIONAL_LIGHTS],
    /// Color lineal de cada luz; `w` = su intensidad.
    pub lights_color: [[f32; 4]; MAX_DIRECTIONAL_LIGHTS],
    /// x=ambiente (una sola vez, D105), y=número de luces,
    /// z=iluminación habilitada (1 si hay luces), w=índice de la luz
    /// con sombra (-1 si ninguna; el shader manda con shadow_params.x).
    pub ambient_intensity: [f32; 4],
    /// Vista-proyección ortográfica de la luz con sombra (D75);
    /// identidad sin luz con sombra.
    pub light_view_proj: [f32; 16],
    /// x=usar sombras (0/1), y=unidades de clip por unidad de mundo,
    /// z=bias base en mundo, w=bias de pendiente en mundo.
    pub shadow_params: [f32; 4],
    /// x=radio PCF (0..3), y=1/4096 (texel en uv), z=tamaño del texel en
    /// mundo, w=reservado (D76).
    pub shadow_pcf: [f32; 4],
}

impl CameraUniform {
    pub const SIZE: usize = size_of::<Self>();
    pub const OFFSET_VIEW: usize = offset_of!(Self, view);
    pub const OFFSET_PROJ: usize = offset_of!(Self, proj);
    pub const OFFSET_VIEW_PROJ: usize = offset_of!(Self, view_proj);
    pub const OFFSET_CAMERA_POS: usize = offset_of!(Self, camera_pos);
    pub const OFFSET_LIGHT_DIR: usize = offset_of!(Self, lights_dir);
    pub const OFFSET_LIGHT_COLOR: usize = offset_of!(Self, lights_color);
    pub const OFFSET_AMBIENT_INTENSITY: usize = offset_of!(Self, ambient_intensity);
    pub const OFFSET_LIGHT_VIEW_PROJ: usize = offset_of!(Self, light_view_proj);
    pub const OFFSET_SHADOW_PARAMS: usize = offset_of!(Self, shadow_params);
    pub const OFFSET_SHADOW_PCF: usize = offset_of!(Self, shadow_pcf);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn std140_layout_matches_shader() {
        // 4e (D105): el array de 8 luces desplaza lo que va detrás;
        // el orden y el tamaño son el contrato con triangle.wgsl.
        assert_eq!(CameraUniform::SIZE, 576);
        assert_eq!(CameraUniform::OFFSET_VIEW, 0);
        assert_eq!(CameraUniform::OFFSET_PROJ, 64);
        assert_eq!(CameraUniform::OFFSET_VIEW_PROJ, 128);
        assert_eq!(CameraUniform::OFFSET_CAMERA_POS, 192);
        assert_eq!(CameraUniform::OFFSET_LIGHT_DIR, 208);
        assert_eq!(CameraUniform::OFFSET_LIGHT_COLOR, 336);
        assert_eq!(CameraUniform::OFFSET_AMBIENT_INTENSITY, 464);
        assert_eq!(CameraUniform::OFFSET_LIGHT_VIEW_PROJ, 480);
        assert_eq!(CameraUniform::OFFSET_SHADOW_PARAMS, 544);
        assert_eq!(CameraUniform::OFFSET_SHADOW_PCF, 560);
        for offset in [
            CameraUniform::OFFSET_VIEW,
            CameraUniform::OFFSET_PROJ,
            CameraUniform::OFFSET_VIEW_PROJ,
            CameraUniform::OFFSET_CAMERA_POS,
            CameraUniform::OFFSET_LIGHT_DIR,
            CameraUniform::OFFSET_LIGHT_COLOR,
            CameraUniform::OFFSET_AMBIENT_INTENSITY,
            CameraUniform::OFFSET_LIGHT_VIEW_PROJ,
            CameraUniform::OFFSET_SHADOW_PARAMS,
            CameraUniform::OFFSET_SHADOW_PCF,
        ] {
            assert_eq!(offset % 16, 0);
        }
    }
}
