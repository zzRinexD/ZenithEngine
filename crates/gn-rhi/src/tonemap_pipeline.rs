//! Pipeline de tonemap (Khronos PBR Neutral) fullscreen: lee la escena HDR
//! (RGBA16F) y escribe al destino sRGB actual.

use std::slice;

use ash::vk;

use crate::{Context, Result, RhiError};

pub struct TonemapPipeline {
    pub pipeline: vk::Pipeline,
    pub(crate) layout: vk::PipelineLayout,
    pub(crate) set_layout: vk::DescriptorSetLayout,
}

fn spirv_words(bytes: &[u8]) -> Vec<u32> {
    bytes
        .chunks(4)
        .map(|chunk| u32::from_le_bytes(chunk.try_into().expect("palabra SPIR-V de 4 bytes")))
        .collect()
}

impl TonemapPipeline {
    pub fn new(ctx: &Context, color_format: vk::Format) -> Result<Self> {
        let device = &ctx.device;
        let vertex_words = spirv_words(include_bytes!(concat!(
            env!("OUT_DIR"),
            "/tonemap.wgsl.vert.spv"
        )));
        let fragment_words = spirv_words(include_bytes!(concat!(
            env!("OUT_DIR"),
            "/tonemap.wgsl.frag.spv"
        )));

        let vert_info = vk::ShaderModuleCreateInfo::default().code(&vertex_words);
        let frag_info = vk::ShaderModuleCreateInfo::default().code(&fragment_words);
        // SAFETY: bytecode válido del build.
        let vert_module = unsafe { device.create_shader_module(&vert_info, None)? };
        let frag_module = unsafe { device.create_shader_module(&frag_info, None)? };

        let vert_entry = std::ffi::CStr::from_bytes_with_nul(b"vs_main\0").expect("entry");
        let frag_entry = std::ffi::CStr::from_bytes_with_nul(b"fs_main\0").expect("entry");
        let stages = [
            vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::VERTEX)
                .module(vert_module)
                .name(vert_entry),
            vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::FRAGMENT)
                .module(frag_module)
                .name(frag_entry),
        ];

        // Set 0: escena HDR (imagen + sampler).
        let bindings = [
            vk::DescriptorSetLayoutBinding::default()
                .binding(0)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT),
            vk::DescriptorSetLayoutBinding::default()
                .binding(1)
                .descriptor_type(vk::DescriptorType::SAMPLER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT),
        ];
        let set_layout_info = vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings);
        // SAFETY: bindings válidos.
        let set_layout = unsafe { device.create_descriptor_set_layout(&set_layout_info, None)? };

        let push_range = vk::PushConstantRange::default()
            .stage_flags(vk::ShaderStageFlags::FRAGMENT)
            .offset(0)
            .size(16);
        let layouts = [set_layout];
        let pipeline_layout_info = vk::PipelineLayoutCreateInfo::default()
            .set_layouts(&layouts)
            .push_constant_ranges(slice::from_ref(&push_range));
        // SAFETY: layout válido.
        let layout = unsafe { device.create_pipeline_layout(&pipeline_layout_info, None)? };

        let vertex_input = vk::PipelineVertexInputStateCreateInfo::default();
        let input_assembly = vk::PipelineInputAssemblyStateCreateInfo::default()
            .topology(vk::PrimitiveTopology::TRIANGLE_LIST);
        let viewport_state = vk::PipelineViewportStateCreateInfo::default()
            .viewport_count(1)
            .scissor_count(1);
        let rasterization = vk::PipelineRasterizationStateCreateInfo::default()
            .polygon_mode(vk::PolygonMode::FILL)
            .cull_mode(vk::CullModeFlags::NONE)
            .front_face(vk::FrontFace::COUNTER_CLOCKWISE)
            .line_width(1.0);
        let multisample = vk::PipelineMultisampleStateCreateInfo::default()
            .rasterization_samples(vk::SampleCountFlags::TYPE_1);
        let color_blend_attachment = vk::PipelineColorBlendAttachmentState::default()
            .color_write_mask(vk::ColorComponentFlags::RGBA)
            .blend_enable(false);
        let color_blend = vk::PipelineColorBlendStateCreateInfo::default()
            .attachments(slice::from_ref(&color_blend_attachment));
        let dynamic_states = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
        let dynamic = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dynamic_states);

        let mut rendering = vk::PipelineRenderingCreateInfo::default()
            .color_attachment_formats(slice::from_ref(&color_format));
        let mut create_info = vk::GraphicsPipelineCreateInfo::default()
            .stages(&stages)
            .vertex_input_state(&vertex_input)
            .input_assembly_state(&input_assembly)
            .viewport_state(&viewport_state)
            .rasterization_state(&rasterization)
            .multisample_state(&multisample)
            .color_blend_state(&color_blend)
            .dynamic_state(&dynamic)
            .layout(layout)
            .push_next(&mut rendering);

        // SAFETY: create_info válida; módulos destruidos tras la creación.
        let pipeline = unsafe {
            device
                .create_graphics_pipelines(
                    vk::PipelineCache::null(),
                    slice::from_ref(&create_info),
                    None,
                )
                .map_err(|e| e.1)?
                .into_iter()
                .next()
                .ok_or(RhiError::MissingRequirement("pipeline de tonemap".into()))?
        };
        unsafe {
            device.destroy_shader_module(vert_module, None);
            device.destroy_shader_module(frag_module, None);
        }
        Ok(Self {
            pipeline,
            layout,
            set_layout,
        })
    }

    pub fn destroy(&self, ctx: &Context) {
        unsafe {
            ctx.device.destroy_pipeline(self.pipeline, None);
            ctx.device.destroy_pipeline_layout(self.layout, None);
            ctx.device
                .destroy_descriptor_set_layout(self.set_layout, None);
        }
    }
}
