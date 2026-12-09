//! Depth buffer con reverse-Z (D29/D31).

use ash::vk;
use gpu_allocator::vulkan::Allocation;

use crate::{Context, GpuAllocator, Result, RhiError};

/// Formato de depth elegido (reverse-Z): D32_SFLOAT, con alternativa
/// D24_UNORM_S8_UINT si el driver no soporta attachment.
pub fn choose_depth_format(ctx: &Context) -> Result<vk::Format> {
    for candidate in [vk::Format::D32_SFLOAT, vk::Format::D24_UNORM_S8_UINT] {
        // SAFETY: consulta de propiedades de formato con dispositivo válido.
        let properties = unsafe {
            ctx.instance
                .get_physical_device_format_properties(ctx.physical_device, candidate)
        };
        if properties
            .optimal_tiling_features
            .contains(vk::FormatFeatureFlags::DEPTH_STENCIL_ATTACHMENT)
        {
            return Ok(candidate);
        }
    }
    Err(RhiError::MissingRequirement(
        "ningún formato de depth soporta DEPTH_STENCIL_ATTACHMENT".into(),
    ))
}

/// Una imagen de depth con su view. Se destruye antes que el allocator.
pub struct DepthImage {
    pub image: vk::Image,
    pub view: vk::ImageView,
    allocation: Allocation,
}

/// Crea la imagen de depth y su view con el allocator.
pub fn create_depth(
    ctx: &Context,
    allocator: &mut GpuAllocator,
    format: vk::Format,
    extent: vk::Extent2D,
) -> Result<DepthImage> {
    create_depth_with_usage(
        ctx,
        allocator,
        format,
        extent,
        vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT,
    )
}

/// Igual que `create_depth` pero con `usage` explícito. El mapa de sombras usa
/// `DEPTH_STENCIL_ATTACHMENT | SAMPLED | TRANSFER_SRC` (attachment ahora,
/// muestreo en 4c.2 y lectura para el dump).
pub fn create_depth_with_usage(
    ctx: &Context,
    allocator: &mut GpuAllocator,
    format: vk::Format,
    extent: vk::Extent2D,
    usage: vk::ImageUsageFlags,
) -> Result<DepthImage> {
    let info = vk::ImageCreateInfo::default()
        .image_type(vk::ImageType::TYPE_2D)
        .format(format)
        .extent(extent.into())
        .mip_levels(1)
        .array_layers(1)
        .samples(vk::SampleCountFlags::TYPE_1)
        .tiling(vk::ImageTiling::OPTIMAL)
        .usage(usage)
        .sharing_mode(vk::SharingMode::EXCLUSIVE)
        .initial_layout(vk::ImageLayout::UNDEFINED);

    // SAFETY: estructura válida y dispositivo activo; el handle se guarda en
    // `DepthImage` hasta su destrucción explícita.
    let image = unsafe { ctx.device.create_image(&info, None)? };
    let requirements = unsafe { ctx.device.get_image_memory_requirements(image) };

    let allocation = allocator.allocate_image(requirements)?;
    // SAFETY: memoria y offset son los que gpu-allocator reservó para `image`.
    unsafe {
        ctx.device
            .bind_image_memory(image, allocation.memory(), allocation.offset())?;
    }

    let view_info = vk::ImageViewCreateInfo::default()
        .image(image)
        .view_type(vk::ImageViewType::TYPE_2D)
        .format(format)
        .subresource_range(
            vk::ImageSubresourceRange::default()
                .aspect_mask(vk::ImageAspectFlags::DEPTH)
                .base_mip_level(0)
                .level_count(1)
                .base_array_layer(0)
                .layer_count(1),
        );
    // SAFETY: imagen y formato válidos; la view se guarda hasta su destrucción.
    let view = unsafe { ctx.device.create_image_view(&view_info, None)? };

    Ok(DepthImage {
        image,
        view,
        allocation,
    })
}

/// Destruye view e imagen y libera la memoria (antes que el device).
pub fn destroy_depth(ctx: &Context, allocator: &mut GpuAllocator, depth: DepthImage) -> Result<()> {
    // SAFETY: sin trabajo en vuelo; la view y la imagen se destruyen una vez.
    unsafe {
        ctx.device.destroy_image_view(depth.view, None);
        ctx.device.destroy_image(depth.image, None);
    }
    allocator.free_image(depth.allocation)
}
