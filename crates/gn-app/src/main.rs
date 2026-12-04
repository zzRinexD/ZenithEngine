//! Punto de entrada del motor. Subhito 0b-1: Vulkan inicializado y validado.

mod cli;

use gn_log::{assert_clean, debug, error, info, log_file_path, trace, warn};
use gn_platform::{App, WindowDesc};
use gn_rhi::Context;
use winit::{event::WindowEvent, window::Window};

struct DemoApp {
    frames: u32,
    log_timer: f32,
    context: Option<Context>,
}

impl App for DemoApp {
    fn on_start(&mut self, window: &Window) {
        let size = window.inner_size();
        info!("ventana creada: {}x{}", size.width, size.height);

        match Context::new() {
            Ok(context) => {
                self.context = Some(context);
                assert_clean("creación del contexto de Vulkan");
            }
            Err(err) => {
                error!("no se pudo inicializar Vulkan: {err}");
                std::process::exit(1);
            }
        }
    }

    fn on_event(&mut self, event: &WindowEvent, _window: &Window) {
        trace!("evento: {event:?}");
    }

    fn on_update(&mut self, dt: f32) {
        self.frames += 1;
        self.log_timer += dt;
        if self.log_timer >= 5.0 {
            self.log_timer = 0.0;
            debug!("frames: {} (últimos 5 s)", self.frames);
        }
    }

    fn on_render(&mut self, _window: &Window) {
        // 0b: limpiar la pantalla a un color con Vulkan.
        // 0c: dibujar el triángulo.
    }

    fn on_resize(&mut self, width: u32, height: u32) {
        info!("resize: {width}x{height}");
    }

    fn on_exit(&mut self) {
        info!("saliendo después de {} frames", self.frames);
        assert_clean("salida del Motor");
    }
}

fn main() {
    let args = cli::parse();
    gn_log::init();

    info!("GameNgine {}", env!("CARGO_PKG_VERSION"));
    info!("log: {}", log_file_path().display());

    if args.screenshot.is_some() {
        warn!("el modo --screenshot se habilita en el subhito 0b-2 (aún no hay render)");
    }
    if let Some(frames) = args.frames {
        info!("objetivo de frames: {frames}");
    }

    let desc = WindowDesc {
        title: "GameNgine — 0b-1: Vulkan".into(),
        ..WindowDesc::default()
    };
    let app = DemoApp {
        frames: 0,
        log_timer: 0.0,
        context: None,
    };

    if let Err(err) = gn_platform::run(desc, app) {
        error!("error en el bucle principal: {err}");
        std::process::exit(1);
    }
    assert_clean("cierre del Motor");
}
