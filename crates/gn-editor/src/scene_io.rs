//! Guardar/cargar escenas del editor: diálogo nativo, fichero y pose de
//! cámara. La lógica del formato vive en `gn-scene` (`SceneFile`); aquí
//! solo el puente con el sistema (`rfd` + `std::fs`) y la conversión de
//! la cámara del editor a su pose serializable.

use std::path::{Path, PathBuf};

use gn_core::Camera;
use gn_math::Vec3;
use gn_scene::CameraPose;

/// Extensión de los archivos de escena del editor.
pub const SCENE_EXTENSION: &str = "gng";

/// Carpeta por defecto de las escenas guardadas. Es un asset local del
/// usuario: vive en `assets_local/`, fuera del control de versiones.
pub const SCENES_DIR: &str = "assets_local/scenes";

/// Pose serializable de la cámara del editor.
pub fn camera_pose(camera: &Camera) -> CameraPose {
    CameraPose {
        position: camera.position.to_array(),
        yaw: camera.yaw,
        pitch: camera.pitch,
    }
}

/// Cámara del editor desde la pose guardada. La velocidad de vuelo es una
/// preferencia de sesión y no se guarda: nace con el valor por defecto.
pub fn camera_from_pose(pose: CameraPose) -> Camera {
    Camera::new(Vec3::from(pose.position), pose.yaw, pose.pitch)
}

/// Añade la extensión de escena si la ruta no tiene ninguna.
pub fn with_scene_extension(path: &Path) -> PathBuf {
    if path.extension().is_some() {
        path.to_path_buf()
    } else {
        path.with_extension(SCENE_EXTENSION)
    }
}

/// Escribe la escena como texto, creando su carpeta si hace falta.
pub fn write_scene(path: &Path, contents: &str) -> Result<(), String> {
    if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)
            .map_err(|error| format!("no se pudo crear {}: {error}", dir.display()))?;
    }
    std::fs::write(path, contents)
        .map_err(|error| format!("no se pudo escribir {}: {error}", path.display()))
}

/// Lee el texto de una escena guardada.
pub fn read_scene(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path)
        .map_err(|error| format!("no se pudo leer {}: {error}", path.display()))
}

/// Diálogo nativo de guardado (`file_type` es la etiqueta del filtro).
/// `None` si el usuario cancela.
pub fn save_dialog(directory: &Path, file_type: &str) -> Option<PathBuf> {
    rfd::FileDialog::new()
        .add_filter(file_type, &[SCENE_EXTENSION])
        .set_directory(directory)
        .set_file_name(format!("escena.{SCENE_EXTENSION}"))
        .save_file()
}

/// Diálogo nativo de apertura. `None` si el usuario cancela.
pub fn open_dialog(directory: &Path, file_type: &str) -> Option<PathBuf> {
    rfd::FileDialog::new()
        .add_filter(file_type, &[SCENE_EXTENSION])
        .set_directory(directory)
        .pick_file()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_roundtrips_through_pose() {
        let camera = Camera::new(Vec3::new(1.5, -2.0, 3.25), 0.7, -0.4);
        let pose = camera_pose(&camera);
        let back = camera_from_pose(pose);
        assert_eq!(back.position, camera.position);
        assert_eq!(back.yaw, camera.yaw);
        assert_eq!(back.pitch, camera.pitch);
    }

    #[test]
    fn scene_extension_only_when_missing() {
        assert_eq!(
            with_scene_extension(Path::new("a/b")),
            PathBuf::from("a/b.gng")
        );
        assert_eq!(
            with_scene_extension(Path::new("a/b.json")),
            PathBuf::from("a/b.json")
        );
    }
}
