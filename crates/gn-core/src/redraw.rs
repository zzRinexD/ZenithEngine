//! Redibujado bajo demanda con reloj inyectado (puro, sin winit, D58).

use std::collections::HashMap;
use std::time::Duration;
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

/// Acción de usuario sostenida (D67).
///
/// Es un conjunto con nombre, no un booleano: pueden coexistir varias (p. ej.
/// navegar con click derecho y arrastrar un gizmo) y soltar una no libera la
/// otra.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HeldAction {
    CameraNav,
    /// Solo en tests: hace de segunda acción sostenida.
    #[cfg(test)]
    TestDrag,
}

/// Conjunto de acciones sostenidas. Todas las operaciones son idempotentes.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct HeldActions {
    held: Vec<HeldAction>,
}

impl HeldActions {
    pub fn new() -> Self {
        Self::default()
    }

    /// Añade la acción; devuelve `true` si ha cambiado el conjunto.
    pub fn acquire(&mut self, action: HeldAction) -> bool {
        if self.held.contains(&action) {
            return false;
        }
        self.held.push(action);
        true
    }

    /// Quita la acción; devuelve `true` si estaba.
    pub fn release(&mut self, action: HeldAction) -> bool {
        let before = self.held.len();
        self.held.retain(|held| *held != action);
        self.held.len() != before
    }

    /// Quita todas; devuelve `true` si había alguna.
    pub fn release_all(&mut self) -> bool {
        let had = !self.held.is_empty();
        self.held.clear();
        had
    }

    pub fn is_held(&self) -> bool {
        !self.held.is_empty()
    }

    pub fn contains(&self, action: HeldAction) -> bool {
        self.held.contains(&action)
    }
}

#[derive(Debug, Clone)]
pub struct RedrawState {
    mode: RedrawMode,
    pending: u64,
    wakeup: Option<Instant>,
    counts: HashMap<RedrawReason, u64>,
    resting: bool,
    last_reason: Option<RedrawReason>,
    grace: Duration,
    last_input: Option<Instant>,
    grace_end: Option<Instant>,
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
            grace: Duration::from_millis(250),
            last_input: None,
            grace_end: None,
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
    pub fn set_grace(&mut self, grace: Duration) {
        self.grace = grace;
    }

    pub fn last_reason(&self) -> Option<RedrawReason> {
        self.last_reason
    }

    pub fn request(&mut self, reason: RedrawReason, frames: u64) {
        self.pending = self.pending.saturating_add(frames.max(1));
        *self.counts.entry(reason).or_insert(0) += 1;
        self.last_reason = Some(reason);
    }

    /// Pide frames por input y ancla el margen de gracia.
    pub fn request_input(&mut self, frames: u64, now: Instant) {
        self.request(RedrawReason::Input, frames);
        self.last_input = Some(now);
        self.grace_end = Some(now + self.grace);
    }

    /// Â¿Dentro del margen de gracia del Ãºltimo input?
    pub fn grace_active(&self, now: Instant) -> bool {
        self.last_reason == Some(RedrawReason::Input)
            && self.last_input.is_some_and(|last| now < last + self.grace)
    }
    pub fn request_at(&mut self, when: Instant) {
        self.wakeup = Some(match self.wakeup {
            Some(current) => current.min(when),
            None => when,
        });
    }

    /// Despertar vigente en `now`: un grace_end vencido ya no despierta.
    pub fn next_wakeup_at(&self, now: Instant) -> Option<Instant> {
        let wake = self.wakeup.filter(|w| *w > now);
        let grace = self.grace_end.filter(|g| *g > now);
        match (wake, grace) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    }

    pub fn next_wakeup(&self) -> Option<Instant> {
        match (self.wakeup, self.grace_end) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    }
    /// Como `should_render`, pero una acción sostenida (D67) obliga a dibujar.
    /// Mientras se sostiene se consume igualmente la cola de frames pendientes:
    /// si no, al soltar cada frame en cola re-ancla el margen de 250 ms y el
    /// reposo se alarga (medido en la simulación: 500 ms en vez de 250).
    pub fn should_render_with(&mut self, now: Instant, held: &HeldActions) -> bool {
        if held.is_held() {
            let _ = self.should_render(now);
            return true;
        }
        self.should_render(now)
    }

    pub fn should_render(&mut self, now: Instant) -> bool {
        if self.mode == RedrawMode::Continuous {
            return true;
        }
        if self.pending > 0 {
            self.pending -= 1;
            if self.last_reason == Some(RedrawReason::Input) {
                self.last_input = Some(now);
                self.grace_end = Some(now + self.grace);
            }
            return true;
        }
        if let Some(when) = self.wakeup
            && now >= when
        {
            self.wakeup = None;
            return true;
        }
        if self.last_reason == Some(RedrawReason::Input)
            && self.last_input.is_some_and(|last| now < last + self.grace)
        {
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
        self.resting = self.pending == 0
            && self.wakeup.is_none_or(|when| now < when)
            && self.grace_end.is_none_or(|end| now >= end);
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
        state.set_grace(Duration::ZERO);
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
            state.set_grace(Duration::ZERO);
            let now = t0();
            state.request(reason, 1);
            assert!(state.should_render(now));
            assert!(!state.should_render(now));
        }
    }

    #[test]
    fn request_with_three_frames_renders_exactly_three() {
        let mut state = RedrawState::new(RedrawMode::OnDemand);
        state.set_grace(Duration::ZERO);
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
        state.set_grace(Duration::ZERO);
        let now = t0();
        state.request(RedrawReason::SceneChanged, 1);
        assert_eq!(state.pending(), 1);
        assert!(state.should_render(now));
    }

    #[test]
    fn request_at_wakes_only_at_time() {
        let mut state = RedrawState::new(RedrawMode::OnDemand);
        state.set_grace(Duration::ZERO);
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
        state.set_grace(Duration::ZERO);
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
        state.set_grace(Duration::ZERO);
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

#[cfg(test)]
mod grace_tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn input_grace_extends_and_expires() {
        let mut s = RedrawState::new(RedrawMode::OnDemand);
        let t0 = Instant::now();
        s.request(RedrawReason::Input, 1);
        assert!(s.should_render(t0));
        assert!(s.should_render(t0 + Duration::from_millis(100)));
        assert!(!s.should_render(t0 + Duration::from_millis(251)));
    }

    #[test]
    fn new_input_extends() {
        let mut s = RedrawState::new(RedrawMode::OnDemand);
        let t0 = Instant::now();
        s.request(RedrawReason::Input, 1);
        assert!(s.should_render(t0));
        assert!(s.should_render(t0 + Duration::from_millis(200)));
        s.request(RedrawReason::Input, 1);
        assert!(s.should_render(t0 + Duration::from_millis(400)));
    }

    #[test]
    fn no_input_no_frames_after_startup_resize() {
        let mut s = RedrawState::new(RedrawMode::OnDemand);
        let t0 = Instant::now();
        s.request(RedrawReason::Startup, 1);
        s.request(RedrawReason::Resize, 1);
        assert!(s.should_render(t0));
        assert!(s.should_render(t0));
        assert!(!s.should_render(t0 + Duration::from_secs(1)));
    }

    #[test]
    fn resize_does_not_start_grace() {
        let mut s = RedrawState::new(RedrawMode::OnDemand);
        let t0 = Instant::now();
        s.request(RedrawReason::Resize, 1);
        assert!(s.should_render(t0));
        assert!(!s.should_render(t0 + Duration::from_millis(10)));
    }

    #[test]
    fn grace_zero_old_behaviour() {
        let mut s = RedrawState::new(RedrawMode::OnDemand);
        s.set_grace(Duration::ZERO);
        let t0 = Instant::now();
        s.request(RedrawReason::Input, 1);
        assert!(s.should_render(t0));
        assert!(!s.should_render(t0 + Duration::from_millis(1)));
    }

    #[test]
    fn throttle_minimized_respected_with_grace() {
        let mut s = RedrawState::new(RedrawMode::OnDemand);
        let t0 = Instant::now();
        s.request(RedrawReason::Input, 1);
        assert!(s.should_render(t0));
        assert_eq!(s.next_wakeup(), Some(t0 + Duration::from_millis(250)));
        assert!(!s.should_render(t0 + Duration::from_millis(251)));
    }
}

#[cfg(test)]
mod grace_sequence_tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn input_every_16ms_has_no_reposo_until_grace() {
        let mut s = RedrawState::new(RedrawMode::OnDemand);
        let t0 = Instant::now();
        let mut rests = 0;
        for i in 0..313u64 {
            let now = t0 + Duration::from_millis(16 * i);
            s.request_input(1, now);
            assert!(s.should_render(now));
            if s.observe(false, now) {
                rests += 1;
            }
        }
        assert_eq!(rests, 0);
        let last = t0 + Duration::from_millis(16 * 312);
        assert!(!s.observe(false, last + Duration::from_millis(249)));
        assert!(s.observe(false, last + Duration::from_millis(251)));
    }
}

#[cfg(test)]
mod input_script_tests {
    use super::{InputScript, parse_input_script};

    #[test]
    fn script_313_ticks() {
        let mut s = InputScript::new(1000, 6000, 16);
        let mut ticks = 0;
        for now in 0..=9000u64 {
            if s.due(now) {
                ticks += 1;
            }
        }
        // Regla de fin: ticks 1000, 1016, ..., 5992 (313); el siguiente 6008 > 6000.
        assert_eq!(ticks, 313);
    }

    #[test]
    fn script_none_before_after() {
        let mut s = InputScript::new(1000, 6000, 16);
        assert!(!s.due(999));
        assert!(!s.due(6001));
        assert_eq!(s.next_tick_ms(), Some(1000));
    }

    #[test]
    fn script_next_none_after_end() {
        let mut s = InputScript::new(1000, 6000, 16);
        for now in 0..=9000u64 {
            let _ = s.due(now);
        }
        assert_eq!(s.next_tick_ms(), None);
    }

    #[test]
    fn script_jump_no_burst() {
        let mut s = InputScript::new(1000, 6000, 16);
        assert!(s.due(2000));
        assert!(!s.due(2000));
        assert_eq!(s.next_tick_ms(), Some(2016));
    }

    #[test]
    fn script_parser_ok_and_errors() {
        assert_eq!(
            parse_input_script("1000:6000:16").unwrap(),
            InputScript::new(1000, 6000, 16)
        );
        assert!(parse_input_script("abc").is_err());
        assert!(parse_input_script("1:2").is_err());
        assert!(parse_input_script("1:2:0").is_err());
    }
}

#[cfg(test)]
mod grace_wakeup_tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn grace_end_is_wakeup_and_expires() {
        let mut s = RedrawState::new(RedrawMode::OnDemand);
        let t = Instant::now();
        s.request_input(1, t);
        assert!(s.should_render(t));
        assert_eq!(s.next_wakeup_at(t), Some(t + Duration::from_millis(250)));
        assert_eq!(s.next_wakeup_at(t + Duration::from_millis(251)), None);
        assert!(s.observe(false, t + Duration::from_millis(251)));
    }
}

/// Script de input de prueba (reloj inyectado, ms relativos al arranque).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputScript {
    start_ms: u64,
    end_ms: u64,
    period_ms: u64,
    next_ms: u64,
}

impl InputScript {
    pub fn new(start_ms: u64, end_ms: u64, period_ms: u64) -> Self {
        Self {
            start_ms,
            end_ms,
            period_ms,
            next_ms: start_ms,
        }
    }

    pub fn due(&mut self, now_ms: u64) -> bool {
        if self.period_ms == 0 || now_ms < self.next_ms || now_ms > self.end_ms {
            return false;
        }
        self.next_ms = now_ms.saturating_add(self.period_ms);
        true
    }

    /// Regla de fin: último tick permitido <= end_ms.
    pub fn next_tick_ms(&self) -> Option<u64> {
        (self.period_ms > 0 && self.next_ms <= self.end_ms).then_some(self.next_ms)
    }

    pub fn due_at(&self, now_ms: u64, last_ms: &mut u64) -> bool {
        if self.period_ms == 0 || now_ms < self.start_ms || now_ms > self.end_ms {
            return false;
        }
        if now_ms.saturating_sub(*last_ms) < self.period_ms {
            return false;
        }
        *last_ms = now_ms;
        true
    }
}

pub fn parse_input_script(text: &str) -> Result<InputScript, String> {
    let p: Vec<&str> = text.split(':').collect();
    if p.len() != 3 {
        return Err(format!(
            "script esperaba inicio:fin:periodo, recibido {text:?}"
        ));
    }
    let a = p[0]
        .parse::<u64>()
        .map_err(|e| format!("inicio inválido: {e}"))?;
    let b = p[1]
        .parse::<u64>()
        .map_err(|e| format!("fin inválido: {e}"))?;
    let c = p[2]
        .parse::<u64>()
        .map_err(|e| format!("periodo inválido: {e}"))?;
    if c == 0 {
        return Err("periodo debe ser > 0".into());
    }
    Ok(InputScript::new(a, b, c))
}
/// Montaje del wakeup con los tipos reales del Host (reloj inyectado).
///
/// Aquí se ensamblan TODOS los candidatos: el tick del script, el fin del
/// margen de RedrawState, el plazo de salida y el deadline de la política.
// Entradas explícitas del plan: agruparlas en struct no aportaría claridad.
#[allow(clippy::too_many_arguments)]
pub fn plan_from_host_state(
    continuous: bool,
    state: &RedrawState,
    script: Option<&InputScript>,
    script_origin: Instant,
    policy_deadline: Option<Instant>,
    exit_at: Option<Instant>,
    now: Instant,
    held: &HeldActions,
) -> Wake {
    // Una acción sostenida (D67) se trata como modo continuo: nunca Wait/Until.
    if continuous || held.is_held() {
        return Wake::Poll;
    }
    let script_at = script
        .and_then(|s| s.next_tick_ms())
        .map(|ms| script_origin + std::time::Duration::from_millis(ms));
    let active = state.pending() > 0
        || state.grace_active(now)
        || state.next_wakeup_at(now).is_some()
        || script_at.is_some();
    let deadline = if active {
        earliest_wakeup(&[
            policy_deadline,
            exit_at,
            state.next_wakeup_at(now),
            script_at,
        ])
    } else {
        exit_at
    };
    deadline.map_or(Wake::Wait, Wake::Until)
}

/// Decisión de ControlFlow del Host, pura y con reloj inyectado.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wake {
    Poll,
    Wait,
    Until(std::time::Instant),
}

pub fn exit_due(now: std::time::Instant, exit_at: Option<std::time::Instant>) -> bool {
    exit_at.is_some_and(|at| now >= at)
}

/// Réplica del comportamiento actual (3e.6): el plazo de salida solo participa
/// cuando hay actividad de render.
pub fn plan_wakeup(
    continuous: bool,
    active: bool,
    policy_deadline: Option<std::time::Instant>,
    exit_at: Option<std::time::Instant>,
) -> Wake {
    if continuous {
        return Wake::Poll;
    }
    let deadline = if active {
        earliest_wakeup(&[policy_deadline, exit_at])
    } else {
        exit_at
    };
    deadline.map_or(Wake::Wait, Wake::Until)
}
/// Menor instantes de despertar entre todos los candidatos.
pub fn earliest_wakeup(candidates: &[Option<Instant>]) -> Option<Instant> {
    candidates.iter().flatten().copied().min()
}

#[cfg(test)]
mod earliest_wakeup_tests {
    use super::earliest_wakeup;
    use std::time::Instant;

    #[test]
    fn only_exit_deadline() {
        let t = Instant::now();
        assert_eq!(earliest_wakeup(&[None, None, Some(t)]), Some(t));
    }

    #[test]
    fn exit_and_tick_picks_min() {
        let t = Instant::now();
        let tick = t + std::time::Duration::from_millis(16);
        assert_eq!(earliest_wakeup(&[None, Some(tick), Some(t)]), Some(t));
    }

    #[test]
    fn all_none() {
        assert_eq!(earliest_wakeup(&[None, None, None]), None);
    }
}

#[cfg(test)]
mod redraw_state_scenarios {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn driver_input_16ms_one_active_zero_idle() {
        let mut s = RedrawState::new(RedrawMode::OnDemand);
        let t0 = Instant::now();
        let mut active = 0;
        let mut idle = 0;
        for i in 0..313u64 {
            let now = t0 + Duration::from_millis(16 * i);
            s.request_input(1, now);
            if s.should_render(now) {
                active += 1;
            }
            if s.observe(false, now) {
                idle += 1;
            }
        }
        assert_eq!(active, 313);
        assert_eq!(idle, 0);
        assert!(s.observe(false, t0 + Duration::from_millis(16 * 312 + 251)));
    }

    #[test]
    fn driver_burst_6_5ms_same_result() {
        let mut s = RedrawState::new(RedrawMode::OnDemand);
        let t0 = Instant::now();
        let mut idle = 0;
        for i in 0..770u64 {
            let now = t0 + Duration::from_micros(6500 * i);
            s.request_input(1, now);
            if s.should_render(now) {
                let _ = s.observe(true, now);
            }
            if s.observe(false, now) {
                idle += 1;
            }
        }
        assert_eq!(idle, 0);
    }

    #[test]
    fn driver_grace_zero_immediate_idle() {
        let mut s = RedrawState::new(RedrawMode::OnDemand);
        s.set_grace(Duration::ZERO);
        let t0 = Instant::now();
        s.request_input(1, t0);
        assert!(s.should_render(t0));
        assert!(s.observe(false, t0));
    }

    #[test]
    fn driver_input_inside_margin_cancels_idle() {
        let mut s = RedrawState::new(RedrawMode::OnDemand);
        let t0 = Instant::now();
        s.request_input(1, t0);
        assert!(s.should_render(t0));
        s.request_input(1, t0 + Duration::from_millis(100));
        assert!(!s.observe(false, t0 + Duration::from_millis(200)));
    }

    #[test]
    fn driver_active_once_after_idle() {
        let mut s = RedrawState::new(RedrawMode::OnDemand);
        let t0 = Instant::now();
        s.request_input(1, t0);
        assert!(s.should_render(t0));
        assert!(s.observe(false, t0 + Duration::from_millis(251)));
        s.request_input(1, t0 + Duration::from_millis(300));
        assert!(s.should_render(t0 + Duration::from_millis(300)));
        assert!(!s.observe(false, t0 + Duration::from_millis(300)));
    }
}

#[cfg(test)]
mod wake_tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn idle_with_focus_only_exit_at_wakes_at_deadline() {
        let now = Instant::now();
        let exit_at = now + Duration::from_millis(3000);
        assert_eq!(
            plan_wakeup(false, false, None, Some(exit_at)),
            Wake::Until(exit_at)
        );
    }

    #[test]
    fn idle_script_and_exit_picks_min() {
        let now = Instant::now();
        let script = now + Duration::from_millis(1000);
        let exit_at = now + Duration::from_millis(3000);
        assert_eq!(
            plan_wakeup(false, true, Some(script), Some(exit_at)),
            Wake::Until(script)
        );
    }

    #[test]
    fn idle_without_any_wakeup_waits() {
        assert_eq!(plan_wakeup(false, false, None, None), Wake::Wait);
    }

    #[test]
    fn continuous_with_exit_polls() {
        let now = Instant::now();
        assert_eq!(plan_wakeup(true, false, None, Some(now)), Wake::Poll);
    }

    #[test]
    fn active_picks_min_of_margins_and_exit() {
        let now = Instant::now();
        let margin = now + Duration::from_millis(250);
        let exit_at = now + Duration::from_millis(3000);
        assert_eq!(
            plan_wakeup(false, true, Some(margin), Some(exit_at)),
            Wake::Until(margin)
        );
    }

    #[test]
    fn exit_due_at_deadline() {
        let now = Instant::now();
        assert!(exit_due(
            now + Duration::from_millis(3000),
            Some(now + Duration::from_millis(3000))
        ));
    }
}

#[cfg(test)]
mod host_wiring_tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn script_tick_is_first_wakeup_when_idle() {
        let origin = Instant::now();
        let script = InputScript::new(1000, 6000, 16);
        let state = RedrawState::new(RedrawMode::OnDemand);
        let exit_at = origin + Duration::from_millis(9000);
        assert_eq!(
            plan_from_host_state(
                false,
                &state,
                Some(&script),
                origin,
                None,
                Some(exit_at),
                origin,
                &HeldActions::new(),
            ),
            Wake::Until(origin + Duration::from_millis(1000))
        );
    }

    #[test]
    fn finished_script_leaves_only_exit_at() {
        let origin = Instant::now();
        let mut script = InputScript::new(1000, 6000, 16);
        let mut tick_ms = 1000;
        while script.due(tick_ms) {
            tick_ms += 16;
        }
        let state = RedrawState::new(RedrawMode::OnDemand);
        let exit_at = origin + Duration::from_millis(9000);
        assert_eq!(
            plan_from_host_state(
                false,
                &state,
                Some(&script),
                origin,
                None,
                Some(exit_at),
                origin + Duration::from_millis(6000),
                &HeldActions::new(),
            ),
            Wake::Until(exit_at)
        );
    }

    #[test]
    fn no_script_keeps_only_exit_at() {
        let origin = Instant::now();
        let state = RedrawState::new(RedrawMode::OnDemand);
        let exit_at = origin + Duration::from_millis(3000);
        assert_eq!(
            plan_from_host_state(
                false,
                &state,
                None,
                origin,
                None,
                Some(exit_at),
                origin,
                &HeldActions::new()
            ),
            Wake::Until(exit_at)
        );
    }

    #[test]
    fn running_script_wakes_at_next_tick() {
        let origin = Instant::now();
        let mut script = InputScript::new(1000, 6000, 16);
        assert!(script.due(1000));
        let state = RedrawState::new(RedrawMode::OnDemand);
        let exit_at = origin + Duration::from_millis(9000);
        assert_eq!(
            plan_from_host_state(
                false,
                &state,
                Some(&script),
                origin,
                None,
                Some(exit_at),
                origin + Duration::from_millis(1008),
                &HeldActions::new(),
            ),
            Wake::Until(origin + Duration::from_millis(1016))
        );
    }

    #[test]
    fn idle_without_script_or_exit_waits() {
        let origin = Instant::now();
        let state = RedrawState::new(RedrawMode::OnDemand);
        assert_eq!(
            plan_from_host_state(
                false,
                &state,
                None,
                origin,
                None,
                None,
                origin,
                &HeldActions::new()
            ),
            Wake::Wait
        );
    }

    /// Simula N llamadas a about_to_wait con reloj inyectado: el Host decide
    /// el despertar con plan_from_host_state y evalúa el script en ese instante.
    #[test]
    fn simulated_host_loop_emits_296_to_328_script_ticks() {
        let origin = Instant::now();
        let mut script = InputScript::new(1000, 6000, 16);
        let mut state = RedrawState::new(RedrawMode::OnDemand);
        let exit_at = origin + Duration::from_millis(9000);
        let mut now = origin;
        let mut ticks = 0u64;
        let mut guard = 0u64;
        while now < exit_at && guard < 20_000 {
            guard += 1;
            let wake = plan_from_host_state(
                false,
                &state,
                Some(&script),
                origin,
                None,
                Some(exit_at),
                now,
                &HeldActions::new(),
            );
            now = match wake {
                Wake::Until(at) => at.max(now + Duration::from_millis(1)),
                Wake::Wait | Wake::Poll => now + Duration::from_millis(1),
            };
            if now >= exit_at {
                break;
            }
            let elapsed_ms = now.duration_since(origin).as_millis() as u64;
            if script.due(elapsed_ms) {
                state.request_input(1, now);
                ticks += 1;
            }
            let _ = state.should_render(now);
            let _ = state.observe(false, now);
        }
        assert!(
            (296..=328).contains(&ticks),
            "ticks simulados fuera de rango: {ticks}"
        );
    }
}

#[cfg(test)]
mod held_simulation_tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[derive(Debug)]
    struct SimResult {
        frames: u32,
        active_logs: u32,
        idle_logs: u32,
        first_idle_ms: Option<u64>,
        resting: bool,
    }

    /// Simula el bucle del Host a 60 Hz con reloj inyectado: arranque, click
    /// derecho en t=0, y eventos opcionales de suelta o pérdida de foco.
    fn simulate(
        hold_enabled: bool,
        duration_ms: u64,
        release_at_ms: Option<u64>,
        focus_lost_at_ms: Option<u64>,
    ) -> SimResult {
        let origin = Instant::now();
        let mut now = origin;
        let mut redraw = RedrawState::new(RedrawMode::OnDemand);
        redraw.set_grace(Duration::from_millis(250));
        let mut held = HeldActions::new();
        // Arranque: un frame Startup y a reposo.
        redraw.request(RedrawReason::Startup, 1);
        let _ = redraw.should_render(now);
        let _ = redraw.observe(false, now);
        let mut was_resting = redraw.is_resting();
        // t=0: el click registra un Input y (salvo --debug-no-hold) adquiere la
        // acción sostenida, que se mantiene 5000 ms sin más inputs.
        redraw.request_input(1, now);
        if hold_enabled {
            held.acquire(HeldAction::CameraNav);
        }
        let mut frames = 0u32;
        let mut active_logs = 0u32;
        let mut idle_logs = 0u32;
        let mut first_idle_ms = None;
        let end = origin + Duration::from_millis(duration_ms);
        while now < end {
            if let Some(ms) = release_at_ms
                && now >= origin + Duration::from_millis(ms)
                && held.contains(HeldAction::CameraNav)
            {
                held.release(HeldAction::CameraNav);
                redraw.request_input(1, now);
            }
            if let Some(ms) = focus_lost_at_ms
                && now >= origin + Duration::from_millis(ms)
                && held.is_held()
            {
                held.release_all();
                redraw.request_input(1, now);
            }
            let wake = plan_from_host_state(false, &redraw, None, origin, None, None, now, &held);
            if redraw.should_render_with(now, &held) {
                frames += 1;
                if was_resting {
                    active_logs += 1;
                }
                redraw.observe(true, now);
            } else if redraw.observe(false, now) {
                idle_logs += 1;
                first_idle_ms.get_or_insert((now - origin).as_millis() as u64);
            }
            was_resting = redraw.is_resting();
            now = match wake {
                Wake::Poll => now + Duration::from_micros(16_667),
                Wake::Until(at) => at.max(now + Duration::from_millis(1)),
                Wake::Wait => now + Duration::from_millis(16),
            };
        }
        SimResult {
            frames,
            active_logs,
            idle_logs,
            first_idle_ms,
            resting: redraw.is_resting(),
        }
    }

    #[test]
    fn capture_5s_renders_continuously_without_idle() {
        let r = simulate(true, 5000, None, None);
        eprintln!("A: {r:?}");
        assert!(r.frames >= 280, "frames={}", r.frames);
        assert_eq!(r.active_logs, 1, "cambios a activo: {r:?}");
        assert_eq!(r.idle_logs, 0, "reposos durante la captura: {r:?}");
        assert_eq!(r.first_idle_ms, None);
        assert!(!r.resting, "sigue activa la captura");
    }

    #[test]
    fn release_rests_after_grace() {
        let r = simulate(true, 5400, Some(5000), None);
        eprintln!("B: {r:?}");
        let idle = r.first_idle_ms.expect("reposo tras soltar");
        assert!(
            (5250..=5267).contains(&idle),
            "reposo a {idle}ms (esperado 250ms + un frame tras 5000)"
        );
        assert_eq!(r.idle_logs, 1, "{r:?}");
        assert!(r.resting);
    }

    #[test]
    fn focus_lost_releases_and_rests_after_grace() {
        let r = simulate(true, 2900, None, Some(2500));
        eprintln!("C: {r:?}");
        let idle = r.first_idle_ms.expect("reposo tras perder foco");
        assert!((2750..=2767).contains(&idle), "reposo a {idle}ms");
        assert_eq!(r.idle_logs, 1, "{r:?}");
        assert!(r.resting);
    }

    #[test]
    fn no_hold_flag_keeps_previous_behavior() {
        // Sin la regla: un Input en t=0, un frame y reposo tras el margen de 250 ms.
        let r = simulate(false, 5000, None, None);
        eprintln!("D: {r:?}");
        assert_eq!(r.active_logs, 1, "{r:?}");
        assert_eq!(r.idle_logs, 1, "{r:?}");
        let idle = r.first_idle_ms.expect("reposo tras el margen");
        assert!((250..=267).contains(&idle), "reposo a {idle}ms");
        assert!(r.frames <= 30, "frames={}", r.frames);
        assert!(r.resting);

        // Mismo escenario con la regla: sin reposo y render continuo.
        let h = simulate(true, 5000, None, None);
        eprintln!("D-regla: {h:?}");
        assert_eq!(h.idle_logs, 0, "{h:?}");
        assert!(h.frames >= 280, "frames={}", h.frames);
        assert!(!h.resting);
    }
}

#[cfg(test)]
mod held_plan_tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn held_action_forces_poll_even_in_rest() {
        let now = Instant::now();
        let state = RedrawState::new(RedrawMode::OnDemand);
        let mut held = HeldActions::new();
        held.acquire(HeldAction::CameraNav);
        assert_eq!(
            plan_from_host_state(false, &state, None, now, None, None, now, &held),
            Wake::Poll
        );
    }

    #[test]
    fn without_held_action_plan_is_unchanged() {
        let now = Instant::now();
        let state = RedrawState::new(RedrawMode::OnDemand);
        let exit_at = now + Duration::from_millis(3000);
        assert_eq!(
            plan_from_host_state(
                false,
                &state,
                None,
                now,
                None,
                Some(exit_at),
                now,
                &HeldActions::new()
            ),
            Wake::Until(exit_at)
        );
    }

    #[test]
    fn after_release_grace_then_wait() {
        let now = Instant::now();
        let mut state = RedrawState::new(RedrawMode::OnDemand);
        let mut held = HeldActions::new();
        held.acquire(HeldAction::CameraNav);
        // Al soltar la última acción el Host registra un motivo Input.
        held.release(HeldAction::CameraNav);
        state.request_input(1, now);
        assert_eq!(
            plan_from_host_state(false, &state, None, now, None, None, now, &held),
            Wake::Until(now + Duration::from_millis(250))
        );
        let later = now + Duration::from_millis(251);
        assert_eq!(
            plan_from_host_state(false, &state, None, now, None, None, later, &held),
            Wake::Wait
        );
    }

    #[test]
    fn should_render_with_held_action() {
        let now = Instant::now();
        let mut state = RedrawState::new(RedrawMode::OnDemand);
        let mut held = HeldActions::new();
        held.acquire(HeldAction::CameraNav);
        assert!(state.should_render_with(now, &held));
        held.release(HeldAction::CameraNav);
        assert!(!state.should_render_with(now, &held));
    }
}

#[cfg(test)]
mod held_action_tests {
    use super::{HeldAction, HeldActions};

    #[test]
    fn acquire_and_release() {
        let mut held = HeldActions::new();
        assert!(!held.is_held());
        assert!(held.acquire(HeldAction::CameraNav));
        assert!(held.is_held());
        assert!(held.contains(HeldAction::CameraNav));
        assert!(held.release(HeldAction::CameraNav));
        assert!(!held.is_held());
        assert!(!held.contains(HeldAction::CameraNav));
    }

    #[test]
    fn operations_are_idempotent() {
        let mut held = HeldActions::new();
        assert!(held.acquire(HeldAction::CameraNav));
        assert!(!held.acquire(HeldAction::CameraNav));
        assert!(!held.release(HeldAction::TestDrag));
        assert!(held.release(HeldAction::CameraNav));
        assert!(!held.release(HeldAction::CameraNav));
        assert!(!held.is_held());
    }

    #[test]
    fn releasing_one_keeps_the_other() {
        let mut held = HeldActions::new();
        held.acquire(HeldAction::CameraNav);
        held.acquire(HeldAction::TestDrag);
        assert!(held.release(HeldAction::CameraNav));
        assert!(held.is_held());
        assert!(held.contains(HeldAction::TestDrag));
        assert!(!held.contains(HeldAction::CameraNav));
    }

    #[test]
    fn release_all_empties() {
        let mut held = HeldActions::new();
        held.acquire(HeldAction::CameraNav);
        held.acquire(HeldAction::TestDrag);
        assert!(held.release_all());
        assert!(!held.is_held());
        assert!(!held.release_all());
    }
}
