//! Parseo de argumentos de línea de comandos, sin dependencias externas.

use std::{env, path::PathBuf, process};

use gn_core::redraw::parse_input_script;

use gn_core::redraw::RedrawMode;
use gn_math::Vec3;

#[derive(Debug, Default)]
pub struct Args {
    /// Escribir una captura en esta ruta cuando se alcance `frames`.
    pub screenshot: Option<PathBuf>,
    /// Número de frames a renderizar antes de capturar/salir.
    pub frames: Option<u32>,
    /// Tamaño inicial de la ventana, para pruebas de row pitch.
    pub size: Option<(u32, u32)>,
    /// Ángulo fijo (radianes) para captura determinista.
    pub time: Option<f32>,
    /// Invierte el winding a propósito (test de culling).
    pub flip_winding: bool,
    /// Dibuja dos cubos (test de depth).
    pub two_cubes: bool,
    /// Invierte el orden de dibujo (test de depth).
    pub reverse_order: bool,
    /// Cámara fija en (0,0,3) y cubo girando (regresión 2a).
    pub camera_fixed: bool,
    /// Cámara frontal y cubo sin rotar (prueba de textura).
    pub face_on: Option<u32>,
    /// Desactiva rejilla y gizmo (goldens anteriores).
    pub no_helpers: bool,
    /// Desactiva solo la rejilla (el gizmo sigue visible).
    pub no_grid: bool,
    /// Desactiva vsync (MAILBOX/IMMEDIATE; si no, FIFO con aviso).
    pub no_vsync: bool,
    /// Desactiva el pase y el muestreo de sombras (D75).
    pub no_shadows: bool,
    /// Radio del kernel PCF de sombras (0..=3, D76); `None` = valor por defecto.
    pub shadow_pcf: Option<u32>,
    /// Separación entre taps del PCF (1.0..=8.0, D77); `None` = por defecto.
    pub shadow_spread: Option<f32>,
    /// Política de fondo: `N` fps, `0` pausa, `off` a tope.
    pub background_fps: Option<String>,
    /// Depuración: oculta el modelo (mantiene helpers).
    pub debug_no_model: bool,
    /// Depuración: fuerza la política "sin foco" en el bucle real.
    pub debug_unfocused: bool,
    /// Depuración: carga y suelta el modelo N veces con frames entre medias.
    pub debug_reload: Option<u32>,
    /// Depuración: añade un handle de malla obsoleto a la lista de dibujo.
    pub debug_stale_mesh: bool,
    pub redraw_mode: RedrawMode,
    pub debug_exit_after_ms: Option<u64>,
    pub debug_redraw_trace: bool,
    /// Depuración: desactiva la regla de acciones sostenidas (D67).
    pub debug_no_hold: bool,
    /// Depuración: N frames de traza de cámara tras la primera tecla (30 por defecto).
    pub debug_camera_trace: Option<u8>,
    /// Depuración: fija una tecla de movimiento desde `<inicio_ms>`.
    pub debug_fake_key: Vec<(u64, winit::keyboard::KeyCode, bool)>,
    /// Depuración: loguea cada evento de teclado procesado por el Host.
    pub debug_key_trace: bool,
    /// Depuración: vuelca el mapa de sombras (f32 crudo) en esta ruta.
    pub debug_dump_shadowmap: Option<PathBuf>,
    pub debug_fake_mouse: bool,
    pub debug_force_capture: bool,
    pub redraw_grace_ms: Option<u32>,
    pub debug_input_script: Option<gn_core::redraw::InputScript>,
    pub light_dir: Option<(f32, f32, f32)>,
    pub light_intensity: Option<f32>,
    pub ambient: Option<f32>,
    pub no_light: bool,
    /// Luces direccionales extra (4e): una por cada `--extra-light`.
    pub extra_lights: Vec<ExtraLightArg>,
    /// DepuraciÃ³n: carga el mismo modelo dos veces sin soltar (cachÃ©).
    pub debug_double_load: bool,
    /// DepuraciÃ³n: recarga el modelo completo N veces (retirada antes de FIF+1).
    pub debug_reload_fast: Option<u32>,
    /// Órbita automática (goldens antiguos).
    pub orbit: bool,
    /// Posición inicial de la cámara.
    pub cam_pos: Option<(f32, f32, f32)>,
    /// Yaw inicial (radianes).
    pub cam_yaw: Option<f32>,
    /// Pitch inicial (radianes).
    pub cam_pitch: Option<f32>,
    /// Escena de demostración (p. ej. `hierarchy`).
    pub scene: Option<String>,
    pub exposure: Option<f32>,
    /// Carga un modelo `.glb`/`.gltf` y lo muestra.
    pub model: Option<std::path::PathBuf>,
    /// Arranca el juego exportado de esta carpeta (o .zenproj).
    pub game: Option<std::path::PathBuf>,
    /// Con `--game`: valida el paquete sin abrir ventana.
    pub validate: bool,
}

/// Una luz extra pedida por `--extra-light` (4e, D105): dirección
/// de propagación, intensidad, color lineal y si puede proyectar
/// sombra. Se suma a la luz principal de `--light-dir` y siguientes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ExtraLightArg {
    pub direction: (f32, f32, f32),
    pub intensity: f32,
    pub color: (f32, f32, f32),
    pub casts_shadow: bool,
}

const HELP: &str = "\
GameNgine

Uso:
  gn-app [OPCIONES]

Opciones:
  --screenshot <archivo.png>   Guarda una captura del framebuffer.
  --frames <N>                 Renderiza N frames y termina (0 = infinito).
  --size <W>x<H>               Tamaño inicial de la ventana (pruebas).
  --time <rad>                 Ángulo fijo del cubo (captura determinista).
  --flip-winding               Invierte el winding (test de culling).
  --two-cubes                  Dibuja dos cubos (test de depth).
  --reverse-order              Invierte el orden de dibujo (test de depth).
  --camera-fixed               Cámara fija y cubo girando (regresión 2a).
  --face-on [0..5]             Mira una cara de frente (0..5).
  --no-helpers                 Desactiva rejilla y gizmo.
  --no-grid                    Desactiva solo la rejilla (gizmo visible).
  --no-vsync                   Desactiva vsync (MAILBOX/IMMEDIATE; si no, FIFO).
  --no-shadows                 Desactiva el pase y el muestreo de sombras.
  --shadow-pcf <N>             Radio del PCF de sombras (0..3; 0 = sombra dura; por defecto 2).
  --shadow-spread <S>          Separación entre taps del PCF en texels (1.0..=6.0; con pcf >= 1, pcf*spread <= 6; por defecto 2.0).
  --background-fps <N|0|off>   Política sin foco: N fps, 0 pausa, off a tope.
  --debug-reload <N>           Carga y suelta el modelo COMPLETO N veces (frames entre).
  --debug-stale-mesh           Añade un handle de malla obsoleto (aviso único).
  --debug-fake-key <ms:tecla[:up]>  Inyecta un evento de teclado en <ms> (teclas W/A/S/D/Space/C/Q/E).
  --debug-key-trace            Loguea cada evento de teclado procesado por el Host.
  --debug-dump-shadowmap <ruta>  Vuelca el mapa de sombras (f32 LE 4096x4096, sin cabecera) en el frame de --frames; se omite con --no-light.
  --debug-camera-trace[=N]      Traza N frames (30 por defecto) tras la primera tecla.
  --debug-no-hold              Desactiva la regla de acciones sostenidas (comparar).
  --orbit                      Órbita automática de la cámara.
  --cam-pos <x,y,z>            Posición inicial de la cámara.
  --cam-yaw <rad>              Yaw inicial.
  --cam-pitch <rad>            Pitch inicial.
  --extra-light <dir;int;color;sombra>  Luz direccional extra repetible (4e): dir=x,y,z no nulo; int=intensidad; color=r,g,b; sombra=0|1. Ej.: --extra-light -0.8,-0.5,-0.6;0.7;1,0.85,0.7;0
  --scene <nombre>             Escena de demostración (hierarchy|shadows|pbr).
  --model <ruta>               Carga un modelo .glb/.gltf.
  --game <ruta>                Juega un proyecto exportado (carpeta o .zenproj).
  --validate                   Con --game: valida el paquete sin abrir ventana.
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
            "--size" => {
                let value = iter.next().unwrap_or_else(|| die("--size necesita WxH"));
                args.size = Some(parse_size(&value.to_string_lossy()));
            }
            other if other.starts_with("--size=") => {
                args.size = Some(parse_size(&other["--size=".len()..]));
            }
            "--time" => {
                let value = iter
                    .next()
                    .unwrap_or_else(|| die("--time necesita un número"));
                args.time = Some(
                    value
                        .to_string_lossy()
                        .parse::<f32>()
                        .unwrap_or_else(|_| die("--time debe ser un número")),
                );
            }
            other if other.starts_with("--time=") => {
                args.time = Some(
                    other["--time=".len()..]
                        .parse::<f32>()
                        .unwrap_or_else(|_| die("--time debe ser un número")),
                );
            }
            "--flip-winding" => args.flip_winding = true,
            "--two-cubes" => args.two_cubes = true,
            "--reverse-order" => args.reverse_order = true,
            "--camera-fixed" => args.camera_fixed = true,
            "--face-on" => {
                let value = iter
                    .next()
                    .unwrap_or_else(|| die("--face-on necesita 0..5"));
                args.face_on = Some(
                    value
                        .to_string_lossy()
                        .parse::<u32>()
                        .unwrap_or_else(|_| die("--face-on debe ser 0..5")),
                );
            }
            other if other.starts_with("--face-on=") => {
                args.face_on = Some(
                    other["--face-on=".len()..]
                        .parse::<u32>()
                        .unwrap_or_else(|_| die("--face-on debe ser 0..5")),
                );
            }
            "--no-helpers" => args.no_helpers = true,
            "--no-grid" => args.no_grid = true,
            "--no-vsync" => args.no_vsync = true,
            "--no-shadows" => args.no_shadows = true,
            "--shadow-pcf" => {
                let value = iter
                    .next()
                    .unwrap_or_else(|| die("--shadow-pcf necesita un número 0..=3"));
                let radius: u32 = value
                    .to_string_lossy()
                    .parse()
                    .unwrap_or_else(|_| die("--shadow-pcf: número inválido (0..=3)"));
                if radius > 3 {
                    die("--shadow-pcf debe estar entre 0 y 3");
                }
                args.shadow_pcf = Some(radius);
            }
            "--shadow-spread" => {
                let value = iter
                    .next()
                    .unwrap_or_else(|| die("--shadow-spread necesita un número"));
                let spread: f32 = value
                    .to_string_lossy()
                    .parse()
                    .unwrap_or_else(|_| die("--shadow-spread: número inválido"));
                args.shadow_spread = Some(spread);
            }
            "--background-fps" => {
                let value = iter
                    .next()
                    .unwrap_or_else(|| die("--background-fps necesita N|0|off"));
                args.background_fps = Some(value.to_string_lossy().to_string());
            }
            "--debug-no-model" => args.debug_no_model = true,
            "--debug-unfocused" => args.debug_unfocused = true,
            "--debug-reload" => {
                let value = iter
                    .next()
                    .unwrap_or_else(|| die("--debug-reload necesita un número"));
                args.debug_reload = Some(
                    value
                        .to_string_lossy()
                        .parse::<u32>()
                        .unwrap_or_else(|_| die("--debug-reload debe ser un entero ≥ 0")),
                );
            }
            other if other.starts_with("--debug-reload=") => {
                args.debug_reload = Some(
                    other["--debug-reload=".len()..]
                        .parse::<u32>()
                        .unwrap_or_else(|_| die("--debug-reload debe ser un entero ≥ 0")),
                );
            }
            "--debug-stale-mesh" => args.debug_stale_mesh = true,
            "--debug-redraw-trace" => args.debug_redraw_trace = true,
            "--debug-no-hold" => args.debug_no_hold = true,
            "--debug-camera-trace" => args.debug_camera_trace = Some(30),
            other if other.starts_with("--debug-camera-trace=") => {
                args.debug_camera_trace = Some(
                    other["--debug-camera-trace=".len()..]
                        .parse::<u8>()
                        .unwrap_or_else(|_| die("--debug-camera-trace=N inválido")),
                );
            }
            "--debug-fake-key" => {
                let value = iter
                    .next()
                    .unwrap_or_else(|| die("--debug-fake-key necesita inicio_ms:tecla"));
                args.debug_fake_key
                    .push(parse_fake_key(&value.to_string_lossy()));
            }
            "--debug-key-trace" => args.debug_key_trace = true,
            "--debug-dump-shadowmap" => {
                let value = iter
                    .next()
                    .unwrap_or_else(|| die("--debug-dump-shadowmap necesita una ruta"));
                args.debug_dump_shadowmap = Some(PathBuf::from(value));
            }
            "--debug-fake-mouse" => args.debug_fake_mouse = true,
            "--debug-force-capture" => args.debug_force_capture = true,
            "--debug-input-script" => {
                let v = iter
                    .next()
                    .unwrap_or_else(|| die("--debug-input-script necesita a:b:p"));
                args.debug_input_script = Some(match parse_input_script(&v.to_string_lossy()) {
                    Ok(s) => s,
                    Err(e) => die(&format!("--debug-input-script: {e}")),
                });
            }
            "--redraw-grace-ms" => {
                let v = iter
                    .next()
                    .unwrap_or_else(|| die("--redraw-grace-ms necesita número"));
                args.redraw_grace_ms = Some(
                    v.to_string_lossy()
                        .parse()
                        .unwrap_or_else(|_| die("--redraw-grace-ms entero")),
                );
            }
            "--light-dir" => {
                let v = iter
                    .next()
                    .unwrap_or_else(|| die("--light-dir necesita x,y,z"));
                let d = parse_vec3(&v.to_string_lossy());
                let vec = Vec3::new(d.0, d.1, d.2);
                if vec == Vec3::ZERO || !vec.is_finite() {
                    die("--light-dir debe ser un vector no nulo y finito");
                }
                args.light_dir = Some(d);
            }
            "--light-intensity" => {
                let v = iter
                    .next()
                    .unwrap_or_else(|| die("--light-intensity necesita f"));
                args.light_intensity = Some(
                    v.to_string_lossy()
                        .parse()
                        .unwrap_or_else(|_| die("--light-intensity inválido")),
                );
            }
            "--ambient" => {
                let v = iter.next().unwrap_or_else(|| die("--ambient necesita f"));
                args.ambient = Some(
                    v.to_string_lossy()
                        .parse()
                        .unwrap_or_else(|_| die("--ambient inválido")),
                );
            }
            "--exposure" => {
                let v = iter.next().unwrap_or_else(|| die("--exposure necesita f"));
                args.exposure = Some(
                    v.to_string_lossy()
                        .parse()
                        .unwrap_or_else(|_| die("--exposure inválido")),
                );
            }
            "--no-light" => args.no_light = true,
            "--extra-light" => {
                let v = iter
                    .next()
                    .unwrap_or_else(|| die("--extra-light necesita <dir;int;color;sombra>"));
                match parse_extra_light(&v.to_string_lossy()) {
                    Ok(light) => args.extra_lights.push(light),
                    Err(err) => die(&err),
                }
            }
            "--debug-exit-after-ms" => {
                let value = iter
                    .next()
                    .unwrap_or_else(|| die("--debug-exit-after-ms necesita un número"));
                args.debug_exit_after_ms = Some(
                    value
                        .to_string_lossy()
                        .parse::<u64>()
                        .unwrap_or_else(|_| die("--debug-exit-after-ms debe ser entero")),
                );
            }
            "--redraw" => {
                let value = iter
                    .next()
                    .unwrap_or_else(|| die("--redraw necesita continuous|ondemand"));
                args.redraw_mode = match value.to_string_lossy().as_ref() {
                    "continuous" => RedrawMode::Continuous,
                    "ondemand" => RedrawMode::OnDemand,
                    _ => die("--redraw debe ser continuous|ondemand"),
                };
            }
            "--debug-double-load" => args.debug_double_load = true,
            "--debug-reload-fast" => {
                let value = iter
                    .next()
                    .unwrap_or_else(|| die("--debug-reload-fast necesita un nÃºmero"));
                args.debug_reload_fast = Some(
                    value
                        .to_string_lossy()
                        .parse::<u32>()
                        .unwrap_or_else(|_| die("--debug-reload-fast debe ser un entero â‰¥ 0")),
                );
            }
            "--orbit" => args.orbit = true,
            "--scene" => {
                let value = iter
                    .next()
                    .unwrap_or_else(|| die("--scene necesita un nombre"));
                args.scene = Some(value.to_string_lossy().to_string());
            }
            "--model" => {
                let value = iter
                    .next()
                    .unwrap_or_else(|| die("--model necesita una ruta"));
                args.model = Some(std::path::PathBuf::from(value));
            }
            "--game" => {
                let value = iter
                    .next()
                    .unwrap_or_else(|| die("--game necesita una ruta"));
                args.game = Some(std::path::PathBuf::from(value));
            }
            other if other.starts_with("--game=") => {
                args.game = Some(std::path::PathBuf::from(&other["--game=".len()..]));
            }
            "--validate" => args.validate = true,
            other if other.starts_with("--scene=") => {
                args.scene = Some(other["--scene=".len()..].to_string());
            }
            "--cam-pos" => {
                let value = iter
                    .next()
                    .unwrap_or_else(|| die("--cam-pos necesita x,y,z"));
                args.cam_pos = Some(parse_vec3(&value.to_string_lossy()));
            }
            "--cam-yaw" => {
                let value = iter.next().unwrap_or_else(|| die("--cam-yaw necesita rad"));
                args.cam_yaw = Some(
                    value
                        .to_string_lossy()
                        .parse::<f32>()
                        .unwrap_or_else(|_| die("--cam-yaw inválido")),
                );
            }
            "--cam-pitch" => {
                let value = iter
                    .next()
                    .unwrap_or_else(|| die("--cam-pitch necesita rad"));
                args.cam_pitch = Some(
                    value
                        .to_string_lossy()
                        .parse::<f32>()
                        .unwrap_or_else(|_| die("--cam-pitch inválido")),
                );
            }
            other => die(&format!("argumento desconocido: {other}")),
        }
    }

    // Regla del filtro de sombras (D77), después de leer ambos flags: el
    // orden de los argumentos no importa. Un valor inválido es error de uso
    // aunque se pase --no-shadows.
    let pcf = args.shadow_pcf.unwrap_or(2);
    let spread = args.shadow_spread.unwrap_or(2.0);
    if let Err(message) = validate_shadow_filter(pcf, spread) {
        die(&message);
    }
    args
}

/// Regla del filtro de sombras (D77): `spread` en 1.0..=6.0 y, con `pcf >= 1`,
/// `pcf*spread <= 6` (huella máxima de 6 texels).
pub fn validate_shadow_filter(pcf: u32, spread: f32) -> Result<(), String> {
    if !spread.is_finite() || !(1.0..=6.0).contains(&spread) {
        return Err(format!(
            "--shadow-spread debe estar entre 1.0 y 6.0 (recibido {spread})"
        ));
    }
    if pcf >= 1 && (pcf as f32) * spread > 6.0 {
        return Err(format!(
            "--shadow-pcf {pcf} con --shadow-spread {spread} da una huella de {:.2} texels; el límite es 6.0 (pcf*spread <= 6): baja el spread o el pcf",
            pcf as f32 * spread
        ));
    }
    Ok(())
}

fn parse_size(text: &str) -> (u32, u32) {
    let (width, height) = text
        .split_once(['x', 'X'])
        .unwrap_or_else(|| die("--size debe tener el formato WxH"));
    let width = width
        .parse::<u32>()
        .unwrap_or_else(|_| die("--size: ancho inválido"));
    let height = height
        .parse::<u32>()
        .unwrap_or_else(|_| die("--size: alto inválido"));
    (width, height)
}

/// `"3000:W"` → (3000, KeyW). Teclas admitidas: W/A/S/D, Space y C.
/// `"3000:W"` → (3000, KeyW, pressed); `"3000:W:up"` → (3000, KeyW, released).
fn parse_fake_key(text: &str) -> (u64, winit::keyboard::KeyCode, bool) {
    use winit::keyboard::KeyCode;
    let mut parts = text.split(':');
    let ms = parts
        .next()
        .unwrap_or_else(|| die("--debug-fake-key necesita inicio_ms:tecla"));
    let ms = ms
        .parse::<u64>()
        .unwrap_or_else(|_| die("--debug-fake-key: inicio_ms inválido"));
    let key = parts
        .next()
        .unwrap_or_else(|| die("--debug-fake-key necesita inicio_ms:tecla"));
    let key = match key {
        "W" => KeyCode::KeyW,
        "A" => KeyCode::KeyA,
        "S" => KeyCode::KeyS,
        "D" => KeyCode::KeyD,
        "Space" => KeyCode::Space,
        "C" => KeyCode::KeyC,
        "Q" => KeyCode::KeyQ,
        "E" => KeyCode::KeyE,
        other => die(&format!("--debug-fake-key: tecla desconocida {other}")),
    };
    let pressed = match parts.next() {
        None => true,
        Some("up") => false,
        Some(other) => die(&format!("--debug-fake-key: sufijo desconocido {other}")),
    };
    (ms, key, pressed)
}

/// Parsea un `--extra-light` (4e): `<dir-x>,<dir-y>,<dir-z>;<intensidad>;<r>,<g>,<b>;<0|1>`.
/// La dirección debe ser no nula y todo finito; cualquier campo que
/// falte o sobre es error con el formato esperado, sin tocar nada.
fn parse_extra_light(spec: &str) -> Result<ExtraLightArg, String> {
    let formato = "formato: --extra-light <dir-x,dir-y,dir-z>;<intensidad>;<r,g,b>;<0|1>";
    let fields: Vec<&str> = spec.split(';').collect();
    if fields.len() != 4 {
        return Err(format!(
            "--extra-light necesita 4 campos separados por ';' (recibido '{spec}'); {formato}"
        ));
    }
    let vec3 = |text: &str, name: &str| -> Result<(f32, f32, f32), String> {
        let parts: Vec<&str> = text.split(',').collect();
        if parts.len() != 3 {
            return Err(format!(
                "--extra-light: {name} debe tener 3 componentes (recibido '{text}'); {formato}"
            ));
        }
        let mut values = [0.0f32; 3];
        for (slot, part) in parts.iter().enumerate() {
            values[slot] = part.trim().parse::<f32>().map_err(|_| {
                format!("--extra-light: {name} no es un número ('{part}'); {formato}")
            })?;
            if !values[slot].is_finite() {
                return Err(format!(
                    "--extra-light: {name} debe ser finito (recibido '{text}'); {formato}"
                ));
            }
        }
        Ok((values[0], values[1], values[2]))
    };
    let direction = vec3(fields[0].trim(), "la dirección")?;
    if direction == (0.0, 0.0, 0.0) {
        return Err(format!(
            "--extra-light: la dirección no puede ser nula; {formato}"
        ));
    }
    let intensity: f32 = fields[1].trim().parse().map_err(|_| {
        format!(
            "--extra-light: la intensidad no es un número ('{}'); {formato}",
            fields[1]
        )
    })?;
    if !intensity.is_finite() {
        return Err(format!(
            "--extra-light: la intensidad debe ser finita (recibido '{}'); {formato}",
            fields[1]
        ));
    }
    let color = vec3(fields[2].trim(), "el color")?;
    let casts_shadow = match fields[3].trim() {
        "0" => false,
        "1" => true,
        other => {
            return Err(format!(
                "--extra-light: la sombra debe ser 0 o 1 (recibido '{other}'); {formato}"
            ));
        }
    };
    Ok(ExtraLightArg {
        direction,
        intensity,
        color,
        casts_shadow,
    })
}

fn parse_vec3(text: &str) -> (f32, f32, f32) {
    let parts: Vec<&str> = text.split(',').collect();
    if parts.len() != 3 {
        die("--cam-pos debe tener el formato x,y,z");
    }
    let parse = |s: &str| {
        s.trim()
            .parse::<f32>()
            .unwrap_or_else(|_| die("--cam-pos inválido"))
    };
    (parse(parts[0]), parse(parts[1]), parse(parts[2]))
}

pub fn die(message: &str) -> ! {
    eprintln!("error: {message}\n");
    eprint!("{HELP}");
    process::exit(2);
}

#[cfg(test)]
mod shadow_filter_tests {
    use super::validate_shadow_filter;

    #[test]
    fn validate_shadow_filter_table() {
        let cases: &[(u32, f32, bool)] = &[
            (2, 0.5, false),
            (0, 1.0, true),
            (0, 6.0, true),
            (0, 6.5, false),
            (2, f32::NAN, false),
            (2, f32::INFINITY, false),
            (2, 3.0, true),
            (2, 3.5, false),
            (3, 2.0, true),
            (3, 2.5, false),
            (1, 6.0, true),
            (0, 6.0, true),
            (0, 6.5, false),
            (2, 4.0, false),
            (2, 2.0, true),
        ];
        for (pcf, spread, expected) in cases {
            let result = validate_shadow_filter(*pcf, *spread);
            eprintln!("validate({pcf}, {spread}) = {result:?}");
            assert_eq!(result.is_ok(), *expected, "caso ({pcf}, {spread})");
        }
    }
}

#[cfg(test)]
mod extra_light_tests {
    use super::{ExtraLightArg, parse_extra_light};

    /// 4e (D105): el formato completo parsea campo a campo.
    #[test]
    fn parses_a_full_extra_light_spec() {
        let light = parse_extra_light("-0.8,-0.5,-0.6;0.7;1,0.85,0.7;0").expect("spec válido");
        assert_eq!(
            light,
            ExtraLightArg {
                direction: (-0.8, -0.5, -0.6),
                intensity: 0.7,
                color: (1.0, 0.85, 0.7),
                casts_shadow: false,
            }
        );
        let with_shadow = parse_extra_light("1,-1,0;0.85;1,1,1;1").expect("spec válido");
        assert!(with_shadow.casts_shadow);
        assert_eq!(with_shadow.direction, (1.0, -1.0, 0.0));
    }

    /// 4e: cada campo inválido se rechaza con el formato esperado.
    #[test]
    fn rejects_malformed_extra_light_specs() {
        for spec in [
            "-1,0,0;0.7;1,1,1",         // falta la sombra
            "-1,0,0;0.7;1,1,1;0;extra", // sobra un campo
            "0,0,0;0.7;1,1,1;0",        // dirección nula
            "NaN,0,0;0.7;1,1,1;0",      // dirección no finita
            "-1,0;0.7;1,1,1;0",         // dirección de 2 componentes
            "-1,0,0;inf;1,1,1;0",       // intensidad no finita
            "-1,0,0;0.7;1,1;0",         // color de 2 componentes
            "-1,0,0;0.7;1,1,1;si",      // sombra que no es 0/1
            "x,y,z;0.7;1,1,1;0",        // no numérico
        ] {
            let err = parse_extra_light(spec).unwrap_err();
            assert!(
                err.contains("--extra-light") && err.contains("formato"),
                "spec {spec:?}: error sin formato esperado: {err}"
            );
        }
    }
}
