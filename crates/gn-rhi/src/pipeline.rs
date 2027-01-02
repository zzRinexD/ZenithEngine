//! Pipeline gráfico del cubo: dynamic rendering, push constants, depth y culling.

use std::slice;

use ash::vk;
use gn_math::Mat4;

use crate::{Context, Result, RhiError};

/// Vértice entrelazado: posición vec3 + normal vec3 + uv vec2 (32 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
}

/// Push constants: matriz de modelo (64 B) + factor de color RGBA (16 B) +
/// transformada UV (16 B) + parámetros de sombreado y alfa = 128 B.
/// La cámara va al UBO (D20/2b).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct PushConstants {
    pub model: Mat4,
    pub color: [f32; 4],
    /// [tiling_x, tiling_y, offset_x, offset_y].
    pub uv_transform: [f32; 4],
    pub uv_rotation: f32,
    pub pbr_enabled: u32,
    pub occlusion_strength: f32,
    /// 0 = opaco, 1 = máscara (`discard` bajo `alpha_cutoff`), 2 = mezcla.
    pub alpha_mode: u32,
    pub alpha_cutoff: f32,
    pub metallic_factor: f32,
    pub roughness_factor: f32,
    /// Escala del mapa de normales (glTF normalTexture.scale).
    pub normal_scale: f32,
}

/// Un cubo de 24 vértices (4 por cara) y 36 índices.
/// Winding CCW visto desde fuera (cara frontal) en espacio RH.
pub fn cube_vertices() -> [Vertex; 24] {
    // Cada cara: 4 esquinas en orden CCW visto desde fuera.
    let faces: [[[f32; 3]; 4]; 6] = [
        // +Z (front)
        [
            [-0.5, -0.5, 0.5],
            [0.5, -0.5, 0.5],
            [0.5, 0.5, 0.5],
            [-0.5, 0.5, 0.5],
        ],
        // -Z (back)
        [
            [0.5, -0.5, -0.5],
            [-0.5, -0.5, -0.5],
            [-0.5, 0.5, -0.5],
            [0.5, 0.5, -0.5],
        ],
        // +X (right)
        [
            [0.5, -0.5, 0.5],
            [0.5, -0.5, -0.5],
            [0.5, 0.5, -0.5],
            [0.5, 0.5, 0.5],
        ],
        // -X (left)
        [
            [-0.5, -0.5, -0.5],
            [-0.5, -0.5, 0.5],
            [-0.5, 0.5, 0.5],
            [-0.5, 0.5, -0.5],
        ],
        // +Y (top)
        [
            [-0.5, 0.5, 0.5],
            [0.5, 0.5, 0.5],
            [0.5, 0.5, -0.5],
            [-0.5, 0.5, -0.5],
        ],
        // -Y (bottom)
        [
            [-0.5, -0.5, -0.5],
            [0.5, -0.5, -0.5],
            [0.5, -0.5, 0.5],
            [-0.5, -0.5, 0.5],
        ],
    ];
    let normals: [[f32; 3]; 6] = [
        [0.0, 0.0, 1.0],  // +Z
        [0.0, 0.0, -1.0], // -Z
        [1.0, 0.0, 0.0],  // +X
        [-1.0, 0.0, 0.0], // -X
        [0.0, 1.0, 0.0],  // +Y
        [0.0, -1.0, 0.0], // -Y
    ];
    // UV con origen arriba-izquierda (D37): v=0 (fila superior de la textura) va
    // al borde SUPERIOR del mundo ( esquinas 2/3 = +Y ). Esto evita el espejo
    // vertical que producía la asignación anterior (v=0 abajo).
    let uvs: [[f32; 2]; 4] = [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]];

    let mut vertices = [Vertex {
        position: [0.0; 3],
        normal: [0.0; 3],
        uv: [0.0; 2],
    }; 24];
    for (face, corners) in faces.iter().enumerate() {
        for (corner, position) in corners.iter().enumerate() {
            vertices[face * 4 + corner] = Vertex {
                position: *position,
                normal: normals[face],
                uv: uvs[corner],
            };
        }
    }
    vertices
}

/// 36 índices u16 (2 triángulos por cara).
pub fn cube_indices() -> [u16; 36] {
    let mut indices = [0u16; 36];
    for face in 0..6 {
        let base = (face * 4) as u16;
        let offset = face * 6;
        indices[offset..offset + 6].copy_from_slice(&[
            base,
            base + 1,
            base + 2,
            base,
            base + 2,
            base + 3,
        ]);
    }
    indices
}

/// Plano XZ en y=0, centrado en el origen, normal +Y.
///
/// Winding CCW visto desde arriba (+Y), igual que las caras del cubo vistas
/// desde fuera, para que el back-face culling del pipeline no lo descarte.
/// UV de 0 a `uv_tiles` para que la textura se repita sin estirarse.
/// Devuelve `None` si algún tamaño o tile no es finito o no es positivo.
pub fn plane_mesh(
    size_x: f32,
    size_z: f32,
    uv_tiles_x: f32,
    uv_tiles_z: f32,
) -> Option<(Vec<Vertex>, Vec<u16>)> {
    if [size_x, size_z, uv_tiles_x, uv_tiles_z]
        .iter()
        .any(|v| !v.is_finite() || *v <= 0.0)
    {
        return None;
    }
    let (hx, hz) = (size_x * 0.5, size_z * 0.5);
    // Esquinas en orden CCW visto desde +Y (producto e1 x e2 apunta a +Y).
    let corners = [
        (-hx, -hz, 0.0, 0.0),
        (-hx, hz, 0.0, uv_tiles_z),
        (hx, hz, uv_tiles_x, uv_tiles_z),
        (hx, -hz, uv_tiles_x, 0.0),
    ];
    let vertices = corners
        .iter()
        .map(|(x, z, u, v)| Vertex {
            position: [*x, 0.0, *z],
            normal: [0.0, 1.0, 0.0],
            uv: [*u, *v],
        })
        .collect();
    Some((vertices, vec![0, 1, 2, 0, 2, 3]))
}

/// Esfera con normales suaves analíticas (5h): `sectors` meridianos
/// y `rings` anillos de polo a polo, con la costura duplicada para
/// la UV. Winding CCW desde fuera, como el cubo. Devuelve `None`
/// con radio no finito o no positivo, menos de 3 sectores o 2
/// anillos, o una malla desmedida.
pub fn sphere_mesh(radius: f32, sectors: u32, rings: u32) -> Option<(Vec<Vertex>, Vec<u32>)> {
    if !radius.is_finite() || radius <= 0.0 || sectors < 3 || rings < 2 {
        return None;
    }
    let cols = (sectors + 1) as usize;
    let rows = (rings + 1) as usize;
    if cols.checked_mul(rows)? > 1_000_000 {
        return None;
    }
    let mut vertices = Vec::with_capacity(cols * rows);
    for i in 0..=rings {
        let phi = std::f32::consts::PI * i as f32 / rings as f32;
        let (sin_phi, cos_phi) = phi.sin_cos();
        for j in 0..=sectors {
            let theta = std::f32::consts::TAU * j as f32 / sectors as f32;
            let (sin_theta, cos_theta) = theta.sin_cos();
            vertices.push(Vertex {
                position: [
                    radius * sin_phi * cos_theta,
                    radius * cos_phi,
                    radius * sin_phi * sin_theta,
                ],
                normal: [sin_phi * cos_theta, cos_phi, sin_phi * sin_theta],
                uv: [j as f32 / sectors as f32, i as f32 / rings as f32],
            });
        }
    }
    let mut indices = Vec::with_capacity(sectors as usize * rings as usize * 6);
    for i in 0..rings as usize {
        for j in 0..sectors as usize {
            let a = (i * cols + j) as u32;
            let b = a + 1;
            let d = a + cols as u32;
            let c = d + 1;
            indices.extend_from_slice(&[a, b, c, a, c, d]);
        }
    }
    Some((vertices, indices))
}

/// Cápsula vertical (5h): cilindro de radio `radius` y semialtura
/// `cylinder_half_height` cerrado por dos hemisferios; alto total
/// `2 * (cylinder_half_height + radius)` y diámetro `2 * radius`.
/// Normales suaves analíticas (radiales en el cilindro y en los
/// hemisferios, continuas en la unión). `sectors` meridianos y
/// `cap_rings` anillos por hemisferio. Devuelve `None` con tamaños
/// no finitos o negativos, menos de 3 sectores o 1 anillo, o una
/// malla desmedida.
pub fn capsule_mesh(
    radius: f32,
    cylinder_half_height: f32,
    sectors: u32,
    cap_rings: u32,
) -> Option<(Vec<Vertex>, Vec<u32>)> {
    if !radius.is_finite()
        || radius <= 0.0
        || !cylinder_half_height.is_finite()
        || cylinder_half_height < 0.0
        || sectors < 3
        || cap_rings < 1
    {
        return None;
    }
    let cols = (sectors + 1) as usize;
    // Perfil (y, radio del anillo, componente Y de la normal): polo
    // superior, hemisferio, anillo inferior del cilindro y
    // hemisferio inferior hasta el polo.
    let mut profile: Vec<(f32, f32, f32)> = Vec::new();
    for k in 0..=cap_rings {
        let phi = std::f32::consts::FRAC_PI_2 * k as f32 / cap_rings as f32;
        profile.push((
            cylinder_half_height + radius * phi.cos(),
            radius * phi.sin(),
            phi.cos(),
        ));
    }
    profile.push((-cylinder_half_height, radius, 0.0));
    for k in 1..=cap_rings {
        let phi =
            std::f32::consts::FRAC_PI_2 + std::f32::consts::FRAC_PI_2 * k as f32 / cap_rings as f32;
        profile.push((
            -cylinder_half_height + radius * phi.cos(),
            radius * phi.sin(),
            phi.cos(),
        ));
    }
    let rows = profile.len();
    if cols.checked_mul(rows)? > 1_000_000 {
        return None;
    }
    let mut vertices = Vec::with_capacity(cols * rows);
    for (row, (y, ring_radius, normal_y)) in profile.iter().enumerate() {
        let radial = ring_radius / radius;
        for j in 0..=sectors {
            let theta = std::f32::consts::TAU * j as f32 / sectors as f32;
            let (sin_theta, cos_theta) = theta.sin_cos();
            vertices.push(Vertex {
                position: [ring_radius * cos_theta, *y, ring_radius * sin_theta],
                normal: [radial * cos_theta, *normal_y, radial * sin_theta],
                uv: [j as f32 / sectors as f32, row as f32 / (rows - 1) as f32],
            });
        }
    }
    let mut indices = Vec::with_capacity(sectors as usize * (rows - 1) * 6);
    for i in 0..rows - 1 {
        for j in 0..sectors as usize {
            let a = (i * cols + j) as u32;
            let b = a + 1;
            let d = a + cols as u32;
            let c = d + 1;
            indices.extend_from_slice(&[a, b, c, a, c, d]);
        }
    }
    Some((vertices, indices))
}

/// Pipeline + layout. El layout se destruye después del pipeline.
pub struct CubePipeline {
    pub pipeline: vk::Pipeline,
    /// Variante para materiales `AlphaMode::Blend`: depth test sin escritura,
    /// sin culling y mezcla alfa estándar.
    pub transparent_pipeline: vk::Pipeline,
    /// Variante para materiales `doubleSided`: opaco con culling desactivado.
    pub double_sided_pipeline: vk::Pipeline,
    pub(crate) layout: vk::PipelineLayout,
    pub(crate) descriptor_layout: vk::DescriptorSetLayout,
    pub(crate) material_layout: vk::DescriptorSetLayout,
    pub(crate) ibl_layout: vk::DescriptorSetLayout,
}

fn spirv_words(bytes: &[u8]) -> Vec<u32> {
    bytes
        .chunks(4)
        .map(|chunk| u32::from_le_bytes(chunk.try_into().expect("palabra SPIR-V de 4 bytes")))
        .collect()
}

impl CubePipeline {
    pub fn new(
        ctx: &Context,
        color_format: vk::Format,
        depth_format: vk::Format,
        flip_winding: bool,
    ) -> Result<Self> {
        let device = &ctx.device;

        // Comprobamos el límite de push constants (necesitamos 128 bytes).
        // SAFETY: consulta de propiedades con dispositivo físico válido.
        let limits = unsafe {
            ctx.instance
                .get_physical_device_properties(ctx.physical_device)
                .limits
        };
        let required = std::mem::size_of::<PushConstants>() as u32;
        if limits.max_push_constants_size < required {
            return Err(RhiError::MissingRequirement(format!(
                "maxPushConstantsSize={} < {required} bytes necesarios",
                limits.max_push_constants_size
            )));
        }

        let vertex_words = spirv_words(include_bytes!(concat!(
            env!("OUT_DIR"),
            "/triangle.wgsl.vert.spv"
        )));
        let fragment_words = spirv_words(include_bytes!(concat!(
            env!("OUT_DIR"),
            "/triangle.wgsl.frag.spv"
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

        let bindings = [vk::VertexInputBindingDescription::default()
            .binding(0)
            .stride(std::mem::size_of::<Vertex>() as u32)
            .input_rate(vk::VertexInputRate::VERTEX)];
        let attributes = [
            vk::VertexInputAttributeDescription::default()
                .location(0)
                .binding(0)
                .format(vk::Format::R32G32B32_SFLOAT)
                .offset(0),
            vk::VertexInputAttributeDescription::default()
                .location(1)
                .binding(0)
                .format(vk::Format::R32G32B32_SFLOAT)
                .offset(12),
            vk::VertexInputAttributeDescription::default()
                .location(2)
                .binding(0)
                .format(vk::Format::R32G32_SFLOAT)
                .offset(24),
        ];
        let vertex_input = vk::PipelineVertexInputStateCreateInfo::default()
            .vertex_binding_descriptions(&bindings)
            .vertex_attribute_descriptions(&attributes);

        // TRIANGLE_LIST, back-face culling. Convención única Y-up (D47): las caras
        // frontales aparecen COUNTER_CLOCKWISE. `flip_winding` invierte para el test.
        let front_face = if flip_winding {
            vk::FrontFace::CLOCKWISE
        } else {
            vk::FrontFace::COUNTER_CLOCKWISE
        };
        let input_assembly = vk::PipelineInputAssemblyStateCreateInfo::default()
            .topology(vk::PrimitiveTopology::TRIANGLE_LIST)
            .primitive_restart_enable(false);
        let rasterization = vk::PipelineRasterizationStateCreateInfo::default()
            .polygon_mode(vk::PolygonMode::FILL)
            .cull_mode(vk::CullModeFlags::BACK)
            .front_face(front_face)
            .line_width(1.0);
        let multisample = vk::PipelineMultisampleStateCreateInfo::default()
            .rasterization_samples(vk::SampleCountFlags::TYPE_1);
        // Reverse-Z: clear 0.0, depth GREATER (D29).
        let depth_stencil = vk::PipelineDepthStencilStateCreateInfo::default()
            .depth_test_enable(true)
            .depth_write_enable(true)
            .depth_compare_op(vk::CompareOp::GREATER);
        let color_attachment = [vk::PipelineColorBlendAttachmentState::default()
            .color_write_mask(
                vk::ColorComponentFlags::R
                    | vk::ColorComponentFlags::G
                    | vk::ColorComponentFlags::B
                    | vk::ColorComponentFlags::A,
            )
            .blend_enable(false)];
        let color_blend =
            vk::PipelineColorBlendStateCreateInfo::default().attachments(&color_attachment);
        let dynamic_states = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
        let dynamic = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dynamic_states);
        let viewport_state = vk::PipelineViewportStateCreateInfo::default()
            .viewport_count(1)
            .scissor_count(1);

        // Push constants: solo la matriz de modelo (64 B). La cámara va al UBO.
        let push_size = required;
        let push_range = vk::PushConstantRange::default()
            .stage_flags(vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT)
            .offset(0)
            .size(push_size);

        // Descriptor set layout 0: UBO de cámara (binding 0) + mapas de
        // sombras (binding 1 = slot 0, 3/4/5 = slots 1/2/3, 4e revisión;
        // uno por luz con sombra, la misma imagen de fondo si el slot no
        // se usa) + sampler de comparación (binding 2).
        let sampled_image_binding = |binding: u32| {
            vk::DescriptorSetLayoutBinding::default()
                .binding(binding)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT)
        };
        let descriptor_bindings = [
            vk::DescriptorSetLayoutBinding::default()
                .binding(0)
                .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT),
            sampled_image_binding(1),
            vk::DescriptorSetLayoutBinding::default()
                .binding(2)
                .descriptor_type(vk::DescriptorType::SAMPLER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT),
            sampled_image_binding(3),
            sampled_image_binding(4),
            sampled_image_binding(5),
        ];
        let descriptor_info =
            vk::DescriptorSetLayoutCreateInfo::default().bindings(&descriptor_bindings);
        // SAFETY: estructura válida; el binding apunta a una variable viva.
        let descriptor_layout =
            unsafe { device.create_descriptor_set_layout(&descriptor_info, None)? };

        // Set 1: material. Naga WGSL no expresa combined image sampler, así que
        // usamos SAMPLED_IMAGE (bindings 0-3) + SAMPLER (binding 4) en el mismo set.
        let material_bindings = [
            vk::DescriptorSetLayoutBinding::default()
                .binding(0)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT),
            vk::DescriptorSetLayoutBinding::default()
                .binding(1)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT),
            vk::DescriptorSetLayoutBinding::default()
                .binding(2)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT),
            vk::DescriptorSetLayoutBinding::default()
                .binding(3)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT),
            vk::DescriptorSetLayoutBinding::default()
                .binding(4)
                .descriptor_type(vk::DescriptorType::SAMPLER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT),
            vk::DescriptorSetLayoutBinding::default()
                .binding(5)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT),
            vk::DescriptorSetLayoutBinding::default()
                .binding(6)
                .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT),
            vk::DescriptorSetLayoutBinding::default()
                .binding(7)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT),
        ];
        let material_info =
            vk::DescriptorSetLayoutCreateInfo::default().bindings(&material_bindings);
        // SAFETY: estructura válida; el binding apunta a una variable viva.
        let material_layout = unsafe { device.create_descriptor_set_layout(&material_info, None)? };

        // Set 2: IBL.
        let ibl_bindings = [
            vk::DescriptorSetLayoutBinding::default()
                .binding(0)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT),
            vk::DescriptorSetLayoutBinding::default()
                .binding(1)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT),
            vk::DescriptorSetLayoutBinding::default()
                .binding(2)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT),
            vk::DescriptorSetLayoutBinding::default()
                .binding(3)
                .descriptor_type(vk::DescriptorType::SAMPLER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT),
        ];
        let ibl_info = vk::DescriptorSetLayoutCreateInfo::default().bindings(&ibl_bindings);
        let ibl_layout = unsafe { device.create_descriptor_set_layout(&ibl_info, None)? };

        let layouts = [descriptor_layout, material_layout, ibl_layout];
        let layout_info = vk::PipelineLayoutCreateInfo::default()
            .push_constant_ranges(slice::from_ref(&push_range))
            .set_layouts(&layouts);
        // SAFETY: estructuras válidas; layouts vivos.
        let layout = unsafe { device.create_pipeline_layout(&layout_info, None)? };

        let mut rendering = vk::PipelineRenderingCreateInfo::default()
            .color_attachment_formats(slice::from_ref(&color_format));
        if depth_format != vk::Format::UNDEFINED {
            rendering = rendering.depth_attachment_format(depth_format);
        }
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

        // Variante transparente (AlphaMode::Blend): mismos shaders, vertex
        // input, multisample, dynamic state, layouts y formatos; depth test
        // sin escritura (para no ocultar lo de detrás), sin culling (cristales
        // de doble cara) y mezcla alfa estándar.
        let rasterization_transparent = vk::PipelineRasterizationStateCreateInfo::default()
            .polygon_mode(vk::PolygonMode::FILL)
            .cull_mode(vk::CullModeFlags::NONE)
            .front_face(front_face)
            .line_width(1.0);
        let depth_stencil_transparent = vk::PipelineDepthStencilStateCreateInfo::default()
            .depth_test_enable(true)
            .depth_write_enable(false)
            .depth_compare_op(vk::CompareOp::GREATER);
        let color_attachment_transparent = [vk::PipelineColorBlendAttachmentState::default()
            .color_write_mask(
                vk::ColorComponentFlags::R
                    | vk::ColorComponentFlags::G
                    | vk::ColorComponentFlags::B
                    | vk::ColorComponentFlags::A,
            )
            .blend_enable(true)
            .src_color_blend_factor(vk::BlendFactor::SRC_ALPHA)
            .dst_color_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
            .color_blend_op(vk::BlendOp::ADD)
            .src_alpha_blend_factor(vk::BlendFactor::ONE)
            .dst_alpha_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
            .alpha_blend_op(vk::BlendOp::ADD)];
        let color_blend_transparent = vk::PipelineColorBlendStateCreateInfo::default()
            .attachments(&color_attachment_transparent);
        let mut rendering_transparent = vk::PipelineRenderingCreateInfo::default()
            .color_attachment_formats(slice::from_ref(&color_format));
        if depth_format != vk::Format::UNDEFINED {
            rendering_transparent = rendering_transparent.depth_attachment_format(depth_format);
        }
        let create_info_transparent = vk::GraphicsPipelineCreateInfo::default()
            .stages(&stages)
            .vertex_input_state(&vertex_input)
            .input_assembly_state(&input_assembly)
            .rasterization_state(&rasterization_transparent)
            .multisample_state(&multisample)
            .depth_stencil_state(&depth_stencil_transparent)
            .color_blend_state(&color_blend_transparent)
            .dynamic_state(&dynamic)
            .viewport_state(&viewport_state)
            .layout(layout)
            .render_pass(vk::RenderPass::null())
            .push_next(&mut rendering_transparent);

        // Variante double-sided: mismo pipeline opaco pero sin culling.
        let rasterization_double = vk::PipelineRasterizationStateCreateInfo::default()
            .polygon_mode(vk::PolygonMode::FILL)
            .cull_mode(vk::CullModeFlags::NONE)
            .front_face(front_face)
            .line_width(1.0);
        let mut rendering_double = vk::PipelineRenderingCreateInfo::default()
            .color_attachment_formats(slice::from_ref(&color_format));
        if depth_format != vk::Format::UNDEFINED {
            rendering_double = rendering_double.depth_attachment_format(depth_format);
        }
        let create_info_double = vk::GraphicsPipelineCreateInfo::default()
            .stages(&stages)
            .vertex_input_state(&vertex_input)
            .input_assembly_state(&input_assembly)
            .rasterization_state(&rasterization_double)
            .multisample_state(&multisample)
            .depth_stencil_state(&depth_stencil)
            .color_blend_state(&color_blend)
            .dynamic_state(&dynamic)
            .viewport_state(&viewport_state)
            .layout(layout)
            .render_pass(vk::RenderPass::null())
            .push_next(&mut rendering_double);

        // SAFETY: punteros a variables locales vivas; dynamic rendering.
        let create_infos = [create_info, create_info_transparent, create_info_double];
        let pipelines = unsafe {
            device.create_graphics_pipelines(vk::PipelineCache::null(), &create_infos, None)
        };
        let [pipeline, transparent_pipeline, double_sided_pipeline] = match pipelines {
            Ok(pipelines) if pipelines.len() == 3 => [pipelines[0], pipelines[1], pipelines[2]],
            Ok(pipelines) => {
                // SAFETY: pipelines recién creados por este dispositivo.
                unsafe {
                    for p in pipelines {
                        device.destroy_pipeline(p, None);
                    }
                    device.destroy_shader_module(vertex_module, None);
                    device.destroy_shader_module(fragment_module, None);
                }
                return Err(RhiError::MissingRequirement(
                    "create_graphics_pipelines devolvió menos de dos pipelines".into(),
                ));
            }
            Err((pipelines, result)) => {
                // SAFETY: pipelines recién creados por este dispositivo.
                unsafe {
                    for p in pipelines {
                        device.destroy_pipeline(p, None);
                    }
                    device.destroy_shader_module(vertex_module, None);
                    device.destroy_shader_module(fragment_module, None);
                }
                return Err(RhiError::Vulkan(result));
            }
        };

        // SAFETY: los pipelines ya copiaron los módulos.
        unsafe {
            device.destroy_shader_module(vertex_module, None);
            device.destroy_shader_module(fragment_module, None);
        }

        Ok(Self {
            pipeline,
            transparent_pipeline,
            double_sided_pipeline,
            layout,
            descriptor_layout,
            material_layout,
            ibl_layout,
        })
    }

    /// Destruye pipeline, layout y descriptor set layout, en ese orden.
    ///
    /// # Safety
    /// El dispositivo debe estar inactivo y el pipeline no puede estar en uso.
    pub unsafe fn destroy(&self, device: &ash::Device) {
        unsafe {
            device.destroy_pipeline(self.transparent_pipeline, None);
            device.destroy_pipeline(self.double_sided_pipeline, None);
            device.destroy_pipeline(self.pipeline, None);
            device.destroy_pipeline_layout(self.layout, None);
            device.destroy_descriptor_set_layout(self.material_layout, None);
            device.destroy_descriptor_set_layout(self.ibl_layout, None);
            device.destroy_descriptor_set_layout(self.descriptor_layout, None);
        }
    }
}

#[cfg(test)]
mod plane_tests {
    use super::*;

    #[test]
    fn push_constants_is_128_bytes_with_shader_layout() {
        assert_eq!(std::mem::size_of::<PushConstants>(), 128);
        assert_eq!(std::mem::offset_of!(PushConstants, model), 0);
        assert_eq!(std::mem::offset_of!(PushConstants, color), 64);
        assert_eq!(std::mem::offset_of!(PushConstants, uv_transform), 80);
        assert_eq!(std::mem::offset_of!(PushConstants, uv_rotation), 96);
        assert_eq!(std::mem::offset_of!(PushConstants, pbr_enabled), 100);
        assert_eq!(std::mem::offset_of!(PushConstants, occlusion_strength), 104);
        assert_eq!(std::mem::offset_of!(PushConstants, alpha_mode), 108);
        assert_eq!(std::mem::offset_of!(PushConstants, alpha_cutoff), 112);
        assert_eq!(std::mem::offset_of!(PushConstants, metallic_factor), 116);
        assert_eq!(std::mem::offset_of!(PushConstants, roughness_factor), 120);
        assert_eq!(std::mem::offset_of!(PushConstants, _padding), 124);
    }

    fn cross_y(a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> f32 {
        let e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        e1[2] * e2[0] - e1[0] * e2[2]
    }

    #[test]
    fn plane_has_four_vertices_and_six_indices() {
        let (vertices, indices) = plane_mesh(10.0, 10.0, 10.0, 10.0).unwrap();
        assert_eq!(vertices.len(), 4);
        assert_eq!(indices.len(), 6);
        assert!(indices.iter().all(|i| (*i as usize) < vertices.len()));
        assert!(vertices.iter().all(|v| v.normal == [0.0, 1.0, 0.0]));
        for v in &vertices {
            assert!(v.position[0].abs() <= 5.0);
            assert!(v.position[2].abs() <= 5.0);
            assert_eq!(v.position[1], 0.0);
        }
        let us: Vec<f32> = vertices.iter().map(|v| v.uv[0]).collect();
        let vs: Vec<f32> = vertices.iter().map(|v| v.uv[1]).collect();
        assert_eq!(us.iter().fold(f32::MAX, |a, b| a.min(*b)), 0.0);
        assert_eq!(us.iter().fold(f32::MIN, |a, b| a.max(*b)), 10.0);
        assert_eq!(vs.iter().fold(f32::MAX, |a, b| a.min(*b)), 0.0);
        assert_eq!(vs.iter().fold(f32::MIN, |a, b| a.max(*b)), 10.0);
    }

    #[test]
    fn plane_triangles_are_ccw_from_above() {
        let (vertices, indices) = plane_mesh(4.0, 6.0, 1.0, 1.0).unwrap();
        for tri in indices.chunks(3) {
            let p = |i: u16| vertices[i as usize].position;
            let y = cross_y(p(tri[0]), p(tri[1]), p(tri[2]));
            assert!(y > 0.0, "triángulo {tri:?} con normal -Y: {y}");
        }
    }

    #[test]
    fn plane_rejects_invalid_sizes() {
        assert!(plane_mesh(0.0, 1.0, 1.0, 1.0).is_none());
        assert!(plane_mesh(1.0, -1.0, 1.0, 1.0).is_none());
        assert!(plane_mesh(1.0, 1.0, f32::NAN, 1.0).is_none());
        assert!(plane_mesh(1.0, 1.0, 1.0, f32::INFINITY).is_none());
    }

    fn assert_mesh_well_formed(vertices: &[Vertex], indices: &[u32]) {
        assert!(
            vertices.iter().all(|v| v
                .position
                .iter()
                .chain(v.normal.iter())
                .chain(v.uv.iter())
                .all(|x| x.is_finite())),
            "todos los componentes finitos"
        );
        for v in vertices {
            let len =
                (v.normal[0] * v.normal[0] + v.normal[1] * v.normal[1] + v.normal[2] * v.normal[2])
                    .sqrt();
            assert!((len - 1.0).abs() < 1e-5, "normal unitaria: {len}");
        }
        assert!(
            indices.iter().all(|i| (*i as usize) < vertices.len()),
            "índices en rango"
        );
        // Winding hacia fuera: la normal de cada triángulo no
        // degenerado apunta hacia el mismo lado que sus normales.
        for tri in indices.chunks(3) {
            let p = |i: u32| vertices[i as usize].position;
            let (a, b, c) = (p(tri[0]), p(tri[1]), p(tri[2]));
            let e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
            let n = [
                e1[1] * e2[2] - e1[2] * e2[1],
                e1[2] * e2[0] - e1[0] * e2[2],
                e1[0] * e2[1] - e1[1] * e2[0],
            ];
            if n.iter().map(|x| x * x).sum::<f32>() < 1e-12 {
                continue; // degenerado en el polo
            }
            let va = vertices[tri[0] as usize].normal;
            let dot = n[0] * va[0] + n[1] * va[1] + n[2] * va[2];
            assert!(dot > 0.0, "triángulo {tri:?} hacia dentro (dot {dot})");
        }
    }

    /// 5h: esfera de diámetro pedido, finita, unitaria y hacia fuera.
    #[test]
    fn sphere_mesh_is_well_formed_with_requested_diameter() {
        let (vertices, indices) = sphere_mesh(0.5, 24, 16).unwrap();
        assert_mesh_well_formed(&vertices, &indices);
        for v in &vertices {
            let r = (v.position[0] * v.position[0]
                + v.position[1] * v.position[1]
                + v.position[2] * v.position[2])
                .sqrt();
            assert!((r - 0.5).abs() < 1e-5, "radio 0.5 en {v:?}");
        }
        assert!(sphere_mesh(0.0, 24, 16).is_none());
        assert!(sphere_mesh(-1.0, 24, 16).is_none());
        assert!(sphere_mesh(f32::NAN, 24, 16).is_none());
        assert!(sphere_mesh(0.5, 2, 16).is_none());
        assert!(sphere_mesh(0.5, 24, 1).is_none());
    }

    /// 5h: cápsula de alto total y diámetro pedidos, bien formada.
    #[test]
    fn capsule_mesh_is_well_formed_with_requested_size() {
        // Alto total 1 (semialtura de cilindro 0.25 + radio 0.25) y
        // diámetro 0.5: el tamaño que pide el editor.
        let (vertices, indices) = capsule_mesh(0.25, 0.25, 20, 8).unwrap();
        assert_mesh_well_formed(&vertices, &indices);
        for v in &vertices {
            assert!(
                v.position[0].abs() <= 0.25 + 1e-6,
                "x dentro del diámetro: {v:?}"
            );
            assert!(
                v.position[2].abs() <= 0.25 + 1e-6,
                "z dentro del diámetro: {v:?}"
            );
            assert!(
                v.position[1].abs() <= 0.5 + 1e-6,
                "y dentro del alto: {v:?}"
            );
        }
        let max_y = vertices
            .iter()
            .map(|v| v.position[1])
            .fold(f32::MIN, f32::max);
        let min_y = vertices
            .iter()
            .map(|v| v.position[1])
            .fold(f32::MAX, f32::min);
        assert!(
            (max_y - 0.5).abs() < 1e-6 && (min_y + 0.5).abs() < 1e-6,
            "alto total 1"
        );
        assert!(capsule_mesh(0.0, 0.25, 20, 8).is_none());
        assert!(capsule_mesh(0.25, -1.0, 20, 8).is_none());
        assert!(capsule_mesh(0.25, 0.25, 2, 8).is_none());
        assert!(capsule_mesh(0.25, 0.25, 20, 0).is_none());
    }
}
