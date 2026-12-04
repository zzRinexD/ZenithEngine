//! Capa de plataforma: ventana, eventos, input y reloj.
//!
//! El estado de input usa teclas FÍSICAS (`KeyCode`/scancode), de modo que
//! WASD funciona con cualquier distribución de teclado. Al perder el foco o
//! minimizar se vacía el estado y se libera el ratón.

use std::{collections::HashSet, time::Instant};

use winit::{
    application::ApplicationHandler,
    event::{DeviceEvent, ElementState, MouseButton, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    keyboard::KeyCode,
    window::{CursorGrabMode, Window, WindowAttributes},
};

/// Estado de teclado y ratón del frame actual.
#[derive(Default)]
pub struct InputState {
    /// Teclas físicas actualmente pulsadas.
    pub keys: HashSet<KeyCode>,
    /// Delta de ratón acumulado desde el último frame.
    pub mouse_delta: (f32, f32),
    /// Rueda acumulada desde el último frame.
    pub wheel: f32,
    /// `true` mientras el ratón está capturado (botón derecho).
    pub mouse_captured: bool,
}

impl InputState {
    pub fn is_down(&self, code: KeyCode) -> bool {
        self.keys.contains(&code)
    }

    pub fn clear(&mut self) {
        self.keys.clear();
        self.mouse_delta = (0.0, 0.0);
        self.wheel = 0.0;
    }

    fn take_delta(&mut self) -> (f32, f32) {
        let delta = self.mouse_delta;
        self.mouse_delta = (0.0, 0.0);
        delta
    }

    fn take_wheel(&mut self) -> f32 {
        let wheel = self.wheel;
        self.wheel = 0.0;
        wheel
    }
}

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

/// Interfaz que el motor implementa para recibir eventos de la plataforma.
pub trait App: 'static {
    fn on_start(&mut self, window: &Window);
    fn on_event(&mut self, event: &WindowEvent, window: &Window);
    /// Actualización lógica. `dt` en segundos; `input` con teclado/ratón.
    fn on_update(&mut self, dt: f32, input: &InputState);
    fn on_render(&mut self, window: &Window);
    fn on_resize(&mut self, width: u32, height: u32);
    fn on_occlusion(&mut self, _occluded: bool) {}
    fn should_exit(&self) -> bool {
        false
    }
    fn on_exit(&mut self);
}

struct Host<A: App> {
    app: A,
    desc: WindowDesc,
    window: Option<Window>,
    input: InputState,
    last_frame: Option<Instant>,
}

impl<A: App> Host<A> {
    fn new(desc: WindowDesc, app: A) -> Self {
        Self {
            app,
            desc,
            window: None,
            input: InputState::default(),
            last_frame: None,
        }
    }

    fn set_mouse_captured(&mut self, captured: bool) {
        if captured {
            let grabbed_ok = self
                .window
                .as_ref()
                .map(|w| {
                    w.set_cursor_grab(CursorGrabMode::Locked)
                        .or_else(|_| w.set_cursor_grab(CursorGrabMode::Confined))
                        .is_ok()
                })
                .unwrap_or(false);
            if !grabbed_ok {
                gn_log::warn!("no se pudo capturar el ratón");
            }
            if let Some(window) = self.window.as_ref() {
                window.set_cursor_visible(false);
            }
        } else {
            if let Some(window) = self.window.as_ref() {
                let _ = window.set_cursor_grab(CursorGrabMode::None);
                window.set_cursor_visible(true);
            }
        }
        self.input.mouse_captured = captured;
    }

    fn release_all(&mut self) {
        self.input.clear();
        self.input.mouse_captured = false;
        if let Some(window) = self.window.as_ref() {
            let _ = window.set_cursor_grab(CursorGrabMode::None);
            window.set_cursor_visible(true);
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
        if self.window.is_none() {
            return;
        }

        match &event {
            WindowEvent::CloseRequested => {
                self.app.on_exit();
                event_loop.exit();
            }
            WindowEvent::KeyboardInput { event: key, .. } => {
                if let winit::keyboard::PhysicalKey::Code(code) = key.physical_key {
                    if key.state == ElementState::Pressed {
                        self.input.keys.insert(code);
                    } else {
                        self.input.keys.remove(&code);
                    }
                }
                if key.state == ElementState::Pressed
                    && matches!(
                        key.logical_key,
                        winit::keyboard::Key::Named(winit::keyboard::NamedKey::Escape)
                    )
                {
                    if self.input.mouse_captured {
                        // Esc libera el ratón, no cierra la app.
                        self.set_mouse_captured(false);
                    } else {
                        self.app.on_exit();
                        event_loop.exit();
                    }
                }
                if let Some(window) = self.window.as_ref() {
                    self.app.on_event(&event, window);
                }
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Right,
                ..
            } => {
                let captured = *state == ElementState::Pressed;
                self.set_mouse_captured(captured);
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let (x, y) = match delta {
                    winit::event::MouseScrollDelta::LineDelta(x, y) => (*x, *y),
                    winit::event::MouseScrollDelta::PixelDelta(p) => (p.x as f32, p.y as f32),
                };
                self.input.wheel += y;
                let _ = x;
            }
            WindowEvent::Focused(false) => {
                self.release_all();
                if let Some(window) = self.window.as_ref() {
                    self.app.on_event(&event, window);
                }
            }
            WindowEvent::Occluded(true) => {
                self.release_all();
                self.app.on_occlusion(true);
            }
            WindowEvent::Occluded(false) => self.app.on_occlusion(false),
            WindowEvent::Resized(size) => {
                if size.width == 0 || size.height == 0 {
                    self.release_all();
                } else {
                    self.app.on_resize(size.width, size.height);
                }
                if let Some(window) = self.window.as_ref() {
                    window.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => {
                if let Some(window) = self.window.as_ref() {
                    self.app.on_render(window);
                    if self.app.should_exit() {
                        self.app.on_exit();
                        event_loop.exit();
                    }
                }
            }
            _ => {
                if let Some(window) = self.window.as_ref() {
                    self.app.on_event(&event, window);
                }
            }
        }
    }

    fn device_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        _device_id: winit::event::DeviceId,
        event: DeviceEvent,
    ) {
        if let DeviceEvent::MouseMotion { delta } = event {
            self.input.mouse_delta.0 += delta.0 as f32;
            self.input.mouse_delta.1 += delta.1 as f32;
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        let dt = self
            .last_frame
            .replace(now)
            .map(|last| now.duration_since(last).as_secs_f32())
            .unwrap_or(0.0)
            .min(0.1);
        self.app.on_update(dt, &self.input);
        // Consumimos deltas de ratón/rueda una vez por frame.
        self.input.take_delta();
        self.input.take_wheel();
    }
}

/// Arranca el bucle de la aplicación. Bloquea hasta que se cierre.
pub fn run<A: App>(desc: WindowDesc, app: A) -> Result<(), winit::error::EventLoopError> {
    let event_loop = EventLoop::new()?;
    event_loop.set_control_flow(ControlFlow::Wait);
    let mut host = Host::new(desc, app);
    event_loop.run_app(&mut host)
}

/// Utilidades de input compartidas entre runtime y editor.
pub mod input {
    use winit::event::WindowEvent;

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
                winit::keyboard::Key::Named(winit::keyboard::NamedKey::Escape)
            ) {
                return Action::Quit;
            }
            if matches!(key.logical_key, winit::keyboard::Key::Character(ref c) if c == "F1") {
                return Action::ToggleEditor;
            }
            if matches!(key.logical_key, winit::keyboard::Key::Character(ref c) if c == "F2") {
                return Action::ToggleWireframe;
            }
        }
        Action::None
    }
}
