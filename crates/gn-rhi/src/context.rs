//! Instancia de Vulkan, superficie, validación y dispositivo lógico.
//!
//! Orden de creación: instancia → superficie → GPU → dispositivo.
//! Todo el código `unsafe` de este crate vive aquí o en `renderer.rs`, con
//! comentarios que explican por qué cada llamada es segura.

use std::{
    ffi::{CStr, c_char, c_void},
    slice,
};

use ash::{ext::debug_utils, khr::surface, vk};
use gn_log::{debug, error, info, validation_error, warn};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};

use crate::{Result, RhiError};

const VALIDATION_LAYER: &CStr = c"VK_LAYER_KHRONOS_validation";
const DEBUG_UTILS: &CStr = c"VK_EXT_debug_utils";
const VALIDATION_FEATURES: &CStr = c"VK_EXT_validation_features";
const SWAPCHAIN: &CStr = c"VK_KHR_swapchain";

/// `ash` expone los nombres como arrays fijos de `c_char`, terminados en NUL.
fn cstr_from_array<const N: usize>(value: &[c_char; N]) -> &CStr {
    // SAFETY: Vulkan garantiza que estos arrays acaban en NUL y están rellenos
    // de ceros; el puntero vive mientras viva la estructura de properties.
    unsafe { CStr::from_ptr(value.as_ptr()) }
}

/// Información de un heap de memoria, tal como la expone el driver.
#[derive(Debug, Clone)]
pub struct HeapInfo {
    pub flags: vk::MemoryHeapFlags,
    pub size: u64,
}

/// Datos de la GPU elegida, recogidos antes de crear el dispositivo lógico.
#[derive(Debug, Clone)]
pub struct GpuInfo {
    pub name: String,
    pub device_type: vk::PhysicalDeviceType,
    pub vendor_id: u32,
    pub device_id: u32,
    pub api_version: u32,
    pub driver_version: u32,
    pub queue_families: Vec<vk::QueueFamilyProperties>,
    pub queue_family_index: u32,
    pub heaps: Vec<HeapInfo>,
    pub memory_types: Vec<vk::MemoryPropertyFlags>,
    pub unified_memory: bool,
}

impl GpuInfo {
    /// Escribe un resumen legible de la GPU en `gn-log`.
    pub fn log(&self) {
        let api = format!(
            "{}.{}.{}",
            vk::api_version_major(self.api_version),
            vk::api_version_minor(self.api_version),
            vk::api_version_patch(self.api_version)
        );
        info!("GPU: {}", self.name);
        info!("  tipo: {:?}", self.device_type);
        info!(
            "  vendor/device: 0x{:04X} / 0x{:04X}",
            self.vendor_id, self.device_id
        );
        info!("  versión API: {api}");
        info!("  versión driver: 0x{:X}", self.driver_version);
        info!("  familias de cola: {}", self.queue_families.len());
        for (index, family) in self.queue_families.iter().enumerate() {
            info!(
                "    [{index}] colas={}, flags={:?}",
                family.queue_count, family.queue_flags
            );
        }
        info!("  heaps de memoria: {}", self.heaps.len());
        for (index, heap) in self.heaps.iter().enumerate() {
            info!(
                "    [{index}] {} MiB, flags={:?}",
                heap.size / (1024 * 1024),
                heap.flags
            );
        }
        for (index, flags) in self.memory_types.iter().enumerate() {
            info!("  memory type [{index}]: {flags:?}");
        }
        info!("  memoria unificada: {}", self.unified_memory);
        info!(
            "  cola de gráficos/presentación: {}",
            self.queue_family_index
        );
    }
}

/// Contexto de Vulkan: loader, instancia, superficie, validación y dispositivo.
pub struct Context {
    /// Mantiene el loader vivo durante toda la vida de la instancia.
    #[allow(dead_code)]
    entry: ash::Entry,
    pub(crate) instance: ash::Instance,
    debug_utils: debug_utils::Instance,
    messenger: vk::DebugUtilsMessengerEXT,
    pub(crate) surface_loader: surface::Instance,
    pub(crate) surface: vk::SurfaceKHR,
    pub(crate) physical_device: vk::PhysicalDevice,
    pub device: ash::Device,
    pub queue: vk::Queue,
    pub queue_family_index: u32,
    pub(crate) anisotropy_supported: bool,
    pub(crate) anisotropy_enabled: bool,
}

impl Context {
    /// Crea instancia, superficie a partir del handle de la ventana, GPU y dispositivo.
    pub fn new<W: HasWindowHandle + HasDisplayHandle>(window: &W) -> Result<Self> {
        let display_handle = window
            .display_handle()
            .map_err(|err| RhiError::MissingRequirement(format!("display handle: {err}")))?
            .as_raw();
        let window_handle = window
            .window_handle()
            .map_err(|err| RhiError::MissingRequirement(format!("window handle: {err}")))?
            .as_raw();

        // Las extensiones de superficie dependen del sistema (Win32/X11/Wayland).
        let required_extensions = ash_window::enumerate_required_extensions(display_handle)?;
        Self::create(Some((display_handle, window_handle, required_extensions)))
    }

    /// Sin superficie ni extensión de swapchain (D80): para el render
    /// offscreen del editor y para tests. Elige la mejor GPU con cola
    /// gráfica y Vulkan 1.3 + dynamicRendering + synchronization2.
    pub fn new_headless() -> Result<Self> {
        Self::create(None)
    }

    fn create(
        window: Option<(
            raw_window_handle::RawDisplayHandle,
            raw_window_handle::RawWindowHandle,
            &'static [*const c_char],
        )>,
    ) -> Result<Self> {
        let has_surface = window.is_some();
        // SAFETY: `Entry::load` solo obtiene punteros del loader del sistema;
        // no crea objetos y falla limpiamente si no hay driver Vulkan.
        let entry = unsafe { ash::Entry::load()? };

        // SAFETY: consultas de properties; no modifican estado de Vulkan.
        let layers = unsafe { entry.enumerate_instance_layer_properties()? };
        let extensions = unsafe { entry.enumerate_instance_extension_properties(None)? };
        let has_validation = layers
            .iter()
            .any(|layer| cstr_from_array(&layer.layer_name) == VALIDATION_LAYER);
        let has_debug_utils = extensions
            .iter()
            .any(|ext| cstr_from_array(&ext.extension_name) == DEBUG_UTILS);
        let has_validation_features = extensions
            .iter()
            .any(|ext| cstr_from_array(&ext.extension_name) == VALIDATION_FEATURES);

        let validation_enabled = if cfg!(debug_assertions) {
            if !has_validation {
                return Err(RhiError::MissingRequirement(format!(
                    "falta {} en debug",
                    VALIDATION_LAYER.to_string_lossy()
                )));
            }
            true
        } else {
            if !has_validation {
                warn!(
                    "{} no disponible en release: se continúa sin validación",
                    VALIDATION_LAYER.to_string_lossy()
                );
            }
            has_validation
        };
        if validation_enabled && !has_debug_utils {
            if cfg!(debug_assertions) {
                return Err(RhiError::MissingRequirement(format!(
                    "falta {} para enviar validación a gn-log",
                    DEBUG_UTILS.to_string_lossy()
                )));
            }
            warn!("{} no disponible en release", DEBUG_UTILS.to_string_lossy());
        }

        let app_info = vk::ApplicationInfo::default()
            .application_name(c"GameNgine")
            .application_version(vk::make_api_version(0, 0, 1, 0))
            .engine_name(c"GameNgine")
            .engine_version(vk::make_api_version(0, 0, 1, 0))
            .api_version(vk::API_VERSION_1_3);

        let mut extension_names: Vec<*const c_char> = Vec::new();
        if let Some((_, _, required)) = window {
            extension_names.extend_from_slice(required);
        }
        if has_debug_utils {
            extension_names.push(DEBUG_UTILS.as_ptr());
        }
        if validation_enabled && has_validation_features {
            extension_names.push(VALIDATION_FEATURES.as_ptr());
        }
        let layer_names: Vec<*const c_char> = if validation_enabled {
            vec![VALIDATION_LAYER.as_ptr()]
        } else {
            Vec::new()
        };

        let sync_validation = [vk::ValidationFeatureEnableEXT::SYNCHRONIZATION_VALIDATION];
        let mut validation_features =
            vk::ValidationFeaturesEXT::default().enabled_validation_features(&sync_validation);
        let mut instance_info = vk::InstanceCreateInfo::default()
            .application_info(&app_info)
            .enabled_extension_names(&extension_names)
            .enabled_layer_names(&layer_names);
        if validation_enabled && has_validation_features {
            instance_info = instance_info.push_next(&mut validation_features);
        }

        // SAFETY: `app_info`, arrays de nombres y la cadena `p_next` viven
        // hasta que termina la llamada; layers y extensiones se verificaron.
        let instance = unsafe { entry.create_instance(&instance_info, None)? };

        // SAFETY: el messenger se crea con una estructura válida y un callback
        // `extern "system"` con la firma exacta de la spec.
        let debug_utils = debug_utils::Instance::new(&entry, &instance);
        let messenger = if has_debug_utils {
            let messenger_info = vk::DebugUtilsMessengerCreateInfoEXT::default()
                .message_severity(
                    vk::DebugUtilsMessageSeverityFlagsEXT::ERROR
                        | vk::DebugUtilsMessageSeverityFlagsEXT::WARNING
                        | vk::DebugUtilsMessageSeverityFlagsEXT::INFO
                        | vk::DebugUtilsMessageSeverityFlagsEXT::VERBOSE,
                )
                .message_type(
                    vk::DebugUtilsMessageTypeFlagsEXT::GENERAL
                        | vk::DebugUtilsMessageTypeFlagsEXT::VALIDATION
                        | vk::DebugUtilsMessageTypeFlagsEXT::PERFORMANCE,
                )
                .pfn_user_callback(Some(debug_callback));
            unsafe { debug_utils.create_debug_utils_messenger(&messenger_info, None)? }
        } else {
            vk::DebugUtilsMessengerEXT::default()
        };

        let surface_loader = surface::Instance::new(&entry, &instance);
        let surface = if let Some((display, window_handle, _)) = window {
            // SAFETY: los handles salen de `winit` y viven mientras la ventana
            // esté abierta; el loader y la instancia son válidos.
            unsafe { ash_window::create_surface(&entry, &instance, display, window_handle, None)? }
        } else {
            vk::SurfaceKHR::null()
        };

        // SAFETY: enumeración de dispositivos con instancia válida.
        let devices = unsafe { instance.enumerate_physical_devices()? };
        let mut best: Option<(i32, vk::PhysicalDevice, GpuInfo)> = None;

        for device in devices {
            // SAFETY: handle válido de la enumeración; consulta pura.
            let props = unsafe { instance.get_physical_device_properties(device) };
            if props.api_version < vk::API_VERSION_1_3 {
                debug!(
                    "GPU '{}' descartada: API < 1.3",
                    cstr_from_array(&props.device_name).to_string_lossy()
                );
                continue;
            }

            let mut dynamic_rendering = vk::PhysicalDeviceDynamicRenderingFeatures::default();
            let mut synchronization2 = vk::PhysicalDeviceSynchronization2Features::default();
            let mut features = vk::PhysicalDeviceFeatures2::default()
                .push_next(&mut dynamic_rendering)
                .push_next(&mut synchronization2);
            // SAFETY: cadena `p_next` apunta a variables locales vivas.
            unsafe { instance.get_physical_device_features2(device, &mut features) };
            if dynamic_rendering.dynamic_rendering == 0 || synchronization2.synchronization2 == 0 {
                debug!(
                    "GPU '{}' descartada: dynamicRendering/synchronization2 no soportadas",
                    cstr_from_array(&props.device_name).to_string_lossy()
                );
                continue;
            }

            // SAFETY: consulta de extensiones de dispositivo con handle válido.
            let device_extensions =
                unsafe { instance.enumerate_device_extension_properties(device)? };
            if has_surface
                && !device_extensions
                    .iter()
                    .any(|ext| cstr_from_array(&ext.extension_name) == SWAPCHAIN)
            {
                debug!(
                    "GPU '{}' descartada: sin VK_KHR_swapchain",
                    cstr_from_array(&props.device_name).to_string_lossy()
                );
                continue;
            }

            // SAFETY: consulta de familias de cola con handle válido.
            let families = unsafe { instance.get_physical_device_queue_family_properties(device) };
            let mut queue_family_index = None;
            for (index, family) in families.iter().enumerate() {
                if !family.queue_flags.contains(vk::QueueFlags::GRAPHICS) {
                    continue;
                }
                let presents = if surface != vk::SurfaceKHR::null() {
                    // SAFETY: superficie y dispositivo válidos; consulta pura.
                    unsafe {
                        surface_loader.get_physical_device_surface_support(
                            device,
                            index as u32,
                            surface,
                        )?
                    }
                } else {
                    true
                };
                if presents {
                    queue_family_index = Some(index as u32);
                    break;
                }
            }
            let Some(queue_family_index) = queue_family_index else {
                debug!(
                    "GPU '{}' descartada: sin cola gráfica con presentación",
                    cstr_from_array(&props.device_name).to_string_lossy()
                );
                continue;
            };

            // SAFETY: consulta de memoria con handle válido.
            let memory = unsafe { instance.get_physical_device_memory_properties(device) };
            let heap_count = memory.memory_heap_count as usize;
            let type_count = memory.memory_type_count as usize;
            let heaps: Vec<HeapInfo> = memory.memory_heaps[..heap_count]
                .iter()
                .map(|heap| HeapInfo {
                    flags: heap.flags,
                    size: heap.size,
                })
                .collect();
            let memory_types: Vec<_> = memory.memory_types[..type_count]
                .iter()
                .map(|memory_type| memory_type.property_flags)
                .collect();
            let unified_memory = memory_types.iter().any(|flags| {
                flags.contains(
                    vk::MemoryPropertyFlags::DEVICE_LOCAL | vk::MemoryPropertyFlags::HOST_VISIBLE,
                )
            });

            let score = match props.device_type {
                vk::PhysicalDeviceType::DISCRETE_GPU => 3,
                vk::PhysicalDeviceType::INTEGRATED_GPU => 2,
                vk::PhysicalDeviceType::VIRTUAL_GPU => 1,
                _ => 0,
            };
            let info = GpuInfo {
                name: cstr_from_array(&props.device_name)
                    .to_string_lossy()
                    .into_owned(),
                device_type: props.device_type,
                vendor_id: props.vendor_id,
                device_id: props.device_id,
                api_version: props.api_version,
                driver_version: props.driver_version,
                queue_families: families,
                queue_family_index,
                heaps,
                memory_types,
                unified_memory,
            };
            let is_better = best
                .as_ref()
                .map(|(current, _, _)| score > *current)
                .unwrap_or(true);
            if is_better {
                best = Some((score, device, info));
            }
        }

        let Some((_, physical_device, gpu_info)) = best else {
            return Err(RhiError::NoSuitableDevice(
                "se necesita Vulkan 1.3, dynamicRendering, synchronization2, VK_KHR_swapchain y una cola gráfica con presentación".into(),
            ));
        };
        gpu_info.log();

        // ¿Soporta el dispositivo anisotropía? Se habilita solo si está soportada.
        let mut chosen_features = vk::PhysicalDeviceFeatures2::default();
        // SAFETY: dispositivo físico validado; consulta pura.
        unsafe { instance.get_physical_device_features2(physical_device, &mut chosen_features) };
        let anisotropy_supported = chosen_features.features.sampler_anisotropy != 0;
        let anisotropy_enabled = anisotropy_supported;
        info!(
            "samplerAnisotropy: soportado={}, habilitado={}",
            anisotropy_supported, anisotropy_enabled
        );

        let priorities = [1.0_f32];
        let queue_info = vk::DeviceQueueCreateInfo::default()
            .queue_family_index(gpu_info.queue_family_index)
            .queue_priorities(&priorities);
        let device_extensions: Vec<*const c_char> = if has_surface {
            vec![SWAPCHAIN.as_ptr()]
        } else {
            Vec::new()
        };
        let mut dynamic_rendering =
            vk::PhysicalDeviceDynamicRenderingFeatures::default().dynamic_rendering(true);
        let mut synchronization2 =
            vk::PhysicalDeviceSynchronization2Features::default().synchronization2(true);
        let mut features = vk::PhysicalDeviceFeatures2::default()
            .push_next(&mut dynamic_rendering)
            .push_next(&mut synchronization2);
        features.features.sampler_anisotropy = if anisotropy_supported { vk::TRUE } else { 0 };
        let device_info = vk::DeviceCreateInfo::default()
            .queue_create_infos(slice::from_ref(&queue_info))
            .enabled_extension_names(&device_extensions)
            .push_next(&mut features);

        // SAFETY: dispositivo físico validado; estructuras y cadenas `p_next`
        // viven hasta el final de la llamada; las features están activadas.
        let device = unsafe { instance.create_device(physical_device, &device_info, None)? };
        // SAFETY: familia validada y dispositivo creado.
        let queue = unsafe { device.get_device_queue(gpu_info.queue_family_index, 0) };

        Ok(Self {
            entry,
            instance,
            debug_utils,
            messenger,
            surface_loader,
            surface,
            physical_device,
            device,
            queue,
            queue_family_index: gpu_info.queue_family_index,
            anisotropy_supported,
            anisotropy_enabled,
        })
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        // Orden inverso: superficie, dispositivo, messenger, instancia.
        // SAFETY: el renderer (que usa el dispositivo) ya fue destruido; la
        // superficie pertenece a esta instancia y la ventana sigue abierta.
        unsafe {
            if self.surface != vk::SurfaceKHR::null() {
                self.surface_loader.destroy_surface(self.surface, None);
            }
            // SAFETY: sin trabajo en vuelo (el renderer llamó a device_wait_idle).
            self.device.destroy_device(None);
            if self.messenger != vk::DebugUtilsMessengerEXT::default() {
                self.debug_utils
                    .destroy_debug_utils_messenger(self.messenger, None);
            }
            self.instance.destroy_instance(None);
        }
    }
}

unsafe extern "system" fn debug_callback(
    severity: vk::DebugUtilsMessageSeverityFlagsEXT,
    message_types: vk::DebugUtilsMessageTypeFlagsEXT,
    callback_data: *const vk::DebugUtilsMessengerCallbackDataEXT,
    _user_data: *mut c_void,
) -> vk::Bool32 {
    if callback_data.is_null() {
        return vk::FALSE;
    }
    // SAFETY: la spec garantiza un puntero válido durante el callback.
    let data = unsafe { &*callback_data };
    let message = if data.p_message.is_null() {
        "<mensaje vacío>".to_string()
    } else {
        // SAFETY: CStr NUL-terminado y válido durante el callback.
        unsafe { CStr::from_ptr(data.p_message) }
            .to_string_lossy()
            .into_owned()
    };
    let id = if data.p_message_id_name.is_null() {
        "UNKNOWN"
    } else {
        // SAFETY: mismo contrato que `p_message`.
        unsafe { CStr::from_ptr(data.p_message_id_name) }
            .to_str()
            .unwrap_or("UNKNOWN")
    };
    let text = format!("[{id}] {message}");
    let is_validation = message_types.contains(vk::DebugUtilsMessageTypeFlagsEXT::VALIDATION);
    let is_error = severity.contains(vk::DebugUtilsMessageSeverityFlagsEXT::ERROR);
    let is_warning = severity.contains(vk::DebugUtilsMessageSeverityFlagsEXT::WARNING);

    if is_validation && (is_error || is_warning) {
        validation_error(&text);
    } else if is_error {
        error!("{text}");
    } else if is_warning {
        warn!("{text}");
    } else if severity.contains(vk::DebugUtilsMessageSeverityFlagsEXT::INFO) {
        if text.contains("[Loader Message]") {
            debug!("{text}");
        } else {
            info!("{text}");
        }
    } else {
        debug!("{text}");
    }
    vk::FALSE
}

/// Provoca a propósito un error de validación para verificar el messenger.
#[cfg(test)]
pub fn trigger_test_validation_error(device: &ash::Device) {
    // SAFETY: enum inválido a propósito; la validation layer lo detecta antes
    // de pasarlo al driver. El sampler se destruye para no filtrar objetos.
    unsafe {
        let info = vk::SamplerCreateInfo::default()
            .address_mode_u(vk::SamplerAddressMode::from_raw(i32::MAX));
        if let Ok(sampler) = device.create_sampler(&info, None) {
            device.destroy_sampler(sampler, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validation_error_is_counted() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let context = Context::new_headless().expect("no se pudo crear el contexto de Vulkan");
        let before = gn_log::validation_error_count();
        trigger_test_validation_error(&context.device);
        let after = gn_log::validation_error_count();
        assert!(
            after > before,
            "el error de validación provocado no incrementó el contador ({before} -> {after})"
        );
    }
}
