//! Punto de entrada del motor. Subhito 2a: cubo girando con depth reverse-Z.

mod cli;
mod game;
mod pbr_scene;

use std::{
    fs::File,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use gn_core::redraw::{RedrawMode, RedrawReason};
use gn_core::{
    Camera, CameraInput, Time,
    store::{Handle, MaterialTag, MeshTag},
};
use gn_log::{assert_clean, error, info, log_file_path, trace, validation_failed, warn};
use gn_math::{Mat4, Vec3};
use gn_platform::{App, InputState, WindowDesc};
use gn_rhi::{
    CapturedImage, Context, DrawItem, MaterialHandle, Mesh, Renderer, ShadowDump, plane_mesh,
};
use png::{BitDepth, ColorType, Compression, Encoder};
use winit::{event::WindowEvent, window::Window};

static CAPTURE_FAILED: AtomicBool = AtomicBool::new(false);

/// Velocidad de la órbita automática (rad/s).
const ROTATION_SPEED: f32 = 0.8;
/// Ángulo fijo de órbita en captura (goldens 2c).
const DETERMINISTIC_ANGLE: f32 = 0.6;

/// Fase del bucle `--debug-reload N` (carga → frames → suelta → frames…).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReloadPhase {
    Hidden,
    Loaded,
}

/// Traza de cámara: se arma con la primera tecla de movimiento y emite una
/// línea por frame DIBUJADO (no por iteración del bucle) durante N frames.
struct CameraTrace {
    left: u8,
    index: u8,
    armed: bool,
    /// dt acumulado que recibió la cámara desde la última línea.
    dt_sum: f32,
    /// Posición de la cámara en la última línea (para el desplazamiento).
    prev: Vec3,
}

struct DemoApp {
    // El renderer se declara antes que el contexto para que se destruya primero.
    renderer: Option<Renderer>,
    context: Option<Arc<Context>>,
    screenshot: Option<std::path::PathBuf>,
    target_frames: Option<u32>,
    flip_winding: bool,
    two_cubes: bool,
    reverse_order: bool,
    no_helpers: bool,
    no_grid: bool,
    no_vsync: bool,
    /// `--no-shadows`: apaga el pase y el muestreo de sombras (D75).
    shadows_enabled: bool,
    /// Radio del kernel PCF (`--shadow-pcf`, D76).
    shadow_pcf: u32,
    /// Separación entre taps del PCF (`--shadow-spread`, D77).
    shadow_spread: f32,
    orbit: bool,
    fixed_camera: bool,
    camera: Camera,
    scene: Option<gn_scene::World>,
    scene_parent: Option<gn_scene::Entity>,
    scene_mode: bool,
    /// Escena `--scene shadows`: plano + dos cubos, construida en `on_start`.
    shadows_scene: bool,
    /// Escena `--scene pbr` (fase 0b): referencia gráfica A/B, construida en
    /// `on_start` con `upload_material_pbr`.
    pbr_scene: bool,
    pending_model: Option<std::path::PathBuf>,
    /// Juego standalone en marcha (runtime sin editor).
    game: Option<game::GameSession>,
    /// Proyecto exportado pendiente de cargar cuando el renderer exista.
    pending_game: Option<game::GameProject>,
    /// Teclas del frame anterior: calcula `keys_just_pressed` para los scripts.
    previous_keys: std::collections::HashSet<winit::keyboard::KeyCode>,
    debug_no_model: bool,
    /// Handle fuerte del cubo integrado (slot 0 del almacén).
    cube_mesh: Option<Handle<Mesh>>,
    /// Materiales se suben una sola vez: en 3c.4 no se migran ni se recargan.
    material_handles: Vec<MaterialHandle>,
    /// Modelo en CPU, reutilizado por `--debug-reload` (sin reparsing).
    model_data: Option<gn_assets::ModelData>,
    debug_reload: u32,
    reload_left: u32,
    reload_phase: ReloadPhase,
    reload_wait: u32,
    debug_stale_mesh: bool,
    debug_exit_after_ms: Option<u64>,
    debug_redraw_trace: bool,
    debug_fake_mouse: bool,
    /// Ruta del volcado del mapa de sombras (`--debug-dump-shadowmap`).
    shadow_dump_path: Option<std::path::PathBuf>,
    /// Ya se volcó (una sola vez, en el frame de `--frames`).
    shadow_dumped: bool,
    /// Traza de cámara tras la primera tecla de movimiento (PASO 5 de 3e.7).
    camera_trace: Option<CameraTrace>,
    light_dir: [f32; 3],
    light_color: [f32; 3],
    light_intensity: f32,
    /// Luces extra de `--extra-light` (4e), tras la principal.
    extra_lights: Vec<cli::ExtraLightArg>,
    ambient: f32,
    exposure: f32,
    light_enabled: bool,
    light_world: gn_scene::World,
    light_entity: Option<gn_scene::Entity>,
    trace_frames_left: u8,
    trace_index: u8,
    was_moving: bool,
    last_on_update: Option<std::time::Instant>,
    start_time: Option<std::time::Instant>,
    input_redraw_pending: bool,
    scene_redraw_pending: bool,
    debug_double_load: bool,
    reload_fast: bool,
    reload_wait_frames: u32,
    image_cache: gn_assets::ImageCache,
    time: Time,
    rendered_frames: u32,
    captured: bool,
    exit_requested: bool,
    fps_counter: gn_core::FpsCounter,
    current_size: (u32, u32),
    minimized: bool,
    frame_times: std::collections::VecDeque<f32>,
    cpu_times: std::collections::VecDeque<f32>,
    stats_timer: f32,
    last_elapsed: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct LightConfig {
    direction: [f32; 3],
    color: [f32; 3],
    intensity: f32,
    ambient: f32,
    enabled: bool,
}

fn light_from_flags(
    dir: Option<(f32, f32, f32)>,
    intensity: Option<f32>,
    ambient: Option<f32>,
    no_light: bool,
) -> LightConfig {
    let d = dir.unwrap_or((0.4, -1.0, 0.3));
    LightConfig {
        direction: [d.0, d.1, d.2],
        color: [1.0, 1.0, 1.0],
        intensity: intensity.unwrap_or(0.85),
        ambient: ambient.unwrap_or(gn_rhi::DEFAULT_AMBIENT),
        enabled: !no_light,
    }
}
impl App for DemoApp {
    fn on_start(&mut self, window: &Window) {
        let size = window.inner_size();
        info!("ventana creada: {}x{}", size.width, size.height);
        self.current_size = (size.width, size.height);
        self.minimized = size.width == 0 || size.height == 0;

        let context = match Context::new(window) {
            Ok(context) => Arc::new(context),
            Err(err) => {
                error!("no se pudo inicializar Vulkan: {err}");
                std::process::exit(1);
            }
        };
        let renderer = match Renderer::new(
            context.clone(),
            size.width,
            size.height,
            self.flip_winding,
            self.no_helpers,
            self.no_grid,
            self.no_vsync,
        ) {
            Ok(renderer) => renderer,
            Err(err) => {
                error!("no se pudo crear el swapchain: {err}");
                std::process::exit(1);
            }
        };
        self.start_time = Some(std::time::Instant::now());
        self.renderer = Some(renderer);
        // Juego exportado: cargar escena y sesión en cuanto hay renderer.
        if let Some(project) = self.pending_game.take() {
            self.start_game(project);
        }
        if self.light_enabled {
            let dir = self.light_dir;
            let rotation =
                gn_math::light_rotation_from_dir(gn_math::Vec3::new(dir[0], dir[1], dir[2]))
                    .unwrap_or(gn_math::Quat::IDENTITY);
            let e = self.light_world.spawn();
            self.light_world
                .insert(
                    e,
                    gn_scene::Transform {
                        rotation,
                        ..Default::default()
                    },
                )
                .ok();
            self.light_world
                .insert(
                    e,
                    gn_scene::Light {
                        color: self.light_color,
                        intensity: self.light_intensity,
                        casts_shadow: true,
                        ..gn_scene::Light::default()
                    },
                )
                .ok();
            self.light_world.propagate();
            self.light_entity = Some(e);
            // 4e (D105): luces extra de `--extra-light`, tras la
            // principal y en el orden pedido (determinista).
            for extra in &self.extra_lights {
                let dir = extra.direction;
                let rotation =
                    gn_math::light_rotation_from_dir(gn_math::Vec3::new(dir.0, dir.1, dir.2))
                        .unwrap_or(gn_math::Quat::IDENTITY);
                let e = self.light_world.spawn();
                self.light_world
                    .insert(
                        e,
                        gn_scene::Transform {
                            rotation,
                            ..Default::default()
                        },
                    )
                    .ok();
                self.light_world
                    .insert(
                        e,
                        gn_scene::Light {
                            color: [extra.color.0, extra.color.1, extra.color.2],
                            intensity: extra.intensity,
                            casts_shadow: extra.casts_shadow,
                            ..gn_scene::Light::default()
                        },
                    )
                    .ok();
            }
            self.light_world.propagate();
        }
        self.cube_mesh = self.renderer.as_ref().map(|renderer| renderer.cube_mesh());
        if self.shadows_scene {
            self.setup_shadows_scene();
        }
        if self.pbr_scene {
            self.setup_pbr_scene();
        }
        self.context = Some(context);
        assert_clean("creación del contexto de Vulkan");

        // Carga de modelo (--model): parseo, materiales y (si procede) mallas.
        if let Some(path) = self.pending_model.take() {
            self.load_model(&path);
        }
    }

    fn on_event(&mut self, event: &WindowEvent, _window: &Window) {
        trace!("evento: {event:?}");
    }

    fn on_update(&mut self, dt_host: f32, input: &InputState) {
        // Runtime de juego: scripts, física y audio; sin lógica de demo.
        if self.game.is_some() {
            let snapshot =
                game::input_snapshot(&input.keys, &self.previous_keys, input.mouse_delta);
            self.previous_keys = input.keys.clone();
            if let Some(session) = &mut self.game {
                session.set_input(snapshot);
                session.update(dt_host.min(0.1));
                if !session.running {
                    info!("runtime: game.quit(): cerrando el juego");
                    self.exit_requested = true;
                }
                let camera_rotation = gn_math::Quat::from_rotation_y(-self.camera.yaw)
                    * gn_math::Quat::from_rotation_x(self.camera.pitch);
                let listener =
                    gn_audio::Listener::from_camera(self.camera.position, camera_rotation);
                session.audio.set_listener(listener);
                self.sync_game_camera();
            }
            self.scene_redraw_pending = true;
            return;
        }
        let _ = self.time.tick();
        let dt = dt_host;
        let now = std::time::Instant::now();
        let real_ms = self
            .last_on_update
            .map(|last| now.duration_since(last).as_secs_f32() * 1000.0)
            .unwrap_or(0.0);
        self.last_on_update = Some(now);
        let axes = gn_platform::movement_axes(&input.keys, input.mouse_captured);
        let fake_mouse = self.debug_fake_mouse
            && self
                .start_time
                .is_some_and(|start| start.elapsed().as_secs() >= 2);
        let mouse_delta = if fake_mouse {
            (1.0, 0.0)
        } else {
            input.mouse_delta
        };
        let moving = axes != Default::default() || mouse_delta != (0.0, 0.0);
        if self.debug_redraw_trace && moving && !self.was_moving {
            self.trace_frames_left = 20;
            self.trace_index = 0;
        }
        if self.debug_redraw_trace && self.trace_frames_left > 0 {
            let acquire_ms = self
                .renderer
                .as_ref()
                .map(|renderer| renderer.last_acquire_ms())
                .unwrap_or(0.0);
            info!(
                "redraw-trace: frame={} dt_ms={:.3} real_ms={:.3} acquire_ms={:.3} axes={:?} mouse={:?}",
                self.trace_index,
                dt * 1000.0,
                real_ms,
                acquire_ms,
                axes,
                input.mouse_delta
            );
            self.trace_index += 1;
            self.trace_frames_left -= 1;
        }
        self.was_moving = moving;
        if self.orbit {
            // Órbita automática. En captura usamos un ángulo fijo (goldens 2c).
            let a = if self.screenshot.is_some() {
                DETERMINISTIC_ANGLE
            } else {
                self.time.elapsed() * ROTATION_SPEED
            };
            self.camera.position = Vec3::new(a.sin() * 3.0, 1.5, a.cos() * 3.0);
            let dir = (Vec3::ZERO - self.camera.position).normalize();
            self.camera.yaw = dir.x.atan2(-dir.z);
            self.camera.pitch = dir.y.asin();
        } else if !self.fixed_camera {
            let axes = gn_platform::movement_axes(&input.keys, input.mouse_captured);
            let camera_input = CameraInput {
                forward: axes.forward > 0.0,
                back: axes.forward < 0.0,
                left: axes.right < 0.0,
                right: axes.right > 0.0,
                up: axes.up > 0.0,
                down: axes.up < 0.0,
                boost: axes.boost,
                mouse_delta,
                wheel: input.wheel,
            };
            if input.mouse_captured
                && (axes != Default::default() || input.mouse_delta != (0.0, 0.0))
            {
                self.input_redraw_pending = true;
            }
            let prev = self.camera.position;
            self.camera.update(camera_input, dt);
            self.trace_camera_update(prev, dt, axes != Default::default());
        }

        // Escena de demostración: el padre rota en vivo (en captura se usa el
        // ángulo fijo con el que se construyó la escena, determinista).
        if self.scene_mode
            && self.screenshot.is_none()
            && let (Some(scene), Some(parent)) = (self.scene.as_mut(), self.scene_parent)
        {
            use gn_math::Quat;
            let angle = self.time.elapsed() * ROTATION_SPEED;
            let _ = scene.insert(
                parent,
                gn_scene::Transform {
                    rotation: Quat::from_rotation_y(angle),
                    ..Default::default()
                },
            );
            scene.propagate();
        }
    }

    fn on_render(&mut self, window: &Window) {
        let (width, height) = self.current_size;
        if self.minimized || window.is_minimized().unwrap_or(false) || width == 0 || height == 0 {
            return;
        }

        if let Some(start) = self.start_time
            && self
                .debug_exit_after_ms
                .is_some_and(|ms| start.elapsed().as_millis() as u64 >= ms)
        {
            self.exit_requested = true;
        }
        let target = self.target_frames.unwrap_or(1);
        let capture_now =
            self.screenshot.is_some() && !self.captured && self.rendered_frames >= target;
        let mut dump_now = self.shadow_dump_path.is_some()
            && !self.shadow_dumped
            && self.rendered_frames >= target;
        if dump_now
            && (!self.light_enabled
                || !self.shadows_enabled
                || self.scene_lights().iter().all(|luz| !luz.casts_shadow))
        {
            warn!(
                "shadowmap: volcado omitido (sin pase de sombras: --no-light/--no-shadows o ninguna luz con sombra)"
            );
            self.shadow_dumped = true;
            dump_now = false;
        }
        let draw_items = self.draw_items();
        let ui_items = self
            .game
            .as_ref()
            .map(|session| session.ui_render_items())
            .unwrap_or_default();
        let ui3d_items = self
            .game
            .as_ref()
            .map(|session| session.ui3d_items())
            .unwrap_or_default();
        let mut captured_image = None;
        let mut shadow_dump = None;
        // 4e (D105): todas las luces de la escena activa (mundo del juego
        // o mundo de luz del visor), en orden; el renderer recorta a 8 con
        // aviso y elige las sombras direccionales. Sin luces la lista va
        // vacía y el shader devuelve el albedo. Se resuelve antes de prestar
        // el renderer para no pedir `self` entero con el préstamo vivo.
        let lights: Vec<gn_rhi::LightData> = self
            .scene_lights()
            .into_iter()
            .map(|luz| gn_rhi::LightData {
                kind: gn_rhi::LightKind::from_name(luz.kind.as_str()).unwrap_or_default(),
                direction: luz.direction,
                position: luz.position,
                color: luz.color,
                intensity: luz.intensity,
                range: luz.range,
                inner_angle: luz.inner_angle,
                outer_angle: luz.outer_angle,
                size: luz.size,
                casts_shadow: luz.casts_shadow,
            })
            .collect();
        let cpu_start = std::time::Instant::now();
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.set_lights(&lights, self.ambient);
            renderer.set_exposure(self.exposure);
            renderer.set_ui_items(&ui_items);
            let ui3d_vertices = renderer.build_ui3d_vertices(&ui3d_items);
            renderer.set_ui3d_vertices(ui3d_vertices);
            renderer.set_shadows_enabled(self.shadows_enabled);
            renderer.set_shadow_pcf(self.shadow_pcf);
            renderer.set_shadow_spread(self.shadow_spread);
            match renderer.render(
                width,
                height,
                capture_now,
                &self.camera,
                &draw_items,
                dump_now,
            ) {
                Ok(output) => {
                    captured_image = output.captured;
                    shadow_dump = output.shadow_dump;
                }
                Err(err) => error!("error al renderizar: {err}"),
            }
        }
        let cpu_ms = cpu_start.elapsed().as_secs_f32() * 1000.0;
        self.rendered_frames += 1;
        // Una línea de traza por frame dibujado (tras render/present).
        self.trace_camera_frame();

        if let Some(image) = captured_image {
            self.handle_captured(image);
        }
        if let Some(dump) = shadow_dump {
            self.handle_shadow_dump(dump);
        }

        // FPS: fuente única (FpsCounter). Consola y título usan el mismo valor.
        if let Some(fps) = self.fps_counter.tick(std::time::Instant::now()) {
            info!("FPS: {fps:.1}");
        }
        // El título usa el último FPS de la consola (misma fuente de verdad).
        if self.rendered_frames.is_multiple_of(30) {
            let fps = self.fps_counter.fps();
            if fps > 0.0 {
                let frame_ms = 1000.0 / fps;
                window.set_title(&format!("GameNgine — {fps:.1} FPS ({frame_ms:.2} ms)"));
            }
        }

        // Estadística de frame time (media y p99) en ventanas de 10 s (2f).
        let elapsed = self.time.elapsed();
        let dt = (elapsed - self.last_elapsed).max(0.0);
        self.last_elapsed = elapsed;
        if dt > 0.0 && !self.minimized {
            self.frame_times.push_back(dt);
            self.cpu_times.push_back(cpu_ms);
            self.stats_timer += dt;
        }
        if self.stats_timer >= 10.0 && !self.frame_times.is_empty() {
            let mut samples: Vec<f32> = self.frame_times.iter().copied().collect();
            samples.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let mean = samples.iter().sum::<f32>() / samples.len() as f32;
            let p99 = samples[((samples.len() - 1) as f32 * 0.99) as usize];
            let mut cpu: Vec<f32> = self.cpu_times.iter().copied().collect();
            cpu.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let cpu_mean = cpu.iter().sum::<f32>() / cpu.len() as f32;
            let cpu_p99 = cpu[((cpu.len() - 1) as f32 * 0.99) as usize];
            info!(
                "FRAME periodo mean={:.2} ms p99={:.2} ms | cpu mean={:.3} ms p99={:.3} ms ({} frames en {:.1}s)",
                mean * 1000.0,
                p99 * 1000.0,
                cpu_mean,
                cpu_p99,
                samples.len(),
                self.stats_timer
            );
            self.frame_times.clear();
            self.cpu_times.clear();
            self.stats_timer = 0.0;
        }

        // `--debug-reload N`: alterna carga/suelta con frames entre medias.
        if self.reload_left > 0 {
            if self.reload_wait > 0 {
                self.reload_wait -= 1;
            } else {
                self.reload_step();
                self.reload_wait = self.reload_wait_frames;
            }
        }

        // El bucle (Host) decide cuándo redibujar según la política de foco (D50).
    }

    fn on_occlusion(&mut self, occluded: bool) {
        self.minimized = occluded;
        if occluded {
            info!("ventana oculta/minimizada: suspendiendo render");
        } else {
            info!("ventana visible: reanudando render");
        }
    }

    fn redraw_request(&mut self) -> Option<(RedrawReason, u64)> {
        if self.scene_redraw_pending {
            self.scene_redraw_pending = false;
            return Some((RedrawReason::SceneChanged, 1));
        }
        if self.input_redraw_pending {
            self.input_redraw_pending = false;
            return Some((RedrawReason::Input, 1));
        }
        None
    }

    fn should_exit(&self) -> bool {
        self.exit_requested
            || self.debug_exit_after_ms.is_some_and(|ms| {
                self.start_time
                    .is_some_and(|start| start.elapsed().as_millis() as u64 >= ms)
            })
    }

    fn on_resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            if !self.minimized {
                info!("ventana minimizada: suspendiendo render");
                self.minimized = true;
            }
            return;
        }
        // No limpiamos `minimized` aquí: solo `on_occlusion(false)` lo hace,
        // para que un Resized espurio no reactive el render (D19).
        if (width, height) == self.current_size {
            trace!("resize ignorado (mismo tamaño): {width}x{height}");
            return;
        }
        info!("resize: {width}x{height}");
        self.current_size = (width, height);
        if let Some(game) = &mut self.game {
            game.viewport_size = (width, height);
        }
        if let Some(renderer) = self.renderer.as_mut()
            && let Err(err) = renderer.recreate(width, height, false)
        {
            error!("no se pudo recrear el swapchain: {err}");
        }
    }

    fn on_exit(&mut self) {
        info!("saliendo después de {} frames", self.rendered_frames);
        self.renderer = None;
        self.context = None;
        assert_clean("salida del Motor");
    }
}

impl DemoApp {
    /// Luces de la escena activa para el renderer: el mundo del juego si hay
    /// una sesión cargada (con todos sus tipos de luz) o el mundo de luz del
    /// visor de escenas.
    fn scene_lights(&self) -> Vec<gn_scene::LightData> {
        match &self.game {
            Some(session) => session.world.lights(),
            None => self.light_world.lights(),
        }
    }

    /// Acumula el dt que recibe la cámara; se arma con la primera tecla de
    /// movimiento. La línea de traza la emite `trace_camera_frame`, una por
    /// frame realmente dibujado.
    fn trace_camera_update(&mut self, prev: Vec3, dt: f32, moving: bool) {
        let Some(trace) = self.camera_trace.as_mut() else {
            return;
        };
        if !trace.armed {
            if !moving {
                return;
            }
            trace.armed = true;
            trace.prev = prev;
        }
        trace.dt_sum += dt;
    }

    /// Una línea por frame dibujado: dt acumulado que recibió la cámara desde
    /// la línea anterior y desplazamiento acumulado.
    fn trace_camera_frame(&mut self) {
        let Some(trace) = self.camera_trace.as_mut() else {
            return;
        };
        if !trace.armed {
            return;
        }
        let position = self.camera.position;
        let displacement = (position - trace.prev).length();
        info!(
            "camera-trace: frame={} dt_ms={:.3} desplazamiento={:.6} pos=({:.4},{:.4},{:.4})",
            trace.index,
            trace.dt_sum * 1000.0,
            displacement,
            position.x,
            position.y,
            position.z
        );
        trace.prev = position;
        trace.dt_sum = 0.0;
        trace.index += 1;
        trace.left = trace.left.saturating_sub(1);
        if trace.left == 0 {
            self.camera_trace = None;
        }
    }

    /// Carga el proyecto exportado cuando ya hay renderer: mundo, recursos de
    /// dibujo, cámara/luz de la escena y sesión de juego.
    fn start_game(&mut self, project: game::GameProject) {
        let text = match std::fs::read_to_string(&project.scene) {
            Ok(text) => text,
            Err(error) => {
                error!(
                    "runtime: no se pudo leer {}: {error}",
                    project.scene.display()
                );
                std::process::exit(1);
            }
        };
        let scene = match gn_scene::SceneFile::from_json(&text) {
            Ok(scene) => scene,
            Err(error) => {
                error!("runtime: escena inválida: {error}");
                std::process::exit(1);
            }
        };
        let mut world = match gn_scene::World::from_scene(&scene) {
            Ok(world) => world,
            Err(error) => {
                error!("runtime: no se pudo construir el mundo: {error}");
                std::process::exit(1);
            }
        };
        let collision_meshes = self.upload_game_assets(&project.root, &mut world);
        if let Some(camera) = world.active_camera()
            && let Some(global) = world.global_transform_of(camera)
        {
            let (_, rotation, translation) = global.to_scale_rotation_translation();
            let forward = rotation * Vec3::NEG_Z;
            self.camera.position = translation;
            self.camera.yaw = forward.x.atan2(-forward.z);
            self.camera.pitch = forward
                .y
                .asin()
                .clamp(-89f32.to_radians(), 89f32.to_radians());
        }
        if let Some(light) = world.lights().first() {
            self.light_dir = light.direction;
            self.light_color = light.color;
            self.light_intensity = light.intensity;
            self.light_enabled = true;
        }
        let mut session =
            game::GameSession::with_collision_meshes(project.root.clone(), world, collision_meshes);
        session.viewport_size = self.current_size;
        session.start();
        info!("runtime: juego «{}» iniciado", project.manifest.name);
        self.game = Some(session);
    }

    /// Sube a Vulkan lo que `game::prepare_assets` resolvió en CPU (mallas
    /// completas, texturas y colliders de malla), con caché por fuente para
    /// no duplicar subidas. Devuelve las mallas de colisión por entidad.
    fn upload_game_assets(
        &mut self,
        root: &Path,
        world: &mut gn_scene::World,
    ) -> std::collections::HashMap<gn_scene::Entity, gn_physics::CollisionMesh> {
        let prepared = match game::prepare_assets(root, world, &mut self.image_cache) {
            Ok(prepared) => prepared,
            Err(error) => {
                error!("runtime: {error}");
                std::process::exit(1);
            }
        };
        let Some(renderer) = self.renderer.as_mut() else {
            return std::collections::HashMap::new();
        };
        let default_material = renderer.default_material();
        let mut mesh_cache: std::collections::HashMap<String, Handle<MeshTag>> =
            std::collections::HashMap::new();
        let mut material_cache: std::collections::HashMap<String, MaterialHandle> =
            std::collections::HashMap::new();
        let mut collision_meshes = std::collections::HashMap::new();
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
            let material = match (entry.material_key, entry.material) {
                (Some(key), Some(material)) => match material_cache.get(&key) {
                    Some(handle) => handle.clone(),
                    None => match renderer.upload_material(
                        [1.0, 1.0, 1.0, 1.0],
                        Some((&material.pixels, material.width, material.height)),
                        gn_rhi::TextureWrapMode::Repeat,
                        [1.0, 1.0],
                        [0.0, 0.0],
                        0.0,
                    ) {
                        Ok(handle) => {
                            material_cache.insert(key, handle.clone());
                            handle
                        }
                        Err(error) => {
                            warn!("runtime: no se pudo subir la textura: {error}");
                            default_material.clone()
                        }
                    },
                },
                _ => default_material.clone(),
            };
            if let Err(error) = world.insert(entity, gn_scene::MeshRenderer { mesh, material }) {
                warn!("runtime: no se pudo asignar el material: {error}");
            }
        }
        collision_meshes
    }

    /// La cámara del juego sigue a la cámara principal de la escena (los
    /// scripts pueden moverla).
    fn sync_game_camera(&mut self) {
        let Some(session) = &self.game else {
            return;
        };
        let Some(entity) = session.world.active_camera() else {
            return;
        };
        let Some(global) = session.world.global_transform_of(entity) else {
            return;
        };
        let (_, rotation, translation) = global.to_scale_rotation_translation();
        let forward = rotation * Vec3::NEG_Z;
        self.camera.position = translation;
        self.camera.yaw = forward.x.atan2(-forward.z);
        self.camera.pitch = forward
            .y
            .asin()
            .clamp(-89f32.to_radians(), 89f32.to_radians());
    }

    /// Parsea el modelo (CPU) y prepara la línea base. En modo
    /// `--debug-reload` el modelo COMPLETO (malla+material+textura) se
    /// sube/suelta desde el bucle de frames.
    fn load_model(&mut self, path: &Path) {
        let t0 = std::time::Instant::now();
        let model = match gn_assets::load_gltf_cached(path, &mut self.image_cache) {
            Ok(model) => model,
            Err(err) => {
                error!("no se pudo cargar el modelo {}: {err}", path.display());
                std::process::exit(1);
            }
        };
        let t_parse = t0.elapsed();
        let verts: usize = model.primitives.iter().map(|p| p.positions.len()).sum();
        let tris: usize = model.primitives.iter().map(|p| p.indices.len() / 3).sum();
        info!(
            "modelo {}: primitivas={} vértices={} triángulos={} materiales={} imágenes={} | parseo={:.1}ms imágenes={:.1}ms",
            path.display(),
            model.primitives.len(),
            verts,
            tris,
            model.materials.len(),
            model.images.len(),
            (t_parse.as_secs_f32() - model.image_decode_ms / 1000.0) * 1000.0,
            model.image_decode_ms,
        );
        self.model_data = Some(model);
        self.scene_redraw_pending = true;
        // Línea base: antes de subir materiales/texturas/mallas del modelo.
        if let Some(renderer) = self.renderer.as_ref() {
            renderer.log_resource_baseline();
        }
        self.frame_model_view();

        if self.debug_reload > 0 {
            self.reload_left = self.debug_reload;
            self.reload_phase = ReloadPhase::Hidden;
            self.reload_wait = 0;
            self.reload_wait_frames = if self.reload_fast { 1 } else { 3 };
        } else {
            self.load_model_resources();
            if self.debug_double_load {
                self.cache_probe();
            }
        }
    }

    /// Sube materiales (con su textura) y mallas del modelo cacheado y
    /// construye la escena. Los handles fuertes viven en la escena/materiales.
    fn load_model_resources(&mut self) {
        let t0 = std::time::Instant::now();
        let mut materials = Vec::new();
        let mut prim_handles = Vec::new();
        {
            let Some(model) = self.model_data.as_ref() else {
                return;
            };
            let renderer = self.renderer.as_mut().expect("renderer");
            for material in &model.materials {
                let image = material.base_color_texture.map(|i| {
                    let img = &model.images[i];
                    (img.pixels.as_slice(), img.width, img.height)
                });
                match renderer.upload_material_with_alpha(
                    material.base_color_factor,
                    image,
                    match material.alpha_mode {
                        gn_assets::MaterialAlphaMode::Opaque => gn_rhi::AlphaMode::Opaque,
                        gn_assets::MaterialAlphaMode::Mask => gn_rhi::AlphaMode::Mask,
                        gn_assets::MaterialAlphaMode::Blend => gn_rhi::AlphaMode::Blend,
                    },
                    material.alpha_cutoff,
                    gn_rhi::TextureWrapMode::Repeat,
                    [1.0, 1.0],
                    [0.0, 0.0],
                    0.0,
                ) {
                    Ok(handle) => materials.push(handle),
                    Err(err) => {
                        error!("no se pudo subir el material: {err}");
                        std::process::exit(1);
                    }
                }
            }
            for prim in &model.primitives {
                let mesh = match renderer.upload_mesh(
                    &prim.positions,
                    &prim.normals,
                    &prim.uvs,
                    &prim.indices,
                ) {
                    Ok(handle) => handle,
                    Err(err) => {
                        error!("no se pudo subir la malla: {err}");
                        std::process::exit(1);
                    }
                };
                prim_handles.push((mesh, materials[prim.material].clone()));
            }
            let mut world = gn_scene::World::new();
            spawn_model(&mut world, model, &prim_handles);
            self.material_handles = materials;
            self.scene = Some(world);
            self.scene_mode = true;
        }
        info!(
            "modelo subido: mallas={} materiales={} | subida_GPU={:.1}ms",
            prim_handles.len(),
            self.material_handles.len(),
            t0.elapsed().as_secs_f32() * 1000.0,
        );
    }

    /// Sube los recursos del modelo cacheado y los suelta: sirve para medir
    /// hits de caché sin reemplazar la escena (los handles viejos siguen vivos).
    fn cache_probe(&mut self) {
        let Some(model) = self.model_data.as_ref() else {
            return;
        };
        let renderer = self.renderer.as_mut().expect("renderer");
        let mut count = 0usize;
        for material in &model.materials {
            let image = material.base_color_texture.map(|i| {
                let img = &model.images[i];
                (img.pixels.as_slice(), img.width, img.height)
            });
            if renderer
                .upload_material_with_alpha(
                    material.base_color_factor,
                    image,
                    match material.alpha_mode {
                        gn_assets::MaterialAlphaMode::Opaque => gn_rhi::AlphaMode::Opaque,
                        gn_assets::MaterialAlphaMode::Mask => gn_rhi::AlphaMode::Mask,
                        gn_assets::MaterialAlphaMode::Blend => gn_rhi::AlphaMode::Blend,
                    },
                    material.alpha_cutoff,
                    gn_rhi::TextureWrapMode::Repeat,
                    [1.0, 1.0],
                    [0.0, 0.0],
                    0.0,
                )
                .is_ok()
            {
                count += 1;
            }
        }
        for prim in &model.primitives {
            if renderer
                .upload_mesh(&prim.positions, &prim.normals, &prim.uvs, &prim.indices)
                .is_ok()
            {
                count += 1;
            }
        }
        info!("cache_probe: {count} handle(s) reutilizados");
    }
    /// Escena `--scene shadows`: sube la malla del plano y construye el mundo
    /// con handles reales. La rejilla del visor se apaga antes (z-fighting con
    /// el plano en y=0); el gizmo de ejes se mantiene.
    fn setup_shadows_scene(&mut self) {
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };
        let Some((vertices, indices)) = plane_mesh(10.0, 10.0, 1.0, 1.0) else {
            error!("plane_mesh: tamaño o tiles inválidos");
            return;
        };
        let positions: Vec<[f32; 3]> = vertices.iter().map(|v| v.position).collect();
        let normals: Vec<[f32; 3]> = vertices.iter().map(|v| v.normal).collect();
        let uvs: Vec<[f32; 2]> = vertices.iter().map(|v| v.uv).collect();
        let indices: Vec<u32> = indices.into_iter().map(u32::from).collect();
        let plane = match renderer.upload_mesh(&positions, &normals, &uvs, &indices) {
            Ok(handle) => handle,
            Err(err) => {
                error!("no se pudo subir la malla del plano: {err}");
                return;
            }
        };
        let plane_material = renderer.default_material();
        let cube_mesh = renderer.cube_mesh();
        let cube_material = renderer.default_material();
        let (world, _entities) =
            build_shadows_scene(plane, plane_material, cube_mesh, cube_material);
        self.scene = Some(world);
        self.scene_mode = true;
        self.scene_redraw_pending = true;
    }

    /// Escena `--scene pbr` (fase 0b): sube las mallas, las texturas
    /// procedurales y los materiales de la escena de referencia con
    /// `upload_material_pbr`, y arma el mundo con `pbr_scene::build_reference_world`.
    fn setup_pbr_scene(&mut self) {
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };
        let upload_mesh = |renderer: &mut Renderer,
                           data: &pbr_scene::MeshData|
         -> Option<Handle<Mesh>> {
            match renderer.upload_mesh(&data.positions, &data.normals, &data.uvs, &data.indices) {
                Ok(handle) => Some(handle),
                Err(err) => {
                    error!("pbr_scene: no se pudo subir la malla: {err}");
                    None
                }
            }
        };
        let Some(floor_data) = pbr_scene::floor_mesh() else {
            error!("pbr_scene: malla del suelo inválida");
            return;
        };
        let Some(panel_data) = pbr_scene::panel_mesh() else {
            error!("pbr_scene: malla del panel inválida");
            return;
        };
        let Some(sphere_data) = pbr_scene::sphere_mesh_data() else {
            error!("pbr_scene: malla de la esfera inválida");
            return;
        };
        let ribbon_data = pbr_scene::ribbon_mesh();
        let Some(floor) = upload_mesh(renderer, &floor_data) else {
            return;
        };
        let Some(panel) = upload_mesh(renderer, &panel_data) else {
            return;
        };
        let Some(sphere) = upload_mesh(renderer, &sphere_data) else {
            return;
        };
        let Some(ribbon) = upload_mesh(renderer, &ribbon_data) else {
            return;
        };

        let normal_pixels = pbr_scene::normal_map_pixels();
        let emissive_pixels = pbr_scene::emissive_pixels();
        let mut materials = Vec::new();
        for spec in pbr_scene::material_specs() {
            let params = spec.upload_parameters();
            let normal = spec.normal_map.then_some((
                normal_pixels.as_slice(),
                pbr_scene::NORMAL_MAP_SIZE,
                pbr_scene::NORMAL_MAP_SIZE,
            ));
            let emissive = spec.emissive.then_some((
                emissive_pixels.as_slice(),
                pbr_scene::EMISSIVE_TEXTURE_SIZE,
                pbr_scene::EMISSIVE_TEXTURE_SIZE,
            ));
            if spec.double_sided {
                info!(
                    "pbr_scene: material «{}» es double-sided (pendiente de soporte en el pipeline; se sube con culling BACK)",
                    spec.name
                );
            }
            match renderer.upload_material_pbr(
                params.color,
                None,
                normal,
                None,
                emissive,
                None,
                1.0,
                params.metallic,
                params.roughness,
                gn_rhi::TextureWrapMode::Repeat,
                [1.0, 1.0],
                [0.0, 0.0],
                0.0,
                gn_rhi::AlphaMode::Opaque,
                0.5,
                1.0,
                spec.double_sided,
                if emissive.is_some() {
                    [1.0, 1.0, 1.0]
                } else {
                    [0.0, 0.0, 0.0]
                },
                1.0,
                params.specular_factor,
                params.glossiness_factor,
                None,
                params.spec_gloss,
            ) {
                Ok(handle) => materials.push(handle),
                Err(err) => {
                    error!(
                        "pbr_scene: no se pudo subir el material «{}»: {err}",
                        spec.name
                    );
                    return;
                }
            }
        }
        let world = pbr_scene::build_reference_world(&floor, &panel, &sphere, &ribbon, &materials);
        info!(
            "pbr_scene: escena de referencia lista (objetos={}, materiales={})",
            world.instances().len(),
            materials.len()
        );
        self.material_handles = materials;
        self.scene = Some(world);
        self.scene_mode = true;
        self.scene_redraw_pending = true;
    }

    /// Suelta escena, mallas, materiales y texturas (el `ModelData` CPU sigue
    /// cacheado para la siguiente recarga).
    fn unload_model(&mut self) {
        let dropped = self.scene.as_ref().map(|scene| scene.len()).unwrap_or(0);
        self.scene = None;
        self.scene_parent = None;
        self.material_handles.clear();
        self.scene_redraw_pending = true;
        info!("modelo soltado: {dropped} entidad(es) de escena");
    }

    /// Un paso de `--debug-reload`: alterna carga y suelta cada `reload_wait`
    /// frames, para que la destrucción diferida tenga frames en vuelo.
    fn reload_step(&mut self) {
        if self.reload_phase == ReloadPhase::Hidden {
            self.load_model_resources();
            self.reload_phase = ReloadPhase::Loaded;
            info!("RELOAD carga: quedan {} ciclo(s)", self.reload_left);
        } else {
            self.unload_model();
            self.reload_phase = ReloadPhase::Hidden;
            self.reload_left = self.reload_left.saturating_sub(1);
            info!("RELOAD suelta: quedan {} ciclo(s)", self.reload_left);
        }
    }

    /// Encuadre automático y near proporcional al radio (se hace una vez).
    fn frame_model_view(&mut self) {
        let Some(model) = self.model_data.as_ref() else {
            return;
        };
        let (width, height) = self.current_size;
        let aspect = width as f32 / height.max(1) as f32;
        let (position, yaw, pitch, near) = frame_model(model.aabb, 1.2, aspect);
        let radius = (model.aabb.1 - model.aabb.0).length() * 0.5;
        let distance = (position - (model.aabb.0 + model.aabb.1) * 0.5).length();
        info!(
            "encuadre: aabb_min=({:.3},{:.3},{:.3}) aabb_max=({:.3},{:.3},{:.3}) radio={:.3} distancia={:.3} near={:.4} fov=1.2 aspect={:.3}",
            model.aabb.0.x,
            model.aabb.0.y,
            model.aabb.0.z,
            model.aabb.1.x,
            model.aabb.1.y,
            model.aabb.1.z,
            radius,
            distance,
            near,
            aspect,
        );
        self.camera.position = position;
        self.camera.yaw = yaw;
        self.camera.pitch = pitch;
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.set_near(near);
        }
        info!(
            "cámara efectiva: pos=({:.3},{:.3},{:.3}) yaw={:.3} pitch={:.3} near={:.4} fov=1.2 aspect={:.3} fixed_camera={}",
            self.camera.position.x,
            self.camera.position.y,
            self.camera.position.z,
            self.camera.yaw,
            self.camera.pitch,
            near,
            aspect,
            self.fixed_camera,
        );
    }

    /// Material por defecto del renderer (o uno obsoleto si no hay renderer).
    fn default_material(&self) -> MaterialHandle {
        self.renderer
            .as_ref()
            .map(|renderer| renderer.default_material())
            .unwrap_or_else(|| Handle::stale(0, 0))
    }

    /// Lista de ítems de dibujo. En modo escena, las instancias (global, malla,
    /// material) de `gn-scene`; si no, la demo de siempre (uno/dos cubos).
    fn draw_items(&self) -> Vec<DrawItem> {
        if self.debug_no_model || self.reload_phase == ReloadPhase::Hidden {
            return Vec::new();
        }
        // Juego standalone: las instancias del mundo de la sesión.
        if let Some(session) = &self.game {
            return session
                .world
                .instances()
                .into_iter()
                .map(|(model, mesh, material)| DrawItem {
                    mesh,
                    material,
                    model,
                })
                .collect();
        }
        if let Some(scene) = self.scene.as_ref() {
            let mut items: Vec<DrawItem> = scene
                .instances()
                .into_iter()
                .map(|(model, mesh, material)| DrawItem {
                    mesh,
                    material,
                    model,
                })
                .collect();
            if self.debug_stale_mesh {
                let stale: Handle<Mesh> = Handle::stale(0, u32::MAX);
                items.push(DrawItem {
                    mesh: stale,
                    material: self.default_material(),
                    model: Mat4::IDENTITY,
                });
            }
            return items;
        }
        let Some(renderer) = self.renderer.as_ref() else {
            return Vec::new();
        };
        let mut models = Vec::new();
        if self.two_cubes {
            models.push(Mat4::from_translation(Vec3::new(-0.3, 0.0, 0.4)));
            models.push(Mat4::from_translation(Vec3::new(0.3, 0.0, -0.6)));
        } else {
            models.push(Mat4::IDENTITY);
        }
        if self.reverse_order {
            models.reverse();
        }
        let mut items: Vec<DrawItem> = models
            .into_iter()
            .map(|model| DrawItem {
                mesh: renderer.cube_mesh(),
                material: renderer.default_material(),
                model,
            })
            .collect();
        if self.debug_stale_mesh {
            let stale: Handle<Mesh> = Handle::stale(0, u32::MAX);
            items.push(DrawItem {
                mesh: stale,
                material: renderer.default_material(),
                model: Mat4::IDENTITY,
            });
        }
        items
    }

    /// Escribe el PNG y verifica que la captura no esté vacía (con fondo
    /// procedural por degradado ya no hay un color plano que comparar).
    fn handle_captured(&mut self, image: CapturedImage) {
        let center = [image.center[0], image.center[1], image.center[2]];
        let corner = sample(&image, 2, 2);
        info!(
            "píxel central capturado: RGB=({}, {}, {}), A={}",
            image.center[0], image.center[1], image.center[2], image.center[3]
        );
        info!(
            "píxel de esquina (2,2): RGB=({}, {}, {})",
            corner[0], corner[1], corner[2]
        );

        let corner_has_color = corner.iter().any(|channel| *channel > 0);

        if self.debug_reload > 0 {
            // En recarga el modelo puede estar soltado al capturar: verificar
            // el píxel central no tiene sentido aquí (modo de depuración).
            info!("modo debug-reload: verificación de píxel omitida");
        } else if self.two_cubes || self.flip_winding {
            // Modos de test: la verificación la hace el test comparando PNGs.
            info!("modo de test (two_cubes/flip_winding): verificación en el test");
        } else if corner_has_color {
            info!("captura con fondo procedural verificada (esquina con color)");
        } else {
            error!("verificación falló: la esquina salió negra: {corner:?} (centro {center:?})");
            CAPTURE_FAILED.store(true, Ordering::Relaxed);
        }

        if let Some(path) = self.screenshot.as_ref() {
            match write_png(path, &image) {
                Ok(()) => info!("captura escrita: {}", path.display()),
                Err(err) => {
                    error!("no se pudo escribir {}: {err}", path.display());
                    CAPTURE_FAILED.store(true, Ordering::Relaxed);
                }
            }
        }
        self.captured = true;
        self.exit_requested = true;
    }

    /// Escribe el mapa de sombras volcado (f32 LE, fila a fila, sin cabecera) y
    /// loguea mínimo, máximo y texels a la profundidad máxima (fondo vacío).
    fn handle_shadow_dump(&mut self, dump: ShadowDump) {
        self.shadow_dumped = true;
        let (min, max, at_max) = dump.stats();
        info!(
            "shadowmap: {}x{} min={:.6} max={:.6} en_max={} texels={}",
            dump.size,
            dump.size,
            min,
            max,
            at_max,
            dump.depths.len()
        );
        let Some(path) = self.shadow_dump_path.clone() else {
            return;
        };
        let mut bytes = Vec::with_capacity(dump.depths.len() * 4);
        for depth in &dump.depths {
            bytes.extend_from_slice(&depth.to_le_bytes());
        }
        match std::fs::write(&path, &bytes) {
            Ok(()) => info!(
                "shadowmap escrito: {} ({} bytes, f32 LE sin cabecera)",
                path.display(),
                bytes.len()
            ),
            Err(err) => error!("no se pudo escribir {}: {err}", path.display()),
        }
    }
}

/// Sube una malla preparada (vértices + índices) al renderer.
fn upload_prepared_mesh(
    renderer: &mut Renderer,
    mesh: &game::PreparedMesh,
) -> Option<Handle<MeshTag>> {
    match renderer.upload_mesh(&mesh.positions, &mesh.normals, &mesh.uvs, &mesh.indices) {
        Ok(handle) => Some(handle),
        Err(error) => {
            warn!("runtime: no se pudo subir la malla: {error}");
            None
        }
    }
}

/// Lee el RGB de un píxel.
fn sample(image: &CapturedImage, x: u32, y: u32) -> [u8; 3] {
    let index = ((y * image.width + x) * 4) as usize;
    [
        image.rgba[index],
        image.rgba[index + 1],
        image.rgba[index + 2],
    ]
}

/// Escribe RGBA8 tal cual: los bytes ya están en sRGB.
fn write_png(path: &Path, image: &CapturedImage) -> std::io::Result<()> {
    let file = File::create(path)?;
    let mut encoder = Encoder::new(file, image.width, image.height);
    encoder.set_color(ColorType::Rgba);
    encoder.set_depth(BitDepth::Eight);
    encoder.set_compression(Compression::Fast);
    let mut writer = encoder
        .write_header()
        .map_err(|err| std::io::Error::other(err.to_string()))?;
    writer
        .write_image_data(&image.rgba)
        .map_err(|err| std::io::Error::other(err.to_string()))
}

/// Escena `--scene shadows`: plano 10x10 en y=0 y dos cubos (uno apoyado y otro
/// flotando). Devuelve el mundo y las entidades (plano, cubo A, cubo B).
/// Los handles se pasan como parámetros para poder testearla sin GPU.
fn build_shadows_scene(
    plane_mesh: Handle<MeshTag>,
    plane_material: Handle<MaterialTag>,
    cube_mesh: Handle<MeshTag>,
    cube_material: Handle<MaterialTag>,
) -> (gn_scene::World, [gn_scene::Entity; 3]) {
    use gn_math::Vec3;
    use gn_scene::{MeshRenderer, Name, Transform, World};

    let mut world = World::new();
    let mut spawn =
        |name: &str, translation: Vec3, mesh: &Handle<MeshTag>, material: &Handle<MaterialTag>| {
            let entity = world.spawn();
            world.insert(entity, Name(name.into())).ok();
            world
                .insert(
                    entity,
                    Transform {
                        translation,
                        ..Default::default()
                    },
                )
                .ok();
            world
                .insert(
                    entity,
                    MeshRenderer {
                        mesh: mesh.clone(),
                        material: material.clone(),
                    },
                )
                .ok();
            entity
        };
    let plane = spawn("plano", Vec3::ZERO, &plane_mesh, &plane_material);
    // El cubo mide 1.0 de arista: la base de A queda en y=0 y la de B en y=2.
    let cube_a = spawn(
        "cubo A",
        Vec3::new(0.0, 0.5, 0.0),
        &cube_mesh,
        &cube_material,
    );
    let cube_b = spawn(
        "cubo B",
        Vec3::new(-2.0, 2.5, -1.0),
        &cube_mesh,
        &cube_material,
    );
    world.propagate();
    (world, [plane, cube_a, cube_b])
}

/// Cámara por defecto de `--scene shadows`: (0,12,6) mirando al origen
/// (yaw 0, pitch ≈ -1.107 rad, vista elevada). Ve el plano 10x10 completo,
/// ambos cubos y las sombras que caen hacia +X/+Z.
fn shadows_camera() -> (Vec3, f32, f32) {
    let position = Vec3::new(0.0, 12.0, 6.0);
    let dir = (Vec3::ZERO - position).normalize();
    (position, dir.x.atan2(-dir.z), dir.y.asin())
}

/// Construye la escena de demostración `--scene hierarchy` (3a):
/// padre en el origen que rota, hijo en (2,0,0) escala 0.5, nieto en (1,0,0).
/// Devuelve el mundo y la entidad del padre (para rotarlo en vivo).
fn build_hierarchy_scene() -> (gn_scene::World, gn_scene::Entity) {
    use gn_math::{Quat, Vec3};
    use gn_scene::{MeshRenderer, Name, Transform, World};

    let mut world = World::new();

    let parent = world.spawn();
    world.insert(parent, Name("padre".into())).ok();
    world
        .insert(
            parent,
            Transform {
                rotation: Quat::from_rotation_y(DETERMINISTIC_ANGLE),
                ..Default::default()
            },
        )
        .ok();
    world
        .insert(
            parent,
            MeshRenderer {
                mesh: Handle::<MeshTag>::stale(0, 0),
                material: Handle::<MaterialTag>::stale(0, 0),
            },
        )
        .ok();

    let child = world.spawn();
    world.insert(child, Name("hijo".into())).ok();
    world
        .insert(
            child,
            Transform {
                translation: Vec3::new(2.0, 0.0, 0.0),
                scale: Vec3::splat(0.5),
                ..Default::default()
            },
        )
        .ok();
    world
        .insert(
            child,
            MeshRenderer {
                mesh: Handle::<MeshTag>::stale(0, 0),
                material: Handle::<MaterialTag>::stale(0, 0),
            },
        )
        .ok();

    let grandchild = world.spawn();
    world.insert(grandchild, Name("nieto".into())).ok();
    world
        .insert(
            grandchild,
            Transform {
                translation: Vec3::new(1.0, 0.0, 0.0),
                ..Default::default()
            },
        )
        .ok();
    world
        .insert(
            grandchild,
            MeshRenderer {
                mesh: Handle::<MeshTag>::stale(0, 0),
                material: Handle::<MaterialTag>::stale(0, 0),
            },
        )
        .ok();

    world.set_parent(child, parent).ok();
    world.set_parent(grandchild, child).ok();
    world.propagate();
    (world, parent)
}

/// Auto-encuadre puro: coloca la cámara mirando al centro del AABB y calcula la
/// distancia para que la CAJA (no una esfera diagonal) quepa en el frustum.
/// Devuelve (posición, yaw, pitch, near).
pub fn frame_model(aabb: (Vec3, Vec3), fov_y: f32, aspect: f32) -> (Vec3, f32, f32, f32) {
    let center = (aabb.0 + aabb.1) * 0.5;
    let ext = aabb.1 - aabb.0; // tamaño total de la caja
    let half = ext * 0.5;
    let tan = (0.5 * fov_y).tan().max(1e-4);
    // Ajuste vertical y horizontal por separado (no diagonal).
    let dist_v = half.y / tan;
    let dist_h = half.x / (tan * aspect);
    // Suma la mitad de la profundidad para que la parte más cercana también quepa,
    // y un 10 % de margen para que ningún vértice quede en el borde del NDC.
    let distance = (dist_v.max(dist_h) + half.z) * 1.1;
    let position = center + Vec3::new(0.0, 0.0, distance);
    let near = (half.x.min(half.y).min(half.z) * 0.01).max(1e-4);
    (position, 0.0, 0.0, near)
}

/// Crea una entidad por nodo (Transform local + jerarquía) y una entidad hija
/// con MeshRenderer por primitiva. `prim_handles[i]` = (mesh, material) de la
/// primitiva `i` del modelo.
pub fn spawn_model(
    world: &mut gn_scene::World,
    model: &gn_assets::ModelData,
    prim_handles: &[(Handle<Mesh>, MaterialHandle)],
) {
    use gn_scene::{MeshRenderer, Transform};
    let mut node_entities = Vec::with_capacity(model.nodes.len());
    for node in &model.nodes {
        let e = world.spawn();
        world
            .insert(
                e,
                Transform {
                    translation: Vec3::from(node.translation),
                    rotation: gn_math::Quat::from_array(node.rotation),
                    scale: Vec3::from(node.scale),
                },
            )
            .ok();
        world.insert(e, gn_scene::Name(node.name.clone())).ok();
        node_entities.push(e);
    }
    for (i, node) in model.nodes.iter().enumerate() {
        if let Some(parent) = node.parent {
            world
                .set_parent(node_entities[i], node_entities[parent])
                .ok();
        }
        for &p in &node.primitives {
            let (mesh, material) = &prim_handles[p];
            let child = world.spawn();
            world
                .insert(
                    child,
                    MeshRenderer {
                        mesh: mesh.clone(),
                        material: material.clone(),
                    },
                )
                .ok();
            // Geometría ya horneada en espacio de mundo: sin padre TRS.
        }
    }
    world.propagate();
}

fn main() {
    let args = cli::parse();
    gn_log::init();

    info!("GameNgine {}", env!("CARGO_PKG_VERSION"));
    info!("log: {}", log_file_path().display());

    if args.screenshot.is_some() {
        info!(
            "modo captura: {} frames",
            args.frames
                .map(|n| n.to_string())
                .unwrap_or_else(|| "1".into())
        );
    }
    if let Some((width, height)) = args.size {
        info!("tamaño solicitado: {width}x{height}");
    }

    // Runtime standalone: `--game <ruta>`, o auto-detección del .zenproj
    // junto al ejecutable cuando no hay ningún argumento.
    let auto_game = if args.game.is_none() && std::env::args_os().len() == 1 {
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(std::path::Path::to_path_buf))
            .and_then(|dir| game::find_project_file(&dir))
    } else {
        None
    };
    let game_path = args.game.clone().or(auto_game);
    let game_project = match game_path {
        Some(path) => match game::load_project(&path) {
            Ok(project) => Some(project),
            Err(err) => {
                error!("runtime: {err}");
                std::process::exit(1);
            }
        },
        None => None,
    };
    if args.validate {
        let Some(project) = &game_project else {
            cli::die("--validate necesita --game <ruta>");
        };
        match game::validate(project) {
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
                std::process::exit(1);
            }
        }
    }
    let game_window = game_project
        .as_ref()
        .map(|project| project.window_config().window);
    let (width, height) = args
        .size
        .or_else(|| game_window.map(|window| window.resolution()))
        .unwrap_or((1280, 720));
    // Política de fondo (D50): por defecto Throttle(15); `off` = a tope, `0` = pausa.
    let background_fps = match args.background_fps.as_deref() {
        Some("off") => None,
        Some("0") => Some(0.0),
        Some(other) => Some(
            other
                .parse::<f32>()
                .unwrap_or_else(|_| cli::die("--background-fps debe ser N|0|off")),
        ),
        None => Some(15.0),
    };
    let force_always = args.screenshot.is_some() || args.frames.is_some();
    let force_continuous = force_always
        || game_project.is_some()
        || args.debug_reload.is_some()
        || args.debug_reload_fast.is_some()
        || args.debug_double_load
        || args.debug_stale_mesh
        || args.debug_no_model
        || args.debug_unfocused;
    if force_continuous && args.redraw_mode == RedrawMode::OnDemand {
        info!("redraw: continuous (forzado por flags de captura/depuraciÃ³n)");
    }
    let redraw_mode = if force_continuous {
        RedrawMode::Continuous
    } else {
        args.redraw_mode
    };
    let desc = WindowDesc {
        title: game_project
            .as_ref()
            .map(|project| project.manifest.name.clone())
            .unwrap_or_else(|| "GameNgine — 2d: cámara libre".into()),
        width,
        height,
        maximized: game_window.is_some_and(|window| window.maximized()),
        fullscreen: game_window.is_some_and(|window| window.fullscreen()),
        background_fps,
        force_always,
        debug_unfocused: args.debug_unfocused,
        redraw: redraw_mode,
        debug_force_capture: args.debug_force_capture,
        script: args.debug_input_script,
        debug_exit_after_ms: args.debug_exit_after_ms,
        debug_redraw_trace: args.debug_redraw_trace,
        debug_no_hold: args.debug_no_hold,
        debug_key_trace: args.debug_key_trace,
        debug_fake_keys: args.debug_fake_key,
        redraw_grace_ms: args.redraw_grace_ms.unwrap_or(250),
        ..WindowDesc::default()
    };

    // Cámara inicial por defecto: (0,2,6), yaw 0 (mira -Z), pitch -0.3.
    // `--scene shadows` usa una vista elevada que ve el plano 10x10 completo.
    let shadows_scene = args.scene.as_deref() == Some("shadows");
    let pbr_scene_mode = args.scene.as_deref() == Some("pbr");
    let mut camera = if shadows_scene {
        let (position, yaw, pitch) = shadows_camera();
        Camera::new(position, yaw, pitch)
    } else if pbr_scene_mode {
        let (position, yaw, pitch) = pbr_scene::reference_camera();
        Camera::new(position, yaw, pitch)
    } else {
        Camera::new(Vec3::new(0.0, 2.0, 6.0), 0.0, -0.3)
    };
    if let Some((x, y, z)) = args.cam_pos {
        camera.position = Vec3::new(x, y, z);
        let dir = (Vec3::ZERO - camera.position).normalize();
        camera.yaw = dir.x.atan2(-dir.z);
        camera.pitch = dir.y.asin();
    }
    if let Some(yaw) = args.cam_yaw {
        camera.yaw = yaw;
    }
    if let Some(pitch) = args.cam_pitch {
        camera.pitch = pitch.clamp(-89.0_f32.to_radians(), 89.0_f32.to_radians());
    }
    if let Some(face) = args.face_on {
        let (position, yaw, pitch) = match face {
            0 => (Vec3::new(0.0, 0.0, 3.0), 0.0, 0.0),
            1 => (Vec3::new(0.0, 0.0, -3.0), std::f32::consts::PI, 0.0),
            2 => (Vec3::new(3.0, 0.0, 0.0), -std::f32::consts::FRAC_PI_2, 0.0),
            3 => (Vec3::new(-3.0, 0.0, 0.0), std::f32::consts::FRAC_PI_2, 0.0),
            4 => (Vec3::new(0.0, 3.0, 0.0), 0.0, -89.0_f32.to_radians()),
            _ => (Vec3::new(0.0, -3.0, 0.0), 0.0, 89.0_f32.to_radians()),
        };
        camera.position = position;
        camera.yaw = yaw;
        camera.pitch = pitch;
    }
    let fixed_camera = args.screenshot.is_some() || args.face_on.is_some();

    // Escena de demostración (3a). `--scene hierarchy` crea la jerarquía;
    // `--scene shadows` y `--scene pbr` se construyen en `on_start` con los
    // handles reales.
    let scene_mode = args.scene.is_some();
    let (scene, scene_parent) = if scene_mode && !shadows_scene && !pbr_scene_mode {
        let (world, parent) = build_hierarchy_scene();
        (Some(world), Some(parent))
    } else {
        (None, None)
    };

    let light_config = light_from_flags(
        args.light_dir
            .or_else(|| pbr_scene_mode.then_some(pbr_scene::REFERENCE_LIGHT_DIR)),
        args.light_intensity,
        args.ambient,
        args.no_light,
    );
    let app = DemoApp {
        renderer: None,
        context: None,
        screenshot: args.screenshot,
        target_frames: args.frames,
        flip_winding: args.flip_winding,
        two_cubes: args.two_cubes,
        reverse_order: args.reverse_order,
        // La escena de referencia PBR va sin rejilla ni gizmo para que la
        // captura A/B no tenga ayudas del visor encima del suelo.
        no_helpers: args.no_helpers || pbr_scene_mode,
        // La rejilla del visor se apaga en `--scene shadows`: z-fighting con el
        // plano en y=0. El gizmo de ejes se mantiene.
        no_grid: args.no_grid || shadows_scene || pbr_scene_mode,
        no_vsync: args.no_vsync,
        shadows_enabled: !args.no_shadows,
        shadow_pcf: args.shadow_pcf.unwrap_or(2),
        shadow_spread: args.shadow_spread.unwrap_or(2.0),
        orbit: args.orbit
            || (!shadows_scene
                && !pbr_scene_mode
                && args.no_helpers
                && args.cam_pos.is_none()
                && args.face_on.is_none()),
        fixed_camera,
        camera,
        scene,
        scene_parent,
        scene_mode,
        shadows_scene,
        pbr_scene: pbr_scene_mode,
        pending_model: args.model.clone(),
        game: None,
        pending_game: game_project,
        previous_keys: std::collections::HashSet::new(),
        debug_no_model: args.debug_no_model,
        cube_mesh: None,
        material_handles: Vec::new(),
        model_data: None,
        debug_reload: args.debug_reload.or(args.debug_reload_fast).unwrap_or(0),
        reload_left: 0,
        reload_phase: ReloadPhase::Loaded,
        reload_wait: 0,
        debug_stale_mesh: args.debug_stale_mesh,
        debug_exit_after_ms: args.debug_exit_after_ms,
        debug_fake_mouse: args.debug_fake_mouse,
        debug_redraw_trace: args.debug_redraw_trace,
        shadow_dump_path: args.debug_dump_shadowmap.clone(),
        shadow_dumped: false,
        camera_trace: args.debug_camera_trace.map(|frames| CameraTrace {
            left: frames,
            index: 0,
            armed: false,
            dt_sum: 0.0,
            prev: Vec3::ZERO,
        }),
        light_dir: light_config.direction,
        light_color: [1.0, 1.0, 1.0],
        light_intensity: light_config.intensity,
        extra_lights: args.extra_lights,
        ambient: light_config.ambient,
        exposure: args.exposure.unwrap_or(1.0),
        light_enabled: light_config.enabled,
        light_world: gn_scene::World::new(),
        light_entity: None,
        trace_frames_left: 20,
        trace_index: 0,
        was_moving: false,
        last_on_update: None,
        start_time: None,
        input_redraw_pending: false,
        scene_redraw_pending: false,
        debug_double_load: args.debug_double_load,
        reload_fast: args.debug_reload_fast.is_some(),
        reload_wait_frames: 3,
        image_cache: gn_assets::ImageCache::new(2),
        time: Time::new(),
        rendered_frames: 0,
        captured: false,
        exit_requested: false,
        fps_counter: gn_core::FpsCounter::new(std::time::Duration::from_secs(2)),
        current_size: (0, 0),
        minimized: false,
        frame_times: std::collections::VecDeque::new(),
        cpu_times: std::collections::VecDeque::new(),
        stats_timer: 0.0,
        last_elapsed: 0.0,
    };

    if let Err(err) = gn_platform::run(desc, app) {
        error!("error en el bucle principal: {err}");
        std::process::exit(1);
    }
    assert_clean("cierre del Motor");

    if validation_failed() || CAPTURE_FAILED.load(Ordering::Relaxed) {
        error!("la ejecución terminó con errores");
        std::process::exit(1);
    }
    info!("ejecución terminada correctamente");
}

#[cfg(test)]
mod tests {
    use super::*;
    use gn_math::Vec4;

    #[test]
    fn frame_model_fits_aabb_in_frustum() {
        // Caja de 2×2×2 centrada en el origen; la cámara debe encuadrarla.
        let aabb = (Vec3::new(-1.0, -1.0, -1.0), Vec3::new(1.0, 1.0, 1.0));
        let fov = 1.2_f32;
        let aspect = 1.5_f32;
        let (position, yaw, pitch, near) = frame_model(aabb, fov, aspect);
        assert!(near > 0.0 && near < 1.0, "near={near}");
        let view = gn_math::camera::rh::view::look_at_mat4(
            position,
            position + Camera::new(position, yaw, pitch).forward(),
            Vec3::Y,
        );
        let proj = gn_core::reverse_z_perspective(fov, aspect, near);
        let vp = proj * view;
        for x in [-1.0f32, 1.0] {
            for y in [-1.0f32, 1.0] {
                for z in [-1.0f32, 1.0] {
                    let clip = vp * Vec4::new(x, y, z, 1.0);
                    let ndc = clip.truncate() / clip.w;
                    assert!(
                        ndc.x.abs() <= 1.0 && ndc.y.abs() <= 1.0,
                        "vértice ({x},{y},{z}) fuera: {ndc:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn frame_model_empty_aabb_is_safe() {
        let (position, _, _, near) = frame_model((Vec3::ZERO, Vec3::ZERO), 1.2, 1.5);
        assert!(near.is_finite() && near > 0.0);
        assert!(position.is_finite());
    }

    #[test]
    fn shadows_scene_has_plane_and_two_cubes() {
        let plane_mesh: Handle<MeshTag> = Handle::stale(3, 0);
        let plane_material: Handle<MaterialTag> = Handle::stale(4, 0);
        let cube_mesh: Handle<MeshTag> = Handle::stale(0, 0);
        let cube_material: Handle<MaterialTag> = Handle::stale(1, 0);
        let (world, entities) = build_shadows_scene(
            plane_mesh.clone(),
            plane_material.clone(),
            cube_mesh.clone(),
            cube_material.clone(),
        );
        assert_eq!(entities.len(), 3);
        assert!(entities[0] != entities[1]);
        assert!(entities[1] != entities[2]);
        assert!(entities[0] != entities[2]);

        let instances = world.instances();
        assert_eq!(instances.len(), 3);
        let mut plane = None;
        let mut cubes = Vec::new();
        for (model, mesh, material) in instances {
            let translation = model.w_axis.truncate();
            if mesh == plane_mesh {
                assert_eq!(material, plane_material);
                plane = Some(translation);
            } else {
                assert_eq!(mesh, cube_mesh);
                assert_eq!(material, cube_material);
                cubes.push(translation);
            }
        }
        let plane = plane.expect("el plano está en la escena");
        assert_eq!(plane, Vec3::ZERO);
        assert_eq!(cubes.len(), 2);
        // Arista real del cubo: vértices ±0.5. Base = centro - 0.5*escala.
        let mut bases: Vec<f32> = cubes.iter().map(|t| t.y - 0.5).collect();
        bases.sort_by(|a, b| a.partial_cmp(b).expect("bases finitas"));
        assert!((bases[0] - 0.0).abs() < 1e-5, "base A: {}", bases[0]);
        assert!((bases[1] - 2.0).abs() < 1e-5, "base B: {}", bases[1]);
        for cube in &cubes {
            assert!(plane.y <= cube.y - 0.5, "plano bajo el cubo");
            assert!(
                cube.x.abs() <= 5.0 && cube.z.abs() <= 5.0,
                "cubo sobre el plano"
            );
        }
        // B está desplazado x=-2, z=-1 respecto a A.
        let a = cubes
            .iter()
            .find(|t| (t.y - 0.5).abs() < 1e-5)
            .expect("cubo A");
        let b = cubes
            .iter()
            .find(|t| (t.y - 2.5).abs() < 1e-5)
            .expect("cubo B");
        assert!((b.x - (a.x - 2.0)).abs() < 1e-5);
        assert!((b.z - (a.z - 1.0)).abs() < 1e-5);
    }

    /// Bloques 20x20 de suelo para el 4c, fijados con la matriz view_proj REAL
    /// de la captura (misma cámara y proyección que el renderer).
    /// S_A = parte visible de la sombra del cubo A (el centro exacto de la
    /// sombra del tope, (0.4,0.3), queda bajo el propio cubo desde cualquier
    /// cámara aérea: 229/400 px tapados); S_B = sombra del centro del cubo B;
    /// LIT = suelo iluminado de control. Cada píxel se clasifica lanzando un
    /// rayo desde la cámara: debe tocar y=0 antes que la caja de ningún cubo.
    #[test]
    fn shadows_measurement_blocks_are_ground() {
        let (position, yaw, pitch) = shadows_camera();
        let view = Camera::new(position, yaw, pitch).view();
        let proj = gn_core::reverse_z_perspective(1.2, 1.5, 0.1);
        let vp = proj * view;
        let inv = vp.inverse();
        let (w, h) = (900.0f32, 600.0f32);
        let project = |p: Vec3| -> (f32, f32) {
            let clip = vp * Vec4::new(p.x, p.y, p.z, 1.0);
            let ndc = clip.truncate() / clip.w;
            ((ndc.x * 0.5 + 0.5) * w, (0.5 - ndc.y * 0.5) * h)
        };
        let ray = |px: f32, py: f32| -> Vec3 {
            let ndc_x = px / w * 2.0 - 1.0;
            let ndc_y = 1.0 - py / h * 2.0;
            let clip = Vec4::new(ndc_x, ndc_y, 0.5, 1.0);
            let world = inv * clip;
            (world.truncate() / world.w - position).normalize()
        };
        let slab = |origin: Vec3, dir: Vec3, min: Vec3, max: Vec3| -> Option<f32> {
            let mut t0 = 0.0f32;
            let mut t1 = f32::INFINITY;
            for axis in 0..3 {
                let (o, d, lo, hi) = (origin[axis], dir[axis], min[axis], max[axis]);
                if d.abs() < 1e-8 {
                    if o < lo || o > hi {
                        return None;
                    }
                    continue;
                }
                let (mut a, mut b) = ((lo - o) / d, (hi - o) / d);
                if a > b {
                    std::mem::swap(&mut a, &mut b);
                }
                t0 = t0.max(a);
                t1 = t1.min(b);
            }
            (t0 <= t1 && t1 > 0.0).then_some(t0.max(0.0))
        };
        let cube_a = (Vec3::new(-0.5, 0.0, -0.5), Vec3::new(0.5, 1.0, 0.5));
        let cube_b = (Vec3::new(-2.5, 2.0, -1.5), Vec3::new(-1.5, 3.0, -0.5));
        let blocks = [
            ("S_A", Vec3::new(0.9, 0.0, 0.5)),
            ("S_B", Vec3::new(-1.0, 0.0, -0.25)),
            ("LIT", Vec3::new(3.5, 0.0, 3.5)),
        ];
        for (name, center) in blocks {
            let (px, py) = project(center);
            let (x0, y0) = ((px - 10.0).round() as u32, (py - 10.0).round() as u32);
            assert!(
                x0 + 20 <= 900 && y0 + 20 <= 600,
                "{name} fuera: ({px},{py})"
            );
            println!("{name} mundo={center:?} bloque=({x0},{y0}) 20x20");
            for y in y0..y0 + 20 {
                for x in x0..x0 + 20 {
                    let dir = ray(x as f32 + 0.5, y as f32 + 0.5);
                    let t_plane = -position.y / dir.y;
                    assert!(t_plane > 0.0, "{name} ({x},{y}) no toca el plano");
                    let t_cube = slab(position, dir, cube_a.0, cube_a.1)
                        .into_iter()
                        .chain(slab(position, dir, cube_b.0, cube_b.1))
                        .fold(f32::INFINITY, f32::min);
                    assert!(
                        t_plane < t_cube,
                        "{name} ({x},{y}) cae sobre un cubo: plano={t_plane} cubo={t_cube}"
                    );
                }
            }
        }
    }

    #[test]
    fn shadows_camera_sees_plane_and_cubes() {
        let (position, yaw, pitch) = shadows_camera();
        let view = Camera::new(position, yaw, pitch).view();
        let proj = gn_core::reverse_z_perspective(1.2, 1.5, 0.1);
        let vp = proj * view;
        let inside = |p: Vec3| {
            let clip = vp * Vec4::new(p.x, p.y, p.z, 1.0);
            let ndc = clip.truncate() / clip.w;
            ndc.x.abs() <= 1.0 && ndc.y.abs() <= 1.0 && (0.0..=1.0).contains(&ndc.z)
        };
        for x in [-5.0f32, 5.0] {
            for z in [-5.0f32, 5.0] {
                assert!(inside(Vec3::new(x, 0.0, z)), "esquina del plano ({x},{z})");
            }
        }
        assert!(inside(Vec3::new(0.0, 0.5, 0.0)), "cubo A");
        assert!(inside(Vec3::new(-2.0, 2.5, -1.0)), "cubo B");
    }
}

#[cfg(test)]
mod light_config_tests {
    use super::light_from_flags;

    #[test]
    fn defaults_and_flags() {
        let d = light_from_flags(None, None, None, false);
        assert_eq!(d.direction, [0.4, -1.0, 0.3]);
        assert_eq!(d.intensity, 0.85);
        assert_eq!(d.ambient, gn_rhi::DEFAULT_AMBIENT);
        assert!(d.enabled);
        let l = light_from_flags(Some((1.0, 2.0, 3.0)), Some(0.5), Some(0.2), false);
        assert_eq!(l.direction, [1.0, 2.0, 3.0]);
        assert_eq!(l.intensity, 0.5);
        assert_eq!(l.ambient, 0.2);
        assert!(!light_from_flags(None, None, None, true).enabled);
    }
}
