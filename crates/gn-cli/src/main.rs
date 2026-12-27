//! Binario `zenith` de la CLI del editor (D142).
//!
//! Fase 2: parser completo en inglés estándar + cliente TCP Live hacia el
//! editor (IPC). El modo offline y el servidor IPC en gn-editor son subhitos
//! posteriores.

use serde::{Deserialize, Serialize};
use std::env;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};

const IPC_PORT_ENV: &str = "ZENITH_IPC_PORT";
const PROJECT_DIR_ENV: &str = "ZENITH_PROJECT_DIR";

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    Create {
        kind: String,
        name: Option<String>,
        position: Option<[f32; 3]>,
        rotation: Option<[f32; 3]>,
        scale: Option<[f32; 3]>,
        parent: Option<String>,
    },
    Move {
        entity: String,
        x: f32,
        y: f32,
        z: f32,
        add: bool,
    },
    Rotate {
        entity: String,
        x: f32,
        y: f32,
        z: f32,
        add: bool,
    },
    Scale {
        entity: String,
        x: f32,
        y: f32,
        z: f32,
        add: bool,
    },
    Add {
        entity: String,
        component: String,
        value: Option<String>,
    },
    Remove {
        entity: String,
        component: String,
    },
    Set {
        entity: String,
        property: String,
        value: String,
    },
    Rename {
        entity: String,
        new_name: String,
    },
    Delete {
        entity: String,
    },
    List,
    Inspect {
        entity: String,
    },
    Save,
    Help,
}

#[derive(Serialize)]
struct Request<'a> {
    command: &'a str,
    args: serde_json::Value,
}

#[derive(Deserialize)]
struct Response {
    ok: bool,
    message: String,
}

pub fn parse(args: &[String]) -> Result<Command, String> {
    if args.is_empty() || args[0] == "help" || args[0] == "--help" || args[0] == "-h" {
        return Ok(Command::Help);
    }
    match args[0].as_str() {
        "create" => parse_create(&args[1..]),
        "move" => parse_trs("move", &args[1..]),
        "rotate" => parse_trs("rotate", &args[1..]),
        "scale" => parse_trs("scale", &args[1..]),
        "add" => parse_add_remove("add", &args[1..]),
        "remove" => parse_add_remove("remove", &args[1..]),
        "set" => parse_set(&args[1..]),
        "rename" => parse_rename(&args[1..]),
        "delete" => parse_delete(&args[1..]),
        "list" => Ok(Command::List),
        "inspect" => parse_inspect(&args[1..]),
        "save" => Ok(Command::Save),
        other => Err(format!("unknown command: {other}")),
    }
}

fn parse_create(args: &[String]) -> Result<Command, String> {
    if args.is_empty() {
        return Err(
            "usage: zenith create <cube|sphere|capsule|plane|light|camera|ui|empty>".into(),
        );
    }
    let kind = args[0].clone();
    let mut name = None;
    let mut position = None;
    let mut rotation = None;
    let mut scale = None;
    let mut parent = None;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "-n" | "--name" => {
                if i + 1 >= args.len() {
                    return Err("--name requires a value".into());
                }
                name = Some(args[i + 1].clone());
                i += 2;
            }
            "-p" | "--position" => {
                if i + 3 >= args.len() {
                    return Err("--position requires x y z".into());
                }
                let x: f32 = args[i + 1].parse().map_err(|_| "invalid x".to_string())?;
                let y: f32 = args[i + 2].parse().map_err(|_| "invalid y".to_string())?;
                let z: f32 = args[i + 3].parse().map_err(|_| "invalid z".to_string())?;
                position = Some([x, y, z]);
                i += 4;
            }
            "-r" | "--rotation" => {
                if i + 3 >= args.len() {
                    return Err("--rotation requires x y z".into());
                }
                let x: f32 = args[i + 1].parse().map_err(|_| "invalid x".to_string())?;
                let y: f32 = args[i + 2].parse().map_err(|_| "invalid y".to_string())?;
                let z: f32 = args[i + 3].parse().map_err(|_| "invalid z".to_string())?;
                rotation = Some([x, y, z]);
                i += 4;
            }
            "-s" | "--scale" => {
                if i + 3 >= args.len() {
                    return Err("--scale requires x y z".into());
                }
                let x: f32 = args[i + 1].parse().map_err(|_| "invalid x".to_string())?;
                let y: f32 = args[i + 2].parse().map_err(|_| "invalid y".to_string())?;
                let z: f32 = args[i + 3].parse().map_err(|_| "invalid z".to_string())?;
                scale = Some([x, y, z]);
                i += 4;
            }
            "--parent" => {
                if i + 1 >= args.len() {
                    return Err("--parent requires a value".into());
                }
                parent = Some(args[i + 1].clone());
                i += 2;
            }
            other => return Err(format!("unknown flag: {other}")),
        }
    }
    Ok(Command::Create {
        kind,
        name,
        position,
        rotation,
        scale,
        parent,
    })
}

fn parse_trs(kind: &str, args: &[String]) -> Result<Command, String> {
    if args.len() < 4 {
        return Err(format!(
            "usage: zenith {kind} <entity> <x> <y> <z> [-a|--add]"
        ));
    }
    let entity = args[0].clone();
    let x: f32 = args[1].parse().map_err(|_| "invalid x".to_string())?;
    let y: f32 = args[2].parse().map_err(|_| "invalid y".to_string())?;
    let z: f32 = args[3].parse().map_err(|_| "invalid z".to_string())?;
    let mut add = false;
    let mut i = 4;
    while i < args.len() {
        match args[i].as_str() {
            "-a" | "--add" => {
                add = true;
                i += 1;
            }
            other => return Err(format!("unknown flag: {other}")),
        }
    }
    match kind {
        "move" => Ok(Command::Move {
            entity,
            x,
            y,
            z,
            add,
        }),
        "rotate" => Ok(Command::Rotate {
            entity,
            x,
            y,
            z,
            add,
        }),
        "scale" => Ok(Command::Scale {
            entity,
            x,
            y,
            z,
            add,
        }),
        _ => Err("internal error".into()),
    }
}

fn parse_add_remove(kind: &str, args: &[String]) -> Result<Command, String> {
    if args.len() < 2 {
        return Err(format!(
            "usage: zenith {kind} <entity> <physics|collider|script> [value]"
        ));
    }
    let entity = args[0].clone();
    let component = args[1].clone();
    let value = args.get(2).cloned();
    if kind == "add" {
        Ok(Command::Add {
            entity,
            component,
            value,
        })
    } else {
        Ok(Command::Remove { entity, component })
    }
}

fn parse_set(args: &[String]) -> Result<Command, String> {
    if args.len() < 3 {
        return Err("usage: zenith set <entity> <property> <value>".into());
    }
    Ok(Command::Set {
        entity: args[0].clone(),
        property: args[1].clone(),
        value: args[2..].join(" "),
    })
}

fn parse_rename(args: &[String]) -> Result<Command, String> {
    if args.len() < 2 {
        return Err("usage: zenith rename <entity> <new_name>".into());
    }
    Ok(Command::Rename {
        entity: args[0].clone(),
        new_name: args[1].clone(),
    })
}

fn parse_delete(args: &[String]) -> Result<Command, String> {
    if args.is_empty() {
        return Err("usage: zenith delete <entity>".into());
    }
    Ok(Command::Delete {
        entity: args[0].clone(),
    })
}

fn parse_inspect(args: &[String]) -> Result<Command, String> {
    if args.is_empty() {
        return Err("usage: zenith inspect <entity>".into());
    }
    Ok(Command::Inspect {
        entity: args[0].clone(),
    })
}

fn command_name(cmd: &Command) -> &'static str {
    match cmd {
        Command::Create { .. } => "create",
        Command::Move { .. } => "move",
        Command::Rotate { .. } => "rotate",
        Command::Scale { .. } => "scale",
        Command::Add { .. } => "add",
        Command::Remove { .. } => "remove",
        Command::Set { .. } => "set",
        Command::Rename { .. } => "rename",
        Command::Delete { .. } => "delete",
        Command::List => "list",
        Command::Inspect { .. } => "inspect",
        Command::Save => "save",
        Command::Help => "help",
    }
}

fn command_to_json(cmd: &Command) -> serde_json::Value {
    match cmd {
        Command::Create {
            kind,
            name,
            position,
            rotation,
            scale,
            parent,
        } => serde_json::json!({
            "kind": kind,
            "name": name,
            "position": position,
            "rotation": rotation,
            "scale": scale,
            "parent": parent,
        }),
        Command::Move {
            entity,
            x,
            y,
            z,
            add,
        } => serde_json::json!({
            "entity": entity, "x": x, "y": y, "z": z, "add": add,
        }),
        Command::Rotate {
            entity,
            x,
            y,
            z,
            add,
        } => serde_json::json!({
            "entity": entity, "x": x, "y": y, "z": z, "add": add,
        }),
        Command::Scale {
            entity,
            x,
            y,
            z,
            add,
        } => serde_json::json!({
            "entity": entity, "x": x, "y": y, "z": z, "add": add,
        }),
        Command::Add {
            entity,
            component,
            value,
        } => serde_json::json!({
            "entity": entity, "component": component, "value": value,
        }),
        Command::Remove { entity, component } => serde_json::json!({
            "entity": entity, "component": component,
        }),
        Command::Set {
            entity,
            property,
            value,
        } => serde_json::json!({
            "entity": entity, "property": property, "value": value,
        }),
        Command::Rename { entity, new_name } => serde_json::json!({
            "entity": entity, "new_name": new_name,
        }),
        Command::Delete { entity } => serde_json::json!({ "entity": entity }),
        Command::List => serde_json::json!({}),
        Command::Inspect { entity } => serde_json::json!({ "entity": entity }),
        Command::Save => serde_json::json!({}),
        Command::Help => serde_json::json!({}),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct IpcEndpoint {
    port: u16,
    source: String,
}

/// Busca el editor activo: primero `ZENITH_IPC_PORT`, luego
/// `<proyecto>/.zenith/ipc.port` subiendo desde `current_dir` y desde
/// `ZENITH_PROJECT_DIR`. Si no hay editor, el error enumera las rutas
/// comprobadas.
fn discover_ipc_endpoint(
    env_port: Option<&str>,
    current_dir: Option<&Path>,
    project_dir: Option<&Path>,
) -> Result<IpcEndpoint, String> {
    let mut searched: Vec<PathBuf> = Vec::new();
    let mut notes: Vec<String> = Vec::new();

    if let Some(raw) = env_port {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            notes.push(format!("{IPC_PORT_ENV} está vacío"));
        } else {
            match trimmed.parse::<u16>() {
                Ok(port) if port != 0 => {
                    return Ok(IpcEndpoint {
                        port,
                        source: format!("{IPC_PORT_ENV}={port}"),
                    });
                }
                _ => notes.push(format!("{IPC_PORT_ENV}={raw:?} no es un puerto válido")),
            }
        }
    }

    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(dir) = current_dir {
        roots.push(dir.to_path_buf());
    }
    if let Some(dir) = project_dir {
        let resolved = if dir.is_absolute() {
            dir.to_path_buf()
        } else if let Some(cwd) = current_dir {
            cwd.join(dir)
        } else {
            dir.to_path_buf()
        };
        roots.push(resolved);
    }

    for root in &roots {
        let mut dir = Some(root.as_path());
        while let Some(current) = dir {
            let file = current.join(".zenith").join("ipc.port");
            if !searched.contains(&file) {
                searched.push(file.clone());
                if let Ok(content) = std::fs::read_to_string(&file) {
                    match content.trim().parse::<u16>() {
                        Ok(port) if port != 0 => {
                            return Ok(IpcEndpoint {
                                port,
                                source: file.display().to_string(),
                            });
                        }
                        _ => notes.push(format!("{} no contiene un puerto válido", file.display())),
                    }
                }
            }
            dir = current.parent();
        }
    }

    let searched_text = if searched.is_empty() {
        "no hay directorio actual ni ZENITH_PROJECT_DIR".to_string()
    } else {
        searched
            .iter()
            .map(|path| path.display().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut message = format!(
        "editor is not running; offline mode is not implemented yet (rutas buscadas: {searched_text})"
    );
    if !notes.is_empty() {
        message.push_str(&format!(" [{}]", notes.join("; ")));
    }
    Err(message)
}

fn resolve_ipc_endpoint() -> Result<IpcEndpoint, String> {
    let env_port = env::var(IPC_PORT_ENV).ok();
    let current = env::current_dir().ok();
    let project = env::var_os(PROJECT_DIR_ENV).map(PathBuf::from);
    discover_ipc_endpoint(env_port.as_deref(), current.as_deref(), project.as_deref())
}

fn send_live(endpoint: &IpcEndpoint, payload: &str) -> Result<String, String> {
    let mut stream = TcpStream::connect(("127.0.0.1", endpoint.port)).map_err(|error| {
        format!(
            "no se pudo conectar con el editor en 127.0.0.1:{} (puerto de {}): {error}; abre un proyecto en GameDitor",
            endpoint.port, endpoint.source
        )
    })?;
    stream.write_all(payload.as_bytes()).map_err(|error| {
        format!(
            "no se pudo enviar la petición al editor en 127.0.0.1:{}: {error}",
            endpoint.port
        )
    })?;
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let mut buf = String::new();
    stream.read_to_string(&mut buf).map_err(|error| {
        format!(
            "no se pudo leer la respuesta del editor en 127.0.0.1:{}: {error}",
            endpoint.port
        )
    })?;
    Ok(buf)
}

fn print_help() {
    println!("zenith - ZenithEngine command-line interface");
    println!();
    println!("Usage:");
    println!(
        "  zenith create <cube|sphere|capsule|plane|light|camera|ui|empty> [-n|--name <name>] [-p|--position x y z] [-r|--rotation x y z] [-s|--scale x y z] [--parent <entity>]"
    );
    println!("  zenith move <entity> <x> <y> <z> [-a|--add]");
    println!("  zenith rotate <entity> <x> <y> <z> [-a|--add]");
    println!("  zenith scale <entity> <x> <y> <z> [-a|--add]");
    println!("  zenith add <entity> <physics|collider|script> [value/flags]");
    println!("  zenith remove <entity> <physics|collider|script>");
    println!("  zenith set <entity> <property> <value>");
    println!("  zenith rename <entity> <new_name>");
    println!("  zenith delete <entity>");
    println!("  zenith list");
    println!("  zenith inspect <entity>");
    println!("  zenith save");
    println!("  zenith --help");
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || args[0] == "help" || args[0] == "--help" || args[0] == "-h" {
        print_help();
        return;
    }
    let cmd = match parse(&args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("zenith: {e}");
            std::process::exit(1);
        }
    };
    if matches!(cmd, Command::Help) {
        print_help();
        return;
    }
    // Modo Live: enviar por TCP al editor activo.
    let req = Request {
        command: command_name(&cmd),
        args: command_to_json(&cmd),
    };
    let json = match serde_json::to_string(&req) {
        Ok(json) => json,
        Err(error) => {
            eprintln!("zenith: no se pudo serializar la petición: {error}");
            std::process::exit(1);
        }
    };
    let endpoint = match resolve_ipc_endpoint() {
        Ok(endpoint) => endpoint,
        Err(message) => {
            eprintln!("zenith: {message}");
            std::process::exit(1);
        }
    };
    let response = match send_live(&endpoint, &json) {
        Ok(response) => response,
        Err(message) => {
            eprintln!("zenith: {message}");
            std::process::exit(1);
        }
    };
    if let Ok(resp) = serde_json::from_str::<Response>(&response) {
        if resp.ok {
            println!("{}", resp.message);
            std::process::exit(0);
        }
        eprintln!("{}", resp.message);
        std::process::exit(1);
    }
    if response.trim().is_empty() {
        eprintln!(
            "zenith: el editor de 127.0.0.1:{} cerró la conexión sin responder",
            endpoint.port
        );
        std::process::exit(1);
    }
    println!("{response}");
    std::process::exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_create_with_flags() {
        let args = vec![
            "create".into(),
            "cube".into(),
            "-n".into(),
            "Player".into(),
            "-p".into(),
            "1".into(),
            "2".into(),
            "3".into(),
            "-s".into(),
            "1".into(),
            "1".into(),
            "3".into(),
            "--parent".into(),
            "World".into(),
        ];
        let cmd = parse(&args).unwrap();
        match cmd {
            Command::Create {
                kind,
                name,
                position,
                scale,
                parent,
                ..
            } => {
                assert_eq!(kind, "cube");
                assert_eq!(name.as_deref(), Some("Player"));
                assert_eq!(position, Some([1.0, 2.0, 3.0]));
                assert_eq!(scale, Some([1.0, 1.0, 3.0]));
                assert_eq!(parent.as_deref(), Some("World"));
            }
            _ => panic!("expected create"),
        }
    }

    #[test]
    fn parses_move_rotate_scale_with_add() {
        let m = parse(&[
            "move".into(),
            "Player".into(),
            "1".into(),
            "2".into(),
            "3".into(),
            "-a".into(),
        ])
        .unwrap();
        assert!(matches!(m, Command::Move { add: true, .. }));
        let r = parse(&[
            "rotate".into(),
            "Player".into(),
            "0".into(),
            "90".into(),
            "0".into(),
        ])
        .unwrap();
        assert!(matches!(r, Command::Rotate { add: false, .. }));
        let s = parse(&[
            "scale".into(),
            "Player".into(),
            "2".into(),
            "2".into(),
            "2".into(),
            "--add".into(),
        ])
        .unwrap();
        assert!(matches!(s, Command::Scale { add: true, .. }));
    }

    #[test]
    fn parses_add_remove_set_rename_delete() {
        let a = parse(&[
            "add".into(),
            "Player".into(),
            "physics".into(),
            "dynamic".into(),
        ])
        .unwrap();
        assert!(
            matches!(a, Command::Add { component, value: Some(v), .. } if component == "physics" && v == "dynamic")
        );
        let r = parse(&["remove".into(), "Player".into(), "collider".into()]).unwrap();
        assert!(matches!(r, Command::Remove { component, .. } if component == "collider"));
        let s = parse(&[
            "set".into(),
            "Player".into(),
            "position".into(),
            "1".into(),
            "2".into(),
            "3".into(),
        ])
        .unwrap();
        assert!(
            matches!(s, Command::Set { property, value, .. } if property == "position" && value == "1 2 3")
        );
        let rn = parse(&["rename".into(), "Player".into(), "Hero".into()]).unwrap();
        assert!(matches!(rn, Command::Rename { new_name, .. } if new_name == "Hero"));
        let d = parse(&["delete".into(), "Player".into()]).unwrap();
        assert!(matches!(d, Command::Delete { .. }));
    }

    #[test]
    fn parses_list_inspect_save_help() {
        assert!(matches!(parse(&["list".into()]).unwrap(), Command::List));
        assert!(matches!(
            parse(&["inspect".into(), "Player".into()]).unwrap(),
            Command::Inspect { .. }
        ));
        assert!(matches!(parse(&["save".into()]).unwrap(), Command::Save));
        assert!(matches!(parse(&[]).unwrap(), Command::Help));
        assert!(matches!(parse(&["--help".into()]).unwrap(), Command::Help));
    }

    #[test]
    fn rejects_unknown_and_missing_args() {
        assert!(parse(&["frobnicate".into()]).is_err());
        assert!(parse(&["create".into()]).is_err());
        assert!(parse(&["move".into(), "e".into()]).is_err());
        assert!(parse(&["add".into(), "e".into()]).is_err());
        assert!(parse(&["set".into(), "e".into()]).is_err());
        assert!(parse(&["rename".into(), "e".into()]).is_err());
        assert!(parse(&["delete".into()]).is_err());
        assert!(parse(&["inspect".into()]).is_err());
    }

    #[test]
    fn command_to_json_includes_fields() {
        let cmd = Command::Create {
            kind: "cube".into(),
            name: Some("P".into()),
            position: Some([1.0, 2.0, 3.0]),
            rotation: None,
            scale: None,
            parent: None,
        };
        let v = command_to_json(&cmd);
        assert_eq!(v["kind"], "cube");
        assert_eq!(v["name"], "P");
        assert_eq!(v["position"][1], 2.0);
    }

    fn temp_cli_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gng_cli_{}_{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("crear carpeta temporal");
        dir
    }

    #[test]
    fn env_ipc_port_takes_priority() {
        let endpoint = discover_ipc_endpoint(Some("43210"), None, None).expect("puerto de entorno");
        assert_eq!(endpoint.port, 43210);
        assert!(
            endpoint.source.contains(IPC_PORT_ENV),
            "{}",
            endpoint.source
        );
    }

    #[test]
    fn finds_port_file_walking_up_from_current_dir() {
        let dir = temp_cli_dir("cwd");
        let nested = dir.join("a").join("b");
        std::fs::create_dir_all(&nested).expect("subcarpetas");
        std::fs::create_dir_all(dir.join(".zenith")).expect(".zenith");
        std::fs::write(dir.join(".zenith").join("ipc.port"), "41234\n").expect("ipc.port");
        let endpoint =
            discover_ipc_endpoint(None, Some(&nested), None).expect("encuentra subiendo");
        assert_eq!(endpoint.port, 41234);
        assert!(endpoint.source.ends_with("ipc.port"), "{}", endpoint.source);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn finds_port_file_from_project_dir_outside_project() {
        let project = temp_cli_dir("project");
        let outside = temp_cli_dir("outside");
        std::fs::create_dir_all(project.join(".zenith")).expect(".zenith");
        std::fs::write(project.join(".zenith").join("ipc.port"), "51234").expect("ipc.port");
        let endpoint = discover_ipc_endpoint(None, Some(&outside), Some(&project))
            .expect("ZENITH_PROJECT_DIR");
        assert_eq!(endpoint.port, 51234);
        assert!(
            endpoint.source.contains(
                &project
                    .join(".zenith")
                    .join("ipc.port")
                    .display()
                    .to_string()
            ),
            "{}",
            endpoint.source
        );
        let _ = std::fs::remove_dir_all(&project);
        let _ = std::fs::remove_dir_all(&outside);
    }

    #[test]
    fn missing_editor_error_lists_every_searched_path() {
        let current = temp_cli_dir("missing_cwd");
        let project = temp_cli_dir("missing_project");
        let error = discover_ipc_endpoint(None, Some(&current), Some(&project))
            .expect_err("sin editor debe fallar");
        assert!(error.contains("editor is not running"), "{error}");
        assert!(
            error.contains(
                &current
                    .join(".zenith")
                    .join("ipc.port")
                    .display()
                    .to_string()
            ),
            "falta la ruta del cwd: {error}"
        );
        assert!(
            error.contains(
                &project
                    .join(".zenith")
                    .join("ipc.port")
                    .display()
                    .to_string()
            ),
            "falta la ruta del proyecto: {error}"
        );

        let invalid =
            discover_ipc_endpoint(Some("no-es-puerto"), None, None).expect_err("puerto inválido");
        assert!(invalid.contains("no es un puerto válido"), "{invalid}");
        let _ = std::fs::remove_dir_all(&current);
        let _ = std::fs::remove_dir_all(&project);
    }
}
