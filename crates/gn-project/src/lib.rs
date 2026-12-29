//! Formato del proyecto de GameNgine (`project.zenproj`), compartido por el
//! editor y el runtime standalone.
//!
//! Solo tipos de datos con serde: el editor lo gestiona (crear, abrir,
//! escanear) y `gn-app` lo lee al arrancar un juego exportado. Mantener una
//! única definición evita que el editor y el runtime entiendan el manifiesto
//! de forma distinta.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Nombre del manifiesto del proyecto del editor (`project.zenproj`).
pub const PROJECT_MANIFEST: &str = "project.zenproj";

/// Nombre del manifiesto del juego compilado (`zen.config`), desacoplado del
/// proyecto del editor. Almacena la configuración del juego final.
pub const ZEN_CONFIG: &str = "zen.config";

/// Versión del formato del manifiesto.
pub const PROJECT_VERSION: u32 = 1;

/// Resolución por defecto de una ventana de juego.
pub const DEFAULT_GAME_WIDTH: u32 = 1280;
/// Altura por defecto de una ventana de juego.
pub const DEFAULT_GAME_HEIGHT: u32 = 720;

/// Modo de ventana con el que arranca el juego exportado.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum GameWindowMode {
    /// Ventana de 1280x720.
    #[default]
    #[serde(rename = "window_1280x720")]
    Window1280x720,
    /// Ventana de 1920x1080.
    #[serde(rename = "window_1920x1080")]
    Window1920x1080,
    /// Ventana maximizada.
    #[serde(rename = "maximized")]
    Maximized,
    /// Pantalla completa (borderless del monitor actual).
    #[serde(rename = "fullscreen")]
    Fullscreen,
}

impl GameWindowMode {
    /// Tamaño de ventana pedido; en maximizada/pantalla completa es el
    /// inicial antes de maximizar.
    pub fn resolution(self) -> (u32, u32) {
        match self {
            GameWindowMode::Window1280x720 => (1280, 720),
            GameWindowMode::Window1920x1080 => (1920, 1080),
            GameWindowMode::Maximized | GameWindowMode::Fullscreen => {
                (DEFAULT_GAME_WIDTH, DEFAULT_GAME_HEIGHT)
            }
        }
    }

    /// ¿Arranca maximizada?
    pub fn maximized(self) -> bool {
        matches!(self, GameWindowMode::Maximized)
    }

    /// ¿Arranca a pantalla completa?
    pub fn fullscreen(self) -> bool {
        matches!(self, GameWindowMode::Fullscreen)
    }
}

/// Configuración del juego exportado: cómo arranca el runtime standalone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameConfig {
    /// Modo de ventana inicial.
    #[serde(default)]
    pub window: GameWindowMode,
    /// Escena inicial relativa al proyecto (`scenes/x.zen`). Sin ella se
    /// usa la primera escena encontrada en `scenes/`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<String>,
    /// Renderizado PBR Cook-Torrance GGX activo (D155).
    #[serde(default = "default_pbr_enabled")]
    pub pbr_enabled: bool,
}

fn default_pbr_enabled() -> bool {
    true
}

impl Default for GameConfig {
    fn default() -> Self {
        Self {
            window: GameWindowMode::default(),
            scene: None,
            pbr_enabled: true,
        }
    }
}

/// Modo de arranque de la ventana del juego compilado (zen.config).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum WindowMode {
    /// Ventana normal con resolución configurable.
    #[default]
    #[serde(rename = "windowed")]
    Windowed,
    /// Ventana maximizada al arrancar.
    #[serde(rename = "maximized")]
    Maximized,
    /// Pantalla completa sin bordes del monitor actual.
    #[serde(rename = "borderless_fullscreen")]
    BorderlessFullscreen,
    /// Pantalla completa exclusiva.
    #[serde(rename = "fullscreen")]
    Fullscreen,
}

impl WindowMode {
    /// ¿Arranca maximizada?
    pub fn maximized(self) -> bool {
        matches!(self, WindowMode::Maximized)
    }

    /// ¿Arranca a pantalla completa (borderless o exclusiva)?
    pub fn fullscreen(self) -> bool {
        matches!(
            self,
            WindowMode::Fullscreen | WindowMode::BorderlessFullscreen
        )
    }
}

/// Configuración del juego compilado almacenada en `zen.config`.
///
/// Desacoplada de `project.zenproj` (que solo guarda preferencias del
/// editor). El runtime la lee para saber cómo arrancar la ventana y qué
/// escena cargar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZenConfig {
    /// Nombre del juego y nombre base del ejecutable `.exe` generado.
    pub game_name: String,
    /// Título de la ventana del juego.
    pub window_title: String,
    /// Ruta relativa al archivo `.ico` del juego (opcional).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_path: Option<String>,
    /// Modo de arranque de la ventana.
    #[serde(default)]
    pub window_mode: WindowMode,
    /// Resolución inicial en modo ventana (ancho x alto).
    #[serde(default = "default_zen_resolution")]
    pub resolution: [u32; 2],
    /// Escena principal con la que arranca el juego (relativa al proyecto).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_scene: Option<String>,
}

fn default_zen_resolution() -> [u32; 2] {
    [DEFAULT_GAME_WIDTH, DEFAULT_GAME_HEIGHT]
}

impl Default for ZenConfig {
    fn default() -> Self {
        Self {
            game_name: "Juego".into(),
            window_title: "Juego".into(),
            icon_path: None,
            window_mode: WindowMode::default(),
            resolution: [DEFAULT_GAME_WIDTH, DEFAULT_GAME_HEIGHT],
            start_scene: None,
        }
    }
}

impl ZenConfig {
    /// Ruta de `zen.config` dentro de la raíz del proyecto.
    pub fn path(project_root: &Path) -> PathBuf {
        project_root.join(ZEN_CONFIG)
    }

    /// Lee `zen.config` si existe; si no, devuelve `None`.
    pub fn load(project_root: &Path) -> Option<Result<Self, String>> {
        let path = Self::path(project_root);
        let text = std::fs::read_to_string(&path).ok()?;
        Some(
            serde_json::from_str(&text)
                .map_err(|error| format!("{} no es JSON válido: {error}", path.display())),
        )
    }

    /// Guarda `zen.config` en la raíz del proyecto (JSON legible).
    pub fn save(&self, project_root: &Path) -> Result<(), String> {
        let path = Self::path(project_root);
        let json = serde_json::to_string_pretty(self)
            .map_err(|error| format!("no se pudo serializar zen.config: {error}"))?;
        std::fs::write(&path, json)
            .map_err(|error| format!("no se pudo escribir {}: {error}", path.display()))
    }

    /// Migración automática: si existe `game.zenproj` con el bloque `game`
    /// y no existe `zen.config`, crea `zen.config` a partir de esos valores
    /// sin tocar el manifiesto del editor.
    pub fn migrate_from_project_manifest(project_root: &Path) -> Result<Option<Self>, String> {
        let manifest_path = project_root.join(PROJECT_MANIFEST);
        let text = match std::fs::read_to_string(&manifest_path) {
            Ok(t) => t,
            Err(_) => return Ok(None),
        };
        let manifest: ProjectManifest = match serde_json::from_str(&text) {
            Ok(m) => m,
            Err(_) => return Ok(None),
        };
        let Some(game) = manifest.game else {
            return Ok(None);
        };
        // Si ya existe zen.config, no sobrescribir.
        if Self::path(project_root).is_file() {
            return Ok(None);
        }
        let (width, height) = game.window.resolution();
        let config = Self {
            game_name: manifest.name.clone(),
            window_title: manifest.name.clone(),
            icon_path: None,
            window_mode: match game.window {
                GameWindowMode::Maximized => WindowMode::Maximized,
                GameWindowMode::Fullscreen => WindowMode::Fullscreen,
                _ => WindowMode::Windowed,
            },
            resolution: [width, height],
            start_scene: game.scene,
        };
        config.save(project_root)?;
        Ok(Some(config))
    }
}

/// Valor por defecto de las opciones que nacen activadas.
fn default_true() -> bool {
    true
}

fn default_camera_speed() -> f32 {
    8.0
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum ViewportAspectRatio {
    Free,
    Ratio16x9,
    Ratio16x10,
    Ratio21x9,
    Ratio20x9,
    Ratio20x18,
    Ratio2x1,
    Ratio4x3,
    Custom(f32, f32),
}

impl ViewportAspectRatio {
    pub fn ratio(&self) -> Option<f32> {
        match self {
            Self::Free => None,
            Self::Ratio16x9 => Some(16.0 / 9.0),
            Self::Ratio16x10 => Some(16.0 / 10.0),
            Self::Ratio21x9 => Some(21.0 / 9.0),
            Self::Ratio20x9 => Some(20.0 / 9.0),
            Self::Ratio20x18 => Some(20.0 / 18.0),
            Self::Ratio2x1 => Some(2.0),
            Self::Ratio4x3 => Some(4.0 / 3.0),
            Self::Custom(w, h) => {
                if *w > 0.0 && *h > 0.0 {
                    Some(*w / *h)
                } else {
                    None
                }
            }
        }
    }
}

impl Default for ViewportAspectRatio {
    fn default() -> Self {
        Self::Ratio16x9
    }
}

/// Contenido del manifiesto `project.zenproj`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectManifest {
    /// Nombre visible del proyecto.
    pub name: String,
    /// Versión del formato del manifiesto.
    pub version: u32,
    /// Opciones del editor guardadas con el proyecto: ¿mostrar las formas
    /// de colisión en el Viewport? (campo opcional: los manifiestos
    /// anteriores cargan con el valor por defecto).
    #[serde(default)]
    pub show_colliders: bool,
    /// Opciones del editor guardadas con el proyecto: ¿mostrar la
    /// previsualización de UI en el Viewport? (activado por defecto;
    /// los manifiestos anteriores cargan con true).
    #[serde(default = "default_true")]
    pub show_ui: bool,
    /// Opciones del editor guardadas con el proyecto: ¿mostrar la capa
    /// UI del juego durante PlayMode en el Viewport? (activado por
    /// defecto; los manifiestos anteriores cargan con true).
    #[serde(default = "default_true")]
    pub show_play_ui: bool,
    /// Opciones del editor guardadas con el proyecto: ¿mostrar las
    /// entidades lógicas (cámaras, luces) en el Viewport? (activado por
    /// defecto; los manifiestos anteriores cargan con true).
    #[serde(default = "default_true")]
    pub show_logical_entities: bool,
    /// Opciones del editor guardadas con el proyecto: ¿mostrar la
    /// iluminación completa del mundo (luces direccionales y sombras)?
    /// (activado por defecto; los manifiestos anteriores cargan con
    /// true).
    #[serde(default = "default_true")]
    pub show_lighting: bool,
    /// Opciones del editor guardadas con el proyecto: ¿mostrar la
    /// rejilla del mundo?
    #[serde(default = "default_true")]
    pub show_grid: bool,
    #[serde(default)]
    pub viewport_aspect_ratio: ViewportAspectRatio,
    #[serde(default = "default_camera_speed")]
    pub camera_speed: f32,
    /// Configuración del juego exportado (opcional: proyectos anteriores no
    /// la tienen y el runtime usa los valores por defecto).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game: Option<GameConfig>,
}

impl ProjectManifest {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            version: PROJECT_VERSION,
            show_colliders: false,
            show_ui: true,
            show_play_ui: true,
            show_logical_entities: true,
            show_lighting: true,
            show_grid: true,
            viewport_aspect_ratio: ViewportAspectRatio::Ratio16x9,
            camera_speed: 8.0,
            game: None,
        }
    }

    /// Serializa a JSON legible (diff amigable en git).
    pub fn to_json(&self) -> Result<String, String> {
        serde_json::to_string_pretty(self)
            .map_err(|error| format!("no se pudo serializar el proyecto: {error}"))
    }

    /// Lee el manifiesto y comprueba su versión.
    pub fn from_json(text: &str) -> Result<Self, String> {
        let manifest: ProjectManifest = serde_json::from_str(text)
            .map_err(|error| format!("project.zenproj no es JSON válido: {error}"))?;
        manifest.check_version()?;
        Ok(manifest)
    }

    /// Comprueba que la versión del formato es la que entiende este binario.
    pub fn check_version(&self) -> Result<(), String> {
        if self.version == PROJECT_VERSION {
            Ok(())
        } else {
            Err(format!(
                "versión de proyecto {} no soportada (se esperaba {PROJECT_VERSION})",
                self.version
            ))
        }
    }
}

/// Materializa las entradas de un `.zpak` en un directorio de caché en
/// disco, preservando las rutas relativas. Devuelve la raíz de la caché.
/// Si una entrada no se puede escribir se devuelve error.
fn extract_zpak_to_cache(root: &Path, zpak: &ZpakReader) -> Result<PathBuf, String> {
    let cache_root = std::env::temp_dir()
        .join("gn_zpak_cache")
        .join(sanitize_cache_key(root));
    std::fs::create_dir_all(&cache_root).map_err(|error| {
        format!(
            "no se pudo crear la caché {}: {error}",
            cache_root.display()
        )
    })?;
    for entry in &zpak.entries {
        let destination = cache_root.join(&entry.path);
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("no se pudo crear {}: {error}", parent.display()))?;
        }
        let needs_write = match std::fs::metadata(&destination) {
            Ok(metadata) => metadata.len() != entry.content.len() as u64,
            Err(_) => true,
        };
        if needs_write {
            std::fs::write(&destination, &entry.content).map_err(|error| {
                format!("no se pudo escribir {}: {error}", destination.display())
            })?;
        }
    }
    Ok(cache_root)
}

/// Clave estable y segura para una carpeta de caché a partir de la raíz.
fn sanitize_cache_key(root: &Path) -> String {
    root.to_string_lossy()
        .chars()
        .map(|character| {
            if character.is_alphanumeric() || matches!(character, '-' | '_') {
                character
            } else {
                '_'
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_name_version_and_game_config() {
        let mut manifest = ProjectManifest::new("Demo");
        manifest.show_ui = false;
        manifest.game = Some(GameConfig {
            window: GameWindowMode::Fullscreen,
            scene: Some("scenes/inicio.zen".into()),
            pbr_enabled: true,
        });
        let json = manifest.to_json().expect("serializa");
        let loaded = ProjectManifest::from_json(&json).expect("carga");
        assert_eq!(loaded, manifest);
        assert!(!loaded.show_ui);
    }

    #[test]
    fn old_manifests_load_with_defaults() {
        let manifest = ProjectManifest::from_json(r#"{"name": "x", "version": 1}"#)
            .expect("manifiesto anterior");
        assert!(!manifest.show_colliders);
        assert!(
            manifest.show_ui,
            "la UI visible por defecto en manifiestos viejos"
        );
        assert!(manifest.game.is_none());
        assert!(ProjectManifest::new("x").show_ui);
        assert!(ProjectManifest::new("x").show_play_ui);
    }

    #[test]
    fn show_play_ui_roundtrips_and_defaults() {
        let mut manifest = ProjectManifest::new("Demo");
        manifest.show_play_ui = false;
        let json = manifest.to_json().expect("serializa");
        let loaded = ProjectManifest::from_json(&json).expect("carga");
        assert_eq!(loaded, manifest);
        assert!(!loaded.show_play_ui);
        // Retrocompatibilidad: manifiestos viejos cargan con true.
        let old = ProjectManifest::from_json(r#"{"name": "x", "version": 1}"#).expect("viejo");
        assert!(
            old.show_play_ui,
            "show_play_ui por defecto en manifiestos viejos"
        );
    }

    #[test]
    fn a_future_version_is_rejected() {
        let error = ProjectManifest::from_json(r#"{"name": "x", "version": 99}"#)
            .expect_err("versión futura");
        assert!(error.contains("99"), "{error}");
    }

    #[test]
    fn window_modes_map_to_their_resolution_and_flags() {
        assert_eq!(GameWindowMode::Window1280x720.resolution(), (1280, 720));
        assert_eq!(GameWindowMode::Window1920x1080.resolution(), (1920, 1080));
        assert!(GameWindowMode::Maximized.maximized());
        assert!(GameWindowMode::Fullscreen.fullscreen());
        assert!(!GameWindowMode::Window1280x720.maximized());
    }

    #[test]
    fn zen_config_roundtrips_json() {
        let mut config = ZenConfig::default();
        config.game_name = "Mi Juego".into();
        config.window_title = "Mi Juego - Demo".into();
        config.icon_path = Some("assets/icono.ico".into());
        config.window_mode = WindowMode::BorderlessFullscreen;
        config.resolution = [1920, 1080];
        config.start_scene = Some("scenes/nivel1.zen".into());

        let json = serde_json::to_string_pretty(&config).expect("serializa");
        let loaded: ZenConfig = serde_json::from_str(&json).expect("deserializa");
        assert_eq!(loaded, config);
        assert_eq!(loaded.resolution, [1920, 1080]);
        assert!(loaded.window_mode.fullscreen());
    }

    #[test]
    fn zen_config_defaults_are_sensible() {
        let config = ZenConfig::default();
        assert_eq!(config.game_name, "Juego");
        assert_eq!(config.window_title, "Juego");
        assert_eq!(config.window_mode, WindowMode::Windowed);
        assert_eq!(config.resolution, [DEFAULT_GAME_WIDTH, DEFAULT_GAME_HEIGHT]);
        assert!(!config.window_mode.maximized());
        assert!(!config.window_mode.fullscreen());
        assert_eq!(WindowMode::Maximized.maximized(), true);
        assert_eq!(WindowMode::Fullscreen.fullscreen(), true);
        assert_eq!(WindowMode::BorderlessFullscreen.fullscreen(), true);
    }

    #[test]
    fn zen_config_migrates_from_project_manifest_game_block() {
        use std::fs;
        let dir = std::env::temp_dir().join(format!("gng_zen_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("carpeta temporal");

        // project.zenproj con bloque game antiguo y SIN zen.config.
        let manifest = ProjectManifest {
            name: "Proyecto Antiguo".into(),
            version: PROJECT_VERSION,
            show_colliders: false,
            show_ui: true,
            show_play_ui: true,
            show_logical_entities: true,
            show_lighting: true,
            show_grid: true,
            game: Some(GameConfig {
                window: GameWindowMode::Window1920x1080,
                scene: Some("scenes/main.zen".into()),
                pbr_enabled: true,
            }),
        };
        fs::write(dir.join(PROJECT_MANIFEST), manifest.to_json().unwrap()).unwrap();

        let migrated = ZenConfig::migrate_from_project_manifest(&dir).expect("migra");
        assert!(migrated.is_some());
        let config = migrated.unwrap();
        assert_eq!(config.game_name, "Proyecto Antiguo");
        assert_eq!(config.window_title, "Proyecto Antiguo");
        assert_eq!(config.window_mode, WindowMode::Windowed);
        assert_eq!(config.resolution, [1920, 1080]);
        assert_eq!(config.start_scene.as_deref(), Some("scenes/main.zen"));
        assert!(dir.join(ZEN_CONFIG).is_file());

        // Segundo llamado: ya existe zen.config, no sobrescribe.
        let again = ZenConfig::migrate_from_project_manifest(&dir).expect("no migra dos veces");
        assert!(again.is_none());

        // project.zenproj sin bloque game: no migra nada.
        let dir2 = std::env::temp_dir().join(format!("gng_zen2_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir2);
        fs::create_dir_all(&dir2).unwrap();
        let empty = ProjectManifest::new("Vacio");
        fs::write(dir2.join(PROJECT_MANIFEST), empty.to_json().unwrap()).unwrap();
        assert!(
            ZenConfig::migrate_from_project_manifest(&dir2)
                .unwrap()
                .is_none()
        );

        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&dir2);
    }
}

/// Lector de archivos `.zpak` empaquetados por el editor.
#[derive(Debug, Clone)]
pub struct ZpakEntry {
    pub path: String,
    pub content: Vec<u8>,
}

#[derive(Debug, Clone, Default)]
pub struct ZpakReader {
    pub entries: Vec<ZpakEntry>,
}

impl ZpakReader {
    /// Abre un archivo `.zpak` y lee todas las entradas en memoria.
    pub fn open(path: &std::path::Path) -> Result<Self, String> {
        let data =
            std::fs::read(path).map_err(|e| format!("no se pudo leer {}: {e}", path.display()))?;
        if data.len() < 8 || &data[0..4] != b"ZPAK" {
            return Err("archivo .zpak inválido (magia incorrecta)".into());
        }
        let mut cursor = 8usize;
        let count = u32::from_le_bytes(data[cursor..cursor + 4].try_into().unwrap()) as usize;
        cursor += 4;
        let mut entries = Vec::with_capacity(count);
        for _ in 0..count {
            if cursor + 4 > data.len() {
                return Err("archivo .zpak truncado".into());
            }
            let path_len =
                u32::from_le_bytes(data[cursor..cursor + 4].try_into().unwrap()) as usize;
            cursor += 4;
            if cursor + path_len > data.len() {
                return Err("archivo .zpak truncado".into());
            }
            let path = String::from_utf8(data[cursor..cursor + path_len].to_vec())
                .map_err(|_| "ruta no UTF-8 en .zpak".to_string())?;
            cursor += path_len;
            if cursor + 4 > data.len() {
                return Err("archivo .zpak truncado".into());
            }
            let content_len =
                u32::from_le_bytes(data[cursor..cursor + 4].try_into().unwrap()) as usize;
            cursor += 4;
            if cursor + content_len > data.len() {
                return Err("archivo .zpak truncado".into());
            }
            let content = data[cursor..cursor + content_len].to_vec();
            cursor += content_len;
            entries.push(ZpakEntry { path, content });
        }
        Ok(ZpakReader { entries })
    }

    /// Busca una entrada por ruta (con barras).
    pub fn get(&self, path: &str) -> Option<&ZpakEntry> {
        self.entries.iter().find(|e| e.path == path)
    }

    /// Contenido de texto de una entrada.
    pub fn read_text(&self, path: &str) -> Option<String> {
        self.get(path)
            .and_then(|e| String::from_utf8(e.content.clone()).ok())
    }
}

/// Fuente de assets para un juego exportado: lee primero de un `game.zpak`
/// en memoria y, si no está ahí, de las carpetas abiertas en disco.
/// Permite que un juego empaquetado arranque sin archivos sueltos en disco.
#[derive(Debug, Clone, Default)]
pub struct AssetSource {
    /// `.zpak` cargado en memoria (si existe).
    zpak: Option<ZpakReader>,
    /// Carpeta raíz del juego en disco (si hay carpetas abiertas).
    root: Option<PathBuf>,
}

impl AssetSource {
    /// Construye una fuente a partir de un `.zpak` en disco.
    pub fn from_zpak(zpak_path: &Path) -> Result<Self, String> {
        let zpak = ZpakReader::open(zpak_path)
            .map_err(|error| format!("no se pudo abrir {}: {error}", zpak_path.display()))?;
        Ok(AssetSource {
            zpak: Some(zpak),
            root: zpak_path.parent().map(|p| p.to_path_buf()),
        })
    }

    /// Construye una fuente a partir de una carpeta raíz en disco.
    pub fn from_root(root: &Path) -> Self {
        AssetSource {
            zpak: None,
            root: Some(root.to_path_buf()),
        }
    }

    /// Construye una fuente probando primero `.zpak` y, si no existe, la
    /// carpeta raíz.
    ///
    /// Cuando hay `.zpak`, además de conservarlo en memoria se materializa
    /// su contenido en un directorio de caché en disco (preservando las
    /// rutas relativas). Eso permite que los consumidores basados en disco
    /// (resolución de URIs externas de glTF, audio, fuentes de UI) sigan
    /// funcionando sin carpetas sueltas en la carpeta del juego: la caché
    /// se reutiliza entre arranques y se regenera si cambia el tamaño de
    /// alguna entrada.
    pub fn from_project_root(root: &Path) -> Self {
        let zpak_path = root.join("game.zpak");
        if zpak_path.is_file() {
            match ZpakReader::open(&zpak_path) {
                Ok(zpak) => {
                    let extracted =
                        extract_zpak_to_cache(root, &zpak).unwrap_or_else(|_| root.to_path_buf());
                    return AssetSource {
                        zpak: Some(zpak),
                        root: Some(extracted),
                    };
                }
                Err(_) => {} // fallback a disco
            }
        }
        AssetSource {
            zpak: None,
            root: Some(root.to_path_buf()),
        }
    }

    /// Entradas del `.zpak` cargado (vacío si no hay paquete). Útil para
    /// listar escenas/assets sin tocar el disco.
    pub fn entries(&self) -> &[ZpakEntry] {
        self.zpak
            .as_ref()
            .map(|zpak| zpak.entries.as_slice())
            .unwrap_or(&[])
    }

    /// Normaliza una ruta recibida (posiblemente absoluta o con barras
    /// inversas) a la forma relativa con barras que usan el `.zpak` y el
    /// disco. Si la ruta es absoluta y empieza por `self.root`, se recorta
    /// el prefijo y se normalizan las barras. En caso contrario se
    /// normalizan las barras inversas.
    pub fn normalize(&self, path: &str) -> String {
        let mut candidate = path.to_string();
        if let Some(root) = &self.root {
            let root_str = root.to_string_lossy().to_string();
            if candidate.starts_with(&root_str) {
                candidate = candidate[root_str.len()..].to_string();
                if candidate.starts_with(['/', '\\']) {
                    candidate = candidate[1..].to_string();
                }
            }
        }
        // Normalizar barras inversas a barras.
        candidate.replace('\\', "/")
    }

    /// Lee un archivo (escena, script, textura, modelo…) desde el `.zpak`
    /// en memoria o desde disco. Devuelve `None` si no existe.
    pub fn read(&self, relative: &str) -> Option<Vec<u8>> {
        let relative = self.normalize(relative);
        if let Some(zpak) = &self.zpak {
            if let Some(entry) = zpak.get(&relative) {
                return Some(entry.content.clone());
            }
        }
        if let Some(root) = &self.root {
            let path = root.join(&relative);
            if path.is_file() {
                return std::fs::read(&path).ok();
            }
        }
        None
    }

    /// Lee un archivo como texto UTF-8.
    pub fn read_text(&self, relative: &str) -> Option<String> {
        self.read(relative)
            .and_then(|bytes| String::from_utf8(bytes).ok())
    }

    /// Indica si existe un archivo relativo.
    pub fn exists(&self, relative: &str) -> bool {
        let relative = self.normalize(relative);
        if let Some(zpak) = &self.zpak {
            if zpak.get(&relative).is_some() {
                return true;
            }
        }
        if let Some(root) = &self.root {
            if root.join(&relative).is_file() {
                return true;
            }
        }
        false
    }

    /// Devuelve la ruta raíz en disco, si la hay (útil para rutas absolutas
    /// que no sean de assets, p. ej. logs).
    pub fn root(&self) -> Option<&Path> {
        self.root.as_deref()
    }
}
