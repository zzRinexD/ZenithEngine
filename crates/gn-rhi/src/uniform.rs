//! UBO de cámara/escena (std140) y su verificación de layout.

use std::mem::{offset_of, size_of};

/// Máximo de luces direccionales que suma el shader (4e, D105): el
/// array fijo del UBO. Con más luces en la llamada se usan las
/// primeras 8 y el renderer avisa una vez en el log.
pub const MAX_LIGHTS: usize = 8;
/// Máximo de luces que proyectan sombra a la vez (4e revisión,
/// D105): cada una tiene su propio mapa de 4096² (un slot por luz,
/// dos imágenes por slot, una por frame en vuelo). De las marcadas
/// proyectan las 4 primeras; el renderer avisa una vez por racha.
pub const MAX_SHADOW_LIGHTS: usize = 4;

/// Luz empaquetada para el Storage Buffer dinámico (D147, subhito 1:
/// preparación). Layout std430 (16 bytes por vec4, 64 B por luz).
/// Misma información que los 4 arrays del UBO, pero en un único
/// struct para el SSBO. En subhito 2 se usará como `var<storage, read>`.
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct GpuLight {
    /// Dirección de propagación (mundo); w = slot de sombra o -1.
    pub dir: [f32; 4],
    /// Color lineal; w = intensidad.
    pub color: [f32; 4],
    /// Posición en mundo; w = tipo (0 dir, 1 punto, 2 foco, 3 área).
    pub pos: [f32; 4],
    /// x=alcance, y=cos interno, z=cos externo, w=lado área.
    pub params: [f32; 4],
}

/// Cámara + luces + sombras por frame en vuelo. `#[repr(C)]` + `bytemuck::Pod`.
/// Layout std140: view@0, proj@64, view_proj@128, camera_pos@192,
/// lights_dir@208 (8 vec4, w=slot de sombra o -1), lights_color@336
/// (8 vec4, w=intensidad), lights_pos@464 (8 vec4, w=tipo de luz),
/// lights_params@592 (8 vec4), ambient_intensity@720, ambient_sky@736,
/// ambient_ground@752, light_view_projs@768 (4 mat4, una por luz con
/// sombra), shadow_params@1024 (4 vec4: clip por mundo o escala negativa de
/// perspectiva, bias base, bias de pendiente y texel en mundo, por slot),
/// shadow_pcf@1088, exposure@1104, size 1120.
/// (4e: el UBO era de 352 B con una sola luz y una sola matriz;
/// ver D105.)
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct CameraUniform {
    pub view: [f32; 16],
    pub proj: [f32; 16],
    pub view_proj: [f32; 16],
    pub camera_pos: [f32; 4],
    /// Direcciones de propagación de las luces (mundo); solo valen
    /// las primeras `ambient_intensity.y`. `w` = slot de sombra de
    /// esta luz (0..MAX_SHADOW_LIGHTS) o -1 si no proyecta.
    pub lights_dir: [[f32; 4]; MAX_LIGHTS],
    /// Color lineal de cada luz; `w` = su intensidad.
    pub lights_color: [[f32; 4]; MAX_LIGHTS],
    /// Posición en mundo de cada luz; `w` = tipo (0 direccional,
    /// 1 punto, 2 foco, 3 área).
    pub lights_pos: [[f32; 4]; MAX_LIGHTS],
    /// Por luz: x=alcance, y=cos(ángulo interior), z=cos(ángulo
    /// exterior), w=lado del cuadrado de la luz de área.
    pub lights_params: [[f32; 4]; MAX_LIGHTS],
    /// x=ambiente (una sola vez, D105), y=número de luces,
    /// z=iluminación habilitada (1 si hay luces), w=número de luces
    /// con sombra asignadas (informativo; el shader decide por slot).
    pub ambient_intensity: [f32; 4],
    /// Color lineal del hemisferio cielo (xyz) para el ambiente hemisférico;
    /// w reservado.
    pub ambient_sky: [f32; 4],
    /// Color lineal del hemisferio suelo (xyz); w reservado.
    pub ambient_ground: [f32; 4],
    /// Vista-proyección ortográfica de cada luz con sombra, por slot
    /// (D75/D105); identidad en los slots sin uso.
    pub light_view_projs: [[f32; 16]; MAX_SHADOW_LIGHTS],
    /// Por slot: x=unidades de clip por unidad de mundo (0 = slot sin
    /// uso o sombras apagadas), y=bias base en mundo, z=bias de
    /// pendiente en mundo, w=tamaño del texel en mundo.
    pub shadow_params: [[f32; 4]; MAX_SHADOW_LIGHTS],
    /// x=radio PCF (0..3), y=1/4096 (texel en uv), z=tamaño del texel en
    /// mundo, w=reservado (D76).
    pub shadow_pcf: [f32; 4],
    /// Exposición de la cámara (multiplicador lineal aplicado antes del
    /// tonemap en el pase de post). x=exposure, resto reservado.
    pub exposure: [f32; 4],
}

impl CameraUniform {
    pub const SIZE: usize = size_of::<Self>();
    pub const OFFSET_VIEW: usize = offset_of!(Self, view);
    pub const OFFSET_PROJ: usize = offset_of!(Self, proj);
    pub const OFFSET_VIEW_PROJ: usize = offset_of!(Self, view_proj);
    pub const OFFSET_CAMERA_POS: usize = offset_of!(Self, camera_pos);
    pub const OFFSET_LIGHT_DIR: usize = offset_of!(Self, lights_dir);
    pub const OFFSET_LIGHT_COLOR: usize = offset_of!(Self, lights_color);
    pub const OFFSET_LIGHT_POS: usize = offset_of!(Self, lights_pos);
    pub const OFFSET_LIGHT_PARAMS: usize = offset_of!(Self, lights_params);
    pub const OFFSET_AMBIENT_INTENSITY: usize = offset_of!(Self, ambient_intensity);
    pub const OFFSET_AMBIENT_SKY: usize = offset_of!(Self, ambient_sky);
    pub const OFFSET_AMBIENT_GROUND: usize = offset_of!(Self, ambient_ground);
    pub const OFFSET_LIGHT_VIEW_PROJ: usize = offset_of!(Self, light_view_projs);
    pub const OFFSET_SHADOW_PARAMS: usize = offset_of!(Self, shadow_params);
    pub const OFFSET_SHADOW_PCF: usize = offset_of!(Self, shadow_pcf);
    pub const OFFSET_EXPOSURE: usize = offset_of!(Self, exposure);
}

/// Uniform de material para el bind group PBR (D155).
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct MaterialUniform {
    pub base_color_factor: [f32; 4],
    pub metallic_factor: f32,
    pub roughness_factor: f32,
    pub normal_scale: f32,
    pub occlusion_strength: f32,
    /// xyz = factor de emisión glTF × intensidad; w = pbr_enabled (no se lee).
    pub emissive_factor: [f32; 4],
    /// xyz = factor especular (F0); w = modo: 0 metallic/roughness, 1 spec/gloss.
    pub specular_factor: [f32; 4],
    pub glossiness_factor: f32,
    pub padding: [f32; 3],
}

impl MaterialUniform {
    pub const SIZE: usize = std::mem::size_of::<Self>();
    pub const OFFSET_EMISSIVE_FACTOR: usize = offset_of!(Self, emissive_factor);
    pub const OFFSET_SPECULAR_FACTOR: usize = offset_of!(Self, specular_factor);
    pub const OFFSET_GLOSSINESS_FACTOR: usize = offset_of!(Self, glossiness_factor);
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn material_uniform_std140_layout_matches_shader() {
        // 80 B: tres vec4 (base, emissive, specular) + cinco f32 y relleno de 3.
        // El shader declara specular_factor y glossiness_factor tras emissive.
        assert_eq!(MaterialUniform::SIZE, 80);
        assert_eq!(MaterialUniform::OFFSET_EMISSIVE_FACTOR, 32);
        assert_eq!(MaterialUniform::OFFSET_SPECULAR_FACTOR, 48);
        assert_eq!(MaterialUniform::OFFSET_GLOSSINESS_FACTOR, 64);
        assert_eq!(std::mem::offset_of!(MaterialUniform, padding), 68);
    }

    #[test]
    fn std140_layout_matches_shader() {
        // 4e (D105) + tipos de luz: los arrays desplazan lo que va detrás;
        // el orden y el tamaño son el contrato con triangle.wgsl.
        assert_eq!(CameraUniform::SIZE, 1120);
        assert_eq!(CameraUniform::OFFSET_VIEW, 0);
        assert_eq!(CameraUniform::OFFSET_PROJ, 64);
        assert_eq!(CameraUniform::OFFSET_VIEW_PROJ, 128);
        assert_eq!(CameraUniform::OFFSET_CAMERA_POS, 192);
        assert_eq!(CameraUniform::OFFSET_LIGHT_DIR, 208);
        assert_eq!(CameraUniform::OFFSET_LIGHT_COLOR, 336);
        assert_eq!(CameraUniform::OFFSET_LIGHT_POS, 464);
        assert_eq!(CameraUniform::OFFSET_LIGHT_PARAMS, 592);
        assert_eq!(CameraUniform::OFFSET_AMBIENT_INTENSITY, 720);
        assert_eq!(CameraUniform::OFFSET_AMBIENT_SKY, 736);
        assert_eq!(CameraUniform::OFFSET_AMBIENT_GROUND, 752);
        assert_eq!(CameraUniform::OFFSET_LIGHT_VIEW_PROJ, 768);
        assert_eq!(CameraUniform::OFFSET_SHADOW_PARAMS, 1024);
        assert_eq!(CameraUniform::OFFSET_SHADOW_PCF, 1088);
        assert_eq!(CameraUniform::OFFSET_EXPOSURE, 1104);
        for offset in [
            CameraUniform::OFFSET_VIEW,
            CameraUniform::OFFSET_PROJ,
            CameraUniform::OFFSET_VIEW_PROJ,
            CameraUniform::OFFSET_CAMERA_POS,
            CameraUniform::OFFSET_LIGHT_DIR,
            CameraUniform::OFFSET_LIGHT_COLOR,
            CameraUniform::OFFSET_LIGHT_POS,
            CameraUniform::OFFSET_LIGHT_PARAMS,
            CameraUniform::OFFSET_AMBIENT_INTENSITY,
            CameraUniform::OFFSET_AMBIENT_SKY,
            CameraUniform::OFFSET_AMBIENT_GROUND,
            CameraUniform::OFFSET_LIGHT_VIEW_PROJ,
            CameraUniform::OFFSET_SHADOW_PARAMS,
            CameraUniform::OFFSET_SHADOW_PCF,
            CameraUniform::OFFSET_EXPOSURE,
        ] {
            assert_eq!(offset % 16, 0);
        }
    }
}
