//! Pipeline del fondo del mundo: triángulo a pantalla completa sin
//! depth que pinta el degradado del horizonte antes que la escena.

use std::slice;

use ash::vk;

use crate::{Context, Result, RhiError};

pub struct BackgroundPipeline {
    pub pipeline: vk::Pipeline,
    pub(crate) layout: vk::PipelineLayout,
}

fn spirv_words(bytes: &[u8]) -> Vec<u32> {
    bytes
        .chunks(4)
        .map(|chunk| u32::from_le_bytes(chunk.try_into().expect("palabra SPIR-V de 4 bytes")))
        .collect()
}

impl BackgroundPipeline {
    pub fn new(
        ctx: &Context,
        color_format: vk::Format,
        depth_format: vk::Format,
        camera_layout: vk::DescriptorSetLayout,
    ) -> Result<Self> {
        let device = &ctx.device;
        let vertex_words = spirv_words(include_bytes!(concat!(
            env!("OUT_DIR"),
            "/background.wgsl.vert.spv"
        )));
        let fragment_words = spirv_words(include_bytes!(concat!(
            env!("OUT_DIR"),
            "/background.wgsl.frag.spv"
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
        let vertex_input = vk::PipelineVertexInputStateCreateInfo::default();
        let input_assembly = vk::PipelineInputAssemblyStateCreateInfo::default()
            .topology(vk::PrimitiveTopology::TRIANGLE_LIST)
            .primitive_restart_enable(false);
        let rasterization = vk::PipelineRasterizationStateCreateInfo::default()
            .polygon_mode(vk::PolygonMode::FILL)
            .cull_mode(vk::CullModeFlags::NONE)
            .front_face(vk::FrontFace::COUNTER_CLOCKWISE)
            .line_width(1.0);
        let multisample = vk::PipelineMultisampleStateCreateInfo::default()
            .rasterization_samples(vk::SampleCountFlags::TYPE_1);
        // Sin depth: es el fondo, todo se dibuja después encima.
        let depth_stencil = vk::PipelineDepthStencilStateCreateInfo::default()
            .depth_test_enable(false)
            .depth_write_enable(false);
        let color_attachment = [vk::PipelineColorBlendAttachmentState::default()
            .blend_enable(false)
            .color_write_mask(
                vk::ColorComponentFlags::R
                    | vk::ColorComponentFlags::G
                    | vk::ColorComponentFlags::B
                    | vk::ColorComponentFlags::A,
            )];
        let color_blend =
            vk::PipelineColorBlendStateCreateInfo::default().attachments(&color_attachment);
        let dynamic_states = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
        let dynamic = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dynamic_states);
        let viewport_state = vk::PipelineViewportStateCreateInfo::default()
            .viewport_count(1)
            .scissor_count(1);

        let set_layouts = [camera_layout];
        let layout_info = vk::PipelineLayoutCreateInfo::default().set_layouts(&set_layouts);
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
                .ok_or_else(|| RhiError::MissingRequirement("pipeline de fondo vacío".into()))?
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
    /// Dispositivo inactivo y pipeline fuera de uso.
    pub unsafe fn destroy(&self, device: &ash::Device) {
        unsafe {
            device.destroy_pipeline(self.pipeline, None);
            device.destroy_pipeline_layout(self.layout, None);
        }
    }
}
