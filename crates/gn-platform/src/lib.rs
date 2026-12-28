//! Capa de plataforma: ventana, eventos, input y reloj.
//!
//! El estado de input usa teclas FÍSICAS (`KeyCode`/scancode), de modo que
//! WASD funciona con cualquier distribución de teclado. Al perder el foco o
//! minimizar se vacía el estado y se libera el ratón.

use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

use gn_core::redraw::{
    HeldAction, HeldActions, InputScript, RedrawMode, RedrawReason, RedrawState, Wake, camera_dt,
    earliest_wakeup, plan_from_host_state,
};

use winit::{
    application::ApplicationHandler,
    event::{DeviceEvent, ElementState, MouseButton, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, DeviceEvents, EventLoop},
    keyboard::KeyCode,
    window::{CursorGrabMode, Window, WindowAttributes},
};

/// Evento de teclado propio (sin tipos de winit), para testear el handler.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyEvent {
    pub code: KeyCode,
    pub pressed: bool,
    pub repeat: bool,
    /// `true` si winit marcó el evento como sintético (`is_synthetic`).
    pub synthetic: bool,
}

/// Convierte los campos de un `KeyboardInput` de winit en `KeyEvent`.
/// `None` si la tecla física no se identificó como `PhysicalKey::Code`.
pub fn key_event_from_winit(
    physical_key: winit::keyboard::PhysicalKey,
    state: ElementState,
    repeat: bool,
    is_synthetic: bool,
) -> Option<KeyEvent> {
    match physical_key {
        winit::keyboard::PhysicalKey::Code(code) => Some(KeyEvent {
            code,
            pressed: state == ElementState::Pressed,
            repeat,
            synthetic: is_synthetic,
        }),
        _ => None,
    }
}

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
    /// Última posición del cursor (para restaurarla al soltar).
    pub cursor_pos: (i32, i32),
}

impl InputState {
    pub fn is_down(&self, code: KeyCode) -> bool {
        self.keys.contains(&code)
    }

    /// Tecla pulsada (el conjunto se registra siempre, D57).
    pub fn key_pressed(&mut self, code: KeyCode) {
        self.keys.insert(code);
    }

    /// Tecla soltada.
    pub fn key_released(&mut self, code: KeyCode) {
        self.keys.remove(&code);
    }

    /// Procesa un evento de teclado (misma ruta que el handler del Host, sin
    /// winit) con el modelo de NIVEL (D57, restaurado en D72):
    ///
    /// - una pulsación guarda la tecla, haya o no captura; las repeticiones y
    ///   los eventos sintéticos no cambian nada (la tecla ya está guardada);
    /// - una suelta siempre la quita.
    ///
    /// La captura no altera el conjunto: `movement_axes` decide si se aplica.
    /// Así, una tecla mantenida desde antes de capturar mueve en cuanto hay
    /// captura, igual que en un motor normal.
    pub fn process_key(&mut self, event: KeyEvent) {
        if event.pressed {
            self.keys.insert(event.code);
        } else {
            self.keys.remove(&event.code);
        }
    }

    pub fn clear(&mut self) {
        self.keys.clear();
        self.mouse_delta = (0.0, 0.0);
        self.wheel = 0.0;
    }

    /// Teclas de movimiento apretadas, en el orden de `MOVEMENT_KEYS`.
    pub fn movement_keys(&self) -> Vec<KeyCode> {
        MOVEMENT_KEYS
            .iter()
            .copied()
            .filter(|key| self.keys.contains(key))
            .collect()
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

/// Ejes de movimiento derivados del estado de teclas y la captura (D57).
/// Si `captured` es `false`, devuelve movimiento cero: las teclas se registran
/// siempre (modelo de nivel, D72) pero solo se aplican con captura.
///
/// Tabla de teclas (D73): W/S adelante-atrás por la mirada, A/D lateral,
/// Espacio/E sube, Control izquierdo/C/Q baja, Shift izquierdo acelera. Varias
/// teclas de la misma dirección NO se suman: dan el mismo valor que una sola.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct MoveAxes {
    pub forward: f32,
    pub right: f32,
    pub up: f32,
    pub boost: bool,
}

pub fn movement_axes(keys: &HashSet<KeyCode>, captured: bool) -> MoveAxes {
    if !captured {
        return MoveAxes::default();
    }
    let mut axes = MoveAxes::default();
    if keys.contains(&KeyCode::KeyW) {
        axes.forward += 1.0;
    }
    if keys.contains(&KeyCode::KeyS) {
        axes.forward -= 1.0;
    }
    if keys.contains(&KeyCode::KeyD) {
        axes.right += 1.0;
    }
    if keys.contains(&KeyCode::KeyA) {
        axes.right -= 1.0;
    }
    if keys.contains(&KeyCode::Space) || keys.contains(&KeyCode::KeyE) {
        axes.up += 1.0;
    }
    if keys.contains(&KeyCode::ControlLeft)
        || keys.contains(&KeyCode::KeyC)
        || keys.contains(&KeyCode::KeyQ)
    {
        axes.up -= 1.0;
    }
    axes.boost = keys.contains(&KeyCode::ShiftLeft);
    axes
}

/// Teclas que alimentan `movement_axes` (exactamente estas diez).
pub const MOVEMENT_KEYS: [KeyCode; 10] = [
    KeyCode::KeyW,
    KeyCode::KeyS,
    KeyCode::KeyD,
    KeyCode::KeyA,
    KeyCode::Space,
    KeyCode::KeyE,
    KeyCode::ControlLeft,
    KeyCode::KeyC,
    KeyCode::KeyQ,
    KeyCode::ShiftLeft,
];

/// Intervalo mínimo entre reintentos de captura mientras el botón derecho sigue
/// físicamente pulsado: evita llamar a `set_cursor_grab` por cada evento de
/// movimiento del ratón.
const CAPTURE_RETRY_INTERVAL: Duration = Duration::from_millis(200);

/// Número del botón derecho en `DeviceEvent::Button`.
///
/// winit NO normaliza los números entre plataformas: en el raw input de Windows
/// 0 = izquierdo, 1 = derecho y 2 = central, mientras que en X11 `detail` es
/// 1 = izquierdo, 2 = central y 3 = derecho. La pista física solo se usa donde
/// el número es conocido.
#[cfg(target_os = "windows")]
const RAW_RIGHT_BUTTON: u32 = 1;

/// Nombre corto de la variante del evento, sin volcar datos grandes.
pub fn window_event_name(event: &WindowEvent) -> String {
    let name = match event {
        WindowEvent::Focused(focused) => return format!("Focused({focused})"),
        WindowEvent::CursorEntered { .. } => "CursorEntered",
        WindowEvent::CursorLeft { .. } => "CursorLeft",
        WindowEvent::MouseInput { .. } => "MouseInput",
        WindowEvent::MouseWheel { .. } => "MouseWheel",
        WindowEvent::ModifiersChanged(_) => "ModifiersChanged",
        WindowEvent::Occluded(_) => "Occluded",
        WindowEvent::Resized(_) => "Resized",
        WindowEvent::Moved(_) => "Moved",
        WindowEvent::ScaleFactorChanged { .. } => "ScaleFactorChanged",
        WindowEvent::CloseRequested => "CloseRequested",
        WindowEvent::CursorMoved { .. } => "CursorMoved",
        WindowEvent::RedrawRequested => "RedrawRequested",
        other => {
            let debug = format!("{other:?}");
            let variant = debug.split(['(', ' ']).next().unwrap_or("Desconocido");
            return format!("Other({variant})");
        }
    };
    name.to_string()
}

/// Datos de una línea `event-trace` (3e.7.3).
pub struct EventTrace<'a> {
    pub rel_ms: u128,
    pub name: &'a str,
    /// `window.has_focus()`.
    pub has_focus: bool,
    /// Foco que cree el Host.
    pub host_focus: bool,
    pub cursor_moves_previos: u32,
    pub redraws_previos: u32,
}

/// Construye la línea `event-trace` (pura, con test unitario).
pub fn format_event_trace(trace: &EventTrace<'_>) -> String {
    format!(
        "event-trace: +{}ms {} has_focus={} host_focus={} cursor_moves_previos={} redraws_previos={}",
        trace.rel_ms,
        trace.name,
        trace.has_focus,
        trace.host_focus,
        trace.cursor_moves_previos,
        trace.redraws_previos
    )
}

/// Contadores de eventos ruidosos (CursorMoved, RedrawRequested): no escriben
/// línea; salen en la siguiente línea trazada y se reinician.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct EventCounters {
    pub cursor_moves: u32,
    pub redraws: u32,
}

impl EventCounters {
    /// Cuenta el evento si es ruidoso. Devuelve `true` si no debe trazarse.
    pub fn count(&mut self, event: &WindowEvent) -> bool {
        match event {
            WindowEvent::CursorMoved { .. } => {
                self.cursor_moves += 1;
                true
            }
            WindowEvent::RedrawRequested => {
                self.redraws += 1;
                true
            }
            _ => false,
        }
    }

    /// Toma los contadores para la siguiente línea y los reinicia.
    pub fn take(&mut self) -> (u32, u32) {
        let taken = (self.cursor_moves, self.redraws);
        self.cursor_moves = 0;
        self.redraws = 0;
        taken
    }
}

/// Datos de una línea de traza de ratón (3e.7.2).
pub struct MouseTrace<'a> {
    pub rel_ms: u128,
    pub button: MouseButton,
    pub state: ElementState,
    pub focused: bool,
    pub capture_before: bool,
    pub capture_after: bool,
    pub movement_keys: &'a [KeyCode],
}

/// Construye la línea `mouse-trace` (pura, con test unitario).
pub fn format_mouse_trace(trace: &MouseTrace<'_>) -> String {
    format!(
        "mouse-trace: +{}ms MouseInput button={:?} state={:?} foco={} captura_antes={} captura_despues={} teclas_movimiento={:?}",
        trace.rel_ms,
        trace.button,
        trace.state,
        trace.focused,
        trace.capture_before,
        trace.capture_after,
        trace.movement_keys
    )
}

/// Máquina de estado PURA de captura del ratón (testeable sin ventana).
///
/// Regla: solo se captura con el botón **derecho** pulsado Y la ventana con
/// foco. Cualquier otro caso = no capturado. Al perder el foco se vacía el
/// botón y se libera.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CaptureState {
    right_pressed: bool,
    focused: bool,
    captured: bool,
}

impl CaptureState {
    fn recompute(&mut self) -> bool {
        let target = self.right_pressed && self.focused;
        if target != self.captured {
            self.captured = target;
            true
        } else {
            false
        }
    }

    /// Evento del botón derecho. Devuelve `true` si cambia el estado capturado.
    pub fn right_button(&mut self, pressed: bool) -> bool {
        self.right_pressed = pressed;
        self.recompute()
    }

    /// Evento de foco. Al perderlo se vacía el botón y se libera la captura.
    pub fn focus(&mut self, focused: bool) -> bool {
        self.focused = focused;
        if !focused {
            self.right_pressed = false;
        }
        self.recompute()
    }

    /// Vacía el estado (minimizar/oclusión) y libera la captura.
    pub fn clear(&mut self) -> bool {
        self.right_pressed = false;
        self.recompute()
    }

    pub fn is_captured(&self) -> bool {
        self.captured
    }

    /// El botón derecho sigue pulsado (aunque la captura no esté activa, p. ej.
    /// porque la ventana no tenía foco al pulsarlo).
    pub fn right_pressed(&self) -> bool {
        self.right_pressed
    }
}

/// Qué hace la tecla Esc en el Host cuando llega pulsada.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EscapeAction {
    /// Hay ratón capturado: soltarlo (no cerrar).
    ReleaseMouse,
    /// Cerrar la aplicación (comportamiento del editor/visor).
    Quit,
    /// No hacer nada: Esc sigue como tecla normal para la app y los scripts.
    Pass,
}

/// Decide el efecto de Esc según la captura del ratón y si la app quiere que
/// Esc cierre. Pura para probarla sin ventana.
pub fn escape_action(mouse_captured: bool, escape_quits: bool) -> EscapeAction {
    if mouse_captured {
        EscapeAction::ReleaseMouse
    } else if escape_quits {
        EscapeAction::Quit
    } else {
        EscapeAction::Pass
    }
}

/// Limpieza común al cierre de ventana, `Host::exit()` o fallo de captura del
/// cursor: vacía input, captura y acciones sostenidas. Si había acciones
/// sostenidas registra un motivo Input para que arranque el margen de 250 ms
/// (D67). Devuelve `true` si había acciones sostenidas.
pub fn release_all_state(
    input: &mut InputState,
    capture: &mut CaptureState,
    held: &mut HeldActions,
    redraw: &mut RedrawState,
    now: Instant,
) -> bool {
    input.clear();
    input.mouse_captured = false;
    capture.clear();
    if held.release_all() {
        redraw.request_input(1, now);
        true
    } else {
        false
    }
}

/// Política de renderizado según el foco de la ventana (basada en TIEMPO).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FocusPolicy {
    /// Renderiza siempre (a tope).
    Always,
    /// Limita a `fps` frames por segundo.
    Throttle(f32),
    /// No renderiza (0 % CPU).
    Pause,
}

/// Calcula la próxima hora límite de render.
/// - `Always` → `Some(now)` (ahora).
/// - `Pause` → `None`.
/// - `Throttle(fps)` → `Some(now)` si ya pasó el intervalo, si no `Some(last+intervalle)`
///   (un único deadline; tras un retraso largo no se acumulan frames atrasados).
pub fn next_render_deadline(
    policy: FocusPolicy,
    last_render: Instant,
    now: Instant,
) -> Option<Instant> {
    match policy {
        FocusPolicy::Always => Some(now),
        FocusPolicy::Pause => None,
        FocusPolicy::Throttle(fps) => {
            let interval = std::time::Duration::from_secs_f32(1.0 / fps.max(1e-3));
            let deadline = last_render + interval;
            if now >= deadline {
                Some(now)
            } else {
                Some(deadline)
            }
        }
    }
}

/// Configuración inicial de la ventana.
#[derive(Debug, Clone)]
pub struct WindowDesc {
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub resizable: bool,
    /// Arranca maximizada (juegos exportados).
    pub maximized: bool,
    /// Arranca a pantalla completa sin bordes (juegos exportados).
    pub fullscreen: bool,
    /// ¿El clic derecho captura el cursor? Los juegos exportados navegan sin
    /// captura; el editor y el visor de gn-app la mantienen.
    pub capture_mouse: bool,
    /// ¿Esc cierra la app cuando el ratón no está capturado? El runtime de
    /// juegos lo desactiva: allí Esc es una tecla más para los scripts (en el
    /// editor es "salir del modo Play", pero en un juego cierra sin querer).
    pub escape_quits: bool,
    /// Política de fondo: `None` = a tope, `Some(0.0)` = pausa, `Some(n)` = throttle n fps.
    pub background_fps: Option<f32>,
    /// Fuerza render Always (captura/frames/tests).
    pub force_always: bool,
    /// Depuración: fuerza la política "sin foco" aunque la ventana tenga foco.
    pub debug_unfocused: bool,
    pub redraw: RedrawMode,
    pub debug_force_capture: bool,
    pub script: Option<InputScript>,
    pub debug_exit_after_ms: Option<u64>,
    pub debug_redraw_trace: bool,
    pub redraw_grace_ms: u32,
    /// Depuración: desactiva la regla de acciones sostenidas (D67).
    pub debug_no_hold: bool,
    /// Depuración: loguea cada evento de teclado que procesa el Host.
    pub debug_key_trace: bool,
    /// Depuración: eventos de teclado simulados `(ms, tecla, pressed)`.
    pub debug_fake_keys: Vec<(u64, KeyCode, bool)>,
}

impl Default for WindowDesc {
    fn default() -> Self {
        Self {
            title: "GameNgine".into(),
            width: 1280,
            height: 720,
            resizable: true,
            maximized: false,
            fullscreen: false,
            capture_mouse: true,
            escape_quits: true,
            background_fps: None,
            force_always: false,
            debug_unfocused: false,
            redraw: RedrawMode::OnDemand,
            debug_force_capture: false,
            script: None,
            debug_exit_after_ms: None,
            debug_redraw_trace: false,
            redraw_grace_ms: 250,
            debug_no_hold: false,
            debug_key_trace: false,
            debug_fake_keys: Vec::new(),
        }
    }
}

/// Interfaz que el motor implementa para recibir eventos de la plataforma.
pub trait App: 'static {
    fn on_start(&mut self, window: &Window);
    fn on_event(&mut self, event: &WindowEvent, window: &Window);
    /// Actualización lógica. `dt` en segundos; `input` con teclado/ratón.
    fn on_update(&mut self, dt: f32, input: &InputState);
    /// Igual que `on_update` pero con la ventana disponible, para aplicar
    /// estado del sistema justo después del step (D137: captura de cursor).
    /// Por defecto delega en `on_update`; los que necesiten la ventana lo
    /// sobrescriben.
    fn on_update_with_window(&mut self, dt: f32, input: &InputState, _window: &Window) {
        self.on_update(dt, input);
    }
    /// true si la app quiere el ratón capturado para deltas relativos
    /// (D137: `input.set_cursor_locked(true)` desde Lua). Por defecto false.
    fn wants_mouse_capture(&self) -> bool {
        false
    }
    fn on_render(&mut self, window: &Window);
    fn on_resize(&mut self, width: u32, height: u32);
    fn on_occlusion(&mut self, _occluded: bool) {}
    fn should_exit(&self) -> bool {
        false
    }
    fn on_exit(&mut self);
    fn redraw_request(&mut self) -> Option<(RedrawReason, u64)> {
        None
    }
}

struct Host<A: App> {
    app: A,
    desc: WindowDesc,
    window: Option<Window>,
    input: InputState,
    focused: bool,
    capture: CaptureState,
    cursor_pos: Option<winit::dpi::PhysicalPosition<i32>>,
    host_start: Option<Instant>,
    last_frame: Option<Instant>,
    last_render: Option<Instant>,
    minimized: bool,
    focus_gained_at: Option<Instant>,
    redraw: RedrawState,
    script: Option<InputScript>,
    exit_at: Option<Instant>,
    exiting: bool,
    last_wake: Option<Wake>,
    was_resting: bool,
    /// Acciones sostenidas (D67) y si la regla está activa (`--debug-no-hold`).
    held: HeldActions,
    hold_enabled: bool,
    /// Eventos de teclado simulados `(ms desde host_start, tecla, pressed)`.
    fake_keys: Vec<(u64, KeyCode, bool)>,
    fake_index: usize,
    /// Repeticiones de Windows acumuladas por tecla (no se loguean una a una).
    repeat_counts: std::collections::HashMap<KeyCode, u32>,
    /// Contadores de CursorMoved/RedrawRequested para la traza de eventos.
    event_counters: EventCounters,
    /// Botón derecho físico según los eventos crudos del dispositivo (llegan
    /// aunque la ventana no tenga foco). Permite reintentar la captura al
    /// recuperar el foco sin haber soltado el botón.
    raw_right_down: bool,
    /// Último intento de captura: limita los reintentos por movimiento.
    last_capture_attempt: Option<Instant>,
}

/// ¿Se acumula el delta de `DeviceEvent::MouseMotion`? (D137: el cursor
/// bloqueado desde Lua pide captura aunque el Host no la haya activado con
/// el botón derecho.)
fn accumulates_mouse_motion(captured: bool, wants_capture: bool) -> bool {
    captured || wants_capture
}

impl<A: App> Host<A> {
    fn exit(&mut self, event_loop: &ActiveEventLoop) {
        if self.exiting {
            return;
        }
        self.exiting = true;
        self.release_all();
        gn_log::info!("redraw: contadores {:?}", self.redraw.counts());
        self.app.on_exit();
        event_loop.exit();
    }

    /// Único sitio que aplica un evento de teclado al `InputState`: lo usan el
    /// handler real y los eventos simulados de `--debug-fake-key`.
    ///
    /// Las repeticiones de Windows no se loguean una a una: se acumulan por
    /// tecla y salen como `repeats_previos=N` en la siguiente línea no repetida
    /// de esa tecla. Su efecto sobre `InputState` es el mismo (modelo de nivel,
    /// D72).
    fn handle_key(&mut self, event: KeyEvent) {
        if event.repeat {
            *self.repeat_counts.entry(event.code).or_insert(0) += 1;
            self.input.process_key(event);
            return;
        }
        let repeats = self.repeat_counts.remove(&event.code).unwrap_or(0);
        let keys_before = self.input.keys.clone();
        self.input.process_key(event);
        if self.desc.debug_key_trace {
            let axes = movement_axes(&self.input.keys, self.input.mouse_captured);
            gn_log::info!(
                "key-trace: +{}ms {:?} {} repeat={} synthetic={} repeats_previos={} captura={} teclas={:?}->{:?} axes={:?}",
                self.rel_ms(),
                event.code,
                if event.pressed { "Pressed" } else { "Released" },
                event.repeat,
                event.synthetic,
                repeats,
                self.input.mouse_captured,
                keys_before,
                self.input.keys,
                axes
            );
        }
    }

    /// Aplica un botón del ratón y devuelve la línea `mouse-trace` construida
    /// (se loguea solo con `--debug-key-trace`). Único sitio del handler real:
    /// `--debug-fake-mouse` de gn-app solo falsea el delta, no genera MouseInput.
    fn handle_mouse_button(&mut self, button: MouseButton, state: ElementState) -> String {
        let capture_before = self.input.mouse_captured;
        if button == MouseButton::Right {
            // Sincroniza la pista física con el evento de ventana: si el evento
            // crudo se perdió, aquí se recupera el estado real del botón.
            self.note_raw_right_button(state == ElementState::Pressed);
            let changed = self.capture.right_button(state == ElementState::Pressed);
            if changed {
                let target = self.capture.is_captured();
                self.set_mouse_captured(target);
            } else if state == ElementState::Pressed && self.desc.debug_key_trace {
                let reason = if self.capture.focused {
                    "sin cambio de estado"
                } else {
                    "sin foco"
                };
                gn_log::info!("mouse-trace: captura omitida: {reason}");
            }
        }
        let movement = self.input.movement_keys();
        let line = format_mouse_trace(&MouseTrace {
            rel_ms: self.rel_ms(),
            button,
            state,
            focused: self.focused,
            capture_before,
            capture_after: self.input.mouse_captured,
            movement_keys: &movement,
        });
        if self.desc.debug_key_trace {
            gn_log::info!("{line}");
        }
        line
    }

    /// Procesa los eventos de teclado simulados ya vencidos (en orden).
    fn process_due_fake_keys(&mut self) {
        let Some(start) = self.host_start else {
            return;
        };
        let elapsed = start.elapsed().as_millis() as u64;
        while let Some((ms, code, pressed)) = self.fake_keys.get(self.fake_index).copied() {
            if ms > elapsed {
                break;
            }
            self.fake_index += 1;
            self.handle_key(KeyEvent {
                code,
                pressed,
                repeat: false,
                synthetic: false,
            });
        }
    }

    /// Único sitio de transición de acciones sostenidas según la captura (D67).
    /// Al soltar la última se registra un motivo Input: arranca el margen de
    /// 250 ms y luego vuelve el reposo.
    fn held_transition(&mut self, captured: bool) {
        if captured && self.hold_enabled {
            if self.held.acquire(HeldAction::CameraNav) {
                gn_log::info!("redraw: accion sostenida CameraNav adquirida");
            }
        } else if self.held.release(HeldAction::CameraNav) {
            gn_log::info!("redraw: accion sostenida CameraNav liberada");
            self.redraw.request_input(1, Instant::now());
        }
    }

    fn new(desc: WindowDesc, app: A) -> Self {
        let mut redraw = RedrawState::new(desc.redraw);
        let script = desc.script;
        redraw.set_grace(std::time::Duration::from_millis(
            desc.redraw_grace_ms as u64,
        ));
        let hold_enabled = !desc.debug_no_hold;
        let fake_keys = desc.debug_fake_keys.clone();
        Self {
            app,
            desc,
            window: None,
            input: InputState::default(),
            focused: false,
            capture: CaptureState::default(),
            cursor_pos: None,
            host_start: None,
            last_frame: None,
            last_render: None,
            minimized: false,
            focus_gained_at: None,
            redraw,
            script,
            exit_at: None,
            exiting: false,
            last_wake: None,
            was_resting: false,
            held: HeldActions::new(),
            hold_enabled,
            fake_keys,
            fake_index: 0,
            repeat_counts: std::collections::HashMap::new(),
            event_counters: EventCounters::default(),
            raw_right_down: false,
            last_capture_attempt: None,
        }
    }

    /// Traza de nombre de CADA evento de ventana, antes de cualquier filtro.
    /// Se activa con `--debug-key-trace`; CursorMoved y RedrawRequested solo
    /// se cuentan.
    fn trace_window_event(&mut self, event: &WindowEvent) {
        if !self.desc.debug_key_trace || self.event_counters.count(event) {
            return;
        }
        let name = window_event_name(event);
        let (cursor_moves_previos, redraws_previos) = self.event_counters.take();
        let trace = format_event_trace(&EventTrace {
            rel_ms: self.rel_ms(),
            name: &name,
            has_focus: self
                .window
                .as_ref()
                .is_some_and(|window| window.has_focus()),
            host_focus: self.focused,
            cursor_moves_previos,
            redraws_previos,
        });
        gn_log::info!("{trace}");
    }

    /// Milisegundos desde `host_start` (0 si aún no existe).
    fn rel_ms(&self) -> u128 {
        self.host_start.map_or(0, |s| s.elapsed().as_millis())
    }

    /// Repeticiones acumuladas de una tecla (expuesto para tests).
    #[cfg(test)]
    fn pending_repeats(&self, code: KeyCode) -> u32 {
        self.repeat_counts.get(&code).copied().unwrap_or(0)
    }

    fn current_policy(&self) -> FocusPolicy {
        if self.desc.force_always {
            return FocusPolicy::Always;
        }
        // Modo depuración: simula "sin foco" aunque la ventana lo tenga.
        if self.desc.debug_unfocused {
            return if self.minimized {
                FocusPolicy::Pause
            } else {
                match self.desc.background_fps {
                    None => FocusPolicy::Always,
                    Some(0.0) => FocusPolicy::Pause,
                    Some(n) => FocusPolicy::Throttle(n),
                }
            };
        }
        if self.focused {
            return FocusPolicy::Always;
        }
        if self.minimized {
            return FocusPolicy::Pause;
        }
        match self.desc.background_fps {
            None => FocusPolicy::Always,
            Some(0.0) => FocusPolicy::Pause,
            Some(n) => FocusPolicy::Throttle(n),
        }
    }

    #[allow(clippy::collapsible_if)]
    fn set_mouse_captured(&mut self, captured: bool) {
        if captured && !self.desc.capture_mouse {
            return;
        }
        if captured {
            let trace = self.desc.debug_key_trace;
            let mut grab_error = None;
            if let Some(window) = self.window.as_ref() {
                self.cursor_pos = Some(winit::dpi::PhysicalPosition::new(
                    self.input.cursor_pos.0,
                    self.input.cursor_pos.1,
                ));
                let locked = window.set_cursor_grab(CursorGrabMode::Locked);
                if trace {
                    gn_log::info!(
                        "mouse-trace: set_cursor_grab modo=Locked resultado={:?}",
                        locked.as_ref().map(|_| "Ok").map_err(|e| e.to_string())
                    );
                }
                match locked {
                    Ok(()) => {}
                    Err(first) => {
                        let confined = window.set_cursor_grab(CursorGrabMode::Confined);
                        if trace {
                            gn_log::info!(
                                "mouse-trace: set_cursor_grab modo=Confined resultado={:?}",
                                confined.as_ref().map(|_| "Ok").map_err(|e| e.to_string())
                            );
                        }
                        if let Err(second) = confined {
                            grab_error = Some(format!("Locked: {first}; Confined: {second}"));
                        }
                    }
                }
                if grab_error.is_none() {
                    if trace {
                        gn_log::info!("mouse-trace: set_cursor_visible(false)");
                    }
                    window.set_cursor_visible(false);
                }
            }
            if let Some(err) = grab_error {
                self.capture_failed(err, trace);
                return;
            }
        } else {
            if let Some(window) = self.window.as_ref() {
                let _ = window.set_cursor_grab(CursorGrabMode::None);
                window.set_cursor_visible(true);
                if let Some(position) = self.cursor_pos.take() {
                    if window.set_cursor_position(position).is_err() {
                        gn_log::warn!("no se pudo restaurar la posición del cursor");
                    }
                }
            }
        }
        self.input.mouse_captured = captured;
        self.held_transition(captured);
    }

    /// Limpieza cuando `set_cursor_grab` falla: suelta el cursor y la acción
    /// sostenida, pero NO olvida que el botón derecho puede seguir pulsado.
    /// Así el reintento (al moverse el ratón o al recuperar el foco) puede
    /// capturar sin exigir soltar y volver a pulsar el botón.
    fn capture_failed(&mut self, err: String, trace: bool) {
        gn_log::warn!(
            "no se pudo capturar el ratón: {err}; se reintentará mientras el botón derecho siga pulsado"
        );
        if trace {
            gn_log::info!("mouse-trace: captura omitida: set_cursor_grab falló");
        }
        if let Some(window) = self.window.as_ref() {
            let _ = window.set_cursor_grab(CursorGrabMode::None);
            window.set_cursor_visible(true);
        }
        self.input.mouse_captured = false;
        if self.held.release(HeldAction::CameraNav) {
            gn_log::info!("redraw: accion sostenida CameraNav liberada (fallo de captura)");
            self.redraw.request_input(1, Instant::now());
        }
        self.last_capture_attempt = Some(Instant::now());
    }

    /// Anota el estado físico del botón derecho según la pista cruda.
    fn note_raw_right_button(&mut self, pressed: bool) {
        self.raw_right_down = pressed;
    }

    /// Escucha de eventos de dispositivo según el estado (D79): con foco,
    /// solo con foco; sin foco, siempre mientras el botón derecho siga
    /// pulsado, para enterarse de la suelta fuera de la ventana y no
    /// recapturar al volver con el botón ya suelto. Con traza, siempre.
    fn update_device_listening(&self, event_loop: &ActiveEventLoop) {
        let mode = if self.desc.debug_key_trace
            || (self.raw_right_down && (!self.focused || self.minimized))
        {
            DeviceEvents::Always
        } else {
            DeviceEvents::WhenFocused
        };
        event_loop.listen_device_events(mode);
    }

    /// Reintenta la captura si el botón derecho sigue físicamente pulsado y la
    /// ventana tiene foco. Se llama al mover el ratón y al recuperar el foco;
    /// el intervalo mínimo evita repetir `set_cursor_grab` en cada evento.
    fn retry_capture(&mut self, now: Instant) {
        if !self.desc.capture_mouse
            || self.input.mouse_captured
            || !self.raw_right_down
            || !self.focused
        {
            return;
        }
        if self
            .last_capture_attempt
            .is_some_and(|last| now.duration_since(last) < CAPTURE_RETRY_INTERVAL)
        {
            return;
        }
        self.last_capture_attempt = Some(now);
        // Sincroniza la máquina con el foco real y, si el Pressed del botón se
        // perdió (el click fue a otra ventana), lo sintetiza: el estado físico
        // dice que sigue apretado.
        self.capture.focus(true);
        self.capture.right_button(true);
        if self.capture.is_captured() && !self.input.mouse_captured {
            gn_log::info!("mouse-trace: captura reintentada con el botón derecho pulsado");
            self.set_mouse_captured(true);
        }
    }

    /// Red de seguridad: si la captura sigue activa pero la ventana ya no tiene
    /// foco (evento `Focused(false)` perdido), se libera para que el cursor no
    /// quede recortado u oculto. Devuelve `true` si liberó algo.
    fn watchdog_capture(&mut self) -> bool {
        if !self.input.mouse_captured || self.desc.debug_force_capture {
            return false;
        }
        let real_focus = self
            .window
            .as_ref()
            .map(|window| window.has_focus())
            .unwrap_or(self.focused);
        if real_focus {
            return false;
        }
        gn_log::warn!("captura liberada: la ventana no tiene foco");
        self.release_all();
        true
    }

    fn release_all(&mut self) {
        let had_held = release_all_state(
            &mut self.input,
            &mut self.capture,
            &mut self.held,
            &mut self.redraw,
            Instant::now(),
        );
        if had_held {
            gn_log::info!("redraw: accion sostenida liberada (release_all)");
        }
        self.cursor_pos = None;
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
        if self.desc.maximized {
            window.set_maximized(true);
        }
        if self.desc.fullscreen {
            window.set_fullscreen(Some(winit::window::Fullscreen::Borderless(None)));
        }
        self.update_device_listening(event_loop);
        self.app.on_start(&window);
        gn_log::info!(
            "redraw: modo={:?} grace={}ms",
            self.desc.redraw,
            self.desc.redraw_grace_ms
        );
        self.host_start = Some(Instant::now());
        // Eventos de teclado simulados de t≈0, ANTES de la captura forzada.
        self.process_due_fake_keys();
        if self.desc.debug_force_capture {
            // Mismas transiciones que el click real.
            self.input.mouse_captured = true;
            self.held_transition(true);
        }
        self.exit_at = self.desc.debug_exit_after_ms.map(|ms| {
            self.host_start.unwrap_or(Instant::now()) + std::time::Duration::from_millis(ms)
        });
        self.last_frame = Some(Instant::now());
        self.redraw.request(RedrawReason::Startup, 1);
        window.request_redraw();
        self.window = Some(window);
    }

    #[allow(clippy::collapsible_if)]
    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: winit::window::WindowId,
        event: WindowEvent,
    ) {
        // Primera acción: nombre del evento, antes de cualquier filtro.
        self.trace_window_event(&event);
        if self.window.is_none() {
            return;
        }

        match &event {
            WindowEvent::CloseRequested => {
                self.exit(event_loop);
            }
            WindowEvent::KeyboardInput {
                event: key,
                is_synthetic,
                ..
            } => {
                match key_event_from_winit(key.physical_key, key.state, key.repeat, *is_synthetic) {
                    Some(event) => self.handle_key(event),
                    None => {
                        if self.desc.debug_key_trace {
                            let rel = self.host_start.map_or(0, |s| s.elapsed().as_millis());
                            gn_log::info!(
                                "key-trace: +{}ms physical_key no reconocida {:?} state={:?} repeat={} synthetic={}",
                                rel,
                                key.physical_key,
                                key.state,
                                key.repeat,
                                is_synthetic
                            );
                        }
                    }
                }
                if key.state == ElementState::Pressed
                    && matches!(
                        key.logical_key,
                        winit::keyboard::Key::Named(winit::keyboard::NamedKey::Escape)
                    )
                {
                    match escape_action(self.input.mouse_captured, self.desc.escape_quits) {
                        // Esc suelta el ratón antes de cerrar.
                        EscapeAction::ReleaseMouse => self.set_mouse_captured(false),
                        EscapeAction::Quit => self.exit(event_loop),
                        // El runtime de juegos deja que Esc llegue a la app.
                        EscapeAction::Pass => {}
                    }
                }
                if let Some(window) = self.window.as_ref() {
                    self.app.on_event(&event, window);
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                self.handle_mouse_button(*button, *state);
                if let Some(window) = self.window.as_ref() {
                    self.app.on_event(&event, window);
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let (x, y) = match delta {
                    winit::event::MouseScrollDelta::LineDelta(x, y) => (*x, *y),
                    winit::event::MouseScrollDelta::PixelDelta(p) => (p.x as f32, p.y as f32),
                };
                self.input.wheel += y;
                let _ = x;
            }
            WindowEvent::Focused(focused) => {
                self.focused = *focused;
                let changed = self.capture.focus(*focused);
                if *focused {
                    self.redraw.request(RedrawReason::FocusRegained, 1);
                    gn_log::info!("foco: ganado");
                    self.focus_gained_at = Some(Instant::now());
                } else {
                    gn_log::info!("foco: perdido");
                    self.focus_gained_at = None;
                    self.release_all();
                    self.update_device_listening(event_loop);
                }
                if *focused && changed {
                    self.set_mouse_captured(self.capture.is_captured());
                }
                if *focused {
                    // Un click que fue a otra ventana pudo dejar el botón
                    // derecho pulsado: al volver el foco se reintenta.
                    self.last_capture_attempt = None;
                    self.retry_capture(Instant::now());
                    self.update_device_listening(event_loop);
                }
                if let Some(window) = self.window.as_ref() {
                    self.app.on_event(&event, window);
                }
            }
            WindowEvent::Occluded(true) => {
                self.minimized = true;
                self.release_all();
                self.update_device_listening(event_loop);
                self.app.on_occlusion(true);
            }
            WindowEvent::Occluded(false) => {
                self.minimized = false;
                self.update_device_listening(event_loop);
                self.redraw.request(RedrawReason::OsRepaint, 1);
                self.app.on_occlusion(false);
            }
            WindowEvent::Resized(size) => {
                if size.width == 0 || size.height == 0 {
                    self.minimized = true;
                    self.release_all();
                } else {
                    self.minimized = false;
                    self.app.on_resize(size.width, size.height);
                }
                self.redraw.request(RedrawReason::Resize, 1);
                if let Some(window) = self.window.as_ref() {
                    window.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => {
                if let Some(window) = self.window.as_ref() {
                    if let Some(at) = self.focus_gained_at.take() {
                        gn_log::info!(
                            "primer frame tras recuperar foco: {:.1} ms",
                            at.elapsed().as_secs_f32() * 1000.0
                        );
                    }
                    self.app.on_render(window);
                    self.last_render = Some(Instant::now());
                    if self.app.should_exit() {
                        gn_log::info!("redraw: contadores {:?}", self.redraw.counts());
                        self.exit(event_loop);
                    }
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.input.cursor_pos = (position.x as i32, position.y as i32);
                if let Some(window) = self.window.as_ref() {
                    self.app.on_event(&event, window);
                }
            }
            _ => {
                if self.desc.debug_key_trace {
                    match &event {
                        WindowEvent::CursorEntered { .. } => {
                            gn_log::info!("mouse-trace: CursorEntered")
                        }
                        WindowEvent::CursorLeft { .. } => gn_log::info!("mouse-trace: CursorLeft"),
                        _ => {}
                    }
                }
                if let Some(window) = self.window.as_ref() {
                    self.app.on_event(&event, window);
                }
            }
        }
    }

    fn device_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _device_id: winit::event::DeviceId,
        event: DeviceEvent,
    ) {
        // Botón crudo del dispositivo: distingue "Windows lo recibió pero no
        // lo entregó a la ventana" de "nunca llegó" (solo con el flag).
        if self.desc.debug_key_trace
            && let DeviceEvent::Button { button, state } = &event
        {
            gn_log::info!(
                "mouse-trace: +{}ms DeviceEvent::Button button={} state={:?} foco={}",
                self.rel_ms(),
                button,
                state,
                self.focused
            );
        }
        // El botón físico llega aunque la ventana no tenga foco: es la pista
        // para reintentar la captura al recuperarlo (D71).
        #[cfg(target_os = "windows")]
        if let DeviceEvent::Button { button, state } = &event
            && *button == RAW_RIGHT_BUTTON
        {
            self.note_raw_right_button(*state == ElementState::Pressed);
            if !self.focused {
                self.update_device_listening(event_loop);
            }
        }
        if let DeviceEvent::MouseMotion { delta } = event {
            let wants = self.focused && self.app.wants_mouse_capture();
            let accum = accumulates_mouse_motion(self.input.mouse_captured, wants);
            if accum {
                self.input.mouse_delta.0 += delta.0 as f32;
                self.input.mouse_delta.1 += delta.1 as f32;
            } else {
                // Se mueve el ratón y el botón derecho puede seguir apretado
                // (p. ej. el click se perdió en otra ventana): reintenta.
                self.retry_capture(Instant::now());
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.process_due_fake_keys();
        self.watchdog_capture();
        let now = Instant::now();
        let dt = self
            .last_frame
            .replace(now)
            .map(|last| now.duration_since(last).as_secs_f32())
            .unwrap_or(0.0)
            .min(0.1);
        let dt = if self.was_resting {
            camera_dt(dt, true)
        } else {
            dt
        };
        match &self.window {
            Some(window) => self.app.on_update_with_window(dt, &self.input, window),
            None => self.app.on_update(dt, &self.input),
        }
        if self.app.should_exit() {
            self.exit(event_loop);
            return;
        }
        // Consumimos deltas de ratón/rueda una vez por frame.
        self.input.take_delta();
        self.input.take_wheel();
        // Ajusta el ritmo de render según la política de foco (D50). El Host
        // decide cuándo redibujar (el App ya no pide redraw por su cuenta).
        if let Some((reason, frames)) = self.app.redraw_request() {
            if reason == gn_core::redraw::RedrawReason::Input {
                self.redraw.request_input(frames, now);
            } else {
                self.redraw.request(reason, frames);
            }
        }
        if self.minimized {
            self.redraw.observe(false, now);
            event_loop.set_control_flow(ControlFlow::Wait);
            return;
        }
        let elapsed_ms = now
            .duration_since(self.host_start.unwrap_or(now))
            .as_millis() as u64;
        if self.script.as_mut().is_some_and(|s| s.due(elapsed_ms)) {
            self.redraw.request_input(1, now);
        }
        let policy = self.current_policy();
        let last = self.last_render.unwrap_or(now);
        let active = self.redraw.pending() > 0
            || self.redraw.grace_active(now)
            || self.redraw.next_wakeup_at(now).is_some()
            || self.held.is_held();
        let wake = plan_from_host_state(
            self.desc.force_always || self.redraw.mode() == RedrawMode::Continuous,
            &self.redraw,
            self.script.as_ref(),
            self.host_start.unwrap_or(now),
            next_render_deadline(policy, last, now),
            self.exit_at,
            now,
            &self.held,
        );
        let mut rendered = false;
        let script_at = self.script.and_then(|s| s.next_tick_ms()).map(|ms| {
            self.host_start.unwrap_or(Instant::now()) + std::time::Duration::from_millis(ms)
        });
        let active = active || script_at.is_some();
        #[allow(clippy::single_match)]
        match next_render_deadline(policy, last, now) {
            Some(deadline) => {
                let deadline =
                    earliest_wakeup(&[Some(deadline), script_at, self.exit_at]).unwrap_or(deadline);
                if now >= deadline && active && self.redraw.should_render_with(now, &self.held) {
                    self.last_render = Some(now);
                    rendered = true;
                    if let Some(window) = self.window.as_ref() {
                        window.request_redraw();
                    }
                }
            }
            None => {}
        }
        if self.desc.debug_redraw_trace && self.last_wake != Some(wake) {
            let rel = self
                .host_start
                .map_or(0, |s| now.duration_since(s).as_millis());
            gn_log::info!("wake: {:?} (+{}ms)", wake, rel);
            self.last_wake = Some(wake);
        }
        match wake {
            Wake::Poll => event_loop.set_control_flow(ControlFlow::Poll),
            Wake::Wait => event_loop.set_control_flow(ControlFlow::Wait),
            Wake::Until(at) => event_loop.set_control_flow(ControlFlow::WaitUntil(at)),
        }
        if rendered {
            if self.was_resting {
                gn_log::info!("redraw: activo ({:?})", self.redraw.last_reason());
            }
            self.redraw.observe(true, now);
        } else if self.redraw.observe(false, now) {
            gn_log::info!("redraw: reposo");
        }
        self.was_resting = self.redraw.is_resting();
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

#[cfg(test)]
mod tests {
    use super::{
        App, CAPTURE_RETRY_INTERVAL, CaptureState, EscapeAction, EventCounters, EventTrace,
        FocusPolicy, HeldAction, HeldActions, Host, InputState, KeyEvent, MOVEMENT_KEYS,
        MouseButton, MouseTrace, MoveAxes, RedrawReason, RedrawState, Window, WindowDesc,
        WindowEvent, accumulates_mouse_motion, escape_action, format_event_trace,
        format_mouse_trace, key_event_from_winit, movement_axes, next_render_deadline,
        release_all_state, window_event_name,
    };
    use std::collections::HashSet;
    use std::time::{Duration, Instant};
    use winit::{
        event::ElementState,
        keyboard::{KeyCode, NativeKeyCode, PhysicalKey},
    };

    #[test]
    fn winit_code_pressed_maps_to_key_event() {
        let event = key_event_from_winit(
            PhysicalKey::Code(KeyCode::KeyW),
            ElementState::Pressed,
            false,
            false,
        );
        assert_eq!(
            event,
            Some(KeyEvent {
                code: KeyCode::KeyW,
                pressed: true,
                repeat: false,
                synthetic: false,
            })
        );
        eprintln!("{event:?}");
    }

    #[test]
    fn winit_code_released_maps_to_key_event() {
        let event = key_event_from_winit(
            PhysicalKey::Code(KeyCode::KeyW),
            ElementState::Released,
            false,
            false,
        );
        assert_eq!(event.map(|e| e.pressed), Some(false));
        eprintln!("{event:?}");
    }

    #[test]
    fn winit_repeat_and_synthetic_are_copied() {
        let event = key_event_from_winit(
            PhysicalKey::Code(KeyCode::KeyA),
            ElementState::Pressed,
            true,
            true,
        )
        .expect("Code");
        assert!(event.repeat);
        assert!(event.synthetic);
        eprintln!("{event:?}");
    }

    #[test]
    fn winit_unidentified_is_none() {
        let event = key_event_from_winit(
            PhysicalKey::Unidentified(NativeKeyCode::Unidentified),
            ElementState::Pressed,
            false,
            false,
        );
        assert!(event.is_none());
        eprintln!("{event:?}");
    }

    struct DummyApp;
    impl App for DummyApp {
        fn on_start(&mut self, _window: &Window) {}
        fn on_event(&mut self, _event: &WindowEvent, _window: &Window) {}
        fn on_update(&mut self, _dt: f32, _input: &InputState) {}
        fn on_render(&mut self, _window: &Window) {}
        fn on_resize(&mut self, _width: u32, _height: u32) {}
        fn on_exit(&mut self) {}
    }

    #[test]
    fn event_name_has_no_large_data() {
        assert_eq!(
            window_event_name(&WindowEvent::Focused(true)),
            "Focused(true)"
        );
        assert_eq!(window_event_name(&WindowEvent::Occluded(true)), "Occluded");
        assert_eq!(
            window_event_name(&WindowEvent::CloseRequested),
            "CloseRequested"
        );
        assert_eq!(
            window_event_name(&WindowEvent::Destroyed),
            "Other(Destroyed)"
        );
        eprintln!("nombres ok");
    }

    #[test]
    fn event_trace_format_is_stable() {
        let line = format_event_trace(&EventTrace {
            rel_ms: 1234,
            name: "MouseInput",
            has_focus: true,
            host_focus: false,
            cursor_moves_previos: 7,
            redraws_previos: 3,
        });
        assert_eq!(
            line,
            "event-trace: +1234ms MouseInput has_focus=true host_focus=false cursor_moves_previos=7 redraws_previos=3"
        );
        eprintln!("{line}");
    }

    #[test]
    fn event_counters_reset_after_take() {
        let mut counters = EventCounters::default();
        assert!(counters.count(&WindowEvent::RedrawRequested));
        assert!(counters.count(&WindowEvent::RedrawRequested));
        assert!(!counters.count(&WindowEvent::CloseRequested));
        // CursorMoved no se puede construir (DeviceId opaco): se cuenta en el campo.
        counters.cursor_moves += 3;
        assert_eq!(counters.take(), (3, 2));
        assert_eq!(counters.take(), (0, 0));
        eprintln!("contadores ok");
    }

    #[test]
    fn mouse_trace_format_is_stable() {
        let line = format_mouse_trace(&MouseTrace {
            rel_ms: 1234,
            button: MouseButton::Right,
            state: ElementState::Pressed,
            focused: true,
            capture_before: false,
            capture_after: true,
            movement_keys: &[KeyCode::KeyW],
        });
        assert_eq!(
            line,
            "mouse-trace: +1234ms MouseInput button=Right state=Pressed foco=true captura_antes=false captura_despues=true teclas_movimiento=[KeyW]"
        );
        eprintln!("{line}");
    }

    #[test]
    fn mouse_motion_accumulates_when_the_app_requests_capture() {
        assert!(accumulates_mouse_motion(false, true));
        assert!(accumulates_mouse_motion(true, false));
        assert!(!accumulates_mouse_motion(false, false));
        assert!(accumulates_mouse_motion(true, true));
    }

    #[test]
    fn repeat_counter_collapses_and_resets() {
        let mut host = Host::new(WindowDesc::default(), DummyApp);
        for _ in 0..3 {
            host.handle_key(KeyEvent {
                code: KeyCode::KeyW,
                pressed: true,
                repeat: true,
                synthetic: false,
            });
        }
        assert_eq!(host.pending_repeats(KeyCode::KeyW), 3);
        // Modelo de nivel (D72): la repetición mantiene la tecla guardada.
        assert!(host.input.keys.contains(&KeyCode::KeyW));
        host.handle_key(key(KeyCode::KeyW, false));
        assert_eq!(host.pending_repeats(KeyCode::KeyW), 0);
        assert!(!host.input.keys.contains(&KeyCode::KeyW));
    }

    #[test]
    fn mouse_button_trace_shows_capture_transition() {
        let mut host = Host::new(WindowDesc::default(), DummyApp);
        host.handle_key(key(KeyCode::KeyW, true));
        host.capture.focus(true);
        let line = host.handle_mouse_button(MouseButton::Right, ElementState::Pressed);
        assert!(line.contains("captura_antes=false"), "{line}");
        assert!(line.contains("captura_despues=true"), "{line}");
        // Nivel (D72): W apretada antes ya está en teclas; la captura no la borra.
        assert!(line.contains("teclas_movimiento=[KeyW]"), "{line}");
        host.handle_key(key(KeyCode::KeyW, true));
        let line2 = host.handle_mouse_button(MouseButton::Left, ElementState::Pressed);
        assert!(line2.contains("teclas_movimiento=[KeyW]"), "{line2}");
        eprintln!("{line}");
        eprintln!("{line2}");
    }

    fn keys(codes: &[KeyCode]) -> HashSet<KeyCode> {
        codes.iter().copied().collect()
    }

    #[test]
    fn no_capture_returns_zero_axes_for_all_movement_keys() {
        let all = keys(&[
            KeyCode::KeyW,
            KeyCode::KeyA,
            KeyCode::KeyS,
            KeyCode::KeyD,
            KeyCode::Space,
            KeyCode::ControlLeft,
            KeyCode::KeyC,
            KeyCode::ShiftLeft,
        ]);
        assert_eq!(movement_axes(&all, false), MoveAxes::default());
    }

    #[test]
    fn captured_returns_raw_axes_per_key() {
        assert_eq!(movement_axes(&keys(&[KeyCode::KeyW]), true).forward, 1.0);
        assert_eq!(movement_axes(&keys(&[KeyCode::KeyS]), true).forward, -1.0);
        assert_eq!(movement_axes(&keys(&[KeyCode::KeyD]), true).right, 1.0);
        assert_eq!(movement_axes(&keys(&[KeyCode::KeyA]), true).right, -1.0);
        assert_eq!(movement_axes(&keys(&[KeyCode::Space]), true).up, 1.0);
        assert_eq!(movement_axes(&keys(&[KeyCode::ControlLeft]), true).up, -1.0);
        assert_eq!(movement_axes(&keys(&[KeyCode::KeyC]), true).up, -1.0);
        assert!(movement_axes(&keys(&[KeyCode::ShiftLeft]), true).boost);
    }

    /// (D73) Q baja y E sube; varias teclas de la misma dirección no se suman.
    #[test]
    fn qe_map_to_down_up_without_summing() {
        let up = |codes: &[KeyCode]| movement_axes(&keys(codes), true).up;
        assert_eq!(up(&[KeyCode::KeyE]), 1.0);
        assert_eq!(up(&[KeyCode::KeyQ]), -1.0);
        assert_eq!(up(&[KeyCode::KeyQ, KeyCode::KeyE]), 0.0, "se cancelan");
        assert_eq!(up(&[KeyCode::ControlLeft, KeyCode::KeyC]), -1.0);
        assert_eq!(
            up(&[KeyCode::ControlLeft, KeyCode::KeyC, KeyCode::KeyQ]),
            -1.0,
            "tres teclas de baja no suman"
        );
        assert_eq!(
            up(&[KeyCode::Space, KeyCode::KeyE]),
            1.0,
            "dos teclas de sube no suman"
        );
        assert_eq!(up(&[KeyCode::Space, KeyCode::ControlLeft]), 0.0);
    }

    /// (D73) Q y E son teclas de movimiento registradas.
    #[test]
    fn q_and_e_are_movement_keys() {
        assert!(MOVEMENT_KEYS.contains(&KeyCode::KeyQ));
        assert!(MOVEMENT_KEYS.contains(&KeyCode::KeyE));
    }

    /// (D73) Sin captura Q/E se guardan (D72) pero los ejes son cero.
    #[test]
    fn qe_without_capture_are_stored_but_axes_are_zero() {
        let mut input = InputState::default();
        input.process_key(key(KeyCode::KeyQ, true));
        input.process_key(key(KeyCode::KeyE, true));
        assert!(input.keys.contains(&KeyCode::KeyQ));
        assert!(input.keys.contains(&KeyCode::KeyE));
        assert_eq!(axes_of(&input), MoveAxes::default());
    }

    #[test]
    fn releasing_capture_stops_movement_on_next_evaluation() {
        let held = keys(&[KeyCode::KeyW]);
        assert_eq!(movement_axes(&held, true).forward, 1.0);
        assert_eq!(movement_axes(&held, false), MoveAxes::default());
    }

    #[test]
    fn focus_loss_clears_held_keys() {
        let mut input = InputState::default();
        input.keys.insert(KeyCode::KeyW);
        input.clear();
        assert!(input.keys.is_empty());
    }

    fn key(code: KeyCode, pressed: bool) -> KeyEvent {
        KeyEvent {
            code,
            pressed,
            repeat: false,
            synthetic: false,
        }
    }

    fn axes_of(input: &InputState) -> MoveAxes {
        movement_axes(&input.keys, input.mouse_captured)
    }

    /// W apretada antes de la captura: mueve de inmediato (modelo de nivel,
    /// D72). Es el test de regresión del bloqueo de D69/D70.
    #[test]
    fn held_key_moves_immediately_after_capture() {
        let mut input = InputState::default();
        input.process_key(key(KeyCode::KeyW, true));
        assert_eq!(axes_of(&input), MoveAxes::default(), "sin captura no mueve");
        input.mouse_captured = true;
        assert_eq!(
            axes_of(&input).forward,
            1.0,
            "la tecla mantenida cuenta al capturar"
        );
    }

    /// Las repeticiones de Windows mantienen la tecla; la suelta la quita.
    #[test]
    fn repeats_keep_key_down() {
        let mut input = InputState {
            mouse_captured: true,
            ..Default::default()
        };
        input.process_key(key(KeyCode::KeyW, true));
        for _ in 0..3 {
            input.process_key(repeat(KeyCode::KeyW));
            assert_eq!(axes_of(&input).forward, 1.0);
        }
        input.process_key(key(KeyCode::KeyW, false));
        assert_eq!(axes_of(&input), MoveAxes::default());
        input.process_key(key(KeyCode::KeyW, true));
        assert_eq!(axes_of(&input).forward, 1.0);
    }

    /// Una S press/release intercalada no altera el estado de W.
    #[test]
    fn other_key_between_release_and_press() {
        let mut input = InputState {
            mouse_captured: true,
            ..Default::default()
        };
        input.process_key(key(KeyCode::KeyW, true));
        input.process_key(key(KeyCode::KeyW, false));
        input.process_key(key(KeyCode::KeyS, true));
        input.process_key(key(KeyCode::KeyS, false));
        input.process_key(key(KeyCode::KeyW, true));
        assert_eq!(axes_of(&input).forward, 1.0);
    }

    fn repeat(code: KeyCode) -> KeyEvent {
        KeyEvent {
            code,
            pressed: true,
            repeat: true,
            synthetic: false,
        }
    }

    /// Una repetición sin Pressed inicial (p. ej. tras perder el foco) vuelve a
    /// registrar la tecla: el modelo es de nivel (D72).
    #[test]
    fn repeat_without_initial_press_registers_key() {
        let mut input = InputState::default();
        input.process_key(repeat(KeyCode::KeyW));
        assert!(input.keys.contains(&KeyCode::KeyW));
        input.mouse_captured = true;
        assert_eq!(axes_of(&input).forward, 1.0);
    }

    /// Terminar la captura no borra las teclas físicas; solo dejan de aplicarse
    /// porque `movement_axes` exige captura.
    #[test]
    fn ending_capture_keeps_keys_but_stops_axes() {
        let mut input = InputState {
            mouse_captured: true,
            ..Default::default()
        };
        input.process_key(key(KeyCode::KeyW, true));
        input.mouse_captured = false;
        assert!(input.keys.contains(&KeyCode::KeyW));
        assert_eq!(axes_of(&input), MoveAxes::default());
        input.mouse_captured = true;
        assert_eq!(axes_of(&input).forward, 1.0);
    }

    /// (d) W apretada y soltada ANTES de capturar: al capturar, forward 0.
    #[test]
    fn released_before_capture_stays_zero_after_capture() {
        let mut input = InputState::default();
        input.process_key(key(KeyCode::KeyW, true));
        input.process_key(key(KeyCode::KeyW, false));
        input.mouse_captured = true;
        assert_eq!(axes_of(&input), MoveAxes::default());
    }

    /// Integración por Host: W mantenida y click derecho → se mueve ya (D72).
    #[test]
    fn host_held_key_moves_after_capture() {
        let mut host = Host::new(WindowDesc::default(), DummyApp);
        host.capture.focus(true);
        host.handle_key(key(KeyCode::KeyW, true));
        assert_eq!(
            movement_axes(&host.input.keys, host.input.mouse_captured),
            MoveAxes::default()
        );
        let line = host.handle_mouse_button(MouseButton::Right, ElementState::Pressed);
        assert!(line.contains("captura_despues=true"), "{line}");
        assert_eq!(
            movement_axes(&host.input.keys, host.input.mouse_captured).forward,
            1.0,
            "la tecla mantenida mueve en cuanto hay captura"
        );
    }

    /// (D73) Por Host: E y Q con captura activa dan up +1 / -1.
    #[test]
    fn host_qe_with_capture_sets_up_axes() {
        let mut host = Host::new(WindowDesc::default(), DummyApp);
        host.capture.focus(true);
        host.handle_mouse_button(MouseButton::Right, ElementState::Pressed);
        assert!(host.input.mouse_captured);
        host.handle_key(key(KeyCode::KeyE, true));
        assert_eq!(
            movement_axes(&host.input.keys, host.input.mouse_captured).up,
            1.0
        );
        host.handle_key(key(KeyCode::KeyE, false));
        host.handle_key(key(KeyCode::KeyQ, true));
        assert_eq!(
            movement_axes(&host.input.keys, host.input.mouse_captured).up,
            -1.0
        );
    }

    /// (D73) Q/E apretadas ANTES de capturar mueven de inmediato al capturar.
    #[test]
    fn held_qe_moves_immediately_after_capture() {
        let mut host = Host::new(WindowDesc::default(), DummyApp);
        host.capture.focus(true);
        host.handle_key(key(KeyCode::KeyE, true));
        assert_eq!(
            movement_axes(&host.input.keys, host.input.mouse_captured),
            MoveAxes::default()
        );
        host.handle_mouse_button(MouseButton::Right, ElementState::Pressed);
        assert_eq!(
            movement_axes(&host.input.keys, host.input.mouse_captured).up,
            1.0
        );
    }

    /// Sin captura la tecla se guarda pero no se aplica (D57/D72).
    #[test]
    fn movement_key_without_capture_is_stored_but_not_applied() {
        let mut input = InputState::default();
        input.process_key(key(KeyCode::KeyW, true));
        assert!(input.keys.contains(&KeyCode::KeyW));
        assert_eq!(movement_axes(&input.keys, false), MoveAxes::default());
        input.mouse_captured = true;
        assert_eq!(movement_axes(&input.keys, true).forward, 1.0);
    }

    /// Un Pressed sintético se trata como cualquier pulsación (nivel).
    #[test]
    fn synthetic_press_registers_key() {
        let mut input = InputState::default();
        input.process_key(KeyEvent {
            code: KeyCode::KeyW,
            pressed: true,
            repeat: false,
            synthetic: true,
        });
        assert!(input.keys.contains(&KeyCode::KeyW));
    }

    /// Shift mantenido desde antes acelera en cuanto hay captura (D72).
    #[test]
    fn shift_before_capture_boosts_immediately() {
        let mut input = InputState::default();
        input.process_key(key(KeyCode::ShiftLeft, true));
        assert!(!axes_of(&input).boost);
        input.mouse_captured = true;
        assert!(axes_of(&input).boost);
    }

    /// Una tecla que no es de movimiento se guarda igual (atajos, D57).
    #[test]
    fn non_movement_key_is_still_stored() {
        let mut input = InputState::default();
        input.process_key(key(KeyCode::Digit1, true));
        assert!(input.keys.contains(&KeyCode::Digit1));
    }

    /// W previa, suelta dentro de la captura, nueva pulsación: mueve.
    #[test]
    fn release_inside_capture_then_press_moves() {
        let mut input = InputState {
            mouse_captured: true,
            ..Default::default()
        };
        input.process_key(repeat(KeyCode::KeyW));
        input.process_key(key(KeyCode::KeyW, false));
        input.process_key(key(KeyCode::KeyW, true));
        assert_eq!(axes_of(&input).forward, 1.0);
    }

    /// (f) W sigue apretada al soltar y volver a pulsar el click derecho:
    /// forward 1.0 de inmediato. Eventos inyectados por `Host`.
    #[test]
    fn host_recapture_with_w_still_held_moves_immediately() {
        let mut host = Host::new(WindowDesc::default(), DummyApp);
        host.focused = true;
        host.capture.focus(true);
        host.handle_key(key(KeyCode::KeyW, true));
        host.handle_mouse_button(MouseButton::Right, ElementState::Pressed);
        assert_eq!(
            movement_axes(&host.input.keys, host.input.mouse_captured).forward,
            1.0
        );
        host.handle_mouse_button(MouseButton::Right, ElementState::Released);
        assert!(!host.input.mouse_captured);
        assert!(host.input.keys.contains(&KeyCode::KeyW), "W sigue apretada");
        host.handle_mouse_button(MouseButton::Right, ElementState::Pressed);
        assert!(host.input.mouse_captured);
        assert_eq!(
            movement_axes(&host.input.keys, host.input.mouse_captured).forward,
            1.0,
            "nueva captura con W apretada cuenta de inmediato"
        );
    }

    /// (g) Foco perdido → foco ganado con el botón derecho aún apretado →
    /// Pressed sintético de W: forward 1.0. Eventos inyectados por `Host`.
    #[test]
    fn host_focus_regain_then_synthetic_w_press_moves() {
        let mut host = Host::new(WindowDesc::default(), DummyApp);
        host.focused = true;
        host.capture.focus(true);
        host.handle_key(key(KeyCode::KeyW, true));
        host.handle_mouse_button(MouseButton::Right, ElementState::Pressed);
        assert!(host.input.mouse_captured);
        // Foco perdido: mismo camino que el evento Focused(false) del Host.
        host.focused = false;
        host.capture.focus(false);
        host.release_all();
        assert!(host.input.keys.is_empty(), "foco perdido vacía teclas");
        assert!(!host.input.mouse_captured);
        // Foco ganado sin soltar el botón derecho: D71 reengancha la captura.
        host.focused = true;
        host.raw_right_down = true;
        host.capture.focus(true);
        host.last_capture_attempt = None;
        host.retry_capture(Instant::now());
        assert!(host.input.mouse_captured, "captura reenganchada");
        // Pressed sintético de W con captura activa: cuenta (D72).
        host.handle_key(KeyEvent {
            code: KeyCode::KeyW,
            pressed: true,
            repeat: false,
            synthetic: true,
        });
        assert_eq!(
            movement_axes(&host.input.keys, host.input.mouse_captured).forward,
            1.0
        );
    }

    /// Alt+Tab con el derecho apretado, suelta fuera de la ventana (aquí
    /// entregada por la pista cruda, como con la escucha global activa sin
    /// foco) y vuelta: no debe recapturar ni mover con WASD hasta volver a
    /// pulsar dentro. Antes del arreglo, la pista cruda quedaba a true.
    #[test]
    fn host_focus_regain_after_release_outside_does_not_recapture() {
        let mut host = Host::new(WindowDesc::default(), DummyApp);
        host.focused = true;
        host.capture.focus(true);
        host.handle_mouse_button(MouseButton::Right, ElementState::Pressed);
        assert!(host.input.mouse_captured);
        assert!(host.raw_right_down);
        // Foco perdido: mismo camino que el evento Focused(false) del Host.
        host.focused = false;
        host.capture.focus(false);
        host.release_all();
        assert!(!host.input.mouse_captured, "al perder foco se libera");
        assert!(!host.capture.is_captured());
        // La suelta ocurre fuera de la ventana y llega por el dispositivo.
        host.note_raw_right_button(false);
        // Foco recuperado: el reintento no debe recapturar.
        host.focused = true;
        host.capture.focus(true);
        host.last_capture_attempt = None;
        host.retry_capture(Instant::now());
        assert!(
            !host.input.mouse_captured,
            "sin botón pulsado no se recaptura al recuperar el foco"
        );
        host.handle_key(key(KeyCode::KeyW, true));
        assert_eq!(
            movement_axes(&host.input.keys, host.input.mouse_captured),
            MoveAxes::default(),
            "W no mueve hasta volver a pulsar el botón derecho"
        );
        // Una pulsación nueva dentro de la ventana sí captura y mueve.
        host.handle_mouse_button(MouseButton::Right, ElementState::Pressed);
        assert!(host.input.mouse_captured);
        assert_eq!(
            movement_axes(&host.input.keys, host.input.mouse_captured).forward,
            1.0
        );
        eprintln!(
            "tras recuperar foco y repulsar: capturado={} raw={} forward=1",
            host.input.mouse_captured, host.raw_right_down
        );
    }

    #[test]
    fn always_returns_now() {
        let t = Instant::now();
        assert_eq!(next_render_deadline(FocusPolicy::Always, t, t), Some(t));
    }

    #[test]
    fn throttle15_blocks_before_66ms_and_allows_after() {
        let last = Instant::now();
        // 10 ms después: aún no toca → deadline = last + 66.7 ms.
        let now = last + Duration::from_millis(10);
        let d = next_render_deadline(FocusPolicy::Throttle(15.0), last, now).unwrap();
        assert!(
            d > now,
            "no debe permitir render antes de 66 ms: deadline {d:?} vs now {now:?}"
        );
        // 70 ms después: ya toca → deadline = now.
        let now2 = last + Duration::from_millis(70);
        assert_eq!(
            next_render_deadline(FocusPolicy::Throttle(15.0), last, now2),
            Some(now2)
        );
    }

    #[test]
    fn pause_returns_none() {
        let t = Instant::now();
        assert_eq!(next_render_deadline(FocusPolicy::Pause, t, t), None);
    }

    #[test]
    fn long_delay_does_not_accumulate() {
        // Tras un retraso largo, un único deadline = now (no se acumulan atrasados).
        let last = Instant::now();
        let now = last + Duration::from_secs(10);
        assert_eq!(
            next_render_deadline(FocusPolicy::Throttle(15.0), last, now),
            Some(now)
        );
    }

    #[test]
    fn throttle_vs_always_5s_simulation() {
        // Simula el bucle 5 s (Always modela 1 ms/frame; Throttle usa el deadline).
        let count = |policy: FocusPolicy| -> u32 {
            let base = Instant::now();
            let mut now = base;
            let mut last = base;
            let mut n = 0u32;
            loop {
                if now.duration_since(base).as_secs_f32() >= 5.0 {
                    break;
                }
                match policy {
                    FocusPolicy::Always => {
                        now += Duration::from_millis(1);
                        last = now;
                        n += 1;
                    }
                    FocusPolicy::Pause => break,
                    FocusPolicy::Throttle(_) => {
                        now = next_render_deadline(policy, last, now).unwrap();
                        if now.duration_since(base).as_secs_f32() >= 5.0 {
                            break;
                        }
                        last = now;
                        n += 1;
                    }
                }
            }
            n
        };
        let always = count(FocusPolicy::Always);
        let throttle = count(FocusPolicy::Throttle(15.0));
        eprintln!("SIM 5s: Always={always} frames, Throttle(15)={throttle} frames");
        assert!(
            (70..=80).contains(&throttle),
            "Throttle(15) ~75 frames: {throttle}"
        );
        assert!(
            always > throttle * 3,
            "Always >> Throttle: {always} vs {throttle}"
        );
    }

    #[test]
    fn focus_regain_deadline_is_now() {
        // Tras un periodo sin foco, el primer deadline con foco (Always) es "ahora".
        let now = Instant::now();
        let last = now - Duration::from_secs(5);
        assert_eq!(
            next_render_deadline(FocusPolicy::Always, last, now),
            Some(now)
        );
    }

    #[test]
    fn focus_simulation_5s_unfocused_3s_focused() {
        // Simula 5 s sin foco (Throttle 15) y 3 s con foco (Always); cuenta renders
        // por ventana de 250 ms.
        let base = Instant::now();
        let mut now = base;
        let mut last = base;
        let mut unfocused = 0u32;
        while now.duration_since(base).as_secs_f32() < 5.0 {
            now = next_render_deadline(FocusPolicy::Throttle(15.0), last, now).unwrap();
            if now.duration_since(base).as_secs_f32() >= 5.0 {
                break;
            }
            last = now;
            unfocused += 1;
        }
        // Con foco: Always, un render por iteración (modela 16.7 ms).
        let focus_start = now;
        let mut focused = 0u32;
        let mut per_250 = Vec::new();
        let mut window_count = 0u32;
        while now.duration_since(focus_start).as_secs_f32() < 3.0 {
            now += Duration::from_millis(16);
            focused += 1;
            window_count += 1;
            if window_count == 15 {
                per_250.push(focused);
                focused = 0;
                window_count = 0;
            }
        }
        eprintln!(
            "SIM foco: 5 s sin foco (Throttle15) = {unfocused} renders; 3 s con foco = {} renders; por 250 ms = {per_250:?}",
            per_250.iter().sum::<u32>() + focused
        );
        assert!(
            unfocused <= 80,
            "Throttle15 ~75 renders en 5 s: {unfocused}"
        );
    }

    #[test]
    fn left_button_only_does_not_capture() {
        // Solo el botón izquierdo no tiene efecto en la máquina de captura.
        let mut state = CaptureState::default();
        state.focus(true);
        assert!(!state.is_captured());
    }

    #[test]
    fn right_button_captures() {
        let mut state = CaptureState::default();
        state.focus(true);
        assert!(state.right_button(true));
        assert!(state.is_captured());
    }

    #[test]
    fn releasing_right_button_releases() {
        let mut state = CaptureState::default();
        state.focus(true);
        state.right_button(true);
        assert!(state.right_button(false));
        assert!(!state.is_captured());
    }

    #[test]
    fn losing_focus_with_right_pressed_releases() {
        let mut state = CaptureState::default();
        state.focus(true);
        state.right_button(true);
        assert!(state.is_captured());
        assert!(state.focus(false));
        assert!(!state.is_captured());
        // Tras recuperar el foco no se recaptura sin volver a pulsar el botón.
        state.focus(true);
        assert!(!state.is_captured());
    }

    #[test]
    fn right_pressed_without_focus_does_not_capture() {
        let mut state = CaptureState::default();
        // Botón derecho pulsado sin foco (p. ej. antes de enfocar la ventana).
        assert!(!state.right_button(true));
        assert!(!state.is_captured());
    }

    /// Esc suelta el ratón capturado siempre; cierra solo si la app lo pide
    /// (el runtime de juegos no: allí Esc es una tecla más).
    #[test]
    fn escape_releases_mouse_and_only_quits_when_allowed() {
        assert_eq!(escape_action(true, true), EscapeAction::ReleaseMouse);
        assert_eq!(escape_action(true, false), EscapeAction::ReleaseMouse);
        assert_eq!(escape_action(false, true), EscapeAction::Quit);
        assert_eq!(escape_action(false, false), EscapeAction::Pass);
    }

    #[test]
    fn clear_empties_keys_and_deltas() {
        // Al perder el foco/minimizar se vacía todo el estado de teclas.
        let mut input = super::InputState::default();
        input.keys.insert(winit::keyboard::KeyCode::KeyW);
        input.keys.insert(winit::keyboard::KeyCode::Space);
        input.mouse_delta = (12.0, -34.0);
        input.wheel = 3.0;
        input.clear();
        assert!(input.keys.is_empty(), "las teclas deben vaciarse");
        assert_eq!(input.mouse_delta, (0.0, 0.0));
        assert_eq!(input.wheel, 0.0);
    }

    /// Estado de partida de las tres vías de liberación (D67).
    fn release_fixture() -> (InputState, CaptureState, HeldActions, RedrawState) {
        let mut input = InputState {
            mouse_captured: true,
            ..Default::default()
        };
        input.keys.insert(KeyCode::KeyW);
        let mut capture = CaptureState::default();
        capture.focus(true);
        capture.right_button(true);
        let mut held = HeldActions::new();
        held.acquire(HeldAction::CameraNav);
        (
            input,
            capture,
            held,
            RedrawState::new(super::RedrawMode::OnDemand),
        )
    }

    /// Camino: WindowEvent::CloseRequested (lib.rs:420) -> Host::exit ->
    /// release_all (lib.rs).
    #[test]
    fn close_requested_releases_all() {
        let (mut input, mut capture, mut held, mut redraw) = release_fixture();
        let released = release_all_state(
            &mut input,
            &mut capture,
            &mut held,
            &mut redraw,
            Instant::now(),
        );
        assert!(released);
        assert!(!held.is_held());
        assert!(!capture.is_captured());
        assert!(!input.mouse_captured);
    }

    /// Camino: Host::exit (lib.rs) -> release_all, también al pulsar Esc o al
    /// terminar por should_exit.
    #[test]
    fn host_exit_releases_all() {
        let (mut input, mut capture, mut held, mut redraw) = release_fixture();
        let _ = release_all_state(
            &mut input,
            &mut capture,
            &mut held,
            &mut redraw,
            Instant::now(),
        );
        // exit() es idempotente por el flag `exiting`: la segunda limpieza no
        // vuelve a registrar acciones.
        let again = release_all_state(
            &mut input,
            &mut capture,
            &mut held,
            &mut redraw,
            Instant::now(),
        );
        assert!(!again);
        assert!(!held.is_held());
    }

    /// Camino: `capture_failed` (fallo de `set_cursor_grab` en
    /// `set_mouse_captured`). Ya NO hace `release_all`: suelta el cursor y la
    /// acción sostenida, pero conserva el botón derecho para reintentar.
    #[test]
    fn capture_failed_keeps_button_for_retry() {
        let mut host = Host::new(WindowDesc::default(), DummyApp);
        host.focused = true;
        host.capture.focus(true);
        host.capture.right_button(true);
        host.raw_right_down = true;
        host.held.acquire(HeldAction::CameraNav);
        host.capture_failed("simulado".into(), false);
        assert!(host.capture.right_pressed(), "el botón sigue pulsado");
        assert!(!host.held.is_held(), "la acción sostenida se suelta");
        assert!(!host.input.mouse_captured);
        assert_eq!(host.redraw.counts().get(&RedrawReason::Input), Some(&1));
        // El reintento posterior captura (sin ventana real no hay grab que falle).
        host.retry_capture(Instant::now() + CAPTURE_RETRY_INTERVAL);
        assert!(host.input.mouse_captured);
        assert!(host.held.is_held());
    }

    #[test]
    fn right_press_without_focus_captures_when_focus_arrives() {
        let mut state = CaptureState::default();
        assert!(!state.right_button(true));
        assert!(state.right_pressed(), "el botón se recuerda");
        assert!(!state.is_captured());
        assert!(state.focus(true));
        assert!(state.is_captured());
    }

    /// El click derecho que se perdió en otra ventana deja el botón pulsado
    /// (evento crudo): al recuperar el foco se captura sin volver a pulsarlo.
    #[test]
    fn held_right_button_captures_on_focus_regain() {
        let mut host = Host::new(WindowDesc::default(), DummyApp);
        host.raw_right_down = true;
        host.focused = false;
        host.capture.focus(false);
        host.retry_capture(Instant::now());
        assert!(!host.input.mouse_captured, "sin foco no se captura");
        assert!(
            host.last_capture_attempt.is_none(),
            "sin foco no se intenta"
        );
        // Vuelve el foco sin soltar el botón derecho.
        host.focused = true;
        host.capture.focus(true);
        host.retry_capture(Instant::now());
        assert!(host.input.mouse_captured, "se captura al recuperar el foco");
        assert!(host.capture.right_pressed());
    }

    #[test]
    fn retry_capture_is_rate_limited() {
        let mut host = Host::new(WindowDesc::default(), DummyApp);
        host.raw_right_down = true;
        host.focused = true;
        host.capture.focus(true);
        let now = Instant::now();
        host.last_capture_attempt = Some(now);
        host.retry_capture(now + Duration::from_millis(50));
        assert!(
            !host.input.mouse_captured,
            "dentro del intervalo no se intenta"
        );
        host.retry_capture(now + CAPTURE_RETRY_INTERVAL);
        assert!(host.input.mouse_captured);
    }

    /// Si el `Focused(false)` se perdió, el watchdog libera la captura para que
    /// el cursor no quede recortado u oculto.
    #[test]
    fn watchdog_releases_capture_without_focus() {
        let mut host = Host::new(WindowDesc::default(), DummyApp);
        host.input.mouse_captured = true;
        host.focused = false;
        assert!(host.watchdog_capture());
        assert!(!host.input.mouse_captured);
        // Con foco no toca nada.
        host.input.mouse_captured = true;
        host.focused = true;
        assert!(!host.watchdog_capture());
        assert!(host.input.mouse_captured);
    }
}
