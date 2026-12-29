//! Núcleo del motor: tiempo y cámara libre (sin ECS).

use std::time::Instant;

use gn_math::Mat4;

pub mod camera;
pub use camera::{Camera, CameraInput};

pub mod fps;
pub use fps::FpsCounter;

pub mod redraw;
pub use redraw::{RedrawMode, RedrawReason, RedrawState};

pub mod compressed_texture;
pub mod store;
pub use store::{Cache, Handle, Store, StoreStats, can_destroy};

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
/// Convención ÚNICA del motor (D47): NDC Y-up (directx) + viewport positivo +
/// front_face COUNTER_CLOCKWISE. Deja el gizmo Y arriba y la textura "F" en su
/// orientación real (v crece hacia abajo, D37). `--no-helpers` no la cambia.
pub fn reverse_z_perspective(fov_y: f32, aspect: f32, near: f32) -> Mat4 {
    gn_math::camera::rh::proj::directx::perspective_infinite_reverse(fov_y, aspect, near)
}
