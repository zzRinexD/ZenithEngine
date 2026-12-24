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
}
