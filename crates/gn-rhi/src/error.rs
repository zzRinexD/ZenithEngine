//! Errores del generador de interfaz de hardware (RHI).

use std::fmt;

#[derive(Debug)]
pub enum RhiError {
    /// No se pudo cargar el loader de Vulkan en runtime.
    Loader(ash::LoadingError),
    /// Una llamada de Vulkan devolvió un error.
    Vulkan(ash::vk::Result),
    /// Falta una layer o extensión necesaria para el modo debug.
    MissingRequirement(String),
    /// No hay ningún dispositivo que cumpla los requisitos del motor.
    NoSuitableDevice(String),
}

impl fmt::Display for RhiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Loader(err) => write!(
                f,
                "no se pudo cargar Vulkan en runtime ({err}); instala un driver con soporte Vulkan 1.3"
            ),
            Self::Vulkan(result) => write!(f, "llamada de Vulkan falló: {result:?}"),
            Self::MissingRequirement(message) => write!(
                f,
                "requisito de Vulkan no cumplido: {message}. Instala el Vulkan SDK de LunarG (https://vulkan.lunarg.com/sdk/home) y reinicia la terminal"
            ),
            Self::NoSuitableDevice(message) => write!(
                f,
                "ninguna GPU cumple los requisitos del motor: {message}. Se exige Vulkan 1.3 con dynamicRendering y synchronization2"
            ),
        }
    }
}

impl std::error::Error for RhiError {}

impl From<ash::LoadingError> for RhiError {
    fn from(value: ash::LoadingError) -> Self {
        Self::Loader(value)
    }
}

impl From<ash::vk::Result> for RhiError {
    fn from(value: ash::vk::Result) -> Self {
        Self::Vulkan(value)
    }
}
