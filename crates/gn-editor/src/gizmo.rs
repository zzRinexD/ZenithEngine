//! Gizmo 3D de transformación del Viewport (5c, D97): matemáticas puras
//! sin ventana (proyección pantalla, hit-testing por distancia a los
//! segmentos dibujados y punto más cercano entre el rayo del cursor y
//! cada eje del mundo). El dibujo y la captura de eventos viven en
//! `app`: el gizmo se pinta como overlay 2D de egui sobre la textura del
//! Viewport, siempre encima de la escena y con tamaño constante en
//! pantalla; por eso el hit-test se hace contra los mismos segmentos en
//! píxeles que se pintan.
//!
//! Espacio de trabajo: ejes **globales** (el mundo). Mover pide un
//! objetivo global absoluto y `inspector::set_global_position` lo
//! convierte a la local de la entidad (con hijos, vía la inversa de la
//! global del padre).

use gn_core::Camera;
use gn_math::{Vec2, Vec3};
use gn_scene::Entity;

/// Longitud en pantalla de cada eje del gizmo, en puntos de egui: es la
/// `constante en pantalla` pedida (no depende de la distancia).
pub const AXIS_LEN_PX: f32 = 80.0;
/// Distancia máxima (puntos) del cursor a un segmento para considerarlo
/// bajo el cursor: un poco más que el grosor pintado, para agarrarlo con
/// comodidad sin que los ejes vecinos se pisen en el origen.
pub const HIT_TOLERANCE_PX: f32 = 10.0;
/// Paso de ajuste con Ctrl en la herramienta Mover (unidades del mundo).
pub const SNAP_MOVE_STEP: f32 = 0.25;

/// Herramienta activa del gizmo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GizmoTool {
    /// Mover por los ejes (etapa 1).
    #[default]
    Move,
    /// Rotar alrededor de los ejes (etapa 2).
    Rotate,
    /// Escalar por los ejes (etapa 3).
    Scale,
}

/// Atajo de teclado de cada herramienta (W/E/R, como en Unity): los
/// decide la UI solo si el Viewport tiene el foco y no se está
/// escribiendo en un campo (esa última guarda vive en `app`).
pub fn tool_for_key(key: eframe::egui::Key) -> Option<GizmoTool> {
    match key {
        eframe::egui::Key::W => Some(GizmoTool::Move),
        eframe::egui::Key::E => Some(GizmoTool::Rotate),
        eframe::egui::Key::R => Some(GizmoTool::Scale),
        _ => None,
    }
}

/// Dirección global unitaria del eje `axis` (0=X, 1=Y, 2=Z).
pub fn axis_direction(axis: usize) -> Option<Vec3> {
    match axis {
        0 => Some(Vec3::X),
        1 => Some(Vec3::Y),
        2 => Some(Vec3::Z),
        _ => None,
    }
}

/// Segmento en pantalla de un eje del gizmo: del origen proyectado al
/// extremo a `AXIS_LEN_PX` en la dirección en pantalla del eje (con el
/// escorzo natural de la perspectiva). Lo que se pinta y lo que se
/// testea para agarrar son estos mismos píxeles.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AxisSegment {
    /// Eje del mundo: 0, 1 o 2.
    pub axis: usize,
    /// Origen del gizmo en pantalla (puntos de egui, relativos al rect).
    pub from: Vec2,
    /// Extremo del eje en pantalla.
    pub to: Vec2,
}

/// Cámara del Viewport lista para proyectar y para construir rayos: la
/// base (derecha/arriba/adelante) es la misma que usa el render, para
/// que lo dibujado y lo agarrado coincidan con la textura.
#[derive(Debug, Clone, Copy)]
pub struct GizmoView {
    origin: Vec2,
    size: Vec2,
    camera_pos: Vec3,
    forward: Vec3,
    right: Vec3,
    up: Vec3,
    tan_half_fov: f32,
    aspect: f32,
}

impl GizmoView {
    /// Vista desde la cámara del editor sobre el rect del Viewport
    /// (`origin` y `size` en puntos de egui, `fov_y` el del renderer).
    pub fn from_camera(camera: &Camera, origin: Vec2, size: Vec2, fov_y: f32) -> Self {
        let forward = camera.forward();
        let mut right = forward.cross(Vec3::Y);
        if right.length_squared() < 1e-8 {
            right = Vec3::X;
        } else {
            right = right.normalize();
        }
        let up = right.cross(forward);
        Self {
            origin,
            size,
            camera_pos: camera.position,
            forward,
            right,
            up,
            tan_half_fov: (fov_y * 0.5).tan(),
            aspect: if size.y > 1e-6 { size.x / size.y } else { 1.0 },
        }
    }

    /// Proyecta un punto del mundo a píxeles del rect. `None` si queda
    /// tras la cámara.
    pub fn project(&self, point: Vec3) -> Option<Vec2> {
        let rel = point - self.camera_pos;
        let depth = rel.dot(self.forward);
        if depth <= 1e-6 {
            return None;
        }
        let ndc_x = rel.dot(self.right) / (depth * self.tan_half_fov * self.aspect);
        let ndc_y = rel.dot(self.up) / (depth * self.tan_half_fov);
        Some(
            self.origin
                + Vec2::new(
                    (ndc_x * 0.5 + 0.5) * self.size.x,
                    (0.5 - ndc_y * 0.5) * self.size.y,
                ),
        )
    }

    /// Rayo (origen, dirección unitaria) que pasa por el píxel dado.
    pub fn ray(&self, point_px: Vec2) -> (Vec3, Vec3) {
        let ndc_x = (point_px.x - self.origin.x) / self.size.x.max(1e-6) * 2.0 - 1.0;
        let ndc_y = 1.0 - (point_px.y - self.origin.y) / self.size.y.max(1e-6) * 2.0;
        let dir = (self.forward
            + self.right * (ndc_x * self.tan_half_fov * self.aspect)
            + self.up * (ndc_y * self.tan_half_fov))
            .normalize();
        (self.camera_pos, dir)
    }

    /// Los tres segmentos del gizmo anclado en `origin_world` (vacío si
    /// el origen queda tras la cámara). Cada extremo se pone a
    /// `AXIS_LEN_PX` del origen en la dirección en pantalla del eje: la
    /// longitud en pantalla es constante a cualquier distancia, con el
    /// escorzo de la perspectiva. Un eje que apunta casi a la cámara se
    /// dibuja como un punto (segmento degenerado).
    pub fn segments(&self, origin_world: Vec3) -> Vec<AxisSegment> {
        let Some(from) = self.project(origin_world) else {
            return Vec::new();
        };
        let mut segments = Vec::with_capacity(3);
        for axis in 0..3 {
            let Some(dir) = axis_direction(axis) else {
                continue;
            };
            if let Some(head) = self.project(origin_world + dir) {
                let delta = head - from;
                let len = delta.length();
                let to = if len < 1e-4 {
                    from
                } else {
                    from + delta / len * AXIS_LEN_PX
                };
                segments.push(AxisSegment { axis, from, to });
            }
        }
        segments
    }
}

/// Distancia de un punto a un segmento (en píxeles cuando los puntos lo
/// son). Segmento degenerado: distancia al punto único.
pub fn point_segment_distance(from: Vec2, to: Vec2, point: Vec2) -> f32 {
    let delta = to - from;
    let len_sq = delta.length_squared();
    if len_sq < 1e-12 {
        return point.distance(from);
    }
    let t = ((point - from).dot(delta) / len_sq).clamp(0.0, 1.0);
    point.distance(from + delta * t)
}

/// Eje bajo el cursor: el segmento más cercano dentro de la tolerancia
/// (con solapamiento, gana el más cercano al cursor). `None` si ninguno
/// está dentro de `tolerance_px`.
pub fn hit_test(segments: &[AxisSegment], point: Vec2, tolerance_px: f32) -> Option<usize> {
    let mut best: Option<(usize, f32)> = None;
    for segment in segments {
        let distance = point_segment_distance(segment.from, segment.to, point);
        if distance <= tolerance_px
            && best.is_none_or(|(_, best_distance)| distance < best_distance)
        {
            best = Some((segment.axis, distance));
        }
    }
    best.map(|(axis, _)| axis)
}

/// Parámetro `t` del punto de la recta del eje (`axis_origin +
/// axis_dir·t`) más cercano al rayo (`ray_origin + ray_dir·s`). `None`
/// si el rayo es paralelo al eje (denominador ~0): ahí el arrastre por
/// ese eje no está definido y no debe mover nada.
pub fn axis_param(
    ray_origin: Vec3,
    ray_dir: Vec3,
    axis_origin: Vec3,
    axis_dir: Vec3,
) -> Option<f32> {
    let u = ray_origin - axis_origin;
    let a = ray_dir.dot(ray_dir);
    let b = ray_dir.dot(axis_dir);
    let c = axis_dir.dot(axis_dir);
    let d = ray_dir.dot(u);
    let e = axis_dir.dot(u);
    let denom = a * c - b * b;
    if denom < 1e-6 || !denom.is_finite() {
        return None;
    }
    let t = (a * e - b * d) / denom;
    t.is_finite().then_some(t)
}

/// Ajusta `value` a la rejilla de `step` (Ctrl durante el arrastre).
/// Paso no positivo o no finito deja el valor intacto.
pub fn snap_value(value: f32, step: f32) -> f32 {
    if step <= 0.0 || !step.is_finite() || !value.is_finite() {
        return value;
    }
    (value / step).round() * step
}

/// Un arrastre completo de la herramienta Mover (agarrar, mover,
/// soltar): guarda la foto inicial (entidad, eje, posición global de
/// partida y el parámetro del eje bajo el cursor al agarrar) para que
/// cada frame pida el mismo objetivo absoluto —una sola operación
/// lógica por arrastre, lista para agrupar en un paso de undo— y para
/// que el punto agarrado siga al cursor sin salto al empezar (el
/// desplazamiento al agarrar es cero por construcción).
#[derive(Debug, Clone, Copy)]
pub struct MoveDrag {
    /// Entidad arrastrada.
    pub entity: Entity,
    /// Eje agarrado (0, 1 o 2, global).
    pub axis: usize,
    /// Posición global al agarrar.
    pub start_global: Vec3,
    grab_param: f32,
}

impl MoveDrag {
    /// Empieza el arrastre sobre `axis` con el cursor en `cursor_px`;
    /// `origin_world` es la posición global actual de la entidad.
    /// `None` si el rayo va paralelo al eje (no agarrable ahí).
    pub fn begin(
        entity: Entity,
        axis: usize,
        origin_world: Vec3,
        view: &GizmoView,
        cursor_px: Vec2,
    ) -> Option<Self> {
        let dir = axis_direction(axis)?;
        let (ray_origin, ray_dir) = view.ray(cursor_px);
        let grab_param = axis_param(ray_origin, ray_dir, origin_world, dir)?;
        Some(Self {
            entity,
            axis,
            start_global: origin_world,
            grab_param,
        })
    }

    /// Objetivo global para el cursor actual: la recta del eje pasa por
    /// la posición inicial (mover a lo largo del eje no la cambia), y el
    /// desplazamiento es la diferencia de parámetros respecto al
    /// agarrado, opcionalmente ajustado a la rejilla de 0.25 con Ctrl.
    pub fn target(&self, view: &GizmoView, cursor_px: Vec2, snap: bool) -> Option<Vec3> {
        let dir = axis_direction(self.axis)?;
        let (ray_origin, ray_dir) = view.ray(cursor_px);
        let param = axis_param(ray_origin, ray_dir, self.start_global, dir)?;
        let mut delta = param - self.grab_param;
        if snap {
            delta = snap_value(delta, SNAP_MOVE_STEP);
        }
        Some(self.start_global + dir * delta)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_view(camera: &Camera) -> GizmoView {
        GizmoView::from_camera(camera, Vec2::ZERO, Vec2::new(800.0, 600.0), gn_rhi::FOV_Y)
    }

    #[test]
    fn project_keeps_center_and_orientation() {
        let camera = Camera::new(Vec3::ZERO, 0.0, 0.0);
        let view = test_view(&camera);
        let center = view.project(Vec3::new(0.0, 0.0, -5.0)).expect("delante");
        assert!((center.x - 400.0).abs() < 1e-3 && (center.y - 300.0).abs() < 1e-3);
        let right = view.project(Vec3::new(1.0, 0.0, -5.0)).expect("delante");
        assert!(right.x > center.x, "a la derecha en pantalla: {right:?}");
        let up = view.project(Vec3::new(0.0, 1.0, -5.0)).expect("delante");
        assert!(up.y < center.y, "arriba en pantalla es menor y: {up:?}");
        assert_eq!(
            view.project(Vec3::new(0.0, 0.0, 5.0)),
            None,
            "detrás no proyecta"
        );
    }

    #[test]
    fn segments_have_constant_screen_length_at_any_distance() {
        let origin = Vec3::new(0.0, 0.5, 0.0);
        let near = test_view(&Camera::new(Vec3::new(0.0, 2.0, 6.0), 0.0, -0.3));
        let far = test_view(&Camera::new(Vec3::new(0.0, 2.0, 60.0), 0.0, -0.3));
        for (label, view) in [("cerca", near), ("lejos", far)] {
            let segments = view.segments(origin);
            assert_eq!(segments.len(), 3, "{label}: los tres ejes");
            for segment in &segments {
                let len = segment.from.distance(segment.to);
                assert!(
                    (len - AXIS_LEN_PX).abs() < 1e-3,
                    "{label}: eje {} mide {len} px, no {AXIS_LEN_PX}",
                    segment.axis
                );
            }
        }
    }

    #[test]
    fn hit_test_picks_the_nearest_segment_within_tolerance() {
        let segments = vec![
            AxisSegment {
                axis: 0,
                from: Vec2::ZERO,
                to: Vec2::new(80.0, 0.0),
            },
            AxisSegment {
                axis: 2,
                from: Vec2::ZERO,
                to: Vec2::new(0.0, 80.0),
            },
        ];
        assert_eq!(
            hit_test(&segments, Vec2::new(40.0, 3.0), HIT_TOLERANCE_PX),
            Some(0)
        );
        assert_eq!(
            hit_test(&segments, Vec2::new(3.0, 40.0), HIT_TOLERANCE_PX),
            Some(2)
        );
        // Pegado al origen, ambos están cerca: gana el más cercano.
        assert_eq!(
            hit_test(&segments, Vec2::new(2.0, 1.0), HIT_TOLERANCE_PX),
            Some(0)
        );
        assert_eq!(
            hit_test(&segments, Vec2::new(1.0, 2.0), HIT_TOLERANCE_PX),
            Some(2)
        );
        assert_eq!(
            hit_test(&segments, Vec2::new(40.0, 40.0), HIT_TOLERANCE_PX),
            None
        );
        assert_eq!(
            hit_test(&segments, Vec2::new(40.0, 11.0), HIT_TOLERANCE_PX),
            None
        );
    }

    #[test]
    fn move_drag_has_no_jump_and_follows_the_axis() {
        let camera = Camera::new(Vec3::new(0.0, 2.0, 6.0), 0.4, -0.3);
        let view = test_view(&camera);
        let mut world = gn_scene::World::new();
        let entity = world.spawn();
        world
            .insert(
                entity,
                gn_scene::Transform {
                    translation: Vec3::new(0.0, 0.5, 0.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world.propagate();
        let origin = Vec3::new(0.0, 0.5, 0.0);

        // Agarrar el eje X en el punto del eje a 1.5 unidades del origen.
        let grab_px = view.project(origin + Vec3::X * 1.5).expect("punto del eje");
        let drag = MoveDrag::begin(entity, 0, origin, &view, grab_px).expect("agarra");
        let at_grab = drag
            .target(&view, grab_px, false)
            .expect("objetivo al agarrar");
        assert!(
            at_grab.distance(origin) < 1e-3,
            "sin salto al agarrar: {at_grab:?} vs {origin:?}"
        );

        // Mover el cursor hasta el punto del eje a 2.5: +1.0 en X y nada más.
        let moved_px = view.project(origin + Vec3::X * 2.5).expect("punto del eje");
        let moved = drag.target(&view, moved_px, false).expect("objetivo");
        assert!((moved.x - 1.0).abs() < 1e-2, "x debe avanzar 1: {moved:?}");
        assert!((moved.y - origin.y).abs() < 1e-2, "y no se toca: {moved:?}");
        assert!((moved.z - origin.z).abs() < 1e-2, "z no se toca: {moved:?}");
    }

    #[test]
    fn move_drag_snap_rounds_to_the_step_grid() {
        assert_eq!(snap_value(0.37, SNAP_MOVE_STEP), 0.25);
        assert_eq!(snap_value(0.40, SNAP_MOVE_STEP), 0.5);
        assert_eq!(snap_value(0.37, 0.0), 0.37, "paso inválido no ajusta");

        let camera = Camera::new(Vec3::new(0.0, 2.0, 6.0), 0.0, -0.3);
        let view = test_view(&camera);
        let mut world = gn_scene::World::new();
        let entity = world.spawn();
        world
            .insert(
                entity,
                gn_scene::Transform {
                    translation: Vec3::new(0.0, 0.5, 0.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world.propagate();
        let origin = Vec3::new(0.0, 0.5, 0.0);
        let grab_px = view.project(origin).expect("origen");
        let drag = MoveDrag::begin(entity, 1, origin, &view, grab_px).expect("agarra");
        let cursor = view
            .project(origin + Vec3::Y * 0.37)
            .expect("punto del eje");
        let snapped = drag.target(&view, cursor, true).expect("objetivo");
        assert!(
            (snapped.y - (origin.y + 0.25)).abs() < 1e-2,
            "con Ctrl el delta 0.37 se ajusta a 0.25: {snapped:?}"
        );
        let unsnapped = drag.target(&view, cursor, false).expect("objetivo");
        assert!(
            (unsnapped.y - (origin.y + 0.37)).abs() < 1e-2,
            "sin Ctrl el delta es el real: {unsnapped:?}"
        );
    }

    #[test]
    fn axis_param_rejects_parallel_rays() {
        assert_eq!(
            axis_param(Vec3::ZERO, Vec3::X, Vec3::new(0.0, 1.0, 0.0), Vec3::X),
            None
        );
        let t = axis_param(
            Vec3::new(0.0, 0.0, 5.0),
            Vec3::new(0.0, 0.0, -1.0),
            Vec3::ZERO,
            Vec3::X,
        )
        .expect("rayo perpendicular al eje");
        assert!((t - 0.0).abs() < 1e-6, "el más cercano es el origen: {t}");
    }

    #[test]
    fn tool_keys_match_w_e_r() {
        assert_eq!(tool_for_key(eframe::egui::Key::W), Some(GizmoTool::Move));
        assert_eq!(tool_for_key(eframe::egui::Key::E), Some(GizmoTool::Rotate));
        assert_eq!(tool_for_key(eframe::egui::Key::R), Some(GizmoTool::Scale));
        assert_eq!(tool_for_key(eframe::egui::Key::F1), None);
        assert_eq!(axis_direction(3), None);
    }
}
