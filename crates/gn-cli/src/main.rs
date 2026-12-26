//! Binario `zenith` de la CLI del editor (D142).
//!
//! Fase 1: parser en inglés estándar + ayuda. El puente IPC con el editor
//! y la terminal real del SO se implementan en subhitos posteriores.

use std::env;

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() <= 1 || args[1] == "--help" || args[1] == "-h" {
        print_help();
        return;
    }
    // Modo Live: buscar .zenith/ipc.port subiendo desde el directorio actual.
    if let Some(port) = find_ipc_port() {
        println!("IPC port found: {port} (live mode not yet wired)");
    }
    println!("zenith: command received: {}", args[1..].join(" "));
    println!("(offline execution not yet implemented)");
}

fn print_help() {
    println!("zenith - ZenithEngine command-line interface");
    println!();
    println!("Usage:");
    println!("  zenith create <cube|sphere|capsule|plane|light|camera|ui|empty> [-n|--name <name>] [-p|--position x y z] [-r|--rotation x y z] [-s|--scale x y z] [--parent <entity>]");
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