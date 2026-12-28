//! Preferencias globales del editor (no del proyecto).
//!
//! Se guardan fuera de la carpeta del proyecto para conservarse al cambiar
//! de uno a otro y entre arranques: `%APPDATA%\GameNgine\settings.json` en
//! Windows; `$XDG_CONFIG_HOME/gamengine/settings.json` o
//! `~/.config/gamengine/settings.json` en el resto.

use std::path::{Path, PathBuf};

use gn_i18n::Locale;
use serde::{Deserialize, Serialize};

/// Nombre del archivo de preferencias.
pub const SETTINGS_FILE: &str = "settings.json";

/// Preferencias del editor. Los campos desconocidos del archivo se ignoran y
/// los ausentes toman su valor por defecto (compatibilidad entre versiones).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditorSettings {
    /// Idioma de la interfaz por su código (`"en"`, `"es"`, `"pt"`, …).
    /// Ausente = el idioma nativo (inglés).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
}

impl EditorSettings {
    /// Idioma configurado, o el nativo si falta o no se reconoce.
    pub fn locale(&self) -> Locale {
        self.locale
            .as_deref()
            .and_then(Locale::from_code)
            .unwrap_or_default()
    }

    /// Guarda el idioma por su código.
    pub fn set_locale(&mut self, locale: Locale) {
        self.locale = Some(locale.code().to_string());
    }
}

/// Ruta del archivo de preferencias según el entorno, con prioridad
/// `APPDATA` (Windows), `XDG_CONFIG_HOME` y `HOME`. Pura para testearla.
pub fn settings_path_in(
    appdata: Option<&Path>,
    xdg_config_home: Option<&Path>,
    home: Option<&Path>,
) -> Option<PathBuf> {
    let dir = if let Some(appdata) = appdata {
        appdata.join("GameNgine")
    } else if let Some(xdg) = xdg_config_home {
        xdg.join("gamengine")
    } else if let Some(home) = home {
        home.join(".config").join("gamengine")
    } else {
        return None;
    };
    Some(dir.join(SETTINGS_FILE))
}

/// Ruta real de las preferencias en esta máquina.
pub fn settings_path() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA").map(PathBuf::from);
    let xdg = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    let home = std::env::var_os("HOME").map(PathBuf::from);
    settings_path_in(appdata.as_deref(), xdg.as_deref(), home.as_deref())
}

/// Lee las preferencias de `path`. Archivo ausente o inválido = valores por
/// defecto (el editor arranca igualmente).
pub fn load_from(path: &Path) -> EditorSettings {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| match serde_json::from_str(&text) {
            Ok(settings) => Some(settings),
            Err(error) => {
                gn_log::warn!(
                    "preferencias: {} no es válido ({error}); se usan las de por defecto",
                    path.display()
                );
                None
            }
        })
        .unwrap_or_default()
}

/// Escribe las preferencias en `path`, creando su carpeta si hace falta.
pub fn save_to(path: &Path, settings: &EditorSettings) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("no se pudo crear {}: {error}", parent.display()))?;
    }
    let text = serde_json::to_string_pretty(settings)
        .map_err(|error| format!("no se pudieron serializar las preferencias: {error}"))?;
    std::fs::write(path, text)
        .map_err(|error| format!("no se pudo escribir {}: {error}", path.display()))
}

/// Idioma guardado en `path`, o el nativo.
pub fn load_locale(path: &Path) -> Locale {
    load_from(path).locale()
}

/// Guarda solo el idioma en `path`, conservando el resto de preferencias.
pub fn save_locale_at(path: &Path, locale: Locale) -> Result<(), String> {
    let mut settings = load_from(path);
    settings.set_locale(locale);
    save_to(path, &settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gng_settings_{}_{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn settings_roundtrip_keeps_the_locale() {
        let dir = temp_dir("roundtrip");
        let path = dir.join("settings.json");
        assert_eq!(load_locale(&path), Locale::English, "sin archivo: nativo");
        save_locale_at(&path, Locale::Spanish).expect("guardar");
        assert_eq!(load_locale(&path), Locale::Spanish);
        // Guardar otro idioma conserva el resto de campos.
        std::fs::write(&path, r#"{"locale":"es","otro":7}"#).unwrap();
        save_locale_at(&path, Locale::English).expect("guardar");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"locale\": \"en\""), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unknown_or_broken_locale_falls_back_to_english() {
        let dir = temp_dir("fallback");
        let path = dir.join("settings.json");
        std::fs::write(&path, r#"{"locale":"xx"}"#).unwrap();
        assert_eq!(load_locale(&path), Locale::English, "idioma desconocido");
        std::fs::write(&path, "no es json").unwrap();
        assert_eq!(load_locale(&path), Locale::English, "archivo roto");
        std::fs::write(&path, r#"{"locale":"es"}"#).unwrap();
        assert_eq!(load_locale(&path), Locale::Spanish);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_path_prefers_appdata_then_xdg_then_home() {
        let appdata = Path::new("C:/Users/x/AppData/Roaming");
        let xdg = Path::new("/home/x/.config");
        let home = Path::new("/home/x");
        assert_eq!(
            settings_path_in(Some(appdata), Some(xdg), Some(home)),
            Some(appdata.join("GameNgine").join(SETTINGS_FILE))
        );
        assert_eq!(
            settings_path_in(None, Some(xdg), Some(home)),
            Some(xdg.join("gamengine").join(SETTINGS_FILE))
        );
        assert_eq!(
            settings_path_in(None, None, Some(home)),
            Some(home.join(".config").join("gamengine").join(SETTINGS_FILE))
        );
        assert_eq!(settings_path_in(None, None, None), None);
    }
}
