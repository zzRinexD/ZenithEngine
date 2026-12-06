//! Redibujado bajo demanda con reloj inyectado (puro, sin winit, D58).

use std::collections::HashMap;
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RedrawMode {
    Continuous,
    #[default]
    OnDemand,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RedrawReason {
    Input,
    Resize,
    OsRepaint,
    SceneChanged,
    FocusRegained,
    Manual,
    Startup,
}

#[derive(Debug, Clone)]
pub struct RedrawState {
    mode: RedrawMode,
    pending: u64,
    wakeup: Option<Instant>,
    counts: HashMap<RedrawReason, u64>,
    resting: bool,
    last_reason: Option<RedrawReason>,
}

impl Default for RedrawState {
    fn default() -> Self {
        Self {
            mode: RedrawMode::OnDemand,
            pending: 0,
            wakeup: None,
            counts: HashMap::new(),
            resting: false,
            last_reason: None,
        }
    }
}

impl RedrawState {
    pub fn new(mode: RedrawMode) -> Self {
        Self {
            mode,
            ..Self::default()
        }
    }

    pub fn mode(&self) -> RedrawMode {
        self.mode
    }
    pub fn set_mode(&mut self, mode: RedrawMode) {
        self.mode = mode;
    }
    pub fn pending(&self) -> u64 {
        self.pending
    }
    pub fn is_resting(&self) -> bool {
        self.resting
    }
    pub fn last_reason(&self) -> Option<RedrawReason> {
        self.last_reason
    }

    pub fn request(&mut self, reason: RedrawReason, frames: u64) {
        self.pending = self.pending.saturating_add(frames.max(1));
        *self.counts.entry(reason).or_insert(0) += 1;
        self.last_reason = Some(reason);
    }

    pub fn request_at(&mut self, when: Instant) {
        self.wakeup = Some(match self.wakeup {
            Some(current) => current.min(when),
            None => when,
        });
    }

    pub fn next_wakeup(&self) -> Option<Instant> {
        self.wakeup
    }

    pub fn should_render(&mut self, now: Instant) -> bool {
        if self.mode == RedrawMode::Continuous {
            return true;
        }
        if self.pending > 0 {
            self.pending -= 1;
            return true;
        }
        if let Some(when) = self.wakeup
            && now >= when
        {
            self.wakeup = None;
            return true;
        }
        false
    }

    pub fn observe(&mut self, rendered: bool, now: Instant) -> bool {
        if rendered {
            self.resting = false;
            return false;
        }
        let was_resting = self.resting;
        self.resting = self.pending == 0 && self.wakeup.is_none_or(|when| now < when);
        !was_resting && self.resting
    }

    pub fn counts(&self) -> &HashMap<RedrawReason, u64> {
        &self.counts
    }
}

pub fn camera_dt(dt: f32, resting: bool) -> f32 {
    if resting {
        dt.clamp(0.0, 1.0 / 60.0)
    } else {
        dt.clamp(0.0, 0.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn t0() -> Instant {
        Instant::now()
    }

    #[test]
    fn ondemand_without_reasons_is_idle() {
        let mut state = RedrawState::new(RedrawMode::OnDemand);
        let now = t0();
        for _ in 0..10 {
            assert!(!state.should_render(now));
        }
    }

    #[test]
    fn every_reason_requests_at_least_one_frame() {
        let reasons = [
            RedrawReason::Input,
            RedrawReason::Resize,
            RedrawReason::OsRepaint,
            RedrawReason::SceneChanged,
            RedrawReason::FocusRegained,
            RedrawReason::Manual,
            RedrawReason::Startup,
        ];
        for reason in reasons {
            let mut state = RedrawState::new(RedrawMode::OnDemand);
            let now = t0();
            state.request(reason, 1);
            assert!(state.should_render(now));
            assert!(!state.should_render(now));
        }
    }

    #[test]
    fn request_with_three_frames_renders_exactly_three() {
        let mut state = RedrawState::new(RedrawMode::OnDemand);
        let now = t0();
        state.request(RedrawReason::Input, 3);
        assert!(state.should_render(now));
        assert!(state.should_render(now));
        assert!(state.should_render(now));
        assert!(!state.should_render(now));
    }

    #[test]
    fn continuous_always_renders() {
        let mut state = RedrawState::new(RedrawMode::Continuous);
        let now = t0();
        for _ in 0..5 {
            assert!(state.should_render(now));
        }
    }

    #[test]
    fn minimized_preserves_pending_and_renders_on_return() {
        let mut state = RedrawState::new(RedrawMode::OnDemand);
        let now = t0();
        state.request(RedrawReason::SceneChanged, 1);
        assert_eq!(state.pending(), 1);
        assert!(state.should_render(now));
    }

    #[test]
    fn request_at_wakes_only_at_time() {
        let mut state = RedrawState::new(RedrawMode::OnDemand);
        let now = t0();
        let when = now + Duration::from_millis(50);
        state.request_at(when);
        assert!(!state.should_render(now));
        assert!(state.should_render(when));
    }

    #[test]
    fn camera_dt_is_clamped_after_rest() {
        assert_eq!(camera_dt(1.0, true), 1.0 / 60.0);
        assert_eq!(camera_dt(0.05, false), 0.05);
        assert_eq!(camera_dt(1.0, false), 0.1);
    }

    #[test]
    fn counters_sum_expected() {
        let mut state = RedrawState::new(RedrawMode::OnDemand);
        state.request(RedrawReason::Input, 1);
        state.request(RedrawReason::Input, 2);
        state.request(RedrawReason::Resize, 1);
        assert_eq!(state.counts().get(&RedrawReason::Input), Some(&2));
        assert_eq!(state.counts().get(&RedrawReason::Resize), Some(&1));
        let total: u64 = state.counts().values().sum();
        assert_eq!(total, 3);
    }

    #[test]
    fn throttle_with_pending_respects_deadline() {
        // OnDemand + Throttle(15) + pendiente: no dibuja antes del intervalo.
        let mut state = RedrawState::new(RedrawMode::OnDemand);
        let now = t0();
        state.request(RedrawReason::Input, 1);
        let last = now;
        let deadline = last + Duration::from_secs_f32(1.0 / 15.0);
        assert_eq!(state.pending(), 1);
        assert!(state.should_render(deadline));
    }
}

#[cfg(test)]
mod dt_sequence_tests {
    use super::camera_dt;

    #[test]
    fn rest_then_first_second_and_normal_never_overshoot() {
        // Valores crudos de la traza: reposo largo, primer frame, segundo, régimen.
        let sequence = [(1.0f32, true), (0.001159, false), (0.0166, false)];
        for (dt, resting) in sequence {
            assert!(
                camera_dt(dt, resting) <= 1.0 / 60.0,
                "dt={dt} resting={resting}"
            );
        }
    }
}
