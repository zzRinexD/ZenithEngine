//! Exportación de un proyecto como juego independiente.
//!
//! El empaquetado es una función pura sobre el sistema de archivos (sin UI ni
//! proceso de compilación): copia el ejecutable del runtime con el nombre del
//! juego, escribe `game.zenproj` con la configuración de ventana elegida y
//! copia `scenes/` y `assets/`. La compilación en release y el diálogo viven
//! en `app.rs`, que llama aquí cuando el binario ya existe.

use std::path::{Path, PathBuf};

use gn_project::{GameConfig, GameWindowMode, PROJECT_MANIFEST, ProjectManifest};

/// Nombre del ejecutable del runtime en esta plataforma.
pub fn runtime_binary_name() -> &'static str {
    if cfg!(windows) {
        "gn-runtime.exe"
    } else {
        "gn-runtime"
    }
}

/// Ejecutable del runtime dentro del workspace (`target/release`).
pub fn runtime_executable(workspace: &Path) -> PathBuf {
    workspace
        .join("target")
        .join("release")
        .join(runtime_binary_name())
}

/// Runtime precompilado junto al ejecutable del editor, si existe.
///
/// Un GameDitor distribuido como binario portable (zip de Release) lleva
/// `gn-runtime` al lado, así que exportar es solo copiar: no hace falta
/// Rust ni Cargo en la máquina. `editor_exe` es la ruta del ejecutable del
/// editor (en producción, `std::env::current_exe()`); se recibe por
/// parámetro para poder probarlo sin tocar el proceso real.
pub fn precompiled_runtime(editor_exe: &Path) -> Option<PathBuf> {
    let dir = editor_exe.parent()?;
    let candidate = dir.join(runtime_binary_name());
    candidate.is_file().then_some(candidate)
}

/// [`precompiled_runtime`] para el ejecutable del editor en marcha.
pub fn precompiled_runtime_next_to_editor() -> Option<PathBuf> {
    precompiled_runtime(&std::env::current_exe().ok()?)
}

/// Raíz del workspace: `crates/gn-editor` está dos niveles por debajo.
pub fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .canonicalize()
        .unwrap_or_else(|_| Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
}

/// Nombre del ejecutable del juego: `MiJuego.exe` en Windows, `MiJuego` en
/// el resto de plataformas.
pub fn executable_name(game_name: &str) -> String {
    let base = sanitize_name(game_name);
    if cfg!(windows) {
        format!("{base}.exe")
    } else {
        base
    }
}

/// Nombre seguro para archivo y carpeta: letras, números, `-`, `_` y espacio
/// se conservan; el resto pasa a `_`. Vacío → `Juego`.
pub fn sanitize_name(name: &str) -> String {
    let clean: String = name
        .trim()
        .chars()
        .map(|character| {
            if character.is_alphanumeric() || matches!(character, '-' | '_' | ' ') {
                character
            } else {
                '_'
            }
        })
        .collect();
    if clean.trim().is_empty() {
        "Juego".into()
    } else {
        clean
    }
}

/// Carpeta de salida por defecto: `<proyecto>/export/<Nombre>/`.
pub fn default_output_dir(project_root: &Path, game_name: &str) -> PathBuf {
    project_root.join("export").join(sanitize_name(game_name))
}

/// Resultado de una exportación correcta.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportReport {
    /// Carpeta con el juego empaquetado.
    pub output_dir: PathBuf,
    /// Ejecutable renombrado con el nombre del juego.
    pub executable: PathBuf,
    /// Manifiesto que leerá el runtime (`game.zenproj`).
    pub manifest: PathBuf,
}

/// Empaqueta el juego en `output_dir`:
/// 1. escribe `game.zenproj` con la configuración de ventana elegida,
/// 2. copia el ejecutable del runtime renombrado,
/// 3. copia `scenes/` y `assets/` del proyecto.
pub fn package_game(
    project_root: &Path,
    game_name: &str,
    output_dir: &Path,
    window: GameWindowMode,
    scene: Option<String>,
    runtime_exe: &Path,
) -> Result<ExportReport, String> {
    let manifest_path = project_root.join(PROJECT_MANIFEST);
    let text = std::fs::read_to_string(&manifest_path)
        .map_err(|error| format!("no se pudo leer {}: {error}", manifest_path.display()))?;
    let mut manifest = ProjectManifest::from_json(&text)?;
    manifest.game = Some(GameConfig { window, scene });
    if !runtime_exe.is_file() {
        return Err(format!(
            "no existe el ejecutable del runtime: {} (¿compilaste en release?)",
            runtime_exe.display()
        ));
    }
    std::fs::create_dir_all(output_dir).map_err(|error| {
        format!(
            "no se pudo crear la carpeta de salida {}: {error}",
            output_dir.display()
        )
    })?;
    let executable = output_dir.join(executable_name(game_name));
    std::fs::copy(runtime_exe, &executable).map_err(|error| {
        format!(
            "no se pudo copiar {} a {}: {error}",
            runtime_exe.display(),
            executable.display()
        )
    })?;
    let manifest_out = output_dir.join("game.zenproj");
    std::fs::write(&manifest_out, manifest.to_json()?)
        .map_err(|error| format!("no se pudo escribir {}: {error}", manifest_out.display()))?;
    copy_dir(&project_root.join("scenes"), &output_dir.join("scenes"))?;
    copy_dir(&project_root.join("assets"), &output_dir.join("assets"))?;
    Ok(ExportReport {
        output_dir: output_dir.to_path_buf(),
        executable,
        manifest: manifest_out,
    })
}

/// Copia `src` a `dst` recursivamente (creando `dst`).
pub fn copy_dir(src: &Path, dst: &Path) -> Result<(), String> {
    if !src.is_dir() {
        return Err(format!("no existe la carpeta {}", src.display()));
    }
    std::fs::create_dir_all(dst)
        .map_err(|error| format!("no se pudo crear {}: {error}", dst.display()))?;
    let entries = std::fs::read_dir(src)
        .map_err(|error| format!("no se pudo leer {}: {error}", src.display()))?;
    for entry in entries {
        let entry =
            entry.map_err(|error| format!("entrada ilegible en {}: {error}", src.display()))?;
        let path = entry.path();
        let target = dst.join(entry.file_name());
        if path.is_dir() {
            copy_dir(&path, &target)?;
        } else {
            std::fs::copy(&path, &target).map_err(|error| {
                format!(
                    "no se pudo copiar {} a {}: {error}",
                    path.display(),
                    target.display()
                )
            })?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gng_export_{}_{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("carpeta temporal");
        dir
    }

    /// Proyecto de prueba mínimo: manifiesto, escena, assets y un runtime
    /// falso (no se compila nada para empaquetar).
    fn fake_project(root: &Path) -> PathBuf {
        std::fs::create_dir_all(root.join("scenes")).unwrap();
        std::fs::create_dir_all(root.join("assets/scripts")).unwrap();
        std::fs::create_dir_all(root.join("assets/models")).unwrap();
        std::fs::write(
            root.join(PROJECT_MANIFEST),
            ProjectManifest::new("Demo").to_json().unwrap(),
        )
        .unwrap();
        std::fs::write(root.join("scenes/inicio.zen"), "escena").unwrap();
        std::fs::write(root.join("assets/scripts/jugador.lua"), "print(1)").unwrap();
        std::fs::write(root.join("assets/models/cubo.gltf"), "{}").unwrap();
        let runtime = root.join(if cfg!(windows) {
            "runtime_falso.exe"
        } else {
            "runtime_falso"
        });
        std::fs::write(&runtime, b"Falso runtime").unwrap();
        runtime
    }

    #[test]
    fn precompiled_runtime_resolves_next_to_the_editor() {
        let dir = temp_dir("precompilado");
        let editor = dir.join(if cfg!(windows) {
            "GameDitor.exe"
        } else {
            "GameDitor"
        });
        std::fs::write(&editor, b"editor").unwrap();
        // Sin runtime al lado no hay atajo: se compilará como hasta ahora.
        assert_eq!(precompiled_runtime(&editor), None);

        // Con gn-runtime junto al editor, se resuelve ese binario.
        let runtime = dir.join(runtime_binary_name());
        std::fs::write(&runtime, b"runtime").unwrap();
        assert_eq!(precompiled_runtime(&editor), Some(runtime.clone()));

        // Una carpeta llamada igual no cuenta como binario.
        std::fs::remove_file(&runtime).unwrap();
        std::fs::create_dir(&runtime).unwrap();
        assert_eq!(precompiled_runtime(&editor), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn names_are_sanitized_for_files_and_folders() {
        assert_eq!(sanitize_name("Mi Juego"), "Mi Juego");
        assert_eq!(sanitize_name("Mi/Juego:2"), "Mi_Juego_2");
        assert_eq!(sanitize_name("   "), "Juego");
        assert!(executable_name("Demo").ends_with(if cfg!(windows) { ".exe" } else { "" }));
    }

    #[test]
    fn packaging_copies_the_project_and_writes_the_game_manifest() {
        let dir = temp_dir("package");
        let project = dir.join("MiJuego");
        let runtime = fake_project(&project);
        let output = dir.join("salida");
        let report = package_game(
            &project,
            "Mi Juego",
            &output,
            GameWindowMode::Window1920x1080,
            Some("scenes/inicio.zen".into()),
            &runtime,
        )
        .expect("exporta");
        assert_eq!(report.output_dir, output);
        assert!(report.executable.is_file(), "ejecutable copiado");
        assert!(
            report
                .executable
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("Mi Juego"),
            "nombre del juego"
        );
        assert!(output.join("scenes/inicio.zen").is_file());
        assert!(output.join("assets/scripts/jugador.lua").is_file());
        assert!(output.join("assets/models/cubo.gltf").is_file());
        let text = std::fs::read_to_string(&report.manifest).unwrap();
        let manifest = ProjectManifest::from_json(&text).unwrap();
        assert_eq!(manifest.name, "Demo");
        let game = manifest.game.expect("configuración del juego");
        assert_eq!(game.window, GameWindowMode::Window1920x1080);
        assert_eq!(game.scene.as_deref(), Some("scenes/inicio.zen"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn packaging_without_a_runtime_executable_fails_clearly() {
        let dir = temp_dir("sin_runtime");
        let project = dir.join("Proyecto");
        fake_project(&project);
        let error = package_game(
            &project,
            "Demo",
            &dir.join("salida"),
            GameWindowMode::Window1280x720,
            None,
            &dir.join("no_existe.exe"),
        )
        .expect_err("sin runtime no exporta");
        assert!(error.contains("runtime"), "{error}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
