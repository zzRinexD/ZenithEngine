//! Piezas puras del sistema de scripts del editor: plantilla del `.lua`
//! nuevo, mapeo de la entrada de egui a la entrada que ve Lua y rutas
//! visibles normalizadas.
//!
//! La ejecución de Lua vive en `gn-script` y la UI de las tarjetas en
//! `app`; aquí solo hay funciones sin estado, testeables sin ventana.

use std::collections::BTreeSet;

use eframe::egui;
use gn_script::InputSnapshot;

/// Plantilla del script nuevo (creado desde el Inspector): el nivel de
/// aislamiento explícito (0, hermético) y las tres funciones del ciclo de
/// vida, sin variables de ejemplo (las públicas se detectan del fuente
/// cuando el usuario las escriba).
pub const SCRIPT_TEMPLATE: &str = "isolation(0)\n\
reach(0)\n\
\n\
function start()\n\
end\n\
\n\
function update(dt)\n\
end\n\
\n\
function fixed_update(dt)\n\
end\n";

/// Nombre canónico de una tecla de egui para la API Lua, si se expone.
///
/// Se soportan letras A-Z, dígitos 0-9, Space, Shift, Control y las flechas
/// (más Enter, Escape, Tab y Backspace, útiles sin coste). Los modificadores
/// se normalizan sin lado: Shift izquierdo y derecho son "Shift".
pub fn key_name(key: egui::Key) -> Option<String> {
    use egui::Key;
    match key {
        Key::ShiftLeft | Key::ShiftRight => return Some("Shift".into()),
        Key::ControlLeft | Key::ControlRight => return Some("Control".into()),
        Key::AltLeft | Key::AltRight | Key::SuperLeft | Key::SuperRight => return None,
        _ => {}
    }
    let name = key.name();
    let supported = matches!(
        name,
        "Space" | "Up" | "Down" | "Left" | "Right" | "Enter" | "Escape" | "Tab" | "Backspace"
    ) || (name.chars().count() == 1
        && name
            .chars()
            .next()
            .is_some_and(|character| character.is_ascii_alphanumeric()));
    supported.then(|| name.to_string())
}

/// Entrada de la ventana en este frame tal como la ve Lua: teclas
/// mantenidas y recién pulsadas, ejes, delta del ratón y botones.
pub fn input_snapshot(ctx: &egui::Context) -> InputSnapshot {
    ctx.input(|input| {
        let mut keys_down = BTreeSet::new();
        for key in &input.keys_down {
            if let Some(name) = key_name(*key) {
                keys_down.insert(name);
            }
        }
        // Los modificadores no van en `keys_down`, sí sus flags.
        if input.modifiers.shift {
            keys_down.insert("Shift".into());
        }
        if input.modifiers.ctrl {
            keys_down.insert("Control".into());
        }
        let mut keys_just_pressed = BTreeSet::new();
        for event in &input.events {
            if let egui::Event::Key {
                key,
                pressed: true,
                repeat: false,
                ..
            } = event
                && let Some(name) = key_name(*key)
            {
                keys_just_pressed.insert(name);
            }
        }
        let axis = |positive: &[&str], negative: &[&str]| -> f32 {
            let down = |names: &[&str]| names.iter().any(|name| keys_down.contains(*name));
            f32::from(down(positive)) - f32::from(down(negative))
        };
        let horizontal = axis(&["D", "Right"], &["A", "Left"]);
        let vertical = axis(&["W", "Up"], &["S", "Down"]);
        let delta = input.pointer.delta();
        let mut mouse_buttons_down = BTreeSet::new();
        for (button, name) in [
            (egui::PointerButton::Primary, "Left"),
            (egui::PointerButton::Secondary, "Right"),
            (egui::PointerButton::Middle, "Middle"),
        ] {
            if input.pointer.button_down(button) {
                mouse_buttons_down.insert(name.to_string());
            }
        }
        InputSnapshot {
            keys_down,
            keys_just_pressed,
            horizontal,
            vertical,
            mouse_delta: [delta.x, delta.y],
            mouse_buttons_down,
            // El cursor lo completa el editor con el rectángulo del Viewport;
            // los flancos salen del puntero de egui.
            cursor: None,
            left_down: input.pointer.button_down(egui::PointerButton::Primary),
            left_pressed: input.pointer.button_pressed(egui::PointerButton::Primary),
            left_released: input.pointer.button_released(egui::PointerButton::Primary),
            cursor_locked: false,
            cursor_visible: true,
            right_down: false,
            right_pressed: false,
            right_released: false,
            middle_down: false,
            middle_pressed: false,
            middle_released: false,
        }
    })
}

/// ¿El Modo Play captura entrada en este frame? Solo con la pestaña
/// Cámara activa, la ventana enfocada y la simulación sin pausa. En las
/// demás pestañas (p. ej. Viewport, para inspeccionar) los scripts ven
/// entrada vacía: mover la cámara libre del editor con WASD no mueve al
/// jugador.
pub fn play_captures_input(camera_tab: bool, focused: bool, paused: bool) -> bool {
    camera_tab && focused && !paused
}

/// Ruta de script como se guarda y se muestra: con barras `/` y sin la
/// raíz del proyecto si la ruta es absoluta y cae dentro de él.
pub fn script_path_display(
    path: &std::path::Path,
    project_root: Option<&std::path::Path>,
) -> String {
    let relative = project_root
        .and_then(|root| path.strip_prefix(root).ok())
        .unwrap_or(path);
    relative.to_string_lossy().replace('\\', "/")
}

/// Nombre de archivo visible de una ruta de script (`assets/scripts/x.lua`
/// → `x.lua`), o `None` si está vacía.
pub fn script_file_name(path: &str) -> Option<String> {
    let path = path.trim();
    if path.is_empty() {
        return None;
    }
    path.rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty())
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_template_has_only_the_lifecycle_functions() {
        // isolation(0) y reach(0) explícitos al principio: los niveles por
        // defecto se ven en el fuente y se pueden subir a mano.
        assert!(SCRIPT_TEMPLATE.starts_with("isolation(0)\nreach(0)"));
        for function in [
            "function start()",
            "function update(dt)",
            "function fixed_update(dt)",
        ] {
            assert!(SCRIPT_TEMPLATE.contains(function), "falta {function}");
        }
        // Sin comentario de ejemplo ni variable inicial: la plantilla no
        // detecta ninguna variable pública hasta que el usuario escriba.
        assert!(!SCRIPT_TEMPLATE.contains("-- Variables públicas"));
        assert!(!SCRIPT_TEMPLATE.contains("velocidad"));
        let vars = gn_script::detect_public_vars(SCRIPT_TEMPLATE).expect("plantilla válida");
        assert!(vars.is_empty(), "sin variables iniciales: {vars:?}");
    }

    #[test]
    fn play_input_is_captured_only_with_the_camera_tab_focused_and_running() {
        assert!(play_captures_input(true, true, false));
        assert!(
            !play_captures_input(false, true, false),
            "otra pestaña: nada"
        );
        assert!(!play_captures_input(true, false, false), "sin foco: nada");
        assert!(!play_captures_input(true, true, true), "en pausa: nada");
    }

    #[test]
    fn key_names_are_canonical() {
        assert_eq!(key_name(egui::Key::W).as_deref(), Some("W"));
        assert_eq!(key_name(egui::Key::Num3).as_deref(), Some("3"));
        assert_eq!(key_name(egui::Key::Space).as_deref(), Some("Space"));
        assert_eq!(key_name(egui::Key::ArrowUp).as_deref(), Some("Up"));
        assert_eq!(
            key_name(egui::Key::ShiftLeft).as_deref(),
            Some("Shift"),
            "sin lado: el derecho también es Shift"
        );
        assert_eq!(key_name(egui::Key::AltLeft), None);
    }

    #[test]
    fn script_paths_use_slashes_and_drop_the_project_root() {
        let root = std::path::Path::new("C:/Proyecto");
        let inside = std::path::Path::new("C:/Proyecto/assets/scripts/jugador.lua");
        assert_eq!(
            script_path_display(inside, Some(root)),
            "assets/scripts/jugador.lua"
        );
        let relative = std::path::Path::new("assets\\scripts\\camara.lua");
        assert_eq!(
            script_path_display(relative, Some(root)),
            "assets/scripts/camara.lua"
        );
        let outside = std::path::Path::new("C:/Otro/x.lua");
        assert_eq!(script_path_display(outside, Some(root)), "C:/Otro/x.lua");
    }
}
