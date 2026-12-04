//! Pipeline de líneas (LINE_LIST) para rejilla y gizmo.

use std::slice;

use ash::vk;
use gn_math::Vec3;

use crate::{Context, Result, RhiError};

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct LineVertex {
    pub position: [f32; 3],
    pub color: [f32; 3],
}

pub struct LinePipeline {
    pub pipeline: vk::Pipeline,
    pub(crate) layout: vk::PipelineLayout,
}

fn spirv_words(bytes: &[u8]) -> Vec<u32> {
    bytes
        .chunks(4)
        .map(|chunk| u32::from_le_bytes(chunk.try_into().expect("palabra SPIR-V de 4 bytes")))
        .collect()
}

impl LinePipeline {
    pub fn new(
        ctx: &Context,
        color_format: vk::Format,
        depth_format: vk::Format,
        camera_layout: vk::DescriptorSetLayout,
    ) -> Result<Self> {
        let device = &ctx.device;
        let vertex_words = spirv_words(include_bytes!(concat!(
            env!("OUT_DIR"),
            "/lines.wgsl.vert.spv"
        )));
        let fragment_words = spirv_words(include_bytes!(concat!(
            env!("OUT_DIR"),
            "/lines.wgsl.frag.spv"
        )));

        // SAFETY: SPIR-V válido de naga; módulos destruidos tras el pipeline.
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
            .stride(std::mem::size_of::<LineVertex>() as u32)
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
        ];
        let vertex_input = vk::PipelineVertexInputStateCreateInfo::default()
            .vertex_binding_descriptions(&bindings)
            .vertex_attribute_descriptions(&attributes);
        let input_assembly = vk::PipelineInputAssemblyStateCreateInfo::default()
            .topology(vk::PrimitiveTopology::LINE_LIST)
            .primitive_restart_enable(false);
        let rasterization = vk::PipelineRasterizationStateCreateInfo::default()
            .polygon_mode(vk::PolygonMode::FILL)
            .cull_mode(vk::CullModeFlags::NONE)
            .front_face(vk::FrontFace::CLOCKWISE)
            .line_width(1.0);
        let multisample = vk::PipelineMultisampleStateCreateInfo::default()
            .rasterization_samples(vk::SampleCountFlags::TYPE_1);
        let depth_stencil = vk::PipelineDepthStencilStateCreateInfo::default()
            .depth_test_enable(true)
            .depth_write_enable(false)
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

        let push_range = vk::PushConstantRange::default()
            .stage_flags(vk::ShaderStageFlags::VERTEX)
            .offset(0)
            .size(std::mem::size_of::<gn_math::Mat4>() as u32);
        let set_layouts = [camera_layout];
        let layout_info = vk::PipelineLayoutCreateInfo::default()
            .push_constant_ranges(slice::from_ref(&push_range))
            .set_layouts(&set_layouts);
        // SAFETY: estructuras válidas; layout vivo.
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
                .ok_or_else(|| RhiError::MissingRequirement("pipeline de líneas vacío".into()))?
        };
        // SAFETY: el pipeline ya copió los módulos.
        unsafe {
            device.destroy_shader_module(vertex_module, None);
            device.destroy_shader_module(fragment_module, None);
        }
        Ok(Self { pipeline, layout })
    }

    /// Destruye pipeline y layout.
    ///
    /// # Safety
    /// El dispositivo debe estar inactivo y el pipeline fuera de uso.
    pub unsafe fn destroy(&self, device: &ash::Device) {
        unsafe {
            device.destroy_pipeline(self.pipeline, None);
            device.destroy_pipeline_layout(self.layout, None);
        }
    }
}

fn line(a: [f32; 3], b: [f32; 3], color: [f32; 3], out: &mut Vec<LineVertex>) {
    out.push(LineVertex { position: a, color });
    out.push(LineVertex { position: b, color });
}

/// Rejilla en Y=0 (±20, espaciado 1) + gizmo de ejes en el origen (longitud 2).
pub fn grid_and_gizmo_vertices() -> Vec<LineVertex> {
    let mut vertices = Vec::new();
    let minor = [0.35_f32, 0.35, 0.35];
    let major = [0.7_f32, 0.7, 0.7];
    let axis_x = [1.0_f32, 0.2, 0.2];
    let axis_z = [0.2_f32, 0.2, 1.0];

    for i in -20..=20 {
        let color = if i == 0 {
            minor
        } else if i % 10 == 0 {
            major
        } else {
            minor
        };
        // Línea paralela a X (z = i).
        line(
            [-20.0, 0.0, i as f32],
            [20.0, 0.0, i as f32],
            color,
            &mut vertices,
        );
        // Línea paralela a Z (x = i).
        line(
            [i as f32, 0.0, -20.0],
            [i as f32, 0.0, 20.0],
            color,
            &mut vertices,
        );
    }
    // Ejes de la rejilla con color propio.
    line([-20.0, 0.0, 0.0], [20.0, 0.0, 0.0], axis_x, &mut vertices);
    line([0.0, 0.0, -20.0], [0.0, 0.0, 20.0], axis_z, &mut vertices);

    // Gizmo en el origen (longitud 2).
    line([0.0, 0.0, 0.0], [2.0, 0.0, 0.0], axis_x, &mut vertices);
    line(
        [0.0, 0.0, 0.0],
        [0.0, 2.0, 0.0],
        [0.2, 1.0, 0.2],
        &mut vertices,
    );
    line([0.0, 0.0, 0.0], [0.0, 0.0, 2.0], axis_z, &mut vertices);
    vertices
}

/// Convierte vértices a bytes RGBA lineales (pos+color).
pub fn line_vertices_bytes(vertices: &[LineVertex]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(std::mem::size_of_val(vertices));
    for vertex in vertices {
        for value in [
            vertex.position[0],
            vertex.position[1],
            vertex.position[2],
            vertex.color[0],
            vertex.color[1],
            vertex.color[2],
        ] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
    }
    bytes
}

/// Punto de un extremo de eje para tests (mismo espacio de mundo).
pub fn axis_endpoint(axis: u32) -> Vec3 {
    match axis {
        0 => Vec3::new(2.0, 0.0, 0.0),
        1 => Vec3::new(0.0, 2.0, 0.0),
        _ => Vec3::new(0.0, 0.0, 2.0),
    }
}
