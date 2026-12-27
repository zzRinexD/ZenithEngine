//! Interfaz mínima de asignación de memoria GPU.
//!
//! Decisión D19b: usamos `gpu-allocator`, envuelto aquí. El motor no asume
//! que existe VRAM separada: el allocator elige el memory type según la
//! petición (`GpuToCpu` para readback). Todas las asignaciones se liberan
//! antes de destruir el dispositivo lógico.

use std::slice;

use ash::vk;
use gpu_allocator::{
    AllocationError, MemoryLocation,
    vulkan::{Allocation, AllocationCreateDesc, AllocationScheme, Allocator, AllocatorCreateDesc},
};

use crate::{Context, Result, RhiError};

/// Buffer con su memoria asignada. Solo se usa para readback en 0b-3.
pub struct GpuBuffer {
    pub buffer: vk::Buffer,
    pub size: u64,
    allocation: Allocation,
}

/// Envoltorio del allocator. `Drop` del dispositivo ocurre después porque el
/// renderer (que contiene este struct) se destruye antes que el `Context`.
pub struct GpuAllocator {
    allocator: Allocator,
    device: ash::Device,
}

impl GpuAllocator {
    pub fn new(ctx: &Context) -> Result<Self> {
        let allocator = Allocator::new(&AllocatorCreateDesc {
            instance: ctx.instance.clone(),
            device: ctx.device.clone(),
            physical_device: ctx.physical_device,
            debug_settings: Default::default(),
            buffer_device_address: false,
            allocation_sizes: Default::default(),
        })
        .map_err(|err| RhiError::MissingRequirement(format!("gpu-allocator: {err}")))?;

        Ok(Self {
            allocator,
            device: ctx.device.clone(),
        })
    }

    /// Bytes de todas las asignaciones vivas (suma de `Allocation::size`).
    /// Métrica para los logs del almacén y el test de 100 recargas.
    pub fn allocated_bytes(&self) -> u64 {
        self.allocator.generate_report().total_allocated_bytes
    }

    /// Crea un buffer de readback HOST_VISIBLE.
    pub fn create_readback_buffer(&mut self, size: u64) -> Result<GpuBuffer> {
        self.create_buffer(
            size,
            vk::BufferUsageFlags::TRANSFER_DST,
            MemoryLocation::GpuToCpu,
        )
    }

    /// Crea un buffer con el usage y la ubicación pedidos. No asumimos que
    /// existe memoria unificada: el driver elige el memory type.
    pub fn create_buffer(
        &mut self,
        size: u64,
        usage: vk::BufferUsageFlags,
        location: MemoryLocation,
    ) -> Result<GpuBuffer> {
        let info = vk::BufferCreateInfo::default()
            .size(size)
            .usage(usage)
            .sharing_mode(vk::SharingMode::EXCLUSIVE);

        // SAFETY: la estructura es válida, el dispositivo está activo y el
        // handle se guarda en `GpuBuffer` hasta que se destruye explícitamente.
        let buffer = unsafe { self.device.create_buffer(&info, None)? };
        let requirements = unsafe { self.device.get_buffer_memory_requirements(buffer) };

        let allocation = self
            .allocator
            .allocate(&AllocationCreateDesc {
                name: "gn-buffer",
                requirements,
                location,
                linear: true,
                allocation_scheme: AllocationScheme::GpuAllocatorManaged,
            })
            .map_err(map_allocation_error)?;

        // SAFETY: `allocation.memory()` y `offset()` son exactamente la
        // memoria y el desplazamiento que gpu-allocator reservó para `buffer`.
        unsafe {
            self.device
                .bind_buffer_memory(buffer, allocation.memory(), allocation.offset())?;
        }

        Ok(GpuBuffer {
            buffer,
            size,
            allocation,
        })
    }

    /// Destruye el buffer y libera su memoria. Se llama antes de `Drop` del device.
    pub fn destroy_buffer(&mut self, buffer: GpuBuffer) -> Result<()> {
        // SAFETY: no hay submits en vuelo (el renderer llamó a device_wait_idle).
        unsafe {
            self.device.destroy_buffer(buffer.buffer, None);
        }
        self.allocator
            .free(buffer.allocation)
            .map_err(map_allocation_error)
    }

    /// Lee el contenido mapeado, invalidando la caché si hace falta.
    pub fn read_bytes(&self, buffer: &GpuBuffer) -> Result<Vec<u8>> {
        let allocation = &buffer.allocation;
        if !allocation
            .memory_properties()
            .contains(vk::MemoryPropertyFlags::HOST_COHERENT)
        {
            // SAFETY: memoria mapeada por gpu-allocator y sin trabajo en vuelo.
            let range = vk::MappedMemoryRange::default()
                .memory(unsafe { allocation.memory() })
                .offset(allocation.offset())
                .size(allocation.size());
            unsafe {
                self.device
                    .invalidate_mapped_memory_ranges(slice::from_ref(&range))?
            };
        }
        let bytes = allocation.mapped_slice().ok_or_else(|| {
            RhiError::MissingRequirement("el buffer de readback no está mapeado".into())
        })?;
        Ok(bytes.to_vec())
    }

    /// Escribe en un buffer mapeado (staging). Solo se usa si el memory type
    /// es HOST_VISIBLE; si no es HOST_COHERENT se hace flush explícito.
    /// Escribe `bytes` en un buffer mapeado a partir de `offset` bytes.
    pub fn write_bytes_at(&self, buffer: &mut GpuBuffer, offset: u64, bytes: &[u8]) -> Result<()> {
        assert!(offset + bytes.len() as u64 <= buffer.size);
        let allocation = &mut buffer.allocation;
        let mapped = allocation.mapped_slice_mut().ok_or_else(|| {
            RhiError::MissingRequirement("el buffer de staging no es HOST_VISIBLE".into())
        })?;
        mapped[offset as usize..offset as usize + bytes.len()].copy_from_slice(bytes);

        if !allocation
            .memory_properties()
            .contains(vk::MemoryPropertyFlags::HOST_COHERENT)
        {
            let range = vk::MappedMemoryRange::default()
                .memory(unsafe { allocation.memory() })
                .offset(allocation.offset() + offset)
                .size(bytes.len() as u64);
            unsafe {
                self.device
                    .flush_mapped_memory_ranges(slice::from_ref(&range))?
            };
        }
        Ok(())
    }

    pub fn write_bytes(&self, buffer: &mut GpuBuffer, bytes: &[u8]) -> Result<()> {
        assert!(bytes.len() as u64 <= buffer.size);
        let allocation = &mut buffer.allocation;
        let mapped = allocation.mapped_slice_mut().ok_or_else(|| {
            RhiError::MissingRequirement("el buffer de staging no es HOST_VISIBLE".into())
        })?;
        mapped[..bytes.len()].copy_from_slice(bytes);

        if !allocation
            .memory_properties()
            .contains(vk::MemoryPropertyFlags::HOST_COHERENT)
        {
            // SAFETY: rango mapeado y sin submits que lo lean todavía.
            let range = vk::MappedMemoryRange::default()
                .memory(unsafe { allocation.memory() })
                .offset(allocation.offset())
                .size(allocation.size());
            unsafe {
                self.device
                    .flush_mapped_memory_ranges(slice::from_ref(&range))?
            };
        }
        Ok(())
    }
}

fn map_allocation_error(err: AllocationError) -> RhiError {
    RhiError::MissingRequirement(format!("gpu-allocator: {err}"))
}

impl GpuAllocator {
    /// Asigna memoria para una imagen (depth). No asume memoria unificada.
    pub fn allocate_image(&mut self, requirements: vk::MemoryRequirements) -> Result<Allocation> {
        self.allocator
            .allocate(&AllocationCreateDesc {
                name: "gn-image",
                requirements,
                location: MemoryLocation::GpuOnly,
                linear: false,
                allocation_scheme: AllocationScheme::GpuAllocatorManaged,
            })
            .map_err(map_allocation_error)
    }

    /// Libera la memoria de una imagen.
    pub fn free_image(&mut self, allocation: Allocation) -> Result<()> {
        self.allocator
            .free(allocation)
            .map_err(map_allocation_error)
    }
}
