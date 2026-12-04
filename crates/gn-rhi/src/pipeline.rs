//! Pipeline gráfico del triángulo, con dynamic rendering y estado dinámico.

use std::slice;

use ash::vk;
use gpu_allocator::MemoryLocation;

use crate::{Context, Result};

/// Vértice entrelazado: posición vec2 + color vec3 (20 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Vertex {
    pub position: [f32; 2],
    pub color: [f32; 3],
}

/// Tres vértices con colores lineales rojo, verde y azul.
pub const TRIANGLE_VERTICES: [Vertex; 3] = [
    Vertex {
        position: [0.0, 0.55],
        color: [1.0, 0.0, 0.0],
    },
    Vertex {
        position: [-0.55, -0.45],
        color: [0.0, 1.0, 0.0],
    },
    Vertex {
        position: [0.55, -0.45],
        color: [0.0, 0.0, 1.0],
    },
];

/// Pipeline + layout. El layout se destruye después del pipeline.
pub struct TrianglePipeline {
    pub pipeline: vk::Pipeline,
    layout: vk::PipelineLayout,
}

fn spirv_bytes_to_words(bytes: &[u8]) -> Vec<u32> {
    bytes
        .chunks(4)
        .map(|chunk| u32::from_le_bytes(chunk.try_into().expect("palabra SPIR-V de 4 bytes")))
        .collect()
}

impl TrianglePipeline {
    pub fn new(ctx: &Context, format: vk::Format) -> Result<Self> {
        let device = &ctx.device;
        let vertex_words = spirv_bytes_to_words(include_bytes!(concat!(
            env!("OUT_DIR"),
            "/triangle.wgsl.vert.spv"
        )));
        let fragment_words = spirv_bytes_to_words(include_bytes!(concat!(
            env!("OUT_DIR"),
            "/triangle.wgsl.frag.spv"
        )));

        // SAFETY: los array de u32 son SPIR-V válido generado por naga en
        // build.rs; los módulos se destruyen justo después de crear el pipeline.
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

        // posición: location 0, FLOAT32x2, offset 0.
        // color: location 1, FLOAT32x3, offset 8. Stride = 5 floats = 20 bytes.
        let bindings = [vk::VertexInputBindingDescription::default()
            .binding(0)
            .stride(std::mem::size_of::<Vertex>() as u32)
            .input_rate(vk::VertexInputRate::VERTEX)];
        let attributes = [
            vk::VertexInputAttributeDescription::default()
                .location(0)
                .binding(0)
                .format(vk::Format::R32G32_SFLOAT)
                .offset(0),
            vk::VertexInputAttributeDescription::default()
                .location(1)
                .binding(0)
                .format(vk::Format::R32G32B32_SFLOAT)
                .offset(8),
        ];
        let vertex_input = vk::PipelineVertexInputStateCreateInfo::default()
            .vertex_binding_descriptions(&bindings)
            .vertex_attribute_descriptions(&attributes);

        // TRIANGLE_LIST. En Vulkan el eje Y del clip space apunta hacia abajo,
        // así que elegimos FRONT_FACE_CLOCKWISE; CULL_MODE_NONE hace que el
        // winding no afecte a la visibilidad del triángulo (D24).
        let input_assembly = vk::PipelineInputAssemblyStateCreateInfo::default()
            .topology(vk::PrimitiveTopology::TRIANGLE_LIST)
            .primitive_restart_enable(false);
        let rasterization = vk::PipelineRasterizationStateCreateInfo::default()
            .polygon_mode(vk::PolygonMode::FILL)
            .cull_mode(vk::CullModeFlags::NONE)
            .front_face(vk::FrontFace::CLOCKWISE)
            .line_width(1.0);
        let multisample = vk::PipelineMultisampleStateCreateInfo::default()
            .rasterization_samples(vk::SampleCountFlags::TYPE_1);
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
        // Con estado dinámico los punteros pueden ser nulos, pero la estructura
        // y los contadores son obligatorios (VUID-09024).
        let viewport_state = vk::PipelineViewportStateCreateInfo::default()
            .viewport_count(1)
            .scissor_count(1);

        let layout_info = vk::PipelineLayoutCreateInfo::default();
        // SAFETY: sin descriptores; estructura por defecto válida.
        let layout = unsafe { device.create_pipeline_layout(&layout_info, None)? };

        let mut rendering = vk::PipelineRenderingCreateInfo::default()
            .color_attachment_formats(slice::from_ref(&format));
        let create_info = vk::GraphicsPipelineCreateInfo::default()
            .stages(&stages)
            .vertex_input_state(&vertex_input)
            .input_assembly_state(&input_assembly)
            .rasterization_state(&rasterization)
            .multisample_state(&multisample)
            .color_blend_state(&color_blend)
            .dynamic_state(&dynamic)
            .viewport_state(&viewport_state)
            .layout(layout)
            .render_pass(vk::RenderPass::null())
            .push_next(&mut rendering);

        // SAFETY: todos los punteros/apuntan a variables locales vivas; no hay
        // render pass (dynamic rendering) y el formato es el del attachment.
        let pipeline = unsafe {
            device
                .create_graphics_pipelines(
                    vk::PipelineCache::null(),
                    slice::from_ref(&create_info),
                    None,
                )
                .map_err(|(_, result)| crate::RhiError::Vulkan(result))?
                .into_iter()
                .next()
                .ok_or_else(|| crate::RhiError::MissingRequirement("pipeline vacío".into()))?
        };

        // SAFETY: el pipeline ya copió los módulos; no se usan más.
        unsafe {
            device.destroy_shader_module(vertex_module, None);
            device.destroy_shader_module(fragment_module, None);
        }

        Ok(Self { pipeline, layout })
    }

    /// Destruye pipeline y layout, en ese orden.
    ///
    /// # Safety
    /// El dispositivo debe estar inactivo y el pipeline no puede estar en uso.
    pub unsafe fn destroy(&self, device: &ash::Device) {
        unsafe {
            device.destroy_pipeline(self.pipeline, None);
            device.destroy_pipeline_layout(self.layout, None);
        }
    }
}

/// Ubicación de la ruta de subida: staging HOST_VISIBLE + copia a GpuOnly.
pub fn vertex_upload_location() -> MemoryLocation {
    MemoryLocation::CpuToGpu
}

/// Ubicación del buffer de vértices final (no asumimos memoria unificada).
pub fn vertex_storage_location() -> MemoryLocation {
    MemoryLocation::GpuOnly
}
