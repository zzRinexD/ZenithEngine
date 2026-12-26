//! Formato del proyecto de GameNgine (`project.zenproj`), compartido por el
//! editor y el runtime standalone.
//!
//! Solo tipos de datos con serde: el editor lo gestiona (crear, abrir,
//! escanear) y `gn-app` lo lee al arrancar un juego exportado. Mantener una
//! única definición evita que el editor y el runtime entiendan el manifiesto
//! de forma distinta.

use serde::{Deserialize, Serialize};

/// Nombre del manifiesto que identifica la carpeta como proyecto.
pub const PROJECT_MANIFEST: &str = "project.zenproj";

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
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct GameConfig {
    /// Modo de ventana inicial.
    #[serde(default)]
    pub window: GameWindowMode,
    /// Escena inicial relativa al proyecto (`scenes/x.zen`). Sin ella se
    /// usa la primera escena encontrada en `scenes/`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<String>,
}

/// Valor por defecto de las opciones que nacen activadas.
fn default_true() -> bool {
    true
}

/// Contenido del manifiesto `project.zenproj`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
            show_logical_entities: true,
            show_lighting: true,
            show_grid: true,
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
}
