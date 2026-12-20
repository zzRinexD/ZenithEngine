//! API que ve un script de usuario: `entity`, `physics`, `input`, `world`,
//! `time` y `log`.
//!
//! Todo se construye una vez por instancia con cierres que comparten el
//! [`CallState`] de la llamada en curso: leer campos consulta la foto del
//! anfitrión y escribir campos o llamar métodos apila [`HostCommand`]s que
//! el anfitrión aplica después. Nada del mundo real se muta desde Lua.

use std::{cell::RefCell, rc::Rc};

use mlua::{Lua, Table, Value};

use crate::{CallState, HostCommand, LogLevel, ScriptValue};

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
    entity: u64,
    script: &str,
) -> mlua::Result<()> {
    // Los globales estándar (math, string, table, pairs...) siguen
    // accesibles por la metatabla, sin copiarlos en el entorno.
    let globals = lua.globals();
    let metatable = lua.create_table()?;
    metatable.set("__index", globals)?;
    env.set_metatable(Some(metatable))?;

    env.set("entity", entity_table(lua, state.clone(), entity)?)?;
    env.set("physics", physics_table(lua, state.clone(), entity)?)?;
    env.set("input", input_table(lua, state.clone())?)?;
    env.set("world", world_table(lua, state.clone())?)?;
    env.set("time", time_table(lua, state.clone())?)?;
    env.set("log", log_table(lua, state.clone(), script.to_string())?)?;
    env.set("audio", audio_table(lua, state.clone())?)?;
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
}

impl VectorField {
    /// Valor actual del campo en la foto.
    fn read(self, entity: &crate::EntityState) -> [f32; 3] {
        match self {
            VectorField::Position => entity.position,
            VectorField::Rotation => entity.rotation,
            VectorField::Scale => entity.scale,
        }
    }

    /// Orden que escribe el vector completo.
    fn command(self, entity: u64, vector: [f32; 3]) -> HostCommand {
        match self {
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
        }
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
            let command = field.command(entity, vector);
            let mut state = write_state.borrow_mut();
            if let Some(entry) = state.entity_mut(entity) {
                match field {
                    VectorField::Position => entry.position = vector,
                    VectorField::Rotation => entry.rotation = vector,
                    VectorField::Scale => entry.scale = vector,
                }
            }
            state.commands.push(command);
            Ok(())
        })?,
    )?;
    table.set_metatable(Some(metatable))?;
    Ok(table)
}

/// Tabla `entity` de una entidad (la propia o una devuelta por `world.find`).
fn entity_table(lua: &Lua, state: Rc<RefCell<CallState>>, entity: u64) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    let metatable = lua.create_table()?;
    let index_state = state.clone();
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
                "position" => Ok(Value::Table(vector_proxy(
                    lua,
                    index_state.clone(),
                    entity,
                    VectorField::Position,
                )?)),
                "rotation" => Ok(Value::Table(vector_proxy(
                    lua,
                    index_state.clone(),
                    entity,
                    VectorField::Rotation,
                )?)),
                "scale" => Ok(Value::Table(vector_proxy(
                    lua,
                    index_state.clone(),
                    entity,
                    VectorField::Scale,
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
                "position" | "rotation" | "scale" => {
                    let field = match key.as_str() {
                        "position" => VectorField::Position,
                        "rotation" => VectorField::Rotation,
                        _ => VectorField::Scale,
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
                    let mut state = newindex_state.borrow_mut();
                    if let Some(entry) = state.entity_mut(entity) {
                        match field {
                            VectorField::Position => entry.position = vector,
                            VectorField::Rotation => entry.rotation = vector,
                            VectorField::Scale => entry.scale = vector,
                        }
                    }
                    state.commands.push(field.command(entity, vector));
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
    "name, position, rotation, scale"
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
    table.set(
        "is_mouse_button_down",
        lua.create_function(move |_, button: String| {
            let button = normalize_mouse_button(&button);
            Ok(state.borrow().input.mouse_buttons_down.contains(&button))
        })?,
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
fn world_table(lua: &Lua, state: Rc<RefCell<CallState>>) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    table.set(
        "find",
        lua.create_function(move |lua, name: String| {
            let found = state.borrow().entity_by_name(&name);
            match found {
                Some(entity) => Ok(Value::Table(entity_table(lua, state.clone(), entity)?)),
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

#[cfg(test)]
mod tests {
    use super::*;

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
