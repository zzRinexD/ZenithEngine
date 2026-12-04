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

        // Movimiento en el plano XZ + vertical.
        let forward = Vec3::new(self.yaw.sin(), 0.0, -self.yaw.cos());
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
}
