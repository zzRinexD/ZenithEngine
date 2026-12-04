//! Núcleo del motor: tiempo y cámara libre (sin ECS).

use std::time::Instant;

use gn_math::Mat4;

pub mod camera;
pub use camera::{Camera, CameraInput};

/// Reloj de la aplicación.
#[derive(Debug)]
pub struct Time {
    start: Instant,
    last: Instant,
    elapsed: f32,
}

impl Time {
    pub fn new() -> Self {
        let now = Instant::now();
        Self {
            start: now,
            last: now,
            elapsed: 0.0,
        }
    }

    /// Avanza el reloj y devuelve el delta (máx. 0.1 s).
    pub fn tick(&mut self) -> f32 {
        let now = Instant::now();
        let dt = now.duration_since(self.last).as_secs_f32().min(0.1);
        self.last = now;
        self.elapsed += dt;
        dt
    }

    pub fn elapsed(&self) -> f32 {
        self.elapsed
    }

    pub fn since_start(&self) -> f32 {
        self.start.elapsed().as_secs_f32()
    }
}

impl Default for Time {
    fn default() -> Self {
        Self::new()
    }
}

/// Matriz de proyección reverse-Z RH para Vulkan (near→1, far→0), Y-UP.
/// Usamos la variante Y-up de glam para que +Y sea arriba y el viewport
/// positivo no invierta la imagen (causa raíz de B1/B3).
pub fn reverse_z_perspective(fov_y: f32, aspect: f32, near: f32) -> Mat4 {
    gn_math::camera::rh::proj::directx::perspective_infinite_reverse(fov_y, aspect, near)
}
