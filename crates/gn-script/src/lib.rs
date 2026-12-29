//! Scripting del motor con Lua 5.4 (`mlua`, Lua embebida con `vendored`).
//!
//! Este crate gestiona las máquinas de Lua del **Modo Play** y no expone
//! ningún tipo de `mlua`, igual que `gn-scene` no expone los de `hecs`
//! (D44) ni `gn-physics` los de `rapier3d`. Cada componente Script de la
//! escena tiene su propia instancia con su propia tabla de entorno
//! (`_ENV`) aislada: dos entidades con el mismo `enemigo.lua` no comparten
//! variables.
//!
//! El anfitrión (el editor) no comparte memoria con el script: por cada
//! llamada le entrega una foto del mundo ([`FrameContext`]) y el script
//! devuelve órdenes ([`HostCommand`]) y mensajes ([`LogMessage`]) que el
//! anfitrión aplica. Así este crate es puro respecto a la escena y la
//! física, y los errores de un script se capturan sin `panic`.

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    fmt,
    rc::Rc,
    sync::Arc,
};

use mlua::{Lua, Table, Value};

mod api;
mod detect;
mod value;

pub use detect::detect_public_vars;
pub use value::{PublicVar, ScriptValue, VarKind};

/// Máximo de instrucciones Lua por llamada del ciclo de vida: una red de
/// seguridad para que un `while true do end` no congele el editor. Muy por
/// encima de un frame normal; al superarlo se trata como error del script.
pub(crate) const CALL_INSTRUCTION_LIMIT: u32 = 50_000_000;

/// Niveles de aislamiento de un script: 0 (hermético, por defecto) a 4
/// (abierto). Ver [`ScriptShared::isolation`].
pub const MAX_ISOLATION: u8 = 4;

/// Niveles de alcance de salida: 0 (local, por defecto), 1 (respeta el
/// isolation del destino) o 2 (soberano, lo ignora).
pub const MAX_REACH: u8 = 2;

/// Propiedades reservadas de una UI (globales declarativas, D128/D130/D132/D133).
pub const UI_PROPERTIES: [&str; 24] = [
    "visible",
    "enabled",
    "layer",
    "presence",
    "background_color",
    "border_color",
    "border_width",
    "corner_radius",
    "texture",
    "tint_color",
    "text",
    "text_key",
    "font_size",
    "color",
    "alignment",
    "position",
    "size",
    "rotation",
    "anchor",
    "dock",
    "tab_stop",
    "tab_index",
    "focused",
    "clip_children",
];

/// Callbacks reservados de UI (D128/D130/D133).
pub const UI_CALLBACKS: [&str; 7] = [
    "on_hover_enter",
    "on_hover_exit",
    "on_pressed",
    "on_released",
    "on_click",
    "on_focus",
    "on_blur",
];

/// Distancia de edición (Levenshtein) entre dos nombres.
fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut current = vec![i + 1; b.len() + 1];
        for (j, cb) in b.iter().enumerate() {
            let substitution = previous[j] + usize::from(ca != cb);
            current[j + 1] = substitution.min(previous[j + 1] + 1).min(current[j] + 1);
        }
        previous = current;
    }
    previous[b.len()]
}

/// Erratas probables en nombres declarados por un script de UI: cada nombre
/// a distancia <= 2 de una propiedad o callback reservado se empareja con
/// el reservado más cercano. `on_hover` (prefijo incompleto) sugiere
/// `on_hover_enter`/`on_hover_exit`. Función pura para probar la regla.
pub fn ui_name_warnings(names: &[String]) -> Vec<(String, &'static str)> {
    let mut warnings = Vec::new();
    for name in names {
        if UI_PROPERTIES.contains(&name.as_str()) || UI_CALLBACKS.contains(&name.as_str()) {
            continue;
        }
        if name == "on_hover" {
            warnings.push((name.clone(), "on_hover_enter/on_hover_exit"));
            continue;
        }
        let nearest = UI_PROPERTIES
            .iter()
            .chain(UI_CALLBACKS.iter())
            .min_by_key(|reserved| edit_distance(name, reserved));
        if let Some(reserved) = nearest
            && edit_distance(name, reserved) <= 2
        {
            warnings.push((name.clone(), reserved));
        }
    }
    warnings
}

/// Nombres que pertenecen a la API del motor: nunca se detectan como
/// variables públicas del usuario aunque sean globales.
pub const RESERVED_GLOBALS: [&str; 10] = [
    "entity",
    "input",
    "physics",
    "world",
    "time",
    "log",
    "audio",
    "isolation",
    "reach",
    "game",
];

/// Estado del mundo que ve un script en una llamada (foto inmutable).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FrameContext {
    /// Delta de la llamada en segundos (el del frame o el fijo).
    pub delta: f32,
    /// Tiempo acumulado desde que arrancó el Modo Play.
    pub elapsed: f64,
    /// Entrada de la ventana capturada para este frame.
    pub input: InputSnapshot,
    /// Entidades del mundo efímero, con su estado actual.
    pub entities: Vec<EntityState>,
}

/// Estado de una entidad tal como lo ve Lua.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EntityState {
    /// Identificador interno del anfitrión (índice de entidad).
    pub id: u64,
    /// Nombre visible.
    pub name: String,
    /// Posición global en el mundo.
    pub position: [f32; 3],
    /// Rotación global en grados Euler `[X, Y, Z]` (orden YXZ).
    pub rotation: [f32; 3],
    /// Escala local.
    pub scale: [f32; 3],
    /// Posición en espacio mundo derivada de `World::world_transform_of`.
    pub world_position: [f32; 3],
    /// Rotación en espacio mundo en grados Euler `[X, Y, Z]` (orden YXZ).
    pub world_rotation: [f32; 3],
    /// Escala en espacio mundo derivada de `World::world_transform_of`.
    pub world_scale: [f32; 3],
    /// Dirección `forward` mundial (-Z local rotado).
    pub forward: [f32; 3],
    /// Eje `right` mundial (+X local rotado).
    pub right: [f32; 3],
    /// Eje `up` mundial (+Y local rotado).
    pub up: [f32; 3],
    /// Velocidad lineal actual, si la entidad tiene cuerpo físico.
    pub velocity: Option<[f32; 3]>,
    /// Componente Collider, si la entidad lo tiene.
    pub collider: Option<ColliderState>,
    /// Componente de luz, si la entidad lo tiene.
    pub light: Option<LightState>,
    /// Componente Physics, si la entidad lo tiene.
    pub physics: Option<PhysicsState>,
    /// Componente UI, si la entidad lo tiene.
    pub ui: Option<UiState>,
    /// Componente Transform2D, si la entidad lo tiene.
    pub transform2d: Option<Transform2DState>,
    /// Componente de textura (mapeo UV), si la entidad lo tiene.
    pub texture: Option<TextureMappingState>,
}

/// Estado de mapeo de textura tal como lo ve Lua.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TextureMappingState {
    pub wrap_mode: String,
    pub uv_tiling: [f32; 2],
    pub uv_offset: [f32; 2],
    pub uv_rotation: f32,
}

/// Presencia de una UI tal como la ve Lua (`"incidental"` o `"diegetic"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UiPresence {
    /// HUD de pantalla, plano XY fijo.
    #[default]
    Incidental,
    /// UI dentro del mundo 3D, con plano elegible.
    Diegetic,
}

impl UiPresence {
    /// Texto que ve Lua.
    pub fn as_str(self) -> &'static str {
        match self {
            UiPresence::Incidental => "incidental",
            UiPresence::Diegetic => "diegetic",
        }
    }

    /// Lee el texto canónico de Lua (`"incidental"`/`"diegetic"`).
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "incidental" => Some(UiPresence::Incidental),
            "diegetic" => Some(UiPresence::Diegetic),
            _ => None,
        }
    }
}

/// Componente UI visible desde Lua: presencia, capa y estado de dibujo.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UiState {
    pub presence: UiPresence,
    pub layer: u32,
    pub visible: bool,
    pub enabled: bool,
    /// ¿Tiene el foco de teclado? (D133)
    pub focused: bool,
    /// ¿Participa en navegación por Tab? (D133)
    pub tab_stop: bool,
    /// Orden de navegación por Tab (D133)
    pub tab_index: i32,
    /// Ancla de layout (D133).
    pub anchor: UiAnchor,
    /// Acoplamiento al contenedor (D133).
    pub dock: UiDock,
    /// ¿Recorta a sus hijos? (D134)
    pub clip_children: bool,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            presence: UiPresence::Incidental,
            layer: 1,
            visible: true,
            enabled: true,
            focused: false,
            tab_stop: false,
            tab_index: 0,
            anchor: UiAnchor::default(),
            dock: UiDock::default(),
            clip_children: false,
        }
    }
}

/// Plano de dibujo de una UI tal como lo ve Lua (`"xy"`, `"xz"` o `"zy"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UiPlane {
    #[default]
    Xy,
    Xz,
    Zy,
}

impl UiPlane {
    pub fn as_str(self) -> &'static str {
        match self {
            UiPlane::Xy => "xy",
            UiPlane::Xz => "xz",
            UiPlane::Zy => "zy",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "xy" => Some(UiPlane::Xy),
            "xz" => Some(UiPlane::Xz),
            "zy" => Some(UiPlane::Zy),
            _ => None,
        }
    }
}

/// Transform2D visible desde Lua: posición, tamaño y rotación en el plano.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform2DState {
    pub position: [f32; 2],
    /// Componente Z de la posición (metros) para UI diegética.
    pub position_z: f32,
    pub size: [f32; 2],
    /// Grados sobre la normal del plano (UI incidental).
    pub rotation: f32,
    /// Rotación 3D en grados Euler (rx, ry, rz) para UI diegética.
    pub rotation_3d: [f32; 3],
    /// Plano de dibujo.
    pub plane: UiPlane,
}

impl Default for Transform2DState {
    fn default() -> Self {
        Self {
            position: [0.0; 2],
            position_z: 0.0,
            size: [100.0, 40.0],
            rotation: 0.0,
            rotation_3d: [0.0; 3],
            plane: UiPlane::Xy,
        }
    }
}

/// Transform2D declarativo desde el nivel superior del script (D132):
/// la posición, el tamaño y la rotación que el script define en globals
/// `position`/`size`/`rotation`. Cada campo es `None` si el script no lo
/// declara (o lo anuló).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct UiTransform {
    /// Esquina superior izquierda `[x, y]` de la posición.
    pub position: Option<[f32; 2]>,
    /// Tamaño del rectángulo `[w, h]`.
    pub size: Option<[f32; 2]>,
    /// Rotación en grados.
    pub rotation: Option<f32>,
    /// Posición 3D explícita (metros) para UI diegética: `[x, y, z]`.
    pub position_3d: Option<[f32; 3]>,
    /// Tamaño 3D explícito (metros) para UI diegética: `[w, h]`.
    pub size_3d: Option<[f32; 2]>,
    /// Rotación 3D explícita (grados Euler) para UI diegética: `[rx, ry, rz]`.
    pub rotation_3d: Option<[f32; 3]>,
}

impl UiTransform {
    /// ¿Declara algún campo (position, size o rotation)?
    pub fn is_empty(&self) -> bool {
        self.position.is_none()
            && self.size.is_none()
            && self.rotation.is_none()
            && self.position_3d.is_none()
            && self.size_3d.is_none()
            && self.rotation_3d.is_none()
    }

    /// Devuelve solo los campos que cambiaron respecto a `previous`: los
    /// campos cuyo nuevo valor es `Some` y distinto del anterior. Un campo
    /// que pasa a `None` (el script lo anula) no genera orden.
    pub fn changes_from(&self, previous: &UiTransform) -> UiTransform {
        let mut changed = UiTransform::default();
        if self.position.is_some() && self.position != previous.position {
            changed.position = self.position;
        }
        if self.size.is_some() && self.size != previous.size {
            changed.size = self.size;
        }
        if self.rotation.is_some() && self.rotation != previous.rotation {
            changed.rotation = self.rotation;
        }
        changed
    }

    /// Mezcla los campos declarados sobre el estado actual sin
    /// sobrescribir los que el script no declara.
    pub fn merged(&self, current: Transform2DState) -> Transform2DState {
        let mut state = current;
        if let Some(position) = self.position {
            state.position = position;
        }
        if let Some(size) = self.size {
            state.size = size;
        }
        if let Some(rotation) = self.rotation {
            state.rotation = rotation;
        }
        state
    }
}

/// Color RGBA 0..1.
pub type UiColor = [f32; 4];

/// Alineación del texto de una UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UiAlignment {
    #[default]
    Left,
    Center,
    Right,
}

impl UiAlignment {
    pub fn as_str(self) -> &'static str {
        match self {
            UiAlignment::Left => "left",
            UiAlignment::Center => "center",
            UiAlignment::Right => "right",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "left" => Some(UiAlignment::Left),
            "center" => Some(UiAlignment::Center),
            "right" => Some(UiAlignment::Right),
            _ => None,
        }
    }
}

/// Ancla de layout UI (D133): punto normalizado dentro del contenedor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UiAnchor {
    pub x: f32,
    pub y: f32,
}

impl Default for UiAnchor {
    fn default() -> Self {
        Self { x: 0.0, y: 0.0 }
    }
}

impl UiAnchor {
    /// Parsea un nombre canónico de ancla.
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "top_left" => Self { x: 0.0, y: 0.0 },
            "top_center" => Self { x: 0.5, y: 0.0 },
            "top_right" => Self { x: 1.0, y: 0.0 },
            "center_left" => Self { x: 0.0, y: 0.5 },
            "center" => Self { x: 0.5, y: 0.5 },
            "center_right" => Self { x: 1.0, y: 0.5 },
            "bottom_left" => Self { x: 0.0, y: 1.0 },
            "bottom_center" => Self { x: 0.5, y: 1.0 },
            "bottom_right" => Self { x: 1.0, y: 1.0 },
            _ => return None,
        })
    }

    /// Nombre canónico, si coincide con un preset.
    pub fn name(self) -> Option<&'static str> {
        let close = |a: f32, b: f32| (a - b).abs() < 1e-5;
        Some(if close(self.x, 0.0) && close(self.y, 0.0) {
            "top_left"
        } else if close(self.x, 0.5) && close(self.y, 0.0) {
            "top_center"
        } else if close(self.x, 1.0) && close(self.y, 0.0) {
            "top_right"
        } else if close(self.x, 0.0) && close(self.y, 0.5) {
            "center_left"
        } else if close(self.x, 0.5) && close(self.y, 0.5) {
            "center"
        } else if close(self.x, 1.0) && close(self.y, 0.5) {
            "center_right"
        } else if close(self.x, 0.0) && close(self.y, 1.0) {
            "bottom_left"
        } else if close(self.x, 0.5) && close(self.y, 1.0) {
            "bottom_center"
        } else if close(self.x, 1.0) && close(self.y, 1.0) {
            "bottom_right"
        } else {
            return None;
        })
    }
}

/// Acoplamiento de layout UI (D133).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UiDock {
    #[default]
    None,
    Top,
    Bottom,
    Left,
    Right,
    Fill,
}

impl UiDock {
    pub fn as_str(self) -> &'static str {
        match self {
            UiDock::None => "none",
            UiDock::Top => "top",
            UiDock::Bottom => "bottom",
            UiDock::Left => "left",
            UiDock::Right => "right",
            UiDock::Fill => "fill",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "none" => UiDock::None,
            "top" => UiDock::Top,
            "bottom" => UiDock::Bottom,
            "left" => UiDock::Left,
            "right" => UiDock::Right,
            "fill" => UiDock::Fill,
            _ => return None,
        })
    }
}

/// Propiedades visuales declarativas de una UI: la foto que el host usa
/// para dibujar y hacer hit-test. Salen de las globales reservadas del script
/// (`background_color`, `text`...), que el Inspector puede editar.
#[derive(Debug, Clone, PartialEq)]
pub struct UiVisual {
    pub visible: bool,
    pub enabled: bool,
    pub layer: u32,
    pub layer_set: bool,
    pub presence: UiPresence,
    pub background_color: UiColor,
    pub border_color: UiColor,
    pub border_width: f32,
    pub corner_radius: f32,
    pub texture: Option<String>,
    pub tint_color: UiColor,
    pub text: String,
    pub text_key: Option<String>,
    pub font_size: f32,
    pub color: UiColor,
    pub alignment: UiAlignment,
    /// Transform2D declarativo del script (position/size/rotation), D132.
    pub transform: UiTransform,
    /// Ancla de layout (D133).
    pub anchor: UiAnchor,
    /// Acoplamiento al contenedor (D133).
    pub dock: UiDock,
    /// ¿Participa en navegación por Tab? (D133). `None` si el script no lo fija.
    pub tab_stop: Option<bool>,
    /// Orden de navegación por Tab (D133)
    pub tab_index: i32,
    /// ¿Tiene foco de teclado? (D133)
    pub focused: bool,
    /// ¿Recorta visualmente y en hit-testing a sus hijos UI? (D134)
    pub clip_children: bool,
}

impl Default for UiVisual {
    fn default() -> Self {
        Self {
            visible: true,
            enabled: true,
            layer: 1,
            layer_set: false,
            presence: UiPresence::Incidental,
            background_color: [0.0; 4],
            border_color: [0.0; 4],
            border_width: 0.0,
            corner_radius: 0.0,
            texture: None,
            tint_color: [1.0; 4],
            text: String::new(),
            text_key: None,
            font_size: 18.0,
            color: [1.0; 4],
            alignment: UiAlignment::Left,
            transform: UiTransform::default(),
            anchor: UiAnchor::default(),
            dock: UiDock::default(),
            tab_stop: None,
            tab_index: 0,
            focused: false,
            clip_children: false,
        }
    }
}

/// Propiedades de un Collider visibles (y editables) desde Lua.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ColliderState {
    /// Desplazamiento local respecto al Transform.
    pub offset: [f32; 3],
    /// Escala propia de la colisión.
    pub scale: [f32; 3],
    /// ¿Es un disparador (sensor)?
    pub is_trigger: bool,
}

/// Propiedades de una luz visibles (y editables) desde Lua.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LightState {
    /// Color lineal 0..1 por canal.
    pub color: [f32; 3],
    /// Intensidad.
    pub intensity: f32,
    /// Distancia de atenuación de las luces de punto, foco y área
    /// (None en la direccional).
    pub range: Option<f32>,
}

/// Propiedades de un cuerpo físico visibles (y editables) desde Lua.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PhysicsState {
    /// ¿La gravedad le afecta?
    pub use_gravity: bool,
    /// Masa del cuerpo.
    pub mass: f32,
    /// ¿Otros cuerpos pueden empujarlo?
    pub pushable: bool,
}

/// Ejecuta el nivel superior de un script en un entorno aislado (stubs de la
/// API + defaults reservados de UI) y devuelve sus propiedades visuales.
/// Es lo que previsualiza el editor en modo edición sin arrancar el Play
/// (D131): `layer`/`presence` iniciales salen del componente UI de la entidad.
/// (D133) `anchor`/`dock`/`tab_stop`/`tab_index` también parten del componente.
pub fn preview_ui_visual(
    source: &str,
    layer: u32,
    presence: UiPresence,
    anchor: UiAnchor,
    dock: UiDock,
    tab_stop: bool,
    tab_index: i32,
) -> Result<UiVisual, ScriptError> {
    let lua = Lua::new();
    api::sandbox(&lua);
    let env = lua
        .create_table()
        .map_err(|error| ScriptError::Lua(error.to_string()))?;
    detect::install_stubs(&lua, &env).map_err(|error| ScriptError::Lua(error.to_string()))?;
    for (name, value) in
        api::ui_default_globals(&lua).map_err(|error| ScriptError::Lua(error.to_string()))?
    {
        env.set(name, value)
            .map_err(|error| ScriptError::Lua(error.to_string()))?;
    }
    env.set("layer", layer.max(1))
        .map_err(|error| ScriptError::Lua(error.to_string()))?;
    env.set("presence", presence.as_str())
        .map_err(|error| ScriptError::Lua(error.to_string()))?;
    // D133: base del componente para no clobberar valores de escena.
    let anchor_value = if let Some(name) = anchor.name() {
        mlua::Value::String(
            lua.create_string(name)
                .map_err(|error| ScriptError::Lua(error.to_string()))?,
        )
    } else {
        let table = lua
            .create_table()
            .map_err(|error| ScriptError::Lua(error.to_string()))?;
        table
            .set("x", anchor.x)
            .map_err(|error| ScriptError::Lua(error.to_string()))?;
        table
            .set("y", anchor.y)
            .map_err(|error| ScriptError::Lua(error.to_string()))?;
        mlua::Value::Table(table)
    };
    env.set("anchor", anchor_value)
        .map_err(|error| ScriptError::Lua(error.to_string()))?;
    env.set("dock", dock.as_str())
        .map_err(|error| ScriptError::Lua(error.to_string()))?;
    env.set("tab_stop", tab_stop)
        .map_err(|error| ScriptError::Lua(error.to_string()))?;
    env.set("tab_index", tab_index)
        .map_err(|error| ScriptError::Lua(error.to_string()))?;
    let _ = lua.set_hook(
        mlua::HookTriggers::new().every_nth_instruction(1_000_000),
        |_lua, _debug| {
            Err(mlua::Error::runtime(
                "límite de instrucciones excedido al previsualizar el script",
            ))
        },
    );
    let result = lua
        .load(source)
        .set_name("script")
        .set_environment(env.clone())
        .exec();
    lua.remove_hook();
    result.map_err(|error| ScriptError::Lua(error.to_string()))?;
    Ok(api::read_ui_visual(&env).unwrap_or_default())
}

/// Entrada de ventana congelada para un frame (nombres ya normalizados).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct InputSnapshot {
    /// Teclas mantenidas: "W", "0", "Space", "Shift", "Control", "Up"...
    pub keys_down: BTreeSet<String>,
    /// Teclas que se pulsaron en este frame (solo el primero).
    pub keys_just_pressed: BTreeSet<String>,
    /// Eje horizontal -1..=1 (A/D o flechas).
    pub horizontal: f32,
    /// Eje vertical -1..=1 (W/S o flechas).
    pub vertical: f32,
    /// Delta del ratón en puntos.
    pub mouse_delta: [f32; 2],
    /// Botones del ratón mantenidos: "Left", "Right", "Middle".
    pub mouse_buttons_down: BTreeSet<String>,
    /// Cursor en el espacio 2D de la UI (píxeles, origen arriba-izquierda),
    /// si está sobre la vista del juego.
    pub cursor: Option<[f32; 2]>,
    /// Botón izquierdo mantenido.
    pub left_down: bool,
    /// Flanco de pulsación del botón izquierdo.
    pub left_pressed: bool,
    /// Flanco de suelta del botón izquierdo.
    pub left_released: bool,
    /// Botón derecho mantenido y flancos (D137).
    pub right_down: bool,
    pub right_pressed: bool,
    pub right_released: bool,
    /// Botón del medio mantenido y flancos (D137).
    pub middle_down: bool,
    pub middle_pressed: bool,
    pub middle_released: bool,
    /// Estado consultable del cursor capturado (D135).
    pub cursor_locked: bool,
    /// Estado consultable de la visibilidad del cursor (D135).
    pub cursor_visible: bool,
}

/// Orden que un script pide al anfitrión que aplique al mundo o a la física.
#[derive(Debug, Clone, PartialEq)]
pub enum HostCommand {
    /// Cambiar el nombre de la entidad.
    SetName { entity: u64, name: String },
    /// Fijar la posición global.
    SetPosition { entity: u64, position: [f32; 3] },
    /// Fijar la posición mundial (se convierte al espacio local del padre).
    SetWorldPosition { entity: u64, position: [f32; 3] },
    /// Fijar la rotación global en grados Euler.
    SetRotation { entity: u64, rotation: [f32; 3] },
    /// Fijar la rotación mundial en grados Euler (se convierte al padre).
    SetWorldRotation { entity: u64, rotation: [f32; 3] },
    /// Fijar la escala local.
    SetScale { entity: u64, scale: [f32; 3] },
    /// Sumar un desplazamiento a la posición global.
    Translate { entity: u64, delta: [f32; 3] },
    /// Sumar una rotación global en grados Euler.
    Rotate { entity: u64, delta: [f32; 3] },
    /// El juego pide terminar: en el editor detiene el Modo Play, en el
    /// runtime exportado cierra la ventana y el proceso.
    Quit,
    /// Fijar el desplazamiento local del Collider.
    SetColliderOffset { entity: u64, offset: [f32; 3] },
    /// Fijar la escala propia del Collider.
    SetColliderScale { entity: u64, scale: [f32; 3] },
    /// Convertir el Collider en disparador (o dejarlo sólido).
    SetColliderTrigger { entity: u64, is_trigger: bool },
    /// Fijar el color lineal de la luz.
    SetLightColor { entity: u64, color: [f32; 3] },
    /// Fijar la intensidad de la luz.
    SetLightIntensity { entity: u64, intensity: f32 },
    /// Alcance de una luz de punto, foco o área.
    SetLightRange { entity: u64, range: f32 },
    /// Fijar la gravedad del cuerpo físico.
    SetPhysicsGravity { entity: u64, use_gravity: bool },
    /// Fijar la masa del cuerpo físico.
    SetPhysicsMass { entity: u64, mass: f32 },
    /// Fijar si el cuerpo físico es empujable.
    SetPhysicsPushable { entity: u64, pushable: bool },
    /// Fijar la velocidad lineal del cuerpo físico.
    SetVelocity { entity: u64, velocity: [f32; 3] },
    /// Aplicar un impulso al cuerpo físico.
    ApplyImpulse { entity: u64, impulse: [f32; 3] },
    /// Aplicar una fuerza al cuerpo físico.
    ApplyForce { entity: u64, force: [f32; 3] },
    /// Reproducir un sonido plano 2D (una vez o en bucle) en el canal
    /// `handle` (el id opaco que devuelve `audio.play`).
    AudioPlay {
        handle: u64,
        path: String,
        volume: f32,
        looping: bool,
    },
    /// Reproducir un sonido espacial 3D en una posición del mundo.
    AudioPlayAt {
        handle: u64,
        path: String,
        position: [f32; 3],
        volume: f32,
        /// Distancia máxima de atenuación (la del motor si no se indica).
        max_dist: Option<f32>,
        looping: bool,
    },
    /// Reproducir un sonido espacial 3D ligado a una entidad: sigue su
    /// posición en cada frame mientras se mueva.
    AudioPlayOn {
        handle: u64,
        path: String,
        entity: u64,
        volume: f32,
        max_dist: Option<f32>,
        looping: bool,
    },
    /// Detener un canal de audio por su handle.
    AudioStop { handle: u64 },
    /// Pausar un canal de audio por su handle (conserva su posición).
    AudioPause { handle: u64 },
    /// Reanudar un canal de audio pausado por su handle.
    AudioResume { handle: u64 },
    /// Ajustar el volumen (0..1) de un canal de audio.
    AudioSetVolume { handle: u64, volume: f32 },
    /// Detener todos los canales de audio en curso.
    AudioStopAll,
    /// Fijar la capa del componente UI (sincroniza `UI.layer`).
    SetUiLayer { entity: u64, layer: u32 },
    /// Fijar la presencia del componente UI.
    SetUiPresence { entity: u64, presence: UiPresence },
    /// Fijar el Transform2D completo (posición, tamaño y rotación).
    SetTransform2D {
        entity: u64,
        transform: Transform2DState,
    },
    /// Fijar solo el plano de dibujo del Transform2D.
    SetTransform2DPlane { entity: u64, plane: UiPlane },
    /// Fijar el mapeo de textura (wrap + UV).
    SetTextureMapping {
        entity: u64,
        wrap_mode: String,
        uv_tiling: [f32; 2],
        uv_offset: [f32; 2],
        uv_rotation: f32,
    },
    /// Fijar el ancla de layout UI (D133).
    SetUiAnchor { entity: u64, anchor: UiAnchor },
    /// Fijar el acoplamiento de layout UI (D133).
    SetUiDock { entity: u64, dock: UiDock },
    /// Fijar si la UI participa en navegación por Tab (D133).
    SetUiTabStop { entity: u64, tab_stop: bool },
    /// Fijar el orden de navegación por Tab (D133).
    SetUiTabIndex { entity: u64, tab_index: i32 },
    /// Fijar o quitar el foco de teclado (D133).
    SetUiFocus { entity: u64, focused: bool },
    /// Fijar si la UI recorta a sus hijos (D134).
    SetUiClipChildren { entity: u64, clip_children: bool },
    /// Capturar/liberar el cursor del sistema (D135).
    SetCursorLocked { locked: bool },
    /// Mostrar/ocultar el cursor del sistema (D135).
    SetCursorVisible { visible: bool },
}

/// Gravedad de un mensaje de `log`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    /// Informativo.
    Info,
    /// Aviso.
    Warn,
    /// Error (el editor lo muestra en la barra de estado).
    Error,
}

impl LogLevel {
    /// Nombre corto para la consola.
    pub fn as_str(self) -> &'static str {
        match self {
            LogLevel::Info => "INFO",
            LogLevel::Warn => "WARN",
            LogLevel::Error => "ERROR",
        }
    }
}

/// Mensaje emitido por `log.info/warn/error` de un script.
#[derive(Debug, Clone, PartialEq)]
pub struct LogMessage {
    /// Gravedad.
    pub level: LogLevel,
    /// Ruta del script que lo emitió.
    pub script: String,
    /// Entidad dueña de la instancia.
    pub entity: u64,
    /// Texto del mensaje.
    pub message: String,
}

/// Resultado de una llamada del ciclo de vida a una instancia.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CallReport {
    /// Órdenes pedidas por el script, en orden.
    pub commands: Vec<HostCommand>,
    /// Mensajes de `log`.
    pub logs: Vec<LogMessage>,
    /// Error de la llamada (mensaje legible con la ruta del script).
    pub error: Option<String>,
    /// La instancia quedó desactivada hasta parar el Modo Play.
    pub disabled: bool,
}

/// Aviso del ciclo de vida que se entrega a un script.
#[derive(Debug, Clone, PartialEq)]
pub enum ScriptEvent {
    /// Contacto sólido con otra entidad (su nombre).
    Collision { other: String },
    /// Solapamiento de un disparador con otra entidad (su nombre).
    Trigger { other: String },
    /// Un contacto sólido terminó: los colliders dejaron de tocarse.
    CollisionExit { other: String },
    /// Un solapamiento de disparador terminó.
    TriggerExit { other: String },
    /// Evento de ratón sobre la UI de la entidad.
    Ui(UiEvent),
}

/// Evento de ratón/foco de una UI (callbacks reservados en Lua, D128/D133).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiEvent {
    /// El cursor entró en el rectángulo.
    HoverEnter,
    /// El cursor salió del rectángulo.
    HoverExit,
    /// Clic izquierdo pulsado dentro.
    Pressed,
    /// Clic izquierdo soltado.
    Released,
    /// Pulsado y soltado dentro del mismo elemento.
    Click,
    /// La UI ganó el foco de teclado (D133).
    Focus,
    /// La UI perdió el foco de teclado (D133).
    Blur,
}

impl UiEvent {
    /// Nombre del callback en Lua.
    pub fn function(self) -> &'static str {
        match self {
            UiEvent::HoverEnter => "on_hover_enter",
            UiEvent::HoverExit => "on_hover_exit",
            UiEvent::Pressed => "on_pressed",
            UiEvent::Released => "on_released",
            UiEvent::Click => "on_click",
            UiEvent::Focus => "on_focus",
            UiEvent::Blur => "on_blur",
        }
    }
}

/// Lo que el anfitrión da para crear una instancia: ruta relativa,
/// código fuente y overrides de variables públicas.
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptSpec {
    /// Índice de entidad dueña (identidad del anfitrión).
    pub entity: u64,
    /// Ruta relativa del `.lua` (para logs y errores).
    pub path: String,
    /// Código fuente completo.
    pub source: String,
    /// Valores personalizados de variables públicas.
    pub vars: BTreeMap<String, ScriptValue>,
    /// ¿La entidad tiene UI? Solo entonces se inyectan las globales
    /// reservadas de UI (`visible`, `background_color`, `text`...).
    pub ui: bool,
}

/// Error de carga o de sintaxis de un script.
#[derive(Debug, Clone, PartialEq)]
pub enum ScriptError {
    /// Error de Lua (sintaxis, ejecución del nivel superior...).
    Lua(String),
}

impl fmt::Display for ScriptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ScriptError::Lua(message) => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for ScriptError {}

/// Caché de tablas vectoriales por entidad dentro de una llamada.
#[derive(Default)]
pub(crate) struct EntityProxyCache {
    pub position: Option<Table>,
    pub rotation: Option<Table>,
    pub scale: Option<Table>,
}

/// Estado compartido de una llamada: lo leen y escriben las funciones de la
/// API que se instalaron en la tabla de entorno del script.
pub(crate) struct CallState {
    /// Entidad dueña del componente Script.
    pub self_entity: u64,
    /// Entidades visibles en esta llamada, por id.
    pub entities_base: Rc<HashMap<u64, EntityState>>,
    pub entities_owned: Option<HashMap<u64, EntityState>>,
    /// Caché de tablas vectoriales por entidad.
    pub entity_proxies: HashMap<u64, EntityProxyCache>,
    /// Órdenes acumuladas.
    pub commands: Vec<HostCommand>,
    /// Mensajes acumulados.
    pub logs: Vec<LogMessage>,
    /// Ruta del script (para los mensajes).
    pub script: String,
    /// Delta de la llamada.
    pub delta: f32,
    /// Tiempo acumulado.
    pub elapsed: f64,
    /// Entrada congelada.
    pub input: Rc<InputSnapshot>,
    /// Sal de esta instancia de script: prefijo de sus handles de audio
    /// (dos instancias no reparten el mismo handle).
    pub audio_salt: u64,
    /// Contador de handles de audio repartidos por esta instancia.
    pub next_audio: u64,
}

impl Default for CallState {
    fn default() -> Self {
        Self {
            self_entity: 0,
            entities_base: Rc::new(HashMap::new()),
            entities_owned: None,
            entity_proxies: HashMap::new(),
            commands: Vec::new(),
            logs: Vec::new(),
            script: String::new(),
            delta: 0.0,
            elapsed: 0.0,
            input: Rc::new(InputSnapshot::default()),
            audio_salt: 0,
            next_audio: 0,
        }
    }
}

impl CallState {
    /// Estado de la entidad `id`, si está en la foto.
    pub fn entity(&self, id: u64) -> Option<&EntityState> {
        if let Some(owned) = &self.entities_owned {
            owned.get(&id)
        } else {
            self.entities_base.get(&id)
        }
    }

    /// Estado mutable de la entidad `id`: las escrituras de un script se
    /// reflejan al leer en la misma llamada.
    pub fn entity_mut(&mut self, id: u64) -> Option<&mut EntityState> {
        let owned = self
            .entities_owned
            .get_or_insert_with(|| (*self.entities_base).clone());
        owned.get_mut(&id)
    }

    /// Entidad por nombre (la primera en orden de id).
    pub fn entity_by_name(&self, name: &str) -> Option<u64> {
        let source = if let Some(owned) = &self.entities_owned {
            owned
        } else {
            &*self.entities_base
        };
        let mut entities: Vec<&EntityState> = source.values().collect();
        entities.sort_by_key(|entity| entity.id);
        entities
            .iter()
            .find(|entity| entity.name == name)
            .map(|entity| entity.id)
    }

    /// Acumula un mensaje de log del script.
    pub fn log(&mut self, level: LogLevel, message: String) {
        self.logs.push(LogMessage {
            level,
            script: self.script.clone(),
            entity: self.self_entity,
            message,
        });
    }

    /// Handle opaco y único de un canal de audio pedido desde este script:
    /// la sal de la instancia en la parte alta y un contador propio en la
    /// baja, así dos scripts distintos nunca chocan.
    pub fn next_audio_handle(&mut self) -> u64 {
        let handle = (self.audio_salt << 32) | self.next_audio;
        self.next_audio += 1;
        handle
    }
}

/// Estado de una instancia visible para las demás instancias del mismo Modo
/// Play: su entorno de Lua, su nivel de aislamiento y si está ocupada en una
/// llamada (un proxy nunca reentra en un script activo).
pub(crate) struct ScriptShared {
    /// Entidad dueña del componente Script.
    pub entity: u64,
    /// Ruta relativa del `.lua`.
    pub path: String,
    /// Máquina de Lua de la instancia (compartida con el anfitrión).
    pub lua: Rc<Lua>,
    /// Tabla de entorno con las globales del script.
    pub env: Table,
    /// Estado de la llamada en curso (también lo usan los proxies).
    pub state: Rc<RefCell<CallState>>,
    /// Nivel de aislamiento 0..=4 (lo fija `isolation(level)`): permisos de
    /// ENTRADA hacia este script.
    pub isolation: Cell<u8>,
    /// Nivel de alcance 0..=2 (lo fija `reach(level)`): permisos de SALIDA
    /// de este script hacia otros.
    pub reach: Cell<u8>,
    /// ¿Hay una llamada dentro de esta instancia ahora mismo?
    pub busy: Cell<bool>,
    /// ¿La instancia quedó desactivada por un error?
    pub failed: Cell<bool>,
}

impl ScriptShared {
    /// ¿El entorno define `name` como función?
    pub fn has_function(&self, name: &str) -> bool {
        matches!(self.env.get::<Value>(name), Ok(Value::Function(_)))
    }

    /// Nivel de aislamiento actual (0 por defecto).
    pub fn level(&self) -> u8 {
        self.isolation.get()
    }

    /// Nivel de alcance de salida actual (0 por defecto).
    pub fn reach_level(&self) -> u8 {
        self.reach.get()
    }
}

/// Un mensaje pendiente de repartir a un script concreto.
pub(crate) struct PendingMessage {
    /// Instancia que lo envió (su reach decide si se entrega).
    pub sender: Rc<ScriptShared>,
    /// Instancia destino.
    pub target: Rc<ScriptShared>,
    /// Nombre del mensaje.
    pub message: String,
    /// Dato opcional (número, texto o booleano).
    pub data: Option<ScriptValue>,
}

/// Estado compartido por todas las instancias de un [`ScriptManager`]:
/// el registro de scripts (para `get_script` y `send`) y la cola de
/// mensajes pendientes.
#[derive(Default)]
pub(crate) struct ScriptHost {
    /// Instancias registradas en orden de creación.
    pub scripts: RefCell<Vec<Rc<ScriptShared>>>,
    /// Mensajes encolados por `send`, entregados tras la llamada actual.
    pub messages: RefCell<VecDeque<PendingMessage>>,
}

/// Máximo de mensajes entregados en una tanda: dos scripts que se
/// responden en bucle no congelan el Play.
const MAX_MESSAGE_DELIVERIES: usize = 10_000;

/// Suelta la marca de «ocupado» al salir de la llamada, también con error.
pub(crate) struct BusyGuard<'a>(&'a Cell<bool>);

impl<'a> BusyGuard<'a> {
    pub(crate) fn acquire(busy: &'a Cell<bool>) -> Self {
        busy.set(true);
        Self(busy)
    }
}

impl Drop for BusyGuard<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

/// Instancia de un componente Script: su propia máquina de Lua, su tabla de
/// entorno aislada y su estado de error.
struct ScriptInstance {
    entity: u64,
    path: String,
    lua: Rc<Lua>,
    env: Table,
    state: Rc<RefCell<CallState>>,
    /// Estado visible desde los proxies y el reparto de mensajes.
    shared: Rc<ScriptShared>,
    /// Caché de funciones de ciclo de vida por nombre (RegistryKey).
    function_cache: HashMap<String, Option<mlua::RegistryKey>>,
    /// ¿El script pertenece a una entidad UI (D128)? Solo entonces
    /// `position`/`size`/`rotation` se sincronizan al Transform2D.
    ui: bool,
    /// Último `UiTransform` leído del entorno (para detectar cambios).
    last_ui_transform: UiTransform,
    /// Error que desactivó la instancia (hasta parar el Modo Play).
    failed: Option<String>,
    /// El error ya se entregó al anfitrión una vez.
    failure_reported: bool,
}

impl ScriptInstance {
    /// Carga el script en una máquina nueva: sintaxis, nivel superior y
    /// overrides de variables. Un error deja la instancia desactivada, sin
    /// romper a las demás. `salt` identifica a la instancia en los handles
    /// de audio que reparta.
    fn new(spec: ScriptSpec, salt: u64, host: Rc<ScriptHost>) -> Self {
        let lua = Rc::new(Lua::new());
        api::sandbox(&lua);
        let state = Rc::new(RefCell::new(CallState::default()));
        state.borrow_mut().audio_salt = salt;
        state.borrow_mut().script = spec.path.clone();
        state.borrow_mut().self_entity = spec.entity;
        let env = lua
            .create_table()
            .expect("Lua nueva sin memoria no puede crear una tabla");
        let shared = Rc::new(ScriptShared {
            entity: spec.entity,
            path: spec.path.clone(),
            lua: lua.clone(),
            env: env.clone(),
            state: state.clone(),
            isolation: Cell::new(0),
            reach: Cell::new(0),
            busy: Cell::new(false),
            failed: Cell::new(false),
        });
        let mut instance = Self {
            entity: spec.entity,
            path: spec.path.clone(),
            lua,
            env,
            state: state.clone(),
            shared,
            ui: spec.ui,
            last_ui_transform: UiTransform::default(),
            function_cache: HashMap::new(),
            failed: None,
            failure_reported: false,
        };
        if let Err(err) = api::install(
            &instance.lua,
            &instance.env,
            &state,
            &instance.shared,
            &host,
        ) {
            instance.fail(format!("{}: no se pudo preparar la API: {err}", spec.path));
            return instance;
        }
        if let Err(err) = instance
            .lua
            .load(&spec.source)
            .set_name(&spec.path)
            .set_environment(instance.env.clone())
            .exec()
        {
            instance.fail(format!("{}: {err}", spec.path));
            return instance;
        }
        // Erratas en nombres reservados de UI (D130): se revisa lo que el
        // script declaró, ANTES de inyectar los defaults (si no, todo
        // coincidiría). Un aviso claro evita que un `backround_color` quede
        // silenciosamente sin efecto.
        if spec.ui {
            let names: Vec<String> = instance
                .env
                .pairs::<String, Value>()
                .filter_map(|pair| pair.ok().map(|(name, _)| name))
                .filter(|name| !name.starts_with('_') && !RESERVED_GLOBALS.contains(&name.as_str()))
                .collect();
            for (name, reserved) in ui_name_warnings(&names) {
                gn_log::warn!(
                    "script {}: «{name}» se parece a «{reserved}»; ¿errata de una propiedad reservada de UI?",
                    spec.path
                );
            }
        }
        // Entidad con UI: globales reservadas con sus valores por defecto si
        // el script no las definió. Son la fuente de `UiVisual` y el
        // Inspector las lista como variables públicas.
        if spec.ui
            && let Ok(defaults) = api::ui_default_globals(&instance.lua)
        {
            for (name, value) in defaults {
                let missing = matches!(instance.env.get::<Value>(name), Ok(Value::Nil) | Err(_));
                if missing {
                    let _ = instance.env.set(name, value);
                }
            }
        }
        // Overrides del Inspector después de ejecutar el nivel superior:
        // el script ya definió sus valores por defecto y este es el último.
        for (name, value) in &spec.vars {
            let lua_value = match api::value_to_lua(&instance.lua, value) {
                Ok(lua_value) => lua_value,
                Err(err) => {
                    instance.fail(format!("{}: no se pudo convertir {name}: {err}", spec.path));
                    return instance;
                }
            };
            if let Err(err) = instance.env.set(name.as_str(), lua_value) {
                instance.fail(format!("{}: no se pudo aplicar {name}: {err}", spec.path));
                return instance;
            }
        }
        instance
    }

    /// Marca la instancia como desactivada con un mensaje legible.
    fn fail(&mut self, message: String) {
        self.failed = Some(message);
        self.shared.failed.set(true);
    }

    /// El script ya está desactivado por un error.
    fn is_failed(&self) -> bool {
        self.failed.is_some()
    }

    /// Prepara el estado de una llamada con la foto del anfitrión.
    fn begin_call(
        &self,
        context: &FrameContext,
        shared_entities: Rc<HashMap<u64, EntityState>>,
        shared_input: Rc<InputSnapshot>,
    ) {
        let mut state = self.state.borrow_mut();
        state.entities_base = shared_entities;
        state.entities_owned = None;
        state.entity_proxies.clear();
        state.commands.clear();
        state.logs.clear();
        state.delta = context.delta;
        state.elapsed = context.elapsed;
        state.input = shared_input;
    }

    /// Recoge las órdenes y mensajes de la llamada.
    fn end_call(&self) -> CallReport {
        let mut state = self.state.borrow_mut();
        CallReport {
            commands: std::mem::take(&mut state.commands),
            logs: std::mem::take(&mut state.logs),
            error: None,
            disabled: false,
        }
    }

    /// Sincroniza el transform declarativo (`position`/`size`/`rotation`)
    /// del nivel superior del script con el `Transform2D` de la foto:
    /// si un campo cambió a un valor `Some` distinto del último, se
    /// mezcla sobre el transform actual y se pide al anfitrión que lo
    /// escriba en el mundo (`HostCommand::SetTransform2D`). Si el campo
    /// pasa a `None`, solo se actualiza el último valor, sin orden.
    fn sync_ui_transform(&mut self) {
        if !self.ui {
            return;
        }
        let current = api::read_ui_transform(&self.env);
        let changes = current.changes_from(&self.last_ui_transform);
        if !changes.is_empty() {
            let mut state = self.state.borrow_mut();
            let base = state
                .entity(self.entity)
                .and_then(|entry| entry.transform2d)
                .unwrap_or_default();
            let transform = changes.merged(base);
            if let Some(entry) = state.entity_mut(self.entity) {
                entry.transform2d = Some(transform);
            }
            state.commands.push(HostCommand::SetTransform2D {
                entity: self.entity,
                transform,
            });
        }
        self.last_ui_transform = current;
    }

    /// Llama `function` (si el script la define) con `args` y recoge lo que
    /// pidió. Un error la desactiva y solo afecta a esta instancia.
    fn call(
        &mut self,
        function: &str,
        context: &FrameContext,
        args: LuaArgs<'_>,
        shared_entities: Rc<HashMap<u64, EntityState>>,
        shared_input: Rc<InputSnapshot>,
    ) -> CallReport {
        if let Some(reason) = &self.failed {
            if self.failure_reported {
                return CallReport::default();
            }
            self.failure_reported = true;
            return CallReport {
                error: Some(reason.clone()),
                disabled: true,
                ..CallReport::default()
            };
        }
        self.cache_function(function);
        self.begin_call(context, shared_entities, shared_input);
        // Un proxy de otro script no puede reentrar aquí mientras corre.
        let result = {
            let _busy = BusyGuard::acquire(&self.shared.busy);
            self.invoke(function, args)
        };
        match result {
            Ok(()) => {
                // Sincroniza los globales position/size/rotation con el
                // Transform2D de la foto (D132) antes de recoger las órdenes.
                self.sync_ui_transform();
                self.end_call()
            }
            Err(err) => {
                let message = format!("{}: {err}", self.path);
                self.fail(message.clone());
                self.failure_reported = true;
                CallReport {
                    error: Some(message),
                    disabled: true,
                    ..CallReport::default()
                }
            }
        }
    }

    /// Asegura que la función de ciclo de vida está cacheada en el registro.
    fn cache_function(&mut self, function: &str) {
        if !self.function_cache.contains_key(function) {
            let func: Option<mlua::Function> = self.env.get(function).ok();
            let key = func.and_then(|f| self.lua.create_registry_value(f).ok());
            self.function_cache.insert(function.to_string(), key);
        }
    }

    fn invoke(&self, function: &str, args: LuaArgs<'_>) -> mlua::Result<()> {
        let func: Option<mlua::Function> = self
            .function_cache
            .get(function)
            .and_then(|key| key.as_ref())
            .and_then(|key| self.lua.registry_value::<mlua::Function>(key).ok());
        let Some(function) = func else {
            return Ok(());
        };
        // El tope es una red de seguridad: si el hook no se pudiera
        // instalar, el script sigue funcionando sin límite.
        let _ = self.lua.set_hook(
            mlua::HookTriggers::new().every_nth_instruction(CALL_INSTRUCTION_LIMIT),
            |_lua, _debug| {
                Err(mlua::Error::runtime(
                    "límite de instrucciones excedido (¿bucle infinito?)",
                ))
            },
        );
        let result = match args {
            LuaArgs::None => function.call(()),
            LuaArgs::Delta(delta) => function.call(delta),
            LuaArgs::Name(name) => function.call(name),
            LuaArgs::Message(name, data) => {
                let data = match data {
                    Some(value) => api::value_to_lua(&self.lua, value)?,
                    None => Value::Nil,
                };
                function.call((name, data))
            }
        };
        self.lua.remove_hook();
        result
    }
}

/// Argumentos de una llamada del ciclo de vida.
#[derive(Debug, Clone, Copy)]
enum LuaArgs<'a> {
    /// Sin argumentos (`start`).
    None,
    /// Delta en segundos (`update`/`fixed_update`).
    Delta(f32),
    /// Nombre de la otra entidad (`on_collision`/`on_trigger` y sus salidas).
    Name(&'a str),
    /// Mensaje y dato opcional (`on_message`).
    Message(&'a str, Option<&'a ScriptValue>),
}

/// Las máquinas de Lua del Modo Play: una instancia por componente Script.
/// Se crea al arrancar el Play y se destruye entera al pararlo.
pub struct ScriptManager {
    instances: Vec<ScriptInstance>,
    /// Siguiente sal de instancia (handles de audio únicos).
    next_instance: u64,
    /// Registro compartido y cola de mensajes entre instancias.
    host: Rc<ScriptHost>,
}

impl Default for ScriptManager {
    fn default() -> Self {
        Self::new()
    }
}

impl ScriptManager {
    /// Gestor vacío (editor en modo edición).
    pub fn new() -> Self {
        Self {
            instances: Vec::new(),
            next_instance: 0,
            host: Rc::new(ScriptHost::default()),
        }
    }

    /// Añade una instancia cargando su script. Los errores de sintaxis no
    /// descartan la instancia: quedan dentro, desactivada, y se informan en
    /// la primera llamada.
    pub fn add(&mut self, spec: ScriptSpec) {
        let salt = self.next_instance;
        self.next_instance += 1;
        let instance = ScriptInstance::new(spec, salt, self.host.clone());
        // Registrada ya para los mensajes y proxies de las siguientes.
        self.host.scripts.borrow_mut().push(instance.shared.clone());
        self.instances.push(instance);
    }

    /// ¿No hay ninguna instancia?
    pub fn is_empty(&self) -> bool {
        self.instances.is_empty()
    }

    /// Número de instancias (incluidas las desactivadas por error).
    pub fn len(&self) -> usize {
        self.instances.len()
    }

    /// Rutas de los scripts con error, para el estado del editor.
    pub fn failed_scripts(&self) -> Vec<String> {
        self.instances
            .iter()
            .filter(|instance| instance.is_failed())
            .map(|instance| instance.path.clone())
            .collect()
    }

    /// Llama `start()` una vez en cada instancia.
    pub fn start(&mut self, context: &FrameContext) -> Vec<CallReport> {
        self.call_all("start", context)
    }

    /// Llama `update(dt)` en cada instancia.
    pub fn update(&mut self, context: &FrameContext) -> Vec<CallReport> {
        self.call_all("update", context)
    }

    /// Llama `fixed_update(dt)` en cada instancia.
    pub fn fixed_update(&mut self, context: &FrameContext) -> Vec<CallReport> {
        self.call_all("fixed_update", context)
    }

    /// Entrega un evento (`on_collision`/`on_trigger` y sus salidas) a las
    /// instancias de una entidad concreta.
    pub fn event(
        &mut self,
        entity: u64,
        event: &ScriptEvent,
        context: &FrameContext,
    ) -> Vec<CallReport> {
        let (function, args) = match event {
            ScriptEvent::Collision { other } => ("on_collision", LuaArgs::Name(other)),
            ScriptEvent::Trigger { other } => ("on_trigger", LuaArgs::Name(other)),
            ScriptEvent::CollisionExit { other } => ("on_collision_exit", LuaArgs::Name(other)),
            ScriptEvent::TriggerExit { other } => ("on_trigger_exit", LuaArgs::Name(other)),
            ScriptEvent::Ui(event) => (event.function(), LuaArgs::None),
        };
        let shared_entities: Rc<HashMap<u64, EntityState>> = Rc::new(
            context
                .entities
                .iter()
                .cloned()
                .map(|entity| (entity.id, entity))
                .collect(),
        );
        let shared_input: Rc<InputSnapshot> = Rc::new(context.input.clone());
        let mut reports = Vec::new();
        for index in 0..self.instances.len() {
            if self.instances[index].entity != entity {
                continue;
            }
            let report = self.instances[index].call(
                function,
                context,
                args,
                shared_entities.clone(),
                shared_input.clone(),
            );
            reports.push(report);
            reports.extend(self.deliver_messages(context));
        }
        reports
    }

    fn call_all(&mut self, function: &str, context: &FrameContext) -> Vec<CallReport> {
        let mut reports = Vec::new();
        let shared_entities: Rc<HashMap<u64, EntityState>> = Rc::new(
            context
                .entities
                .iter()
                .cloned()
                .map(|entity| (entity.id, entity))
                .collect(),
        );
        let shared_input: Rc<InputSnapshot> = Rc::new(context.input.clone());
        for index in 0..self.instances.len() {
            let args = if function == "start" {
                LuaArgs::None
            } else {
                LuaArgs::Delta(context.delta)
            };
            let report = self.instances[index].call(
                function,
                context,
                args,
                shared_entities.clone(),
                shared_input.clone(),
            );
            reports.push(report);
            // Los mensajes de esta llamada se reparten en el acto: el
            // destino los recibe en el mismo paso, en orden de envío.
            reports.extend(self.deliver_messages(context));
        }
        reports
    }

    /// Reparte los mensajes encolados por `send` a sus destinos (isolation
    /// >= 2 y `on_message` definido). Los que envían los propios
    /// `on_message` se entregan en el mismo bucle, con un tope.
    fn deliver_messages(&mut self, context: &FrameContext) -> Vec<CallReport> {
        if self.host.messages.borrow().is_empty() {
            return Vec::new();
        }
        let mut reports = Vec::new();
        let mut delivered = 0usize;
        loop {
            let Some(message) = self.host.messages.borrow_mut().pop_front() else {
                break;
            };
            if delivered >= MAX_MESSAGE_DELIVERIES {
                self.host.messages.borrow_mut().clear();
                reports.push(CallReport {
                    logs: vec![LogMessage {
                        level: LogLevel::Warn,
                        script: "scripting".into(),
                        entity: 0,
                        message: "demasiados mensajes en un paso: cola descartada (¿dos scripts se responden en bucle?)".into(),
                    }],
                    ..CallReport::default()
                });
                break;
            }
            delivered += 1;
            let Some(index) = self
                .instances
                .iter()
                .position(|instance| Rc::ptr_eq(&instance.shared, &message.target))
            else {
                continue;
            };
            let instance = &mut self.instances[index];
            // reach(0) no interactúa; reach(2) ignora el isolation del
            // destino; reach(1) exige isolation >= 2 para mensajes.
            let reach = message.sender.reach_level();
            if instance.is_failed()
                || reach == 0
                || (reach < MAX_REACH && instance.shared.level() < 2)
                || !instance.shared.has_function("on_message")
            {
                continue;
            }
            let shared_entities: Rc<HashMap<u64, EntityState>> = Rc::new(
                context
                    .entities
                    .iter()
                    .cloned()
                    .map(|entity| (entity.id, entity))
                    .collect(),
            );
            let shared_input: Rc<InputSnapshot> = Rc::new(context.input.clone());
            reports.push(instance.call(
                "on_message",
                context,
                LuaArgs::Message(&message.message, message.data.as_ref()),
                shared_entities,
                shared_input,
            ));
        }
        reports
    }

    /// Propiedades visuales declaradas por cada instancia de entidad UI, en
    /// orden de creación. Las globales reservadas del script son la fuente;
    /// si una entidad tiene varios scripts UI, el host decide la fusión
    /// (se documenta que la última instancia gana).
    pub fn ui_visuals(&self) -> Vec<(u64, UiVisual)> {
        self.instances
            .iter()
            .filter(|instance| !instance.is_failed())
            .filter_map(|instance| {
                api::read_ui_visual(&instance.env).map(|visual| (instance.entity, visual))
            })
            .collect()
    }

    /// Sincroniza el foco de UI en la foto de estado visible para los
    /// scripts (D133). Solo la entidad indicada queda enfocada.
    pub fn sync_ui_focus(&mut self, focused_entity: Option<u64>) {
        for instance in &self.instances {
            if let Ok(mut state) = instance.state.try_borrow_mut() {
                let ids: Vec<u64> = state.entities_base.keys().copied().collect();
                for id in ids {
                    if let Some(entry) = state.entity_mut(id) {
                        if let Some(ui) = &mut entry.ui {
                            ui.focused = focused_entity == Some(id);
                        }
                    }
                }
            }
            if !instance.ui || instance.is_failed() {
                continue;
            }
            let focused = focused_entity == Some(instance.entity);
            let _ = instance.env.set("focused", focused);
        }
    }

    /// Destruye todas las instancias y sus máquinas de Lua (parar el Play).
    pub fn clear(&mut self) {
        self.instances.clear();
        self.host.scripts.borrow_mut().clear();
        self.host.messages.borrow_mut().clear();
    }
}

impl fmt::Debug for ScriptManager {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScriptManager")
            .field("instances", &self.instances.len())
            .finish()
    }
}

impl Drop for ScriptManager {
    fn drop(&mut self) {
        // Las máquinas de Lua y el registro compartido se referencian entre
        // sí (entorno -> proxy -> registro -> instancia -> Lua): vaciarlo
        // rompe el ciclo al destruir el gestor, con o sin clear() previo.
        self.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(entity: u64, source: &str) -> ScriptSpec {
        ScriptSpec {
            entity,
            path: format!("assets/scripts/script_{entity}.lua"),
            source: source.to_string(),
            vars: BTreeMap::new(),
            ui: false,
        }
    }

    fn context() -> FrameContext {
        FrameContext {
            delta: 0.5,
            elapsed: 2.0,
            input: InputSnapshot {
                keys_down: BTreeSet::from(["W".to_string()]),
                keys_just_pressed: BTreeSet::from(["Space".to_string()]),
                horizontal: 0.5,
                vertical: 1.0,
                mouse_delta: [3.0, -4.0],
                mouse_buttons_down: BTreeSet::from(["Left".to_string()]),
                cursor: Some([10.0, 20.0]),
                left_down: true,
                left_pressed: false,
                left_released: false,
                right_down: false,
                right_pressed: false,
                right_released: false,
                middle_down: false,
                middle_pressed: false,
                middle_released: false,
                cursor_locked: false,
                cursor_visible: true,
            },
            entities: vec![
                EntityState {
                    id: 1,
                    name: "Jugador".into(),
                    position: [1.0, 2.0, 3.0],
                    rotation: [0.0, 90.0, 0.0],
                    scale: [1.0, 1.0, 1.0],
                    world_position: [1.0, 2.0, 3.0],
                    world_rotation: [0.0, 90.0, 0.0],
                    world_scale: [1.0, 1.0, 1.0],
                    forward: [-1.0, 0.0, 0.0],
                    right: [0.0, 0.0, -1.0],
                    up: [0.0, 1.0, 0.0],
                    velocity: Some([0.5, 0.0, -0.5]),
                    collider: Some(crate::ColliderState {
                        offset: [0.0; 3],
                        scale: [1.0; 3],
                        is_trigger: false,
                    }),
                    light: Some(crate::LightState {
                        color: [1.0; 3],
                        intensity: 1.0,
                        range: None,
                    }),
                    physics: Some(crate::PhysicsState {
                        use_gravity: true,
                        mass: 1.0,
                        pushable: false,
                    }),
                    ui: Some(crate::UiState {
                        presence: crate::UiPresence::Diegetic,
                        layer: 2,
                        visible: true,
                        enabled: true,
                        ..Default::default()
                    }),
                    transform2d: Some(crate::Transform2DState {
                        position: [10.0, 20.0],
                        position_z: 0.0,
                        size: [100.0, 40.0],
                        rotation: 15.0,
                        rotation_3d: [0.0; 3],
                        plane: crate::UiPlane::Xy,
                    }),
                    texture: Some(crate::TextureMappingState {
                        wrap_mode: "repeat".into(),
                        uv_tiling: [1.0, 1.0],
                        uv_offset: [0.0, 0.0],
                        uv_rotation: 0.0,
                    }),
                },
                EntityState {
                    id: 2,
                    name: "Enemigo".into(),
                    position: [-1.0, 0.0, 0.0],
                    rotation: [0.0, 0.0, 0.0],
                    scale: [2.0, 2.0, 2.0],
                    velocity: None,
                    ..Default::default()
                },
            ],
        }
    }

    fn messages(report: &CallReport) -> Vec<String> {
        report.logs.iter().map(|log| log.message.clone()).collect()
    }

    fn all_messages(reports: &[CallReport]) -> Vec<String> {
        reports
            .iter()
            .flat_map(|report| report.logs.iter().map(|log| log.message.clone()))
            .collect()
    }

    /// Script destino con un nivel de aislamiento dado, una variable, una
    /// función y `on_message`.
    fn isolated_script(level: u8) -> String {
        format!(
            r#"
            isolation({level})
            valor = 10
            function saludar(x) return x + 1 end
            function on_message(msg, data)
                log.info("msg:" .. msg .. ":" .. tostring(data))
            end
            "#
        )
    }

    /// Script que intenta todas las operaciones externas sobre el segundo
    /// script de la entidad «Enemigo» y registra el resultado de cada una.
    /// reach(1) para que la matriz pruebe el nivel de isolation del DESTINO.
    const INVADER_SCRIPT: &str = r#"
        reach(1)
        function update(dt)
            local other = world.find("Enemigo")
            local scr = other:get_script("script_2.lua")
            log.info("read=" .. tostring(scr.valor))
            scr.valor = 99
            log.info("after=" .. tostring(scr.valor))
            local f = scr.saludar
            log.info("call=" .. tostring(f and f(1)))
            if scr.saludar then
                log.info("colon=" .. tostring(scr:saludar(1)))
            end
            other:send("hola", 5)
        end
    "#;

    fn has_prefix(messages: &[String], prefix: &str) -> bool {
        messages.iter().any(|message| message.starts_with(prefix))
    }

    #[test]
    fn isolation_levels_gate_reading_writing_calling_and_messages() {
        // (nivel, ¿lee?, ¿escribe?, ¿llama?, ¿recibe el mensaje?)
        let cases = [
            (0, false, false, false, false),
            (1, true, false, false, false),
            (2, true, false, false, true),
            (3, true, false, true, true),
            (4, true, true, true, true),
        ];
        for (level, reads, writes, calls, messages_ok) in cases {
            let mut manager = ScriptManager::new();
            manager.add(spec(1, INVADER_SCRIPT));
            manager.add(spec(2, &isolated_script(level)));
            let reports = manager.update(&context());
            let log = all_messages(&reports);

            assert_eq!(
                has_prefix(&log, "read=10"),
                reads,
                "nivel {level}: lectura ({log:?})"
            );
            if !reads {
                assert!(
                    has_prefix(&log, "read=nil"),
                    "nivel {level}: sin lectura el proxy devuelve nil ({log:?})"
                );
            }
            assert_eq!(
                has_prefix(&log, "after=99"),
                writes,
                "nivel {level}: escritura ({log:?})"
            );
            if reads && !writes {
                assert!(
                    has_prefix(&log, "after=10"),
                    "nivel {level}: la escritura bloqueada no cambia nada"
                );
            }
            assert_eq!(
                has_prefix(&log, "call=2"),
                calls,
                "nivel {level}: llamada a función ({log:?})"
            );
            assert_eq!(
                has_prefix(&log, "colon=2"),
                calls,
                "nivel {level}: llamada con dos puntos ({log:?})"
            );
            assert_eq!(
                has_prefix(&log, "msg:hola:5"),
                messages_ok,
                "nivel {level}: mensaje ({log:?})"
            );
            // Toda operación bloqueada deja un aviso de aislamiento.
            if !(reads && writes && calls && messages_ok) {
                assert!(
                    log.iter().any(|message| message.contains("aislamiento")),
                    "nivel {level}: falta el aviso ({log:?})"
                );
            }
        }
    }

    /// Destino con isolation y valor/función/on_message para los tests de reach.
    fn reach_target(isolation: u8, extra: &str) -> String {
        format!(
            r#"
            isolation({isolation})
            valor = 10
            function saludar(x) return x + 1 end
            function on_message(msg) log.info("msg:" .. msg) end
            {extra}
            "#
        )
    }

    /// Llamante con isolation/reach que intenta todas las operaciones sobre
    /// el script de la entidad «Enemigo».
    fn reach_caller(isolation: u8, reach: u8) -> String {
        format!(
            r#"
            isolation({isolation})
            reach({reach})
            function update(dt)
                local other = world.find("Enemigo")
                local scr = other:get_script("script_2.lua")
                log.info("handle=" .. tostring(scr ~= nil))
                if scr then
                    log.info("read=" .. tostring(scr.valor))
                    if scr.saludar then
                        log.info("call=" .. tostring(scr:saludar(1)))
                    end
                    scr.valor = 99
                    log.info("after=" .. tostring(scr.valor))
                end
                other:send("hola")
            end
            "#
        )
    }

    #[test]
    fn reach_zero_blocks_even_a_target_with_maximum_isolation() {
        let mut manager = ScriptManager::new();
        manager.add(spec(1, &reach_caller(4, 0)));
        manager.add(spec(2, &reach_target(4, "")));
        let log = all_messages(&manager.update(&context()));
        assert!(
            log.iter()
                .any(|message| message.contains("este script está en reach(0)")),
            "aviso específico de reach(0): {log:?}"
        );
        assert!(has_prefix(&log, "handle=false"), "{log:?}");
        assert!(!has_prefix(&log, "read=10"), "{log:?}");
        assert!(!has_prefix(&log, "call=2"), "{log:?}");
        assert!(!has_prefix(&log, "after=99"), "{log:?}");
        assert!(!has_prefix(&log, "msg:hola"), "{log:?}");
    }

    #[test]
    fn reach_one_respects_the_target_isolation() {
        // isolation(0) en el llamante no le impide salir: manda su reach(1).
        let target_update = r#"
            function update(dt)
                local other = world.find("Jugador"):get_script("script_1.lua")
                log.info("target_handle=" .. tostring(other ~= nil))
            end
        "#;
        let mut manager = ScriptManager::new();
        manager.add(spec(1, &reach_caller(0, 1)));
        manager.add(spec(2, &reach_target(3, target_update)));
        let log = all_messages(&manager.update(&context()));
        assert!(has_prefix(&log, "handle=true"), "{log:?}");
        assert!(has_prefix(&log, "read=10"), "{log:?}");
        assert!(has_prefix(&log, "call=2"), "{log:?}");
        assert!(has_prefix(&log, "msg:hola"), "{log:?}");
        // isolation(3) del destino no deja escribir (hace falta 4).
        assert!(!has_prefix(&log, "after=99"), "{log:?}");
        // Y el destino (reach 0) no puede tocar al llamante.
        assert!(has_prefix(&log, "target_handle=false"), "{log:?}");

        // Destino isolation(0): reach(1) no puede nada sobre él.
        let mut manager = ScriptManager::new();
        manager.add(spec(1, &reach_caller(4, 1)));
        manager.add(spec(2, &reach_target(0, "")));
        let log = all_messages(&manager.update(&context()));
        assert!(has_prefix(&log, "handle=true"), "{log:?}");
        assert!(!has_prefix(&log, "read=10"), "{log:?}");
        assert!(!has_prefix(&log, "call=2"), "{log:?}");
        assert!(!has_prefix(&log, "msg:hola"), "{log:?}");
    }

    #[test]
    fn reach_two_overrides_the_target_isolation() {
        // Destino isolation(0): reach(2) lee, invoca, escribe y mensajea.
        let mut manager = ScriptManager::new();
        manager.add(spec(1, &reach_caller(0, 2)));
        manager.add(spec(2, &reach_target(0, "")));
        let log = all_messages(&manager.update(&context()));
        assert!(has_prefix(&log, "handle=true"), "{log:?}");
        assert!(has_prefix(&log, "read=10"), "{log:?}");
        assert!(has_prefix(&log, "call=2"), "{log:?}");
        assert!(has_prefix(&log, "after=99"), "{log:?}");
        assert!(has_prefix(&log, "msg:hola"), "{log:?}");
    }

    #[test]
    fn get_script_accepts_the_basename_or_the_full_path_and_nil_when_missing() {
        let source = r#"
            reach(1)
            function update(dt)
                local other = world.find("Enemigo")
                log.info(tostring(other:get_script("script_2.lua") ~= nil))
                log.info(tostring(other:get_script("assets/scripts/script_2.lua") ~= nil))
                log.info(tostring(other:get_script("no_existe.lua")))
            end
        "#;
        let mut manager = ScriptManager::new();
        manager.add(spec(1, source));
        manager.add(spec(2, "isolation(1)\nvalor = 1"));
        let reports = manager.update(&context());
        assert_eq!(messages(&reports[0]), ["true", "true", "nil"]);
    }

    #[test]
    fn a_script_only_receives_messages_from_entities_that_send_them() {
        let receiver = r#"
            isolation(2)
            function on_message(msg, data)
                log.info("recibido:" .. msg .. ":" .. tostring(data))
            end
        "#;
        // 1 envía a su propia entidad y a la 2; 2 no envía nada.
        let sender = r#"
            reach(1)
            function update(dt)
                entity:send("propio")
                world.find("Enemigo"):send("ajeno", true)
            end
        "#;
        let mut manager = ScriptManager::new();
        manager.add(spec(1, sender));
        // Dos receptores: uno en la propia entidad del emisor y otro en la 2.
        manager.add(spec(1, receiver));
        manager.add(spec(2, receiver));
        let reports = manager.update(&context());
        let log = all_messages(&reports);
        assert!(has_prefix(&log, "recibido:propio"), "{log:?}");
        assert!(has_prefix(&log, "recibido:ajeno:true"), "{log:?}");
    }

    #[test]
    fn two_instances_of_the_same_script_do_not_share_variables() {
        let source = r#"
            contador = 0
            function start()
                contador = contador + 1
                log.info(contador)
            end
            function update(dt)
                contador = contador + 1
                log.info(contador)
            end
        "#;
        let mut manager = ScriptManager::new();
        manager.add(spec(1, source));
        manager.add(spec(2, source));
        let start = manager.start(&context());
        assert_eq!(messages(&start[0]), ["1"]);
        assert_eq!(
            messages(&start[1]),
            ["1"],
            "cada instancia su propio entorno"
        );
        let update = manager.update(&context());
        assert_eq!(messages(&update[0]), ["2"]);
        assert_eq!(messages(&update[1]), ["2"]);
    }

    #[test]
    fn commands_are_queued_from_the_entity_api() {
        let source = r#"
            function update(dt)
                entity:translate(1, 2, 3)
                entity.position = { x = 10 }
                entity.name = "Nuevo"
                physics.set_velocity(0, 1, 0)
            end
        "#;
        let mut manager = ScriptManager::new();
        manager.add(spec(1, source));
        let reports = manager.update(&context());
        assert_eq!(
            reports[0].commands,
            vec![
                HostCommand::Translate {
                    entity: 1,
                    delta: [1.0, 2.0, 3.0]
                },
                HostCommand::SetPosition {
                    entity: 1,
                    position: [10.0, 4.0, 6.0]
                },
                HostCommand::SetName {
                    entity: 1,
                    name: "Nuevo".into()
                },
                HostCommand::SetVelocity {
                    entity: 1,
                    velocity: [0.0, 1.0, 0.0]
                },
            ]
        );
    }

    /// Asignar un eje individual (`entity.position.x`, `entity.rotation.y`)
    /// lee el vector actual de la foto, lo completa con los otros ejes y
    /// apila la orden del vector completo, por lo que la transformada se
    /// actualiza realmente (no solo el eje tocado).
    #[test]
    fn set_por_eje_actualiza_vector_completo_y_apila_orden() {
        let source = r#"
            function update(dt)
                entity.position.x = 5
                entity.rotation.y = 45
            end
        "#;
        let mut manager = ScriptManager::new();
        manager.add(spec(1, source));
        let reports = manager.update(&context());
        assert_eq!(
            reports[0].commands,
            vec![
                HostCommand::SetPosition {
                    entity: 1,
                    position: [5.0, 2.0, 3.0],
                },
                HostCommand::SetRotation {
                    entity: 1,
                    rotation: [0.0, 45.0, 0.0],
                },
            ],
            "asignar un eje lee el vector actual de la foto, lo completa y apila la orden"
        );
    }

    /// Entidad hija colgada de un padre desplazado y rotado 90° en Y (con su
    /// escala 2): posición mundial (5, 1, -2), rotación mundial (0, 90, 0),
    /// `forward` -X, `right` -Z y `up` +Y. Lua lee estos campos mundiales y
    /// al escribirlos emite SetWorldPosition/SetWorldRotation; `world_scale`
    /// y los vectores de dirección son de solo lectura.
    #[test]
    fn world_properties_and_direction_vectors_on_rotated_translated_child() {
        let source = r#"
            function update(dt)
                log.info(string.format("%.2f,%.2f,%.2f",
                    entity.world_position.x, entity.world_position.y, entity.world_position.z))
                log.info(string.format("%.2f,%.2f,%.2f",
                    entity.world_rotation.x, entity.world_rotation.y, entity.world_rotation.z))
                log.info(string.format("%.2f,%.2f,%.2f",
                    entity.world_scale.x, entity.world_scale.y, entity.world_scale.z))
                log.info(string.format("%.2f,%.2f,%.2f",
                    entity.forward.x, entity.forward.y, entity.forward.z))
                log.info(string.format("%.2f,%.2f,%.2f",
                    entity.right.x, entity.right.y, entity.right.z))
                log.info(string.format("%.2f,%.2f,%.2f",
                    entity.up.x, entity.up.y, entity.up.z))
                entity.world_position.x = 7
                entity.world_rotation.y = 30
                entity.world_position = { y = 4 }
                entity.world_rotation = { z = 45 }
                local ok_scale = pcall(function() entity.world_scale.x = 9 end)
                local ok_forward = pcall(function() entity.forward.x = 9 end)
                local ok_right = pcall(function() entity.right = { x = 1 } end)
                log.info(tostring(ok_scale) .. "," .. tostring(ok_forward) .. "," .. tostring(ok_right))
            end
        "#;
        let mut manager = ScriptManager::new();
        manager.add(spec(10, source));
        let mut ctx = context();
        ctx.entities = vec![EntityState {
            id: 10,
            name: "Hija".into(),
            position: [5.0, 1.0, -2.0],
            rotation: [0.0, 90.0, 0.0],
            scale: [1.0, 1.0, 1.0],
            world_position: [5.0, 1.0, -2.0],
            world_rotation: [0.0, 90.0, 0.0],
            world_scale: [2.0, 2.0, 2.0],
            forward: [-1.0, 0.0, 0.0],
            right: [0.0, 0.0, -1.0],
            up: [0.0, 1.0, 0.0],
            ..Default::default()
        }];
        let reports = manager.update(&ctx);
        assert!(
            reports.iter().all(|report| report.error.is_none()),
            "{reports:?}"
        );
        assert_eq!(
            messages(&reports[0]),
            vec![
                "5.00,1.00,-2.00",
                "0.00,90.00,0.00",
                "2.00,2.00,2.00",
                "-1.00,0.00,0.00",
                "0.00,0.00,-1.00",
                "0.00,1.00,0.00",
                "false,false,false",
            ]
        );
        assert_eq!(
            reports[0].commands,
            vec![
                HostCommand::SetWorldPosition {
                    entity: 10,
                    position: [7.0, 1.0, -2.0],
                },
                HostCommand::SetWorldRotation {
                    entity: 10,
                    rotation: [0.0, 30.0, 0.0],
                },
                HostCommand::SetWorldPosition {
                    entity: 10,
                    position: [7.0, 4.0, -2.0],
                },
                HostCommand::SetWorldRotation {
                    entity: 10,
                    rotation: [0.0, 30.0, 45.0],
                },
            ]
        );
    }

    /// Las sub-tablas de componentes leen la foto, escriben en ella y apilan
    /// una orden por cambio; sin componente devuelven nil.
    #[test]
    fn component_subtables_read_write_and_queue_commands() {
        let source = r#"
            function update(dt)
                local other = world.find("Enemigo")
                log.info(tostring(other.collider) .. "," .. tostring(other.light) .. "," .. tostring(other.physics))
                entity.collider.offset = { x = 1, y = 2, z = 3 }
                entity.collider.scale.x = 2
                entity.collider.is_trigger = true
                entity.light.color = { r = 0.5, g = 0.25, b = 0.125 }
                entity.light.intensity = 2.5
                entity.light.range = 7.5
                entity.physics.use_gravity = false
                entity.physics.mass = 4
                entity.physics.pushable = true
                log.info(string.format(
                    "%g,%g,%s",
                    entity.collider.offset.x,
                    entity.collider.scale.x,
                    tostring(entity.collider.is_trigger)
                ))
            end
        "#;
        let mut manager = ScriptManager::new();
        manager.add(spec(1, source));
        let reports = manager.update(&context());
        assert_eq!(messages(&reports[0])[0], "nil,nil,nil");
        assert_eq!(messages(&reports[0])[1], "1,2,true");
        assert_eq!(
            reports[0].commands,
            vec![
                HostCommand::SetColliderOffset {
                    entity: 1,
                    offset: [1.0, 2.0, 3.0],
                },
                HostCommand::SetColliderScale {
                    entity: 1,
                    scale: [2.0, 1.0, 1.0],
                },
                HostCommand::SetColliderTrigger {
                    entity: 1,
                    is_trigger: true,
                },
                HostCommand::SetLightColor {
                    entity: 1,
                    color: [0.5, 0.25, 0.125],
                },
                HostCommand::SetLightIntensity {
                    entity: 1,
                    intensity: 2.5,
                },
                HostCommand::SetLightRange {
                    entity: 1,
                    range: 7.5,
                },
                HostCommand::SetPhysicsGravity {
                    entity: 1,
                    use_gravity: false,
                },
                HostCommand::SetPhysicsMass {
                    entity: 1,
                    mass: 4.0,
                },
                HostCommand::SetPhysicsPushable {
                    entity: 1,
                    pushable: true,
                },
            ]
        );
    }

    #[test]
    fn game_quit_queues_the_quit_command() {
        let mut manager = ScriptManager::new();
        manager.add(spec(1, "function update(dt) game.quit() end"));
        let reports = manager.update(&context());
        assert_eq!(reports[0].commands, vec![HostCommand::Quit]);
    }

    #[test]
    fn reading_the_world_and_the_input_from_lua() {
        let source = r#"
            function update(dt)
                local other = world.find("Enemigo")
                log.info(other.position.x .. "," .. other.scale.y)
                log.info(tostring(input.is_key_down("w")) .. "," .. tostring(input.is_key_just_pressed("Space")))
                log.info(input.get_axis("Horizontal") .. "," .. input.get_axis("Vertical"))
                log.info(input.mouse_delta().x .. "," .. input.mouse_delta().y)
                log.info(tostring(input.is_mouse_button_down("left")))
                log.info(physics.get_velocity().x)
                log.info(time.delta .. "," .. time.elapsed)
            end
        "#;
        let mut manager = ScriptManager::new();
        manager.add(spec(1, source));
        let reports = manager.update(&context());
        assert_eq!(
            messages(&reports[0]),
            [
                "-1.0,2.0",
                "true,true",
                "0.5,1.0",
                "3.0,-4.0",
                "true",
                "0.5",
                "0.5,2.0"
            ]
        );
    }

    /// `input.set_cursor_locked/is_cursor_locked` y
    /// `input.set_cursor_visible/is_cursor_visible` sincronizan el estado
    /// consultable en el mismo frame y apilan los comandos del host.
    #[test]
    fn the_cursor_api_queues_commands_and_is_readable_the_same_frame() {
        let source = r#"
            function update(dt)
                input.set_cursor_locked(true)
                log.info(tostring(input.is_cursor_locked()) .. "," .. tostring(input.is_cursor_visible()))
                input.set_cursor_visible(false)
                log.info(tostring(input.is_cursor_visible()) .. "," .. tostring(input.is_cursor_locked()))
                input.set_cursor_locked(false)
                log.info(tostring(input.is_cursor_locked()) .. "," .. tostring(input.is_cursor_visible()))
            end
        "#;
        let mut manager = ScriptManager::new();
        manager.add(spec(1, source));
        let reports = manager.update(&context());
        assert_eq!(
            messages(&reports[0]),
            ["true,false", "false,true", "false,false"]
        );
        assert!(
            reports[0]
                .commands
                .contains(&HostCommand::SetCursorLocked { locked: true })
        );
        assert!(
            reports[0]
                .commands
                .contains(&HostCommand::SetCursorVisible { visible: false })
        );
        assert!(
            reports[0]
                .commands
                .contains(&HostCommand::SetCursorLocked { locked: false })
        );
    }

    /// `input.mouse_position()` devuelve la posición del cursor en píxeles
    /// físicos (o nil si está fuera de la ventana).
    #[test]
    fn the_cursor_position_is_exposed_to_lua() {
        let source = r#"
            function update(dt)
                local pos = input.mouse_position()
                if pos == nil then
                    log.info("nil")
                else
                    log.info(tostring(pos.x) .. "," .. tostring(pos.y))
                end
            end
        "#;
        let mut manager = ScriptManager::new();
        manager.add(spec(1, source));
        let reports = manager.update(&context());
        assert_eq!(messages(&reports[0]), ["10.0,20.0"]);
    }

    /// La tabla `audio` existe en todos los scripts y cada función apila su
    /// orden con un handle propio; `entity` y `world.find(...).id` valen
    /// como entidad en `play_on`/`loop_on`.
    #[test]
    fn the_audio_api_queues_its_commands_with_handles() {
        let source = r#"
            function update(dt)
                local music = audio.play("assets/audio/music.ogg", 0.5)
                local steps = audio.play_loop("assets/audio/steps.wav")
                local bang = audio.play_at("assets/audio/bang.wav", { x = 1, y = 2, z = 3 }, { volume = 0.3, max_dist = 10 })
                local hum = audio.play_on("assets/audio/hum.ogg", entity, { volume = 0.9 })
                local wind = audio.loop_on("assets/audio/wind.ogg", world.find("Enemigo").id)
                audio.set_volume(music, 0.2)
                audio.pause(music)
                audio.resume(steps)
                audio.stop(steps)
                audio.stop_all()
            end
        "#;
        let mut manager = ScriptManager::new();
        manager.add(spec(1, source));
        let reports = manager.update(&context());
        assert_eq!(
            reports[0].commands,
            vec![
                HostCommand::AudioPlay {
                    handle: 0,
                    path: "assets/audio/music.ogg".into(),
                    volume: 0.5,
                    looping: false,
                },
                HostCommand::AudioPlay {
                    handle: 1,
                    path: "assets/audio/steps.wav".into(),
                    volume: 1.0,
                    looping: true,
                },
                HostCommand::AudioPlayAt {
                    handle: 2,
                    path: "assets/audio/bang.wav".into(),
                    position: [1.0, 2.0, 3.0],
                    volume: 0.3,
                    max_dist: Some(10.0),
                    looping: false,
                },
                HostCommand::AudioPlayOn {
                    handle: 3,
                    path: "assets/audio/hum.ogg".into(),
                    entity: 1,
                    volume: 0.9,
                    max_dist: None,
                    looping: false,
                },
                HostCommand::AudioPlayOn {
                    handle: 4,
                    path: "assets/audio/wind.ogg".into(),
                    entity: 2,
                    volume: 1.0,
                    max_dist: None,
                    looping: true,
                },
                HostCommand::AudioSetVolume {
                    handle: 0,
                    volume: 0.2,
                },
                HostCommand::AudioPause { handle: 0 },
                HostCommand::AudioResume { handle: 1 },
                HostCommand::AudioStop { handle: 1 },
                HostCommand::AudioStopAll,
            ]
        );
    }

    /// Dos instancias del mismo script no comparten el espacio de handles de
    /// audio: el de la segunda lleva su sal en la parte alta.
    #[test]
    fn audio_handles_are_unique_per_script_instance() {
        let source = "function update(dt) audio.play('x.wav') end";
        let mut manager = ScriptManager::new();
        manager.add(spec(1, source));
        manager.add(spec(2, source));
        let reports = manager.update(&context());
        let handle = |report: &CallReport| match &report.commands[0] {
            HostCommand::AudioPlay { handle, .. } => *handle,
            other => panic!("se esperaba AudioPlay: {other:?}"),
        };
        let first = handle(&reports[0]);
        let second = handle(&reports[1]);
        assert_ne!(first, second, "handles distintos entre instancias");
        assert_eq!(second >> 32, 1, "la segunda instancia usa sal 1");
    }

    #[test]
    fn a_script_without_physics_gets_a_nil_velocity() {
        let source = r#"
            function update(dt)
                log.info(tostring(physics.get_velocity()))
            end
        "#;
        let mut manager = ScriptManager::new();
        manager.add(spec(2, source));
        let reports = manager.update(&context());
        assert_eq!(messages(&reports[0]), ["nil"]);
    }

    #[test]
    fn writes_are_visible_to_later_reads_in_the_same_call() {
        let source = r#"
            function update(dt)
                entity.position = { x = 10 }
                entity:translate(1, 0, 0)
                entity.name = "Otro"
                log.info(entity.position.x .. "," .. entity.name)
            end
        "#;
        let mut manager = ScriptManager::new();
        manager.add(spec(1, source));
        let reports = manager.update(&context());
        assert_eq!(messages(&reports[0]), ["11.0,Otro"]);
    }

    #[test]
    fn a_runtime_error_disables_only_that_script() {
        let mut manager = ScriptManager::new();
        manager.add(spec(1, "function update(dt) error('boom') end"));
        manager.add(spec(2, "function update(dt) log.info('sigue') end"));
        let first = manager.update(&context());
        assert!(first[0].error.is_some(), "el roto informa del error");
        assert!(first[0].disabled);
        assert_eq!(messages(&first[1]), ["sigue"]);
        let second = manager.update(&context());
        assert!(second[0].error.is_none(), "el error ya se informó");
        assert_eq!(messages(&second[1]), ["sigue"]);
        assert_eq!(manager.failed_scripts().len(), 1);
    }

    #[test]
    fn a_syntax_error_is_captured_at_load_time() {
        let mut manager = ScriptManager::new();
        manager.add(spec(1, "function broken("));
        let reports = manager.start(&context());
        let error = reports[0].error.as_deref().expect("error de sintaxis");
        assert!(error.contains("script_1.lua"), "lleva la ruta: {error}");
        assert!(reports[0].disabled);
    }

    #[test]
    fn lifecycle_functions_receive_their_arguments() {
        let source = r#"
            function start() log.info("inicio") end
            function update(dt) log.info("update " .. dt) end
            function fixed_update(dt) log.info("fixed " .. dt) end
            function on_collision(other) log.info("golpe " .. other) end
            function on_trigger(other) log.info("trigger " .. other) end
            function on_collision_exit(other) log.info("fin golpe " .. other) end
            function on_trigger_exit(other) log.info("fin trigger " .. other) end
        "#;
        let mut manager = ScriptManager::new();
        manager.add(spec(1, source));
        assert_eq!(messages(&manager.start(&context())[0]), ["inicio"]);
        assert_eq!(messages(&manager.update(&context())[0]), ["update 0.5"]);
        assert_eq!(
            messages(&manager.fixed_update(&context())[0]),
            ["fixed 0.5"]
        );
        let collision = manager.event(
            1,
            &ScriptEvent::Collision {
                other: "Suelo".into(),
            },
            &context(),
        );
        assert_eq!(messages(&collision[0]), ["golpe Suelo"]);
        let trigger = manager.event(
            1,
            &ScriptEvent::Trigger {
                other: "Zona".into(),
            },
            &context(),
        );
        assert_eq!(messages(&trigger[0]), ["trigger Zona"]);
        let collision_exit = manager.event(
            1,
            &ScriptEvent::CollisionExit {
                other: "Suelo".into(),
            },
            &context(),
        );
        assert_eq!(messages(&collision_exit[0]), ["fin golpe Suelo"]);
        let trigger_exit = manager.event(
            1,
            &ScriptEvent::TriggerExit {
                other: "Zona".into(),
            },
            &context(),
        );
        assert_eq!(messages(&trigger_exit[0]), ["fin trigger Zona"]);
    }

    #[test]
    fn serialized_vars_override_the_script_defaults() {
        let mut script = spec(
            1,
            "velocidad = 5.0\nfunction start() log.info(velocidad) end",
        );
        script
            .vars
            .insert("velocidad".into(), ScriptValue::Number(8.0));
        let mut manager = ScriptManager::new();
        manager.add(script);
        assert_eq!(messages(&manager.start(&context())[0]), ["8.0"]);
    }

    #[test]
    fn the_script_cannot_open_files_or_processes() {
        let source = r#"
            function update(dt)
                log.info(tostring(io) .. "," .. tostring(os) .. "," .. tostring(require))
            end
        "#;
        let mut manager = ScriptManager::new();
        manager.add(spec(1, source));
        assert_eq!(messages(&manager.update(&context())[0]), ["nil,nil,nil"]);
    }

    #[test]
    fn an_infinite_loop_is_cut_and_disables_the_script() {
        let mut manager = ScriptManager::new();
        manager.add(spec(1, "function update(dt) while true do end end"));
        let reports = manager.update(&context());
        assert!(reports[0].disabled);
        assert!(
            reports[0]
                .error
                .as_deref()
                .unwrap_or_default()
                .contains("límite"),
            "el error explica el corte: {:?}",
            reports[0].error
        );
    }

    #[test]
    fn clearing_the_manager_destroys_the_instances() {
        let mut manager = ScriptManager::new();
        manager.add(spec(1, "function update(dt) end"));
        assert_eq!(manager.len(), 1);
        manager.clear();
        assert!(manager.is_empty());
    }

    /// D128: un script de entidad UI recibe las globales reservadas con sus
    /// valores por defecto, y `UiVisual` las lee (con override del script).
    #[test]
    fn ui_scripts_get_reserved_defaults_and_visuals() {
        let mut manager = ScriptManager::new();
        manager.add(ScriptSpec {
            ui: true,
            ..spec(
                1,
                "visible = false\ntext = 'Hola'\nbackground_color = { r = 1, g = 0.5 }",
            )
        });
        let visuals = manager.ui_visuals();
        assert_eq!(visuals.len(), 1, "solo las entidades UI producen visual");
        let (entity, visual) = &visuals[0];
        assert_eq!(*entity, 1);
        assert!(!visual.visible, "override del script");
        assert_eq!(visual.text, "Hola");
        assert_eq!(
            visual.background_color,
            [1.0, 0.5, 0.0, 1.0],
            "una tabla RGB parcial sin alfa es opaca por defecto (D129)"
        );
        // Lo no declarado usa el default reservado.
        assert_eq!(visual.font_size, 18.0);
        assert_eq!(visual.alignment, UiAlignment::Left);
        assert_eq!(visual.tint_color, [1.0; 4]);
        assert_eq!(visual.layer, 1);

        // Un script sin UI no produce visual aunque defina `text`.
        let mut plain = ScriptManager::new();
        plain.add(spec(2, "text = 'no soy UI'"));
        assert!(plain.ui_visuals().is_empty());
    }

    /// D128: `entity.ui.*` de la propia UI escribe las globales y
    /// `entity.transform2d.*` apila órdenes para el mundo.
    #[test]
    fn entity_ui_and_transform2d_are_writable_from_lua() {
        let mut manager = ScriptManager::new();
        manager.add(ScriptSpec {
            ui: true,
            ..spec(
                7,
                r#"
                function update(dt)
                    entity.ui.visible = false
                    entity.ui.layer = 4
                    entity.ui.background_color = { r = 0.25 }
                    entity.transform2d.position.x = 3
                    entity.transform2d.rotation = 45
                end
                "#,
            )
        });
        let mut context = context();
        context.entities.push(EntityState {
            id: 7,
            ui: Some(UiState::default()),
            transform2d: Some(Transform2DState::default()),
            ..Default::default()
        });
        let reports = manager.update(&context);
        assert!(reports.iter().all(|report| report.error.is_none()));
        let commands: Vec<HostCommand> = reports
            .iter()
            .flat_map(|report| report.commands.clone())
            .collect();
        assert!(commands.contains(&HostCommand::SetUiLayer {
            entity: 7,
            layer: 4
        }));
        assert!(commands.iter().any(|command| matches!(
            command,
            HostCommand::SetTransform2D { entity: 7, transform }
                if transform.position == [3.0, 0.0] && transform.rotation == 45.0
        )));

        let visuals = manager.ui_visuals();
        let visual = &visuals[0].1;
        assert!(!visual.visible);
        assert_eq!(visual.layer, 4);
        assert_eq!(
            visual.background_color,
            [0.25, 0.0, 0.0, 1.0],
            "asignar solo r sobre un fondo nunca definido deja alfa opaco"
        );
    }

    /// D128: los callbacks reservados de ratón se llaman por su evento.
    #[test]
    fn ui_events_call_reserved_callbacks() {
        let mut manager = ScriptManager::new();
        manager.add(ScriptSpec {
            ui: true,
            ..spec(
                9,
                r#"
                function on_hover_enter() text = text .. "H" end
                function on_hover_exit() text = text .. "X" end
                function on_pressed() text = text .. "P" end
                function on_released() text = text .. "R" end
                function on_click() text = text .. "C" end
                "#,
            )
        });
        let context = context();
        for event in [
            UiEvent::HoverEnter,
            UiEvent::HoverExit,
            UiEvent::Pressed,
            UiEvent::Released,
            UiEvent::Click,
        ] {
            manager.event(9, &ScriptEvent::Ui(event), &context);
        }
        let visuals = manager.ui_visuals();
        assert_eq!(visuals[0].1.text, "HXPRC");
    }

    /// D128: `entity.ui` de otra entidad lee su foto y rechaza escrituras.
    #[test]
    fn entity_ui_of_another_entity_is_read_only() {
        let mut manager = ScriptManager::new();
        manager.add(spec(
            1,
            r#"
            function update(dt)
                local other = world.find("Otra")
                assert(other.ui.layer == 3)
                local ok = pcall(function() other.ui.layer = 9 end)
                assert(not ok, "escribir la UI ajena debe fallar")
            end
            "#,
        ));
        let mut context = context();
        context.entities.push(EntityState {
            id: 2,
            name: "Otra".into(),
            ui: Some(UiState {
                layer: 3,
                ..Default::default()
            }),
            ..Default::default()
        });
        let reports = manager.update(&context);
        assert!(
            reports.iter().all(|report| report.error.is_none()),
            "{reports:?}"
        );
    }

    /// D130: erratas en propiedades/callbacks reservados de UI se emparejan
    /// con el nombre correcto; los nombres válidos o ajenos no avisan.
    #[test]
    fn ui_name_typos_are_matched_to_reserved_names() {
        let names: Vec<String> = [
            "backround_color",
            "bordr_color",
            "font_siz",
            "aligment",
            "visble",
            "enbled",
            "on_clik",
            "on_hover",
            "salud",
            "background_color",
        ]
        .iter()
        .map(|name| name.to_string())
        .collect();
        assert_eq!(
            ui_name_warnings(&names),
            vec![
                ("backround_color".to_string(), "background_color"),
                ("bordr_color".to_string(), "border_color"),
                ("font_siz".to_string(), "font_size"),
                ("aligment".to_string(), "alignment"),
                ("visble".to_string(), "visible"),
                ("enbled".to_string(), "enabled"),
                ("on_clik".to_string(), "on_click"),
                ("on_hover".to_string(), "on_hover_enter/on_hover_exit"),
            ]
        );
    }

    /// D131: la previsualización de edición extrae TODAS las propiedades
    /// visuales del script (colores, radio, textura, texto...), y arranca
    /// con la capa/presencia del componente UI de la entidad.
    #[test]
    fn preview_extracts_full_visual_properties() {
        let visual = preview_ui_visual(
            r#"
            visible = false
            layer = 3
            background_color = { 0.14, 0.18, 0.28, 0.92 }
            border_color = { r = 1, g = 0.5, b = 0, a = 1 }
            border_width = 2
            corner_radius = 8
            texture = "assets/ui/panel.png"
            tint_color = { 0.5, 0.5, 0.5, 1 }
            text = "Hola"
            text_key = "Hierarchy"
            font_size = 24
            color = { 1, 0, 0, 1 }
            alignment = "center"
            "#,
            1,
            UiPresence::Incidental,
            UiAnchor::default(),
            UiDock::default(),
            false,
            0,
        )
        .expect("previsualiza");
        assert!(!visual.visible);
        assert_eq!(visual.layer, 3);
        assert_eq!(visual.background_color, [0.14, 0.18, 0.28, 0.92]);
        assert_eq!(visual.border_color, [1.0, 0.5, 0.0, 1.0]);
        assert_eq!(visual.border_width, 2.0);
        assert_eq!(visual.corner_radius, 8.0);
        assert_eq!(visual.texture.as_deref(), Some("assets/ui/panel.png"));
        assert_eq!(visual.tint_color, [0.5, 0.5, 0.5, 1.0]);
        assert_eq!(visual.text, "Hola");
        assert_eq!(visual.text_key.as_deref(), Some("Hierarchy"));
        assert_eq!(visual.font_size, 24.0);
        assert_eq!(visual.color, [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(visual.alignment, UiAlignment::Center);

        // El anfitrión inyecta la capa/presencia del componente si el script
        // no las fija.
        let defaults = preview_ui_visual(
            "text = 'x'",
            7,
            UiPresence::Diegetic,
            UiAnchor::default(),
            UiDock::default(),
            false,
            0,
        )
        .unwrap();
        assert_eq!(defaults.layer, 7);
        assert_eq!(defaults.presence, UiPresence::Diegetic);
    }

    /// D132: la previsualización de edición extrae el transform declarativo
    /// (`position`, `size`, `rotation`) del script.
    #[test]
    fn preview_extracts_declared_transform() {
        let visual = preview_ui_visual(
            r#"
            position = { x = 150, y = 90 }
            size = { w = 300, h = 80 }
            rotation = 45
            "#,
            1,
            UiPresence::Incidental,
            UiAnchor::default(),
            UiDock::default(),
            false,
            0,
        )
        .expect("previsualiza");
        assert_eq!(
            visual.transform,
            UiTransform {
                position: Some([150.0, 90.0]),
                size: Some([300.0, 80.0]),
                rotation: Some(45.0),
                ..Default::default()
            }
        );

        // Las tablas posicionales (`{ 150, 90 }`, `{ 300, 80 }`) también
        // se reconocen, igual que las claves largas de tamaño.
        let positional = preview_ui_visual(
            "position = { 150, 90 }\nsize = { width = 300, height = 80 }",
            1,
            UiPresence::Incidental,
            UiAnchor::default(),
            UiDock::default(),
            false,
            0,
        )
        .expect("previsualiza posicional");
        assert_eq!(
            positional.transform,
            UiTransform {
                position: Some([150.0, 90.0]),
                size: Some([300.0, 80.0]),
                rotation: None,
                ..Default::default()
            }
        );
    }

    /// D132: un script de UI que declara position/size/rotation en el
    /// nivel superior pide al anfitrión aplicarlas al Transform2D en el
    /// `start` (aunque el script no tenga función `start`).
    #[test]
    fn ui_script_declared_transform_is_applied_on_start() {
        let mut manager = ScriptManager::new();
        manager.add(ScriptSpec {
            ui: true,
            ..spec(
                1,
                "position = { x = 150, y = 90 }\nsize = { w = 300, h = 80 }\nrotation = 45",
            )
        });
        let context = context();
        let reports = manager.start(&context);
        let commands: Vec<HostCommand> = reports
            .iter()
            .flat_map(|report| report.commands.clone())
            .collect();
        assert!(
            commands
                .iter()
                .any(|command| matches!(command, HostCommand::SetTransform2D { entity: 1, .. })),
            "hay una orden SetTransform2D, no se encontró: {commands:?}"
        );
        if let Some(HostCommand::SetTransform2D { transform, .. }) = commands
            .iter()
            .find(|command| matches!(command, HostCommand::SetTransform2D { .. }))
        {
            assert_eq!(transform.position, [150.0, 90.0]);
            assert_eq!(transform.size, [300.0, 80.0]);
            assert_eq!(transform.rotation, 45.0);
        } else {
            panic!("falta SetTransform2D");
        }

        // La visual también expone el transform declarado.
        let visuals = manager.ui_visuals();
        assert_eq!(visuals[0].1.transform.position, Some([150.0, 90.0]));
        assert_eq!(visuals[0].1.transform.size, Some([300.0, 80.0]));
        assert_eq!(visuals[0].1.transform.rotation, Some(45.0));
    }

    /// D132: si durante el Play el script modifica position/size/rotation
    /// en el ámbito global (además de entity.transform2d.*), la
    /// siguiente llamada emite órdenes SetTransform2D con el nuevo valor.
    #[test]
    fn ui_script_global_transform_changes_in_update_are_synced() {
        let mut manager = ScriptManager::new();
        manager.add(ScriptSpec {
            ui: true,
            ..spec(1, "function update(dt)\n    position = { x = 5, y = 6 }\n    size = { w = 70, h = 90 }\n    rotation = 12.5\nend")
        });
        let context = context();
        let reports = manager.start(&context);
        assert!(
            reports
                .iter()
                .flat_map(|report| report.commands.clone())
                .all(|command| !matches!(command, HostCommand::SetTransform2D { .. })),
            "en start no hay transform declarado"
        );
        let reports = manager.update(&context);
        let commands: Vec<HostCommand> = reports
            .iter()
            .flat_map(|report| report.commands.clone())
            .collect();
        assert!(
            commands
                .iter()
                .any(|command| matches!(command, HostCommand::SetTransform2D { entity: 1, .. })),
            "hay una orden SetTransform2D, no se encontró: {commands:?}"
        );
        if let Some(HostCommand::SetTransform2D { transform, .. }) = commands
            .iter()
            .find(|command| matches!(command, HostCommand::SetTransform2D { .. }))
        {
            assert_eq!(transform.position, [5.0, 6.0]);
            assert_eq!(transform.size, [70.0, 90.0]);
            assert_eq!(transform.rotation, 12.5);
        } else {
            panic!("falta SetTransform2D");
        }
    }

    /// D132: UiTransform solo emite cambio si el campo nuevo es `Some`
    /// distinto del último.
    #[test]
    fn ui_transform_changes_from_only_reports_new_some_values() {
        let previous = UiTransform {
            position: Some([1.0, 2.0]),
            size: None,
            rotation: Some(10.0),
            ..Default::default()
        };
        let current = UiTransform {
            position: None,
            size: None,
            rotation: Some(20.0),
            ..Default::default()
        };
        let changes = current.changes_from(&previous);
        assert!(changes.position.is_none(), "position anulado no emite");
        assert!(changes.size.is_none());
        assert_eq!(changes.rotation, Some(20.0));
        let merged = changes.merged(Transform2DState::default());
        assert_eq!(
            merged.position,
            [0.0, 0.0],
            "position sin cambio se conserva"
        );
        assert_eq!(merged.size, [100.0, 40.0]);
        assert_eq!(merged.rotation, 20.0);
    }

    /// D133: la previsualización extrae anchor/dock/tab_stop/tab_index/focused.
    #[test]
    fn preview_extracts_layout_and_focus_properties() {
        let visual = preview_ui_visual(
            r#"
            anchor = "bottom_right"
            dock = "fill"
            tab_stop = true
            tab_index = 3
            focused = false
            "#,
            1,
            UiPresence::Incidental,
            UiAnchor::default(),
            UiDock::default(),
            false,
            0,
        )
        .expect("previsualiza");
        assert_eq!(visual.anchor, UiAnchor { x: 1.0, y: 1.0 });
        assert_eq!(visual.dock, UiDock::Fill);
        assert_eq!(visual.tab_stop, Some(true));
        assert_eq!(visual.tab_index, 3);
        assert!(!visual.focused);

        let centered = preview_ui_visual(
            "anchor = { x = 0.25, y = 0.75 }",
            1,
            UiPresence::Incidental,
            UiAnchor::default(),
            UiDock::default(),
            false,
            0,
        )
        .unwrap();
        assert_eq!(centered.anchor, UiAnchor { x: 0.25, y: 0.75 });
    }

    /// D133: callbacks de foco y propiedades de layout/foco en globals UI.
    #[test]
    fn ui_focus_callbacks_and_layout_properties_work() {
        let mut manager = ScriptManager::new();
        manager.add(ScriptSpec {
            ui: true,
            ..spec(
                1,
                r#"
                anchor = "center"
                dock = "none"
                tab_stop = true
                tab_index = 2
                function on_focus() log.info("focus") end
                function on_blur() log.info("blur") end
                function on_click() log.info("click") end
                "#,
            )
        });
        let context = context();
        manager.start(&context);

        let focus = manager.event(1, &ScriptEvent::Ui(UiEvent::Focus), &context);
        assert!(
            focus
                .iter()
                .any(|r| r.logs.iter().any(|l| l.message == "focus"))
        );

        let blur = manager.event(1, &ScriptEvent::Ui(UiEvent::Blur), &context);
        assert!(
            blur.iter()
                .any(|r| r.logs.iter().any(|l| l.message == "blur"))
        );

        let click = manager.event(1, &ScriptEvent::Ui(UiEvent::Click), &context);
        assert!(
            click
                .iter()
                .any(|r| r.logs.iter().any(|l| l.message == "click"))
        );

        let visuals = manager.ui_visuals();
        let (_, visual) = visuals.iter().find(|(id, _)| *id == 1).expect("visual");
        assert_eq!(visual.anchor, UiAnchor { x: 0.5, y: 0.5 });
        assert_eq!(visual.dock, UiDock::None);
        assert_eq!(visual.tab_stop, Some(true));
        assert_eq!(visual.tab_index, 2);
    }

    /// D133: escribir entity.ui.anchor/dock/tab_stop/tab_index/focused emite
    /// comandos al host.
    #[test]
    fn ui_entity_layout_and_focus_commands() {
        let mut manager = ScriptManager::new();
        manager.add(ScriptSpec {
            ui: true,
            ..spec(
                1,
                r#"
                function on_focus()
                    entity.ui.anchor = "bottom_right"
                    entity.ui.dock = "top"
                    entity.ui.tab_stop = true
                    entity.ui.tab_index = 5
                    entity.ui.focused = true
                end
                "#,
            )
        });
        let context = context();
        manager.start(&context);
        let reports = manager.event(1, &ScriptEvent::Ui(UiEvent::Focus), &context);
        let commands: Vec<HostCommand> = reports
            .iter()
            .flat_map(|report| report.commands.clone())
            .collect();
        assert!(
            commands.iter().any(|c| matches!(
                c,
                HostCommand::SetUiAnchor { entity: 1, anchor }
                    if *anchor == UiAnchor { x: 1.0, y: 1.0 }
            )),
            "commands: {commands:?}"
        );
        assert!(commands.iter().any(|c| matches!(
            c,
            HostCommand::SetUiDock {
                entity: 1,
                dock: UiDock::Top
            }
        )));
        assert!(commands.iter().any(|c| matches!(
            c,
            HostCommand::SetUiTabStop {
                entity: 1,
                tab_stop: true
            }
        )));
        assert!(commands.iter().any(|c| matches!(
            c,
            HostCommand::SetUiTabIndex {
                entity: 1,
                tab_index: 5
            }
        )));
        assert!(commands.iter().any(|c| matches!(
            c,
            HostCommand::SetUiFocus {
                entity: 1,
                focused: true
            }
        )));
    }
    #[test]
    fn benchmark_100_scripts_60_frames() {
        let source = "function update(dt)\n  entity.rotation.y = entity.rotation.y + dt\nend";
        let mut manager = ScriptManager::new();
        for i in 0..100u64 {
            manager.add(spec(i, source));
        }
        let entities: Vec<EntityState> = (0..100u64)
            .map(|id| EntityState {
                id,
                name: format!("e{id}"),
                position: [0.0, 0.0, 0.0],
                rotation: [0.0, 0.0, 0.0],
                scale: [1.0, 1.0, 1.0],
                ..EntityState::default()
            })
            .collect();
        let ctx = FrameContext {
            delta: 0.016,
            elapsed: 0.0,
            input: InputSnapshot::default(),
            entities,
        };
        let start = std::time::Instant::now();
        for _ in 0..60 {
            let _ = manager.update(&ctx);
        }
        let elapsed_ms = start.elapsed().as_millis();
        assert!(
            elapsed_ms < 300,
            "60 frames x 100 scripts tardaron {elapsed_ms} ms (umbral 300 ms)"
        );
    }

    #[test]
    fn sandbox_blocks_dangerous_globals() {
        let lua = Lua::new();
        api::sandbox(&lua);
        let globals = lua.globals();
        for name in ["os", "io", "package", "loadfile", "dofile"] {
            let v: mlua::Value = globals.get(name).unwrap();
            assert!(matches!(v, mlua::Value::Nil), "{name} debe estar bloqueado");
        }
        for name in ["math", "string", "table", "utf8"] {
            let v: mlua::Value = globals.get(name).unwrap();
            assert!(
                !matches!(v, mlua::Value::Nil),
                "{name} debe estar disponible"
            );
        }
    }
}
