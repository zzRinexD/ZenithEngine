//! Punto de entrada de GameDitor. La lógica está en la librería `gn-editor`.

use gn_editor::app::{parse_exit_after_frames, run};
use gn_log::{assert_clean, error, info, log_file_path, validation_failed};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    gn_log::init();
    let exit_after_frames = match parse_exit_after_frames(&args) {
        Ok(value) => value,
        Err(message) => {
            error!("{message}");
            std::process::exit(2);
        }
    };

    info!("GameDitor {}", env!("CARGO_PKG_VERSION"));
    info!("log: {}", log_file_path().display());

    if let Err(err) = run(exit_after_frames) {
        error!("el editor terminó con error: {err}");
        std::process::exit(1);
    }
    assert_clean("salida del editor");
    if validation_failed() {
        error!("la ejecución terminó con errores de validación de Vulkan");
        std::process::exit(1);
    }
    info!("ejecución terminada correctamente");
}
