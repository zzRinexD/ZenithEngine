//! Valores simples que cruzan la frontera entre Lua y el editor.
//!
//! Solo existen number, boolean y string: son los únicos tipos que el
//! Inspector sabe editar como variables públicas de un script. El resto
//! (funciones, tablas, nil) se queda dentro de la máquina de Lua.

/// Tipo de una variable pública detectada.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VarKind {
    /// Número de Lua (entero o decimal, siempre como `f64`).
    Number,
    /// Booleano de Lua.
    Boolean,
    /// Cadena de Lua.
    String,
}

/// Valor simple de Lua.
#[derive(Debug, Clone, PartialEq)]
pub enum ScriptValue {
    /// Número (los enteros de Lua 5.4 también se convierten a `f64`).
    Number(f64),
    /// Booleano.
    Boolean(bool),
    /// Cadena.
    String(String),
}

impl ScriptValue {
    /// Tipo del valor.
    pub fn kind(&self) -> VarKind {
        match self {
            ScriptValue::Number(_) => VarKind::Number,
            ScriptValue::Boolean(_) => VarKind::Boolean,
            ScriptValue::String(_) => VarKind::String,
        }
    }
}

impl std::fmt::Display for ScriptValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ScriptValue::Number(number) => write!(f, "{number}"),
            ScriptValue::Boolean(boolean) => write!(f, "{boolean}"),
            ScriptValue::String(text) => write!(f, "{text}"),
        }
    }
}

/// Variable pública detectada en el nivel superior de un script, con su
/// valor por defecto (el que el propio `.lua` le da).
#[derive(Debug, Clone, PartialEq)]
pub struct PublicVar {
    /// Nombre global de la variable.
    pub name: String,
    /// Valor por defecto al ejecutar el script.
    pub default: ScriptValue,
}
