//! Binario `zenith` de la CLI del editor (D142).
//!
//! Fase 2: parser completo en inglés estándar + cliente TCP Live hacia el
//! editor (IPC). El modo offline y el servidor IPC en gn-editor son subhitos
//! posteriores.

use serde::{Deserialize, Serialize};
use std::env;
use std::io::{Read, Write};
use std::net::TcpStream;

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

fn find_ipc_port() -> Option<u16> {
    let mut dir = env::current_dir().ok()?;
    loop {
        let port_file = dir.join(".zenith").join("ipc.port");
        if let Ok(content) = std::fs::read_to_string(&port_file) {
            if let Ok(port) = content.trim().parse::<u16>() {
                return Some(port);
            }
        }
        if !dir.pop() {
            break;
        }
    }
    None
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
    // Modo Live: intentar enviar por TCP al editor.
    if let Some(port) = find_ipc_port() {
        let req = Request {
            command: command_name(&cmd),
            args: command_to_json(&cmd),
        };
        let json = serde_json::to_string(&req).unwrap_or_default();
        match TcpStream::connect(("127.0.0.1", port)) {
            Ok(mut stream) => {
                let _ = stream.write_all(json.as_bytes());
                let _ = stream.shutdown(std::net::Shutdown::Write);
                let mut buf = String::new();
                let _ = stream.read_to_string(&mut buf);
                if let Ok(resp) = serde_json::from_str::<Response>(&buf) {
                    if resp.ok {
                        println!("{}", resp.message);
                        std::process::exit(0);
                    } else {
                        eprintln!("{}", resp.message);
                        std::process::exit(1);
                    }
                } else {
                    println!("{}", buf);
                    std::process::exit(0);
                }
            }
            Err(_) => {}
        }
    }
    // Modo Offline: no implementado aun.
    eprintln!("zenith: editor is not running; offline mode is not implemented yet");
    std::process::exit(1);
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
}
