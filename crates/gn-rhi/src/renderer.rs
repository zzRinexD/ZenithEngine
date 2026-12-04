//! Swapchain, frame loop y captura PNG con dynamic rendering y sincronización 2.

use std::{slice, sync::Arc};

use ash::{khr::swapchain, vk};
use gn_log::{info, warn};

use crate::{
    Context, GpuAllocator, GpuBuffer, Result, RhiError, TrianglePipeline, Vertex,
    pipeline::{TRIANGLE_VERTICES, vertex_storage_location, vertex_upload_location},
};

const FRAMES_IN_FLIGHT: usize = 2;

/// Redondea al alineamiento pedido (para el row pitch del readback).
fn align_up(value: u32, alignment: u32) -> u32 {
    value.div_ceil(alignment) * alignment
}

/// Recursos que se recrean cuando cambia el tamaño o el swapchain se invalida.
struct Bundle {
    handle: vk::SwapchainKHR,
    format: vk::Format,
    extent: vk::Extent2D,
    images: Vec<vk::Image>,
    views: Vec<vk::ImageView>,
    /// Un semáforo POR IMAGEN del swapchain: el submit señala
    /// `render_finished[image_index]` y el present espera ese mismo semáforo.
    render_finished: Vec<vk::Semaphore>,
}

/// Imagen capturada del frame recién renderizado, ya en RGBA8.
pub struct CapturedImage {
    pub width: u32,
    pub height: u32,
    /// Píxeles RGBA8, sin padding de row pitch.
    pub rgba: Vec<u8>,
    /// Color del píxel central para el log y los tests.
    pub center: [u8; 4],
}

/// Renderer de color sólido. 0b-3: captura del framebuffer.
pub struct Renderer {
    ctx: Arc<Context>,
    swapchain_loader: swapchain::Device,
    bundle: Bundle,
    format: vk::Format,
    extent: vk::Extent2D,
    command_pool: vk::CommandPool,
    command_buffers: Vec<vk::CommandBuffer>,
    pipeline: TrianglePipeline,
    vertex_buffer: Option<GpuBuffer>,
    fences: Vec<vk::Fence>,
    acquire_semaphores: Vec<vk::Semaphore>,
    allocator: GpuAllocator,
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
            .command_buffer_count((FRAMES_IN_FLIGHT + 1) as u32);
        // SAFETY: `allocate_info` es válida y el pool sigue vivo.
        let mut allocated = unsafe { ctx.device.allocate_command_buffers(&allocate_info)? };
        let upload_command_buffer = allocated.pop().expect("command buffer de subida");
        let command_buffers = allocated;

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
        let mut allocator = GpuAllocator::new(&ctx)?;
        let pipeline = TrianglePipeline::new(&ctx, format)?;
        let vertex_buffer = Self::upload_vertices(
            &ctx,
            &mut allocator,
            upload_command_buffer,
            &TRIANGLE_VERTICES,
        )?;

        Ok(Self {
            ctx,
            swapchain_loader,
            bundle,
            format,
            extent,
            command_pool,
            command_buffers,
            pipeline,
            vertex_buffer: Some(vertex_buffer),
            fences,
            acquire_semaphores,
            allocator,
            frame_index: 0,
            needs_recreate: false,
            old_retired: false,
        })
    }

    /// Sube los vértices con una ruta explícita: staging HOST_VISIBLE →
    /// copia por transferencia → buffer VERTEX_BUFFER en GpuOnly.
    fn upload_vertices(
        ctx: &Context,
        allocator: &mut GpuAllocator,
        command_buffer: vk::CommandBuffer,
        vertices: &[Vertex],
    ) -> Result<GpuBuffer> {
        let mut bytes = Vec::with_capacity(std::mem::size_of_val(vertices));
        for vertex in vertices {
            for value in [
                vertex.position[0],
                vertex.position[1],
                vertex.color[0],
                vertex.color[1],
                vertex.color[2],
            ] {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
        }

        let mut staging = allocator.create_buffer(
            bytes.len() as u64,
            vk::BufferUsageFlags::TRANSFER_SRC,
            vertex_upload_location(),
        )?;
        allocator.write_bytes(&mut staging, &bytes)?;
        let vertex_buffer = allocator.create_buffer(
            bytes.len() as u64,
            vk::BufferUsageFlags::TRANSFER_DST | vk::BufferUsageFlags::VERTEX_BUFFER,
            vertex_storage_location(),
        )?;

        // SAFETY: command buffer propio, ambos buffers vivos y sin trabajo en
        // vuelo; la barrera hace visible la copia para la etapa de vértices.
        unsafe {
            ctx.device.begin_command_buffer(
                command_buffer,
                &vk::CommandBufferBeginInfo::default()
                    .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
            )?;
            ctx.device.cmd_copy_buffer(
                command_buffer,
                staging.buffer,
                vertex_buffer.buffer,
                &[vk::BufferCopy::default().size(bytes.len() as u64)],
            );
            let barrier = vk::BufferMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::TRANSFER)
                .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                .dst_stage_mask(vk::PipelineStageFlags2::VERTEX_INPUT)
                .dst_access_mask(vk::AccessFlags2::VERTEX_ATTRIBUTE_READ)
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .buffer(vertex_buffer.buffer)
                .offset(0)
                .size(vk::WHOLE_SIZE);
            ctx.device.cmd_pipeline_barrier2(
                command_buffer,
                &vk::DependencyInfo::default().buffer_memory_barriers(slice::from_ref(&barrier)),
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
        }
        allocator.destroy_buffer(staging)?;
        Ok(vertex_buffer)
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
        if new.format != self.format {
            // SAFETY: sin trabajo en vuelo; el pipeline viejo se destruye
            // antes de crear el nuevo con el formato del attachment.
            unsafe { self.pipeline.destroy(&self.ctx.device) };
            self.pipeline = TrianglePipeline::new(&self.ctx, new.format)?;
        }
        self.format = new.format;
        self.extent = new.extent;
        self.bundle = new;
        self.needs_recreate = false;
        self.old_retired = false;
        Ok(())
    }

    /// Dibuja un frame. Si `capture` es true, copia la imagen adquirida a un
    /// buffer de readback ANTES de presentarla y devuelve el PNG en RGBA8.
    pub fn render(
        &mut self,
        width: u32,
        height: u32,
        capture: bool,
    ) -> Result<Option<CapturedImage>> {
        if width == 0 || height == 0 {
            return Ok(None);
        }
        if self.needs_recreate {
            self.recreate(width, height)?;
            return Ok(None);
        }

        let frame = self.frame_index;
        let device = &self.ctx.device;
        let row_pitch = align_up(self.extent.width * 4, 256);
        let readback = if capture {
            Some(
                self.allocator
                    .create_readback_buffer((row_pitch * self.extent.height) as u64)?,
            )
        } else {
            None
        };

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
                if let Some(buffer) = readback {
                    self.allocator.destroy_buffer(buffer)?;
                }
                self.needs_recreate = true;
                self.old_retired = true;
                return Ok(None);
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
            self.record(frame, image_index, readback.as_ref(), row_pitch)?;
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

        let captured = if let Some(buffer) = readback {
            // SAFETY: esperamos al submit antes de leer la memoria mapeada.
            unsafe {
                device.wait_for_fences(slice::from_ref(&self.fences[frame]), true, u64::MAX)?;
            }
            let pixels = self.allocator.read_bytes(&buffer)?;
            let image = self.convert_capture(pixels, row_pitch);
            self.allocator.destroy_buffer(buffer)?;
            Some(image)
        } else {
            None
        };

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
        Ok(captured)
    }

    /// Graba el clear, la copia opcional al readback y la barrera a PRESENT.
    unsafe fn record(
        &self,
        frame: usize,
        image_index: u32,
        readback: Option<&GpuBuffer>,
        row_pitch: u32,
    ) -> Result<()> {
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
        // pertenecen al swapchain actual; synchronization2 está activo.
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
            self.draw_geometry(command_buffer, image, view, self.extent);
            device.cmd_end_rendering(command_buffer);

            let (source_stage, source_access, source_layout) = if let Some(buffer) = readback {
                let to_transfer = vk::ImageMemoryBarrier2::default()
                    .src_stage_mask(vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT)
                    .src_access_mask(vk::AccessFlags2::COLOR_ATTACHMENT_WRITE)
                    .dst_stage_mask(vk::PipelineStageFlags2::TRANSFER)
                    .dst_access_mask(vk::AccessFlags2::TRANSFER_READ)
                    .old_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                    .new_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(image)
                    .subresource_range(subresource_range);
                device.cmd_pipeline_barrier2(
                    command_buffer,
                    &vk::DependencyInfo::default()
                        .image_memory_barriers(slice::from_ref(&to_transfer)),
                );

                let copy = vk::BufferImageCopy::default()
                    .buffer_offset(0)
                    .buffer_row_length(row_pitch / 4)
                    .buffer_image_height(self.extent.height)
                    .image_subresource(
                        vk::ImageSubresourceLayers::default()
                            .aspect_mask(vk::ImageAspectFlags::COLOR)
                            .mip_level(0)
                            .base_array_layer(0)
                            .layer_count(1),
                    )
                    .image_offset(vk::Offset3D::default())
                    .image_extent(self.extent.into());
                device.cmd_copy_image_to_buffer(
                    command_buffer,
                    image,
                    vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                    buffer.buffer,
                    slice::from_ref(&copy),
                );
                (
                    vk::PipelineStageFlags2::TRANSFER,
                    vk::AccessFlags2::TRANSFER_READ,
                    vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                )
            } else {
                (
                    vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT,
                    vk::AccessFlags2::COLOR_ATTACHMENT_WRITE,
                    vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                )
            };

            let final_barrier = vk::ImageMemoryBarrier2::default()
                .src_stage_mask(source_stage)
                .src_access_mask(source_access)
                .dst_stage_mask(vk::PipelineStageFlags2::BOTTOM_OF_PIPE)
                .dst_access_mask(vk::AccessFlags2::NONE)
                .old_layout(source_layout)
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

    /// Dibuja la geometría sobre el attachment dado. No asume que el destino
    /// es el swapchain: recibe la imagen, su view y su extent (para el editor).
    /// El viewport cuadrado centrado evita que el triángulo se deforme al
    /// redimensionar la ventana; el scissor cubre todo el attachment.
    fn draw_geometry(
        &self,
        command_buffer: vk::CommandBuffer,
        _image: vk::Image,
        _view: vk::ImageView,
        extent: vk::Extent2D,
    ) {
        let device = &self.ctx.device;
        let side = extent.width.min(extent.height);
        let viewport = vk::Viewport::default()
            .x((extent.width - side) as f32 * 0.5)
            .y((extent.height - side) as f32 * 0.5)
            .width(side as f32)
            .height(side as f32)
            .min_depth(0.0)
            .max_depth(1.0);
        let scissor = vk::Rect2D {
            offset: vk::Offset2D { x: 0, y: 0 },
            extent,
        };
        unsafe {
            device.cmd_set_viewport(command_buffer, 0, slice::from_ref(&viewport));
            device.cmd_set_scissor(command_buffer, 0, slice::from_ref(&scissor));
            device.cmd_bind_pipeline(
                command_buffer,
                vk::PipelineBindPoint::GRAPHICS,
                self.pipeline.pipeline,
            );
            device.cmd_bind_vertex_buffers(
                command_buffer,
                0,
                slice::from_ref(&self.vertex_buffer.as_ref().expect("vertex buffer").buffer),
                &[0],
            );
            device.cmd_draw(command_buffer, TRIANGLE_VERTICES.len() as u32, 1, 0, 0);
        }
    }

    /// Los bytes ya están en sRGB: solo reordenamos BGR→RGB y quitamos padding.
    fn convert_capture(&self, raw: Vec<u8>, row_pitch: u32) -> CapturedImage {
        let width = self.extent.width;
        let height = self.extent.height;
        let bgra = matches!(
            self.format,
            vk::Format::B8G8R8A8_SRGB | vk::Format::B8G8R8A8_UNORM
        );
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            let row = &raw[(y * row_pitch) as usize..((y + 1) * row_pitch) as usize];
            for x in 0..width {
                let index = (x * 4) as usize;
                let pixel = if bgra {
                    [row[index + 2], row[index + 1], row[index], row[index + 3]]
                } else {
                    [row[index], row[index + 1], row[index + 2], row[index + 3]]
                };
                rgba.extend_from_slice(&pixel);
            }
        }
        let center_index = ((height / 2 * width + width / 2) * 4) as usize;
        let center = [
            rgba[center_index],
            rgba[center_index + 1],
            rgba[center_index + 2],
            rgba[center_index + 3],
        ];
        CapturedImage {
            width,
            height,
            rgba,
            center,
        }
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
            // Orden: pipeline → layout → buffers → allocator → dispositivo.
            self.pipeline.destroy(device);
            if let Some(buffer) = self.vertex_buffer.take() {
                self.allocator
                    .destroy_buffer(buffer)
                    .expect("no se pudo liberar el vertex buffer");
            }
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
        // `allocator` se suelta aquí, antes de que `Context` destruya el device.
    }
}

/// Crea swapchain, imágenes, views y un semáforo por imagen.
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
