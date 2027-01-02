//! Runtime standalone de Zenith Engine: ejecuta un juego exportado sin
//! herramientas de editor.
//!
//! Uso:
//!   gn-runtime                     Auto-detecta el `.zenproj` junto al .exe.
//!   gn-runtime --game <ruta>       Carpeta del juego o su `.zenproj`.
//!   gn-runtime --game <ruta> --validate   Valida el paquete sin ventana.
//!
//! La ventana del juego no tiene rejilla, ejes, cámara libre ni captura de
//! cursor: solo el nombre del juego como título. El bucle ejecuta la escena
//! con `gn-script`, `gn-physics` y `gn-audio`.

// En Windows release no se abre una consola negra al ejecutar el .exe.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod game;

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    process,
    sync::Arc,
};

use gn_core::{
    Camera,
    redraw::RedrawMode,
    store::{Handle, MeshTag},
};
use gn_log::{assert_clean, error, info, warn};
use gn_math::Vec3;
use gn_platform::{App, InputState, WindowDesc};
use gn_project::AssetSource;
use gn_rhi::{Context, DrawItem, MaterialHandle, Renderer};
use gn_script::{
    UiAnchor as ScriptUiAnchor, UiDock as ScriptUiDock, UiPresence as ScriptUiPresence,
    preview_ui_visual,
};
use winit::{
    event::WindowEvent,
    keyboard::KeyCode,
    window::{CursorGrabMode, Window},
};

const HELP: &str = "\
gn-runtime: ejecuta un juego exportado de Zenith Engine

Uso:
  gn-runtime [--game <carpeta|.zenproj>] [--validate]

Opciones:
  --game <ruta>   Carpeta del juego exportado o su archivo .zenproj.
                  Sin argumento se busca el .zenproj junto al ejecutable.
  --validate      Carga el manifiesto y la escena, resuelve texturas,
                  modelos y colliders, e informa sin abrir ventana.
  -h, --help      Muestra esta ayuda.
";

/// Argumentos del runtime.
#[derive(Debug, Default)]
struct Args {
    game: Option<PathBuf>,
    validate: bool,
    help: bool,
}

fn parse_args() -> Args {
    let mut args = Args::default();
    let mut iter = std::env::args_os().skip(1);
    while let Some(arg) = iter.next() {
        let text = arg.to_string_lossy();
        match text.as_ref() {
            "-h" | "--help" => args.help = true,
            "--validate" => args.validate = true,
            "--game" => {
                let value = iter
                    .next()
                    .unwrap_or_else(|| die("--game necesita una ruta"));
                args.game = Some(PathBuf::from(value));
            }
            other if other.starts_with("--game=") => {
                args.game = Some(PathBuf::from(&other["--game=".len()..]));
            }
            other => die(&format!("argumento desconocido: {other}")),
        }
    }
    args
}

fn die(message: &str) -> ! {
    eprintln!("error: {message}\n\n{HELP}");
    process::exit(2);
}

/// Sin argumentos: el `.zenproj` que haya junto al ejecutable.
fn auto_detect() -> Option<PathBuf> {
    if std::env::args_os().len() != 1 {
        return None;
    }
    let exe = std::env::current_exe().ok()?;
    game::find_project_file(exe.parent()?)
}

fn main() {
    let args = parse_args();
    if args.help {
        print!("{HELP}");
        return;
    }
    gn_log::init();
    let project_path = args.game.clone().or_else(auto_detect);
    let project = match project_path {
        Some(path) => match game::load_project(&path) {
            Ok(project) => project,
            Err(err) => {
                error!("runtime: {err}");
                process::exit(1);
            }
        },
        None => {
            die("no hay ningún juego: usa --game <ruta> o coloca el .zenproj junto al ejecutable")
        }
    };
    if args.validate {
        match game::validate(&project) {
            Ok(validation) => {
                info!(
                    "runtime: paquete válido «{}»: escena {}, {} entidades, {} scripts, {} mallas, {} texturas, {} colliders de malla",
                    validation.name,
                    validation.scene.display(),
                    validation.entities,
                    validation.scripts,
                    validation.meshes,
                    validation.textures,
                    validation.collision_meshes
                );
                return;
            }
            Err(err) => {
                error!("runtime: paquete no válido: {err}");
                process::exit(1);
            }
        }
    }
    let window = project.window_config().window;
    let (width, height) = if let Some(config) = &project.zen_config {
        if config.window_mode == gn_project::WindowMode::Windowed {
            (config.resolution[0], config.resolution[1])
        } else {
            window.resolution()
        }
    } else {
        window.resolution()
    };
    let desc = WindowDesc {
        // Título inicial: zen.config.window_title si no está vacío; si no,
        // nombre de la escena cargada (D137).
        title: game::initial_window_title(&project),
        width,
        height,
        maximized: window.maximized(),
        fullscreen: window.fullscreen(),
        // Un juego no captura el cursor con el botón derecho.
        capture_mouse: false,
        // En un juego Esc es una tecla más (pausa, menú...): no cierra.
        escape_quits: false,
        // Sin límite de 15 FPS al perder el foco.
        background_fps: None,
        redraw: RedrawMode::Continuous,
        ..WindowDesc::default()
    };
    let app = RuntimeApp::new(project);
    if let Err(err) = gn_platform::run(desc, app) {
        error!("runtime: no se pudo abrir la ventana: {err}");
        process::exit(1);
    }
}

/// Aplica el transform declarativo (position/size/rotation) declarado en
/// los scripts `.lua` de las entidades UI sobre su `Transform2D`, igual
/// que hace el editor en `ui_preview` (D132). Usa el último script de
/// cada entidad (gana la última instancia).
pub(crate) fn apply_ui_visual_transforms(world: &mut gn_scene::World, asset_source: &AssetSource) {
    let entities: Vec<gn_scene::Entity> = world.entities();
    for entity in entities {
        let Some(ui) = world.ui_of(entity) else {
            continue;
        };
        let Some(current_transform) = world.transform2d_of(entity) else {
            continue;
        };
        let scripts = world.scripts_of(entity);
        if scripts.is_empty() {
            continue;
        }
        let Some(last_entry) = scripts.last() else {
            continue;
        };
        let script_path = &last_entry.path;
        let source = match asset_source.read_text(script_path) {
            Some(source) => source,
            None => continue,
        };
        let presence = match ui.presence {
            gn_scene::UiPresence::Incidental => ScriptUiPresence::Incidental,
            gn_scene::UiPresence::Diegetic => ScriptUiPresence::Diegetic,
        };
        let anchor = ScriptUiAnchor {
            x: ui.anchor.0.x,
            y: ui.anchor.0.y,
        };
        let dock = match ui.dock {
            gn_scene::UiDock::None => ScriptUiDock::None,
            gn_scene::UiDock::Top => ScriptUiDock::Top,
            gn_scene::UiDock::Bottom => ScriptUiDock::Bottom,
            gn_scene::UiDock::Left => ScriptUiDock::Left,
            gn_scene::UiDock::Right => ScriptUiDock::Right,
            gn_scene::UiDock::Fill => ScriptUiDock::Fill,
        };
        let visual = match preview_ui_visual(
            &source,
            ui.layer,
            presence,
            anchor,
            dock,
            ui.tab_stop,
            ui.tab_index,
        ) {
            Ok(visual) => visual,
            Err(err) => {
                warn!(
                    "runtime: no se pudo previsualizar el script UI {}: {err}",
                    last_entry.path
                );
                continue;
            }
        };
        if visual.transform.is_empty() {
            continue;
        }
        let current = gn_script::Transform2DState {
            position: current_transform.position.to_array(),
            position_z: current_transform.position_z,
            size: current_transform.size.to_array(),
            rotation: current_transform.rotation,
            rotation_3d: current_transform.rotation_3d,
            plane: match current_transform.plane {
                gn_scene::UiPlane::Xy => gn_script::UiPlane::Xy,
                gn_scene::UiPlane::Xz => gn_script::UiPlane::Xz,
                gn_scene::UiPlane::Zy => gn_script::UiPlane::Zy,
            },
        };
        let next = visual.transform.merged(current);
        if next == current {
            continue;
        }
        let _ = world.insert(
            entity,
            gn_scene::Transform2D {
                position: gn_math::Vec2::from(next.position),
                position_z: next.position_z,
                size: gn_math::Vec2::from(next.size),
                rotation: next.rotation,
                rotation_3d: next.rotation_3d,
                plane: current_transform.plane,
            },
        );
    }
    // El hit-test y el dibujo de la UI leen `GlobalTransform2D`: sin propagar,
    // los transforms aplicados aquí no llegan al primer frame (D132/D133).
    world.propagate();
}

/// Estado de captura de cursor efectivamente aplicado a la ventana, para
/// evitar repetir `set_cursor_grab`/`warn!` en cada frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AppliedCursor {
    locked: bool,
    focused: bool,
    viewport_captured: bool,
    visible: bool,
    /// 0 = None, 1 = Locked, 2 = Confined.
    grab: u8,
}

/// ¿Debe capturarse el cursor? Solo si el juego lo pidió, hay foco y el
/// Viewport ya lo capturó (clic). Pura para poder probarla sin ventana.
fn should_capture_cursor(locked: bool, focused: bool, viewport_captured: bool) -> bool {
    locked && focused && viewport_captured
}

/// Aplicación mínima del juego: renderer Vulkan + sesión de juego.
struct RuntimeApp {
    project: game::GameProject,
    renderer: Option<Renderer>,
    context: Option<Arc<Context>>,
    session: Option<game::GameSession>,
    camera: Camera,
    size: (u32, u32),
    minimized: bool,
    focused: bool,
    viewport_captured: bool,
    applied_cursor: Option<AppliedCursor>,
    exit_requested: bool,
    previous_keys: HashSet<KeyCode>,
    /// Botón izquierdo mantenido y sus flancos, para la UI (D128).
    left_down: bool,
    left_pressed: bool,
    left_released: bool,
    /// Posición del cursor en el espacio 2D de la UI (píxeles físicos de la
    /// ventana, igual que el viewport y el renderer) y si está dentro (D137).
    pointer: game::PointerState,
    cursor_delta: (f32, f32),
    /// Botón derecho/medio mantenido y flancos (D137).
    right_down: bool,
    right_pressed: bool,
    right_released: bool,
    middle_down: bool,
    middle_pressed: bool,
    middle_released: bool,
    /// Imágenes de UI decodificadas (ruta -> RGBA8) para no releerlas por frame.
    ui_texture_cache: std::collections::HashMap<String, Option<(u32, u32, Vec<u8>)>>,
}

impl RuntimeApp {
    fn new(project: game::GameProject) -> Self {
        Self {
            project,
            renderer: None,
            context: None,
            session: None,
            camera: Camera::new(Vec3::new(0.0, 2.0, 6.0), 0.0, -0.3),
            size: (1280, 720),
            minimized: false,
            focused: true,
            viewport_captured: true,
            applied_cursor: None,
            exit_requested: false,
            previous_keys: HashSet::new(),
            left_down: false,
            left_pressed: false,
            left_released: false,
            pointer: game::PointerState::default(),
            cursor_delta: (0.0, 0.0),
            right_down: false,
            right_pressed: false,
            right_released: false,
            middle_down: false,
            middle_pressed: false,
            middle_released: false,
            ui_texture_cache: std::collections::HashMap::new(),
        }
    }

    /// Carga la escena inicial y arranca su sesión de juego.
    fn start_game(&mut self) {
        let project = self.project.clone();
        let text = match self
            .project
            .asset_source
            .read_text(self.project.scene.to_str().unwrap_or_default())
        {
            Some(text) => text,
            None => {
                error!("runtime: no se pudo leer {}", self.project.scene.display());
                process::exit(1);
            }
        };
        let scene = match gn_scene::SceneFile::from_json(&text) {
            Ok(scene) => scene,
            Err(err) => {
                error!("runtime: escena inválida: {err}");
                process::exit(1);
            }
        };
        let mut world = match gn_scene::World::from_scene(&scene) {
            Ok(world) => world,
            Err(err) => {
                error!("runtime: no se pudo construir el mundo: {err}");
                process::exit(1);
            }
        };
        let asset_source = self.project.asset_source.clone();
        let collision_meshes = self.upload_game_assets(&asset_source, &mut world);
        sync_camera(&mut self.camera, &world);
        let mut session = game::GameSession::with_collision_meshes(
            project.root.clone(),
            project.asset_source.clone(),
            world,
            collision_meshes,
        );
        session.viewport_size = self.size;
        // D133: layout 2D resuelto contra el viewport actual.
        session
            .world
            .set_ui_viewport(gn_scene::VIRTUAL_UI_WIDTH, gn_scene::VIRTUAL_UI_HEIGHT);
        // D132: aplicar position/size/rotation declarados en los scripts .lua
        // de las entidades UI antes del primer frame, igual que el editor en
        // ui_preview, para que un botón no tenga size = (0, 0) ni posición
        // desfasada en runtime.
        apply_ui_visual_transforms(&mut session.world, &self.project.asset_source);
        session.start();
        info!("runtime: juego «{}» iniciado", project.manifest.name);
        self.session = Some(session);
    }

    /// Sube a Vulkan lo resuelto en CPU por `game::prepare_assets` con caché
    /// por fuente. Devuelve las mallas de colisión por entidad.
    fn upload_game_assets(
        &mut self,
        asset_source: &AssetSource,
        world: &mut gn_scene::World,
    ) -> HashMap<gn_scene::Entity, gn_physics::CollisionMesh> {
        let mut image_cache = gn_assets::ImageCache::new(2);
        let prepared = match game::prepare_assets(asset_source, world, &mut image_cache) {
            Ok(prepared) => prepared,
            Err(err) => {
                error!("runtime: {err}");
                process::exit(1);
            }
        };
        let Some(renderer) = self.renderer.as_mut() else {
            return HashMap::new();
        };
        let default_material = renderer.default_material();
        let mut mesh_cache: HashMap<String, Handle<MeshTag>> = HashMap::new();
        let mut material_cache: HashMap<String, MaterialHandle> = HashMap::new();
        let mut pbr_material_cache: HashMap<String, MaterialHandle> = HashMap::new();
        let mut collision_meshes = HashMap::new();
        for (entity, entry) in prepared {
            if let Some(collision) = entry.collision {
                collision_meshes.insert(entity, collision);
            }
            let Some(mesh_key) = entry.mesh_key else {
                continue;
            };
            let mesh = match mesh_cache.get(&mesh_key) {
                Some(handle) => handle.clone(),
                None => {
                    let Some(prepared) = entry.mesh else {
                        continue;
                    };
                    let Some(handle) = upload_prepared_mesh(renderer, &prepared) else {
                        continue;
                    };
                    mesh_cache.insert(mesh_key, handle.clone());
                    handle
                }
            };
            let mapping = entry.texture_mapping;
            let material = if let Some(pbr) = entry.pbr_material.as_ref() {
                match pbr_material_cache.get(&pbr.cache_key) {
                    Some(handle) => handle.clone(),
                    None => {
                        let image = |index: Option<usize>| {
                            index
                                .and_then(|index| pbr.model.images.get(index))
                                .map(|image| (image.pixels.as_slice(), image.width, image.height))
                        };
                        let data = &pbr.material;
                        match renderer.upload_material_pbr(
                            data.base_color_factor,
                            image(data.base_color_texture),
                            image(data.normal_texture),
                            image(data.metallic_roughness_texture),
                            image(data.emissive_texture),
                            image(data.occlusion_texture),
                            data.occlusion_strength,
                            data.metallic_factor,
                            data.roughness_factor,
                            gn_rhi::TextureWrapMode::Repeat,
                            [1.0, 1.0],
                            [0.0, 0.0],
                            0.0,
                            match data.alpha_mode {
                                gn_assets::MaterialAlphaMode::Opaque => gn_rhi::AlphaMode::Opaque,
                                gn_assets::MaterialAlphaMode::Mask => gn_rhi::AlphaMode::Mask,
                                gn_assets::MaterialAlphaMode::Blend => gn_rhi::AlphaMode::Blend,
                            },
                            data.alpha_cutoff,
                            data.normal_scale,
                            data.double_sided,
                            data.emissive_factor,
                            data.emissive_strength,
                            data.specular_factor,
                            data.glossiness_factor,
                            image(data.specular_glossiness_texture),
                            data.spec_gloss,
                        ) {
                            Ok(handle) => {
                                pbr_material_cache.insert(pbr.cache_key.clone(), handle.clone());
                                handle
                            }
                            Err(err) => {
                                warn!("runtime: no se pudo subir el material PBR: {err}");
                                default_material.clone()
                            }
                        }
                    }
                }
            } else if let Some(compressed) = entry.compressed {
                match renderer.upload_material_compressed(
                    [1.0, 1.0, 1.0, 1.0],
                    &compressed,
                    match mapping.wrap_mode {
                        gn_scene::TextureWrapMode::Repeat => gn_rhi::TextureWrapMode::Repeat,
                        gn_scene::TextureWrapMode::Clamp => gn_rhi::TextureWrapMode::Clamp,
                    },
                    mapping.uv_tiling,
                    mapping.uv_offset,
                    mapping.uv_rotation,
                ) {
                    Ok(handle) => handle,
                    Err(err) => {
                        warn!("runtime: no se pudo subir la textura comprimida: {err}");
                        default_material.clone()
                    }
                }
            } else {
                match (entry.material_key, entry.material) {
                    (Some(key), Some(material)) => match material_cache.get(&key) {
                        Some(handle) => handle.clone(),
                        None => match renderer.upload_material(
                            [1.0, 1.0, 1.0, 1.0],
                            Some((&material.pixels, material.width, material.height)),
                            match mapping.wrap_mode {
                                gn_scene::TextureWrapMode::Repeat => {
                                    gn_rhi::TextureWrapMode::Repeat
                                }
                                gn_scene::TextureWrapMode::Clamp => gn_rhi::TextureWrapMode::Clamp,
                            },
                            mapping.uv_tiling,
                            mapping.uv_offset,
                            mapping.uv_rotation,
                        ) {
                            Ok(handle) => {
                                material_cache.insert(key, handle.clone());
                                handle
                            }
                            Err(err) => {
                                warn!("runtime: no se pudo subir la textura: {err}");
                                default_material.clone()
                            }
                        },
                    },
                    _ => default_material.clone(),
                }
            };
            if let Err(err) = world.insert(entity, gn_scene::MeshRenderer { mesh, material }) {
                warn!("runtime: no se pudo asignar el material: {err}");
            }
        }
        collision_meshes
    }
}

/// La cámara sigue a la cámara principal de la escena.
fn sync_camera(camera: &mut Camera, world: &gn_scene::World) {
    let Some(entity) = world.active_camera() else {
        return;
    };
    let Some(global) = world.global_transform_of(entity) else {
        return;
    };
    let (_, rotation, translation) = global.to_scale_rotation_translation();
    let forward = rotation * Vec3::NEG_Z;
    camera.position = translation;
    camera.yaw = forward.x.atan2(-forward.z);
    camera.pitch = forward
        .y
        .asin()
        .clamp(-89f32.to_radians(), 89f32.to_radians());
}

impl App for RuntimeApp {
    fn on_start(&mut self, window: &Window) {
        let size = window.inner_size();
        self.size = (size.width, size.height);
        self.minimized = size.width == 0 || size.height == 0;
        let context = match Context::new(window) {
            Ok(context) => Arc::new(context),
            Err(err) => {
                error!("runtime: no se pudo inicializar Vulkan: {err}");
                process::exit(1);
            }
        };
        // Sin rejilla, sin ejes y sin helpers de editor.
        let mut renderer = match Renderer::new(
            context.clone(),
            size.width,
            size.height,
            false,
            true,
            true,
            false,
        ) {
            Ok(renderer) => renderer,
            Err(err) => {
                error!("runtime: no se pudo crear el renderer: {err}");
                process::exit(1);
            }
        };
        renderer.set_pbr_enabled(self.project.window_config().pbr_enabled);
        self.context = Some(context);
        self.renderer = Some(renderer);
        self.start_game();
        // Título inicial: zen.config.window_title o nombre de la escena.
        let _ = window.set_title(&game::initial_window_title(&self.project));
        assert_clean("inicio del runtime");
    }

    fn on_event(&mut self, event: &WindowEvent, _window: &Window) {
        match event {
            // D137: posición absoluta del cursor en píxeles físicos de la
            // ventana: el mismo espacio que `set_ui_viewport` y el renderer.
            WindowEvent::CursorMoved { position, .. } => {
                let locked = self
                    .session
                    .as_ref()
                    .map(|session| session.cursor_locked)
                    .unwrap_or(false);
                if !locked {
                    let delta = self
                        .pointer
                        .moved_to((position.x as f32, position.y as f32));
                    self.cursor_delta.0 += delta.0;
                    self.cursor_delta.1 += delta.1;
                }
                // Con el cursor bloqueado, CursorMoved no informa del
                // movimiento real: la posición se acumula desde mouse_delta
                // en on_update.
            }
            WindowEvent::CursorLeft { .. } => {
                // Fuera de la ventana no hay hover, igual que el modo Play
                // del editor descarta el puntero fuera del Viewport.
                self.pointer.left();
                self.cursor_delta = (0.0, 0.0);
            }
            WindowEvent::Focused(true) => {
                self.focused = true;
            }
            WindowEvent::Focused(false) => {
                // Sin foco no llegan los flancos de suelta: se sueltan los
                // botones para no dejar pulsaciones pendientes (lo mismo que
                // hace el release_all de la plataforma con su InputState).
                self.focused = false;
                self.viewport_captured = false;
                self.left_down = false;
                self.left_pressed = false;
                self.left_released = false;
                self.right_down = false;
                self.right_pressed = false;
                self.right_released = false;
                self.middle_down = false;
                self.middle_pressed = false;
                self.middle_released = false;
                self.pointer.left();
                self.cursor_delta = (0.0, 0.0);
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let pressed = *state == winit::event::ElementState::Pressed;
                if pressed && *button == winit::event::MouseButton::Left {
                    let locked = self
                        .session
                        .as_ref()
                        .map(|session| session.cursor_locked)
                        .unwrap_or(false);
                    if locked {
                        self.viewport_captured = true;
                    }
                }
                match button {
                    winit::event::MouseButton::Left => {
                        self.left_down = pressed;
                        if pressed {
                            self.left_pressed = true;
                        } else {
                            self.left_released = true;
                        }
                    }
                    winit::event::MouseButton::Right => {
                        self.right_down = pressed;
                        if pressed {
                            self.right_pressed = true;
                        } else {
                            self.right_released = true;
                        }
                    }
                    winit::event::MouseButton::Middle => {
                        self.middle_down = pressed;
                        if pressed {
                            self.middle_pressed = true;
                        } else {
                            self.middle_released = true;
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn on_update(&mut self, dt: f32, input: &InputState) {
        let locked = self
            .session
            .as_ref()
            .map(|session| session.cursor_locked)
            .unwrap_or(false);
        // D137: delta del ratón — relativo (DeviceEvent::MouseMotion) cuando
        // está bloqueado; absoluto (CursorMoved, píxeles físicos) cuando está
        // libre, para que la UI siga respondiendo con el puntero libre.
        let mouse_delta = if locked {
            input.mouse_delta
        } else {
            self.cursor_delta
        };
        // Cuando el cursor está bloqueado (grabado), CursorMoved no reporta
        // movimiento real: acumular el delta relativo en la posición absoluta
        // para que el hit-test de la UI siga funcionando.
        if locked {
            self.pointer.accumulate(mouse_delta);
        }
        let mut snapshot = game::input_snapshot(&input.keys, &self.previous_keys, mouse_delta);
        // Estado real del cursor para los scripts (D135): solo bloqueado si
        // el juego lo pidió, la ventana tiene foco y el Viewport lo capturó.
        snapshot.cursor_locked = locked && self.focused && self.viewport_captured;
        snapshot.cursor_visible = self
            .session
            .as_ref()
            .map(|session| session.cursor_visible)
            .unwrap_or(true);
        // El puntero alimenta el hit-test de la UI: píxeles físicos de la
        // ventana (origen arriba-izquierda) y flancos de los botones.
        snapshot.cursor = self.pointer.cursor();
        // Botones mantenidos: misma API que el modo Play del editor
        // (input.is_mouse_button_down).
        for (down, name) in [
            (self.left_down, "Left"),
            (self.right_down, "Right"),
            (self.middle_down, "Middle"),
        ] {
            if down {
                snapshot.mouse_buttons_down.insert(name.to_string());
            }
        }
        snapshot.left_down = self.left_down;
        snapshot.left_pressed = std::mem::take(&mut self.left_pressed);
        snapshot.left_released = std::mem::take(&mut self.left_released);
        snapshot.right_down = self.right_down;
        snapshot.right_pressed = std::mem::take(&mut self.right_pressed);
        snapshot.right_released = std::mem::take(&mut self.right_released);
        snapshot.middle_down = self.middle_down;
        snapshot.middle_pressed = std::mem::take(&mut self.middle_pressed);
        snapshot.middle_released = std::mem::take(&mut self.middle_released);
        // Consumir el delta acumulado por CursorMoved en este frame.
        self.cursor_delta = (0.0, 0.0);
        self.previous_keys = input.keys.clone();
        let Some(session) = &mut self.session else {
            return;
        };
        session.set_input(snapshot);
        session.update(dt.min(0.1));
        if !session.running {
            info!("runtime: game.quit(): cerrando el juego");
            self.exit_requested = true;
        }
        let camera_rotation = gn_math::Quat::from_rotation_y(-self.camera.yaw)
            * gn_math::Quat::from_rotation_x(self.camera.pitch);
        session.audio.set_listener(gn_audio::Listener::from_camera(
            self.camera.position,
            camera_rotation,
        ));
        sync_camera(&mut self.camera, &session.world);
    }

    /// D137: aplica la captura/visibilidad del cursor justo después del step,
    /// para que el cambio pedido por Lua (`input.set_cursor_locked` /
    /// `set_cursor_visible`) llegue a la ventana en el mismo frame.
    fn on_update_with_window(&mut self, dt: f32, input: &InputState, window: &Window) {
        self.on_update(dt, input);
        if let Some(session) = &self.session {
            apply_cursor(
                window,
                session.cursor_locked,
                session.cursor_visible,
                self.focused,
                self.viewport_captured,
                &mut self.applied_cursor,
            );
        }
    }

    /// D137: con el cursor bloqueado el Host acumula `DeviceEvent::MouseMotion`
    /// en `InputState::mouse_delta` para que el delta relativo fluya.
    fn wants_mouse_capture(&self) -> bool {
        should_capture_cursor(
            self.session
                .as_ref()
                .map(|session| session.cursor_locked)
                .unwrap_or(false),
            self.focused,
            self.viewport_captured,
        )
    }

    fn on_render(&mut self, window: &Window) {
        let (width, height) = self.size;
        if self.minimized || window.is_minimized().unwrap_or(false) || width == 0 || height == 0 {
            return;
        }
        let Some(session) = &self.session else {
            return;
        };
        let items: Vec<DrawItem> = session
            .world
            .instances()
            .into_iter()
            .map(|(model, mesh, material)| DrawItem {
                mesh,
                material,
                model,
            })
            .collect();
        let lights: Vec<gn_rhi::LightData> = session
            .world
            .lights()
            .into_iter()
            .map(|light| gn_rhi::LightData {
                kind: gn_rhi::LightKind::from_name(light.kind.as_str()).unwrap_or_default(),
                direction: light.direction,
                position: light.position,
                color: light.color,
                intensity: light.intensity,
                range: light.range,
                inner_angle: light.inner_angle,
                outer_angle: light.outer_angle,
                size: light.size,
                casts_shadow: light.casts_shadow,
            })
            .collect();
        let ui_items = session.ui_render_items();
        let ui3d_items = session.ui3d_items();
        let texture_keys = session.ui_texture_keys();
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };
        // Texturas de UI: se decodifica una vez por ruta y el atlas del
        // renderer las cachea (no se recargan por frame).
        for key in texture_keys {
            if !self.ui_texture_cache.contains_key(&key) {
                let decoded = self
                    .project
                    .asset_source
                    .read(&key)
                    .and_then(|bytes| gn_assets::load_image_from_bytes(&bytes).ok())
                    .map(|image| (image.width, image.height, image.pixels));
                if decoded.is_none() {
                    warn!("runtime: no se pudo cargar la textura de UI {key}");
                }
                self.ui_texture_cache.insert(key.clone(), decoded);
            }
            if let Some((width, height, pixels)) = &self.ui_texture_cache[&key] {
                renderer.upload_ui_texture(&key, *width, *height, pixels);
            }
        }
        renderer.set_lights(&lights, gn_rhi::DEFAULT_AMBIENT);
        renderer.set_ui_items(&ui_items);
        let ui3d_vertices = renderer.build_ui3d_vertices(&ui3d_items);
        renderer.set_ui3d_vertices(ui3d_vertices);
        if let Err(err) = renderer.render(width, height, false, &self.camera, &items, false) {
            error!("runtime: error al renderizar: {err}");
        }
    }

    fn on_resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            self.minimized = true;
            return;
        }
        if (width, height) == self.size {
            return;
        }
        self.size = (width, height);
        if let Some(session) = &mut self.session {
            session.viewport_size = (width, height);
        }
        if let Some(renderer) = self.renderer.as_mut()
            && let Err(err) = renderer.recreate(width, height, false)
        {
            error!("runtime: no se pudo recrear el swapchain: {err}");
        }
    }

    fn on_occlusion(&mut self, occluded: bool) {
        self.minimized = occluded;
    }

    fn should_exit(&self) -> bool {
        self.exit_requested
    }

    fn on_exit(&mut self) {
        info!("runtime: juego cerrado");
        self.session = None;
        self.renderer = None;
        self.context = None;
        assert_clean("salida del runtime");
    }
}

/// Aplica la captura y visibilidad del cursor solicitada por el script.
/// `Locked` requiere ocultar el cursor del sistema; `Confined` es fallback
/// cuando el WM no soporta bloqueo real. `applied` evita repetir
/// `set_cursor_grab` y los `warn!` en cada frame.
fn apply_cursor(
    window: &Window,
    locked: bool,
    visible: bool,
    focused: bool,
    viewport_captured: bool,
    applied: &mut Option<AppliedCursor>,
) {
    let should_capture = locked && focused && viewport_captured;

    // Estado efectivamente deseado (sin contar el modo de grab conseguido).
    let desired = AppliedCursor {
        locked,
        focused,
        viewport_captured,
        visible,
        grab: 0,
    };

    // Si nada cambió, solo recentrar en modo Confined (evita tocar borde).
    if let Some(prev) = *applied
        && prev.locked == desired.locked
        && prev.focused == desired.focused
        && prev.viewport_captured == desired.viewport_captured
        && prev.visible == desired.visible
    {
        if should_capture && prev.grab == 2 {
            let size = window.inner_size();
            let _ = window.set_cursor_position(winit::dpi::PhysicalPosition::new(
                size.width / 2,
                size.height / 2,
            ));
        }
        return;
    }

    let mut grab_code: u8 = 0;
    if !locked {
        // Cursor libre: honrar la visibilidad pedida.
        let _ = window.set_cursor_grab(CursorGrabMode::None);
        let _ = window.set_cursor_visible(visible);
    } else if !should_capture {
        // Bloqueado por Lua pero sin foco/captura real: liberar y mostrar.
        let _ = window.set_cursor_grab(CursorGrabMode::None);
        let _ = window.set_cursor_visible(true);
    } else {
        // Captura real: intentar Locked y caer a Confined.
        match window.set_cursor_grab(CursorGrabMode::Locked) {
            Ok(()) => {
                grab_code = 1;
            }
            Err(_) => {
                warn!("runtime: grab Locked no soportado, usando Confined");
                match window.set_cursor_grab(CursorGrabMode::Confined) {
                    Ok(()) => {
                        grab_code = 2;
                    }
                    Err(err) => {
                        warn!("runtime: no se pudo capturar el cursor: {err}");
                        grab_code = 0;
                    }
                }
            }
        }
        if grab_code == 0 {
            let _ = window.set_cursor_grab(CursorGrabMode::None);
            let _ = window.set_cursor_visible(true);
        } else {
            if grab_code == 2 {
                let size = window.inner_size();
                let _ = window.set_cursor_position(winit::dpi::PhysicalPosition::new(
                    size.width / 2,
                    size.height / 2,
                ));
            }
            let _ = window.set_cursor_visible(visible || grab_code == 0);
        }
    }

    *applied = Some(AppliedCursor {
        locked,
        focused,
        viewport_captured,
        visible,
        grab: grab_code,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_capture_cursor_requires_all_three() {
        assert!(should_capture_cursor(true, true, true));
        assert!(!should_capture_cursor(false, true, true));
        assert!(!should_capture_cursor(true, false, true));
        assert!(!should_capture_cursor(true, true, false));
    }
}

/// Sube una malla preparada al renderer.
fn upload_prepared_mesh(
    renderer: &mut Renderer,
    mesh: &game::PreparedMesh,
) -> Option<Handle<MeshTag>> {
    match renderer.upload_mesh(&mesh.positions, &mesh.normals, &mesh.uvs, &mesh.indices) {
        Ok(handle) => Some(handle),
        Err(err) => {
            warn!("runtime: no se pudo subir la malla: {err}");
            None
        }
    }
}
