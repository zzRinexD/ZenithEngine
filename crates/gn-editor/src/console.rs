//! Consola integrada del editor (D141).
//!
//! Módulo puro y testeable: estado de la consola, pestañas, captura de logs
//! de Lua y parser de la CLI interna `zenith`.

use std::collections::VecDeque;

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

#[derive(Debug, Clone)]
pub struct LogEntry {
    pub level: LogLevel,
    pub timestamp_ms: u64,
    pub message: String,
    pub source: Option<String>,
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

    pub fn parse_command_line(&self, line: &str) -> Result<ZenithCommand, String> {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.is_empty() {
            return Err("comando vacío".into());
        }
        if parts[0] != "zenith" && parts[0] != "help" && parts[0] != "clear" {
            return Err(format!("comando desconocido: {}", parts[0]));
        }
        if parts[0] == "help" {
            return Ok(ZenithCommand::Help);
        }
        if parts[0] == "clear" {
            return Ok(ZenithCommand::Clear);
        }
        // zenith ...
        if parts.len() < 2 {
            return Err("uso: zenith <subcomando>".into());
        }
        match parts[1] {
            "create" => {
                if parts.len() < 3 {
                    return Err("uso: zenith create <tipo>".into());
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
                                return Err("--name requiere valor".into());
                            }
                            name = Some(parts[i + 1].to_string());
                            i += 2;
                        }
                        "--position" => {
                            if i + 3 >= parts.len() {
                                return Err("--position requiere x y z".into());
                            }
                            let x: f32 = parts[i + 1].parse().map_err(|_| "x inválido".to_string())?;
                            let y: f32 = parts[i + 2].parse().map_err(|_| "y inválido".to_string())?;
                            let z: f32 = parts[i + 3].parse().map_err(|_| "z inválido".to_string())?;
                            position = Some([x, y, z]);
                            i += 4;
                        }
                        "--rotation" => {
                            if i + 3 >= parts.len() {
                                return Err("--rotation requiere x y z".into());
                            }
                            let x: f32 = parts[i + 1].parse().map_err(|_| "x inválido".to_string())?;
                            let y: f32 = parts[i + 2].parse().map_err(|_| "y inválido".to_string())?;
                            let z: f32 = parts[i + 3].parse().map_err(|_| "z inválido".to_string())?;
                            rotation = Some([x, y, z]);
                            i += 4;
                        }
                        "--scale" => {
                            if i + 3 >= parts.len() {
                                return Err("--scale requiere x y z".into());
                            }
                            let x: f32 = parts[i + 1].parse().map_err(|_| "x inválido".to_string())?;
                            let y: f32 = parts[i + 2].parse().map_err(|_| "y inválido".to_string())?;
                            let z: f32 = parts[i + 3].parse().map_err(|_| "z inválido".to_string())?;
                            scale = Some([x, y, z]);
                            i += 4;
                        }
                        other => return Err(format!("flag desconocido: {}", other)),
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
                if parts.len() < 5 {
                    return Err("uso: zenith move <entidad> <x> <y> <z>".into());
                }
                let entity = parts[2].to_string();
                let x: f32 = parts[3].parse().map_err(|_| "x inválido".to_string())?;
                let y: f32 = parts[4].parse().map_err(|_| "y inválido".to_string())?;
                let z: f32 = parts[5].parse().map_err(|_| "z inválido".to_string())?;
                Ok(ZenithCommand::Move {
                    entity,
                    pos: [x, y, z],
                })
            }
            "rotate" => {
                if parts.len() < 5 {
                    return Err("uso: zenith rotate <entidad> <x> <y> <z>".into());
                }
                let entity = parts[2].to_string();
                let x: f32 = parts[3].parse().map_err(|_| "x inválido".to_string())?;
                let y: f32 = parts[4].parse().map_err(|_| "y inválido".to_string())?;
                let z: f32 = parts[5].parse().map_err(|_| "z inválido".to_string())?;
                Ok(ZenithCommand::Rotate {
                    entity,
                    rot: [x, y, z],
                })
            }
            "scale" => {
                if parts.len() < 5 {
                    return Err("uso: zenith scale <entidad> <x> <y> <z>".into());
                }
                let entity = parts[2].to_string();
                let x: f32 = parts[3].parse().map_err(|_| "x inválido".to_string())?;
                let y: f32 = parts[4].parse().map_err(|_| "y inválido".to_string())?;
                let z: f32 = parts[5].parse().map_err(|_| "z inválido".to_string())?;
                Ok(ZenithCommand::Scale {
                    entity,
                    scl: [x, y, z],
                })
            }
            "delete" => {
                if parts.len() < 3 {
                    return Err("uso: zenith delete <entidad>".into());
                }
                Ok(ZenithCommand::Delete {
                    entity: parts[2].to_string(),
                })
            }
            "list" => Ok(ZenithCommand::List),
            other => Err(format!("subcomando desconocido: {}", other)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_create_with_position_and_scale() {
        let s = ConsoleState::default();
        let cmd = s
            .parse_command_line("zenith create cube --position 1 2 3 --scale 1 1 3")
            .unwrap();
        match cmd {
            ZenithCommand::Create {
                kind,
                position,
                scale,
                ..
            } => {
                assert_eq!(kind, "cube");
                assert_eq!(position, Some([1.0, 2.0, 3.0]));
                assert_eq!(scale, Some([1.0, 1.0, 3.0]));
            }
            _ => panic!("expected create"),
        }
    }

    #[test]
    fn play_mode_replaces_explorer() {
        let mut s = ConsoleState::default();
        assert_eq!(s.bottom_panel, BottomPanel::Explorer);
        s.enter_play_mode();
        assert_eq!(s.bottom_panel, BottomPanel::Console);
        s.exit_play_mode();
        assert_eq!(s.bottom_panel, BottomPanel::Explorer);
    }

    #[test]
    fn lua_banner_disabled_by_default() {
        let s = ConsoleState::default();
        assert!(!s.show_lua_banner);
    }
}
