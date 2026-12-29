#![allow(dead_code)]
//! Pipeline de UI diegética 3D (`ui3d.wgsl`): quads con SDF, borde,
//! esquinas redondeadas y muestreo del atlas, proyectadas con un UBO
//! `view_proj`. El pipeline vive dentro del pase 3D con test de
//! profundidad activo (oclusa detrás de muros 3D).

use std::slice;

use ash::vk;

use crate::ui2d::UiTextAlignment;
use crate::{Context, Result, RhiError};
use gn_math::{Mat3, Vec3};

/// Vértice de UI diegética 3D (formato del `ui3d.wgsl`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Ui3dVertex {
    /// Posición en el espacio del padre (3D).
    pub position: [f32; 3],
    pub uv: [f32; 2],
    pub color: [f32; 4],
    pub border_color: [f32; 4],
    /// Posición local centrada (para el SDF).
    pub local: [f32; 2],
    pub half_size: [f32; 2],
    pub corner_radius: f32,
    pub border_width: f32,
    pub mode: f32,
}

pub struct Ui3dPipeline {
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

impl Ui3dPipeline {
    pub fn new(ctx: &Context, color_format: vk::Format, depth_format: vk::Format) -> Result<Self> {
        let device = &ctx.device;
        let vertex_words = spirv_words(include_bytes!(concat!(
            env!("OUT_DIR"),
            "/ui3d.wgsl.vert.spv"
        )));
        let fragment_words = spirv_words(include_bytes!(concat!(
            env!("OUT_DIR"),
            "/ui3d.wgsl.frag.spv"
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
            .stride(std::mem::size_of::<Ui3dVertex>() as u32)
            .input_rate(vk::VertexInputRate::VERTEX)];
        let attributes = [
            (0, vk::Format::R32G32B32_SFLOAT, 0),
            (1, vk::Format::R32G32_SFLOAT, 12),
            (2, vk::Format::R32G32B32A32_SFLOAT, 20),
            (3, vk::Format::R32G32B32A32_SFLOAT, 36),
            (4, vk::Format::R32G32_SFLOAT, 52),
            (5, vk::Format::R32G32_SFLOAT, 60),
            (6, vk::Format::R32_SFLOAT, 68),
            (7, vk::Format::R32_SFLOAT, 72),
            (8, vk::Format::R32_SFLOAT, 76),
        ]
        .map(|(location, format, offset)| {
            vk::VertexInputAttributeDescription::default()
                .location(location)
                .binding(0)
                .format(format)
                .offset(offset)
        });
        let vertex_input = vk::PipelineVertexInputStateCreateInfo::default()
            .vertex_binding_descriptions(&bindings)
            .vertex_attribute_descriptions(&attributes);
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
        // UI diegética: test de profundidad activo (ocluye detrás de
        // muros) y escritura de profundidad para particiones laterales.
        // Reverse-Z (D29): el depth de la escena es mayor cuanto más cerca.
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
            .blend_enable(true)
            .color_blend_op(vk::BlendOp::ADD)
            .src_color_blend_factor(vk::BlendFactor::SRC_ALPHA)
            .dst_color_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
            .alpha_blend_op(vk::BlendOp::ADD)
            .src_alpha_blend_factor(vk::BlendFactor::ONE)
            .dst_alpha_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)];
        let color_blend =
            vk::PipelineColorBlendStateCreateInfo::default().attachments(&color_attachment);
        let dynamic_states = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
        let dynamic = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dynamic_states);
        let viewport_state = vk::PipelineViewportStateCreateInfo::default()
            .viewport_count(1)
            .scissor_count(1);

        // WGSL declara la textura y el sampler por separado: dos bindings.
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
            // UBO con view_proj (se usa en el vertex shader).
            vk::DescriptorSetLayoutBinding::default()
                .binding(2)
                .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::VERTEX),
        ];
        let set_info = vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings);
        // SAFETY: estructura válida; el layout vive hasta el cierre.
        let set_layout = unsafe { device.create_descriptor_set_layout(&set_info, None)? };
        let set_layouts = [set_layout];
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
                .ok_or_else(|| RhiError::MissingRequirement("pipeline de UI vacío".into()))?
        };
        // SAFETY: el pipeline ya copió los módulos.
        unsafe {
            device.destroy_shader_module(vertex_module, None);
            device.destroy_shader_module(fragment_module, None);
        }
        Ok(Self {
            pipeline,
            layout,
            set_layout,
        })
    }

    /// Destruye pipeline, layout y descriptor set layout.
    ///
    /// # Safety
    /// El dispositivo debe estar inactivo y el pipeline fuera de uso.
    pub unsafe fn destroy(&self, device: &ash::Device) {
        unsafe {
            device.destroy_pipeline(self.pipeline, None);
            device.destroy_pipeline_layout(self.layout, None);
            device.destroy_descriptor_set_layout(self.set_layout, None);
        }
    }
}

impl Ui3dVertex {
    /// Convierte el rectangulo 2D resuelto del mundo (position, size,
    /// rotation, plane) y el ancla 3D (anchor) al vertice del pipeline 3D
    /// (D134, 5c.3a). Sigue la convencion de ejes de UiPlane y la misma
    /// rotacion alrededor del centro que usa UiHitRect::contains.
    pub fn from_rect(
        position: [f32; 2],
        size: [f32; 2],
        rotation: f32,
        plane: UiPlaneKind,
        anchor: [f32; 3],
        basis: Mat3,
    ) -> Option<Self> {
        if size[0] <= 0.0 || size[1] <= 0.0 {
            return None;
        }
        let (u_axis, v_axis) = match plane {
            UiPlaneKind::Xy => ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
            UiPlaneKind::Xz => ([1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
            UiPlaneKind::Zy => ([0.0, 0.0, 1.0], [0.0, 1.0, 0.0]),
        };
        let u = Vec3::from(u_axis);
        let v = Vec3::from(v_axis);
        // Rotacion inversa en el plano (mismo criterio que hit_test).
        let rad = -rotation.to_radians();
        let (c, s) = (rad.cos(), rad.sin());
        // Off = centro - esquina superior izquierda.
        let off = [size[0] * 0.5, size[1] * 0.5];
        let local = [c * off[0] - s * off[1], s * off[0] + c * off[1]];
        // Esquina superior izquierda en el espacio del plano, con la base del padre.
        let plane_point = basis * (u * position[0] + v * position[1]);
        let base = [
            anchor[0] + plane_point.x,
            anchor[1] + plane_point.y,
            anchor[2] + plane_point.z,
        ];
        Some(Self {
            position: base,
            uv: [0.0, 0.0],
            color: [1.0, 1.0, 1.0, 1.0],
            border_color: [1.0, 1.0, 1.0, 1.0],
            local,
            half_size: [size[0] * 0.5, size[1] * 0.5],
            corner_radius: 0.0,
            border_width: 0.0,
            mode: 0.0,
        })
    }
}

/// Elemento de UI diegética 3D listo para dibujar: geometría resuelta del
/// mundo (posición 2D en el plano, tamaño, rotación, ancla 3D) más las
/// propiedades visuales declaradas en el script. Es el análogo 3D de
/// [`UiItem`]; el renderer sube los vértices con `Renderer::set_ui3d_vertices`.
#[derive(Debug, Clone, PartialEq)]
pub struct Ui3dItem {
    /// Esquina superior izquierda del rectángulo en coordenadas 2D del plano
    /// (coincide con `GlobalTransform2D.position`).
    pub position: [f32; 2],
    /// Tamaño completo del rectángulo.
    pub size: [f32; 2],
    /// Rotación en grados sobre la normal del plano.
    pub rotation: f32,
    /// Capa macro: mayor se dibuja encima.
    pub layer: u32,
    /// Orden dentro de la capa (índice jerárquico de dibujo).
    pub order: u32,
    /// Plano de dibujo (XY, XZ o ZY).
    pub plane: UiPlaneKind,
    /// Ancla 3D (traslación mundial del padre) como punto de origen del plano.
    pub anchor: [f32; 3],
    /// Matriz lineal mundial del padre 3D (rotación + escala) aplicada a los
    /// ejes del plano para que el panel gire y escale con su padre.
    pub basis: Mat3,
    /// Rectángulo de recorte heredado de un padre con `clip_children`
    /// (min, max en coordenadas del plano). `None` = sin recorte (D134).
    pub clip_rect: Option<([f32; 2], [f32; 2])>,
    pub background_color: [f32; 4],
    pub border_color: [f32; 4],
    pub border_width: f32,
    pub corner_radius: f32,
    /// Clave de una textura subida con `Renderer::upload_ui_texture`.
    pub texture: Option<String>,
    pub tint_color: [f32; 4],
    pub text: String,
    pub font_size: f32,
    pub color: [f32; 4],
    pub alignment: UiTextAlignment,
    /// ¿Se dibuja? (los invisibles ni siquiera generan vértices)
    pub visible: bool,
}

impl Default for Ui3dItem {
    fn default() -> Self {
        Self {
            position: [0.0; 2],
            size: [100.0, 40.0],
            rotation: 0.0,
            layer: 1,
            order: 0,
            plane: UiPlaneKind::Xy,
            anchor: [0.0; 3],
            basis: Mat3::IDENTITY,
            clip_rect: None,
            background_color: [0.0; 4],
            border_color: [0.0; 4],
            border_width: 0.0,
            corner_radius: 0.0,
            texture: None,
            tint_color: [1.0; 4],
            text: String::new(),
            font_size: 18.0,
            color: [1.0; 4],
            alignment: UiTextAlignment::Left,
            visible: true,
        }
    }
}

/// Plano de dibujo de una UI (XY, XZ o ZY).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiPlaneKind {
    Xy,
    Xz,
    Zy,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_rect_xy_uses_plane_axes() {
        let v = Ui3dVertex::from_rect(
            [10.0, 20.0],
            [100.0, 40.0],
            0.0,
            UiPlaneKind::Xy,
            [5.0, 7.0, -3.0],
            Mat3::IDENTITY,
        )
        .expect("tamaño positivo");
        // Esquina superior izquierda en el plano XY.
        assert!((v.position[0] - 15.0).abs() < 1e-5);
        assert!((v.position[1] - 27.0).abs() < 1e-5);
        assert!((v.position[2] - (-3.0)).abs() < 1e-5);
        // Centro = esquina + S/2 en los ejes del plano.
        assert!((v.local[0] - 50.0).abs() < 1e-5);
        assert!((v.local[1] - 20.0).abs() < 1e-5);
        assert!((v.half_size[0] - 50.0).abs() < 1e-5);
        assert!((v.half_size[1] - 20.0).abs() < 1e-5);
    }

    #[test]
    fn from_rect_rejects_empty_rect() {
        assert!(
            Ui3dVertex::from_rect(
                [0.0, 0.0],
                [0.0, 0.0],
                0.0,
                UiPlaneKind::Xy,
                [0.0, 0.0, 0.0],
                Mat3::IDENTITY,
            )
            .is_none()
        );
    }

    #[test]
    fn from_rect_xz_uses_xz_axes() {
        let v = Ui3dVertex::from_rect(
            [10.0, 0.0],
            [100.0, 40.0],
            0.0,
            UiPlaneKind::Xz,
            [0.0, 5.0, 0.0],
            Mat3::IDENTITY,
        )
        .expect("tamaño positivo");
        assert!((v.position[0] - 10.0).abs() < 1e-5);
        assert!((v.position[1] - 5.0).abs() < 1e-5);
        assert!((v.position[2] - 0.0).abs() < 1e-5);
    }
}
