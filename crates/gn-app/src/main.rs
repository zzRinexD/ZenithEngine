//! Punto de entrada del motor. Subhito 0b-2: swapchain y frame loop.

mod cli;

use std::sync::Arc;

use gn_log::{assert_clean, error, info, log_file_path, trace, warn};
use gn_platform::{App, WindowDesc};
use gn_rhi::{Context, Renderer};
use winit::{event::WindowEvent, window::Window};

struct DemoApp {
    // El renderer se declara antes que el contexto para que se destruya primero.
    renderer: Option<Renderer>,
    context: Option<Arc<Context>>,
    frames: u32,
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
        let renderer = match Renderer::new(context.clone(), size.width, size.height) {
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

    fn on_update(&mut self, dt: f32) {
        self.frames += 1;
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
            // D19: sin render y sin pedir otro frame mientras esté minimizada.
            return;
        }

        if let Some(renderer) = self.renderer.as_mut()
            && let Err(err) = renderer.render(width, height)
        {
            error!("error al renderizar: {err}");
        }
        // FIFO/vsync limita el ritmo; `vkAcquireNextImageKHR` espera al
        // siguiente intervalo de presentación, así que la CPU no gira libre.
        window.request_redraw();
    }

    fn on_occlusion(&mut self, occluded: bool) {
        self.minimized = occluded;
        if occluded {
            info!("ventana oculta/minimizada: suspendiendo render");
        } else {
            info!("ventana visible: reanudando render");
        }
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
        info!("saliendo después de {} frames", self.frames);
        // Orden inverso: renderer (swapchain y recursos) y luego contexto.
        self.renderer = None;
        self.context = None;
        assert_clean("salida del Motor");
    }
}

fn main() {
    let args = cli::parse();
    gn_log::init();

    info!("GameNgine {}", env!("CARGO_PKG_VERSION"));
    info!("log: {}", log_file_path().display());

    if args.screenshot.is_some() {
        warn!("el modo --screenshot se implementa en el subhito 0b-3");
    }
    if let Some(frames) = args.frames {
        info!("objetivo de frames: {frames}");
    }

    let desc = WindowDesc {
        title: "GameNgine — 0b-2: swapchain".into(),
        ..WindowDesc::default()
    };
    let app = DemoApp {
        renderer: None,
        context: None,
        frames: 0,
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
}
