//! Instancia de Vulkan, validación y dispositivo lógico.
//!
//! Todo el código `unsafe` de este crate vive aquí. Cada bloque lleva un
//! comentario que explica por qué es seguro llamarlo.

use std::{
    ffi::{CStr, c_char, c_void},
    slice,
};

use ash::{ext::debug_utils, vk};
use gn_log::{debug, error, info, validation_error, warn};

use crate::{Result, RhiError};

const VALIDATION_LAYER: &CStr = c"VK_LAYER_KHRONOS_validation";
const DEBUG_UTILS: &CStr = c"VK_EXT_debug_utils";

/// `ash` expone los nombres como arrays fijos de `c_char`, terminados en NUL.
fn cstr_from_array<const N: usize>(value: &[c_char; N]) -> &CStr {
    // SAFETY: la spec de Vulkan (y ash) garantiza que estos arrays tienen un
    // NUL terminal y están rellenos de ceros; el puntero es válido mientras
    // viva la estructura de properties de la que sale el array.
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
        info!("  memoria unificada: {}", self.unified_memory);
        info!("  cola de gráficos elegida: {}", self.queue_family_index);
    }
}

/// Contexto de Vulkan: loader, instancia, validación y dispositivo lógico.
/// Se destruye en orden inverso al de creación en `Drop`.
pub struct Context {
    /// Se guarda para que el loader viva más que la instancia; no se llama
    /// directamente, pero su `Drop` libera la librería Vulkan.
    #[allow(dead_code)]
    entry: ash::Entry,
    instance: ash::Instance,
    debug_utils: debug_utils::Instance,
    messenger: vk::DebugUtilsMessengerEXT,
    pub device: ash::Device,
    pub queue: vk::Queue,
    pub queue_family_index: u32,
}

impl Context {
    /// Crea el loader, la instancia, el messenger de validación y el dispositivo.
    pub fn new() -> Result<Self> {
        // SAFETY: `Entry::load` solo obtiene punteros del loader del sistema.
        // No crea objetos Vulkan y falla limpiamente si no hay driver.
        let entry = unsafe { ash::Entry::load()? };

        let validation_enabled = cfg!(debug_assertions);
        if validation_enabled {
            // SAFETY: consulta de properties de instancia; no modifica estado.
            let layers = unsafe { entry.enumerate_instance_layer_properties()? };
            if !layers
                .iter()
                .any(|layer| cstr_from_array(&layer.layer_name) == VALIDATION_LAYER)
            {
                return Err(RhiError::MissingRequirement(format!(
                    "falta {}",
                    VALIDATION_LAYER.to_string_lossy()
                )));
            }
        }

        // SAFETY: consulta de extensiones de instancia; el puntero `None`
        // significa "extensiones globales", que es lo que queremos.
        let supported_extensions = unsafe { entry.enumerate_instance_extension_properties(None)? };
        let debug_utils_available = supported_extensions
            .iter()
            .any(|ext| cstr_from_array(&ext.extension_name) == DEBUG_UTILS);
        if validation_enabled && !debug_utils_available {
            return Err(RhiError::MissingRequirement(format!(
                "falta {} (necesaria para enviar los errores de validación a gn-log)",
                DEBUG_UTILS.to_string_lossy()
            )));
        }

        let app_info = vk::ApplicationInfo::default()
            .application_name(c"GameNgine")
            .application_version(vk::make_api_version(0, 0, 1, 0))
            .engine_name(c"GameNgine")
            .engine_version(vk::make_api_version(0, 0, 1, 0))
            .api_version(vk::API_VERSION_1_3);

        let mut extension_names: Vec<*const c_char> = Vec::new();
        if debug_utils_available {
            extension_names.push(DEBUG_UTILS.as_ptr());
        }
        let layer_names: Vec<*const c_char> = if validation_enabled {
            vec![VALIDATION_LAYER.as_ptr()]
        } else {
            Vec::new()
        };

        let instance_info = vk::InstanceCreateInfo::default()
            .application_info(&app_info)
            .enabled_extension_names(&extension_names)
            .enabled_layer_names(&layer_names);

        // SAFETY: `app_info`, `extension_names` y `layer_names` viven hasta que
        // `create_instance` termina; las layers/extensions fueron verificadas
        // contra las properties consultadas arriba.
        let instance = unsafe { entry.create_instance(&instance_info, None)? };

        let debug_utils = debug_utils::Instance::new(&entry, &instance);
        let messenger = if debug_utils_available {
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

            // SAFETY: `messenger_info` es válido durante la llamada y el
            // callback es `extern "system"` con la firma exacta de la spec.
            unsafe { debug_utils.create_debug_utils_messenger(&messenger_info, None)? }
        } else {
            vk::DebugUtilsMessengerEXT::default()
        };

        // SAFETY: `enumerate_physical_devices` solo consulta dispositivos; la
        // instancia sigue viva y es la que creamos arriba.
        let devices = unsafe { instance.enumerate_physical_devices()? };
        let mut best: Option<(i32, vk::PhysicalDevice, GpuInfo)> = None;

        for device in devices {
            // SAFETY: el handle viene de `enumerate_physical_devices` y la
            // instancia sigue viva; leer properties es una consulta pura.
            let props = unsafe { instance.get_physical_device_properties(device) };
            if props.api_version < vk::API_VERSION_1_3 {
                debug!(
                    "GPU '{}' descartada: API {}.{}.{} < 1.3",
                    cstr_from_array(&props.device_name).to_string_lossy(),
                    vk::api_version_major(props.api_version),
                    vk::api_version_minor(props.api_version),
                    vk::api_version_patch(props.api_version)
                );
                continue;
            }

            let mut dynamic_rendering = vk::PhysicalDeviceDynamicRenderingFeatures::default();
            let mut synchronization2 = vk::PhysicalDeviceSynchronization2Features::default();
            let mut features = vk::PhysicalDeviceFeatures2::default()
                .push_next(&mut dynamic_rendering)
                .push_next(&mut synchronization2);

            // SAFETY: la cadena `p_next` apunta a variables locales que siguen
            // vivas; `features` es la estructura de salida correcta para 1.1+.
            unsafe { instance.get_physical_device_features2(device, &mut features) };

            let has_dynamic_rendering = dynamic_rendering.dynamic_rendering != 0;
            let has_sync2 = synchronization2.synchronization2 != 0;
            if !has_dynamic_rendering || !has_sync2 {
                debug!(
                    "GPU '{}' descartada: dynamicRendering={}, synchronization2={}",
                    cstr_from_array(&props.device_name).to_string_lossy(),
                    has_dynamic_rendering,
                    has_sync2
                );
                continue;
            }

            // SAFETY: consulta de propiedades de colas con un dispositivo válido.
            let families = unsafe { instance.get_physical_device_queue_family_properties(device) };
            let Some(queue_family_index) = families
                .iter()
                .position(|family| family.queue_flags.contains(vk::QueueFlags::GRAPHICS))
            else {
                debug!(
                    "GPU '{}' descartada: sin cola de gráficos",
                    cstr_from_array(&props.device_name).to_string_lossy()
                );
                continue;
            };

            // SAFETY: consulta de memoria con un dispositivo físico válido.
            let memory = unsafe { instance.get_physical_device_memory_properties(device) };
            let heap_count = memory.memory_heap_count as usize;
            let heaps: Vec<HeapInfo> = memory.memory_heaps[..heap_count]
                .iter()
                .map(|heap| HeapInfo {
                    flags: heap.flags,
                    size: heap.size,
                })
                .collect();
            let unified_memory = memory.memory_types[..memory.memory_type_count as usize]
                .iter()
                .any(|memory_type| {
                    memory_type.property_flags.contains(
                        vk::MemoryPropertyFlags::DEVICE_LOCAL
                            | vk::MemoryPropertyFlags::HOST_VISIBLE,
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
                queue_family_index: queue_family_index as u32,
                heaps,
                unified_memory,
            };

            let is_better = best
                .as_ref()
                .map(|(current_score, _, _)| score > *current_score)
                .unwrap_or(true);
            if is_better {
                best = Some((score, device, info));
            }
        }

        let Some((_, physical_device, gpu_info)) = best else {
            return Err(RhiError::NoSuitableDevice(
                "se probaron todos los dispositivos; se necesita Vulkan 1.3, dynamicRendering, synchronization2 y cola de gráficos".into(),
            ));
        };
        gpu_info.log();

        let priorities = [1.0_f32];
        let queue_info = vk::DeviceQueueCreateInfo::default()
            .queue_family_index(gpu_info.queue_family_index)
            .queue_priorities(&priorities);

        let mut dynamic_rendering =
            vk::PhysicalDeviceDynamicRenderingFeatures::default().dynamic_rendering(true);
        let mut synchronization2 =
            vk::PhysicalDeviceSynchronization2Features::default().synchronization2(true);
        let mut features = vk::PhysicalDeviceFeatures2::default()
            .push_next(&mut dynamic_rendering)
            .push_next(&mut synchronization2);
        let device_info = vk::DeviceCreateInfo::default()
            .queue_create_infos(slice::from_ref(&queue_info))
            .push_next(&mut features);

        // SAFETY: el dispositivo físico fue validado arriba; `queue_info`,
        // `features` y su cadena `p_next` siguen vivos durante la llamada y
        // las features creadas son exactamente las que el dispositivo reportó.
        let device = unsafe { instance.create_device(physical_device, &device_info, None)? };

        // SAFETY: la familia y el índice de cola se obtuvieron de las
        // properties; el dispositivo lógico recién creado está activo.
        let queue = unsafe { device.get_device_queue(gpu_info.queue_family_index, 0) };

        Ok(Self {
            entry,
            instance,
            debug_utils,
            messenger,
            device,
            queue,
            queue_family_index: gpu_info.queue_family_index,
        })
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        // Orden inverso: cola (no se destruye), dispositivo, messenger, instancia.
        // SAFETY: no hay trabajo en vuelo (todavía no hay swapchain ni buffers)
        // y el dispositivo fue creado por esta instancia.
        unsafe {
            self.device.destroy_device(None);
            if self.messenger != vk::DebugUtilsMessengerEXT::default() {
                // SAFETY: el messenger fue creado por este `debug_utils` y no
                // se usa ningún callback después de destruirlo.
                self.debug_utils
                    .destroy_debug_utils_messenger(self.messenger, None);
            }
            // SAFETY: la instancia fue creada por `entry`; todos sus objetos
            // hijos (dispositivo y messenger) ya fueron destruidos.
            self.instance.destroy_instance(None);
        }
        // `entry` solo guarda el handle de la librería; se libera al salir.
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

    // SAFETY: la spec de Vulkan garantiza que `callback_data` apunta a una
    // estructura válida durante toda la llamada al callback.
    let data = unsafe { &*callback_data };
    let message = if data.p_message.is_null() {
        "<mensaje vacío>".to_string()
    } else {
        // SAFETY: la spec garantiza que `p_message` es un CStr NUL-terminado
        // y válido mientras dura el callback.
        unsafe { CStr::from_ptr(data.p_message) }
            .to_string_lossy()
            .into_owned()
    };
    let id = if data.p_message_id_name.is_null() {
        "UNKNOWN"
    } else {
        // SAFETY: mismo argumento de validez que `p_message`.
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
        info!("{text}");
    } else {
        debug!("{text}");
    }

    // `FALSE`: la spec exige devolver false para no abortar la llamada.
    vk::FALSE
}

/// Provoca a propósito un error de validación para verificar el messenger.
/// Solo se compila en tests.
#[cfg(test)]
pub fn trigger_test_validation_error(device: &ash::Device) {
    // SAFETY: el valor de enum es inválido a propósito; la validation layer
    // detecta el parámetro antes de pasarlo al driver y emite un mensaje. El
    // dispositivo pertenece al contexto que creó el test.
    unsafe {
        let info = vk::SamplerCreateInfo::default()
            .address_mode_u(vk::SamplerAddressMode::from_raw(i32::MAX));
        if let Ok(sampler) = device.create_sampler(&info, None) {
            // Evitamos un segundo error de validación por objeto filtrado.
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

        let context = Context::new().expect("no se pudo crear el contexto de Vulkan");
        let before = gn_log::validation_error_count();
        trigger_test_validation_error(&context.device);
        let after = gn_log::validation_error_count();

        assert!(
            after > before,
            "el error de validación provocado no incrementó el contador ({before} -> {after})"
        );
    }
}
