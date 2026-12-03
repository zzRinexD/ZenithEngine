//! Logging centralizado y contador de errores de validación.
//!
//! Toda la instrumentación del motor pasa por este crate. Los errores de
//! validación de Vulkan se contabilizan aparte: en debug, **cualquier** error
//! de validación hace fallar el proceso (ver `assert_clean`).

use std::{
    fs::{self, File},
    path::PathBuf,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use tracing_subscriber::prelude::*;

pub use tracing::{debug, error, info, trace, warn};

static VALIDATION_ERRORS: AtomicUsize = AtomicUsize::new(0);

/// Ruta del archivo de log. Se puede sobreescribir con `GN_LOG_DIR`.
pub fn log_file_path() -> PathBuf {
    let dir = std::env::var_os("GN_LOG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_default().join("logs"));
    dir.join("gamengine.log")
}

/// Inicializa el subscriber. El filtro se toma de `RUST_LOG` y por defecto
/// muestra `debug` en compilaciones de depuración y `info` en release.
/// Los mensajes van a consola y a `logs/gamengine.log`.
pub fn init() {
    let default = if cfg!(debug_assertions) {
        "debug"
    } else {
        "info"
    };
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(default));

    let path = log_file_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let file = File::create(&path).expect("no se pudo crear el archivo de log");

    // `try_init` para no panicar si alguien ya instaló un subscriber (tests).
    let _ = tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer().with_writer(std::io::stdout))
        .with(tracing_subscriber::fmt::layer().with_writer(Mutex::new(file)))
        .with(filter)
        .try_init();
}

/// Registra un error de validación de Vulkan y lo contabiliza.
pub fn validation_error(message: &str) {
    VALIDATION_ERRORS.fetch_add(1, Ordering::Relaxed);
    error!(target: "validation", "{message}");
}

/// Número de errores de validación desde el último `reset_validation_errors`.
pub fn validation_error_count() -> usize {
    VALIDATION_ERRORS.load(Ordering::Relaxed)
}

pub fn reset_validation_errors() {
    VALIDATION_ERRORS.store(0, Ordering::Relaxed);
}

/// En debug, falla si ha habido cualquier error de validación.
/// En release solo avisa por log.
pub fn assert_clean(context: &str) {
    let count = validation_error_count();
    if count == 0 {
        return;
    }
    if cfg!(debug_assertions) {
        error!("{context}: {count} error(es) de validación de Vulkan");
        panic!("validación de Vulkan fallida en {context}");
    } else {
        warn!("{context}: {count} error(es) de validación de Vulkan");
    }
}
