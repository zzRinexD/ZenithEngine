//! Exportación de un proyecto como juego independiente.

use std::io::Write;
use std::path::{Path, PathBuf};

use gn_i18n::{I18n, TextKey};
use gn_project::{
    GameConfig, GameWindowMode, PROJECT_MANIFEST, ProjectManifest, WindowMode, ZEN_CONFIG,
    ZenConfig,
};

pub fn runtime_binary_name() -> &'static str {
    if cfg!(windows) {
        "gn-runtime.exe"
    } else {
        "gn-runtime"
    }
}

pub fn runtime_executable(workspace: &Path) -> PathBuf {
    workspace
        .join("target")
        .join("release")
        .join(runtime_binary_name())
}

pub fn precompiled_runtime(editor_exe: &Path) -> Option<PathBuf> {
    let dir = editor_exe.parent()?;
    let candidate = dir.join(runtime_binary_name());
    candidate.is_file().then_some(candidate)
}

pub fn precompiled_runtime_next_to_editor() -> Option<PathBuf> {
    precompiled_runtime(&std::env::current_exe().ok()?)
}

pub fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .canonicalize()
        .unwrap_or_else(|_| Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
}

pub fn executable_name(game_name: &str, i18n: I18n) -> String {
    let base = sanitize_name(game_name, i18n);
    if cfg!(windows) {
        format!("{base}.exe")
    } else {
        base
    }
}

pub fn sanitize_name(name: &str, i18n: I18n) -> String {
    let clean: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | ' ') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if clean.trim().is_empty() {
        i18n.t(TextKey::DefaultGameName).to_string()
    } else {
        clean
    }
}

pub fn default_output_dir(project_root: &Path, game_name: &str, i18n: I18n) -> PathBuf {
    project_root
        .join("export")
        .join(sanitize_name(game_name, i18n))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExportPlatform {
    #[default]
    Windows,
    Linux,
    Android,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExportMode {
    #[default]
    Packed,
    OpenFolder,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportReport {
    pub output_dir: PathBuf,
    pub executable: PathBuf,
    pub manifest: PathBuf,
    pub zpak: Option<PathBuf>,
}

const ZPAK_MAGIC: &[u8; 4] = b"ZPAK";
const ZPAK_VERSION: u32 = 1;

fn write_zpak_entry<W: Write>(
    writer: &mut W,
    relative_path: &str,
    content: &[u8],
    i18n: I18n,
) -> Result<(), String> {
    let path_bytes = relative_path.as_bytes();
    let zpak_error = |error: std::io::Error| {
        i18n.format(TextKey::ExportZpakError, &[("error", &error.to_string())])
    };
    writer
        .write_all(&(path_bytes.len() as u32).to_le_bytes())
        .map_err(zpak_error)?;
    writer.write_all(path_bytes).map_err(zpak_error)?;
    writer
        .write_all(&(content.len() as u32).to_le_bytes())
        .map_err(zpak_error)?;
    writer.write_all(content).map_err(zpak_error)?;
    Ok(())
}

pub fn package_game(
    project_root: &Path,
    config: &ZenConfig,
    output_dir: &Path,
    scenes: Vec<String>,
    _platform: ExportPlatform,
    mode: ExportMode,
    runtime_exe: &Path,
    i18n: I18n,
) -> Result<ExportReport, String> {
    if !runtime_exe.is_file() {
        return Err(i18n.format(
            TextKey::ExportRuntimeMissing,
            &[("path", &runtime_exe.display().to_string())],
        ));
    }
    let create_error = |path: &Path, error: std::io::Error| {
        i18n.format(
            TextKey::ExportCreateFailed,
            &[
                ("path", &path.display().to_string()),
                ("error", &error.to_string()),
            ],
        )
    };
    let read_error = |path: &Path, error: std::io::Error| {
        i18n.format(
            TextKey::ExportReadFileFailed,
            &[
                ("path", &path.display().to_string()),
                ("error", &error.to_string()),
            ],
        )
    };
    let zpak_error = |error: std::io::Error| {
        i18n.format(TextKey::ExportZpakError, &[("error", &error.to_string())])
    };

    std::fs::create_dir_all(output_dir).map_err(|e| create_error(output_dir, e))?;

    let executable = output_dir.join(executable_name(&config.game_name, i18n));
    std::fs::copy(runtime_exe, &executable).map_err(|e| {
        i18n.format(
            TextKey::ExportCopyRuntimeFailed,
            &[("error", &e.to_string())],
        )
    })?;

    let manifest_path = project_root.join(PROJECT_MANIFEST);
    let text = std::fs::read_to_string(&manifest_path).map_err(|e| {
        i18n.format(
            TextKey::ExportReadManifestFailed,
            &[("error", &e.to_string())],
        )
    })?;
    let mut manifest = ProjectManifest::from_json(&text).map_err(|e| {
        i18n.format(
            TextKey::ExportReadManifestFailed,
            &[("error", &e.to_string())],
        )
    })?;
    let window = match config.window_mode {
        WindowMode::Windowed => GameWindowMode::Window1280x720,
        WindowMode::Maximized => GameWindowMode::Maximized,
        WindowMode::BorderlessFullscreen | WindowMode::Fullscreen => GameWindowMode::Fullscreen,
    };
    manifest.game = Some(GameConfig {
        window,
        scene: config.start_scene.clone(),
        pbr_enabled: true,
    });
    let manifest_out = output_dir.join("game.zenproj");
    let manifest_json = manifest.to_json().map_err(|e| {
        i18n.format(
            TextKey::ExportWriteManifestFailed,
            &[("error", &e.to_string())],
        )
    })?;
    std::fs::write(&manifest_out, manifest_json).map_err(|e| {
        i18n.format(
            TextKey::ExportWriteManifestFailed,
            &[("error", &e.to_string())],
        )
    })?;

    if cfg!(windows)
        && let Some(icon) = &config.icon_path
        && !icon.is_empty()
    {
        let icon_src = project_root.join(icon);
        if icon_src.is_file() {
            crate::pe_icon::embed_icon(&executable, &icon_src)?;
        }
    }

    // Escenas a incluir: las seleccionadas por el usuario, más la escena de
    // arranque si no estaba en la lista (para no dejar el juego sin entrada).
    let mut selected_scenes: Vec<String> = scenes
        .into_iter()
        .map(|scene| scene.replace('\\', "/"))
        .collect();
    if let Some(start) = &config.start_scene {
        let start = start.replace('\\', "/");
        if !selected_scenes.iter().any(|scene| scene == &start) {
            selected_scenes.push(start);
        }
    }

    let zpak = match mode {
        ExportMode::Packed => {
            let zpak_path = output_dir.join("game.zpak");
            let mut file = std::fs::File::create(&zpak_path).map_err(|e| {
                i18n.format(
                    TextKey::ExportCreateZpakFailed,
                    &[("error", &e.to_string())],
                )
            })?;
            file.write_all(ZPAK_MAGIC).map_err(zpak_error)?;
            file.write_all(&ZPAK_VERSION.to_le_bytes())
                .map_err(zpak_error)?;

            let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
            // zen.config siempre viaja dentro del paquete.
            let zen_config_json = serde_json::to_string_pretty(config).map_err(|e| {
                i18n.format(
                    TextKey::ExportSerializeConfigFailed,
                    &[("error", &e.to_string())],
                )
            })?;
            entries.push((ZEN_CONFIG.to_string(), zen_config_json.into_bytes()));
            // Solo las escenas seleccionadas.
            for scene in &selected_scenes {
                let scene_path = project_root.join(scene);
                if scene_path.is_file() {
                    let content =
                        std::fs::read(&scene_path).map_err(|e| read_error(&scene_path, e))?;
                    entries.push((scene.clone(), content));
                }
            }
            // Todos los assets.
            let assets_dir = project_root.join("assets");
            if assets_dir.is_dir() {
                collect_dir(&assets_dir, project_root, &mut entries, i18n)?;
            }
            // Pre-comprimir texturas >= 64x64 a .ztex (con caché en
            // <proyecto>/.zenith/texcache/) y empaquetarlas también.
            compress_project_textures(project_root, &mut entries, i18n)?;

            let count = entries.len() as u32;
            file.write_all(&count.to_le_bytes()).map_err(zpak_error)?;
            for (path, content) in entries {
                write_zpak_entry(&mut file, &path, &content, i18n)?;
            }
            file.flush().map_err(zpak_error)?;
            Some(zpak_path)
        }
        ExportMode::OpenFolder => {
            // zen.config también en carpeta abierta (paridad con el paquete).
            let zen_config_json = serde_json::to_string_pretty(config).map_err(|e| {
                i18n.format(
                    TextKey::ExportSerializeConfigFailed,
                    &[("error", &e.to_string())],
                )
            })?;
            std::fs::write(output_dir.join(ZEN_CONFIG), zen_config_json).map_err(|e| {
                i18n.format(
                    TextKey::ExportWriteConfigFailed,
                    &[("error", &e.to_string())],
                )
            })?;
            // Solo las escenas seleccionadas, preservando su ruta relativa.
            for scene in &selected_scenes {
                let scene_path = project_root.join(scene);
                if scene_path.is_file() {
                    let destination = output_dir.join(scene);
                    if let Some(parent) = destination.parent() {
                        std::fs::create_dir_all(parent).map_err(|e| create_error(parent, e))?;
                    }
                    std::fs::copy(&scene_path, &destination).map_err(|e| {
                        i18n.format(
                            TextKey::ExportCopyFileFailed,
                            &[
                                ("path", &scene_path.display().to_string()),
                                ("error", &e.to_string()),
                            ],
                        )
                    })?;
                }
            }
            // Todos los assets.
            let assets_dir = project_root.join("assets");
            if assets_dir.is_dir() {
                copy_dir(&assets_dir, &output_dir.join("assets"), i18n)?;
            }
            None
        }
    };

    Ok(ExportReport {
        output_dir: output_dir.to_path_buf(),
        executable,
        manifest: manifest_out,
        zpak,
    })
}

pub fn copy_dir(src: &Path, dst: &Path, i18n: I18n) -> Result<(), String> {
    let read_error = |path: &Path, error: std::io::Error| {
        i18n.format(
            TextKey::ExportReadFileFailed,
            &[
                ("path", &path.display().to_string()),
                ("error", &error.to_string()),
            ],
        )
    };
    if !src.is_dir() {
        return Err(i18n.format(
            TextKey::ExportFolderMissing,
            &[("path", &src.display().to_string())],
        ));
    }
    std::fs::create_dir_all(dst).map_err(|e| {
        i18n.format(
            TextKey::ExportCreateFailed,
            &[
                ("path", &dst.display().to_string()),
                ("error", &e.to_string()),
            ],
        )
    })?;
    for entry in std::fs::read_dir(src).map_err(|e| read_error(src, e))? {
        let entry = entry.map_err(|e| {
            i18n.format(TextKey::ExportUnreadableEntry, &[("error", &e.to_string())])
        })?;
        let path = entry.path();
        let target = dst.join(entry.file_name());
        if path.is_dir() {
            copy_dir(&path, &target, i18n)?;
        } else {
            std::fs::copy(&path, &target).map_err(|e| {
                i18n.format(TextKey::ExportCopyFailed, &[("error", &e.to_string())])
            })?;
        }
    }
    Ok(())
}

fn collect_dir(
    dir: &Path,
    project_root: &Path,
    entries: &mut Vec<(String, Vec<u8>)>,
    i18n: I18n,
) -> Result<(), String> {
    let read_error = |path: &Path, error: std::io::Error| {
        i18n.format(
            TextKey::ExportReadFileFailed,
            &[
                ("path", &path.display().to_string()),
                ("error", &error.to_string()),
            ],
        )
    };
    for entry in std::fs::read_dir(dir).map_err(|e| read_error(dir, e))? {
        let entry = entry.map_err(|e| {
            i18n.format(TextKey::ExportUnreadableEntry, &[("error", &e.to_string())])
        })?;
        let path = entry.path();
        if path.is_dir() {
            collect_dir(&path, project_root, entries, i18n)?;
        } else if let Some(rel) = path
            .strip_prefix(project_root)
            .ok()
            .and_then(|p| p.to_str())
        {
            let content = std::fs::read(&path).map_err(|e| read_error(&path, e))?;
            entries.push((rel.replace('\\', "/"), content));
        }
    }
    Ok(())
}

/// Recorre `assets/` y pre-comprime las imágenes >= 64x64 a `.ztex`,
/// añadiéndolas como entradas adicionales al paquete (con caché en disco
/// indexada por el hash del archivo original).
fn compress_project_textures(
    project_root: &Path,
    entries: &mut Vec<(String, Vec<u8>)>,
    i18n: I18n,
) -> Result<(), String> {
    let assets_dir = project_root.join("assets");
    if !assets_dir.is_dir() {
        return Ok(());
    }
    let texcache = project_root.join(".zenith").join("texcache");
    let _ = std::fs::create_dir_all(&texcache);

    fn walk(
        dir: &Path,
        project_root: &Path,
        texcache: &Path,
        entries: &mut Vec<(String, Vec<u8>)>,
        i18n: I18n,
    ) -> Result<(), String> {
        let path_error = |path: &Path, error: std::io::Error| {
            i18n.format(
                TextKey::ExportPathError,
                &[
                    ("path", &path.display().to_string()),
                    ("error", &error.to_string()),
                ],
            )
        };
        for entry in std::fs::read_dir(dir).map_err(|error| path_error(dir, error))? {
            let path = entry
                .map_err(|error| {
                    i18n.format(
                        TextKey::ExportUnreadableEntry,
                        &[("error", &error.to_string())],
                    )
                })?
                .path();
            if path.is_dir() {
                walk(&path, project_root, texcache, entries, i18n)?;
                continue;
            }
            let extension = path
                .extension()
                .and_then(|value| value.to_str())
                .map(str::to_ascii_lowercase);
            let is_image = matches!(
                extension.as_deref(),
                Some("png" | "jpg" | "jpeg" | "webp" | "tga")
            );
            if !is_image {
                continue;
            }
            let bytes = std::fs::read(&path).map_err(|error| path_error(&path, error))?;
            let hash = gn_core::store::content_hash(&bytes);
            let cache_file = texcache.join(format!("{hash}.ztex"));
            let ztex_bytes = if cache_file.is_file() {
                std::fs::read(&cache_file).map_err(|error| path_error(&cache_file, error))?
            } else {
                let image = match gn_assets::load_image(&path) {
                    Ok(image) => image,
                    Err(_) => continue,
                };
                match gn_assets::compress_image(&image.pixels, image.width, image.height) {
                    Some(compressed) => {
                        let ztex = gn_assets::ztex_to_bytes(&compressed);
                        let _ = std::fs::create_dir_all(texcache);
                        let _ = std::fs::write(&cache_file, &ztex);
                        ztex
                    }
                    None => continue,
                }
            };
            let relative = path
                .strip_prefix(project_root)
                .map_err(|error| {
                    i18n.format(TextKey::ExportInvalidPath, &[("error", &error.to_string())])
                })?
                .to_string_lossy()
                .replace('\\', "/");
            let ztex_relative = std::path::Path::new(&relative)
                .with_extension("ztex")
                .to_string_lossy()
                .replace('\\', "/");
            entries.push((ztex_relative, ztex_bytes));
        }
        Ok(())
    }

    walk(&assets_dir, project_root, &texcache, entries, i18n)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gng_export_{}_{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
    fn fake_project(root: &Path) -> PathBuf {
        std::fs::create_dir_all(root.join("scenes")).unwrap();
        std::fs::create_dir_all(root.join("assets/scripts")).unwrap();
        let manifest = ProjectManifest::new("Demo");
        std::fs::write(root.join(PROJECT_MANIFEST), manifest.to_json().unwrap()).unwrap();
        let config = ZenConfig {
            game_name: "Demo".into(),
            window_title: "Demo".into(),
            icon_path: None,
            window_mode: WindowMode::Windowed,
            resolution: [1280, 720],
            start_scene: Some("scenes/inicio.zen".into()),
        };
        std::fs::write(
            root.join(ZEN_CONFIG),
            serde_json::to_string_pretty(&config).unwrap(),
        )
        .unwrap();
        std::fs::write(root.join("scenes/inicio.zen"), "escena").unwrap();
        std::fs::write(root.join("assets/scripts/jugador.lua"), "print(1)").unwrap();
        let runtime = root.join(if cfg!(windows) {
            "runtime_falso.exe"
        } else {
            "runtime_falso"
        });
        std::fs::write(&runtime, b"Falso runtime").unwrap();
        runtime
    }
    #[test]
    fn packaging_packed_mode_creates_zpak() {
        let dir = temp_dir("package_packed");
        let project = dir.join("MiJuego");
        let runtime = fake_project(&project);
        let output = dir.join("salida");
        let config = ZenConfig {
            game_name: "Mi Juego".into(),
            window_title: "Mi Juego".into(),
            icon_path: None,
            window_mode: WindowMode::Windowed,
            resolution: [1280, 720],
            start_scene: Some("scenes/inicio.zen".into()),
        };
        let report = package_game(
            &project,
            &config,
            &output,
            vec!["scenes/inicio.zen".into()],
            ExportPlatform::Windows,
            ExportMode::Packed,
            &runtime,
            I18n::english(),
        )
        .expect("exporta");
        assert!(report.executable.is_file());
        assert!(report.zpak.is_some() && report.zpak.as_ref().unwrap().is_file());
        let zpak_data = std::fs::read(report.zpak.unwrap()).unwrap();
        assert!(&zpak_data[0..4] == ZPAK_MAGIC);
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn packaging_open_folder_mode_creates_loose_folders() {
        let dir = temp_dir("package_open");
        let project = dir.join("MiJuego");
        let runtime = fake_project(&project);
        let output = dir.join("salida");
        let config = ZenConfig::default();
        let report = package_game(
            &project,
            &config,
            &output,
            vec!["scenes/inicio.zen".into()],
            ExportPlatform::Windows,
            ExportMode::OpenFolder,
            &runtime,
            I18n::english(),
        )
        .expect("exporta");
        assert!(report.executable.is_file());
        assert!(report.zpak.is_none());
        assert!(output.join("scenes/inicio.zen").is_file());
        assert!(output.join("assets/scripts/jugador.lua").is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn packaging_without_runtime_fails() {
        let dir = temp_dir("sin_runtime");
        let project = dir.join("Proyecto");
        fake_project(&project);
        let config = ZenConfig::default();
        let err = package_game(
            &project,
            &config,
            &dir.join("salida"),
            vec![],
            ExportPlatform::Windows,
            ExportMode::Packed,
            &dir.join("no_existe.exe"),
            I18n::english(),
        )
        .expect_err("sin runtime");
        assert!(err.contains("runtime"), "{err}");
        let err_es = package_game(
            &project,
            &config,
            &dir.join("salida"),
            vec![],
            ExportPlatform::Windows,
            ExportMode::Packed,
            &dir.join("no_existe.exe"),
            I18n::spanish(),
        )
        .expect_err("sin runtime");
        assert!(err_es.contains("runtime"), "{err_es}");
        assert!(err_es.contains("no existe"), "{err_es}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn packaging_packed_includes_only_selected_scenes() {
        let dir = temp_dir("package_packed_selected");
        let project = dir.join("MiJuego");
        let runtime = fake_project(&project);
        // Segunda escena que NO debe empaquetarse.
        std::fs::write(project.join("scenes/extra.zen"), "escena extra").unwrap();
        let output = dir.join("salida");
        let config = ZenConfig {
            game_name: "Mi Juego".into(),
            window_title: "Mi Juego".into(),
            icon_path: None,
            window_mode: WindowMode::Windowed,
            resolution: [1280, 720],
            start_scene: Some("scenes/inicio.zen".into()),
        };
        let report = package_game(
            &project,
            &config,
            &output,
            vec!["scenes/inicio.zen".into()],
            ExportPlatform::Windows,
            ExportMode::Packed,
            &runtime,
            I18n::english(),
        )
        .expect("exporta");
        let zpak = gn_project::ZpakReader::open(report.zpak.as_ref().unwrap()).expect("zpak");
        let paths: Vec<&str> = zpak
            .entries
            .iter()
            .map(|entry| entry.path.as_str())
            .collect();
        assert!(paths.contains(&"scenes/inicio.zen"), "{paths:?}");
        assert!(paths.contains(&"zen.config"), "{paths:?}");
        assert!(paths.contains(&"assets/scripts/jugador.lua"), "{paths:?}");
        assert!(!paths.contains(&"scenes/extra.zen"), "{paths:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn packaging_open_folder_copies_zen_config() {
        let dir = temp_dir("package_open_zen_config");
        let project = dir.join("MiJuego");
        let runtime = fake_project(&project);
        let output = dir.join("salida");
        let config = ZenConfig::default();
        let report = package_game(
            &project,
            &config,
            &output,
            vec!["scenes/inicio.zen".into()],
            ExportPlatform::Windows,
            ExportMode::OpenFolder,
            &runtime,
            I18n::english(),
        )
        .expect("exporta");
        assert!(report.executable.is_file());
        assert!(output.join("scenes/inicio.zen").is_file());
        assert!(output.join("assets/scripts/jugador.lua").is_file());
        assert!(
            output.join("zen.config").is_file(),
            "falta zen.config en carpeta abierta"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn packaging_embeds_icon_without_loose_ico() {
        use std::io::Cursor;
        let dir = temp_dir("package_icon_embed");
        let project = dir.join("MiJuego");
        let runtime = fake_project(&project);
        // El incrustador requiere un PE real: sustituimos el runtime falso.
        let pe_runtime = project.join(if cfg!(windows) {
            "runtime_falso.exe"
        } else {
            "runtime_falso"
        });
        std::fs::copy(std::env::current_exe().unwrap(), &pe_runtime).unwrap();
        std::fs::create_dir_all(project.join("assets")).unwrap();
        let img = image::RgbaImage::from_pixel(1, 1, image::Rgba([0, 255, 0, 255]));
        let mut ico_bytes = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut Cursor::new(&mut ico_bytes), image::ImageFormat::Ico)
            .unwrap();
        std::fs::write(project.join("assets/icon.ico"), &ico_bytes).unwrap();

        let output = dir.join("salida");
        let mut config = ZenConfig::default();
        config.icon_path = Some("assets/icon.ico".into());
        let report = package_game(
            &project,
            &config,
            &output,
            vec!["scenes/inicio.zen".into()],
            ExportPlatform::Windows,
            ExportMode::Packed,
            &runtime,
            I18n::english(),
        )
        .expect("exporta");
        let loose_icos: Vec<_> = std::fs::read_dir(&output)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| {
                entry
                    .path()
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .map(|ext| ext.eq_ignore_ascii_case("ico"))
                    .unwrap_or(false)
            })
            .collect();
        assert!(
            loose_icos.is_empty(),
            "no debe quedar .ico suelto: {loose_icos:?}"
        );
        assert!(crate::pe_icon::has_group_icon(&report.executable).unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_game_name_follows_the_locale() {
        assert_eq!(sanitize_name("   ", I18n::english()), "Game");
        assert_eq!(sanitize_name("   ", I18n::spanish()), "Juego");
        let expected_executable = if cfg!(windows) { "Game.exe" } else { "Game" };
        assert_eq!(executable_name("", I18n::english()), expected_executable);
        assert_eq!(
            default_output_dir(Path::new("proyecto"), "", I18n::english()),
            PathBuf::from("proyecto").join("export").join("Game")
        );
    }
}
