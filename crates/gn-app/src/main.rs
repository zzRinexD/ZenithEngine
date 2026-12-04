//! Punto de entrada del motor. Subhito 2a: cubo girando con depth reverse-Z.

mod cli;
mod pixel;

use std::{
    fs::File,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use gn_core::{Camera, CameraInput, Time};
use gn_log::{assert_clean, error, info, log_file_path, trace, validation_failed};
use gn_math::{Mat4, Vec3};
use gn_platform::{App, InputState, WindowDesc};
use gn_rhi::{CapturedImage, Context, Renderer};
use pixel::expected_clear_pixel;
use png::{BitDepth, ColorType, Compression, Encoder};
use winit::{event::WindowEvent, keyboard::KeyCode, window::Window};

static CAPTURE_FAILED: AtomicBool = AtomicBool::new(false);

/// Velocidad de la órbita automática (rad/s).
const ROTATION_SPEED: f32 = 0.8;
/// Ángulo fijo de órbita en captura (goldens 2c).
const DETERMINISTIC_ANGLE: f32 = 0.6;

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
    orbit: bool,
    fixed_camera: bool,
    camera: Camera,
    scene: Option<gn_scene::World>,
    scene_parent: Option<gn_scene::Entity>,
    scene_mode: bool,
    time: Time,
    rendered_frames: u32,
    captured: bool,
    exit_requested: bool,
    frames_since_log: u32,
    fps_timer: f32,
    current_size: (u32, u32),
    minimized: bool,
    frame_times: std::collections::VecDeque<f32>,
    stats_timer: f32,
    last_elapsed: f32,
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
        self.renderer = Some(renderer);
        self.context = Some(context);
        assert_clean("creación del contexto de Vulkan");
    }

    fn on_event(&mut self, event: &WindowEvent, _window: &Window) {
        trace!("evento: {event:?}");
    }

    fn on_update(&mut self, _dt: f32, input: &InputState) {
        let dt = self.time.tick();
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
            let camera_input = CameraInput {
                forward: input.is_down(KeyCode::KeyW),
                back: input.is_down(KeyCode::KeyS),
                left: input.is_down(KeyCode::KeyA),
                right: input.is_down(KeyCode::KeyD),
                up: input.is_down(KeyCode::Space),
                down: input.is_down(KeyCode::ControlLeft) || input.is_down(KeyCode::KeyC),
                boost: input.is_down(KeyCode::ShiftLeft),
                mouse_delta: (input.mouse_delta.0, input.mouse_delta.1),
                wheel: input.wheel,
            };
            self.camera.update(camera_input, dt);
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

        self.frames_since_log += 1;
        self.fps_timer += dt;
        if self.fps_timer >= 2.0 {
            let fps = self.frames_since_log as f32 / self.fps_timer;
            info!(
                "FPS: {fps:.1} ({} frames en {:.1}s)",
                self.frames_since_log, self.fps_timer
            );
            self.frames_since_log = 0;
            self.fps_timer = 0.0;
        }
    }

    fn on_render(&mut self, window: &Window) {
        let (width, height) = self.current_size;
        if self.minimized || window.is_minimized().unwrap_or(false) || width == 0 || height == 0 {
            return;
        }

        let target = self.target_frames.unwrap_or(1);
        let capture_now =
            self.screenshot.is_some() && !self.captured && self.rendered_frames >= target;
        let models = self.models();
        let mut captured_image = None;
        if let Some(renderer) = self.renderer.as_mut() {
            match renderer.render(width, height, capture_now, &self.camera, &models) {
                Ok(image) => captured_image = image,
                Err(err) => error!("error al renderizar: {err}"),
            }
        }
        self.rendered_frames += 1;

        if let Some(image) = captured_image {
            self.handle_captured(image);
        }

        // FPS/frame time en el título, ~cada 30 frames.
        if self.rendered_frames.is_multiple_of(30) {
            let elapsed = self.time.elapsed().max(0.001);
            let fps = self.rendered_frames as f32 / elapsed;
            let frame_ms = 1000.0 / fps.max(0.001);
            window.set_title(&format!("GameNgine — {:.1} FPS ({:.2} ms)", fps, frame_ms));
        }

        // Estadística de frame time (media y p99) en ventanas de 10 s (2f).
        let elapsed = self.time.elapsed();
        let dt = (elapsed - self.last_elapsed).max(0.0);
        self.last_elapsed = elapsed;
        if dt > 0.0 && !self.minimized {
            self.frame_times.push_back(dt);
            self.stats_timer += dt;
        }
        if self.stats_timer >= 10.0 && !self.frame_times.is_empty() {
            let mut samples: Vec<f32> = self.frame_times.iter().copied().collect();
            samples.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let mean = samples.iter().sum::<f32>() / samples.len() as f32;
            let p99 = samples[((samples.len() - 1) as f32 * 0.99) as usize];
            info!(
                "FRAME mean={:.2} ms p99={:.2} ms ({} frames en {:.1}s)",
                mean * 1000.0,
                p99 * 1000.0,
                samples.len(),
                self.stats_timer
            );
            self.frame_times.clear();
            self.stats_timer = 0.0;
        }

        if !self.exit_requested {
            window.request_redraw();
        }
    }

    fn on_occlusion(&mut self, occluded: bool) {
        self.minimized = occluded;
        if occluded {
            info!("ventana oculta/minimizada: suspendiendo render");
        } else {
            info!("ventana visible: reanudando render");
        }
    }

    fn should_exit(&self) -> bool {
        self.exit_requested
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
        if let Some(renderer) = self.renderer.as_mut()
            && let Err(err) = renderer.recreate(width, height)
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
    /// Lista de matrices de modelo a dibujar. En modo escena, las matrices
    /// globales de las entidades con `MeshRenderer`; si no, la demo de siempre
    /// (un cubo, o dos cubos / orden invertido para los tests de depth).
    fn models(&self) -> Vec<Mat4> {
        if let Some(scene) = self.scene.as_ref() {
            return scene.models();
        }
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
        models
    }

    /// Escribe el PNG y verifica centro (cubo) y esquina (fondo).
    fn handle_captured(&mut self, image: CapturedImage) {
        let background = expected_clear_pixel();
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

        let center_differs = center
            .iter()
            .zip(background.iter())
            .any(|(actual, expected)| actual.abs_diff(*expected) > 2);
        let corner_is_background = corner
            .iter()
            .zip(background.iter())
            .all(|(actual, expected)| actual.abs_diff(*expected) <= 2);

        if self.two_cubes || self.flip_winding {
            // Modos de test: la verificación la hace el test comparando PNGs.
            info!("modo de test (two_cubes/flip_winding): verificación en el test");
        } else if center_differs && corner_is_background {
            info!("cubo verificado: centro ≠ fondo y esquina = fondo");
        } else {
            error!(
                "verificación falló: centro={center:?} (fondo={background:?}, difiere={center_differs}), esquina={corner:?} (fondo={background:?}, coincide={corner_is_background})"
            );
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
                mesh: 0,
                material: 0,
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
                mesh: 0,
                material: 0,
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
                mesh: 0,
                material: 0,
            },
        )
        .ok();

    world.set_parent(child, parent).ok();
    world.set_parent(grandchild, child).ok();
    world.propagate();
    (world, parent)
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

    let (width, height) = args.size.unwrap_or((1280, 720));
    let desc = WindowDesc {
        title: "GameNgine — 2d: cámara libre".into(),
        width,
        height,
        ..WindowDesc::default()
    };

    // Cámara inicial por defecto: (0,2,6), yaw 0 (mira -Z), pitch -0.3.
    let mut camera = Camera::new(Vec3::new(0.0, 2.0, 6.0), 0.0, -0.3);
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

    // Escena de demostración (3a). `--scene hierarchy` crea la jerarquía.
    let scene_mode = args.scene.is_some();
    let (scene, scene_parent) = if scene_mode {
        let (world, parent) = build_hierarchy_scene();
        (Some(world), Some(parent))
    } else {
        (None, None)
    };

    let app = DemoApp {
        renderer: None,
        context: None,
        screenshot: args.screenshot,
        target_frames: args.frames,
        flip_winding: args.flip_winding,
        two_cubes: args.two_cubes,
        reverse_order: args.reverse_order,
        no_helpers: args.no_helpers,
        no_grid: args.no_grid,
        no_vsync: args.no_vsync,
        orbit: args.orbit || (args.no_helpers && args.cam_pos.is_none() && args.face_on.is_none()),
        fixed_camera,
        camera,
        scene,
        scene_parent,
        scene_mode,
        time: Time::new(),
        rendered_frames: 0,
        captured: false,
        exit_requested: false,
        frames_since_log: 0,
        fps_timer: 0.0,
        current_size: (0, 0),
        minimized: false,
        frame_times: std::collections::VecDeque::new(),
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
