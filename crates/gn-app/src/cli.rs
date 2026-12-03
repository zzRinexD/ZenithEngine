//! Parseo de argumentos de línea de comandos, sin dependencias externas.

use std::{env, path::PathBuf, process};

#[derive(Debug, Default)]
pub struct Args {
    /// Escribir una captura en esta ruta cuando se alcance `frames`.
    pub screenshot: Option<PathBuf>,
    /// Número de frames a renderizar antes de capturar/salir.
    pub frames: Option<u32>,
}

const HELP: &str = "\
GameNgine

Uso:
  gn-app [OPCIONES]

Opciones:
  --screenshot <archivo.png>   Guarda una captura del framebuffer.
  --frames <N>                 Renderiza N frames y termina (0 = infinito).
  -h, --help                   Muestra esta ayuda.

Ejemplo:
  gn-app --screenshot out.png --frames 8
";

pub fn parse() -> Args {
    let mut args = Args::default();
    let mut iter = env::args_os().skip(1);

    while let Some(arg) = iter.next() {
        let text = arg.to_string_lossy();
        match text.as_ref() {
            "-h" | "--help" => {
                print!("{HELP}");
                process::exit(0);
            }
            "--screenshot" => {
                let value = iter
                    .next()
                    .unwrap_or_else(|| die("--screenshot necesita una ruta"));
                args.screenshot = Some(PathBuf::from(value));
            }
            "--frames" => {
                let value = iter
                    .next()
                    .unwrap_or_else(|| die("--frames necesita un número"));
                let n = value
                    .to_string_lossy()
                    .parse::<u32>()
                    .unwrap_or_else(|_| die("--frames debe ser un entero positivo"));
                args.frames = Some(n);
            }
            other if other.starts_with("--screenshot=") => {
                args.screenshot = Some(PathBuf::from(&other["--screenshot=".len()..]));
            }
            other if other.starts_with("--frames=") => {
                let n = other["--frames=".len()..]
                    .parse::<u32>()
                    .unwrap_or_else(|_| die("--frames debe ser un entero positivo"));
                args.frames = Some(n);
            }
            other => die(&format!("argumento desconocido: {other}")),
        }
    }

    args
}

fn die(message: &str) -> ! {
    eprintln!("error: {message}\n");
    eprint!("{HELP}");
    process::exit(2);
}
