//! Mapa de sombras de la luz direccional (4c.1).
//!
//! Un solo mapa de 4096² D32_SFLOAT, proyección ortográfica ajustada a la caja
//! envolvente de la escena y redibujado cada frame. En 4c.1 solo se escribe el
//! pase de profundidad desde la luz: todavía NO se muestrea en el shader
//! principal (eso llega en 4c.2).

use std::slice;

use ash::vk;
use gn_log::warn;
use gn_math::{Mat4, Vec3};

use crate::{Context, Result, RhiError};

/// Lado del mapa de sombras (potencia de 2, un solo mapa sin cascadas).
pub const SHADOW_MAP_SIZE: u32 = 4096;

/// Bias base del muestreo de sombras, en unidades de mundo (D75).
pub const SHADOW_BIAS_BASE: f32 = 0.01;
/// Bias extra por pendiente (por unidad de `tanθ`, acotado a 2), en mundo.
/// Total = `BASE + SLOPE * min(tanθ, 2)` ≤ 0.05 en unidades de mundo.
pub const SHADOW_BIAS_SLOPE: f32 = 0.02;

/// Caja envolvente alineada a los ejes del mundo.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aabb {
    pub min: Vec3,
    pub max: Vec3,
}

impl Aabb {
    /// Caja que contiene todos los puntos finitos. `None` si no queda ninguno.
    pub fn from_points(points: impl IntoIterator<Item = Vec3>) -> Option<Self> {
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        let mut any = false;
        for point in points {
            if !point.is_finite() {
                continue;
            }
            min = min.min(point);
            max = max.max(point);
            any = true;
        }
        any.then_some(Self { min, max })
    }

    /// La caja transformada por `m` (transforma las 8 esquinas y reencaja).
    pub fn transformed(self, m: Mat4) -> Self {
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for i in 0..8u8 {
            let corner = Vec3::new(
                if i & 1 == 0 { self.min.x } else { self.max.x },
                if i & 2 == 0 { self.min.y } else { self.max.y },
                if i & 4 == 0 { self.min.z } else { self.max.z },
            );
            let p = m.transform_point3(corner);
            min = min.min(p);
            max = max.max(p);
        }
        Self { min, max }
    }

    /// La menor caja que contiene a las dos.
    pub fn union(self, other: Self) -> Self {
        Self {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }

    pub fn center(self) -> Vec3 {
        (self.min + self.max) * 0.5
    }

    pub fn size(self) -> Vec3 {
        self.max - self.min
    }
}

/// Lectura cruda del mapa de sombras: profundidad de cada texel, fila a fila.
#[derive(Debug, Clone, PartialEq)]
pub struct ShadowDump {
    pub size: u32,
    pub depths: Vec<f32>,
}

impl ShadowDump {
    /// Mínimo, máximo y número de texels a la profundidad máxima (fondo vacío:
    /// el clear vale 1.0 con depth estándar).
    pub fn stats(&self) -> (f32, f32, usize) {
        let mut min = f32::INFINITY;
        let mut max = f32::NEG_INFINITY;
        for depth in &self.depths {
            min = min.min(*depth);
            max = max.max(*depth);
        }
        let at_max = self.depths.iter().filter(|d| **d >= max).count();
        (min, max, at_max)
    }

    /// Profundidad en el texel (columna, fila) o `None` fuera de rango.
    pub fn texel(&self, x: usize, y: usize) -> Option<f32> {
        let size = self.size as usize;
        (x < size && y < size).then(|| self.depths[y * size + x])
    }
}

/// Push constants del pase de sombras: modelo (64 B) + matriz de la luz (64 B).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct ShadowPush {
    pub model: Mat4,
    pub light_view_proj: Mat4,
}

/// Filtro del sampler de comparación según el soporte del formato (4c.5).
fn shadow_compare_filter(linear_supported: bool) -> vk::Filter {
    if linear_supported {
        vk::Filter::LINEAR
    } else {
        vk::Filter::NEAREST
    }
}

/// Sampler de comparación del mapa de sombras (D75/D77): LINEAR para que
/// cada tap del PCF filtre bilineal en hardware (4c.5) cuando el formato
/// lo soporta; si no, NEAREST con aviso. Comparación `LESS_OR_EQUAL` y
/// borde blanco opaco, de modo que cualquier uv fuera del mapa devuelve
/// "iluminado".
pub fn create_shadow_sampler(ctx: &Context) -> Result<vk::Sampler> {
    // SAFETY: consulta de propiedades de formato con dispositivo válido.
    let linear_supported = unsafe {
        ctx.instance
            .get_physical_device_format_properties(ctx.physical_device, vk::Format::D32_SFLOAT)
            .optimal_tiling_features
    }
    .contains(vk::FormatFeatureFlags::SAMPLED_IMAGE_FILTER_LINEAR);
    if !linear_supported {
        warn!(
            "sombras: D32_SFLOAT sin SAMPLED_IMAGE_FILTER_LINEAR; sampler de comparación NEAREST en vez de PCF bilineal (usa una GPU o controlador con filtrado lineal en profundidad para bordes suaves)"
        );
    }
    let filter = shadow_compare_filter(linear_supported);
    let mipmap_mode = if filter == vk::Filter::LINEAR {
        vk::SamplerMipmapMode::LINEAR
    } else {
        vk::SamplerMipmapMode::NEAREST
    };
    let info = vk::SamplerCreateInfo::default()
        .mag_filter(filter)
        .min_filter(filter)
        .mipmap_mode(mipmap_mode)
        .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_BORDER)
        .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_BORDER)
        .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_BORDER)
        .compare_enable(true)
        .compare_op(vk::CompareOp::LESS_OR_EQUAL)
        .border_color(vk::BorderColor::FLOAT_OPAQUE_WHITE)
        .min_lod(0.0)
        .max_lod(0.0);
    // SAFETY: estructura válida; el sampler se guarda hasta su destrucción.
    Ok(unsafe { ctx.device.create_sampler(&info, None)? })
}

/// Distancia mínima (near) de las proyecciones en perspectiva de foco y área.
pub const SHADOW_PERSPECTIVE_NEAR: f32 = 0.1;

/// Matriz vista-proyección en perspectiva de una luz focal (spot): ojo en la
/// posición de la luz, mirando en `direction` (propagación, como `-Z` de la
/// entidad), con el cono completo `outer_angle * 2` y profundidad `range`.
pub fn light_view_proj_spot(
    light_pos: Vec3,
    direction: Vec3,
    outer_angle_deg: f32,
    range: f32,
) -> Mat4 {
    let forward = normalized_or_down(direction);
    let up = if forward.dot(Vec3::Y).abs() > 0.999 {
        Vec3::X
    } else {
        Vec3::Y
    };
    let view = gn_math::camera::rh::view::look_at_mat4(light_pos, light_pos + forward, up);
    let far = range.max(SHADOW_PERSPECTIVE_NEAR + 0.01);
    let fov = (outer_angle_deg.to_radians() * 2.0).clamp(1e-3, std::f32::consts::PI - 1e-3);
    gn_math::camera::rh::proj::directx::perspective(fov, 1.0, SHADOW_PERSPECTIVE_NEAR, far) * view
}

/// Matriz vista-proyección de una luz de área: ojo en su posición, mirando en
/// la normal de emisión (`direction`), con un frustum en perspectiva cuyo
/// campo de visión cubre el lado `size` del cuadrado y, a media distancia,
/// toda la sección de la esfera de alcance `range` (`√3/2 · range`); la
/// profundidad llega hasta `range`. El tope de 140° evita frustums rasantes
/// degenerados cuando el área está muy cerca del suelo.
pub fn light_view_proj_area(light_pos: Vec3, direction: Vec3, size: f32, range: f32) -> Mat4 {
    let forward = normalized_or_down(direction);
    let up = if forward.dot(Vec3::Y).abs() > 0.999 {
        Vec3::X
    } else {
        Vec3::Y
    };
    let view = gn_math::camera::rh::view::look_at_mat4(light_pos, light_pos + forward, up);
    let far = range.max(SHADOW_PERSPECTIVE_NEAR + 0.01);
    let half_depth = far * 0.5;
    let half_extent = (size.max(0.0) * 0.5 + half_depth * 3.0f32.sqrt()).max(0.1);
    let fov = (2.0 * (half_extent / half_depth).atan())
        .clamp(60.0f32.to_radians(), 140.0f32.to_radians());
    gn_math::camera::rh::proj::directx::perspective(fov, 1.0, SHADOW_PERSPECTIVE_NEAR, far) * view
}

fn normalized_or_down(direction: Vec3) -> Vec3 {
    if direction.is_finite() && direction.length_squared() > 1e-12 {
        direction.normalize()
    } else {
        Vec3::NEG_Y
    }
}

/// Escala de profundidad de una proyección en perspectiva (`far/(far-near)`),
/// la constante con la que el shader convierte el bias de mundo a clip según
/// la distancia del receptor.
pub fn perspective_clip_scale(range: f32) -> f32 {
    let far = range.max(SHADOW_PERSPECTIVE_NEAR + 0.01);
    far / (far - SHADOW_PERSPECTIVE_NEAR)
}

/// Unidades de clip de profundidad por unidad de mundo a lo largo de `dir`
/// (para pasar un bias en unidades de mundo al shader).
pub fn clip_per_world(light_view_proj: Mat4, dir: Vec3) -> f32 {
    let a = light_view_proj.transform_point3(Vec3::ZERO).z;
    let b = light_view_proj.transform_point3(dir).z;
    (b - a).abs()
}

/// Unidades de clip de profundidad por unidad de mundo a lo largo del eje
/// de profundidad de la luz (la fila Z de la matriz). = `clip_per_world`
/// para las direccionales, y la escala correcta para punto/foco, cuyo eje
/// de vista no coincide con `LightData::direction`.
pub fn clip_per_world_depth(light_view_proj: Mat4) -> f32 {
    let z_row = light_view_proj.row(2);
    Vec3::new(z_row.x, z_row.y, z_row.z).length()
}

/// Lado del texel del mapa en unidades de mundo (el mayor de los dos ejes del
/// espacio de la luz). Se desproyecta un texel de NDC con la inversa de la
/// matriz de la luz.
pub fn texel_world_size(light_view_proj: Mat4) -> f32 {
    let inv = light_view_proj.inverse();
    let step = 2.0 / SHADOW_MAP_SIZE as f32;
    let base = inv.transform_point3(Vec3::new(0.0, 0.0, 0.5));
    let dx = inv.transform_point3(Vec3::new(step, 0.0, 0.5));
    let dy = inv.transform_point3(Vec3::new(0.0, step, 0.5));
    (dx - base).length().max((dy - base).length())
}

/// Pipeline solo de profundidad para el mapa de sombras (sin attachment de color).
pub struct ShadowPipeline {
    pub pipeline: vk::Pipeline,
    pub(crate) layout: vk::PipelineLayout,
}

fn spirv_words(bytes: &[u8]) -> Vec<u32> {
    bytes
        .chunks(4)
        .map(|chunk| u32::from_le_bytes(chunk.try_into().expect("palabra SPIR-V de 4 bytes")))
        .collect()
}

impl ShadowPipeline {
    pub fn new(ctx: &Context, depth_format: vk::Format) -> Result<Self> {
        let device = &ctx.device;

        // SAFETY: consulta de propiedades con dispositivo físico válido.
        let limits = unsafe {
            ctx.instance
                .get_physical_device_properties(ctx.physical_device)
                .limits
        };
        let required = std::mem::size_of::<ShadowPush>() as u32;
        if limits.max_push_constants_size < required {
            return Err(RhiError::MissingRequirement(format!(
                "maxPushConstantsSize={} < {required} bytes del pase de sombras",
                limits.max_push_constants_size
            )));
        }

        let vertex_words = spirv_words(include_bytes!(concat!(
            env!("OUT_DIR"),
            "/shadow.wgsl.vert.spv"
        )));
        let fragment_words = spirv_words(include_bytes!(concat!(
            env!("OUT_DIR"),
            "/shadow.wgsl.frag.spv"
        )));
        // SAFETY: SPIR-V válido de naga; los módulos se destruyen tras el pipeline.
        let (vertex_module, fragment_module) = unsafe {
            (
                device.create_shader_module(
                    &vk::ShaderModuleCreateInfo::default().code(&vertex_words),
                    None,
                )?,
                device.create_shader_module(
                    &vk::ShaderModuleCreateInfo::default().code(&fragment_words),
                    None,
                )?,
            )
        };
        let stages = [
            vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::VERTEX)
                .module(vertex_module)
                .name(c"vs_main"),
            vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::FRAGMENT)
                .module(fragment_module)
                .name(c"fs_main"),
        ];

        // Mismo formato de vértice que la malla (pos+normal+uv, 32 B): solo se
        // consume la posición.
        let bindings = [vk::VertexInputBindingDescription::default()
            .binding(0)
            .stride(std::mem::size_of::<crate::Vertex>() as u32)
            .input_rate(vk::VertexInputRate::VERTEX)];
        let attributes = [vk::VertexInputAttributeDescription::default()
            .location(0)
            .binding(0)
            .format(vk::Format::R32G32B32_SFLOAT)
            .offset(0)];
        let vertex_input = vk::PipelineVertexInputStateCreateInfo::default()
            .vertex_binding_descriptions(&bindings)
            .vertex_attribute_descriptions(&attributes);
        let input_assembly = vk::PipelineInputAssemblyStateCreateInfo::default()
            .topology(vk::PrimitiveTopology::TRIANGLE_LIST)
            .primitive_restart_enable(false);
        // Sin culling: cualquier cara debe proyectar sombra.
        let rasterization = vk::PipelineRasterizationStateCreateInfo::default()
            .polygon_mode(vk::PolygonMode::FILL)
            .cull_mode(vk::CullModeFlags::NONE)
            .front_face(vk::FrontFace::COUNTER_CLOCKWISE)
            .line_width(1.0);
        let multisample = vk::PipelineMultisampleStateCreateInfo::default()
            .rasterization_samples(vk::SampleCountFlags::TYPE_1);
        // Depth estándar (no reverse-Z): clear 1.0 y LESS_OR_EQUAL.
        let depth_stencil = vk::PipelineDepthStencilStateCreateInfo::default()
            .depth_test_enable(true)
            .depth_write_enable(true)
            .depth_compare_op(vk::CompareOp::LESS_OR_EQUAL);
        let color_blend = vk::PipelineColorBlendStateCreateInfo::default().attachments(&[]);
        let dynamic_states = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
        let dynamic = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dynamic_states);
        let viewport_state = vk::PipelineViewportStateCreateInfo::default()
            .viewport_count(1)
            .scissor_count(1);

        let push_range = vk::PushConstantRange::default()
            .stage_flags(vk::ShaderStageFlags::VERTEX)
            .offset(0)
            .size(required);
        let layout_info = vk::PipelineLayoutCreateInfo::default()
            .push_constant_ranges(slice::from_ref(&push_range));
        // SAFETY: estructura válida.
        let layout = unsafe { device.create_pipeline_layout(&layout_info, None)? };

        let mut rendering =
            vk::PipelineRenderingCreateInfo::default().depth_attachment_format(depth_format);
        let create_info = vk::GraphicsPipelineCreateInfo::default()
            .stages(&stages)
            .vertex_input_state(&vertex_input)
            .input_assembly_state(&input_assembly)
            .rasterization_state(&rasterization)
            .multisample_state(&multisample)
            .depth_stencil_state(&depth_stencil)
            .color_blend_state(&color_blend)
            .dynamic_state(&dynamic)
            .viewport_state(&viewport_state)
            .layout(layout)
            .render_pass(vk::RenderPass::null())
            .push_next(&mut rendering);

        // SAFETY: punteros a variables locales vivas; dynamic rendering.
        let pipeline = unsafe {
            device
                .create_graphics_pipelines(
                    vk::PipelineCache::null(),
                    slice::from_ref(&create_info),
                    None,
                )
                .map_err(|(_, result)| RhiError::Vulkan(result))?
                .into_iter()
                .next()
                .ok_or_else(|| RhiError::MissingRequirement("pipeline de sombras vacío".into()))?
        };
        // SAFETY: el pipeline ya copió los módulos.
        unsafe {
            device.destroy_shader_module(vertex_module, None);
            device.destroy_shader_module(fragment_module, None);
        }
        Ok(Self { pipeline, layout })
    }

    /// Destruye pipeline y layout. El dispositivo debe estar inactivo.
    ///
    /// # Safety
    /// Sin submits en vuelo y sin uso pendiente del pipeline.
    pub unsafe fn destroy(&self, device: &ash::Device) {
        unsafe {
            device.destroy_pipeline(self.pipeline, None);
            device.destroy_pipeline_layout(self.layout, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aabb_from_points_and_union() {
        let a = Aabb::from_points([Vec3::ZERO, Vec3::ONE]).expect("dos puntos");
        assert_eq!(a.min, Vec3::ZERO);
        assert_eq!(a.max, Vec3::ONE);
        let b = Aabb::from_points([Vec3::new(-2.0, 0.0, 0.0), Vec3::new(-1.0, 1.0, 1.0)])
            .expect("dos puntos");
        let u = a.union(b);
        assert_eq!(u.min, Vec3::new(-2.0, 0.0, 0.0));
        assert_eq!(u.max, Vec3::new(1.0, 1.0, 1.0));
        assert_eq!(u.center(), Vec3::new(-0.5, 0.5, 0.5));
        assert_eq!(u.size(), Vec3::new(3.0, 1.0, 1.0));
    }

    /// Escena de dos cubos conocidos: la unión de sus cajas transformadas.
    #[test]
    fn two_cubes_scene_bounds() {
        let cube = Aabb {
            min: Vec3::splat(-0.5),
            max: Vec3::splat(0.5),
        };
        let a = cube.transformed(Mat4::from_translation(Vec3::new(0.0, 0.5, 0.0)));
        let b = cube.transformed(Mat4::from_translation(Vec3::new(-2.0, 2.5, -1.0)));
        let scene = a.union(b);
        assert_eq!(scene.min, Vec3::new(-2.5, 0.0, -1.5));
        assert_eq!(scene.max, Vec3::new(0.5, 3.0, 0.5));
    }

    #[test]
    fn aabb_rejects_non_finite_points() {
        assert!(Aabb::from_points([Vec3::splat(f32::NAN)]).is_none());
        let ok = Aabb::from_points([Vec3::splat(f32::INFINITY), Vec3::ONE]).expect("un punto");
        assert_eq!(ok.min, Vec3::ONE);
        assert_eq!(ok.max, Vec3::ONE);
    }

    #[test]
    fn shadow_dump_stats_count_background() {
        let dump = ShadowDump {
            size: 2,
            depths: vec![1.0, 0.5, 0.75, 1.0],
        };
        let (min, max, at_max) = dump.stats();
        assert_eq!((min, max, at_max), (0.5, 1.0, 2));
        assert_eq!(dump.texel(1, 0), Some(0.5));
        assert_eq!(dump.texel(2, 0), None);
    }

    /// El bias en clip crece con el rango de profundidad de la luz: una caja
    /// mayor da menos unidades de clip por unidad de mundo.
    #[test]
    fn clip_per_world_shrinks_with_a_bigger_box() {
        let dir = Vec3::new(0.4, -1.0, 0.3).normalize();
        let small = gn_math::light_view_proj(dir, (Vec3::splat(-5.0), Vec3::splat(5.0)));
        let big = gn_math::light_view_proj(dir, (Vec3::splat(-50.0), Vec3::splat(50.0)));
        let c_small = clip_per_world(small, dir);
        let c_big = clip_per_world(big, dir);
        assert!(c_small.is_finite() && c_small > 0.0, "{c_small}");
        assert!(c_big > 0.0 && c_big < c_small, "{c_big} vs {c_small}");
        assert!(
            (clip_per_world_depth(small) - c_small).abs() <= 1e-5,
            "para una direccional el eje de profundidad es su dirección"
        );
    }

    /// Para punto/foco el eje de profundidad es hacia el centro de la caja,
    /// no `LightData::direction`; la escala no puede depender de una
    /// dirección arbitraria.
    #[test]
    fn clip_per_world_depth_uses_the_light_view_axis() {
        let bounds = (Vec3::splat(-5.0), Vec3::splat(5.0));
        let point = gn_math::light_view_proj_at(Vec3::new(3.0, 2.0, 1.0), bounds);
        let c = clip_per_world_depth(point);
        assert!(c.is_finite() && c > 0.0, "{c}");
        let wrong_dir = Vec3::NEG_Y;
        assert!(
            (clip_per_world(point, wrong_dir) - c).abs() > 1e-6,
            "el eje de vista del punto no es -Y: la dirección del campo no sirve"
        );
        let moved = gn_math::light_view_proj_at(Vec3::new(-3.0, 2.0, 1.0), bounds);
        assert!((clip_per_world_depth(moved) - c).abs() <= 1e-4);
    }

    /// El texel en mundo es positivo, pequeño y crece con la caja.
    #[test]
    fn texel_world_size_grows_with_the_box() {
        let dir = Vec3::new(0.4, -1.0, 0.3).normalize();
        let small = gn_math::light_view_proj(dir, (Vec3::splat(-5.0), Vec3::splat(5.0)));
        let big = gn_math::light_view_proj(dir, (Vec3::splat(-50.0), Vec3::splat(50.0)));
        let t_small = texel_world_size(small);
        let t_big = texel_world_size(big);
        assert!(t_small > 0.0 && t_small < 0.1, "{t_small}");
        assert!(t_big > t_small * 5.0, "{t_big} vs {t_small}");
    }

    /// El filtro lineal solo se usa con soporte del formato (4c.5).
    #[test]
    fn shadow_compare_filter_follows_format_support() {
        assert_eq!(shadow_compare_filter(true), vk::Filter::LINEAR);
        assert_eq!(shadow_compare_filter(false), vk::Filter::NEAREST);
    }

    /// Proyecta `point` con `matrix` y devuelve (ndc, w de clip).
    fn clip_ndc(matrix: Mat4, point: Vec3) -> (Vec3, f32) {
        let clip = matrix * point.extend(1.0);
        (clip.truncate() / clip.w, clip.w)
    }

    /// La matriz del foco mira desde la luz a lo largo de su dirección real
    /// (no al centro de la escena): el eje cae en el centro del mapa, la
    /// profundidad crece con la distancia y el borde del cono `outer_angle`
    /// toca radio NDC 1.
    #[test]
    fn spot_projection_follows_the_emission_cone() {
        let position = Vec3::new(1.5, 4.0, -2.0);
        let outer_deg = 45.0f32;
        let range = 12.0f32;
        for raw in [Vec3::NEG_Y, Vec3::new(0.4, -1.0, 0.3), Vec3::NEG_Z, Vec3::Y] {
            let dir = raw.normalize();
            let matrix = light_view_proj_spot(position, raw, outer_deg, range);
            let (center, w) = clip_ndc(matrix, position + dir * 4.0);
            assert!(w.is_finite() && w > 0.0, "w={w} dir={dir:?}");
            assert!(
                center.x.abs() < 1e-4 && center.y.abs() < 1e-4,
                "el eje de emisión debe caer en el centro del mapa: {center:?} dir={dir:?}"
            );
            assert!(
                center.z > 0.0 && center.z < 1.0,
                "el punto sobre el eje dentro del rango debe tener profundidad válida: {}",
                center.z
            );
            let (near, _) = clip_ndc(matrix, position + dir * 2.0);
            let (far, _) = clip_ndc(matrix, position + dir * 8.0);
            assert!(
                far.z > near.z + 0.01,
                "la profundidad debe crecer al alejarse de la luz: {near:?} -> {far:?}"
            );

            let perp = dir
                .cross(if dir.y.abs() > 0.9 { Vec3::X } else { Vec3::Y })
                .normalize();
            let depth = 4.0;
            let tan_outer = outer_deg.to_radians().tan();
            let edge = position + dir * depth + perp * (depth * tan_outer);
            let (edge_ndc, _) = clip_ndc(matrix, edge);
            let radius = edge_ndc.truncate().length();
            assert!(
                (radius - 1.0).abs() < 1e-3,
                "el borde del cono debe quedar a radio NDC 1: {radius} dir={dir:?}"
            );
            let inside = position + dir * depth + perp * (depth * tan_outer * 0.8);
            let (inside_ndc, _) = clip_ndc(matrix, inside);
            assert!(
                inside_ndc.x.abs() <= 1.0 && inside_ndc.y.abs() <= 1.0,
                "un punto dentro del cono debe caer dentro del mapa: {inside_ndc:?}"
            );
            let (behind, w_behind) = clip_ndc(matrix, position - dir * 2.0);
            assert!(
                w_behind < 0.0 || !(0.0..=1.0).contains(&behind.z),
                "un punto detrás de la luz queda fuera del mapa: z={} w={w_behind}",
                behind.z
            );
            let (beyond, _) = clip_ndc(matrix, position + dir * (range + 1.0));
            assert!(
                beyond.z > 1.0,
                "más allá del rango la profundidad sale del mapa: {}",
                beyond.z
            );
        }
    }

    /// La matriz del área proyecta desde su posición a lo largo de la normal
    /// de emisión mundial, con el alcance como plano lejano y un frustum que
    /// se ensancha con el lado del cuadrado.
    #[test]
    fn area_projection_follows_the_emission_normal_and_range() {
        let position = Vec3::new(-1.0, 5.0, 2.0);
        let size = 2.0f32;
        let range = 12.0f32;
        for raw in [Vec3::NEG_Y, Vec3::new(0.4, -1.0, 0.3), Vec3::NEG_Z, Vec3::Y] {
            let dir = raw.normalize();
            let matrix = light_view_proj_area(position, raw, size, range);
            let (center, w) = clip_ndc(matrix, position + dir * 4.0);
            assert!(w.is_finite() && w > 0.0, "w={w} dir={dir:?}");
            assert!(
                center.x.abs() < 1e-4 && center.y.abs() < 1e-4,
                "la normal de emisión debe caer en el centro del mapa: {center:?} dir={dir:?}"
            );
            assert!((0.0..=1.0).contains(&center.z));
            let (at_far, _) = clip_ndc(matrix, position + dir * range);
            assert!(
                (at_far.z - 1.0).abs() < 1e-4,
                "el alcance debe ser el plano lejano: {}",
                at_far.z
            );
            let (beyond, _) = clip_ndc(matrix, position + dir * (range + 2.0));
            assert!(
                beyond.z > 1.0,
                "más allá del alcance queda fuera del mapa: {}",
                beyond.z
            );
            let (behind, w_behind) = clip_ndc(matrix, position - dir * 2.0);
            assert!(
                w_behind < 0.0 || !(0.0..=1.0).contains(&behind.z),
                "detrás del plano emisor queda fuera del mapa: z={} w={w_behind}",
                behind.z
            );
            let perp = dir
                .cross(if dir.y.abs() > 0.9 { Vec3::X } else { Vec3::Y })
                .normalize();
            let (lateral, _) = clip_ndc(matrix, position + dir * 4.0 + perp);
            assert!(
                lateral.x.abs() <= 1.0 && lateral.y.abs() <= 1.0,
                "un punto cercano al eje debe caer dentro del mapa: {lateral:?}"
            );
        }

        // Un área más grande abre el frustum: el mismo desplazamiento lateral
        // proyecta más cerca del centro.
        let position = Vec3::new(0.0, 4.0, 0.0);
        let dir = Vec3::NEG_Y;
        let offset = Vec3::new(3.0, 0.0, 0.0);
        let small = light_view_proj_area(position, dir, 1.0, range);
        let big = light_view_proj_area(position, dir, 4.0, range);
        let (small_ndc, _) = clip_ndc(small, position + dir * 4.0 + offset);
        let (big_ndc, _) = clip_ndc(big, position + dir * 4.0 + offset);
        let small_radius = small_ndc.truncate().length();
        let big_radius = big_ndc.truncate().length();
        assert!(small_radius > 0.0 && small_radius < 1.0, "{small_radius}");
        assert!(big_radius > 0.0 && big_radius < 1.0, "{big_radius}");
        assert!(
            big_radius < small_radius,
            "un área mayor debe ensanchar el frustum: {big_radius} vs {small_radius}"
        );
    }

    /// El bias de mundo pasado a clip con la derivada real de la perspectiva
    /// no anula la sombra de un punto del suelo que tiene un oclusor delante.
    #[test]
    fn perspective_bias_keeps_a_floor_behind_an_occluder_in_shadow() {
        let position = Vec3::new(0.0, 4.0, 0.0);
        let dir = Vec3::NEG_Y;
        let floor = Vec3::ZERO;
        let occluder = Vec3::new(0.0, 2.0, 0.0);
        let range = 12.0f32;
        let cases = [
            (
                "spot",
                light_view_proj_spot(position, dir, 45.0, range),
                floor,
                occluder,
            ),
            (
                "area",
                light_view_proj_area(position, dir, 2.0, range),
                floor,
                occluder,
            ),
        ];
        for (name, matrix, receiver, blocker) in cases {
            let (receiver_ndc, receiver_w) = clip_ndc(matrix, receiver);
            let (blocker_ndc, _) = clip_ndc(matrix, blocker);
            assert!(
                receiver_w > 0.0 && (0.0..=1.0).contains(&receiver_ndc.z),
                "{name}: receptor fuera del mapa"
            );
            assert!(
                blocker_ndc.z < receiver_ndc.z,
                "{name}: el oclusor debe estar más cerca de la luz"
            );

            let scale = perspective_clip_scale(range);
            let expected_scale = range / (range - SHADOW_PERSPECTIVE_NEAR);
            assert!(
                (scale - expected_scale).abs() < 1e-5,
                "{name}: escala {scale} != {expected_scale}"
            );
            // ndotl = 1 en el suelo: el bias de pendiente es cero.
            let bias_world = SHADOW_BIAS_BASE;
            let bias = bias_world * (scale - receiver_ndc.z).max(0.0) / receiver_w.max(1e-4);
            let shader_ref = receiver_ndc.z - bias;
            assert!(
                shader_ref <= receiver_ndc.z,
                "{name}: el bias debe restar profundidad"
            );
            assert!(
                shader_ref > blocker_ndc.z,
                "{name}: un bias de {bias} no puede dejar iluminado el suelo (ref {shader_ref} > oclusor {})",
                blocker_ndc.z
            );
            // El sampler compara LESS_OR_EQUAL con la profundidad guardada
            // del oclusor: ref > guardada devuelve 0.0, es decir
            // `shadow_factor < 1.0` sobre el suelo sombreado.
            let shadow_factor = if shader_ref <= blocker_ndc.z {
                1.0
            } else {
                0.0
            };
            assert!(
                shadow_factor < 1.0,
                "{name}: el suelo detrás del oclusor debe quedar en sombra"
            );

            // La derivada usada por el shader coincide con la de la matriz.
            let step = 0.05;
            let (ahead, _) = clip_ndc(matrix, receiver + dir * step);
            let measured = (ahead.z - receiver_ndc.z) / step;
            let analytic = (scale - receiver_ndc.z) / receiver_w;
            assert!(
                (measured - analytic).abs() <= analytic.abs() * 0.05 + 1e-6,
                "{name}: derivada medida {measured} vs analítica {analytic}"
            );
        }
    }
}
