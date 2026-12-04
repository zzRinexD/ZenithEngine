//! Swapchain y bucle de frame con dynamic rendering y sincronización 2.

use std::{slice, sync::Arc};

use ash::{khr::swapchain, vk};
use gn_log::{info, warn};

use crate::{Context, Result, RhiError};

const FRAMES_IN_FLIGHT: usize = 2;

/// Recursos que se recrean cuando cambia el tamaño o el swapchain se invalida.
struct Bundle {
    handle: vk::SwapchainKHR,
    format: vk::Format,
    extent: vk::Extent2D,
    images: Vec<vk::Image>,
    views: Vec<vk::ImageView>,
    render_finished: Vec<vk::Semaphore>,
}

/// Renderer de color sólido. 0b-2: limpia a cornflower blue.
pub struct Renderer {
    ctx: Arc<Context>,
    swapchain_loader: swapchain::Device,
    bundle: Bundle,
    format: vk::Format,
    extent: vk::Extent2D,
    command_pool: vk::CommandPool,
    command_buffers: Vec<vk::CommandBuffer>,
    fences: Vec<vk::Fence>,
    acquire_semaphores: Vec<vk::Semaphore>,
    frame_index: usize,
    needs_recreate: bool,
    /// El driver ya retiró el swapchain actual: no se puede pasar como
    /// `old_swapchain` al recrear.
    old_retired: bool,
}

impl Renderer {
    /// Crea el swapchain y los recursos de los 2 frames en vuelo.
    pub fn new(ctx: Arc<Context>, width: u32, height: u32) -> Result<Self> {
        let swapchain_loader = swapchain::Device::new(&ctx.instance, &ctx.device);

        // SAFETY: el pool pertenece a la familia validada y se usa solo desde
        // este renderer; `RESET_COMMAND_BUFFER` permite regrabar cada frame.
        let pool_info = vk::CommandPoolCreateInfo::default()
            .queue_family_index(ctx.queue_family_index)
            .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER);
        let command_pool = unsafe { ctx.device.create_command_pool(&pool_info, None)? };

        let allocate_info = vk::CommandBufferAllocateInfo::default()
            .command_pool(command_pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(FRAMES_IN_FLIGHT as u32);
        // SAFETY: `allocate_info` es válida y el pool sigue vivo.
        let command_buffers = unsafe { ctx.device.allocate_command_buffers(&allocate_info)? };

        let semaphore_info = vk::SemaphoreCreateInfo::default();
        let fence_info = vk::FenceCreateInfo::default().flags(vk::FenceCreateFlags::SIGNALED);
        let mut fences = Vec::with_capacity(FRAMES_IN_FLIGHT);
        let mut acquire_semaphores = Vec::with_capacity(FRAMES_IN_FLIGHT);
        for _ in 0..FRAMES_IN_FLIGHT {
            // SAFETY: estructuras por defecto válidas; dispositivo creado.
            unsafe {
                fences.push(ctx.device.create_fence(&fence_info, None)?);
                acquire_semaphores.push(ctx.device.create_semaphore(&semaphore_info, None)?);
            }
        }

        let bundle = create_bundle(
            &ctx,
            &swapchain_loader,
            width,
            height,
            vk::SwapchainKHR::null(),
        )?;
        let format = bundle.format;
        let extent = bundle.extent;

        Ok(Self {
            ctx,
            swapchain_loader,
            bundle,
            format,
            extent,
            command_pool,
            command_buffers,
            fences,
            acquire_semaphores,
            frame_index: 0,
            needs_recreate: false,
            old_retired: false,
        })
    }

    /// Formato elegido para el swapchain.
    pub fn format(&self) -> vk::Format {
        self.format
    }

    /// Extent actual del swapchain.
    pub fn extent(&self) -> vk::Extent2D {
        self.extent
    }

    /// Fuerza la recreación en el próximo frame (llamado desde `on_resize`).
    pub fn invalidate(&mut self) {
        self.needs_recreate = true;
        self.old_retired = false;
    }

    /// Recrea el swapchain de forma inmediata con el nuevo tamaño.
    pub fn recreate(&mut self, width: u32, height: u32) -> Result<()> {
        if width == 0 || height == 0 {
            return Ok(());
        }
        // SAFETY: consulta de capabilities con superficie válida; mientras la
        // ventana está minimizada el driver reporta extent 0 y no se puede
        // crear un swapchain válido (VUID-07781). Lo diferimos.
        let capabilities = unsafe {
            self.ctx
                .surface_loader
                .get_physical_device_surface_capabilities(
                    self.ctx.physical_device,
                    self.ctx.surface,
                )?
        };
        if capabilities.max_image_extent.width == 0 || capabilities.max_image_extent.height == 0 {
            self.needs_recreate = true;
            return Ok(());
        }
        // SAFETY: esperamos a que no haya trabajo en vuelo antes de destruir
        // los objetos antiguos.
        unsafe { self.ctx.device.device_wait_idle()? };

        // Un swapchain retirado por el driver no vale como `old_swapchain`,
        // pero SIEMPRE hay que destruir el handle actual, esté retirado o no.
        let old_for_create = if self.old_retired {
            vk::SwapchainKHR::null()
        } else {
            self.bundle.handle
        };
        let old_to_destroy = self.bundle.handle;
        let new = create_bundle(
            &self.ctx,
            &self.swapchain_loader,
            width,
            height,
            old_for_create,
        )?;
        unsafe {
            for semaphore in &self.bundle.render_finished {
                self.ctx.device.destroy_semaphore(*semaphore, None);
            }
            for view in &self.bundle.views {
                self.ctx.device.destroy_image_view(*view, None);
            }
            // SAFETY: el handle viejo se pasó (o no) como `old_swapchain` al
            // crear `new` y ya no hay trabajo en vuelo.
            self.swapchain_loader
                .destroy_swapchain(old_to_destroy, None);
        }
        self.format = new.format;
        self.extent = new.extent;
        self.bundle = new;
        self.needs_recreate = false;
        self.old_retired = false;
        Ok(())
    }

    /// Dibuja un frame. Devuelve `Ok(())` si se saltó por recreate/minimizada.
    pub fn render(&mut self, width: u32, height: u32) -> Result<()> {
        if width == 0 || height == 0 {
            return Ok(());
        }
        if self.needs_recreate {
            self.recreate(width, height)?;
            return Ok(());
        }

        let frame = self.frame_index;
        let device = &self.ctx.device;

        // SAFETY: el fence se usa solo para este frame y ya fue esperado en
        // el ciclo anterior; no hay submit pendiente que lo referencie.
        unsafe { device.wait_for_fences(slice::from_ref(&self.fences[frame]), true, u64::MAX)? };

        let (image_index, suboptimal) = match unsafe {
            self.swapchain_loader.acquire_next_image(
                self.bundle.handle,
                u64::MAX,
                self.acquire_semaphores[frame],
                vk::Fence::null(),
            )
        } {
            Ok(result) => result,
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => {
                self.needs_recreate = true;
                self.old_retired = true;
                return Ok(());
            }
            Err(err) => return Err(err.into()),
        };
        if suboptimal {
            self.needs_recreate = true;
            self.old_retired = true;
        }

        unsafe {
            device.reset_fences(slice::from_ref(&self.fences[frame]))?;
            device.reset_command_buffer(
                self.command_buffers[frame],
                vk::CommandBufferResetFlags::RELEASE_RESOURCES,
            )?;
            self.record(frame, image_index)?;
        }

        let wait_stages = [vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT];
        let submit = vk::SubmitInfo::default()
            .wait_semaphores(slice::from_ref(&self.acquire_semaphores[frame]))
            .wait_dst_stage_mask(&wait_stages)
            .command_buffers(slice::from_ref(&self.command_buffers[frame]))
            .signal_semaphores(slice::from_ref(
                &self.bundle.render_finished[image_index as usize],
            ));

        // SAFETY: semáforos y command buffer son válidos; el fence fue reseteado.
        unsafe {
            device.queue_submit(self.ctx.queue, slice::from_ref(&submit), self.fences[frame])?;
        }

        let present = vk::PresentInfoKHR::default()
            .wait_semaphores(slice::from_ref(
                &self.bundle.render_finished[image_index as usize],
            ))
            .swapchains(slice::from_ref(&self.bundle.handle))
            .image_indices(slice::from_ref(&image_index));
        match unsafe {
            self.swapchain_loader
                .queue_present(self.ctx.queue, &present)
        } {
            Ok(true) => {
                self.needs_recreate = true;
                self.old_retired = true;
            }
            Ok(false) => {}
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR | vk::Result::SUBOPTIMAL_KHR) => {
                self.needs_recreate = true;
                self.old_retired = true;
            }
            Err(err) => return Err(err.into()),
        }

        self.frame_index = (frame + 1) % FRAMES_IN_FLIGHT;
        Ok(())
    }

    /// Graba las barreras synchronization2, dynamic rendering y el clear.
    unsafe fn record(&self, frame: usize, image_index: u32) -> Result<()> {
        let device = &self.ctx.device;
        let command_buffer = self.command_buffers[frame];
        let image = self.bundle.images[image_index as usize];
        let view = self.bundle.views[image_index as usize];
        let subresource_range = vk::ImageSubresourceRange::default()
            .aspect_mask(vk::ImageAspectFlags::COLOR)
            .base_mip_level(0)
            .level_count(1)
            .base_array_layer(0)
            .layer_count(1);

        // SAFETY: command buffer recién reseteado y no en vuelo; image/view
        // pertenecen al swapchain actual; el dispositivo tiene synchronization2.
        unsafe {
            device.begin_command_buffer(
                command_buffer,
                &vk::CommandBufferBeginInfo::default()
                    .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
            )?;

            let initial_barrier = vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::TOP_OF_PIPE)
                .src_access_mask(vk::AccessFlags2::NONE)
                .dst_stage_mask(vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT)
                .dst_access_mask(vk::AccessFlags2::COLOR_ATTACHMENT_WRITE)
                .old_layout(vk::ImageLayout::UNDEFINED)
                .new_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .image(image)
                .subresource_range(subresource_range);
            device.cmd_pipeline_barrier2(
                command_buffer,
                &vk::DependencyInfo::default()
                    .image_memory_barriers(slice::from_ref(&initial_barrier)),
            );

            let clear = vk::ClearValue {
                color: vk::ClearColorValue {
                    float32: [0.39, 0.58, 0.93, 1.0],
                },
            };
            let attachment = vk::RenderingAttachmentInfo::default()
                .image_view(view)
                .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .load_op(vk::AttachmentLoadOp::CLEAR)
                .store_op(vk::AttachmentStoreOp::STORE)
                .clear_value(clear);
            let rendering = vk::RenderingInfo::default()
                .render_area(vk::Rect2D {
                    offset: vk::Offset2D { x: 0, y: 0 },
                    extent: self.extent,
                })
                .layer_count(1)
                .color_attachments(slice::from_ref(&attachment));
            device.cmd_begin_rendering(command_buffer, &rendering);
            device.cmd_end_rendering(command_buffer);

            let final_barrier = vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT)
                .src_access_mask(vk::AccessFlags2::COLOR_ATTACHMENT_WRITE)
                .dst_stage_mask(vk::PipelineStageFlags2::BOTTOM_OF_PIPE)
                .dst_access_mask(vk::AccessFlags2::NONE)
                .old_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .new_layout(vk::ImageLayout::PRESENT_SRC_KHR)
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .image(image)
                .subresource_range(subresource_range);
            device.cmd_pipeline_barrier2(
                command_buffer,
                &vk::DependencyInfo::default()
                    .image_memory_barriers(slice::from_ref(&final_barrier)),
            );

            device.end_command_buffer(command_buffer)?;
        }
        Ok(())
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        let device = &self.ctx.device;
        // SAFETY: esperamos a que terminen los submits antes de liberar sus
        // semáforos, fences y command buffers.
        unsafe {
            device
                .device_wait_idle()
                .expect("device_wait_idle falló al cerrar");
            for semaphore in &self.acquire_semaphores {
                device.destroy_semaphore(*semaphore, None);
            }
            for fence in &self.fences {
                device.destroy_fence(*fence, None);
            }
            // Los command buffers se liberan con el pool.
            device.destroy_command_pool(self.command_pool, None);
            for semaphore in &self.bundle.render_finished {
                device.destroy_semaphore(*semaphore, None);
            }
            for view in &self.bundle.views {
                device.destroy_image_view(*view, None);
            }
            self.swapchain_loader
                .destroy_swapchain(self.bundle.handle, None);
        }
    }
}

/// Crea swapchain, imágenes, views y semáforos por imagen.
fn create_bundle(
    ctx: &Context,
    loader: &swapchain::Device,
    width: u32,
    height: u32,
    old: vk::SwapchainKHR,
) -> Result<Bundle> {
    // SAFETY: dispositivo físico y superficie válidos; consultas puras.
    let capabilities = unsafe {
        ctx.surface_loader
            .get_physical_device_surface_capabilities(ctx.physical_device, ctx.surface)?
    };
    let formats = unsafe {
        ctx.surface_loader
            .get_physical_device_surface_formats(ctx.physical_device, ctx.surface)?
    };
    let present_modes = unsafe {
        ctx.surface_loader
            .get_physical_device_surface_present_modes(ctx.physical_device, ctx.surface)?
    };
    if formats.is_empty() || present_modes.is_empty() {
        return Err(RhiError::MissingRequirement(
            "la superficie no ofrece formatos o present modes".into(),
        ));
    }

    let preferred = vk::SurfaceFormatKHR {
        format: vk::Format::B8G8R8A8_SRGB,
        color_space: vk::ColorSpaceKHR::SRGB_NONLINEAR,
    };
    let surface_format = if formats.contains(&preferred) {
        preferred
    } else {
        formats
            .iter()
            .find(|format| {
                format.format == vk::Format::R8G8B8A8_SRGB
                    || format.format == vk::Format::B8G8R8A8_UNORM
            })
            .copied()
            .unwrap_or(formats[0])
    };

    let present_mode = if present_modes.contains(&vk::PresentModeKHR::FIFO) {
        vk::PresentModeKHR::FIFO
    } else {
        warn!("FIFO no disponible; se usa {:?}", present_modes[0]);
        present_modes[0]
    };

    let mut image_count = capabilities.min_image_count + 1;
    if capabilities.max_image_count != 0 && image_count > capabilities.max_image_count {
        image_count = capabilities.max_image_count;
    }

    // `current_extent` es 0x0 mientras la ventana está minimizada y u32::MAX
    // cuando el driver no impone un tamaño; en ambos casos usamos el de la
    // ventana. Siempre se clampa a los límites y nunca es 0 (VUID-01689).
    let (raw_width, raw_height) = if capabilities.current_extent.width == u32::MAX
        || capabilities.current_extent.height == u32::MAX
        || capabilities.current_extent.width == 0
        || capabilities.current_extent.height == 0
    {
        (width, height)
    } else {
        (
            capabilities.current_extent.width,
            capabilities.current_extent.height,
        )
    };
    let extent = vk::Extent2D {
        width: raw_width
            .clamp(
                capabilities.min_image_extent.width,
                capabilities.max_image_extent.width,
            )
            .max(1),
        height: raw_height
            .clamp(
                capabilities.min_image_extent.height,
                capabilities.max_image_extent.height,
            )
            .max(1),
    };

    let mut usage = vk::ImageUsageFlags::COLOR_ATTACHMENT;
    if capabilities
        .supported_usage_flags
        .contains(vk::ImageUsageFlags::TRANSFER_SRC)
    {
        usage |= vk::ImageUsageFlags::TRANSFER_SRC;
    }

    let create_info = vk::SwapchainCreateInfoKHR::default()
        .surface(ctx.surface)
        .min_image_count(image_count)
        .image_format(surface_format.format)
        .image_color_space(surface_format.color_space)
        .image_extent(extent)
        .image_array_layers(1)
        .image_usage(usage)
        .image_sharing_mode(vk::SharingMode::EXCLUSIVE)
        .pre_transform(capabilities.current_transform)
        .composite_alpha(vk::CompositeAlphaFlagsKHR::OPAQUE)
        .present_mode(present_mode)
        .clipped(true)
        .old_swapchain(old);

    // SAFETY: superficie, dispositivo y parámetros consultados arriba; `old`
    // sigue vivo hasta que el nuevo swapchain lo reemplaza.
    let handle = unsafe { loader.create_swapchain(&create_info, None)? };
    let images = unsafe { loader.get_swapchain_images(handle)? };

    let mut views = Vec::with_capacity(images.len());
    let mut render_finished = Vec::with_capacity(images.len());
    let view_info = |image| {
        vk::ImageViewCreateInfo::default()
            .image(image)
            .view_type(vk::ImageViewType::TYPE_2D)
            .format(surface_format.format)
            .components(vk::ComponentMapping::default())
            .subresource_range(
                vk::ImageSubresourceRange::default()
                    .aspect_mask(vk::ImageAspectFlags::COLOR)
                    .base_mip_level(0)
                    .level_count(1)
                    .base_array_layer(0)
                    .layer_count(1),
            )
    };
    let semaphore_info = vk::SemaphoreCreateInfo::default();

    for image in &images {
        // SAFETY: imágenes y format salen del swapchain recién creado.
        unsafe {
            match ctx.device.create_image_view(&view_info(*image), None) {
                Ok(view) => views.push(view),
                Err(err) => {
                    loader.destroy_swapchain(handle, None);
                    for view in views {
                        ctx.device.destroy_image_view(view, None);
                    }
                    return Err(err.into());
                }
            }
            match ctx.device.create_semaphore(&semaphore_info, None) {
                Ok(semaphore) => render_finished.push(semaphore),
                Err(err) => {
                    for view in views {
                        ctx.device.destroy_image_view(view, None);
                    }
                    loader.destroy_swapchain(handle, None);
                    return Err(err.into());
                }
            }
        }
    }

    info!(
        "swapchain: format={:?}, color_space={:?}, present={:?}, imágenes={}, extent={}x{}",
        surface_format.format,
        surface_format.color_space,
        present_mode,
        images.len(),
        extent.width,
        extent.height
    );

    Ok(Bundle {
        handle,
        format: surface_format.format,
        extent,
        images,
        views,
        render_finished,
    })
}
