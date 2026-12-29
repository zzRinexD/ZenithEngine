//! Navegación de la cámara del Viewport (D80): solo con el botón derecho
//! apretado sobre el viewport, igual que `gn-app` (click derecho + WASD).
//! Reutiliza las funciones puras de `gn-platform` (`InputState` de nivel,
//! D72, y `movement_axes`, D57/D73) y `gn-core::Camera::update`; la rueda
//! no se aplica en esta etapa. Todo testeable sin ventana ni egui: quien
//! llama traduce los eventos de su framework a [`NavEvent`].

use gn_core::{Camera, CameraInput};
use gn_platform::{InputState, KeyEvent, movement_axes};

/// Evento de navegación de un frame, ya traducido por la capa de ventana.
#[derive(Debug, Clone, Default)]
pub struct NavEvent {
    /// Teclas pulsadas/soltadas en este frame (modelo de nivel, D72).
    pub keys: Vec<KeyEvent>,
    /// Botón derecho apretado AHORA (en cualquier parte de la ventana).
    pub right_down: bool,
    /// El botón derecho se pulsó en ESTE frame (flanco): tras perder el
    /// foco rearma la captura aunque la suelta anterior no llegara.
    pub right_pressed: bool,
    /// El puntero está sobre el rect del viewport en este frame.
    pub pointer_over_viewport: bool,
    /// Desplazamiento del puntero desde el frame anterior, en puntos.
    pub pointer_delta: (f32, f32),
}

/// Estado de navegación sostenida entre frames.
pub struct ViewportNav {
    input: InputState,
    captured: bool,
    awaiting_press: bool,
    /// Velocidad base de navegación (m/s), editable desde el popover.
    pub camera_speed: f32,
}

impl Default for ViewportNav {
    fn default() -> Self {
        Self {
            input: InputState::default(),
            captured: false,
            awaiting_press: false,
            camera_speed: 8.0,
        }
    }
}

impl ViewportNav {
    pub fn new() -> Self {
        Self::default()
    }

    /// `true` mientras el botón derecho está apretado y el puntero entró en
    /// el viewport: la cámara acepta giro y teclas (equivalente editor a la
    /// acción sostenida `HeldAction::CameraNav` de `gn-app`, D67/D80).
    pub fn is_captured(&self) -> bool {
        self.captured
    }

    /// Suelta la captura y olvida las teclas sostenidas: al perder el
    /// foco de la ventana (Alt+Tab, clic en otra app) el botón derecho o
    /// las teclas pueden soltarse fuera y sus eventos de suelta nunca
    /// llegarían. Hasta que el botón derecho se vuelva a ver suelto no
    /// se recaptura (evita engancharse al volver con el estado viejo).
    pub fn release_all(&mut self) {
        self.captured = false;
        self.awaiting_press = true;
        self.input.clear();
    }

    /// Aplica el evento a la cámara. Devuelve `true` si la cámara pudo
    /// moverse (capturada y con teclas o delta): el llamador debe marcar el
    /// viewport como sucio y pedir repintado.
    pub fn apply(&mut self, camera: &mut Camera, event: &NavEvent, dt: f32) -> bool {
        for key in &event.keys {
            self.input.process_key(*key);
        }
        if event.right_pressed {
            self.awaiting_press = false;
        }
        if event.right_down && event.pointer_over_viewport && !self.awaiting_press {
            self.captured = true;
        }
        if !event.right_down {
            self.captured = false;
            self.awaiting_press = false;
        }

        let axes = movement_axes(&self.input.keys, self.captured);
        // Sincroniza la velocidad base editable con la cámara.
        camera.speed = self.camera_speed.clamp(0.1, 10000.0);
        let delta = if self.captured {
            event.pointer_delta
        } else {
            (0.0, 0.0)
        };
        let moving = self.captured && (axes != Default::default() || delta != (0.0, 0.0));

        camera.update(
            CameraInput {
                forward: axes.forward > 0.0,
                back: axes.forward < 0.0,
                left: axes.right < 0.0,
                right: axes.right > 0.0,
                up: axes.up > 0.0,
                down: axes.up < 0.0,
                boost: axes.boost,
                mouse_delta: delta,
                wheel: 0.0,
            },
            dt,
        );
        moving
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gn_math::Vec3;
    use winit::keyboard::KeyCode;

    fn key(code: KeyCode, pressed: bool) -> KeyEvent {
        KeyEvent {
            code,
            pressed,
            repeat: false,
            synthetic: false,
        }
    }

    fn event(right_down: bool, over: bool) -> NavEvent {
        NavEvent {
            right_down,
            pointer_over_viewport: over,
            ..Default::default()
        }
    }

    #[test]
    fn sin_boton_derecho_no_mueve_ni_gira() {
        let mut nav = ViewportNav::new();
        let mut camera = Camera::new(Vec3::ZERO, 0.0, 0.0);
        let mut ev = event(false, true);
        ev.keys.push(key(KeyCode::KeyW, true));
        ev.pointer_delta = (50.0, -50.0);
        assert!(!nav.apply(&mut camera, &ev, 0.1));
        assert!(!nav.is_captured());
        assert_eq!(camera.position, Vec3::ZERO);
        assert_eq!(camera.yaw, 0.0);
        assert_eq!(camera.pitch, 0.0);
    }

    #[test]
    fn con_derecho_sobre_el_viewport_w_avanza_y_el_raton_gira() {
        let mut nav = ViewportNav::new();
        let mut camera = Camera::new(Vec3::ZERO, 0.0, 0.0);
        let mut ev = event(true, true);
        ev.keys.push(key(KeyCode::KeyW, true));
        assert!(nav.apply(&mut camera, &ev, 0.1));
        assert!(
            camera.position.z < 0.0,
            "W con yaw 0 debe ir a -Z: {:?}",
            camera.position
        );

        let mut ev = event(true, true);
        ev.pointer_delta = (100.0, 0.0);
        assert!(nav.apply(&mut camera, &ev, 0.016));
        assert!(camera.yaw > 0.0, "delta a la derecha gira a la derecha");
    }

    #[test]
    fn el_derecho_fuera_del_viewport_no_captura_hasta_entrar() {
        let mut nav = ViewportNav::new();
        let mut camera = Camera::new(Vec3::ZERO, 0.0, 0.0);
        let mut ev = event(true, false);
        ev.keys.push(key(KeyCode::KeyW, true));
        assert!(!nav.apply(&mut camera, &ev, 0.1));
        assert!(!nav.is_captured());
        assert_eq!(camera.position, Vec3::ZERO);

        // Sigue apretado y entra: captura sin volver a pulsar (nivel, D72).
        let ev = event(true, true);
        assert!(nav.apply(&mut camera, &ev, 0.1));
        assert!(nav.is_captured());
        assert!(camera.position.z < 0.0);
    }

    #[test]
    fn soltar_el_derecho_apaga_la_captura_y_el_giro() {
        let mut nav = ViewportNav::new();
        let mut camera = Camera::new(Vec3::ZERO, 0.0, 0.0);
        // Sin teclas ni delta la captura se establece pero nada se mueve.
        assert!(!nav.apply(&mut camera, &event(true, true), 0.016));
        assert!(nav.is_captured());

        let mut ev = event(false, true);
        ev.pointer_delta = (100.0, 0.0);
        assert!(!nav.apply(&mut camera, &ev, 0.016));
        assert!(!nav.is_captured());
        assert_eq!(camera.yaw, 0.0);
    }

    #[test]
    fn soltar_la_tecla_detiene_el_movimiento() {
        let mut nav = ViewportNav::new();
        let mut camera = Camera::new(Vec3::ZERO, 0.0, 0.0);
        let mut ev = event(true, true);
        ev.keys.push(key(KeyCode::KeyW, true));
        assert!(nav.apply(&mut camera, &ev, 0.1));
        let after_press = camera.position;

        let mut ev = event(true, true);
        ev.keys.push(key(KeyCode::KeyW, false));
        assert!(!nav.apply(&mut camera, &ev, 0.1));
        assert_eq!(camera.position, after_press);
    }

    #[test]
    fn release_all_suelta_la_captura_y_exige_ver_el_boton_suelto() {
        let mut nav = ViewportNav::new();
        let mut camera = Camera::new(Vec3::ZERO, 0.0, 0.0);
        let mut ev = event(true, true);
        ev.keys.push(key(KeyCode::KeyW, true));
        nav.apply(&mut camera, &ev, 0.016);
        assert!(nav.is_captured());

        // Alt+Tab: se suelta todo y se olvidan las teclas sostenidas.
        nav.release_all();
        assert!(!nav.is_captured());
        // El botón derecho aún se ve apretado (su suelta ocurrió fuera):
        // no se recaptura.
        nav.apply(&mut camera, &event(true, true), 0.016);
        assert!(!nav.is_captured(), "no recaptura sin ver el botón suelto");
        // Una nueva pulsación (flanco) rearma aunque la suelta no llegara.
        let mut ev = event(true, true);
        ev.right_pressed = true;
        nav.apply(&mut camera, &ev, 0.016);
        assert!(nav.is_captured(), "una pulsación nueva rearma la captura");
        // Y sin pulsación nueva, ver la suelta también rearma.
        nav.release_all();
        nav.apply(&mut camera, &event(true, true), 0.016);
        assert!(!nav.is_captured());
        nav.apply(&mut camera, &event(false, true), 0.016);
        nav.apply(&mut camera, &event(true, true), 0.016);
        assert!(nav.is_captured());
    }
}
