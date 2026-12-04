//! Capa de plataforma: ventana, eventos, input y reloj.
//!
//! Esta capa es deliberadamente delgada: traduce los eventos de `winit` a un
//! trait simple que el motor implementa. El editor y el runtime comparten la
//! misma ventana, así que cualquier cambio aquí afecta a ambos.

use std::time::Instant;

use winit::{
    application::ApplicationHandler,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    window::{Window, WindowAttributes},
};

/// Configuración inicial de la ventana.
#[derive(Debug, Clone)]
pub struct WindowDesc {
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub resizable: bool,
}

impl Default for WindowDesc {
    fn default() -> Self {
        Self {
            title: "GameNgine".into(),
            width: 1280,
            height: 720,
            resizable: true,
        }
    }
}

/// Interfaz que el motor/runtime implementa para recibir eventos de la plataforma.
pub trait App: 'static {
    /// La ventana ya existe y el dispositivo gráfico puede crearse.
    fn on_start(&mut self, window: &Window);
    /// Evento de ventana sin handle especial (teclado, ratón, etc.).
    fn on_event(&mut self, event: &WindowEvent, window: &Window);
    /// Actualización lógica. `dt` está en segundos.
    fn on_update(&mut self, dt: f32);
    /// Dibujo. Se llama cada vez que `winit` pide un redraw.
    fn on_render(&mut self, window: &Window);
    /// La ventana cambió de tamaño (píxeles físicos).
    fn on_resize(&mut self, width: u32, height: u32);
    /// La ventana pasó a estar oculta/minimizada (`true`) o visible (`false`).
    fn on_occlusion(&mut self, _occluded: bool) {}
    /// El app pide terminar el bucle (por ejemplo, tras la captura).
    fn should_exit(&self) -> bool {
        false
    }
    /// El bucle va a terminar.
    fn on_exit(&mut self);
}

struct Host<A: App> {
    app: A,
    desc: WindowDesc,
    window: Option<Window>,
    last_frame: Option<Instant>,
}

impl<A: App> Host<A> {
    fn new(desc: WindowDesc, app: A) -> Self {
        Self {
            app,
            desc,
            window: None,
            last_frame: None,
        }
    }
}

impl<A: App> ApplicationHandler for Host<A> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let attrs = WindowAttributes::default()
            .with_title(&self.desc.title)
            .with_inner_size(winit::dpi::PhysicalSize::new(
                self.desc.width,
                self.desc.height,
            ))
            .with_resizable(self.desc.resizable);

        let window = event_loop
            .create_window(attrs)
            .expect("no se pudo crear la ventana");

        self.app.on_start(&window);
        self.last_frame = Some(Instant::now());
        window.request_redraw();
        self.window = Some(window);
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: winit::window::WindowId,
        event: WindowEvent,
    ) {
        let Some(window) = self.window.as_ref() else {
            return;
        };

        match &event {
            WindowEvent::CloseRequested => {
                self.app.on_exit();
                event_loop.exit();
            }
            WindowEvent::KeyboardInput { event: key, .. }
                if key.state == winit::event::ElementState::Pressed
                    && matches!(
                        key.logical_key,
                        winit::keyboard::Key::Named(winit::keyboard::NamedKey::Escape)
                    ) =>
            {
                self.app.on_exit();
                event_loop.exit();
            }
            WindowEvent::Occluded(occluded) => {
                self.app.on_occlusion(*occluded);
            }
            WindowEvent::Resized(size) => {
                // 0x0 también se notifica: el motor lo usa para suspender el
                // render mientras la ventana está minimizada (D19).
                self.app.on_resize(size.width, size.height);
                window.request_redraw();
            }
            WindowEvent::RedrawRequested => {
                self.app.on_render(window);
                if self.app.should_exit() {
                    self.app.on_exit();
                    event_loop.exit();
                }
            }
            _ => self.app.on_event(&event, window),
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        let dt = self
            .last_frame
            .replace(now)
            .map(|last| now.duration_since(last).as_secs_f32())
            .unwrap_or(0.0);

        // Limitar el salto de tiempo si la ventana estuvo en segundo plano.
        self.app.on_update(dt.min(0.1));
        // Sin redraw aquí: con ControlFlow::Wait el bucle duerme hasta un evento.
    }
}

/// Arranca el bucle de la aplicación. Bloquea hasta que se cierre la ventana.
pub fn run<A: App>(desc: WindowDesc, app: A) -> Result<(), winit::error::EventLoopError> {
    let event_loop = EventLoop::new()?;
    // D18: dormir hasta el siguiente evento en vez de girar a CPU llena.
    event_loop.set_control_flow(ControlFlow::Wait);
    let mut host = Host::new(desc, app);
    event_loop.run_app(&mut host)
}

/// Utilidades de input que se comparten entre runtime y editor.
pub mod input {
    use winit::{event::WindowEvent, keyboard::Key};

    /// Traduce un evento a una acción de interés para el juego.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Action {
        None,
        Quit,
        ToggleWireframe,
        ToggleEditor,
    }

    pub fn classify(event: &WindowEvent) -> Action {
        if let WindowEvent::KeyboardInput { event: key, .. } = event {
            if key.state != winit::event::ElementState::Pressed {
                return Action::None;
            }
            if matches!(
                key.logical_key,
                Key::Named(winit::keyboard::NamedKey::Escape)
            ) {
                return Action::Quit;
            }
            if matches!(key.logical_key, Key::Character(ref c) if c == "F1") {
                return Action::ToggleEditor;
            }
            if matches!(key.logical_key, Key::Character(ref c) if c == "F2") {
                return Action::ToggleWireframe;
            }
        }
        Action::None
    }
}
