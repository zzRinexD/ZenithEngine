//! API que ve un script de usuario: `entity`, `physics`, `input`, `world`,
//! `time` y `log`.
//!
//! Todo se construye una vez por instancia con cierres que comparten el
//! [`CallState`] de la llamada en curso: leer campos consulta la foto del
//! anfitrión y escribir campos o llamar métodos apila [`HostCommand`]s que
//! el anfitrión aplica después. Nada del mundo real se muta desde Lua.

use std::{cell::RefCell, rc::Rc};

use mlua::{Lua, MultiValue, Table, Value};

use crate::{
    CALL_INSTRUCTION_LIMIT, CallState, EntityState, HostCommand, LogLevel, MAX_ISOLATION,
    MAX_REACH, PendingMessage, ScriptHost, ScriptShared, ScriptValue, TextureMappingState,
    Transform2DState, UiAlignment, UiAnchor, UiColor, UiDock, UiPlane, UiPresence, UiState,
    UiTransform, UiVisual,
};

/// Quita de los globales las librerías que un script de juego no necesita y
/// que abrirían ficheros, procesos o el depurador.
pub(crate) fn sandbox(lua: &Lua) {
    let globals = lua.globals();
    for name in [
        "io",
        "os",
        "package",
        "require",
        "dofile",
        "loadfile",
        "debug",
        "collectgarbage",
    ] {
        let _ = globals.set(name, Value::Nil);
    }
}

/// Instala la API del motor en la tabla de entorno del script.
pub(crate) fn install(
    lua: &Lua,
    env: &Table,
    state: &Rc<RefCell<CallState>>,
    shared: &Rc<ScriptShared>,
    host: &Rc<ScriptHost>,
) -> mlua::Result<()> {
    // Los globales estándar (math, string, table, pairs...) siguen
    // accesibles por la metatabla, sin copiarlos en el entorno.
    let globals = lua.globals();
    let metatable = lua.create_table()?;
    metatable.set("__index", globals)?;
    env.set_metatable(Some(metatable))?;

    env.set(
        "entity",
        entity_table(
            lua,
            state.clone(),
            shared.entity,
            host.clone(),
            shared.clone(),
        )?,
    )?;
    env.set("physics", physics_table(lua, state.clone(), shared.entity)?)?;
    env.set("input", input_table(lua, state.clone())?)?;
    env.set(
        "world",
        world_table(lua, state.clone(), host.clone(), shared.clone())?,
    )?;
    env.set("time", time_table(lua, state.clone())?)?;
    env.set("log", log_table(lua, state.clone(), shared.path.clone())?)?;
    env.set("audio", audio_table(lua, state.clone())?)?;
    env.set("isolation", isolation_function(lua, shared)?)?;
    env.set("reach", reach_function(lua, shared)?)?;
    env.set("game", game_table(lua, state.clone())?)?;
    Ok(())
}

/// Convierte un valor simple al tipo de Lua (para inyectar overrides).
pub(crate) fn value_to_lua(lua: &Lua, value: &ScriptValue) -> mlua::Result<Value> {
    match value {
        ScriptValue::Number(number) => Ok(Value::Number(*number)),
        ScriptValue::Boolean(boolean) => Ok(Value::Boolean(*boolean)),
        ScriptValue::String(text) => Ok(Value::String(lua.create_string(text)?)),
    }
}

/// Campo de la tabla `entity` que se comporta como un vector `{x, y, z}`.
#[derive(Debug, Clone, Copy)]
enum VectorField {
    Position,
    Rotation,
    Scale,
    WorldPosition,
    WorldRotation,
    WorldScale,
    Forward,
    Right,
    Up,
}

impl VectorField {
    /// Nombre visible del campo (mensajes de error).
    fn name(self) -> &'static str {
        match self {
            VectorField::Position => "position",
            VectorField::Rotation => "rotation",
            VectorField::Scale => "scale",
            VectorField::WorldPosition => "world_position",
            VectorField::WorldRotation => "world_rotation",
            VectorField::WorldScale => "world_scale",
            VectorField::Forward => "forward",
            VectorField::Right => "right",
            VectorField::Up => "up",
        }
    }

    /// Valor actual del campo en la foto.
    fn read(self, entity: &crate::EntityState) -> [f32; 3] {
        match self {
            VectorField::Position => entity.position,
            VectorField::Rotation => entity.rotation,
            VectorField::Scale => entity.scale,
            VectorField::WorldPosition => entity.world_position,
            VectorField::WorldRotation => entity.world_rotation,
            VectorField::WorldScale => entity.world_scale,
            VectorField::Forward => entity.forward,
            VectorField::Right => entity.right,
            VectorField::Up => entity.up,
        }
    }

    /// Escribe el vector completo en la foto local de la llamada.
    fn write(self, entity: &mut crate::EntityState, vector: [f32; 3]) {
        match self {
            VectorField::Position => entity.position = vector,
            VectorField::Rotation => entity.rotation = vector,
            VectorField::Scale => entity.scale = vector,
            VectorField::WorldPosition => entity.world_position = vector,
            VectorField::WorldRotation => entity.world_rotation = vector,
            VectorField::WorldScale
            | VectorField::Forward
            | VectorField::Right
            | VectorField::Up => {}
        }
    }

    /// Orden que escribe el vector completo, o `None` si el campo es de
    /// solo lectura (`world_scale`, `forward`, `right`, `up`).
    fn command(self, entity: u64, vector: [f32; 3]) -> Option<HostCommand> {
        Some(match self {
            VectorField::Position => HostCommand::SetPosition {
                entity,
                position: vector,
            },
            VectorField::Rotation => HostCommand::SetRotation {
                entity,
                rotation: vector,
            },
            VectorField::Scale => HostCommand::SetScale {
                entity,
                scale: vector,
            },
            VectorField::WorldPosition => HostCommand::SetWorldPosition {
                entity,
                position: vector,
            },
            VectorField::WorldRotation => HostCommand::SetWorldRotation {
                entity,
                rotation: vector,
            },
            VectorField::WorldScale
            | VectorField::Forward
            | VectorField::Right
            | VectorField::Up => return None,
        })
    }
}

/// Índice del eje por su letra (`x`/`y`/`z`, sin distinguir mayúsculas).
fn axis_index(axis: &str) -> mlua::Result<usize> {
    match axis.to_ascii_lowercase().as_str() {
        "x" => Ok(0),
        "y" => Ok(1),
        "z" => Ok(2),
        other => Err(mlua::Error::runtime(format!(
            "eje desconocido: {other} (se espera x, y o z)"
        ))),
    }
}

/// Lee los ejes presentes de una tabla `{x=, y=, z=}` (los que falten se
/// dejan como `None`).
fn read_partial_vector(value: &Value) -> mlua::Result<[Option<f32>; 3]> {
    let Value::Table(table) = value else {
        return Err(mlua::Error::runtime(
            "se espera una tabla {x = número, y = número, z = número}",
        ));
    };
    Ok([
        table.get::<Option<f32>>("x")?,
        table.get::<Option<f32>>("y")?,
        table.get::<Option<f32>>("z")?,
    ])
}

/// Tabla `{x = número, y = número, z = número}`.
fn vector_table(lua: &Lua, vector: [f32; 3]) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    table.set("x", vector[0])?;
    table.set("y", vector[1])?;
    table.set("z", vector[2])?;
    Ok(table)
}

/// Vector `{x, y, z}` de una entidad: leer un eje devuelve el valor actual y
/// escribir uno apila la orden con el vector completo.
fn vector_proxy(
    lua: &Lua,
    state: Rc<RefCell<CallState>>,
    entity: u64,
    field: VectorField,
) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    let metatable = lua.create_table()?;
    let read_state = state.clone();
    metatable.set(
        "__index",
        lua.create_function(move |_, (_this, axis): (Table, String)| {
            let index = axis_index(&axis)?;
            let vector = read_state
                .borrow()
                .entity(entity)
                .map(|entity| field.read(entity))
                .unwrap_or([0.0; 3]);
            Ok(vector[index] as f64)
        })?,
    )?;
    let write_state = state;
    metatable.set(
        "__newindex",
        lua.create_function(move |_, (_this, axis, value): (Table, String, f32)| {
            let index = axis_index(&axis)?;
            let mut vector = write_state
                .borrow()
                .entity(entity)
                .map(|entity| field.read(entity))
                .unwrap_or([0.0; 3]);
            vector[index] = value;
            let Some(command) = field.command(entity, vector) else {
                return Err(mlua::Error::runtime(format!(
                    "entity.{} es de solo lectura",
                    field.name()
                )));
            };
            let mut state = write_state.borrow_mut();
            if let Some(entry) = state.entity_mut(entity) {
                field.write(entry, vector);
            }
            state.commands.push(command);
            Ok(())
        })?,
    )?;
    table.set_metatable(Some(metatable))?;
    Ok(table)
}

/// Tabla `entity` de una entidad (la propia o una devuelta por `world.find`).
/// `caller` es el script que ejecuta la llamada: su `reach` decide qué puede
/// hacer hacia afuera.
fn entity_table(
    lua: &Lua,
    state: Rc<RefCell<CallState>>,
    entity: u64,
    host: Rc<ScriptHost>,
    caller: Rc<ScriptShared>,
) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    let metatable = lua.create_table()?;
    let index_state = state.clone();
    let position_proxy = vector_proxy(lua, state.clone(), entity, VectorField::Position)?;
    let rotation_proxy = vector_proxy(lua, state.clone(), entity, VectorField::Rotation)?;
    let scale_proxy = vector_proxy(lua, state.clone(), entity, VectorField::Scale)?;
    let world_position_proxy =
        vector_proxy(lua, state.clone(), entity, VectorField::WorldPosition)?;
    let world_rotation_proxy =
        vector_proxy(lua, state.clone(), entity, VectorField::WorldRotation)?;
    let world_scale_proxy = vector_proxy(lua, state.clone(), entity, VectorField::WorldScale)?;
    let forward_proxy = vector_proxy(lua, state.clone(), entity, VectorField::Forward)?;
    let right_proxy = vector_proxy(lua, state.clone(), entity, VectorField::Right)?;
    let up_proxy = vector_proxy(lua, state.clone(), entity, VectorField::Up)?;
    metatable.set(
        "__index",
        lua.create_function(
            move |lua, (_this, key): (Table, String)| match key.as_str() {
                "name" => {
                    let name = index_state
                        .borrow()
                        .entity(entity)
                        .map(|entity| entity.name.clone())
                        .unwrap_or_default();
                    Ok(Value::String(lua.create_string(&name)?))
                }
                "position" => Ok(Value::Table(position_proxy.clone())),
                "rotation" => Ok(Value::Table(rotation_proxy.clone())),
                "scale" => Ok(Value::Table(scale_proxy.clone())),
                "world_position" => Ok(Value::Table(world_position_proxy.clone())),
                "world_rotation" => Ok(Value::Table(world_rotation_proxy.clone())),
                "world_scale" => Ok(Value::Table(world_scale_proxy.clone())),
                "forward" => Ok(Value::Table(forward_proxy.clone())),
                "right" => Ok(Value::Table(right_proxy.clone())),
                "up" => Ok(Value::Table(up_proxy.clone())),
                // Sub-tablas de componentes: nil si la entidad no los tiene.
                "collider" => match index_state.borrow().entity(entity).and_then(|e| e.collider) {
                    Some(_) => Ok(Value::Table(collider_table(
                        lua,
                        index_state.clone(),
                        entity,
                    )?)),
                    None => Ok(Value::Nil),
                },
                "light" => match index_state.borrow().entity(entity).and_then(|e| e.light) {
                    Some(_) => Ok(Value::Table(light_table(lua, index_state.clone(), entity)?)),
                    None => Ok(Value::Nil),
                },
                "physics" => match index_state.borrow().entity(entity).and_then(|e| e.physics) {
                    Some(_) => Ok(Value::Table(physics_component_table(
                        lua,
                        index_state.clone(),
                        entity,
                    )?)),
                    None => Ok(Value::Nil),
                },
                "ui" => {
                    let has_ui = index_state
                        .borrow()
                        .entity(entity)
                        .and_then(|e| e.ui)
                        .is_some();
                    let ui_self = is_ui_self(entity, &caller);
                    if has_ui || ui_self {
                        Ok(Value::Table(ui_table(
                            lua,
                            index_state.clone(),
                            entity,
                            caller.clone(),
                        )?))
                    } else {
                        Ok(Value::Nil)
                    }
                }
                "transform2d" => {
                    let has_transform = index_state
                        .borrow()
                        .entity(entity)
                        .and_then(|e| e.transform2d)
                        .is_some();
                    if has_transform || is_ui_self(entity, &caller) {
                        Ok(Value::Table(transform2d_table(
                            lua,
                            index_state.clone(),
                            entity,
                        )?))
                    } else {
                        Ok(Value::Nil)
                    }
                }
                "texture" => Ok(Value::Table(texture_table(
                    lua,
                    index_state.clone(),
                    entity,
                )?)),
                // Identidad de la entidad (la usa, p. ej., `audio.play_on`).
                "id" => Ok(Value::Integer(entity as i64)),
                "translate" => {
                    let state = index_state.clone();
                    Ok(Value::Function(lua.create_function(
                        move |_, (_this, x, y, z): (Table, f32, f32, f32)| {
                            let mut state = state.borrow_mut();
                            if let Some(entity) = state.entity_mut(entity) {
                                entity.position[0] += x;
                                entity.position[1] += y;
                                entity.position[2] += z;
                            }
                            state.commands.push(HostCommand::Translate {
                                entity,
                                delta: [x, y, z],
                            });
                            Ok(())
                        },
                    )?))
                }
                "rotate" => {
                    let state = index_state.clone();
                    Ok(Value::Function(lua.create_function(
                        move |_, (_this, x, y, z): (Table, f32, f32, f32)| {
                            state.borrow_mut().commands.push(HostCommand::Rotate {
                                entity,
                                delta: [x, y, z],
                            });
                            Ok(())
                        },
                    )?))
                }
                // Handle de un script adjunto a la entidad, protegido por su
                // nivel de aislamiento (nil si no existe). reach(0) no
                // interactúa con otros scripts.
                "get_script" => {
                    let host = host.clone();
                    let caller = caller.clone();
                    Ok(Value::Function(lua.create_function(
                        move |lua, (_this, name): (Table, String)| {
                            if caller.reach_level() == 0 {
                                warn_reach_zero(&caller);
                                return Ok(Value::Nil);
                            }
                            let Some(target) = find_script(&host, entity, &name) else {
                                return Ok(Value::Nil);
                            };
                            Ok(Value::Table(script_proxy(lua, target, caller.clone())?))
                        },
                    )?))
                }
                // Mensaje a los scripts de la entidad. reach(1) exige
                // isolation >= 2 en el destino; reach(2) lo ignora.
                // Devuelve cuántos lo recibirán.
                "send" => {
                    let host = host.clone();
                    let caller = caller.clone();
                    Ok(Value::Function(lua.create_function(
                        move |_, (_this, message, data): (Table, String, Option<Value>)| {
                            if caller.reach_level() == 0 {
                                warn_reach_zero(&caller);
                                return Ok(0i64);
                            }
                            let data = match data {
                                Some(value) => Some(value_to_script(&value)?),
                                None => None,
                            };
                            Ok(send_message(&host, &caller, entity, message, data))
                        },
                    )?))
                }
                _ => Ok(Value::Nil),
            },
        )?,
    )?;
    let newindex_state = state;
    metatable.set(
        "__newindex",
        lua.create_function(move |_, (_this, key, value): (Table, String, Value)| {
            match key.as_str() {
                "name" => {
                    let name = match value {
                        Value::String(text) => text.to_string_lossy().to_string(),
                        Value::Nil => String::new(),
                        other => {
                            return Err(mlua::Error::runtime(format!(
                                "entity.name espera texto, llegó {}",
                                other.type_name()
                            )));
                        }
                    };
                    let mut state = newindex_state.borrow_mut();
                    if let Some(entry) = state.entity_mut(entity) {
                        entry.name = name.clone();
                    }
                    state.commands.push(HostCommand::SetName { entity, name });
                }
                "position" | "rotation" | "scale" | "world_position" | "world_rotation" => {
                    let field = match key.as_str() {
                        "position" => VectorField::Position,
                        "rotation" => VectorField::Rotation,
                        "scale" => VectorField::Scale,
                        "world_position" => VectorField::WorldPosition,
                        _ => VectorField::WorldRotation,
                    };
                    let partial = read_partial_vector(&value)?;
                    let mut vector = newindex_state
                        .borrow()
                        .entity(entity)
                        .map(|entity| field.read(entity))
                        .unwrap_or([0.0; 3]);
                    for (axis, value) in partial.iter().enumerate() {
                        if let Some(value) = value {
                            vector[axis] = *value;
                        }
                    }
                    let command = field.command(entity, vector);
                    let mut state = newindex_state.borrow_mut();
                    if let Some(entry) = state.entity_mut(entity) {
                        field.write(entry, vector);
                    }
                    if let Some(command) = command {
                        state.commands.push(command);
                    }
                }
                "world_scale" | "forward" | "right" | "up" => {
                    return Err(mlua::Error::runtime(format!(
                        "entity.{key} es de solo lectura"
                    )));
                }
                other => {
                    return Err(mlua::Error::runtime(format!(
                        "entity no tiene el campo {other} (usa {} o los métodos translate/rotate)",
                        field_names()
                    )));
                }
            }
            Ok(())
        })?,
    )?;
    table.set_metatable(Some(metatable))?;
    Ok(table)
}

/// Campos escribibles de `entity`, para el mensaje de error.
fn field_names() -> &'static str {
    "name, position, rotation, scale, world_position, world_rotation"
}

/// Tabla `physics` de una entidad. Los métodos existen siempre; sin cuerpo
/// físico `get_velocity` devuelve nil y las órdenes se ignoran al aplicar.
fn physics_table(lua: &Lua, state: Rc<RefCell<CallState>>, entity: u64) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    let set_state = state.clone();
    table.set(
        "set_velocity",
        lua.create_function(move |_, (x, y, z): (f32, f32, f32)| {
            set_state
                .borrow_mut()
                .commands
                .push(HostCommand::SetVelocity {
                    entity,
                    velocity: [x, y, z],
                });
            Ok(())
        })?,
    )?;
    let velocity_state = state.clone();
    table.set(
        "get_velocity",
        lua.create_function(move |lua, ()| {
            let velocity = velocity_state
                .borrow()
                .entity(entity)
                .and_then(|e| e.velocity);
            match velocity {
                Some(velocity) => Ok(Value::Table(vector_table(lua, velocity)?)),
                None => Ok(Value::Nil),
            }
        })?,
    )?;
    let impulse_state = state.clone();
    table.set(
        "apply_impulse",
        lua.create_function(move |_, (x, y, z): (f32, f32, f32)| {
            impulse_state
                .borrow_mut()
                .commands
                .push(HostCommand::ApplyImpulse {
                    entity,
                    impulse: [x, y, z],
                });
            Ok(())
        })?,
    )?;
    table.set(
        "apply_force",
        lua.create_function(move |_, (x, y, z): (f32, f32, f32)| {
            state.borrow_mut().commands.push(HostCommand::ApplyForce {
                entity,
                force: [x, y, z],
            });
            Ok(())
        })?,
    )?;
    Ok(table)
}

/// Tabla `input`: consulta la foto de entrada del frame.
fn input_table(lua: &Lua, state: Rc<RefCell<CallState>>) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    let down_state = state.clone();
    table.set(
        "is_key_down",
        lua.create_function(move |_, key: String| {
            let key = normalize_key(&key);
            Ok(down_state.borrow().input.keys_down.contains(&key))
        })?,
    )?;
    let pressed_state = state.clone();
    table.set(
        "is_key_just_pressed",
        lua.create_function(move |_, key: String| {
            let key = normalize_key(&key);
            Ok(pressed_state
                .borrow()
                .input
                .keys_just_pressed
                .contains(&key))
        })?,
    )?;
    let axis_state = state.clone();
    table.set(
        "get_axis",
        lua.create_function(move |_, axis: String| {
            let state = axis_state.borrow();
            match axis.to_ascii_lowercase().as_str() {
                "horizontal" => Ok(state.input.horizontal as f64),
                "vertical" => Ok(state.input.vertical as f64),
                other => Err(mlua::Error::runtime(format!(
                    "eje desconocido: {other} (se espera Horizontal o Vertical)"
                ))),
            }
        })?,
    )?;
    let delta_state = state.clone();
    table.set(
        "mouse_delta",
        lua.create_function(move |lua, ()| {
            let delta = delta_state.borrow().input.mouse_delta;
            let table = lua.create_table()?;
            table.set("x", delta[0])?;
            table.set("y", delta[1])?;
            Ok(table)
        })?,
    )?;
    let position_state = state.clone();
    table.set(
        "mouse_position",
        lua.create_function(move |lua, ()| match position_state.borrow().input.cursor {
            Some(cursor) => {
                let table = lua.create_table()?;
                table.set("x", cursor[0])?;
                table.set("y", cursor[1])?;
                Ok(Value::Table(table))
            }
            None => Ok(Value::Nil),
        })?,
    )?;
    let button_state = state.clone();
    table.set(
        "is_mouse_button_down",
        lua.create_function(move |_, button: String| {
            let button = normalize_mouse_button(&button);
            Ok(button_state
                .borrow()
                .input
                .mouse_buttons_down
                .contains(&button))
        })?,
    )?;
    let locked_state = state.clone();
    table.set(
        "set_cursor_locked",
        lua.create_function(move |_, locked: bool| {
            locked_state
                .borrow_mut()
                .commands
                .push(HostCommand::SetCursorLocked { locked });
            let mut state = locked_state.borrow_mut();
            let input = Rc::make_mut(&mut state.input);
            input.cursor_locked = locked;
            if locked {
                input.cursor_visible = false;
            }
            Ok(())
        })?,
    )?;
    let locked_query = state.clone();
    table.set(
        "is_cursor_locked",
        lua.create_function(move |_, ()| Ok(locked_query.borrow().input.cursor_locked))?,
    )?;
    let visible_state = state.clone();
    table.set(
        "set_cursor_visible",
        lua.create_function(move |_, visible: bool| {
            visible_state
                .borrow_mut()
                .commands
                .push(HostCommand::SetCursorVisible { visible });
            let mut state = visible_state.borrow_mut();
            Rc::make_mut(&mut state.input).cursor_visible = visible;
            Ok(())
        })?,
    )?;
    let visible_query = state.clone();
    table.set(
        "is_cursor_visible",
        lua.create_function(move |_, ()| Ok(visible_query.borrow().input.cursor_visible))?,
    )?;
    Ok(table)
}

/// Nombre canónico de un botón del ratón: "Left", "Right" o "Middle".
fn normalize_mouse_button(button: &str) -> String {
    match button.trim().to_ascii_lowercase().as_str() {
        "right" | "rightbutton" => "Right".into(),
        "middle" | "middlebutton" => "Middle".into(),
        _ => "Left".into(),
    }
}

/// Normaliza el nombre de una tecla: una letra o dígito suelto en mayúscula,
/// y los nombres ("space", "arrowup", "shift") con su forma canónica.
pub fn normalize_key(key: &str) -> String {
    let trimmed = key.trim();
    if trimmed.chars().count() == 1 {
        return trimmed.to_ascii_uppercase();
    }
    let lower = trimmed.to_ascii_lowercase();
    match lower.as_str() {
        "space" | "espacio" => "Space".into(),
        "shift" | "shiftleft" | "shiftright" => "Shift".into(),
        "control" | "ctrl" | "controlleft" | "controlright" => "Control".into(),
        "up" | "arrowup" => "Up".into(),
        "down" | "arrowdown" => "Down".into(),
        "left" | "arrowleft" => "Left".into(),
        "right" | "arrowright" => "Right".into(),
        "enter" | "return" => "Enter".into(),
        "escape" | "esc" => "Escape".into(),
        "tab" => "Tab".into(),
        "backspace" => "Backspace".into(),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        }
    }
}

/// Tabla `world`: acceso a otras entidades de la foto.
fn world_table(
    lua: &Lua,
    state: Rc<RefCell<CallState>>,
    host: Rc<ScriptHost>,
    caller: Rc<ScriptShared>,
) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    table.set(
        "find",
        lua.create_function(move |lua, name: String| {
            let found = state.borrow().entity_by_name(&name);
            match found {
                Some(entity) => Ok(Value::Table(entity_table(
                    lua,
                    state.clone(),
                    entity,
                    host.clone(),
                    caller.clone(),
                )?)),
                None => Ok(Value::Nil),
            }
        })?,
    )?;
    Ok(table)
}

/// Tabla `time`: campos dinámicos `delta` y `elapsed` leídos de la llamada.
fn time_table(lua: &Lua, state: Rc<RefCell<CallState>>) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    let metatable = lua.create_table()?;
    metatable.set(
        "__index",
        lua.create_function(move |_, (_this, key): (Table, String)| {
            let state = state.borrow();
            match key.as_str() {
                "delta" => Ok(Value::Number(state.delta as f64)),
                "elapsed" => Ok(Value::Number(state.elapsed)),
                _ => Ok(Value::Nil),
            }
        })?,
    )?;
    table.set_metatable(Some(metatable))?;
    Ok(table)
}

/// Tabla `log`: recoge los mensajes con la ruta del script.
fn log_table(lua: &Lua, state: Rc<RefCell<CallState>>, script: String) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    for (name, level) in [
        ("info", LogLevel::Info),
        ("warn", LogLevel::Warn),
        ("error", LogLevel::Error),
    ] {
        let state = state.clone();
        let script = script.clone();
        table.set(
            name,
            lua.create_function(move |lua, value: Value| {
                let message = lua
                    .coerce_string(value)?
                    .map(|text| text.to_string_lossy())
                    .unwrap_or_default();
                let mut state = state.borrow_mut();
                state.script = script.clone();
                state.log(level, message);
                Ok(())
            })?,
        )?;
    }
    Ok(table)
}

/// Lee las opciones de un sonido `{ volume = 0..1, max_dist = metros }`
/// (tabla opcional, cada campo opcional).
fn read_audio_options(options: Option<&Table>) -> mlua::Result<(f32, Option<f32>)> {
    let Some(options) = options else {
        return Ok((1.0, None));
    };
    let volume = options.get::<Option<f32>>("volume")?.unwrap_or(1.0);
    let max_dist = options.get::<Option<f32>>("max_dist")?;
    Ok((volume.clamp(0.0, 1.0), max_dist))
}

/// Id de entidad desde un número o una tabla `entity` (su campo `id`).
fn read_entity_id(value: &Value) -> mlua::Result<u64> {
    match value {
        Value::Integer(id) => Ok(*id as u64),
        Value::Number(number) => Ok(*number as u64),
        Value::Table(table) => table
            .get::<Option<u64>>("id")?
            .ok_or_else(|| mlua::Error::runtime("la tabla no es una entidad (no tiene id)")),
        other => Err(mlua::Error::runtime(format!(
            "se espera una entidad, llegó {}",
            other.type_name()
        ))),
    }
}

/// Tabla `audio`: reproduce sonidos y controla sus canales. Los ids que
/// devuelve son opacos (válidos dentro del Modo Play) y cada llamada apila su
/// orden; el anfitrión la aplica después.
fn audio_table(lua: &Lua, state: Rc<RefCell<CallState>>) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    // Sonido plano 2D: una vez o en bucle.
    for (name, looping) in [("play", false), ("play_loop", true)] {
        let state = state.clone();
        table.set(
            name,
            lua.create_function(move |_, (path, volume): (String, Option<f32>)| {
                let mut state = state.borrow_mut();
                let handle = state.next_audio_handle();
                state.commands.push(HostCommand::AudioPlay {
                    handle,
                    path,
                    volume: volume.unwrap_or(1.0).clamp(0.0, 1.0),
                    looping,
                });
                Ok(handle)
            })?,
        )?;
    }
    // Sonido espacial en un punto.
    let at_state = state.clone();
    table.set(
        "play_at",
        lua.create_function(
            move |_, (path, position, options): (String, Table, Option<Table>)| {
                let partial = read_partial_vector(&Value::Table(position))?;
                let position = [
                    partial[0].unwrap_or(0.0),
                    partial[1].unwrap_or(0.0),
                    partial[2].unwrap_or(0.0),
                ];
                let (volume, max_dist) = read_audio_options(options.as_ref())?;
                let mut state = at_state.borrow_mut();
                let handle = state.next_audio_handle();
                state.commands.push(HostCommand::AudioPlayAt {
                    handle,
                    path,
                    position,
                    volume,
                    max_dist,
                    looping: false,
                });
                Ok(handle)
            },
        )?,
    )?;
    // Sonido espacial ligado a una entidad (puntual o en bucle).
    for (name, looping) in [("play_on", false), ("loop_on", true)] {
        let state = state.clone();
        table.set(
            name,
            lua.create_function(
                move |_, (path, entity, options): (String, Value, Option<Table>)| {
                    let entity = read_entity_id(&entity)?;
                    let (volume, max_dist) = read_audio_options(options.as_ref())?;
                    let mut state = state.borrow_mut();
                    let handle = state.next_audio_handle();
                    state.commands.push(HostCommand::AudioPlayOn {
                        handle,
                        path,
                        entity,
                        volume,
                        max_dist,
                        looping,
                    });
                    Ok(handle)
                },
            )?,
        )?;
    }
    // Control de canales.
    let stop_state = state.clone();
    table.set(
        "stop",
        lua.create_function(move |_, handle: u64| {
            stop_state
                .borrow_mut()
                .commands
                .push(HostCommand::AudioStop { handle });
            Ok(())
        })?,
    )?;
    // Pausa y reanuda sin destruir el canal (conserva su posición).
    for (name, pause) in [("pause", true), ("resume", false)] {
        let state = state.clone();
        table.set(
            name,
            lua.create_function(move |_, handle: u64| {
                let command = if pause {
                    HostCommand::AudioPause { handle }
                } else {
                    HostCommand::AudioResume { handle }
                };
                state.borrow_mut().commands.push(command);
                Ok(())
            })?,
        )?;
    }
    let volume_state = state.clone();
    table.set(
        "set_volume",
        lua.create_function(move |_, (handle, volume): (u64, f32)| {
            volume_state
                .borrow_mut()
                .commands
                .push(HostCommand::AudioSetVolume {
                    handle,
                    volume: volume.clamp(0.0, 1.0),
                });
            Ok(())
        })?,
    )?;
    table.set(
        "stop_all",
        lua.create_function(move |_, ()| {
            state.borrow_mut().commands.push(HostCommand::AudioStopAll);
            Ok(())
        })?,
    )?;
    Ok(table)
}

/// Tabla `game`: control del juego en marcha (`quit`).
fn game_table(lua: &Lua, state: Rc<RefCell<CallState>>) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    table.set(
        "quit",
        lua.create_function(move |_, ()| {
            state.borrow_mut().commands.push(HostCommand::Quit);
            Ok(())
        })?,
    )?;
    Ok(table)
}

/// Función global `isolation(level)`: fija el nivel de ENTRADA (0..=4) de
/// esta instancia y lo devuelve; sin argumento solo lo consulta.
fn isolation_function(lua: &Lua, shared: &Rc<ScriptShared>) -> mlua::Result<mlua::Function> {
    let shared = shared.clone();
    lua.create_function(move |_, level: Option<i64>| {
        let Some(level) = level else {
            return Ok(i64::from(shared.level()));
        };
        if !(0..=i64::from(MAX_ISOLATION)).contains(&level) {
            return Err(mlua::Error::runtime(format!(
                "isolation espera un entero entre 0 y {MAX_ISOLATION}, llegó {level}"
            )));
        }
        shared.isolation.set(level as u8);
        Ok(level)
    })
}

/// Función global `reach(level)`: fija el alcance de SALIDA (0..=2) de esta
/// instancia y lo devuelve; sin argumento solo lo consulta.
fn reach_function(lua: &Lua, shared: &Rc<ScriptShared>) -> mlua::Result<mlua::Function> {
    let shared = shared.clone();
    lua.create_function(move |_, level: Option<i64>| {
        let Some(level) = level else {
            return Ok(i64::from(shared.reach_level()));
        };
        if !(0..=i64::from(MAX_REACH)).contains(&level) {
            return Err(mlua::Error::runtime(format!(
                "reach espera un entero entre 0 y {MAX_REACH}, llegó {level}"
            )));
        }
        shared.reach.set(level as u8);
        Ok(level)
    })
}

/// Script de `entity` que coincide con `name`: ruta completa, ruta relativa
/// o solo el nombre del archivo (`music.lua`).
fn find_script(host: &ScriptHost, entity: u64, name: &str) -> Option<Rc<ScriptShared>> {
    let wanted = name.trim().replace('\\', "/");
    if wanted.is_empty() {
        return None;
    }
    host.scripts
        .borrow()
        .iter()
        .find(|script| {
            if script.entity != entity || script.failed.get() {
                return false;
            }
            let path = script.path.replace('\\', "/");
            path == wanted
                || path.ends_with(&format!("/{wanted}"))
                || path.rsplit('/').next() == Some(wanted.as_str())
        })
        .cloned()
}

/// Encuela `message` para los scripts de `entity`: reach(1) exige
/// isolation >= 2 en el destino y reach(2) lo ignora. Avisa por `log.warn`
/// de los bloqueados y devuelve cuántos lo recibirán.
fn send_message(
    host: &ScriptHost,
    caller: &Rc<ScriptShared>,
    entity: u64,
    message: String,
    data: Option<ScriptValue>,
) -> i64 {
    if caller.reach_level() == 0 {
        warn_reach_zero(caller);
        return 0;
    }
    let targets: Vec<Rc<ScriptShared>> = host
        .scripts
        .borrow()
        .iter()
        .filter(|script| script.entity == entity && !script.failed.get())
        .cloned()
        .collect();
    let mut queued = 0;
    for target in targets {
        if !target.has_function("on_message") {
            continue;
        }
        // reach(2) es soberano; reach(1) respeta el isolation del destino.
        if caller.reach_level() < MAX_REACH && target.level() < 2 {
            warn_denied(caller, &target, &format!("enviar el mensaje «{message}»"));
            continue;
        }
        host.messages.borrow_mut().push_back(PendingMessage {
            sender: caller.clone(),
            target,
            message: message.clone(),
            data: data.clone(),
        });
        queued += 1;
    }
    queued
}

/// Aviso cuando el llamante está en reach(0): no puede acceder a otros.
fn warn_reach_zero(caller: &ScriptShared) {
    caller.state.borrow_mut().log(
        LogLevel::Warn,
        "alcance: este script está en reach(0) y no puede acceder a otros; sube su reach".into(),
    );
}

/// Aviso de una acción bloqueada por el nivel de aislamiento del destino.
fn warn_denied(caller: &ScriptShared, target: &ScriptShared, action: &str) {
    caller.state.borrow_mut().log(
        LogLevel::Warn,
        format!(
            "aislamiento: no se puede {action} en {} (nivel {}); revisa isolation(0..4)",
            target.path,
            target.level()
        ),
    );
}

/// Proxy de un script ajeno: `__index`/`__newindex` con metatabla aplican el
/// `reach` del llamante y el `isolation` del destino en cada acceso (ambos
/// pueden cambiar durante el Play).
fn script_proxy(
    lua: &Lua,
    target: Rc<ScriptShared>,
    caller: Rc<ScriptShared>,
) -> mlua::Result<Table> {
    let proxy = lua.create_table()?;
    // Marca cruda (antes de la metatabla): identifica el proxy para que una
    // llamada `scr:funcion(...)` no lo pase como primer argumento.
    proxy.set("__script_proxy", true)?;
    let metatable = lua.create_table()?;
    let index_target = target.clone();
    let index_caller = caller.clone();
    metatable.set(
        "__index",
        lua.create_function(move |lua, (_this, key): (Table, String)| {
            if index_caller.reach_level() == 0 {
                warn_reach_zero(&index_caller);
                return Ok(Value::Nil);
            }
            // reach(2) ignora el isolation del destino; reach(1) lo respeta.
            let allowed = |required: u8| {
                index_caller.reach_level() >= MAX_REACH || index_target.level() >= required
            };
            let value: Value = index_target.env.get(key.as_str())?;
            match value {
                Value::Nil => Ok(Value::Nil),
                // Las funciones solo se entregan (envueltas) si la llamada
                // está permitida: así se comprueba también al invocarlas.
                Value::Function(_) => {
                    if !allowed(3) {
                        warn_denied(&index_caller, &index_target, &format!("llamar a {key}"));
                        return Ok(Value::Nil);
                    }
                    let target = index_target.clone();
                    let caller = index_caller.clone();
                    let name = key.clone();
                    Ok(Value::Function(lua.create_function(
                        move |lua, args: MultiValue| {
                            call_exported(lua, &target, &caller, &name, args)
                        },
                    )?))
                }
                other => {
                    if !allowed(1) {
                        warn_denied(&index_caller, &index_target, &format!("leer {key}"));
                        return Ok(Value::Nil);
                    }
                    match share_value(lua, &other)? {
                        Some(value) => Ok(value),
                        None => {
                            index_caller.state.borrow_mut().log(
                                LogLevel::Warn,
                                format!(
                                    "aislamiento: {key} de {} es {} y no se comparte (solo número, texto o booleano)",
                                    index_target.path,
                                    other.type_name()
                                ),
                            );
                            Ok(Value::Nil)
                        }
                    }
                }
            }
        })?,
    )?;
    let write_target = target;
    let write_caller = caller;
    metatable.set(
        "__newindex",
        lua.create_function(move |_, (_this, key, value): (Table, String, Value)| {
            if write_caller.reach_level() == 0 {
                warn_reach_zero(&write_caller);
                return Ok(());
            }
            if write_caller.reach_level() < MAX_REACH && write_target.level() < 4 {
                warn_denied(&write_caller, &write_target, &format!("escribir {key}"));
                return Ok(());
            }
            let value = value_to_script(&value)?;
            let lua_value = value_to_lua(&write_target.lua, &value)?;
            write_target.env.set(key.as_str(), lua_value)?;
            Ok(())
        })?,
    )?;
    proxy.set_metatable(Some(metatable))?;
    Ok(proxy)
}

/// ¿Es un proxy de script? (marca cruda de [`script_proxy`]).
fn is_proxy(value: &Value) -> bool {
    match value {
        Value::Table(table) => table.raw_get::<bool>("__script_proxy").unwrap_or(false),
        _ => false,
    }
}

/// Valor simple de Lua a la frontera de scripts (número, texto, booleano).
fn value_to_script(value: &Value) -> mlua::Result<ScriptValue> {
    match value {
        Value::Integer(integer) => Ok(ScriptValue::Number(*integer as f64)),
        Value::Number(number) => Ok(ScriptValue::Number(*number)),
        Value::Boolean(boolean) => Ok(ScriptValue::Boolean(*boolean)),
        Value::String(text) => Ok(ScriptValue::String(text.to_string_lossy())),
        other => Err(mlua::Error::runtime(format!(
            "solo número, texto o booleano cruzan entre scripts, llegó {}",
            other.type_name()
        ))),
    }
}

/// Copia un valor de otro script a esta máquina de Lua (solo tipos simples).
fn share_value(lua: &Lua, value: &Value) -> mlua::Result<Option<Value>> {
    match value {
        Value::Integer(integer) => Ok(Some(Value::Integer(*integer))),
        Value::Number(number) => Ok(Some(Value::Number(*number))),
        Value::Boolean(boolean) => Ok(Some(Value::Boolean(*boolean))),
        Value::String(text) => Ok(Some(Value::String(lua.create_string(text.as_bytes())?))),
        _ => Ok(None),
    }
}

/// Prepara el estado de llamada del destino de una llamada cruzada con la
/// foto de la llamada del llamante (la misma que ve el frame).
fn prepare_cross_call(target: &ScriptShared, caller: &CallState) {
    let mut state = target.state.borrow_mut();
    state.self_entity = target.entity;
    state.entities_base = caller.entities_base.clone();
    state.entities_owned = None;
    state.entity_proxies.clear();
    state.commands.clear();
    state.logs.clear();
    state.script = target.path.clone();
    state.delta = caller.delta;
    state.elapsed = caller.elapsed;
    state.input = caller.input.clone();
}

/// Invoca `name` en el script destino (nivel >= 3) y devuelve sus resultados
/// simples a la máquina del llamante. Sus órdenes y logs se atribuyen a la
/// llamada del llamante; un error o una violación se avisa sin romper nada.
fn call_exported(
    caller_lua: &Lua,
    target: &Rc<ScriptShared>,
    caller: &Rc<ScriptShared>,
    name: &str,
    args: MultiValue,
) -> mlua::Result<MultiValue> {
    if caller.reach_level() == 0 {
        warn_reach_zero(caller);
        return Ok(MultiValue::new());
    }
    // reach(2) ignora el isolation del destino; reach(1) lo respeta.
    if caller.reach_level() < MAX_REACH && target.level() < 3 {
        warn_denied(caller, target, &format!("llamar a {name}"));
        return Ok(MultiValue::new());
    }
    if target.busy.get() {
        caller.state.borrow_mut().log(
            LogLevel::Warn,
            format!(
                "aislamiento: {name} de {} no se llamó: el script está ocupado en otra llamada (reentrante)",
                target.path
            ),
        );
        return Ok(MultiValue::new());
    }
    let function: Option<mlua::Function> = target.env.get(name)?;
    let Some(function) = function else {
        return Ok(MultiValue::new());
    };
    // Argumentos: fuera el proxy del primer puesto en una llamada `:` y
    // solo valores simples.
    let mut values = Vec::new();
    for (index, arg) in args.into_iter().enumerate() {
        if index == 0 && is_proxy(&arg) {
            continue;
        }
        values.push(value_to_script(&arg)?);
    }
    prepare_cross_call(target, &caller.state.borrow());
    let mut lua_args = Vec::with_capacity(values.len());
    for value in &values {
        lua_args.push(value_to_lua(&target.lua, value)?);
    }
    let result = {
        let _busy = crate::BusyGuard::acquire(&target.busy);
        let _ = target.lua.set_hook(
            mlua::HookTriggers::new().every_nth_instruction(CALL_INSTRUCTION_LIMIT),
            |_lua, _debug| {
                Err(mlua::Error::runtime(
                    "límite de instrucciones excedido (¿bucle infinito?)",
                ))
            },
        );
        let result = function.call::<MultiValue>(MultiValue::from_vec(lua_args));
        target.lua.remove_hook();
        result
    };
    {
        let mut target_state = target.state.borrow_mut();
        let commands = std::mem::take(&mut target_state.commands);
        let logs = std::mem::take(&mut target_state.logs);
        drop(target_state);
        let mut caller_state = caller.state.borrow_mut();
        caller_state.commands.extend(commands);
        caller_state.logs.extend(logs);
    }
    match result {
        Ok(values) => {
            let mut out = MultiValue::new();
            for value in values {
                if let Ok(simple) = value_to_script(&value) {
                    out.push_back(value_to_lua(caller_lua, &simple)?);
                }
            }
            Ok(out)
        }
        Err(err) => {
            caller.state.borrow_mut().log(
                LogLevel::Warn,
                format!("aislamiento: {name} de {} falló: {err}", target.path),
            );
            Ok(MultiValue::new())
        }
    }
}

/// Eje por nombre dentro de una terna (`x/y/z` o `r/g/b`).
fn axis_index_named(axis: &str, axes: &[&str; 3]) -> mlua::Result<usize> {
    let lower = axis.to_ascii_lowercase();
    axes.iter().position(|name| *name == lower).ok_or_else(|| {
        mlua::Error::runtime(format!(
            "eje desconocido: {axis} (se espera {}, {} o {})",
            axes[0], axes[1], axes[2]
        ))
    })
}

/// Lee los ejes presentes de una tabla `{ eje = número }` con los nombres
/// dados (los que falten se dejan como `None`).
fn read_partial_vector_named(value: &Value, axes: [&str; 3]) -> mlua::Result<[Option<f32>; 3]> {
    let Value::Table(table) = value else {
        return Err(mlua::Error::runtime(format!(
            "se espera una tabla {{ {} = número, {} = número, {} = número }}",
            axes[0], axes[1], axes[2]
        )));
    };
    Ok([
        table.get::<Option<f32>>(axes[0])?,
        table.get::<Option<f32>>(axes[1])?,
        table.get::<Option<f32>>(axes[2])?,
    ])
}

/// Mezcla los ejes dados sobre el vector actual (los `None` se conservan).
fn merge_partial(current: [f32; 3], partial: [Option<f32>; 3]) -> [f32; 3] {
    let mut vector = current;
    for (axis, value) in partial.iter().enumerate() {
        if let Some(value) = value {
            vector[axis] = *value;
        }
    }
    vector
}

/// Número de un valor de Lua (entero, decimal o texto numérico).
fn value_as_string(value: &Value) -> mlua::Result<String> {
    match value {
        Value::String(text) => Ok(text.to_str()?.to_string()),
        _ => Err(mlua::Error::runtime("se espera un string")),
    }
}

fn value_as_f32(value: &Value) -> mlua::Result<f32> {
    match value {
        Value::Integer(integer) => Ok(*integer as f32),
        Value::Number(number) => Ok(*number as f32),
        other => Err(mlua::Error::runtime(format!(
            "se espera un número, llegó {}",
            other.type_name()
        ))),
    }
}

/// Booleano de un valor de Lua (sin conversiones implícitas).
fn value_as_bool(value: &Value) -> mlua::Result<bool> {
    match value {
        Value::Boolean(boolean) => Ok(*boolean),
        other => Err(mlua::Error::runtime(format!(
            "se espera un booleano, llegó {}",
            other.type_name()
        ))),
    }
}

/// Campo vectorial de un componente: cómo leerlo de la foto, escribirlo en
/// ella y qué orden pide al anfitrión.
#[derive(Clone, Copy)]
struct ComponentVector {
    axes: [&'static str; 3],
    read: fn(&EntityState) -> Option<[f32; 3]>,
    write: fn(&mut EntityState, [f32; 3]),
    command: fn(u64, [f32; 3]) -> HostCommand,
}

/// `entity.collider.offset`.
const COLLIDER_OFFSET: ComponentVector = ComponentVector {
    axes: ["x", "y", "z"],
    read: |state| state.collider.map(|collider| collider.offset),
    write: |state, vector| {
        if let Some(collider) = &mut state.collider {
            collider.offset = vector;
        }
    },
    command: |entity, offset| HostCommand::SetColliderOffset { entity, offset },
};

/// `entity.collider.scale`.
const COLLIDER_SCALE: ComponentVector = ComponentVector {
    axes: ["x", "y", "z"],
    read: |state| state.collider.map(|collider| collider.scale),
    write: |state, vector| {
        if let Some(collider) = &mut state.collider {
            collider.scale = vector;
        }
    },
    command: |entity, scale| HostCommand::SetColliderScale { entity, scale },
};

/// `entity.light.color` (`r/g/b`).
const LIGHT_COLOR: ComponentVector = ComponentVector {
    axes: ["r", "g", "b"],
    read: |state| state.light.map(|light| light.color),
    write: |state, vector| {
        if let Some(light) = &mut state.light {
            light.color = vector;
        }
    },
    command: |entity, color| HostCommand::SetLightColor { entity, color },
};

/// Proxy de un vector de componente: `v.x` / `v.x = 1` (o r/g/b) en vivo.
fn component_vector_proxy(
    lua: &Lua,
    state: Rc<RefCell<CallState>>,
    entity: u64,
    vector: ComponentVector,
) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    let metatable = lua.create_table()?;
    let read_state = state.clone();
    metatable.set(
        "__index",
        lua.create_function(move |_, (_this, axis): (Table, String)| {
            let index = axis_index_named(&axis, &vector.axes)?;
            let value = read_state
                .borrow()
                .entity(entity)
                .and_then(vector.read)
                .map(|vector| vector[index])
                .unwrap_or(0.0);
            Ok(value as f64)
        })?,
    )?;
    let write_state = state;
    metatable.set(
        "__newindex",
        lua.create_function(move |_, (_this, axis, value): (Table, String, f32)| {
            let index = axis_index_named(&axis, &vector.axes)?;
            let mut current = write_state
                .borrow()
                .entity(entity)
                .and_then(vector.read)
                .unwrap_or([0.0; 3]);
            current[index] = value;
            let command = (vector.command)(entity, current);
            let mut state = write_state.borrow_mut();
            if let Some(entry) = state.entity_mut(entity) {
                (vector.write)(entry, current);
            }
            state.commands.push(command);
            Ok(())
        })?,
    )?;
    table.set_metatable(Some(metatable))?;
    Ok(table)
}

/// Escribe un vector de componente desde Lua: mezcla los ejes con el valor
/// actual, actualiza la foto y apila la orden.
fn write_component_vector(
    state: &Rc<RefCell<CallState>>,
    entity: u64,
    value: &Value,
    vector: ComponentVector,
) -> mlua::Result<()> {
    let partial = read_partial_vector_named(value, vector.axes)?;
    let current = state
        .borrow()
        .entity(entity)
        .and_then(vector.read)
        .unwrap_or([0.0; 3]);
    let merged = merge_partial(current, partial);
    {
        let mut state = state.borrow_mut();
        if let Some(entry) = state.entity_mut(entity) {
            (vector.write)(entry, merged);
        }
    }
    state
        .borrow_mut()
        .commands
        .push((vector.command)(entity, merged));
    Ok(())
}

/// Escribe un escalar de componente desde Lua: actualiza la foto y apila la
/// orden ya construida por quien llama.
fn write_component_scalar<T: Copy>(
    state: &Rc<RefCell<CallState>>,
    entity: u64,
    value: T,
    set: fn(&mut EntityState, T),
    command: HostCommand,
) {
    {
        let mut state = state.borrow_mut();
        if let Some(entry) = state.entity_mut(entity) {
            set(entry, value);
        }
    }
    state.borrow_mut().commands.push(command);
}

/// `entity.collider`: offset, scale y is_trigger del componente Collider.
fn collider_table(lua: &Lua, state: Rc<RefCell<CallState>>, entity: u64) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    let metatable = lua.create_table()?;
    let read_state = state.clone();
    metatable.set(
        "__index",
        lua.create_function(move |lua, (_this, key): (Table, String)| {
            let current = read_state.borrow().entity(entity).and_then(|e| e.collider);
            match key.as_str() {
                "offset" => Ok(Value::Table(component_vector_proxy(
                    lua,
                    read_state.clone(),
                    entity,
                    COLLIDER_OFFSET,
                )?)),
                "scale" => Ok(Value::Table(component_vector_proxy(
                    lua,
                    read_state.clone(),
                    entity,
                    COLLIDER_SCALE,
                )?)),
                "is_trigger" => Ok(Value::Boolean(current.is_some_and(|c| c.is_trigger))),
                other => Err(mlua::Error::runtime(format!(
                    "entity.collider no tiene el campo {other} (usa offset, scale o is_trigger)"
                ))),
            }
        })?,
    )?;
    let write_state = state;
    metatable.set(
        "__newindex",
        lua.create_function(move |_, (_this, key, value): (Table, String, Value)| {
            match key.as_str() {
                "offset" => write_component_vector(&write_state, entity, &value, COLLIDER_OFFSET)?,
                "scale" => write_component_vector(&write_state, entity, &value, COLLIDER_SCALE)?,
                "is_trigger" => {
                    let flag = value_as_bool(&value)?;
                    write_component_scalar(
                        &write_state,
                        entity,
                        flag,
                        |state, flag| {
                            if let Some(collider) = &mut state.collider {
                                collider.is_trigger = flag;
                            }
                        },
                        HostCommand::SetColliderTrigger {
                            entity,
                            is_trigger: flag,
                        },
                    );
                }
                other => {
                    return Err(mlua::Error::runtime(format!(
                        "entity.collider no tiene el campo {other} (usa offset, scale o is_trigger)"
                    )));
                }
            }
            Ok(())
        })?,
    )?;
    table.set_metatable(Some(metatable))?;
    Ok(table)
}

/// `entity.light`: color, intensidad y alcance de la luz. `range` es la
/// distancia de atenuación de las luces de punto, foco y área.
fn light_table(lua: &Lua, state: Rc<RefCell<CallState>>, entity: u64) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    let metatable = lua.create_table()?;
    let read_state = state.clone();
    metatable.set(
        "__index",
        lua.create_function(move |lua, (_this, key): (Table, String)| {
            let current = read_state.borrow().entity(entity).and_then(|e| e.light);
            match key.as_str() {
                "color" => Ok(Value::Table(component_vector_proxy(
                    lua,
                    read_state.clone(),
                    entity,
                    LIGHT_COLOR,
                )?)),
                "intensity" => Ok(Value::Number(
                    current.map(|light| light.intensity).unwrap_or(0.0) as f64,
                )),
                "range" => Ok(match current.and_then(|light| light.range) {
                    Some(range) => Value::Number(range as f64),
                    None => Value::Nil,
                }),
                other => Err(mlua::Error::runtime(format!(
                    "entity.light no tiene el campo {other} (usa color, intensity o range)"
                ))),
            }
        })?,
    )?;
    let write_state = state;
    metatable.set(
        "__newindex",
        lua.create_function(move |_, (_this, key, value): (Table, String, Value)| {
            match key.as_str() {
                "color" => write_component_vector(&write_state, entity, &value, LIGHT_COLOR)?,
                "intensity" => {
                    let intensity = value_as_f32(&value)?;
                    write_component_scalar(
                        &write_state,
                        entity,
                        intensity,
                        |state, intensity| {
                            if let Some(light) = &mut state.light {
                                light.intensity = intensity;
                            }
                        },
                        HostCommand::SetLightIntensity { entity, intensity },
                    );
                }
                "range" => {
                    let range = value_as_f32(&value)?;
                    if range < 0.0 {
                        return Err(mlua::Error::runtime(
                            "entity.light.range no puede ser negativo",
                        ));
                    }
                    write_component_scalar(
                        &write_state,
                        entity,
                        range,
                        |state, range| {
                            if let Some(light) = &mut state.light {
                                light.range = Some(range);
                            }
                        },
                        HostCommand::SetLightRange { entity, range },
                    );
                }
                other => {
                    return Err(mlua::Error::runtime(format!(
                        "entity.light no tiene el campo {other} (usa color, intensity o range)"
                    )));
                }
            }
            Ok(())
        })?,
    )?;
    table.set_metatable(Some(metatable))?;
    Ok(table)
}

/// Proxy `{x, y}` para un campo UV 2D de la textura.
fn uv_vector_proxy(
    lua: &Lua,
    state: Rc<RefCell<CallState>>,
    entity: u64,
    tiling: bool,
) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    let metatable = lua.create_table()?;
    let read_state = state.clone();
    metatable.set(
        "__index",
        lua.create_function(move |_, (_this, axis): (Table, String)| {
            let index = match axis.to_ascii_lowercase().as_str() {
                "x" => 0usize,
                "y" => 1usize,
                other => {
                    return Err(mlua::Error::runtime(format!(
                        "eje desconocido: {other} (se espera x o y)"
                    )));
                }
            };
            let value = read_state
                .borrow()
                .entity(entity)
                .and_then(|e| e.texture.clone())
                .map(|t| {
                    if tiling {
                        t.uv_tiling[index]
                    } else {
                        t.uv_offset[index]
                    }
                })
                .unwrap_or(if tiling { 1.0 } else { 0.0 });
            Ok(value as f64)
        })?,
    )?;
    let write_state = state.clone();
    metatable.set(
        "__newindex",
        lua.create_function(move |_, (_this, axis, value): (Table, String, f32)| {
            let index = match axis.to_ascii_lowercase().as_str() {
                "x" => 0usize,
                "y" => 1usize,
                other => {
                    return Err(mlua::Error::runtime(format!(
                        "eje desconocido: {other} (se espera x o y)"
                    )));
                }
            };
            let mut state = write_state.borrow_mut();
            let entry = state
                .entity_mut(entity)
                .ok_or_else(|| mlua::Error::runtime("entidad no encontrada"))?;
            let texture = entry
                .texture
                .get_or_insert_with(TextureMappingState::default);
            if tiling {
                texture.uv_tiling[index] = value;
            } else {
                texture.uv_offset[index] = value;
            }
            let mapping = texture.clone();
            state.commands.push(HostCommand::SetTextureMapping {
                entity,
                wrap_mode: mapping.wrap_mode.clone(),
                uv_tiling: mapping.uv_tiling,
                uv_offset: mapping.uv_offset,
                uv_rotation: mapping.uv_rotation,
            });
            Ok(())
        })?,
    )?;
    table.set_metatable(Some(metatable))?;
    Ok(table)
}

/// `entity.texture`: mapeo UV de la textura.
fn texture_table(lua: &Lua, state: Rc<RefCell<CallState>>, entity: u64) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    let metatable = lua.create_table()?;
    let read_state = state.clone();
    let tiling_proxy = uv_vector_proxy(lua, state.clone(), entity, true)?;
    let offset_proxy = uv_vector_proxy(lua, state.clone(), entity, false)?;
    metatable.set(
        "__index",
        lua.create_function(
            move |lua, (_this, key): (Table, String)| match key.as_str() {
                "wrap_mode" => {
                    let mode = read_state
                        .borrow()
                        .entity(entity)
                        .and_then(|e| e.texture.clone())
                        .map(|t| t.wrap_mode)
                        .unwrap_or_else(|| "repeat".to_string());
                    Ok(Value::String(lua.create_string(&mode)?))
                }
                "uv_tiling" => Ok(Value::Table(tiling_proxy.clone())),
                "uv_offset" => Ok(Value::Table(offset_proxy.clone())),
                "uv_rotation" => {
                    let value = read_state
                        .borrow()
                        .entity(entity)
                        .and_then(|e| e.texture.clone())
                        .map(|t| t.uv_rotation)
                        .unwrap_or(0.0);
                    Ok(Value::Number(value as f64))
                }
                other => Err(mlua::Error::runtime(format!(
                    "entity.texture no tiene el campo {other}"
                ))),
            },
        )?,
    )?;
    let write_state = state.clone();
    let tiling_proxy_w = uv_vector_proxy(lua, state.clone(), entity, true)?;
    let offset_proxy_w = uv_vector_proxy(lua, state.clone(), entity, false)?;
    metatable.set(
        "__newindex",
        lua.create_function(move |_, (_this, key, value): (Table, String, Value)| {
            let mut state = write_state.borrow_mut();
            let entry = state
                .entity_mut(entity)
                .ok_or_else(|| mlua::Error::runtime("entidad no encontrada"))?;
            let texture = entry
                .texture
                .get_or_insert_with(TextureMappingState::default);
            match key.as_str() {
                "wrap_mode" => {
                    let mode = value_as_string(&value)?;
                    if mode != "repeat" && mode != "clamp" {
                        return Err(mlua::Error::runtime("wrap_mode debe ser repeat o clamp"));
                    }
                    texture.wrap_mode = mode;
                }
                "uv_tiling" => {
                    let partial = read_partial_vector_2d(&value)?;
                    if let Some(x) = partial[0] {
                        texture.uv_tiling[0] = x;
                    }
                    if let Some(y) = partial[1] {
                        texture.uv_tiling[1] = y;
                    }
                }
                "uv_offset" => {
                    let partial = read_partial_vector_2d(&value)?;
                    if let Some(x) = partial[0] {
                        texture.uv_offset[0] = x;
                    }
                    if let Some(y) = partial[1] {
                        texture.uv_offset[1] = y;
                    }
                }
                "uv_rotation" => {
                    texture.uv_rotation = value_as_f32(&value)?;
                }
                other => {
                    return Err(mlua::Error::runtime(format!(
                        "entity.texture no tiene el campo {other}"
                    )));
                }
            }
            let mapping = texture.clone();
            state.commands.push(HostCommand::SetTextureMapping {
                entity,
                wrap_mode: mapping.wrap_mode,
                uv_tiling: mapping.uv_tiling,
                uv_offset: mapping.uv_offset,
                uv_rotation: mapping.uv_rotation,
            });
            Ok(())
        })?,
    )?;
    table.set_metatable(Some(metatable))?;
    Ok(table)
}

/// Lee los ejes presentes de una tabla `{x=, y=}`.
fn read_partial_vector_2d(value: &Value) -> mlua::Result<[Option<f32>; 2]> {
    let Value::Table(table) = value else {
        return Err(mlua::Error::runtime(
            "se espera una tabla {x = número, y = número}",
        ));
    };
    Ok([
        table.get::<Option<f32>>("x")?,
        table.get::<Option<f32>>("y")?,
    ])
}

/// `entity.physics`: gravedad, masa y empujable del componente Physics.
fn physics_component_table(
    lua: &Lua,
    state: Rc<RefCell<CallState>>,
    entity: u64,
) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    let metatable = lua.create_table()?;
    let read_state = state.clone();
    metatable.set(
        "__index",
        lua.create_function(move |_, (_this, key): (Table, String)| {
            let current = read_state.borrow().entity(entity).and_then(|e| e.physics);
            match key.as_str() {
                "use_gravity" => Ok(Value::Boolean(current.is_some_and(|p| p.use_gravity))),
                "mass" => Ok(Value::Number(current.map(|p| p.mass).unwrap_or(0.0) as f64)),
                "pushable" => Ok(Value::Boolean(current.is_some_and(|p| p.pushable))),
                other => Err(mlua::Error::runtime(format!(
                    "entity.physics no tiene el campo {other} (usa use_gravity, mass o pushable)"
                ))),
            }
        })?,
    )?;
    let write_state = state;
    metatable.set(
        "__newindex",
        lua.create_function(move |_, (_this, key, value): (Table, String, Value)| {
            match key.as_str() {
                "use_gravity" => {
                    let flag = value_as_bool(&value)?;
                    write_component_scalar(
                        &write_state,
                        entity,
                        flag,
                        |state, flag| {
                            if let Some(physics) = &mut state.physics {
                                physics.use_gravity = flag;
                            }
                        },
                        HostCommand::SetPhysicsGravity {
                            entity,
                            use_gravity: flag,
                        },
                    );
                }
                "mass" => {
                    let mass = value_as_f32(&value)?;
                    write_component_scalar(
                        &write_state,
                        entity,
                        mass,
                        |state, mass| {
                            if let Some(physics) = &mut state.physics {
                                physics.mass = mass;
                            }
                        },
                        HostCommand::SetPhysicsMass { entity, mass },
                    );
                }
                "pushable" => {
                    let flag = value_as_bool(&value)?;
                    write_component_scalar(
                        &write_state,
                        entity,
                        flag,
                        |state, flag| {
                            if let Some(physics) = &mut state.physics {
                                physics.pushable = flag;
                            }
                        },
                        HostCommand::SetPhysicsPushable {
                            entity,
                            pushable: flag,
                        },
                    );
                }
                other => {
                    return Err(mlua::Error::runtime(format!(
                        "entity.physics no tiene el campo {other} (usa use_gravity, mass o pushable)"
                    )));
                }
            }
            Ok(())
        })?,
    )?;
    table.set_metatable(Some(metatable))?;
    Ok(table)
}

/// ¿La entidad es la del propio script y tiene la marca de UI?
fn is_ui_self(entity: u64, caller: &ScriptShared) -> bool {
    entity == caller.entity && matches!(caller.env.get::<Value>("_ui"), Ok(Value::Boolean(true)))
}

/// Color por defecto de una propiedad visual.
fn color_default(name: &str) -> UiColor {
    match name {
        "tint_color" | "color" => [1.0; 4],
        _ => [0.0; 4],
    }
}

/// Tabla Lua `{ r, g, b, a }`.
fn color_table(lua: &Lua, color: UiColor) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    table.set("r", color[0])?;
    table.set("g", color[1])?;
    table.set("b", color[2])?;
    table.set("a", color[3])?;
    Ok(table)
}

/// Lee un color de una tabla Lua: por claves (`{ r = ..., a = ... }`) o
/// posicional (`{ 0.1, 0.2, 0.3, 0.4 }`), con 1 a 4 componentes. Lo ausente
/// conserva `default` y cada canal se recorta a 0..1. Si se proporcionan
/// canales RGB sin alfa y el resultado queda transparente por el default
/// (`[0; 4]`), se fuerza alfa 1: una tabla RGB parcial de un fondo o borde
/// es opaca por defecto, no invisible. Un alfa explícito (`a = 0`) manda.
fn read_color(value: &Value, default: UiColor) -> mlua::Result<UiColor> {
    let Value::Table(table) = value else {
        return Err(mlua::Error::runtime(format!(
            "se esperaba un color {{r, g, b, a}} (o posicional), llegó {}",
            value.type_name()
        )));
    };
    let mut color = default;
    let mut provided = 0;
    let mut has_alpha = false;
    for (index, key) in ["r", "g", "b", "a"].iter().enumerate() {
        // Acepta ambos formatos: índice 1..4 y clave por nombre.
        let channel = table
            .get::<Option<f32>>((index + 1) as i64)?
            .or(table.get::<Option<f32>>(*key)?);
        if let Some(channel) = channel {
            color[index] = channel.clamp(0.0, 1.0);
            provided += 1;
            has_alpha |= index == 3;
        }
    }
    if !has_alpha && provided > 0 && color[3] == 0.0 {
        color[3] = 1.0;
    }
    Ok(color)
}

fn color_from_env(env: &Table, name: &str, default: UiColor) -> UiColor {
    let value = match env.get::<Value>(name) {
        Ok(Value::Nil) | Err(_) => return default,
        Ok(value) => value,
    };
    match read_color(&value, default) {
        Ok(color) => color,
        Err(error) => {
            gn_log::warn!(
                "ui: {error} en la propiedad `{name}`; se usa el color por defecto {default:?} (corrige `{name}` a una tabla de color)"
            );
            default
        }
    }
}

fn text_from_env(env: &Table, name: &str) -> Option<String> {
    env.get::<String>(name).ok().filter(|text| !text.is_empty())
}

fn anchor_to_lua(lua: &Lua, anchor: UiAnchor) -> mlua::Result<Value> {
    if let Some(name) = anchor.name() {
        return Ok(Value::String(lua.create_string(name)?));
    }
    let table = lua.create_table()?;
    table.set("x", anchor.x)?;
    table.set("y", anchor.y)?;
    Ok(Value::Table(table))
}

fn read_anchor(value: &Value) -> mlua::Result<UiAnchor> {
    match value {
        Value::String(text) => {
            let text = text.to_string_lossy().to_string();
            UiAnchor::from_name(&text).ok_or_else(|| {
                mlua::Error::runtime(
                    "anchor debe ser un nombre (top_left, center, bottom_right...) o {x,y}",
                )
            })
        }
        Value::Table(table) => {
            let x = table
                .get::<Option<f32>>("x")?
                .or(table.get::<Option<f32>>(1)?);
            let y = table
                .get::<Option<f32>>("y")?
                .or(table.get::<Option<f32>>(2)?);
            match (x, y) {
                (Some(x), Some(y)) if x.is_finite() && y.is_finite() => Ok(UiAnchor {
                    x: x.clamp(0.0, 1.0),
                    y: y.clamp(0.0, 1.0),
                }),
                _ => Err(mlua::Error::runtime("anchor {x,y} espera números finitos")),
            }
        }
        other => Err(mlua::Error::runtime(format!(
            "anchor espera string o tabla {{x,y}}, llegó {}",
            other.type_name()
        ))),
    }
}

fn read_dock(value: &Value) -> mlua::Result<UiDock> {
    let Value::String(text) = value else {
        return Err(mlua::Error::runtime(
            "dock espera \"none\", \"top\", \"bottom\", \"left\", \"right\" o \"fill\"",
        ));
    };
    let text = text.to_string_lossy().to_string();
    UiDock::parse(&text).ok_or_else(|| {
        mlua::Error::runtime(
            "dock espera \"none\", \"top\", \"bottom\", \"left\", \"right\" o \"fill\"",
        )
    })
}

/// Globales reservadas de UI con sus valores por defecto (solo se inyectan
/// en scripts de entidades con UI, D128/D133).
pub(crate) fn ui_default_globals(lua: &Lua) -> mlua::Result<Vec<(&'static str, Value)>> {
    let mut values = vec![
        ("_ui", Value::Boolean(true)),
        ("visible", Value::Boolean(true)),
        ("enabled", Value::Boolean(true)),
        ("layer", Value::Integer(1)),
        ("presence", Value::String(lua.create_string("incidental")?)),
        ("border_width", Value::Number(0.0)),
        ("corner_radius", Value::Number(0.0)),
        ("font_size", Value::Number(18.0)),
        ("texture", Value::String(lua.create_string("")?)),
        ("text", Value::String(lua.create_string("")?)),
        ("text_key", Value::String(lua.create_string("")?)),
        ("alignment", Value::String(lua.create_string("left")?)),
        ("anchor", Value::String(lua.create_string("top_left")?)),
        ("dock", Value::String(lua.create_string("none")?)),
        ("tab_stop", Value::Boolean(false)),
        ("tab_index", Value::Integer(0)),
        ("focused", Value::Boolean(false)),
    ];
    for (name, color) in [
        ("background_color", [0.0; 4]),
        ("border_color", [0.0; 4]),
        ("tint_color", [1.0; 4]),
        ("color", [1.0; 4]),
    ] {
        values.push((name, Value::Table(color_table(lua, color)?)));
    }
    Ok(values)
}

/// Lee un componente numérico finito de una tabla Lua bajo una de sus
/// claves. Devuelve `None` si la clave no existe o el valor no es un
/// número finito.
fn table_f32(table: &Table, key: &str) -> Option<f32> {
    match table.get::<Option<f32>>(key) {
        Ok(Some(value)) if value.is_finite() => Some(value),
        _ => None,
    }
}

/// Lee un componente numérico finito de una tabla Lua por índice entero
/// (1-based), para las tablas posicionales `{ x, y }`.
fn table_index_f32(table: &Table, index: usize) -> Option<f32> {
    match table.get::<Option<f32>>(index as i64) {
        Ok(Some(value)) if value.is_finite() => Some(value),
        _ => None,
    }
}

/// Lee un vector 2D declarado en una tabla: por claves (`{ x = ..., y = ... }`)
/// o posicional (`{ ..., ... }`). `first`/`second` son las claves que
/// nombran cada componente (en orden); si ninguna existe, se usa el
/// índice posicional 1 y 2. Requiere ambos componentes presentes y
/// numéricos; si falta alguno, `None`.
fn read_declared_vec2(table: &Table, first: &[&str], second: &[&str]) -> Option<[f32; 2]> {
    let mut values: [Option<f32>; 2] = [None, None];
    for (index, aliases) in [first, second].iter().enumerate() {
        let mut value = None;
        for alias in *aliases {
            if let Some(v) = table_f32(table, alias) {
                value = Some(v);
                break;
            }
        }
        if value.is_none() {
            if let Some(v) = table_index_f32(table, index + 1) {
                value = Some(v);
            }
        }
        let component = value?;
        values[index] = Some(component);
    }
    Some([values[0]?, values[1]?])
}

fn read_declared_vec3(table: &Table, aliases: &[&[&str]]) -> Option<[f32; 3]> {
    // aliases: one slice of aliases per component (x,y,z)
    let mut values: [Option<f32>; 3] = [None, None, None];
    for (index, alias_list) in aliases.iter().enumerate() {
        let mut value = None;
        for alias in *alias_list {
            if let Some(v) = table_f32(table, alias) {
                value = Some(v);
                break;
            }
        }
        if value.is_none() {
            if let Some(v) = table_index_f32(table, index + 1) {
                value = Some(v);
            }
        }
        let component = value?;
        values[index] = Some(component);
    }
    Some([values[0]?, values[1]?, values[2]?])
}

/// Lee el transform declarativo (`position`, `size`, `rotation`) de los
/// globales del entorno. Solo acepta tablas para position/size y un
/// número para rotation; cualquier otro tipo se ignora (sin el campo).
pub(crate) fn read_ui_transform(env: &Table) -> UiTransform {
    let mut transform = UiTransform::default();
    if let Ok(Value::Table(table)) = env.get::<Value>("position") {
        if let Some(vec) = read_declared_vec2(&table, &["x"], &["y"]) {
            transform.position = Some(vec);
        }
    }
    if let Ok(Value::Table(table)) = env.get::<Value>("size") {
        if let Some(vec) = read_declared_vec2(&table, &["w", "width"], &["h", "height"]) {
            transform.size = Some(vec);
        }
    }
    if let Ok(value) = env.get::<Value>("rotation") {
        if let Some(rotation) = value_as_f32(&value)
            .ok()
            .filter(|rotation| rotation.is_finite())
        {
            transform.rotation = Some(rotation);
        }
    }
    if let Ok(Value::Table(table)) = env.get::<Value>("position_3d") {
        if let Some(vec) = read_declared_vec3(&table, &[&["x"], &["y"], &["z"]]) {
            transform.position_3d = Some(vec);
        }
    }
    if let Ok(Value::Table(table)) = env.get::<Value>("size_3d") {
        if let Some(vec) = read_declared_vec2(&table, &["w", "width", "x"], &["h", "height", "y"]) {
            transform.size_3d = Some(vec);
        }
    }
    if let Ok(Value::Table(table)) = env.get::<Value>("rotation_3d") {
        if let Some(vec) = read_declared_vec3(&table, &[&["x"], &["y"], &["z"]]) {
            transform.rotation_3d = Some(vec);
        }
    }
    transform
}

/// Foto visual de una instancia de script de UI, leída de sus globales
/// reservadas. `None` si el script no es de una entidad UI.
pub(crate) fn read_ui_visual(env: &Table) -> Option<UiVisual> {
    if !matches!(env.get::<Value>("_ui"), Ok(Value::Boolean(true))) {
        return None;
    }
    let mut visual = UiVisual::default();
    if let Ok(value) = env.get::<bool>("visible") {
        visual.visible = value;
    }
    if let Ok(value) = env.get::<bool>("enabled") {
        visual.enabled = value;
    }
    if let Ok(value) = env.get::<i64>("layer") {
        visual.layer = value.max(1) as u32;
        visual.layer_set = true;
    }
    if let Ok(Some(presence)) = env.get::<Option<String>>("presence")
        && let Some(presence) = UiPresence::parse(&presence)
    {
        visual.presence = presence;
    }
    visual.background_color = color_from_env(env, "background_color", visual.background_color);
    visual.border_color = color_from_env(env, "border_color", visual.border_color);
    if let Ok(value) = env.get::<f32>("border_width")
        && value.is_finite()
    {
        visual.border_width = value.max(0.0);
    }
    if let Ok(value) = env.get::<f32>("corner_radius")
        && value.is_finite()
    {
        visual.corner_radius = value.max(0.0);
    }
    visual.texture = text_from_env(env, "texture");
    visual.tint_color = color_from_env(env, "tint_color", visual.tint_color);
    visual.text = env.get::<String>("text").unwrap_or_default();
    visual.text_key = text_from_env(env, "text_key");
    if let Ok(value) = env.get::<f32>("font_size")
        && value.is_finite()
        && value > 0.0
    {
        visual.font_size = value;
    }
    visual.color = color_from_env(env, "color", visual.color);
    if let Ok(Some(alignment)) = env.get::<Option<String>>("alignment")
        && let Some(alignment) = UiAlignment::parse(&alignment)
    {
        visual.alignment = alignment;
    }
    if let Ok(value) = env.get::<Value>("anchor")
        && let Ok(anchor) = read_anchor(&value)
    {
        visual.anchor = anchor;
    }
    if let Ok(value) = env.get::<Value>("dock")
        && let Ok(dock) = read_dock(&value)
    {
        visual.dock = dock;
    }
    if let Ok(value) = env.get::<bool>("tab_stop") {
        visual.tab_stop = Some(value);
    }
    if let Ok(value) = env.get::<i64>("tab_index") {
        visual.tab_index = value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    }
    if let Ok(value) = env.get::<bool>("focused") {
        visual.focused = value;
    }
    if let Ok(value) = env.get::<bool>("clip_children") {
        visual.clip_children = value;
    }
    visual.transform = read_ui_transform(env);
    Some(visual)
}

/// `entity.ui`: presencia, capa y propiedades visuales. Para la propia entidad
/// UI lee y escribe sus globales reservadas; para otra entidad es de solo
/// lectura (foto del mundo).
fn ui_table(
    lua: &Lua,
    state: Rc<RefCell<CallState>>,
    entity: u64,
    caller: Rc<ScriptShared>,
) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    let metatable = lua.create_table()?;
    let read_state = state.clone();
    let read_caller = caller.clone();
    metatable.set(
        "__index",
        lua.create_function(move |_lua, (_this, key): (Table, String)| {
            if entity == read_caller.entity {
                // El foco lo gestiona el host (Tab/clic/Lua): la foto de la
                // llamada es la fuente de verdad, no el global del script.
                if key == "focused" {
                    let focused = read_state
                        .borrow()
                        .entity(entity)
                        .and_then(|entry| entry.ui)
                        .map(|ui| ui.focused)
                        .unwrap_or(false);
                    return Ok(Value::Boolean(focused));
                }
                if let Ok(value) = read_caller.env.get::<Value>(key.as_str())
                    && !matches!(value, Value::Nil)
                {
                    return Ok(value);
                }
            }
            let current = read_state
                .borrow()
                .entity(entity)
                .and_then(|e| e.ui)
                .unwrap_or_default();
            Ok(match key.as_str() {
                "visible" => Value::Boolean(current.visible),
                "enabled" => Value::Boolean(current.enabled),
                "layer" => Value::Integer(i64::from(current.layer)),
                "presence" => {
                    Value::String(read_caller.lua.create_string(current.presence.as_str())?)
                }
                "focused" => Value::Boolean(current.focused),
                "tab_stop" => Value::Boolean(current.tab_stop),
                "tab_index" => Value::Integer(i64::from(current.tab_index)),
                "clip_children" => Value::Boolean(current.clip_children),
                "anchor" => anchor_to_lua(&read_caller.lua, current.anchor)?,
                "dock" => Value::String(read_caller.lua.create_string(current.dock.as_str())?),
                // El resto de propiedades visuales solo existen en el script
                // dueño de la entidad UI.
                _ => Value::Nil,
            })
        })?,
    )?;
    let write_state = state;
    let write_caller = caller;
    metatable.set(
        "__newindex",
        lua.create_function(move |_, (_this, key, value): (Table, String, Value)| {
            if entity != write_caller.entity {
                return Err(mlua::Error::runtime(
                    "entity.ui de otra entidad es de solo lectura: solo la propia UI se escribe",
                ));
            }
            let normalized = match key.as_str() {
                "visible" | "enabled" => Value::Boolean(value_as_bool(&value)?),
                "layer" => {
                    let layer = value_as_f32(&value)?.max(1.0).round() as u32;
                    write_state
                        .borrow_mut()
                        .commands
                        .push(HostCommand::SetUiLayer { entity, layer });
                    Value::Integer(i64::from(layer))
                }
                "presence" => {
                    let Value::String(text) = &value else {
                        return Err(mlua::Error::runtime(
                            "entity.ui.presence espera \"incidental\" o \"diegetic\"",
                        ));
                    };
                    let text = text.to_string_lossy().to_string();
                    let presence = UiPresence::parse(&text).ok_or_else(|| {
                        mlua::Error::runtime(
                            "entity.ui.presence espera \"incidental\" o \"diegetic\"",
                        )
                    })?;
                    write_state
                        .borrow_mut()
                        .commands
                        .push(HostCommand::SetUiPresence { entity, presence });
                    Value::String(write_caller.lua.create_string(&text)?)
                }
                "background_color" | "border_color" | "tint_color" | "color" => {
                    let current = color_from_env(
                        &write_caller.env,
                        key.as_str(),
                        color_default(key.as_str()),
                    );
                    let color = read_color(&value, current)?;
                    Value::Table(color_table(&write_caller.lua, color)?)
                }
                "border_width" | "corner_radius" | "font_size" => {
                    let number = value_as_f32(&value)?;
                    if !number.is_finite() {
                        return Err(mlua::Error::runtime(format!(
                            "entity.ui.{key} espera un número finito"
                        )));
                    }
                    let number = if key == "font_size" {
                        number.max(1.0)
                    } else {
                        number.max(0.0)
                    };
                    Value::Number(f64::from(number))
                }
                "texture" | "text" | "text_key" => match value {
                    Value::String(text) => Value::String(text),
                    Value::Nil => Value::String(write_caller.lua.create_string("")?),
                    other => {
                        return Err(mlua::Error::runtime(format!(
                            "entity.ui.{key} espera texto, llegó {}",
                            other.type_name()
                        )));
                    }
                },
                "alignment" => {
                    let Value::String(text) = &value else {
                        return Err(mlua::Error::runtime(
                            "entity.ui.alignment espera \"left\", \"center\" o \"right\"",
                        ));
                    };
                    let text = text.to_string_lossy().to_string();
                    if UiAlignment::parse(&text).is_none() {
                        return Err(mlua::Error::runtime(
                            "entity.ui.alignment espera \"left\", \"center\" o \"right\"",
                        ));
                    }
                    Value::String(write_caller.lua.create_string(&text)?)
                }
                "anchor" => {
                    let anchor = read_anchor(&value)?;
                    write_state
                        .borrow_mut()
                        .commands
                        .push(HostCommand::SetUiAnchor { entity, anchor });
                    anchor_to_lua(&write_caller.lua, anchor)?
                }
                "dock" => {
                    let dock = read_dock(&value)?;
                    write_state
                        .borrow_mut()
                        .commands
                        .push(HostCommand::SetUiDock { entity, dock });
                    Value::String(write_caller.lua.create_string(dock.as_str())?)
                }
                "tab_stop" => {
                    let tab_stop = value_as_bool(&value)?;
                    write_state
                        .borrow_mut()
                        .commands
                        .push(HostCommand::SetUiTabStop { entity, tab_stop });
                    Value::Boolean(tab_stop)
                }
                "tab_index" => {
                    let tab_index = value_as_f32(&value)?
                        .round()
                        .clamp(i32::MIN as f32, i32::MAX as f32)
                        as i32;
                    write_state
                        .borrow_mut()
                        .commands
                        .push(HostCommand::SetUiTabIndex { entity, tab_index });
                    Value::Integer(i64::from(tab_index))
                }
                "clip_children" => {
                    let clip_children = value_as_bool(&value)?;
                    write_state
                        .borrow_mut()
                        .commands
                        .push(HostCommand::SetUiClipChildren {
                            entity,
                            clip_children,
                        });
                    Value::Boolean(clip_children)
                }
                "focused" => {
                    let focused = value_as_bool(&value)?;
                    write_state
                        .borrow_mut()
                        .commands
                        .push(HostCommand::SetUiFocus { entity, focused });
                    Value::Boolean(focused)
                }
                other => {
                    return Err(mlua::Error::runtime(format!(
                        "entity.ui no tiene el campo {other}"
                    )));
                }
            };
            write_caller.env.set(key.as_str(), normalized)?;
            // La foto de la llamada refleja el cambio para lecturas posteriores.
            if let Some(entry) = write_state.borrow_mut().entity_mut(entity) {
                let visual = read_ui_visual(&write_caller.env).unwrap_or_default();
                entry.ui = Some(UiState {
                    presence: visual.presence,
                    layer: visual.layer,
                    visible: visual.visible,
                    enabled: visual.enabled,
                    focused: visual.focused,
                    tab_stop: visual.tab_stop.unwrap_or(false),
                    tab_index: visual.tab_index,
                    anchor: visual.anchor,
                    dock: visual.dock,
                    clip_children: visual.clip_children,
                });
            }
            Ok(())
        })?,
    )?;
    table.set_metatable(Some(metatable))?;
    Ok(table)
}

/// Campo del Transform2D que se comporta como vector `{x, y}`.
#[derive(Debug, Clone, Copy)]
enum Transform2DField {
    Position,
    Size,
}

impl Transform2DField {
    fn read(self, transform: &Transform2DState) -> [f32; 2] {
        match self {
            Transform2DField::Position => transform.position,
            Transform2DField::Size => transform.size,
        }
    }

    fn write(self, transform: &mut Transform2DState, values: [f32; 2]) {
        match self {
            Transform2DField::Position => transform.position = values,
            Transform2DField::Size => transform.size = values,
        }
    }
}

/// Campo con forma de vector 3D del Transform2D diegético.
#[derive(Debug, Clone, Copy)]
enum Transform2DVec3Field {
    Position3D,
    Rotation3D,
}

impl Transform2DVec3Field {
    fn read(self, transform: &Transform2DState) -> [f32; 3] {
        match self {
            Transform2DVec3Field::Position3D => [
                transform.position[0],
                transform.position[1],
                transform.position_z,
            ],
            Transform2DVec3Field::Rotation3D => transform.rotation_3d,
        }
    }

    fn write(self, transform: &mut Transform2DState, values: [f32; 3]) {
        match self {
            Transform2DVec3Field::Position3D => {
                transform.position = [values[0], values[1]];
                transform.position_z = values[2];
            }
            Transform2DVec3Field::Rotation3D => transform.rotation_3d = values,
        }
    }
}

/// Proxy `{x, y, z}` de position_3d/rotation_3d de Transform2D.
fn vec3_transform_proxy(
    lua: &Lua,
    state: Rc<RefCell<CallState>>,
    entity: u64,
    field: Transform2DVec3Field,
) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    let metatable = lua.create_table()?;
    let index_state = state.clone();
    metatable.set(
        "__index",
        lua.create_function(move |_, (_this, axis): (Table, String)| {
            let index = match axis.as_str() {
                "x" => 0,
                "y" => 1,
                "z" => 2,
                other => {
                    return Err(mlua::Error::runtime(format!(
                        "el vector 3D no tiene el eje {other} (usa x, y o z)"
                    )));
                }
            };
            let value = index_state
                .borrow()
                .entity(entity)
                .and_then(|e| e.transform2d)
                .map(|transform| field.read(&transform)[index])
                .unwrap_or(0.0);
            Ok(Value::Number(f64::from(value)))
        })?,
    )?;
    let newindex_state = state;
    metatable.set(
        "__newindex",
        lua.create_function(move |_, (_this, axis, value): (Table, String, f32)| {
            let index = match axis.as_str() {
                "x" => 0,
                "y" => 1,
                "z" => 2,
                other => {
                    return Err(mlua::Error::runtime(format!(
                        "el vector 3D no tiene el eje {other} (usa x, y o z)"
                    )));
                }
            };
            let mut transform = newindex_state
                .borrow()
                .entity(entity)
                .and_then(|e| e.transform2d)
                .unwrap_or_default();
            let mut values = field.read(&transform);
            values[index] = value;
            field.write(&mut transform, values);
            write_transform2d(&newindex_state, entity, transform);
            Ok(())
        })?,
    )?;
    table.set_metatable(Some(metatable))?;
    Ok(table)
}

/// Aplica un Transform2D nuevo a la foto de la llamada y pide al anfitrión
/// que lo escriba en el mundo.
fn write_transform2d(state: &Rc<RefCell<CallState>>, entity: u64, transform: Transform2DState) {
    let mut state = state.borrow_mut();
    if let Some(entry) = state.entity_mut(entity) {
        entry.transform2d = Some(transform);
    }
    state
        .commands
        .push(HostCommand::SetTransform2D { entity, transform });
}

/// Lee una tabla parcial `{x, y}` de un vector 2D.
fn read_partial_vec2(value: &Value) -> mlua::Result<[Option<f32>; 2]> {
    let Value::Table(table) = value else {
        return Err(mlua::Error::runtime(format!(
            "se esperaba un vector {{x, y}}, llegó {}",
            value.type_name()
        )));
    };
    Ok([
        table.get::<Option<f32>>("x")?,
        table.get::<Option<f32>>("y")?,
    ])
}

/// Lee una tabla parcial `{x, y, z}` de un vector 3D.
fn read_partial_vec3(value: &Value) -> mlua::Result<[Option<f32>; 3]> {
    let Value::Table(table) = value else {
        return Err(mlua::Error::runtime(format!(
            "se esperaba un vector {{x, y, z}}, llegó {}",
            value.type_name()
        )));
    };
    Ok([
        table.get::<Option<f32>>("x")?,
        table.get::<Option<f32>>("y")?,
        table.get::<Option<f32>>("z")?,
    ])
}

/// Proxy `{ x, y }` de position/size de Transform2D.
fn vec2_proxy(
    lua: &Lua,
    state: Rc<RefCell<CallState>>,
    entity: u64,
    field: Transform2DField,
) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    let metatable = lua.create_table()?;
    let index_state = state.clone();
    metatable.set(
        "__index",
        lua.create_function(move |_, (_this, axis): (Table, String)| {
            let index = match axis.as_str() {
                "x" => Some(0),
                "y" => Some(1),
                "z" if matches!(field, Transform2DField::Position) => None,
                other => {
                    return Err(mlua::Error::runtime(format!(
                        "el vector 2D no tiene el eje {other} (usa x o y)"
                    )));
                }
            };
            let value = index_state
                .borrow()
                .entity(entity)
                .and_then(|e| e.transform2d)
                .map(|transform| match index {
                    Some(index) => field.read(&transform)[index],
                    None => transform.position_z,
                })
                .unwrap_or(0.0);
            Ok(Value::Number(f64::from(value)))
        })?,
    )?;
    let newindex_state = state;
    metatable.set(
        "__newindex",
        lua.create_function(move |_, (_this, axis, value): (Table, String, f32)| {
            let index = match axis.as_str() {
                "x" => 0,
                "y" => 1,
                "z" if matches!(field, Transform2DField::Position) => {
                    let mut transform = newindex_state
                        .borrow()
                        .entity(entity)
                        .and_then(|e| e.transform2d)
                        .unwrap_or_default();
                    transform.position_z = value;
                    write_transform2d(&newindex_state, entity, transform);
                    return Ok(());
                }
                other => {
                    return Err(mlua::Error::runtime(format!(
                        "el vector 2D no tiene el eje {other} (usa x o y)"
                    )));
                }
            };
            let mut transform = newindex_state
                .borrow()
                .entity(entity)
                .and_then(|e| e.transform2d)
                .unwrap_or_default();
            let mut values = field.read(&transform);
            values[index] = value;
            field.write(&mut transform, values);
            write_transform2d(&newindex_state, entity, transform);
            Ok(())
        })?,
    )?;
    table.set_metatable(Some(metatable))?;
    Ok(table)
}

/// `entity.transform2d`: posición, tamaño y rotación del componente 2D.
fn transform2d_table(lua: &Lua, state: Rc<RefCell<CallState>>, entity: u64) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    let metatable = lua.create_table()?;
    let read_state = state.clone();
    metatable.set(
        "__index",
        lua.create_function(
            move |lua, (_this, key): (Table, String)| match key.as_str() {
                "position" => Ok(Value::Table(vec2_proxy(
                    lua,
                    read_state.clone(),
                    entity,
                    Transform2DField::Position,
                )?)),
                "size" => Ok(Value::Table(vec2_proxy(
                    lua,
                    read_state.clone(),
                    entity,
                    Transform2DField::Size,
                )?)),
                "position_3d" => Ok(Value::Table(vec3_transform_proxy(
                    lua,
                    read_state.clone(),
                    entity,
                    Transform2DVec3Field::Position3D,
                )?)),
                "rotation_3d" => Ok(Value::Table(vec3_transform_proxy(
                    lua,
                    read_state.clone(),
                    entity,
                    Transform2DVec3Field::Rotation3D,
                )?)),
                "rotation" => Ok(Value::Number(
                    read_state
                        .borrow()
                        .entity(entity)
                        .and_then(|e| e.transform2d)
                        .map(|transform| transform.rotation)
                        .unwrap_or(0.0) as f64,
                )),
                "plane" => {
                    let plane = read_state
                        .borrow()
                        .entity(entity)
                        .and_then(|e| e.transform2d)
                        .map(|transform| transform.plane)
                        .unwrap_or_default();
                    Ok(Value::String(lua.create_string(plane.as_str())?))
                }
                other => Err(mlua::Error::runtime(format!(
                    "entity.transform2d no tiene el campo {other} (usa position, position_3d, size, rotation, rotation_3d o plane)"
                ))),
            },
        )?,
    )?;
    let write_state = state;
    metatable.set(
        "__newindex",
        lua.create_function(move |_, (_this, key, value): (Table, String, Value)| {
            let mut transform = write_state
                .borrow()
                .entity(entity)
                .and_then(|e| e.transform2d)
                .unwrap_or_default();
            match key.as_str() {
                "position" | "size" => {
                    let partial = read_partial_vec2(&value)?;
                    let field = if key == "position" {
                        Transform2DField::Position
                    } else {
                        Transform2DField::Size
                    };
                    let mut values = field.read(&transform);
                    for (axis, value) in partial.iter().enumerate() {
                        if let Some(value) = value {
                            values[axis] = *value;
                        }
                    }
                    field.write(&mut transform, values);
                }
                "rotation" => transform.rotation = value_as_f32(&value)?,
                "position_3d" | "rotation_3d" => {
                    let partial = read_partial_vec3(&value)?;
                    let field = if key == "position_3d" {
                        Transform2DVec3Field::Position3D
                    } else {
                        Transform2DVec3Field::Rotation3D
                    };
                    let mut values = field.read(&transform);
                    for (axis, value) in partial.iter().enumerate() {
                        if let Some(value) = value {
                            values[axis] = *value;
                        }
                    }
                    field.write(&mut transform, values);
                }
                "plane" => {
                    let text = match &value {
                        Value::String(s) => s
                            .to_str()
                            .map_err(|err| mlua::Error::runtime(format!("{err}")))?
                            .to_string(),
                        _ => {
                            return Err(mlua::Error::runtime(format!(
                                "se esperaba un string para plane, llegó {}",
                                value.type_name()
                            )))
                        }
                    };
                    let plane = UiPlane::parse(&text).ok_or_else(|| {
                        mlua::Error::runtime(format!(
                            "plano desconocido {text} (usa xy, xz o zy)"
                        ))
                    })?;
                    transform.plane = plane;
                    let mut state = write_state.borrow_mut();
                    if let Some(entry) = state.entity_mut(entity) {
                        entry.transform2d = Some(transform);
                    }
                    state
                        .commands
                        .push(HostCommand::SetTransform2DPlane { entity, plane });
                    return Ok(());
                }
                other => {
                    return Err(mlua::Error::runtime(format!(
                        "entity.transform2d no tiene el campo {other} (usa position, position_3d, size, rotation, rotation_3d o plane)"
                    )));
                }
            }
            write_transform2d(&write_state, entity, transform);
            Ok(())
        })?,
    )?;
    table.set_metatable(Some(metatable))?;
    Ok(table)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// D129: los colores aceptan tabla posicional y por claves, con 4
    /// componentes (o 3 = opaco sobre transparente) y parciales que conservan
    /// el resto.
    #[test]
    fn colors_accept_positional_and_keyed_tables() {
        let lua = Lua::new();
        let eval = |source: &str| lua.load(source).eval::<Value>().unwrap();
        assert_eq!(
            read_color(&eval("return { 0.14, 0.18, 0.28, 0.92 }"), [0.0; 4]).unwrap(),
            [0.14, 0.18, 0.28, 0.92]
        );
        assert_eq!(
            read_color(
                &eval("return { r = 0.1, g = 0.2, b = 0.3, a = 0.4 }"),
                [0.0; 4]
            )
            .unwrap(),
            [0.1, 0.2, 0.3, 0.4]
        );
        assert_eq!(
            read_color(&eval("return { 1, 0, 0 }"), [0.0; 4]).unwrap(),
            [1.0, 0.0, 0.0, 1.0],
            "tres componentes sobre transparente = opaco"
        );
        assert_eq!(
            read_color(&eval("return { 1, 0, 0 }"), [0.0, 0.0, 0.0, 0.5]).unwrap(),
            [1.0, 0.0, 0.0, 0.5],
            "un alfa previo distinto de cero se conserva"
        );
        assert_eq!(
            read_color(&eval("return { g = 0.5 }"), [0.1, 0.1, 0.1, 0.7]).unwrap(),
            [0.1, 0.5, 0.1, 0.7],
            "parcial conserva lo no dado"
        );
    }

    /// D129: una tabla RGB parcial (1, 2 o 3 canales sin `a`) sobre un color
    /// transparente por defecto sale opaca; `{ a = 0 }` explícito sigue
    /// siendo transparente y `{}` no toca el default.
    #[test]
    fn partial_rgb_tables_default_to_opaque() {
        let lua = Lua::new();
        let eval = |source: &str| lua.load(source).eval::<Value>().unwrap();
        let transparent = [0.0; 4];
        assert_eq!(
            read_color(&eval("return { r = 0.25 }"), transparent).unwrap(),
            [0.25, 0.0, 0.0, 1.0],
            "un canal RGB sin alfa sobre transparente = opaco"
        );
        assert_eq!(
            read_color(&eval("return { 0.25 }"), transparent).unwrap(),
            [0.25, 0.0, 0.0, 1.0],
            "un canal posicional sin alfa sobre transparente = opaco"
        );
        assert_eq!(
            read_color(&eval("return { r = 1, g = 0.5 }"), transparent).unwrap(),
            [1.0, 0.5, 0.0, 1.0],
            "dos canales por clave sin alfa = opaco"
        );
        assert_eq!(
            read_color(&eval("return { 1, 0.5 }"), transparent).unwrap(),
            [1.0, 0.5, 0.0, 1.0],
            "dos canales posicionales sin alfa = opaco"
        );
        assert_eq!(
            read_color(&eval("return { r = 1, g = 0.5, b = 0.25 }"), transparent).unwrap(),
            [1.0, 0.5, 0.25, 1.0],
            "tres canales por clave sin alfa = opaco"
        );
        assert_eq!(
            read_color(&eval("return { 1, 0.5, 0.25 }"), transparent).unwrap(),
            [1.0, 0.5, 0.25, 1.0],
            "tres canales posicionales sin alfa = opaco"
        );
        assert_eq!(
            read_color(&eval("return { r = 1, g = 0.5, a = 0.5 }"), transparent).unwrap(),
            [1.0, 0.5, 0.0, 0.5],
            "alfa explícito 0.5 se respeta"
        );
        assert_eq!(
            read_color(&eval("return { r = 1, a = 0 }"), transparent).unwrap(),
            [1.0, 0.0, 0.0, 0.0],
            "alfa explícito 0 se respeta"
        );
        assert_eq!(
            read_color(&eval("return { 1, 0, 0, 0 }"), transparent).unwrap(),
            [1.0, 0.0, 0.0, 0.0],
            "alfa posicional explícito 0 se respeta"
        );
        assert_eq!(
            read_color(&eval("return {}"), transparent).unwrap(),
            transparent,
            "tabla vacía conserva el default transparente"
        );
        assert_eq!(
            read_color(&eval("return {}"), [0.1, 0.2, 0.3, 0.7]).unwrap(),
            [0.1, 0.2, 0.3, 0.7],
            "tabla vacía conserva el default con alfa"
        );
        assert_eq!(
            read_color(&eval("return { r = 0.9 }"), [0.1, 0.2, 0.3, 0.5]).unwrap(),
            [0.9, 0.2, 0.3, 0.5],
            "parcial conserva un alfa previo distinto de cero"
        );
        assert_eq!(
            read_color(&eval("return { r = 0.9 }"), [1.0, 1.0, 1.0, 1.0]).unwrap(),
            [0.9, 1.0, 1.0, 1.0],
            "parcial sobre default opaco sigue opaco"
        );
    }

    /// Capturador de WARN con `with_default` + `Layer`, como en `gn-assets`.
    fn captured_warns<T>(f: impl FnOnce() -> T) -> (T, Vec<String>) {
        use std::fmt::Debug;
        use std::sync::{Arc, Mutex};
        use tracing::{Event, Level, Subscriber};
        use tracing_subscriber::layer::{Context, Layer, SubscriberExt};

        #[derive(Clone, Default)]
        struct WarnCapture(Arc<Mutex<Vec<String>>>);

        struct MsgVisitor(String);

        impl tracing::field::Visit for MsgVisitor {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn Debug) {
                if field.name() == "message" {
                    self.0 = format!("{value:?}");
                }
            }
        }

        impl<S: Subscriber> Layer<S> for WarnCapture {
            fn on_event(&self, event: &Event, _ctx: Context<S>) {
                if *event.metadata().level() == Level::WARN {
                    let mut visitor = MsgVisitor(String::new());
                    event.record(&mut visitor);
                    self.0.lock().unwrap().push(visitor.0);
                }
            }
        }

        let capture = WarnCapture::default();
        let subscriber = tracing_subscriber::registry().with(capture.clone());
        let value = tracing::subscriber::with_default(subscriber, f);
        let messages = capture.0.lock().unwrap().clone();
        (value, messages)
    }

    /// D129: `color_from_env` avisa y conserva el default si el global no es
    /// una tabla de color válida.
    #[test]
    fn color_from_env_warns_when_the_value_is_not_a_table() {
        let lua = Lua::new();
        let env = lua.create_table().unwrap();
        env.set("background_color", "rojo").unwrap();
        env.set("border_color", 7).unwrap();
        let default = [0.1, 0.2, 0.3, 0.4];
        let (background, warns) =
            captured_warns(|| color_from_env(&env, "background_color", default));
        assert_eq!(background, default, "un valor inválido usa el default");
        assert_eq!(warns.len(), 1, "exactamente un WARN: {warns:?}");
        assert!(
            warns[0].contains("background_color"),
            "el aviso nombra la propiedad: {}",
            warns[0]
        );
        let (border, warns) = captured_warns(|| color_from_env(&env, "border_color", default));
        assert_eq!(border, default);
        assert_eq!(warns.len(), 1, "exactamente un WARN: {warns:?}");
        assert!(warns[0].contains("border_color"), "{}", warns[0]);

        // Un color válido no avisa.
        env.set("tint_color", lua.create_table().unwrap()).unwrap();
        let (tint, warns) = captured_warns(|| color_from_env(&env, "tint_color", [1.0; 4]));
        assert_eq!(tint, [1.0; 4]);
        assert!(
            warns.is_empty(),
            "sin aviso para una tabla válida: {warns:?}"
        );

        // Una propiedad ausente (nil) usa el default sin avisar.
        let (color, warns) = captured_warns(|| color_from_env(&env, "color", default));
        assert_eq!(color, default);
        assert!(
            warns.is_empty(),
            "sin aviso para una propiedad ausente: {warns:?}"
        );
    }

    #[test]
    fn key_names_normalize_to_canonical_forms() {
        assert_eq!(normalize_key("w"), "W");
        assert_eq!(normalize_key("7"), "7");
        assert_eq!(normalize_key("space"), "Space");
        assert_eq!(normalize_key("arrowup"), "Up");
        assert_eq!(normalize_key("ShiftLeft"), "Shift");
        assert_eq!(normalize_key("ctrl"), "Control");
        assert_eq!(normalize_key("enter"), "Enter");
    }
}
