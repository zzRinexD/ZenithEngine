//! Detección automática de variables públicas de un script.
//!
//! Ejecuta el nivel superior del `.lua` en una máquina de Lua aislada (sin
//! la API real: `entity`, `input`... son tablas inertes) y recoge las
//! globales simples que define: number, boolean y string. Funciones,
//! tablas, las API del motor y todo lo que empiece por `_` se ignoran.

use mlua::{Lua, Table, Value};

use crate::{PublicVar, RESERVED_GLOBALS, ScriptError, ScriptValue};

/// Tope de instrucciones de la inspección: un script con un bucle infinito
/// en el nivel superior devuelve error en vez de colgar el editor.
const DETECT_INSTRUCTION_LIMIT: u32 = 1_000_000;

/// Ejecuta el script en un entorno aislado y devuelve sus variables
/// públicas, en el orden en que aparecen en el fuente.
pub fn detect_public_vars(source: &str) -> Result<Vec<PublicVar>, ScriptError> {
    let lua = Lua::new();
    super::api::sandbox(&lua);
    let env = lua
        .create_table()
        .map_err(|error| ScriptError::Lua(error.to_string()))?;
    install_stubs(&lua, &env).map_err(|error| ScriptError::Lua(error.to_string()))?;
    let _ = lua.set_hook(
        mlua::HookTriggers::new().every_nth_instruction(DETECT_INSTRUCTION_LIMIT),
        |_lua, _debug| {
            Err(mlua::Error::runtime(
                "límite de instrucciones excedido al inspeccionar el script",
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

    let mut vars = Vec::new();
    for pair in env.pairs::<String, Value>() {
        let (name, value) = pair.map_err(|error| ScriptError::Lua(error.to_string()))?;
        if name.starts_with('_') || RESERVED_GLOBALS.contains(&name.as_str()) {
            continue;
        }
        let default = match value {
            Value::Number(number) => ScriptValue::Number(number),
            // Lua 5.4 distingue enteros: `velocidad = 5` llega como entero.
            Value::Integer(integer) => ScriptValue::Number(integer as f64),
            Value::Boolean(boolean) => ScriptValue::Boolean(boolean),
            Value::String(text) => ScriptValue::String(text.to_string_lossy()),
            // Funciones, tablas y el resto no son variables editables.
            _ => continue,
        };
        vars.push(PublicVar { name, default });
    }
    // Orden de aparición en el fuente (la tabla de Lua no conserva orden);
    // las que no se encuentran en el texto quedan al final por nombre.
    vars.sort_by(|a, b| {
        let position_a = source.find(&a.name).unwrap_or(usize::MAX);
        let position_b = source.find(&b.name).unwrap_or(usize::MAX);
        position_a
            .cmp(&position_b)
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(vars)
}

/// API inerte para que el nivel superior de un script normal no falle al
/// inspeccionarlo: métodos vacíos y campos neutros.
pub(crate) fn install_stubs(lua: &Lua, env: &Table) -> mlua::Result<()> {
    let noop = || lua.create_function(|_, _: mlua::MultiValue| Ok(mlua::MultiValue::new()));

    let entity = lua.create_table()?;
    for method in ["translate", "rotate"] {
        entity.set(method, noop()?)?;
    }
    for field in ["position", "rotation", "scale"] {
        let vector = lua.create_table()?;
        vector.set("x", 0.0)?;
        vector.set("y", 0.0)?;
        vector.set("z", 0.0)?;
        entity.set(field, vector)?;
    }
    entity.set("name", "")?;
    // Sub-tablas de componentes inertes: el nivel superior puede leerlas o
    // escribirlas sin fallar al inspeccionar (la API real las expone en Play).
    for component in ["collider", "light", "physics"] {
        let table = lua.create_table()?;
        for field in ["offset", "scale", "color"] {
            let vector = lua.create_table()?;
            for axis in ["x", "y", "z", "r", "g", "b"] {
                vector.set(axis, 0.0)?;
            }
            table.set(field, vector)?;
        }
        for field in ["is_trigger", "use_gravity", "pushable"] {
            table.set(field, false)?;
        }
        for field in ["intensity", "range", "mass"] {
            table.set(field, 0.0)?;
        }
        entity.set(component, table)?;
    }
    // Sub-tablas 2D inertes (D131): el script puede leerlas o escribirlas en
    // su nivel superior sin fallar al previsualizar.
    let ui = lua.create_table()?;
    for field in ["presence", "text", "text_key", "texture", "alignment"] {
        ui.set(field, "")?;
    }
    ui.set("layer", 1)?;
    for field in ["visible", "enabled"] {
        ui.set(field, true)?;
    }
    for field in ["background_color", "border_color", "tint_color", "color"] {
        let color = lua.create_table()?;
        for channel in ["r", "g", "b", "a"] {
            color.set(channel, 1.0)?;
        }
        ui.set(field, color)?;
    }
    for field in ["border_width", "corner_radius", "font_size"] {
        ui.set(field, 0.0)?;
    }
    entity.set("ui", ui)?;
    let transform2d = lua.create_table()?;
    for field in ["position", "size"] {
        let vector = lua.create_table()?;
        vector.set("x", 0.0)?;
        vector.set("y", 0.0)?;
        transform2d.set(field, vector)?;
    }
    transform2d.set("rotation", 0.0)?;
    entity.set("transform2d", transform2d)?;
    env.set("entity", entity)?;

    let physics = lua.create_table()?;
    for method in ["set_velocity", "apply_impulse", "apply_force"] {
        physics.set(method, noop()?)?;
    }
    physics.set("get_velocity", noop()?)?;
    env.set("physics", physics)?;

    let input = lua.create_table()?;
    for method in ["is_key_down", "is_key_just_pressed"] {
        input.set(method, noop()?)?;
    }
    input.set("get_axis", noop()?)?;
    input.set("mouse_delta", noop()?)?;
    input.set("is_mouse_button_down", noop()?)?;
    env.set("input", input)?;

    let world = lua.create_table()?;
    world.set("find", noop()?)?;
    env.set("world", world)?;

    let time = lua.create_table()?;
    time.set("delta", 0.0)?;
    time.set("elapsed", 0.0)?;
    env.set("time", time)?;

    let log = lua.create_table()?;
    for method in ["info", "warn", "error"] {
        log.set(method, noop()?)?;
    }
    env.set("log", log)?;
    // `isolation(level)` y `reach(level)` del nivel superior no deben fallar
    // al inspeccionar.
    env.set("isolation", noop()?)?;
    env.set("reach", noop()?)?;
    let game = lua.create_table()?;
    game.set("quit", noop()?)?;
    env.set("game", game)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_simple_globals_in_source_order() {
        let vars = detect_public_vars(
            r#"
            velocidad = 5.5
            activo = true
            nombre = "jugador"
            entero = 3
            function update(dt) end
            tabla = { x = 1 }
            _privada = 1
            entity = "no cuenta"
            "#,
        )
        .expect("script válido");
        let names: Vec<&str> = vars.iter().map(|var| var.name.as_str()).collect();
        assert_eq!(names, ["velocidad", "activo", "nombre", "entero"]);
        assert_eq!(vars[0].default, ScriptValue::Number(5.5));
        assert_eq!(vars[1].default, ScriptValue::Boolean(true));
        assert_eq!(vars[2].default, ScriptValue::String("jugador".into()));
        assert_eq!(vars[3].default, ScriptValue::Number(3.0));
    }

    #[test]
    fn a_syntax_error_is_reported_not_panicked() {
        let error = detect_public_vars("function broken(").expect_err("error de sintaxis");
        assert!(matches!(error, ScriptError::Lua(_)));
    }

    #[test]
    fn an_infinite_loop_is_cut_by_the_instruction_limit() {
        let error = detect_public_vars("while true do end").expect_err("se corta");
        assert!(matches!(error, ScriptError::Lua(_)));
    }
}
