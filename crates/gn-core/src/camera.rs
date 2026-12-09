//! Cámara libre pura: posición, yaw, pitch (sin roll).
//!
//! Convención: yaw 0 mira hacia -Z; ratón a la derecha gira a la derecha
/// (yaw aumenta); ratón arriba mira arriba (pitch aumenta). Pitch limitado a
/// ±89°. Todo escalado por delta time y testeable sin ventana ni GPU.
use gn_math::{Mat4, Vec3};

const LOOK_SENSITIVITY: f32 = 0.0025;
const PITCH_LIMIT: f32 = 89.0_f32.to_radians();
const MIN_SPEED: f32 = 0.5;
const MAX_SPEED: f32 = 50.0;
const BOOST: f32 = 3.0;

/// Entrada de cámara independiente de la plataforma (para tests).
#[derive(Default, Clone, Copy, Debug)]
pub struct CameraInput {
    pub forward: bool,
    pub back: bool,
    pub left: bool,
    pub right: bool,
    pub up: bool,
    pub down: bool,
    pub boost: bool,
    pub mouse_delta: (f32, f32),
    pub wheel: f32,
}

#[derive(Debug, Clone)]
pub struct Camera {
    pub position: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub speed: f32,
}

impl Camera {
    pub fn new(position: Vec3, yaw: f32, pitch: f32) -> Self {
        Self {
            position,
            yaw,
            pitch: pitch.clamp(-PITCH_LIMIT, PITCH_LIMIT),
            speed: 5.0,
        }
    }

    /// Dirección de mirada (unitaria).
    pub fn forward(&self) -> Vec3 {
        Vec3::new(
            self.yaw.sin() * self.pitch.cos(),
            self.pitch.sin(),
            -self.yaw.cos() * self.pitch.cos(),
        )
    }

    /// Matriz de vista RH.
    pub fn view(&self) -> Mat4 {
        gn_math::camera::rh::view::look_at_mat4(
            self.position,
            self.position + self.forward(),
            Vec3::Y,
        )
    }

    /// Actualiza la cámara con la entrada y el delta (acotado a 0.1 s).
    pub fn update(&mut self, input: CameraInput, dt: f32) {
        let dt = dt.min(0.1);

        // Mirada.
        self.yaw += input.mouse_delta.0 * LOOK_SENSITIVITY;
        self.pitch -= input.mouse_delta.1 * LOOK_SENSITIVITY;
        self.pitch = self.pitch.clamp(-PITCH_LIMIT, PITCH_LIMIT);

        // Velocidad con rueda.
        if input.wheel != 0.0 {
            self.speed = (self.speed * (1.0 + input.wheel * 0.1)).clamp(MIN_SPEED, MAX_SPEED);
        }
        let speed = self.speed * if input.boost { BOOST } else { 1.0 };

        // Movimiento: W/S por la mirada (incluye pitch), A/D lateral horizontal
        // y arriba/abajo en el eje Y del mundo (D73).
        let forward = self.forward();
        let right = Vec3::new(self.yaw.cos(), 0.0, self.yaw.sin());
        let mut movement = Vec3::ZERO;
        if input.forward {
            movement += forward;
        }
        if input.back {
            movement -= forward;
        }
        if input.right {
            movement += right;
        }
        if input.left {
            movement -= right;
        }
        if input.up {
            movement.y += 1.0;
        }
        if input.down {
            movement.y -= 1.0;
        }
        if movement.length_squared() > 0.0 {
            self.position += movement.normalize() * speed * dt;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yaw_zero_looks_down_minus_z() {
        let camera = Camera::new(Vec3::ZERO, 0.0, 0.0);
        assert!((camera.forward() - Vec3::new(0.0, 0.0, -1.0)).length() < 1e-5);
    }

    #[test]
    fn pitch_is_clamped() {
        let mut camera = Camera::new(Vec3::ZERO, 0.0, 0.0);
        camera.update(
            CameraInput {
                mouse_delta: (0.0, -100000.0),
                ..Default::default()
            },
            0.016,
        );
        assert!(camera.pitch <= PITCH_LIMIT);
        camera.update(
            CameraInput {
                mouse_delta: (0.0, 100000.0),
                ..Default::default()
            },
            0.016,
        );
        assert!(camera.pitch >= -PITCH_LIMIT);
    }

    #[test]
    fn one_step_equals_two_half_steps() {
        let input = CameraInput {
            forward: true,
            ..Default::default()
        };
        let mut a = Camera::new(Vec3::ZERO, 0.0, 0.0);
        a.update(input, 0.1);
        let mut b = Camera::new(Vec3::ZERO, 0.0, 0.0);
        b.update(input, 0.05);
        b.update(input, 0.05);
        assert!((a.position - b.position).length() < 1e-5);
    }

    #[test]
    fn delta_is_clamped() {
        let input = CameraInput {
            forward: true,
            ..Default::default()
        };
        let mut a = Camera::new(Vec3::ZERO, 0.0, 0.0);
        a.update(input, 10.0);
        let mut b = Camera::new(Vec3::ZERO, 0.0, 0.0);
        b.update(input, 0.1);
        assert!((a.position - b.position).length() < 1e-5);
    }

    #[test]
    fn empty_input_does_not_move() {
        let mut camera = Camera::new(Vec3::new(1.0, 2.0, 3.0), 0.0, 0.0);
        camera.update(CameraInput::default(), 0.016);
        assert_eq!(camera.position, Vec3::new(1.0, 2.0, 3.0));
    }

    #[test]
    fn mouse_right_turns_right_and_up_looks_up() {
        let mut camera = Camera::new(Vec3::ZERO, 0.0, 0.0);
        camera.update(
            CameraInput {
                mouse_delta: (10.0, -10.0),
                ..Default::default()
            },
            0.016,
        );
        assert!(camera.yaw > 0.0);
        assert!(camera.pitch > 0.0);
        assert!(camera.forward().x > 0.0);
        assert!(camera.forward().y > 0.0);
    }

    #[test]
    fn up_key_increases_y_and_down_key_decreases_y() {
        // Espacio (up) sube; Ctrl/C (down) baja.
        let mut up = Camera::new(Vec3::new(0.0, 2.0, 0.0), 0.0, 0.0);
        up.update(
            CameraInput {
                up: true,
                ..Default::default()
            },
            0.1,
        );
        assert!(
            up.position.y > 2.0,
            "Espacio debe subir: y={}",
            up.position.y
        );

        let mut down = Camera::new(Vec3::new(0.0, 2.0, 0.0), 0.0, 0.0);
        down.update(
            CameraInput {
                down: true,
                ..Default::default()
            },
            0.1,
        );
        assert!(
            down.position.y < 2.0,
            "Ctrl/C debe bajar: y={}",
            down.position.y
        );
    }

    #[test]
    fn mouse_delta_is_ignored_when_not_captured() {
        // La cámara pura siempre aplica el delta; la plataforma solo lo acumula
        // cuando está capturada. Aquí verificamos que sin delta no hay giro.
        let mut camera = Camera::new(Vec3::ZERO, 0.0, 0.0);
        camera.update(CameraInput::default(), 0.016);
        assert_eq!(camera.yaw, 0.0);
        assert_eq!(camera.pitch, 0.0);
    }

    /// Desplazamiento de un paso con la entrada dada, desde el origen.
    fn step(yaw: f32, pitch: f32, input: CameraInput) -> Vec3 {
        let mut camera = Camera::new(Vec3::ZERO, yaw, pitch);
        camera.update(input, 0.1);
        camera.position
    }

    fn forward() -> CameraInput {
        CameraInput {
            forward: true,
            ..Default::default()
        }
    }

    /// (D73) W sigue la mirada: con pitch negativo baja, con positivo sube, y
    /// la longitud es la misma que a pitch 0 (vector unidad).
    #[test]
    fn forward_follows_the_look_direction_with_unit_speed() {
        let flat = step(0.0, 0.0, forward());
        let down = step(0.0, -45f32.to_radians(), forward());
        let up = step(0.0, 45f32.to_radians(), forward());
        assert!(flat.y.abs() < 1e-6, "a pitch 0 no hay Y: {flat:?}");
        assert!(down.y < 0.0 && down.z < 0.0, "mirando abajo: {down:?}");
        assert!(up.y > 0.0 && up.z < 0.0, "mirando arriba: {up:?}");
        assert!(
            (down.length() - flat.length()).abs() < 1e-5,
            "abajo {} vs plano {}",
            down.length(),
            flat.length()
        );
        assert!(
            (up.length() - flat.length()).abs() < 1e-5,
            "arriba {} vs plano {}",
            up.length(),
            flat.length()
        );
    }

    /// (D73) Con pitch -45°, A/D siguen siendo laterales horizontales (Y = 0).
    #[test]
    fn strafe_stays_horizontal_at_any_pitch() {
        let pitch = -45f32.to_radians();
        let right = step(
            0.0,
            pitch,
            CameraInput {
                right: true,
                ..Default::default()
            },
        );
        let left = step(
            0.0,
            pitch,
            CameraInput {
                left: true,
                ..Default::default()
            },
        );
        assert!(right.y.abs() < 1e-6 && right.x > 0.0, "{right:?}");
        assert!(left.y.abs() < 1e-6 && left.x < 0.0, "{left:?}");
    }

    /// (D73) S es el opuesto exacto de W.
    #[test]
    fn back_is_exact_opposite_of_forward() {
        let yaw = 0.7;
        let pitch = -0.4;
        let f = step(
            yaw,
            pitch,
            CameraInput {
                forward: true,
                ..Default::default()
            },
        );
        let b = step(
            yaw,
            pitch,
            CameraInput {
                back: true,
                ..Default::default()
            },
        );
        assert!((f + b).length() < 1e-5, "W {f:?} + S {b:?}");
    }

    /// (D73) Subir/bajar es siempre +Y/-Y del mundo, sin componente XZ.
    #[test]
    fn up_and_down_are_world_y_only() {
        let start = Vec3::new(1.0, 2.0, 3.0);
        let mut camera = Camera::new(start, 0.5, -0.6);
        camera.update(
            CameraInput {
                up: true,
                ..Default::default()
            },
            0.1,
        );
        assert_eq!((camera.position.x, camera.position.z), (start.x, start.z));
        assert!(camera.position.y > start.y);
        let mut camera = Camera::new(start, 0.5, -0.6);
        camera.update(
            CameraInput {
                down: true,
                ..Default::default()
            },
            0.1,
        );
        assert_eq!((camera.position.x, camera.position.z), (start.x, start.z));
        assert!(camera.position.y < start.y);
        // Subir y bajar a la vez se cancelan.
        let mut camera = Camera::new(start, 0.5, -0.6);
        camera.update(
            CameraInput {
                up: true,
                down: true,
                ..Default::default()
            },
            0.1,
        );
        assert_eq!(camera.position, start);
    }

    /// (D73) A pitch 0 el paso de W es idéntico al horizontal anterior:
    /// dirección (sin yaw, 0, -cos yaw), la misma que usaba la cámara antes.
    #[test]
    fn forward_at_zero_pitch_matches_previous_horizontal_step() {
        let yaw = 0.9_f32;
        let dt = 0.1;
        let speed = Camera::new(Vec3::ZERO, yaw, 0.0).speed;
        let expected = Vec3::new(yaw.sin(), 0.0, -yaw.cos()) * speed * dt;
        let actual = step(yaw, 0.0, forward());
        assert!(
            (actual - expected).length() < 1e-5,
            "actual {actual:?} vs esperado {expected:?}"
        );
    }

    /// (D73) La velocidad es la misma con W solo que con W+Espacio: el vector
    /// se normaliza (comportamiento que se mantiene).
    #[test]
    fn diagonal_speed_matches_single_axis() {
        let w = step(0.0, 0.0, forward()).length();
        let w_space = step(
            0.0,
            0.0,
            CameraInput {
                forward: true,
                up: true,
                ..Default::default()
            },
        )
        .length();
        assert!((w - w_space).abs() < 1e-5, "W {w} vs W+Espacio {w_space}");
    }
}
