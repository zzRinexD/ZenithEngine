//! Contador de FPS puro con reloj inyectado (fuente única de verdad, 3c).
//!
//! Cuenta renders en una ventana de tiempo y expone el FPS medio de esa ventana.
//! El mismo contador alimenta la consola y el título de la ventana.

use std::time::{Duration, Instant};

/// Contador de FPS por ventana deslizante simple (una ventana a la vez).
#[derive(Debug, Clone)]
pub struct FpsCounter {
    window: Duration,
    frames: u32,
    last: Option<Instant>,
    fps: f32,
}

impl FpsCounter {
    pub fn new(window: Duration) -> Self {
        Self {
            window,
            frames: 0,
            last: None,
            fps: 0.0,
        }
    }

    /// Registra un render en `now`. Devuelve `Some(fps)` cuando la ventana se
    /// completa (y la reinicia), o `None` en caso contrario.
    pub fn tick(&mut self, now: Instant) -> Option<f32> {
        let last = match self.last {
            Some(last) => last,
            None => {
                self.last = Some(now);
                return None;
            }
        };
        self.frames += 1;
        let elapsed = now.duration_since(last);
        if elapsed >= self.window {
            self.fps = self.frames as f32 / elapsed.as_secs_f32();
            self.frames = 0;
            self.last = Some(now);
            Some(self.fps)
        } else {
            None
        }
    }

    /// Último FPS calculado (0.0 si aún no hay ventana completa).
    pub fn fps(&self) -> f32 {
        self.fps
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sixty_renders_in_one_second_is_60() {
        let mut c = FpsCounter::new(Duration::from_secs(1));
        let t0 = Instant::now();
        // 60 renders en 1 s (paso de 1/60 s).
        let mut result = None;
        for i in 0..=60 {
            result = c.tick(t0 + Duration::from_secs_f32(i as f32 / 60.0));
        }
        assert_eq!(result, Some(60.0));
    }

    #[test]
    fn throttle_15_is_15() {
        let mut c = FpsCounter::new(Duration::from_secs(1));
        let t0 = Instant::now();
        // 15 renders en 1 s (paso de 1/15 s).
        let mut result = None;
        for i in 0..=15 {
            result = c.tick(t0 + Duration::from_secs_f32(i as f32 / 15.0));
        }
        assert_eq!(result, Some(15.0));
    }

    #[test]
    fn no_window_yet_returns_none() {
        let mut c = FpsCounter::new(Duration::from_secs(1));
        let t0 = Instant::now();
        assert_eq!(c.tick(t0), None);
        assert_eq!(c.tick(t0 + Duration::from_millis(500)), None);
    }
}
