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

use gn_core::Time;
use gn_log::{assert_clean, error, info, log_file_path, trace, validation_failed};
use gn_platform::{App, WindowDesc};
use gn_rhi::{CapturedImage, Context, Renderer};
use pixel::expected_clear_pixel;
use png::{BitDepth, ColorType, Compression, Encoder};
use winit::{event::WindowEvent, window::Window};

static CAPTURE_FAILED: AtomicBool = AtomicBool::new(false);

/// Ángulo fijo para captura determinista (radianes).
const DETERMINISTIC_ANGLE: f32 = 0.6;
const ROTATION_SPEED: f32 = 0.8; // rad/s

struct DemoApp {
    // El renderer se declara antes que el contexto para que se destruya primero.
    renderer: Option<Renderer>,
    context: Option<Arc<Context>>,
    screenshot: Option<std::path::PathBuf>,
    target_frames: Option<u32>,
    fixed_time: Option<f32>,
    flip_winding: bool,
    two_cubes: bool,
    reverse_order: bool,
    camera_fixed: bool,
    face_on: bool,
    time: Time,
    angle: f32,
    rendered_frames: u32,
    captured: bool,
    exit_requested: bool,
    frames_since_log: u32,
    fps_timer: f32,
    current_size: (u32, u32),
    minimized: bool,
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
            self.two_cubes,
            self.reverse_order,
            self.camera_fixed,
            self.face_on,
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

    fn on_update(&mut self, _dt: f32) {
        let dt = self.time.tick();
        self.angle += dt * ROTATION_SPEED;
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
        if self.minimized || width == 0 || height == 0 {
            return;
        }

        let target = self.target_frames.unwrap_or(1);
        let capture_now =
            self.screenshot.is_some() && !self.captured && self.rendered_frames >= target;
        // En captura el ángulo es determinista (fijo o --time).
        let angle = if self.screenshot.is_some() {
            self.fixed_time.unwrap_or(DETERMINISTIC_ANGLE)
        } else {
            self.angle
        };

        let mut captured_image = None;
        if let Some(renderer) = self.renderer.as_mut() {
            match renderer.render(width, height, capture_now, angle) {
                Ok(image) => captured_image = image,
                Err(err) => error!("error al renderizar: {err}"),
            }
        }
        self.rendered_frames += 1;

        if let Some(image) = captured_image {
            self.handle_captured(image);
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
        self.minimized = false;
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
        title: "GameNgine — 2a: cubo".into(),
        width,
        height,
        ..WindowDesc::default()
    };
    let app = DemoApp {
        renderer: None,
        context: None,
        screenshot: args.screenshot,
        target_frames: args.frames,
        fixed_time: args.time,
        flip_winding: args.flip_winding,
        two_cubes: args.two_cubes,
        reverse_order: args.reverse_order,
        camera_fixed: args.camera_fixed,
        face_on: args.face_on,
        time: Time::new(),
        angle: 0.0,
        rendered_frames: 0,
        captured: false,
        exit_requested: false,
        frames_since_log: 0,
        fps_timer: 0.0,
        current_size: (0, 0),
        minimized: false,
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
