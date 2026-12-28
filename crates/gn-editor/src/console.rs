//! Consola integrada del editor (D141).
//!
//! Módulo puro y testeable: estado de la consola, pestañas, captura de logs
//! de Lua, parser de la CLI interna `zenith` y de los mensajes de error de
//! Lua (`[string "ruta"]:8:` + `stack traceback:`).

use std::collections::VecDeque;

use gn_i18n::{I18n, TextKey};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsoleTab {
    Logs,
    Terminal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BottomPanel {
    Explorer,
    Console,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Info,
    Warn,
    Error,
}

impl LogLevel {
    /// Clave de la etiqueta visible en la cabecera de una tarjeta.
    pub fn badge_key(self) -> TextKey {
        match self {
            LogLevel::Info => TextKey::ConsoleBadgeInfo,
            LogLevel::Warn => TextKey::ConsoleBadgeWarn,
            LogLevel::Error => TextKey::ConsoleBadgeError,
        }
    }

    /// Etiqueta visible en la cabecera de una tarjeta.
    pub fn badge(self, i18n: I18n) -> &'static str {
        i18n.t(self.badge_key())
    }
}

/// Filtro de severidad de la pestaña Errores / Logs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LevelFilter {
    #[default]
    All,
    Info,
    Warn,
    Error,
}

impl LevelFilter {
    pub fn matches(self, level: LogLevel) -> bool {
        match (self, level) {
            (LevelFilter::All, _) => true,
            (LevelFilter::Info, LogLevel::Info) => true,
            (LevelFilter::Warn, LogLevel::Warn) => true,
            (LevelFilter::Error, LogLevel::Error) => true,
            _ => false,
        }
    }
}

/// Palabra en singular cuando el conteo es 1, plural en cualquier otro caso.
pub fn count_word<'a>(count: usize, singular: &'a str, plural: &'a str) -> &'a str {
    if count == 1 { singular } else { plural }
}

/// Resultado del parseo de un mensaje de error de Lua: mensaje principal,
/// origen y línea, y bloque `stack traceback:` separado.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ParsedLuaMessage {
    pub message: String,
    pub source_path: Option<String>,
    pub line_number: Option<usize>,
    pub traceback: Option<String>,
}

#[derive(Debug, Clone)]
pub struct LogEntry {
    pub level: LogLevel,
    pub timestamp_ms: u64,
    /// Hora de registro en formato `HH:MM:SS` (UTC).
    pub timestamp: String,
    pub message: String,
    pub source: Option<String>,
    /// Ruta del script, relativa al proyecto (`assets/scripts/error.lua`).
    pub source_path: Option<String>,
    /// Línea (1-based) donde ocurrió el error, si se pudo extraer.
    pub line_number: Option<usize>,
    /// Bloque `stack traceback:` del mensaje, si existía.
    pub traceback: Option<String>,
    /// El traceback se abre por defecto en errores.
    pub traceback_expanded: bool,
}

impl LogEntry {
    /// Crea una entrada a partir de un mensaje de Lua, separando lo útil:
    /// la ubicación (`ruta:línea`) y el traceback van a campos propios.
    pub fn new(level: LogLevel, message: impl Into<String>, source: Option<&str>) -> Self {
        let parsed = parse_lua_message(&message.into());
        Self {
            level,
            timestamp_ms: 0,
            timestamp: current_timestamp(),
            message: parsed.message,
            source: source.map(str::to_owned),
            source_path: parsed.source_path,
            line_number: parsed.line_number,
            traceback: parsed.traceback,
            traceback_expanded: level == LogLevel::Error,
        }
    }

    /// `ruta:línea` (o solo `ruta` si no hay línea) para la cabecera de la
    /// tarjeta; `None` si el mensaje no trae ubicación.
    pub fn location(&self) -> Option<String> {
        let path = self.source_path.as_deref()?;
        Some(match self.line_number {
            Some(line) => format!("{path}:{line}"),
            None => path.to_owned(),
        })
    }

    /// Cuerpo del traceback sin la cabecera `stack traceback:`.
    pub fn traceback_frames(&self) -> Option<&str> {
        let traceback = self.traceback.as_deref()?.trim_start();
        let body = match traceback.get(.."stack traceback:".len()) {
            Some(prefix) if prefix.eq_ignore_ascii_case("stack traceback:") => {
                &traceback["stack traceback:".len()..]
            }
            _ => traceback,
        };
        let body = body.trim();
        (!body.is_empty()).then_some(body)
    }
}

/// Hora `HH:MM:SS` (UTC) a partir de segundos Unix, para tests y para
/// quitar la dependencia de reloj en los parser.
pub fn format_clock_time(unix_seconds: u64) -> String {
    let secs = unix_seconds % 86_400;
    format!(
        "{:02}:{:02}:{:02}",
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60
    )
}

fn current_timestamp() -> String {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0);
    format_clock_time(seconds)
}

/// Separa el bloque `stack traceback:` del mensaje principal y extrae la
/// ubicación Lua (`[string "ruta"]:8:` o `ruta:8:`).
pub fn parse_lua_message(raw: &str) -> ParsedLuaMessage {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let (main, traceback) = match normalized.find("stack traceback:") {
        Some(index) => (
            normalized[..index].trim_end().to_string(),
            Some(normalized[index..].trim_end().to_string()),
        ),
        None => (normalized.trim_end().to_string(), None),
    };

    let mut message = main.trim().to_string();
    let mut source_path = None;
    let mut line_number = None;

    // 1. Chunk con nombre explícito: `[string "assets/scripts/error.lua"]:8:`.
    if let Some((path, line, end)) = find_chunk_location(&message) {
        source_path = Some(path.clone());
        line_number = Some(line);
        message = message[end..].trim_start().to_string();
        // Si el runtime antepone `<ruta>: ` al chunk, ese prefijo no forma
        // parte del mensaje: `ruta: [string "..."]:8: error` -> `error`.
        if let Some(rest) = message.strip_prefix(&format!("{path}: ")) {
            message = rest.trim_start().to_string();
        }
    } else if let Some((path, line, end)) = find_plain_location(&message) {
        source_path = Some(path);
        line_number = Some(line);
        message = message[end..].trim_start().to_string();
    }

    ParsedLuaMessage {
        message,
        source_path,
        line_number,
        traceback,
    }
}

/// Localización `[string "ruta"]:8:`, devolviendo ruta, línea y el byte
/// final de la ubicación (incluido el separador `:` y el espacio si hay).
fn find_chunk_location(message: &str) -> Option<(String, usize, usize)> {
    const PREFIX: &str = "[string \"";
    let start = message.find(PREFIX)?;
    let name_start = start + PREFIX.len();
    let name_end = message[name_start..].find("\"]:")? + name_start;
    let path = message[name_start..name_end].to_string();
    let mut cursor = name_end + "\"]:".len();
    let digits_start = cursor;
    while message
        .as_bytes()
        .get(cursor)
        .is_some_and(u8::is_ascii_digit)
    {
        cursor += 1;
    }
    if cursor == digits_start || !message[cursor..].starts_with(':') {
        return None;
    }
    let line: usize = message[digits_start..cursor].parse().ok()?;
    cursor += 1;
    // Separador opcional tras el `:`.
    cursor += message[cursor..].starts_with(' ').then_some(1).unwrap_or(0);
    Some((path, line, cursor))
}

/// Localización `ruta.lua:8:` (sin el chunk `[string ...]`), con la ruta
/// terminada en `.lua`. Devuelve ruta, línea y el byte final a eliminar.
fn find_plain_location(message: &str) -> Option<(String, usize, usize)> {
    const MARKER: &str = ".lua:";
    let lowercase = message.to_ascii_lowercase();
    let mut search = 0usize;
    while let Some(relative) = lowercase[search..].find(MARKER) {
        let marker = search + relative;
        let after = marker + MARKER.len();
        let mut start = marker;
        while start > 0 {
            let previous = message.as_bytes()[start - 1];
            if previous.is_ascii_whitespace()
                || matches!(previous, b'(' | b'[' | b'"' | b'\'' | b':')
            {
                break;
            }
            start -= 1;
        }
        let mut cursor = after;
        while message
            .as_bytes()
            .get(cursor)
            .is_some_and(u8::is_ascii_digit)
        {
            cursor += 1;
        }
        if cursor > after && message[cursor..].starts_with(':') {
            let line: usize = message[after..cursor].parse().ok()?;
            let mut end = cursor + 1;
            if message[end..].starts_with(' ') {
                end += 1;
            }
            let mut path = message[start..marker + ".lua".len()].to_string();
            if let Some(stripped) = path.strip_prefix('@') {
                path = stripped.to_string();
            }
            return Some((path, line, end));
        }
        // No era una ubicación válida: seguir buscando.
        search = marker + 1;
    }
    None
}

#[derive(Debug, Clone)]
pub enum ZenithCommand {
    Create {
        kind: String,
        name: Option<String>,
        position: Option<[f32; 3]>,
        rotation: Option<[f32; 3]>,
        scale: Option<[f32; 3]>,
    },
    Move {
        entity: String,
        pos: [f32; 3],
    },
    Rotate {
        entity: String,
        rot: [f32; 3],
    },
    Scale {
        entity: String,
        scl: [f32; 3],
    },
    Delete {
        entity: String,
    },
    List,
    Help,
    Clear,
}

#[derive(Debug, Clone)]
pub struct ConsoleState {
    pub active_tab: ConsoleTab,
    pub bottom_panel: BottomPanel,
    pub logs: VecDeque<LogEntry>,
    pub terminal_output: VecDeque<String>,
    pub history: Vec<String>,
    pub input: String,
    pub history_cursor: Option<usize>,
    pub show_lua_banner: bool,
    /// Directorio de trabajo actual de la terminal del SO.
    pub terminal_cwd: std::path::PathBuf,
    /// Salida pendiente del hilo de subproceso.
    pub terminal_pending: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    /// Hay un subproceso en ejecucion.
    pub terminal_running: bool,
    /// Búsqueda en vivo (texto o ruta) de la pestaña Errores / Logs.
    pub search_query: String,
    /// Filtro de severidad activo.
    pub level_filter: LevelFilter,
}

impl Default for ConsoleState {
    fn default() -> Self {
        Self {
            active_tab: ConsoleTab::Logs,
            bottom_panel: BottomPanel::Explorer,
            logs: VecDeque::new(),
            terminal_output: VecDeque::new(),
            history: Vec::new(),
            input: String::new(),
            history_cursor: None,
            show_lua_banner: false,
            search_query: String::new(),
            terminal_cwd: std::path::PathBuf::from("."),
            terminal_pending: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
            terminal_running: false,
            level_filter: LevelFilter::All,
        }
    }
}

impl ConsoleState {
    pub fn push_log(&mut self, entry: LogEntry) {
        self.logs.push_back(entry);
        if self.logs.len() > 1000 {
            self.logs.pop_front();
        }
    }

    pub fn clear_logs(&mut self) {
        self.logs.clear();
    }

    pub fn enter_play_mode(&mut self) {
        self.bottom_panel = BottomPanel::Console;
    }

    pub fn exit_play_mode(&mut self) {
        self.bottom_panel = BottomPanel::Explorer;
    }

    /// Error activo: se muestra en la pestaña y en la píldora de la barra.
    pub fn error_count(&self) -> usize {
        self.logs
            .iter()
            .filter(|entry| entry.level == LogLevel::Error)
            .count()
    }

    /// Advertencias activas (No contabilizan los errores).
    pub fn warning_count(&self) -> usize {
        self.logs
            .iter()
            .filter(|entry| entry.level == LogLevel::Warn)
            .count()
    }

    /// Índices de las entradas que cumplen filtro y búsqueda, en orden.
    pub fn filtered_indices(&self) -> Vec<usize> {
        let query = self.search_query.trim().to_lowercase();
        self.logs
            .iter()
            .enumerate()
            .filter(|(_, entry)| {
                LevelFilter::matches(self.level_filter, entry.level)
                    && (query.is_empty()
                        || entry.message.to_lowercase().contains(&query)
                        || entry
                            .source_path
                            .as_deref()
                            .is_some_and(|path| path.to_lowercase().contains(&query)))
            })
            .map(|(index, _)| index)
            .collect()
    }

    /// Texto plano de todas las entradas para el portapapeles.
    pub fn copy_all_text(&self, i18n: I18n) -> String {
        let mut text = String::new();
        for (index, entry) in self.logs.iter().enumerate() {
            if index > 0 {
                text.push('\n');
            }
            text.push_str(&format!(
                "[{}] {} {}",
                entry.timestamp,
                entry.level.badge(i18n),
                entry.message
            ));
            if let Some(location) = entry.location() {
                text.push_str(&format!(" ({location})"));
            }
            if let Some(traceback) = entry.traceback.as_deref() {
                text.push_str("\n");
                text.push_str(traceback);
            }
        }
        text
    }

    pub fn parse_command_line(&self, line: &str, i18n: I18n) -> Result<ZenithCommand, String> {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.is_empty() {
            return Err(i18n.t(TextKey::TerminalCommandEmpty).to_string());
        }
        if parts[0] != "zenith" && parts[0] != "help" && parts[0] != "clear" {
            return Err(i18n.format(TextKey::TerminalUnknownCommand, &[("command", parts[0])]));
        }
        if parts[0] == "help" {
            return Ok(ZenithCommand::Help);
        }
        if parts[0] == "clear" {
            return Ok(ZenithCommand::Clear);
        }
        // zenith ...
        if parts.len() < 2 {
            return Err(i18n.t(TextKey::TerminalUsageSubcommand).to_string());
        }
        let invalid_axis =
            |axis: &str| i18n.format(TextKey::TerminalInvalidCoordinate, &[("axis", axis)]);
        match parts[1] {
            "create" => {
                if parts.len() < 3 {
                    return Err(i18n.t(TextKey::TerminalUsageCreate).to_string());
                }
                let kind = parts[2].to_string();
                let mut name = None;
                let mut position = None;
                let mut rotation = None;
                let mut scale = None;
                let mut i = 3;
                while i < parts.len() {
                    match parts[i] {
                        "--name" => {
                            if i + 1 >= parts.len() {
                                return Err(i18n.t(TextKey::TerminalNameRequiresValue).to_string());
                            }
                            name = Some(parts[i + 1].to_string());
                            i += 2;
                        }
                        "--position" => {
                            if i + 3 >= parts.len() {
                                return Err(i18n
                                    .t(TextKey::TerminalPositionRequiresXyz)
                                    .to_string());
                            }
                            let x: f32 = parts[i + 1].parse().map_err(|_| invalid_axis("x"))?;
                            let y: f32 = parts[i + 2].parse().map_err(|_| invalid_axis("y"))?;
                            let z: f32 = parts[i + 3].parse().map_err(|_| invalid_axis("z"))?;
                            position = Some([x, y, z]);
                            i += 4;
                        }
                        "--rotation" => {
                            if i + 3 >= parts.len() {
                                return Err(i18n
                                    .t(TextKey::TerminalRotationRequiresXyz)
                                    .to_string());
                            }
                            let x: f32 = parts[i + 1].parse().map_err(|_| invalid_axis("x"))?;
                            let y: f32 = parts[i + 2].parse().map_err(|_| invalid_axis("y"))?;
                            let z: f32 = parts[i + 3].parse().map_err(|_| invalid_axis("z"))?;
                            rotation = Some([x, y, z]);
                            i += 4;
                        }
                        "--scale" => {
                            if i + 3 >= parts.len() {
                                return Err(i18n.t(TextKey::TerminalScaleRequiresXyz).to_string());
                            }
                            let x: f32 = parts[i + 1].parse().map_err(|_| invalid_axis("x"))?;
                            let y: f32 = parts[i + 2].parse().map_err(|_| invalid_axis("y"))?;
                            let z: f32 = parts[i + 3].parse().map_err(|_| invalid_axis("z"))?;
                            scale = Some([x, y, z]);
                            i += 4;
                        }
                        other => {
                            return Err(
                                i18n.format(TextKey::TerminalUnknownFlag, &[("flag", other)])
                            );
                        }
                    }
                }
                Ok(ZenithCommand::Create {
                    kind,
                    name,
                    position,
                    rotation,
                    scale,
                })
            }
            "move" => {
                if parts.len() < 6 {
                    return Err(i18n.t(TextKey::TerminalUsageMove).to_string());
                }
                let entity = parts[2].to_string();
                let x: f32 = parts[3].parse().map_err(|_| invalid_axis("x"))?;
                let y: f32 = parts[4].parse().map_err(|_| invalid_axis("y"))?;
                let z: f32 = parts[5].parse().map_err(|_| invalid_axis("z"))?;
                Ok(ZenithCommand::Move {
                    entity,
                    pos: [x, y, z],
                })
            }
            "rotate" => {
                if parts.len() < 6 {
                    return Err(i18n.t(TextKey::TerminalUsageRotate).to_string());
                }
                let entity = parts[2].to_string();
                let x: f32 = parts[3].parse().map_err(|_| invalid_axis("x"))?;
                let y: f32 = parts[4].parse().map_err(|_| invalid_axis("y"))?;
                let z: f32 = parts[5].parse().map_err(|_| invalid_axis("z"))?;
                Ok(ZenithCommand::Rotate {
                    entity,
                    rot: [x, y, z],
                })
            }
            "scale" => {
                if parts.len() < 6 {
                    return Err(i18n.t(TextKey::TerminalUsageScale).to_string());
                }
                let entity = parts[2].to_string();
                let x: f32 = parts[3].parse().map_err(|_| invalid_axis("x"))?;
                let y: f32 = parts[4].parse().map_err(|_| invalid_axis("y"))?;
                let z: f32 = parts[5].parse().map_err(|_| invalid_axis("z"))?;
                Ok(ZenithCommand::Scale {
                    entity,
                    scl: [x, y, z],
                })
            }
            "delete" => {
                if parts.len() < 3 {
                    return Err(i18n.t(TextKey::TerminalUsageDelete).to_string());
                }
                Ok(ZenithCommand::Delete {
                    entity: parts[2].to_string(),
                })
            }
            "list" => Ok(ZenithCommand::List),
            other => Err(i18n.format(TextKey::TerminalUnknownSubcommand, &[("subcommand", other)])),
        }
    }
}

/// Ejecuta un comando del SO en un hilo secundario, capturando
/// stdout/stderr en `pending`. Soporta `cd` persistente y `clear`/`cls`.
/// Inyecta `ZENITH_IPC_PORT` y `ZENITH_PROJECT_DIR` para que `zenith`
/// alcance el servidor IPC del proyecto abierto desde cualquier carpeta.
pub fn run_terminal_command(
    cwd: std::path::PathBuf,
    zenith_dir: Option<std::path::PathBuf>,
    ipc_port: Option<u16>,
    project_dir: Option<std::path::PathBuf>,
    command: String,
    i18n: I18n,
    pending: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
) {
    std::thread::spawn(move || {
        let mut trimmed = command.trim();
        if trimmed.is_empty() {
            return;
        }
        if trimmed == "help" {
            trimmed = "zenith help";
        }
        if trimmed == "clear" || trimmed == "cls" {
            let mut g = pending.lock().unwrap();
            g.push("__CLEAR__".to_string());
            return;
        }
        let workdir = cwd.clone();
        if let Some(rest) = trimmed.strip_prefix("cd ") {
            let target = rest.trim();
            let new = if std::path::Path::new(target).is_absolute() {
                std::path::PathBuf::from(target)
            } else {
                workdir.join(target)
            };
            let mut g = pending.lock().unwrap();
            if new.exists() {
                g.push(i18n.format(
                    TextKey::TerminalChangedDirectory,
                    &[("path", &new.display().to_string())],
                ));
            } else {
                g.push(i18n.format(TextKey::TerminalDirectoryNotFound, &[("path", target)]));
            }
            return;
        }
        #[cfg(target_os = "windows")]
        let mut cmd = {
            let mut c = std::process::Command::new("powershell.exe");
            c.args(["-NoProfile", "-Command", trimmed]);
            c
        };
        #[cfg(not(target_os = "windows"))]
        let mut cmd = {
            let mut c = std::process::Command::new("sh");
            c.args(["-c", trimmed]);
            c
        };
        cmd.current_dir(&workdir);
        if let Some(zd) = &zenith_dir {
            if let Ok(path) = std::env::var("PATH") {
                let mut new_path = zd.to_string_lossy().to_string();
                new_path.push(';');
                new_path.push_str(&path);
                cmd.env("PATH", new_path);
            }
        }
        if let Some(port) = ipc_port {
            cmd.env("ZENITH_IPC_PORT", port.to_string());
        }
        if let Some(root) = &project_dir {
            cmd.env("ZENITH_PROJECT_DIR", root);
        }
        cmd.stdout(std::process::Stdio::piped());
        cmd.stderr(std::process::Stdio::piped());
        match cmd.spawn() {
            Ok(mut child) => {
                use std::io::{BufRead, BufReader};
                if let Some(out) = child.stdout.take() {
                    let reader = BufReader::new(out);
                    for line in reader.lines().flatten() {
                        let mut g = pending.lock().unwrap();
                        g.push(line);
                    }
                }
                if let Some(err) = child.stderr.take() {
                    let reader = BufReader::new(err);
                    for line in reader.lines().flatten() {
                        let mut g = pending.lock().unwrap();
                        g.push(format!("ERR:{}", line));
                    }
                }
                let _ = child.wait();
            }
            Err(e) => {
                let mut g = pending.lock().unwrap();
                g.push(i18n.format(TextKey::TerminalSpawnFailed, &[("error", &e.to_string())]));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Error real de Lua con prefijo del runtime y traceback completo, como
    /// lo produce gn-script (`<ruta>: [string "<ruta>"]:8: ...`).
    const REAL_LUA_ERROR: &str = "assets/scripts/error.lua: [string \"assets/scripts/error.lua\"]:8: attempt to call a nil value (global 'explode')\nstack traceback:\n\t[string \"assets/scripts/error.lua\"]:8: in function 'update'\n\t[string \"assets/scripts/main.lua\"]:3: in function 'update'";

    #[test]
    fn parses_real_lua_error_location_and_traceback() {
        let parsed = parse_lua_message(REAL_LUA_ERROR);
        assert_eq!(
            parsed.source_path.as_deref(),
            Some("assets/scripts/error.lua")
        );
        assert_eq!(parsed.line_number, Some(8));
        assert_eq!(
            parsed.message,
            "attempt to call a nil value (global 'explode')"
        );
        let traceback = parsed.traceback.expect("traceback");
        assert!(traceback.contains("stack traceback:"));
        assert!(
            traceback.contains("[string \"assets/scripts/error.lua\"]:8: in function 'update'")
        );
        assert!(traceback.contains("[string \"assets/scripts/main.lua\"]:3: in function 'update'"));
    }

    #[test]
    fn parses_lua_error_without_runtime_prefix() {
        let parsed = parse_lua_message(
            "[string \"assets/scripts/broken.lua\"]:12: attempt to index a nil value (global 'self')",
        );
        assert_eq!(
            parsed.source_path.as_deref(),
            Some("assets/scripts/broken.lua")
        );
        assert_eq!(parsed.line_number, Some(12));
        assert_eq!(
            parsed.message,
            "attempt to index a nil value (global 'self')"
        );
        assert_eq!(parsed.traceback, None);
    }

    #[test]
    fn parses_plain_lua_file_location() {
        let parsed =
            parse_lua_message("assets/scripts/main.lua:3: attempt to index nil with 'value'");
        assert_eq!(
            parsed.source_path.as_deref(),
            Some("assets/scripts/main.lua")
        );
        assert_eq!(parsed.line_number, Some(3));
        assert_eq!(parsed.message, "attempt to index nil with 'value'");
    }

    #[test]
    fn log_entry_from_lua_populates_all_fields() {
        let entry = LogEntry::new(LogLevel::Error, REAL_LUA_ERROR, Some("lua"));
        assert_eq!(entry.timestamp.len(), 8);
        assert!(
            entry
                .timestamp
                .chars()
                .all(|character| character.is_ascii_digit() || character == ':')
        );
        assert_eq!(
            entry.message,
            "attempt to call a nil value (global 'explode')"
        );
        assert_eq!(
            entry.source_path.as_deref(),
            Some("assets/scripts/error.lua")
        );
        assert_eq!(entry.line_number, Some(8));
        assert!(entry.traceback.is_some());
        assert!(entry.traceback_expanded, "un error abre su traceback");
        assert!(
            entry
                .location()
                .is_some_and(|location| location.ends_with(":8"))
        );
    }

    #[test]
    fn non_error_does_not_expand_traceback_by_default() {
        let entry = LogEntry::new(LogLevel::Warn, REAL_LUA_ERROR, None);
        assert!(!entry.traceback_expanded);
    }

    #[test]
    fn count_word_returns_singular_only_for_one() {
        assert_eq!(count_word(1, "error", "errores"), "error");
        assert_eq!(count_word(0, "error", "errores"), "errores");
        assert_eq!(count_word(2, "error", "errores"), "errores");
        assert_eq!(count_word(1, "advertencia", "advertencias"), "advertencia");
        assert_eq!(count_word(5, "advertencia", "advertencias"), "advertencias");
    }

    #[test]
    fn format_clock_time_is_two_digit_hh_mm_ss() {
        assert_eq!(format_clock_time(0), "00:00:00");
        assert_eq!(format_clock_time(3_600 + 2 * 60 + 7), "01:02:07");
        assert_eq!(format_clock_time(86_400 + 9), "00:00:09");
    }

    #[test]
    fn filter_by_level() {
        let mut state = ConsoleState::default();
        state.push_log(LogEntry::new(LogLevel::Info, "info", None));
        state.push_log(LogEntry::new(LogLevel::Warn, "warn", None));
        state.push_log(LogEntry::new(LogLevel::Error, "error", None));
        state.level_filter = LevelFilter::Warn;
        assert_eq!(state.filtered_indices(), vec![1]);
        state.level_filter = LevelFilter::Error;
        assert_eq!(state.filtered_indices(), vec![2]);
        state.level_filter = LevelFilter::All;
        assert_eq!(state.filtered_indices(), vec![0, 1, 2]);
    }

    #[test]
    fn filter_by_message_and_source_path() {
        let mut state = ConsoleState::default();
        let mut error_entry = LogEntry::new(LogLevel::Error, "attempt to call a nil value", None);
        error_entry.source_path = Some("assets/scripts/error.lua".to_string());
        let mut info_entry = LogEntry::new(LogLevel::Info, "script started", None);
        info_entry.source_path = Some("assets/scripts/main.lua".to_string());
        state.push_log(error_entry);
        state.push_log(info_entry);
        state.search_query = "error.lua".to_string();
        assert_eq!(state.filtered_indices(), vec![0]);
        state.search_query = "started".to_string();
        assert_eq!(state.filtered_indices(), vec![1]);
        state.search_query = "inexistent".to_string();
        assert!(state.filtered_indices().is_empty());
    }

    #[test]
    fn counts_and_copy_include_every_entry() {
        let mut state = ConsoleState::default();
        state.push_log(LogEntry::new(LogLevel::Warn, "warn", None));
        state.push_log(LogEntry::new(LogLevel::Error, "error", None));
        assert_eq!(state.warning_count(), 1);
        assert_eq!(state.error_count(), 1);
        let text = state.copy_all_text(I18n::english());
        assert!(text.contains("WARN warn"));
        assert!(text.contains("ERROR error"));
        let text = state.copy_all_text(I18n::spanish());
        assert!(text.contains("AVISO warn"));
        assert!(text.contains("ERROR error"));
    }

    #[test]
    fn parser_command_errors_are_localized() {
        let state = ConsoleState::default();
        let es = I18n::spanish();
        assert_eq!(
            state.parse_command_line("", es).unwrap_err(),
            "comando vacío"
        );
        assert_eq!(
            state.parse_command_line("otro", es).unwrap_err(),
            "comando desconocido: otro"
        );
        assert_eq!(
            state.parse_command_line("zenith create", es).unwrap_err(),
            "uso: zenith create <tipo>"
        );
        assert_eq!(
            state
                .parse_command_line("zenith create cubo --name", es)
                .unwrap_err(),
            "--name requiere valor"
        );
        assert_eq!(
            state
                .parse_command_line("zenith create cubo --position 1 x 3", es)
                .unwrap_err(),
            "y inválido"
        );
        assert_eq!(
            state
                .parse_command_line("zenith move cubo 1 2", es)
                .unwrap_err(),
            "uso: zenith move <entidad> <x> <y> <z>"
        );
        assert_eq!(
            state
                .parse_command_line("zenith create cubo --raro", es)
                .unwrap_err(),
            "flag desconocido: --raro"
        );
        assert_eq!(
            state.parse_command_line("zenith foo", es).unwrap_err(),
            "subcomando desconocido: foo"
        );
        let en = I18n::english();
        assert_eq!(
            state.parse_command_line("", en).unwrap_err(),
            "empty command"
        );
        assert_eq!(
            state.parse_command_line("otro", en).unwrap_err(),
            "unknown command: otro"
        );
        assert_eq!(
            state
                .parse_command_line("zenith create cubo --name", en)
                .unwrap_err(),
            "--name requires a value"
        );
    }
}
