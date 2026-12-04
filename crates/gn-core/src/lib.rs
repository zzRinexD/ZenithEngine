//! Núcleo del motor: tiempo. Sin ECS (decisión D04).

use std::time::Instant;

/// Reloj de la aplicación. Acumula tiempo real y expone el delta por frame.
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

    /// Avanza el reloj y devuelve el delta en segundos (acotado para evitar
    /// saltos grandes al volver de segundo plano).
    pub fn tick(&mut self) -> f32 {
        let now = Instant::now();
        let dt = now.duration_since(self.last).as_secs_f32().min(0.1);
        self.last = now;
        self.elapsed += dt;
        dt
    }

    /// Tiempo total transcurrido en segundos.
    pub fn elapsed(&self) -> f32 {
        self.elapsed
    }

    /// Tiempo desde el inicio del reloj (para el ángulo determinista).
    pub fn since_start(&self) -> f32 {
        self.start.elapsed().as_secs_f32()
    }
}

impl Default for Time {
    fn default() -> Self {
        Self::new()
    }
}
