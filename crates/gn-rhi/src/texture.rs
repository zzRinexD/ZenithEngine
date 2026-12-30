//! Textura 2D en GPU con subida por staging y mipmaps por blit (2c).

use std::slice;

use ash::vk;
use gn_core::compressed_texture::{CompressedTextureData, CompressedTextureFormat};
use gn_log::info;

use crate::{Context, GpuAllocator, Result, RhiError};

/// Textura con su view y memoria. Se destruye antes que el allocator/device.
pub struct Texture {
    pub image: vk::Image,
    pub view: vk::ImageView,
    pub format: vk::Format,
    pub width: u32,
    pub height: u32,
    pub mip_levels: u32,
    allocation: gpu_allocator::vulkan::Allocation,
}

/// Número de niveles de mipmap: floor(log2(max(w,h))) + 1.
pub fn mip_level_count(width: u32, height: u32) -> u32 {
    let max = width.max(height).max(1);
    32 - max.leading_zeros()
}

/// Dimensiones del nivel `level` (mitad por nivel, mínimo 1). El último es 1x1.
pub fn mip_dimensions(width: u32, height: u32, level: u32) -> (u32, u32) {
    ((width >> level).max(1), (height >> level).max(1))
}

/// Comprueba que el formato soporte blit lineal (src/dst + filter lineal).
pub fn supports_linear_blit(properties: vk::FormatProperties) -> bool {
    properties
        .optimal_tiling_features
        .contains(vk::FormatFeatureFlags::BLIT_SRC)
        && properties
            .optimal_tiling_features
            .contains(vk::FormatFeatureFlags::BLIT_DST)
        && properties
            .optimal_tiling_features
            .contains(vk::FormatFeatureFlags::SAMPLED_IMAGE_FILTER_LINEAR)
}

/// Crea la imagen, la view y sube los píxeles RGBA8 con staging + mipmaps.
pub fn create_texture(
    ctx: &Context,
    allocator: &mut GpuAllocator,
    width: u32,
    height: u32,
    pixels: &[u8],
    format: vk::Format,
) -> Result<Texture> {
    // SAFETY: consulta de propiedades de formato con dispositivo válido.
    let properties = unsafe {
        ctx.instance
            .get_physical_device_format_properties(ctx.physical_device, format)
    };
    if !supports_linear_blit(properties) {
        return Err(RhiError::MissingRequirement(format!(
            "el formato {format:?} no soporta blit lineal (BLIT_SRC/BLIT_DST/SAMPLED_IMAGE_FILTER_LINEAR)"
        )));
    }

    let mip_levels = mip_level_count(width, height);
    let image_info = vk::ImageCreateInfo::default()
        .image_type(vk::ImageType::TYPE_2D)
        .format(format)
        .extent(vk::Extent3D {
            width,
            height,
            depth: 1,
        })
        .mip_levels(mip_levels)
        .array_layers(1)
        .samples(vk::SampleCountFlags::TYPE_1)
        .tiling(vk::ImageTiling::OPTIMAL)
        .usage(
            vk::ImageUsageFlags::TRANSFER_DST
                | vk::ImageUsageFlags::TRANSFER_SRC
                | vk::ImageUsageFlags::SAMPLED,
        )
        .sharing_mode(vk::SharingMode::EXCLUSIVE)
        .initial_layout(vk::ImageLayout::UNDEFINED);

    // SAFETY: estructura válida y dispositivo activo; el handle se guarda.
    let image = unsafe { ctx.device.create_image(&image_info, None)? };
    let requirements = unsafe { ctx.device.get_image_memory_requirements(image) };
    let allocation = allocator.allocate_image(requirements)?;
    // SAFETY: memoria/offset reservados por gpu-allocator para `image`.
    unsafe {
        ctx.device
            .bind_image_memory(image, allocation.memory(), allocation.offset())?
    };

    let view_info = vk::ImageViewCreateInfo::default()
        .image(image)
        .view_type(vk::ImageViewType::TYPE_2D)
        .format(format)
        .components(vk::ComponentMapping::default())
        .subresource_range(
            vk::ImageSubresourceRange::default()
                .aspect_mask(vk::ImageAspectFlags::COLOR)
                .base_mip_level(0)
                .level_count(mip_levels)
                .base_array_layer(0)
                .layer_count(1),
        );
    // SAFETY: imagen y formato válidos; la view se guarda hasta su destrucción.
    let view = unsafe { ctx.device.create_image_view(&view_info, None)? };

    // Staging HOST_VISIBLE con los píxeles.
    let mut staging = allocator.create_buffer(
        pixels.len() as u64,
        vk::BufferUsageFlags::TRANSFER_SRC,
        gpu_allocator::MemoryLocation::CpuToGpu,
    )?;
    allocator.write_bytes(&mut staging, pixels)?;

    // Command buffer de un solo uso + fence (D39).
    // SAFETY: pool propio, buffers vivos, sin trabajo en vuelo.
    unsafe {
        let pool_info =
            vk::CommandPoolCreateInfo::default().queue_family_index(ctx.queue_family_index);
        let pool = ctx.device.create_command_pool(&pool_info, None)?;
        let allocate = vk::CommandBufferAllocateInfo::default()
            .command_pool(pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(1);
        let command_buffer = ctx.device.allocate_command_buffers(&allocate)?[0];
        ctx.device.begin_command_buffer(
            command_buffer,
            &vk::CommandBufferBeginInfo::default()
                .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
        )?;

        let to_transfer = vk::ImageMemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::TOP_OF_PIPE)
            .src_access_mask(vk::AccessFlags2::NONE)
            .dst_stage_mask(vk::PipelineStageFlags2::TRANSFER)
            .dst_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
            .old_layout(vk::ImageLayout::UNDEFINED)
            .new_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .image(image)
            .subresource_range(
                vk::ImageSubresourceRange::default()
                    .aspect_mask(vk::ImageAspectFlags::COLOR)
                    .base_mip_level(0)
                    .level_count(mip_levels)
                    .base_array_layer(0)
                    .layer_count(1),
            );
        ctx.device.cmd_pipeline_barrier2(
            command_buffer,
            &vk::DependencyInfo::default().image_memory_barriers(slice::from_ref(&to_transfer)),
        );

        let copy = vk::BufferImageCopy::default()
            .buffer_offset(0)
            .buffer_row_length(0)
            .buffer_image_height(0)
            .image_subresource(
                vk::ImageSubresourceLayers::default()
                    .aspect_mask(vk::ImageAspectFlags::COLOR)
                    .mip_level(0)
                    .base_array_layer(0)
                    .layer_count(1),
            )
            .image_offset(vk::Offset3D::default())
            .image_extent(vk::Extent3D {
                width,
                height,
                depth: 1,
            });
        ctx.device.cmd_copy_buffer_to_image(
            command_buffer,
            staging.buffer,
            image,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            slice::from_ref(&copy),
        );

        // Mipmaps por blit lineal.
        for level in 1..mip_levels {
            let src_width = (width >> (level - 1)).max(1);
            let src_height = (height >> (level - 1)).max(1);
            let dst_width = (width >> level).max(1);
            let dst_height = (height >> level).max(1);

            let to_src = vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::TRANSFER)
                .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                .dst_stage_mask(vk::PipelineStageFlags2::TRANSFER)
                .dst_access_mask(vk::AccessFlags2::TRANSFER_READ)
                .old_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                .new_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .image(image)
                .subresource_range(
                    vk::ImageSubresourceRange::default()
                        .aspect_mask(vk::ImageAspectFlags::COLOR)
                        .base_mip_level(level - 1)
                        .level_count(1)
                        .base_array_layer(0)
                        .layer_count(1),
                );
            let to_dst = vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::TOP_OF_PIPE)
                .src_access_mask(vk::AccessFlags2::NONE)
                .dst_stage_mask(vk::PipelineStageFlags2::TRANSFER)
                .dst_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                .old_layout(vk::ImageLayout::UNDEFINED)
                .new_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .image(image)
                .subresource_range(
                    vk::ImageSubresourceRange::default()
                        .aspect_mask(vk::ImageAspectFlags::COLOR)
                        .base_mip_level(level)
                        .level_count(1)
                        .base_array_layer(0)
                        .layer_count(1),
                );
            ctx.device.cmd_pipeline_barrier2(
                command_buffer,
                &vk::DependencyInfo::default().image_memory_barriers(&[to_src, to_dst]),
            );

            let blit = vk::ImageBlit::default()
                .src_subresource(
                    vk::ImageSubresourceLayers::default()
                        .aspect_mask(vk::ImageAspectFlags::COLOR)
                        .mip_level(level - 1)
                        .base_array_layer(0)
                        .layer_count(1),
                )
                .src_offsets([
                    vk::Offset3D::default(),
                    vk::Offset3D {
                        x: src_width as i32,
                        y: src_height as i32,
                        z: 1,
                    },
                ])
                .dst_subresource(
                    vk::ImageSubresourceLayers::default()
                        .aspect_mask(vk::ImageAspectFlags::COLOR)
                        .mip_level(level)
                        .base_array_layer(0)
                        .layer_count(1),
                )
                .dst_offsets([
                    vk::Offset3D::default(),
                    vk::Offset3D {
                        x: dst_width as i32,
                        y: dst_height as i32,
                        z: 1,
                    },
                ]);
            ctx.device.cmd_blit_image(
                command_buffer,
                image,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                image,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                slice::from_ref(&blit),
                vk::Filter::LINEAR,
            );
        }

        // Todas las mips a SHADER_READ_ONLY_OPTIMAL. El nivel 0 quedó en
        // TRANSFER_SRC_OPTIMAL (se usó como fuente del último blit); el resto
        // quedó en TRANSFER_DST_OPTIMAL.
        let base_barrier = |old_layout, base, count| {
            vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::TRANSFER)
                .src_access_mask(vk::AccessFlags2::TRANSFER_READ)
                .dst_stage_mask(vk::PipelineStageFlags2::FRAGMENT_SHADER)
                .dst_access_mask(vk::AccessFlags2::SHADER_READ)
                .old_layout(old_layout)
                .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .image(image)
                .subresource_range(
                    vk::ImageSubresourceRange::default()
                        .aspect_mask(vk::ImageAspectFlags::COLOR)
                        .base_mip_level(base)
                        .level_count(count)
                        .base_array_layer(0)
                        .layer_count(1),
                )
        };
        let barriers: Vec<vk::ImageMemoryBarrier2> = if mip_levels > 1 {
            vec![
                base_barrier(vk::ImageLayout::TRANSFER_SRC_OPTIMAL, 0, 1),
                base_barrier(vk::ImageLayout::TRANSFER_DST_OPTIMAL, 1, mip_levels - 1),
            ]
        } else {
            vec![base_barrier(vk::ImageLayout::TRANSFER_DST_OPTIMAL, 0, 1)]
        };
        ctx.device.cmd_pipeline_barrier2(
            command_buffer,
            &vk::DependencyInfo::default().image_memory_barriers(&barriers),
        );

        ctx.device.end_command_buffer(command_buffer)?;
        let fence = ctx
            .device
            .create_fence(&vk::FenceCreateInfo::default(), None)?;
        ctx.device.queue_submit(
            ctx.queue,
            slice::from_ref(
                &vk::SubmitInfo::default().command_buffers(slice::from_ref(&command_buffer)),
            ),
            fence,
        )?;
        ctx.device
            .wait_for_fences(slice::from_ref(&fence), true, u64::MAX)?;
        ctx.device.destroy_fence(fence, None);
        ctx.device.destroy_command_pool(pool, None);
    }
    allocator.destroy_buffer(staging)?;

    info!(
        "textura: {}x{}, formato={:?}, mips={}",
        width, height, format, mip_levels
    );
    Ok(Texture {
        image,
        view,
        format,
        width,
        height,
        mip_levels,
        allocation,
    })
}

/// Crea una textura a partir de datos ya comprimidos (BC1/BC3/BC7), con
/// mipmaps pre-generados. Sube cada nivel por copia directa (sin blit).
pub fn create_texture_compressed(
    ctx: &Context,
    allocator: &mut GpuAllocator,
    data: &CompressedTextureData,
) -> Result<Texture> {
    // Verificar soporte de compresión BC.
    let features = unsafe {
        ctx.instance
            .get_physical_device_features(ctx.physical_device)
    };
    if features.texture_compression_bc == 0 {
        return Err(RhiError::MissingRequirement(
            "la GPU no soporta textureCompressionBC".into(),
        ));
    }
    let format = match data.format {
        CompressedTextureFormat::Bc1Srgb => vk::Format::BC1_RGBA_SRGB_BLOCK,
        CompressedTextureFormat::Bc3Srgb => vk::Format::BC3_SRGB_BLOCK,
        CompressedTextureFormat::Bc7Srgb => vk::Format::BC7_SRGB_BLOCK,
        CompressedTextureFormat::Bc1Unorm => vk::Format::BC1_RGBA_UNORM_BLOCK,
        CompressedTextureFormat::Bc3Unorm => vk::Format::BC3_UNORM_BLOCK,
        CompressedTextureFormat::Bc7Unorm => vk::Format::BC7_UNORM_BLOCK,
    };
    let mip_levels = data.mips.len() as u32;
    if mip_levels == 0 {
        return Err(RhiError::MissingRequirement("sin mipmaps".into()));
    }
    let image_info = vk::ImageCreateInfo::default()
        .image_type(vk::ImageType::TYPE_2D)
        .format(format)
        .extent(vk::Extent3D {
            width: data.width,
            height: data.height,
            depth: 1,
        })
        .mip_levels(mip_levels)
        .array_layers(1)
        .samples(vk::SampleCountFlags::TYPE_1)
        .tiling(vk::ImageTiling::OPTIMAL)
        .usage(vk::ImageUsageFlags::TRANSFER_DST | vk::ImageUsageFlags::SAMPLED)
        .sharing_mode(vk::SharingMode::EXCLUSIVE)
        .initial_layout(vk::ImageLayout::UNDEFINED);
    let image = unsafe { ctx.device.create_image(&image_info, None)? };
    let requirements = unsafe { ctx.device.get_image_memory_requirements(image) };
    let allocation = allocator.allocate_image(requirements)?;
    unsafe {
        ctx.device
            .bind_image_memory(image, allocation.memory(), allocation.offset())?
    };
    let view_info = vk::ImageViewCreateInfo::default()
        .image(image)
        .view_type(vk::ImageViewType::TYPE_2D)
        .format(format)
        .subresource_range(
            vk::ImageSubresourceRange::default()
                .aspect_mask(vk::ImageAspectFlags::COLOR)
                .base_mip_level(0)
                .level_count(mip_levels)
                .base_array_layer(0)
                .layer_count(1),
        );
    let view = unsafe { ctx.device.create_image_view(&view_info, None)? };

    // Staging buffer con todos los mipmaps.
    let total_bytes: u64 = data.mips.iter().map(|mip| mip.data.len() as u64).sum();
    let mut staging = allocator.create_buffer(
        total_bytes.max(1),
        vk::BufferUsageFlags::TRANSFER_SRC,
        gpu_allocator::MemoryLocation::CpuToGpu,
    )?;
    let mut offset = 0u64;
    for mip in &data.mips {
        allocator.write_bytes_at(&mut staging, offset, &mip.data)?;
        offset += mip.data.len() as u64;
    }

    unsafe {
        let pool_info =
            vk::CommandPoolCreateInfo::default().queue_family_index(ctx.queue_family_index);
        let pool = ctx.device.create_command_pool(&pool_info, None)?;
        let allocate = vk::CommandBufferAllocateInfo::default()
            .command_pool(pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(1);
        let command_buffer = ctx.device.allocate_command_buffers(&allocate)?[0];
        ctx.device.begin_command_buffer(
            command_buffer,
            &vk::CommandBufferBeginInfo::default()
                .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
        )?;

        let to_transfer = vk::ImageMemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::TOP_OF_PIPE)
            .src_access_mask(vk::AccessFlags2::NONE)
            .dst_stage_mask(vk::PipelineStageFlags2::TRANSFER)
            .dst_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
            .old_layout(vk::ImageLayout::UNDEFINED)
            .new_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .image(image)
            .subresource_range(
                vk::ImageSubresourceRange::default()
                    .aspect_mask(vk::ImageAspectFlags::COLOR)
                    .base_mip_level(0)
                    .level_count(mip_levels)
                    .base_array_layer(0)
                    .layer_count(1),
            );
        ctx.device.cmd_pipeline_barrier2(
            command_buffer,
            &vk::DependencyInfo::default().image_memory_barriers(slice::from_ref(&to_transfer)),
        );

        let mut buffer_offset = 0u64;
        for (level, mip) in data.mips.iter().enumerate() {
            let copy = vk::BufferImageCopy::default()
                .buffer_offset(buffer_offset)
                .buffer_row_length(0)
                .buffer_image_height(0)
                .image_subresource(
                    vk::ImageSubresourceLayers::default()
                        .aspect_mask(vk::ImageAspectFlags::COLOR)
                        .mip_level(level as u32)
                        .base_array_layer(0)
                        .layer_count(1),
                )
                .image_offset(vk::Offset3D::default())
                .image_extent(vk::Extent3D {
                    width: mip.width,
                    height: mip.height,
                    depth: 1,
                });
            ctx.device.cmd_copy_buffer_to_image(
                command_buffer,
                staging.buffer,
                image,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                slice::from_ref(&copy),
            );
            buffer_offset += mip.data.len() as u64;
        }

        let to_read = vk::ImageMemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::TRANSFER)
            .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
            .dst_stage_mask(vk::PipelineStageFlags2::FRAGMENT_SHADER)
            .dst_access_mask(vk::AccessFlags2::SHADER_READ)
            .old_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
            .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .image(image)
            .subresource_range(
                vk::ImageSubresourceRange::default()
                    .aspect_mask(vk::ImageAspectFlags::COLOR)
                    .base_mip_level(0)
                    .level_count(mip_levels)
                    .base_array_layer(0)
                    .layer_count(1),
            );
        ctx.device.cmd_pipeline_barrier2(
            command_buffer,
            &vk::DependencyInfo::default().image_memory_barriers(slice::from_ref(&to_read)),
        );

        ctx.device.end_command_buffer(command_buffer)?;
        let fence = ctx
            .device
            .create_fence(&vk::FenceCreateInfo::default(), None)?;
        ctx.device.queue_submit(
            ctx.queue,
            slice::from_ref(
                &vk::SubmitInfo::default().command_buffers(slice::from_ref(&command_buffer)),
            ),
            fence,
        )?;
        ctx.device
            .wait_for_fences(slice::from_ref(&fence), true, u64::MAX)?;
        ctx.device.destroy_fence(fence, None);
        ctx.device.destroy_command_pool(pool, None);
    }
    allocator.destroy_buffer(staging)?;

    info!(
        "textura comprimida: {}x{}, formato={:?}, mips={}",
        data.width, data.height, format, mip_levels
    );
    Ok(Texture {
        image,
        view,
        format,
        width: data.width,
        height: data.height,
        mip_levels,
        allocation,
    })
}

/// Destruye view, imagen y libera memoria (antes que el allocator/device).
pub fn destroy_texture(
    ctx: &Context,
    allocator: &mut GpuAllocator,
    texture: Texture,
) -> Result<()> {
    // SAFETY: sin trabajo en vuelo; se destruye una sola vez.
    unsafe {
        ctx.device.destroy_image_view(texture.view, None);
        ctx.device.destroy_image(texture.image, None);
    }
    allocator.free_image(texture.allocation)
}

/// Crea el sampler del material (linear, mipmap linear, repeat).
/// Rango de LOD del sampler para una textura con `mip_levels` niveles.
///
/// `max_lod` es el último nivel existente (`mip_levels - 1`): fijarlo explícito
/// no depende del clamp del driver y documenta la intención. Con 0 o 1 niveles
/// el único nivel muestreable es el 0.
pub fn sampler_lod_range(mip_levels: u32) -> (f32, f32) {
    (0.0, mip_levels.saturating_sub(1) as f32)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextureWrapMode {
    Repeat,
    Clamp,
}

pub fn create_sampler(
    ctx: &Context,
    anisotropy: bool,
    mip_levels: u32,
    wrap: TextureWrapMode,
) -> Result<vk::Sampler> {
    let (min_lod, max_lod) = sampler_lod_range(mip_levels);
    let address_mode = match wrap {
        TextureWrapMode::Repeat => vk::SamplerAddressMode::REPEAT,
        TextureWrapMode::Clamp => vk::SamplerAddressMode::CLAMP_TO_EDGE,
    };
    let info = vk::SamplerCreateInfo::default()
        .mag_filter(vk::Filter::LINEAR)
        .min_filter(vk::Filter::LINEAR)
        .mipmap_mode(vk::SamplerMipmapMode::LINEAR)
        .address_mode_u(address_mode)
        .address_mode_v(address_mode)
        .address_mode_w(address_mode)
        .anisotropy_enable(anisotropy)
        .max_anisotropy(if anisotropy { 16.0 } else { 1.0 })
        .mip_lod_bias(0.0)
        .min_lod(min_lod)
        .max_lod(max_lod);
    // SAFETY: estructura válida; el sampler se guarda hasta su destrucción.
    Ok(unsafe { ctx.device.create_sampler(&info, None)? })
}

/// Píxel procedural (RGBA8) para una textura 256x256 asimétrica.
/// Tablero de 16x16 + "F" roja en la esquina superior izquierda.
pub fn procedural_pixel(x: u32, y: u32) -> [u8; 4] {
    let tile = 16;
    let checker = ((x / tile) + (y / tile)).is_multiple_of(2);
    let mut color = if checker {
        [200u8, 200, 200, 255]
    } else {
        [60u8, 60, 60, 255]
    };

    // "F" en la esquina superior izquierda (zona 64x64).
    let fx = x;
    let fy = y;
    let in_f = (0..64).contains(&fx) && (0..64).contains(&fy) && {
        let stem = (8..20).contains(&fx) && (8..56).contains(&fy);
        let top = (8..20).contains(&fy) && (8..48).contains(&fx);
        let mid = (28..40).contains(&fy) && (8..40).contains(&fx);
        stem || top || mid
    };
    if in_f {
        color = [220u8, 30, 30, 255];
    }
    color
}

/// Genera una textura RGBA8 procedural de `size`x`size`.
pub fn procedural_pixels(size: u32) -> Vec<u8> {
    let mut pixels = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            pixels.extend_from_slice(&procedural_pixel(x, y));
        }
    }
    pixels
}

/// Crea un cubemap (6 caras) RGBA8 con staging por capa. mip_levels=1.
pub fn create_cubemap(
    ctx: &Context,
    allocator: &mut GpuAllocator,
    width: u32,
    height: u32,
    faces: [&[u8]; 6],
    format: vk::Format,
) -> Result<Texture> {
    let layer_size = (width * height * 4) as u64;
    let total_bytes = layer_size * 6;

    let image_info = vk::ImageCreateInfo::default()
        .flags(vk::ImageCreateFlags::CUBE_COMPATIBLE)
        .image_type(vk::ImageType::TYPE_2D)
        .format(format)
        .extent(vk::Extent3D {
            width,
            height,
            depth: 1,
        })
        .mip_levels(1)
        .array_layers(6)
        .samples(vk::SampleCountFlags::TYPE_1)
        .tiling(vk::ImageTiling::OPTIMAL)
        .usage(vk::ImageUsageFlags::TRANSFER_DST | vk::ImageUsageFlags::SAMPLED)
        .sharing_mode(vk::SharingMode::EXCLUSIVE)
        .initial_layout(vk::ImageLayout::UNDEFINED);

    let image = unsafe { ctx.device.create_image(&image_info, None)? };
    let requirements = unsafe { ctx.device.get_image_memory_requirements(image) };
    let allocation = allocator.allocate_image(requirements)?;
    unsafe {
        ctx.device
            .bind_image_memory(image, allocation.memory(), allocation.offset())?
    };

    let view_info = vk::ImageViewCreateInfo::default()
        .image(image)
        .view_type(vk::ImageViewType::CUBE)
        .format(format)
        .components(vk::ComponentMapping::default())
        .subresource_range(
            vk::ImageSubresourceRange::default()
                .aspect_mask(vk::ImageAspectFlags::COLOR)
                .base_mip_level(0)
                .level_count(1)
                .base_array_layer(0)
                .layer_count(6),
        );
    let view = unsafe { ctx.device.create_image_view(&view_info, None)? };

    // Staging con las 6 caras concatenadas.
    let mut staging = allocator.create_buffer(
        total_bytes.max(1),
        vk::BufferUsageFlags::TRANSFER_SRC,
        gpu_allocator::MemoryLocation::CpuToGpu,
    )?;
    let mut off = 0u64;
    for face in &faces {
        allocator.write_bytes_at(&mut staging, off, face)?;
        off += face.len() as u64;
    }

    unsafe {
        let pool_info =
            vk::CommandPoolCreateInfo::default().queue_family_index(ctx.queue_family_index);
        let pool = ctx.device.create_command_pool(&pool_info, None)?;
        let allocate = vk::CommandBufferAllocateInfo::default()
            .command_pool(pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(1);
        let command_buffer = ctx.device.allocate_command_buffers(&allocate)?[0];
        ctx.device.begin_command_buffer(
            command_buffer,
            &vk::CommandBufferBeginInfo::default()
                .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
        )?;

        let to_transfer = vk::ImageMemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::TOP_OF_PIPE)
            .src_access_mask(vk::AccessFlags2::NONE)
            .dst_stage_mask(vk::PipelineStageFlags2::TRANSFER)
            .dst_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
            .old_layout(vk::ImageLayout::UNDEFINED)
            .new_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .image(image)
            .subresource_range(
                vk::ImageSubresourceRange::default()
                    .aspect_mask(vk::ImageAspectFlags::COLOR)
                    .base_mip_level(0)
                    .level_count(1)
                    .base_array_layer(0)
                    .layer_count(6),
            );
        ctx.device.cmd_pipeline_barrier2(
            command_buffer,
            &vk::DependencyInfo::default().image_memory_barriers(slice::from_ref(&to_transfer)),
        );

        let mut buffer_offset = 0u64;
        for layer in 0..6u32 {
            let copy = vk::BufferImageCopy::default()
                .buffer_offset(buffer_offset)
                .buffer_row_length(0)
                .buffer_image_height(0)
                .image_subresource(
                    vk::ImageSubresourceLayers::default()
                        .aspect_mask(vk::ImageAspectFlags::COLOR)
                        .mip_level(0)
                        .base_array_layer(layer)
                        .layer_count(1),
                )
                .image_offset(vk::Offset3D::default())
                .image_extent(vk::Extent3D {
                    width,
                    height,
                    depth: 1,
                });
            ctx.device.cmd_copy_buffer_to_image(
                command_buffer,
                staging.buffer,
                image,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                slice::from_ref(&copy),
            );
            buffer_offset += layer_size;
        }

        let to_read = vk::ImageMemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::TRANSFER)
            .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
            .dst_stage_mask(vk::PipelineStageFlags2::FRAGMENT_SHADER)
            .dst_access_mask(vk::AccessFlags2::SHADER_READ)
            .old_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
            .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .image(image)
            .subresource_range(
                vk::ImageSubresourceRange::default()
                    .aspect_mask(vk::ImageAspectFlags::COLOR)
                    .base_mip_level(0)
                    .level_count(1)
                    .base_array_layer(0)
                    .layer_count(6),
            );
        ctx.device.cmd_pipeline_barrier2(
            command_buffer,
            &vk::DependencyInfo::default().image_memory_barriers(slice::from_ref(&to_read)),
        );

        ctx.device.end_command_buffer(command_buffer)?;
        let fence = ctx
            .device
            .create_fence(&vk::FenceCreateInfo::default(), None)?;
        ctx.device.queue_submit(
            ctx.queue,
            slice::from_ref(
                &vk::SubmitInfo::default().command_buffers(slice::from_ref(&command_buffer)),
            ),
            fence,
        )?;
        ctx.device
            .wait_for_fences(slice::from_ref(&fence), true, u64::MAX)?;
        ctx.device.destroy_fence(fence, None);
        ctx.device.destroy_command_pool(pool, None);
    }
    allocator.destroy_buffer(staging)?;

    Ok(Texture {
        image,
        view,
        format,
        width,
        height,
        mip_levels: 1,
        allocation,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sampler_lod_range_covers_existing_levels() {
        // 9 niveles (256x256): se puede llegar al último, 8.
        assert_eq!(sampler_lod_range(9), (0.0, 8.0));
        // Un solo nivel: nunca se pide un mip inexistente.
        assert_eq!(sampler_lod_range(1), (0.0, 0.0));
        assert_eq!(sampler_lod_range(0), (0.0, 0.0));
        // Rango válido para todos los tamaños posibles.
        for levels in 0..=14 {
            let (min, max) = sampler_lod_range(levels);
            assert!(min <= max, "min {min} > max {max} con {levels} niveles");
        }
    }

    #[test]
    fn mip_levels_for_various_sizes() {
        assert_eq!(mip_level_count(1, 1), 1);
        assert_eq!(mip_level_count(2, 2), 2);
        assert_eq!(mip_level_count(256, 256), 9);
        assert_eq!(mip_level_count(900, 600), 10); // max=900 -> floor(log2 900)+1 = 10
        assert_eq!(mip_level_count(100, 100), 7); // floor(log2 100)+1 = 7
        assert_eq!(mip_level_count(3, 5), 3); // max=5 -> 3
        // No potencia de 2 (pedido 3b.1): 100x60, 5x3, 1x7.
        assert_eq!(mip_level_count(100, 60), 7); // max=100 -> 7
        assert_eq!(mip_level_count(5, 3), 3); // max=5 -> 3
        assert_eq!(mip_level_count(1, 7), 3); // max=7 -> 3
        // El último nivel siempre es 1x1.
        for (w, h) in [(100u32, 60u32), (5, 3), (1, 7), (256, 256)] {
            let last = mip_level_count(w, h) - 1;
            assert_eq!(mip_dimensions(w, h, last), (1, 1), "último nivel {w}x{h}");
        }
    }

    #[test]
    fn procedural_f_is_asymmetric() {
        // Dentro de la F (tallo) y fuera (tablero) deben diferir.
        let inside = procedural_pixel(12, 30);
        let outside = procedural_pixel(200, 200);
        assert!(inside != outside);
        assert_eq!(inside, [220, 30, 30, 255]);
        // Esquina superior izquierda es F; la inferior derecha no.
        assert_eq!(procedural_pixel(10, 10), [220, 30, 30, 255]);
        assert_ne!(procedural_pixel(250, 250), [220, 30, 30, 255]);
    }

    #[test]
    fn linear_blit_detection_is_pure() {
        let mut props = vk::FormatProperties::default();
        assert!(!supports_linear_blit(props));
        props.optimal_tiling_features = vk::FormatFeatureFlags::BLIT_SRC
            | vk::FormatFeatureFlags::BLIT_DST
            | vk::FormatFeatureFlags::SAMPLED_IMAGE_FILTER_LINEAR;
        assert!(supports_linear_blit(props));
    }
}
