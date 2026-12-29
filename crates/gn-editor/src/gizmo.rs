//! Gizmo 3D de transformación del Viewport (5c, D97): matemáticas puras
//! sin ventana (proyección pantalla, hit-testing por distancia a los
//! segmentos dibujados y punto más cercano entre el rayo del cursor y
//! cada eje del mundo). El dibujo y la captura de eventos viven en
//! `app`: el gizmo se pinta como overlay 2D de egui sobre la textura del
//! Viewport, siempre encima de la escena y con tamaño constante en
//! pantalla; por eso el hit-test se hace contra los mismos segmentos en
//! píxeles que se pintan.
//!
//! Espacio de trabajo: Global usa los ejes **del mundo** y Local los
//! ejes girados con la rotación global de la entidad (D149). Mover pide
//! un objetivo global absoluto y `inspector::set_global_position` lo
//! convierte a la local de la entidad con la inversa real de su padre
//! efectivo (`global(padre) · ParentInverse`).

use gn_core::Camera;
use gn_math::{Quat, Vec2, Vec3, Vec4};
use gn_scene::{Entity, LightKind, World};

/// Longitud en pantalla de cada eje del gizmo, en puntos de egui: es la
/// `constante en pantalla` pedida (no depende de la distancia).
pub const AXIS_LEN_PX: f32 = 80.0;
/// Distancia máxima (puntos) del cursor a un segmento para considerarlo
/// bajo el cursor: un poco más que el grosor pintado, para agarrarlo con
/// comodidad sin que los ejes vecinos se pisen en el origen.
pub const HIT_TOLERANCE_PX: f32 = 10.0;
/// Paso de ajuste con Ctrl en la herramienta Mover (unidades del mundo).
pub const SNAP_MOVE_STEP: f32 = 0.25;
/// Radio en pantalla de los anillos de Rotar (puntos de egui, constante a
/// cualquier distancia, igual que `AXIS_LEN_PX` en Mover).
pub const RING_RADIUS_PX: f32 = 72.0;
/// Muestras por anillo para dibujarlo y para el hit-test: con 48 el
/// polígono es indistinguible del círculo a este radio.
pub const RING_SAMPLES: usize = 48;
/// Paso de ajuste con Ctrl en la herramienta Rotar (grados).
pub const SNAP_ROTATE_STEP_DEGREES: f32 = 15.0;
/// Escala mínima que produce el gizmo de Escalar (D99): positiva (regla
/// D96) pero casi invisible. Arrastrar más allá se queda aquí y, al ser
/// un objetivo absoluto desde la foto inicial, volver responde al
/// instante sin quedarse atascado.
pub const MIN_SCALE: f32 = 0.001;
/// Paso de ajuste con Ctrl en la herramienta Escalar (sobre el valor de
/// escala resultante de cada componente).
pub const SNAP_SCALE_STEP: f32 = 0.1;
/// Semilado en pantalla de la manija central de Escalar (el cuadrado del
/// origen): manda en el hit-test sobre las manijas de eje, que nacen en
/// el mismo punto.
pub const CENTER_HANDLE_HALF_PX: f32 = 9.0;
/// Radio en pantalla del disco solar del marcador de una luz (5e).
pub const LIGHT_MARKER_RADIUS_PX: f32 = 9.0;
/// Longitud en pantalla de la flecha del marcador de una luz (5e),
/// constante a cualquier distancia como los ejes del gizmo.
pub const LIGHT_MARKER_ARROW_LEN_PX: f32 = 48.0;
/// Radio de agarre del disco del marcador de una luz (5e): un poco más
/// que el disco pintado, para acertar sin puntería fina.
pub const LIGHT_MARKER_HIT_RADIUS_PX: f32 = 11.0;
/// Largo en pantalla del cono del marcador de un foco (luz focal).
pub const SPOT_CONE_LEN_PX: f32 = 28.0;
/// Semiancho en pantalla de la base del cono del foco.
pub const SPOT_CONE_HALF_WIDTH_PX: f32 = 9.0;
/// Semilado en pantalla del cuadrado del marcador de una luz de área.
pub const AREA_MARKER_HALF_PX: f32 = 9.0;
/// Largo en pantalla de los rayos del marcador de una luz de punto.
pub const POINT_RAY_LEN_PX: f32 = 6.0;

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

/// Anillo de Rotar en pantalla: la elipse (posible degenerada a línea si
/// el anillo se ve de canto) muestreada en `RING_SAMPLES` puntos. Se
/// dibuja tal cual y el hit-test mide contra estos mismos segmentos:
/// lo que se ve es lo que se agarra, también de canto (D98).
#[derive(Debug, Clone, PartialEq)]
pub struct RingSegment {
    /// Eje del mundo alrededor del que gira el anillo (0, 1 o 2).
    pub axis: usize,
    /// Puntos de la elipse en pantalla, en orden (sin repetir el cierre).
    pub points: Vec<Vec2>,
}

/// Marcador en pantalla de una luz (5e): su forma depende del tipo de luz.
/// El centro está en la posición global proyectada y `arrow_end` en la
/// dirección global de la luz (-Z global, la misma que usa el mundo para
/// iluminar). Tamaño constante en pantalla, como el gizmo (D97): es un
/// overlay 2D de egui, siempre encima de la escena.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LightMarker {
    /// Centro del marcador (posición global proyectada).
    pub center: Vec2,
    /// Punta de la flecha de dirección (a `LIGHT_MARKER_ARROW_LEN_PX`
    /// del centro en la dirección en pantalla de la luz; igual al
    /// centro si la luz apunta casi a la cámara y no hay dirección
    /// útil en pantalla).
    pub arrow_end: Vec2,
    /// Tipo de luz: direccional (sol + flecha), punto (bombilla con
    /// rayos), foco (cono) o área (cuadrado).
    pub kind: LightKind,
}

impl LightMarker {
    /// Dirección de la luz en pantalla, normalizada; hacia arriba si la
    /// flecha quedó degenerada (la luz apunta a la cámara).
    pub fn screen_dir(&self) -> Vec2 {
        let delta = self.arrow_end - self.center;
        if delta.length() < 1e-4 {
            Vec2::new(0.0, -1.0)
        } else {
            delta / delta.length()
        }
    }

    /// Triángulo del cono del foco: ápice en el centro y base a
    /// `SPOT_CONE_LEN_PX` hacia la dirección de la luz.
    pub fn spot_cone(&self) -> [Vec2; 3] {
        let dir = self.screen_dir();
        let perp = Vec2::new(-dir.y, dir.x) * SPOT_CONE_HALF_WIDTH_PX;
        let base = self.center + dir * SPOT_CONE_LEN_PX;
        [self.center, base + perp, base - perp]
    }

    /// Cuatro esquinas del cuadrado (billboard en pantalla) del marcador
    /// de una luz de área.
    pub fn area_square(&self) -> [Vec2; 4] {
        let half = AREA_MARKER_HALF_PX;
        [
            self.center + Vec2::new(-half, -half),
            self.center + Vec2::new(half, -half),
            self.center + Vec2::new(half, half),
            self.center + Vec2::new(-half, half),
        ]
    }

    /// Cuatro rayos alrededor del disco del marcador de una luz de punto
    /// (arriba, abajo, izquierda y derecha), como pares (inicio, fin).
    pub fn point_rays(&self) -> [(Vec2, Vec2); 4] {
        let inner = LIGHT_MARKER_RADIUS_PX + 2.0;
        let outer = inner + POINT_RAY_LEN_PX;
        [
            (Vec2::new(0.0, -inner), Vec2::new(0.0, -outer)),
            (Vec2::new(0.0, inner), Vec2::new(0.0, outer)),
            (Vec2::new(-inner, 0.0), Vec2::new(-outer, 0.0)),
            (Vec2::new(inner, 0.0), Vec2::new(outer, 0.0)),
        ]
        .map(|(a, b)| (self.center + a, self.center + b))
    }
}

/// Base ortonormal `(u, v)` del plano del anillo del eje `axis_dir`, con
/// `(u, v, axis)` diestro: girar con `Quat::from_axis_angle(axis, θ)`
/// lleva `u·cos θ + v·sin θ` al punto exacto sobre el que se mide el
/// ángulo del cursor, así que el sentido del arrastre es el del giro.
pub fn ring_basis(axis_dir: Vec3) -> (Vec3, Vec3) {
    let arb = if axis_dir.y.abs() < 0.9 {
        Vec3::Y
    } else {
        Vec3::X
    };
    let u = axis_dir.cross(arb).normalize();
    let v = axis_dir.cross(u);
    (u, v)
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
        self.segments_along(origin_world, [Vec3::X, Vec3::Y, Vec3::Z])
    }

    /// Ejes del mundo (espacio Global de los gizmos, D149).
    pub fn world_axes() -> [Vec3; 3] {
        [Vec3::X, Vec3::Y, Vec3::Z]
    }

    /// Como [`Self::segments`] pero a lo largo de las direcciones dadas
    /// (las manijas de Escalar siguen los ejes **locales** de la entidad
    /// embebidos en su global, D99).
    pub fn segments_along(&self, origin_world: Vec3, dirs: [Vec3; 3]) -> Vec<AxisSegment> {
        let Some(from) = self.project(origin_world) else {
            return Vec::new();
        };
        let mut segments = Vec::with_capacity(3);
        for (axis, dir) in dirs.iter().enumerate() {
            if let Some(head) = self.project(origin_world + *dir) {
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

    /// Los tres anillos de Rotar anclados en `origin_world` (vacío si el
    /// origen queda tras la cámara). Cada anillo es la elipse en pantalla
    /// del círculo 3D perpendicular a su eje: radio mayor constante
    /// (`RING_RADIUS_PX`, perpendicular en pantalla a la dirección del
    /// eje) y radio menor escalado por `|eje · adelante|` — círculo visto
    /// de frente si el eje apunta a la cámara, línea si se ve de canto
    /// (D98). El hit-test acepta la elipse tal cual se dibuja, así que el
    /// anillo de canto se agarra por su línea y el de frente por su
    /// circunferencia.
    /// Base en pantalla de un anillo: centro, dirección en pantalla del
    /// eje (`screen_dir`), perpendicular (`major`, el radio mayor) y
    /// factor de escorzo del radio menor. La comparten el dibujo del
    /// anillo y la medición de respaldo cuando el anillo se ve de canto.
    /// Marcador de una luz de `kind` en `origin_world` apuntando hacia
    /// `direction_world` (5e): la forma depende de `kind` y el extremo de
    /// la flecha va a `LIGHT_MARKER_ARROW_LEN_PX` del centro en la
    /// dirección en pantalla de la luz, como los segmentos de eje. `None`
    /// si el origen queda tras la cámara.
    pub fn light_marker_kind(
        &self,
        origin_world: Vec3,
        direction_world: Vec3,
        kind: LightKind,
    ) -> Option<LightMarker> {
        let center = self.project(origin_world)?;
        let arrow_end = match self.project(origin_world + direction_world) {
            Some(head) => {
                let delta = head - center;
                let len = delta.length();
                if len < 1e-4 {
                    center
                } else {
                    center + delta / len * LIGHT_MARKER_ARROW_LEN_PX
                }
            }
            None => center,
        };
        Some(LightMarker {
            center,
            arrow_end,
            kind,
        })
    }

    /// Atajo direccional de [`Self::light_marker_kind`].
    pub fn light_marker(&self, origin_world: Vec3, direction_world: Vec3) -> Option<LightMarker> {
        self.light_marker_kind(origin_world, direction_world, LightKind::Directional)
    }

    /// Base en pantalla del anillo cuyo eje global es `dir` (unitario).
    pub fn ring_screen_basis_along(
        &self,
        origin_world: Vec3,
        dir: Vec3,
    ) -> Option<(Vec2, Vec2, Vec2, f32)> {
        let center = self.project(origin_world)?;
        let screen_dir = match self.project(origin_world + dir) {
            Some(head) => {
                let delta = head - center;
                let len = delta.length();
                if len < 1e-4 {
                    Vec2::new(0.0, -1.0)
                } else {
                    delta / len
                }
            }
            None => Vec2::new(0.0, -1.0),
        };
        let major = Vec2::new(-screen_dir.y, screen_dir.x);
        let minor_factor = dir.dot(self.forward).abs().clamp(0.0, 1.0);
        Some((center, screen_dir, major, minor_factor))
    }

    pub fn ring_screen_basis(
        &self,
        origin_world: Vec3,
        axis: usize,
    ) -> Option<(Vec2, Vec2, Vec2, f32)> {
        self.ring_screen_basis_along(origin_world, axis_direction(axis)?)
    }

    pub fn ring_segments(&self, origin_world: Vec3) -> Vec<RingSegment> {
        self.ring_segments_along(origin_world, GizmoView::world_axes())
    }

    /// Como [`Self::ring_segments`] pero con ejes arbitrarios (los ejes
    /// locales de la entidad en el espacio Local, D149).
    pub fn ring_segments_along(&self, origin_world: Vec3, axes: [Vec3; 3]) -> Vec<RingSegment> {
        let mut rings = Vec::with_capacity(3);
        for (axis, dir) in axes.iter().enumerate() {
            let Some((center, screen_dir, major, minor_factor)) =
                self.ring_screen_basis_along(origin_world, *dir)
            else {
                continue;
            };
            let mut points = Vec::with_capacity(RING_SAMPLES);
            for i in 0..RING_SAMPLES {
                let angle = (i as f32 / RING_SAMPLES as f32) * std::f32::consts::TAU;
                let (sin, cos) = angle.sin_cos();
                points.push(
                    center
                        + major * (RING_RADIUS_PX * cos)
                        + screen_dir * (RING_RADIUS_PX * minor_factor * sin),
                );
            }
            rings.push(RingSegment { axis, points });
        }
        rings
    }

    /// Ángulo del cursor sobre el anillo de `axis`: intersección del rayo
    /// del cursor con el plano del anillo (normal `axis` por el origen) y
    /// ángulo de ese punto en la base del anillo. `None` si el rayo no
    /// corta el plano hacia adelante o el punto cae en el centro (sin
    /// ángulo definido). Girar el cursor sobre el anillo dibujado mueve
    /// este ángulo en el mismo sentido.
    pub fn ring_angle(&self, origin_world: Vec3, axis: usize, cursor_px: Vec2) -> Option<f32> {
        self.ring_angle_along(origin_world, axis_direction(axis)?, cursor_px)
    }

    /// Igual que [`Self::ring_angle`] con una normal arbitraria (eje local
    /// en el espacio Local, D149).
    pub fn ring_angle_along(&self, origin_world: Vec3, dir: Vec3, cursor_px: Vec2) -> Option<f32> {
        let dir = dir.try_normalize()?;
        let (ray_origin, ray_dir) = self.ray(cursor_px);
        let denom = ray_dir.dot(dir);
        if denom.abs() < 1e-6 {
            return None;
        }
        let t = (origin_world - ray_origin).dot(dir) / denom;
        if t <= 0.0 {
            return None;
        }
        let point = ray_origin + ray_dir * t - origin_world;
        if point.length_squared() < 1e-12 {
            return None;
        }
        let (u, v) = ring_basis(dir);
        Some(point.dot(v).atan2(point.dot(u)))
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

/// Anillo bajo el cursor: el de menor distancia a su elipse muestreada
/// (incluido el cierre del polígono) dentro de la tolerancia. Un anillo
/// de canto es una línea: se agarra por esa línea, como se ve.
pub fn hit_ring(rings: &[RingSegment], point: Vec2, tolerance_px: f32) -> Option<usize> {
    let mut best: Option<(usize, f32)> = None;
    for ring in rings {
        if ring.points.is_empty() {
            continue;
        }
        let mut distance = f32::INFINITY;
        for pair in ring.points.windows(2) {
            distance = distance.min(point_segment_distance(pair[0], pair[1], point));
        }
        let last = *ring.points.last().expect("hay puntos");
        distance = distance.min(point_segment_distance(last, ring.points[0], point));
        if distance <= tolerance_px
            && best.is_none_or(|(_, best_distance)| distance < best_distance)
        {
            best = Some((ring.axis, distance));
        }
    }
    best.map(|(axis, _)| axis)
}

/// ¿Está `point` sobre el marcador de una luz (5e)? Vale el disco (con
/// un poco de margen), el vástago de la flecha de la direccional, las
/// aristas del cono del foco y las del cuadrado del área, con la
/// tolerancia habitual de agarre del gizmo: lo que se ve es lo que se
/// agarra.
pub fn hit_light_marker(marker: &LightMarker, point: Vec2) -> bool {
    if point.distance(marker.center) <= LIGHT_MARKER_HIT_RADIUS_PX {
        return true;
    }
    let near_segments = |points: &[Vec2]| {
        (0..points.len()).any(|index| {
            point_segment_distance(points[index], points[(index + 1) % points.len()], point)
                <= HIT_TOLERANCE_PX
        })
    };
    match marker.kind {
        LightKind::Directional => {
            point_segment_distance(marker.center, marker.arrow_end, point) <= HIT_TOLERANCE_PX
        }
        LightKind::Spot => near_segments(&marker.spot_cone()),
        LightKind::Area => near_segments(&marker.area_square()),
        LightKind::Point => false,
    }
}

/// Marcadores en pantalla de todas las luces del mundo (5e), en el orden
/// de `World::entities()`. La posición y la dirección salen de la
/// `GlobalTransform` de cada luz (con padre, la global completa manda,
/// igual que al iluminar). Las que queden tras la cámara no tienen
/// marcador.
pub fn light_markers(world: &World, view: &GizmoView) -> Vec<(Entity, LightMarker)> {
    world
        .entities()
        .into_iter()
        .filter_map(|entity| {
            let light = world.light_of(entity)?;
            let global = world.global_transform_of(entity)?;
            let origin = global.transform_point3(Vec3::ZERO);
            let direction = (global * Vec4::new(0.0, 0.0, -1.0, 0.0))
                .truncate()
                .normalize_or_zero();
            view.light_marker_kind(origin, direction, light.kind)
                .map(|marker| (entity, marker))
        })
        .collect()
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
    /// Eje agarrado (0, 1 o 2; la dirección real está en `axis_dir`).
    pub axis: usize,
    /// Posición global al agarrar.
    pub start_global: Vec3,
    /// Dirección global unitaria del eje agarrado (eje del mundo en
    /// Global o eje local de la entidad en Local, D149).
    axis_dir: Vec3,
    grab_param: f32,
}

impl MoveDrag {
    /// Empieza el arrastre sobre `axis` (eje del mundo) con el cursor en
    /// `cursor_px`; `origin_world` es la posición global actual de la
    /// entidad. `None` si el rayo va paralelo al eje (no agarrable ahí).
    pub fn begin(
        entity: Entity,
        axis: usize,
        origin_world: Vec3,
        view: &GizmoView,
        cursor_px: Vec2,
    ) -> Option<Self> {
        Self::begin_along(
            entity,
            axis,
            axis_direction(axis)?,
            origin_world,
            view,
            cursor_px,
        )
    }

    /// Como [`Self::begin`] con una dirección global arbitraria (el eje
    /// local de la entidad en el espacio Local, D149).
    pub fn begin_along(
        entity: Entity,
        axis: usize,
        axis_dir: Vec3,
        origin_world: Vec3,
        view: &GizmoView,
        cursor_px: Vec2,
    ) -> Option<Self> {
        let dir = axis_dir.try_normalize()?;
        let (ray_origin, ray_dir) = view.ray(cursor_px);
        let grab_param = axis_param(ray_origin, ray_dir, origin_world, dir)?;
        Some(Self {
            entity,
            axis,
            start_global: origin_world,
            axis_dir: dir,
            grab_param,
        })
    }

    /// Objetivo global para el cursor actual: la recta del eje pasa por
    /// la posición inicial (mover a lo largo del eje no la cambia), y el
    /// desplazamiento es la diferencia de parámetros respecto al
    /// agarrado, opcionalmente ajustado a la rejilla de 0.25 con Ctrl.
    pub fn target(&self, view: &GizmoView, cursor_px: Vec2, snap: bool) -> Option<Vec3> {
        let (ray_origin, ray_dir) = view.ray(cursor_px);
        let param = axis_param(ray_origin, ray_dir, self.start_global, self.axis_dir)?;
        let mut delta = param - self.grab_param;
        if snap {
            delta = snap_value(delta, SNAP_MOVE_STEP);
        }
        Some(self.start_global + self.axis_dir * delta)
    }
}

/// Un arrastre completo de la herramienta Rotar (etapa 2, D98): la misma
/// foto inicial que en Mover, pero de orientación. El objetivo de cada
/// frame es `delta(cursor) · orientación_inicial` con el delta como
/// cuaternión eje-ángulo sobre el eje **global** agarrado y el ángulo
/// medido por `ring_angle` desde el agarrado (cero al empezar: sin
/// salto). Nada de ángulos de Euler aquí: girar en cuaterniones cruza el
/// polo (pitch ±90) sin saltos de representación; el Inspector re-deriva
/// sus grados YXZ del resultado (D96/D97).
/// Cómo se mide el ángulo durante un arrastre de Rotar. Se decide al
/// agarrar y no cambia en mitad del arrastre (cambiar a mitad daría un
/// salto de medida): `Plane` es la exacta (intersección con el plano);
/// `ScreenEdge` es el respaldo de canto (D98), con el centro y la
/// dirección mayor del anillo en pantalla y el signo del punto frontal.
#[derive(Debug, Clone, Copy)]
enum RotateAngleMethod {
    Plane,
    ScreenEdge {
        center: Vec2,
        major: Vec2,
        sign_front: f32,
    },
}

#[derive(Debug, Clone, Copy)]
pub struct RotateDrag {
    /// Entidad arrastrada.
    pub entity: Entity,
    /// Eje agarrado (0, 1 o 2; la dirección real está en `axis_dir`).
    pub axis: usize,
    /// Posición global al agarrar (ancla del anillo).
    pub start_global: Vec3,
    /// Orientación global al agarrar.
    pub start_global_rotation: Quat,
    /// Dirección global unitaria del eje de giro (eje del mundo en
    /// Global o eje local de la entidad en Local, D149).
    axis_dir: Vec3,
    grab_angle: f32,
    method: RotateAngleMethod,
}

impl RotateDrag {
    /// Empieza el arrastre sobre el anillo de `axis` (eje del mundo) con
    /// el cursor en `cursor_px`. `None` si el cursor no tiene ángulo
    /// sobre el anillo (rayo paralelo al plano o punto central).
    #[allow(clippy::too_many_arguments)]
    pub fn begin(
        entity: Entity,
        axis: usize,
        origin_world: Vec3,
        start_global_rotation: Quat,
        view: &GizmoView,
        cursor_px: Vec2,
    ) -> Option<Self> {
        Self::begin_along(
            entity,
            axis,
            axis_direction(axis)?,
            origin_world,
            start_global_rotation,
            view,
            cursor_px,
        )
    }

    /// Como [`Self::begin`] con una dirección global arbitraria para el
    /// eje de giro (el eje local de la entidad en el espacio Local, D149).
    #[allow(clippy::too_many_arguments)]
    pub fn begin_along(
        entity: Entity,
        axis: usize,
        axis_dir: Vec3,
        origin_world: Vec3,
        start_global_rotation: Quat,
        view: &GizmoView,
        cursor_px: Vec2,
    ) -> Option<Self> {
        let dir = axis_dir.try_normalize()?;
        let (_, ray_dir) = view.ray(cursor_px);
        let (grab_angle, method) = if ray_dir.dot(dir).abs() >= 0.12 {
            (
                view.ring_angle_along(origin_world, dir, cursor_px)?,
                RotateAngleMethod::Plane,
            )
        } else {
            // De canto (el rayo casi paralelo al plano del anillo, p. ej.
            // la cámara demo centrada mirando el anillo X): la
            // intersección con el plano no está definida. Respaldo en
            // pantalla alrededor del punto frontal del anillo (D98).
            let (center, _, major, _) = view.ring_screen_basis_along(origin_world, dir)?;
            let to_camera = -view.forward;
            let front = (to_camera - dir * to_camera.dot(dir))
                .try_normalize()
                .unwrap_or(Vec3::Z);
            let sign_front = match view.project(origin_world + front) {
                Some(head) if (head - center).dot(major) < 0.0 => -1.0,
                _ => 1.0,
            };
            let method = RotateAngleMethod::ScreenEdge {
                center,
                major,
                sign_front,
            };
            (Self::edge_angle(method, cursor_px), method)
        };
        Some(Self {
            entity,
            axis,
            start_global: origin_world,
            start_global_rotation,
            axis_dir: dir,
            grab_angle,
            method,
        })
    }

    /// Ángulo del respaldo de canto: `asin` de la coordenada del cursor
    /// a lo largo del radio mayor, con el signo del punto frontal.
    /// Aproximado a propósito (ver D98): solo entra cuando el anillo se
    /// ve de canto, donde el ángulo en el plano no existe.
    fn edge_angle(method: RotateAngleMethod, cursor_px: Vec2) -> f32 {
        match method {
            RotateAngleMethod::Plane => 0.0,
            RotateAngleMethod::ScreenEdge {
                center,
                major,
                sign_front,
            } => (sign_front * (cursor_px - center).dot(major) / RING_RADIUS_PX)
                .clamp(-1.0, 1.0)
                .asin(),
        }
    }

    /// Orientación global objetivo para el cursor actual: delta de
    /// ángulo normalizado a [-π, π] desde el agarrado (opcionalmente
    /// ajustado a pasos de 15° con Ctrl), como cuaternión sobre el eje
    /// global premultiplicado a la orientación inicial.
    pub fn target_quat(&self, view: &GizmoView, cursor_px: Vec2, snap: bool) -> Option<Quat> {
        let angle = match self.method {
            RotateAngleMethod::Plane => {
                view.ring_angle_along(self.start_global, self.axis_dir, cursor_px)?
            }
            RotateAngleMethod::ScreenEdge { .. } => Self::edge_angle(self.method, cursor_px),
        };
        let mut delta = (angle - self.grab_angle)
            .sin()
            .atan2((angle - self.grab_angle).cos());
        if snap {
            delta = snap_value(delta, SNAP_ROTATE_STEP_DEGREES.to_radians());
        }
        Some(Quat::from_axis_angle(self.axis_dir, delta) * self.start_global_rotation)
    }
}

/// Manija agarrada de la herramienta Escalar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScaleHandle {
    /// Manija de un eje local (0, 1 o 2).
    Axis(usize),
    /// Manija central: escala uniforme en los tres ejes.
    Uniform,
}

/// Elemento del gizmo bajo el cursor (resaltado): un eje de cualquier
/// herramienta, o la manija central de Escalar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GizmoHover {
    /// Eje agarrado/resaltado (índice de eje).
    Axis(usize),
    /// Manija central de Escalar.
    Uniform,
}

/// Direcciones globales de los ejes **locales** de la entidad: columnas
/// de su matriz global normalizadas (incluyen la rotación y el sesgo del
/// escalado del padre, D99). `None` si no hay global o alguna columna es
/// degenerada (escala cero en el padre).
pub fn local_axes_global(world: &gn_scene::World, entity: Entity) -> Option<[Vec3; 3]> {
    let global = world.global_transform_of(entity)?;
    let mut axes = [Vec3::ZERO; 3];
    for (axis, slot) in axes.iter_mut().enumerate() {
        let dir = axis_direction(axis)?;
        let transformed = global.transform_vector3(dir);
        if transformed.length_squared() < 1e-12 || !transformed.is_finite() {
            return None;
        }
        *slot = transformed.normalize();
    }
    Some(axes)
}

/// Direcciones globales de los ejes locales girados por una rotación
/// global (`Quat`), sin el sesgo de escala del padre.
pub fn rotation_axes(rotation: Quat) -> Option<[Vec3; 3]> {
    let axes = [rotation * Vec3::X, rotation * Vec3::Y, rotation * Vec3::Z];
    axes.iter()
        .all(|axis| axis.is_finite() && axis.length_squared() > 1e-12)
        .then_some(axes)
}

/// Direcciones globales de los ejes locales girados por la **rotación
/// global** de la entidad (sin el sesgo de escala del padre): las de
/// Mover y Rotar en el espacio Local (D149). `None` si no hay global o
/// la rotación extraída no es finita.
pub fn local_rotation_axes(world: &gn_scene::World, entity: Entity) -> Option<[Vec3; 3]> {
    let rotation = world
        .global_transform_of(entity)?
        .to_scale_rotation_translation()
        .1;
    rotation_axes(rotation)
}

/// Un arrastre completo de la herramienta Escalar (etapa 3, D99): foto
/// inicial de escala y origen, y objetivo absoluto por frame.
///
/// - Manija de eje: factor por ratio `t/t0` del parámetro a lo largo de
///   la dirección global del eje local (`axis_param` como en Mover), así
///   alejando agranda y acercando encoge en proporción, partiendo de 1
///   sin salto al agarrar. Agarrar pegado al origen (`t0` casi cero)
///   haría el ratio inestable: no agarra.
/// - Manija central: factor aditivo en pantalla
///   `1 + (distancia recorrida − distancia al agarrar) / AXIS_LEN_PX`,
///   porque agarrar en el centro haría cualquier ratio inestable.
///   Alejando del centro crece, acercando encoge, sin salto al agarrar.
///
/// El resultado se clampea a `>= MIN_SCALE` (y con Ctrl se ajusta antes a
/// la rejilla de 0.1): arrastrar más allá del cero deja el mínimo y, al
/// ser absoluto desde la foto inicial, volver responde al instante.
#[derive(Debug, Clone, Copy)]
pub struct ScaleDrag {
    /// Entidad arrastrada.
    pub entity: Entity,
    /// Manija agarrada.
    pub handle: ScaleHandle,
    /// Escala local al agarrar.
    pub start_scale: [f32; 3],
    start_global: Vec3,
    axis_dir: Vec3,
    grab_param: f32,
    center_px: Vec2,
    grab_radius_px: f32,
}

impl ScaleDrag {
    /// Empieza el arrastre sobre `handle`. `axes_global` son las
    /// direcciones globales de los ejes locales (de `local_axes_global`).
    /// `None` si la manija de eje se agarra pegada al origen, el rayo va
    /// paralelo al eje, o el origen queda tras la cámara.
    #[allow(clippy::too_many_arguments)]
    pub fn begin(
        entity: Entity,
        handle: ScaleHandle,
        origin_world: Vec3,
        axes_global: [Vec3; 3],
        start_scale: [f32; 3],
        view: &GizmoView,
        cursor_px: Vec2,
    ) -> Option<Self> {
        let center_px = view.project(origin_world)?;
        let (axis_dir, grab_param) = match handle {
            ScaleHandle::Axis(axis) => {
                let dir = axes_global.get(axis).copied()?;
                let (ray_origin, ray_dir) = view.ray(cursor_px);
                let t = axis_param(ray_origin, ray_dir, origin_world, dir)?;
                if t.abs() < 0.05 {
                    return None;
                }
                (dir, t)
            }
            ScaleHandle::Uniform => (Vec3::X, 0.0),
        };
        Some(Self {
            entity,
            handle,
            start_scale,
            start_global: origin_world,
            axis_dir,
            grab_param,
            center_px,
            grab_radius_px: cursor_px.distance(center_px),
        })
    }

    /// Escala local objetivo para el cursor actual, ya clampeada a
    /// `>= MIN_SCALE` (con ajuste a 0.1 antes del clamp si `snap`).
    /// `None` si el rayo queda paralelo al eje o el factor no es finito.
    pub fn target_scales(&self, view: &GizmoView, cursor_px: Vec2, snap: bool) -> Option<[f32; 3]> {
        let finish = |mut scales: [f32; 3]| -> Option<[f32; 3]> {
            for scale in &mut scales {
                if snap {
                    *scale = snap_value(*scale, SNAP_SCALE_STEP);
                }
                if !scale.is_finite() {
                    // Un infinito por ratio desbordado se queda en el
                    // mínimo en vez de romper: el arrastre sigue vivo.
                    *scale = MIN_SCALE;
                }
                *scale = scale.max(MIN_SCALE);
            }
            Some(scales)
        };
        match self.handle {
            ScaleHandle::Axis(axis) => {
                let (ray_origin, ray_dir) = view.ray(cursor_px);
                let t = axis_param(ray_origin, ray_dir, self.start_global, self.axis_dir)?;
                let ratio = t / self.grab_param;
                if !ratio.is_finite() {
                    return None;
                }
                let mut scales = self.start_scale;
                scales[axis] = self.start_scale[axis] * ratio;
                finish(scales)
            }
            ScaleHandle::Uniform => {
                let radius = cursor_px.distance(self.center_px);
                let factor = 1.0 + (radius - self.grab_radius_px) / AXIS_LEN_PX;
                if !factor.is_finite() {
                    return None;
                }
                finish([
                    self.start_scale[0] * factor,
                    self.start_scale[1] * factor,
                    self.start_scale[2] * factor,
                ])
            }
        }
    }
}

/// Arrastre del gizmo en curso, de cualquier herramienta que arrastra
/// (Mover en la etapa 1, Rotar en la 2, Escalar en esta). Una sola
/// operación lógica por intervalo agarrar-soltar (D97/D98/D99).
#[derive(Debug, Clone, Copy)]
pub enum GizmoDrag {
    /// Arrastre de Mover.
    Move(MoveDrag),
    /// Arrastre de Rotar.
    Rotate(RotateDrag),
    /// Arrastre de Escalar.
    Scale(ScaleDrag),
}

impl GizmoDrag {
    /// Entidad del arrastre.
    pub fn entity(&self) -> Entity {
        match self {
            GizmoDrag::Move(drag) => drag.entity,
            GizmoDrag::Rotate(drag) => drag.entity,
            GizmoDrag::Scale(drag) => drag.entity,
        }
    }

    /// Eje activo para resaltar en el dibujo: `None` para la manija
    /// central de Escalar (se resalta ella misma, no un eje).
    pub fn active_axis(&self) -> Option<usize> {
        match self {
            GizmoDrag::Move(drag) => Some(drag.axis),
            GizmoDrag::Rotate(drag) => Some(drag.axis),
            GizmoDrag::Scale(drag) => match drag.handle {
                ScaleHandle::Axis(axis) => Some(axis),
                ScaleHandle::Uniform => None,
            },
        }
    }
}

// ── Gizmo 2D de UI (D130) ─────────────────────────────────────────────

/// Manija del gizmo 2D de una entidad UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gizmo2DHandle {
    /// Tirador central: mueve en los dos ejes.
    MoveFree,
    /// Flecha X (roja): mueve solo X.
    MoveX,
    /// Flecha Y (verde): mueve solo Y.
    MoveY,
    /// Borde derecho: ancho.
    ScaleX,
    /// Borde inferior: alto.
    ScaleY,
    /// Anillo: rotación.
    Rotate,
}

/// Rectángulo 2D en pantalla: píxeles de UI con origen arriba-izquierda,
/// el mismo espacio que `Transform2D` (Y hacia abajo).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gizmo2DRect {
    /// Centro.
    pub center: Vec2,
    /// Mitad del tamaño.
    pub half: Vec2,
    /// Rotación en grados.
    pub rotation: f32,
}

impl Gizmo2DRect {
    /// Punto local (en múltiplos de la mitad) al espacio 2D.
    pub fn point(&self, local: Vec2) -> Vec2 {
        self.center + rotate_2d(local, self.rotation)
    }
}

/// Gira un vector 2D `degrees` (Y hacia abajo, como `gn-scene`).
pub fn rotate_2d(point: Vec2, degrees: f32) -> Vec2 {
    let (sin, cos) = degrees.to_radians().sin_cos();
    Vec2::new(cos * point.x - sin * point.y, sin * point.x + cos * point.y)
}

/// Longitud en pantalla de los ejes del gizmo 2D (píxeles de UI).
pub const UI_AXIS_LEN_PX: f32 = 56.0;
/// Margen del anillo de rotación 2D por encima del rectángulo.
pub const UI_RING_MARGIN_PX: f32 = 22.0;
/// Tolerancia de agarre de las manijas 2D.
pub const UI_HIT_TOLERANCE_PX: f32 = 8.0;

/// Radio del anillo 2D de rotación.
pub fn gizmo2d_ring_radius(rect: &Gizmo2DRect) -> f32 {
    rect.half.x.max(rect.half.y) + UI_RING_MARGIN_PX
}

/// Manijas de una herramienta con su posición: en orden de prioridad del
/// hit-test (la central manda sobre los ejes).
pub fn gizmo2d_handles(rect: &Gizmo2DRect, tool: GizmoTool) -> Vec<(Gizmo2DHandle, Vec2)> {
    match tool {
        GizmoTool::Move => vec![
            (Gizmo2DHandle::MoveFree, rect.center),
            (
                Gizmo2DHandle::MoveX,
                rect.center + Vec2::new(UI_AXIS_LEN_PX, 0.0),
            ),
            (
                Gizmo2DHandle::MoveY,
                rect.center + Vec2::new(0.0, UI_AXIS_LEN_PX),
            ),
        ],
        GizmoTool::Scale => vec![
            (
                Gizmo2DHandle::ScaleX,
                rect.point(Vec2::new(rect.half.x, 0.0)),
            ),
            (
                Gizmo2DHandle::ScaleY,
                rect.point(Vec2::new(0.0, rect.half.y)),
            ),
        ],
        GizmoTool::Rotate => vec![(
            Gizmo2DHandle::Rotate,
            rect.center + Vec2::new(gizmo2d_ring_radius(rect), 0.0),
        )],
    }
}

/// Manija bajo el cursor (píxeles de UI) o `None`.
pub fn hit_gizmo2d(
    rect: &Gizmo2DRect,
    tool: GizmoTool,
    point: Vec2,
    tolerance: f32,
) -> Option<Gizmo2DHandle> {
    if tool == GizmoTool::Rotate {
        let radius = gizmo2d_ring_radius(rect);
        let distance = (point - rect.center).length();
        return ((distance - radius).abs() <= tolerance).then_some(Gizmo2DHandle::Rotate);
    }
    gizmo2d_handles(rect, tool)
        .into_iter()
        .find(|(_, position)| (point - *position).length() <= tolerance)
        .map(|(handle, _)| handle)
}

/// Aplica un arrastre a un `Transform2D`. `start_pointer` y `pointer` en
/// píxeles de UI; la rotación se mide alrededor de `center`.
pub fn drag_transform2d(
    start: &gn_scene::Transform2D,
    handle: Gizmo2DHandle,
    start_pointer: Vec2,
    pointer: Vec2,
    center: Vec2,
) -> gn_scene::Transform2D {
    let delta = pointer - start_pointer;
    let mut transform = *start;
    match handle {
        Gizmo2DHandle::MoveFree => transform.position += delta,
        Gizmo2DHandle::MoveX => transform.position.x += delta.x,
        Gizmo2DHandle::MoveY => transform.position.y += delta.y,
        Gizmo2DHandle::ScaleX => transform.size.x = (start.size.x + 2.0 * delta.x).max(1.0),
        Gizmo2DHandle::ScaleY => transform.size.y = (start.size.y + 2.0 * delta.y).max(1.0),
        Gizmo2DHandle::Rotate => {
            let from = start_pointer - center;
            let to = pointer - center;
            let angle = to.y.atan2(to.x) - from.y.atan2(from.x);
            transform.rotation = start.rotation + angle.to_degrees();
        }
    }
    transform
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

    fn quat_angle_degrees(a: Quat, b: Quat) -> f32 {
        let dot = (a.dot(b).abs()).clamp(0.0, 1.0);
        2.0 * dot.acos().to_degrees()
    }

    fn ring_cursor(view: &GizmoView, origin: Vec3, axis: usize, theta: f32) -> Vec2 {
        let (u, v) = ring_basis(axis_direction(axis).expect("eje válido"));
        view.project(origin + (u * theta.cos() + v * theta.sin()))
            .expect("punto del anillo delante de la cámara")
    }

    #[test]
    fn ring_segments_keep_constant_radius_and_collapse_edge_on() {
        let origin = Vec3::new(0.0, 0.5, 0.0);
        for camera in [
            Camera::new(Vec3::new(0.0, 2.0, 6.0), 0.0, -0.3),
            Camera::new(Vec3::new(0.0, 2.0, 60.0), 0.0, -0.3),
        ] {
            let view = test_view(&camera);
            let center = view.project(origin).expect("origen delante");
            let rings = view.ring_segments(origin);
            assert_eq!(rings.len(), 3);
            for ring in &rings {
                assert_eq!(ring.points.len(), RING_SAMPLES);
                let max_distance = ring
                    .points
                    .iter()
                    .map(|point| point.distance(center))
                    .fold(0.0f32, f32::max);
                assert!(
                    (max_distance - RING_RADIUS_PX).abs() < 1.0,
                    "eje {}: radio mayor {max_distance} px, no {RING_RADIUS_PX}",
                    ring.axis
                );
            }
        }

        // De canto (eje X perpendicular a la mirada): la elipse colapsa a
        // una línea horizontal por el centro, de 2·radio de punta a punta.
        let edge_on = test_view(&Camera::new(Vec3::new(0.0, 0.0, 6.0), 0.0, 0.0));
        let center = edge_on.project(origin).expect("origen delante");
        let rings = edge_on.ring_segments(origin);
        let x_ring = rings.iter().find(|ring| ring.axis == 0).expect("anillo X");
        assert!(
            x_ring.points.iter().all(|p| (p.x - center.x).abs() < 1e-3),
            "de canto el anillo X es una línea vertical"
        );
        let span = x_ring
            .points
            .iter()
            .map(|p| (p.y - center.y).abs())
            .fold(0.0f32, f32::max);
        assert!((span - RING_RADIUS_PX).abs() < 1.0, "semiextremo {span}");

        // De frente (eje X hacia la cámara): circunferencia completa.
        let face_on = test_view(&Camera::new(
            Vec3::new(6.0, 0.5, 0.0),
            -std::f32::consts::FRAC_PI_2,
            0.0,
        ));
        let center = face_on.project(origin).expect("origen delante");
        let rings = face_on.ring_segments(origin);
        let x_ring = rings.iter().find(|ring| ring.axis == 0).expect("anillo X");
        assert!(
            x_ring
                .points
                .iter()
                .all(|p| (p.distance(center) - RING_RADIUS_PX).abs() < 1.0),
            "de frente el anillo X es un círculo de radio {RING_RADIUS_PX}"
        );
    }

    #[test]
    fn hit_ring_finds_the_stroke_and_the_edge_on_line() {
        let origin = Vec3::new(0.0, 0.5, 0.0);
        let view = test_view(&Camera::new(Vec3::new(0.0, 2.0, 6.0), 0.0, -0.3));
        let rings = view.ring_segments(origin);
        let x_ring = rings.iter().find(|ring| ring.axis == 0).expect("anillo X");
        let on_ring = x_ring.points[10];
        assert_eq!(hit_ring(&rings, on_ring, HIT_TOLERANCE_PX), Some(0));
        assert_eq!(
            hit_ring(&rings, Vec2::new(5.0, 5.0), HIT_TOLERANCE_PX),
            None
        );

        // De canto: el trazo es la línea central y también se agarra.
        let edge_on = test_view(&Camera::new(Vec3::new(0.0, 0.0, 6.0), 0.0, 0.0));
        let center = edge_on.project(origin).expect("origen delante");
        let rings = edge_on.ring_segments(origin);
        let on_line = center + Vec2::new(0.0, RING_RADIUS_PX * 0.5);
        assert_eq!(hit_ring(&rings, on_line, HIT_TOLERANCE_PX), Some(0));
    }

    #[test]
    fn rotate_drag_has_no_jump_and_crosses_the_pole_continuously() {
        // Cámara descentrada en X: el anillo X no se ve de canto y manda
        // el método exacto del plano (el de canto va en su propio test).
        let view = test_view(&Camera::new(Vec3::new(1.5, 2.0, 6.0), 0.0, -0.3));
        let mut world = gn_scene::World::new();
        let entity = world.spawn();
        let origin = Vec3::new(0.0, 0.5, 0.0);
        // Partir de pitch 80° (casi en el polo) y girar +30° sobre X:
        // la orientación pasa por 90° sin saltos (cuaterniones, D98).
        let start = Quat::from_axis_angle(Vec3::X, 80f32.to_radians());
        let grab = ring_cursor(&view, origin, 0, 0.7);
        let drag = RotateDrag::begin(entity, 0, origin, start, &view, grab).expect("agarra");
        let at_grab = drag
            .target_quat(&view, grab, false)
            .expect("objetivo al agarrar");
        assert!(
            quat_angle_degrees(at_grab, start) < 0.1,
            "sin salto al agarrar: {at_grab:?} vs {start:?}"
        );
        for (extra_degrees, total_degrees) in [(10.0f32, 90.0f32), (20.0, 100.0), (30.0, 110.0)] {
            let cursor = ring_cursor(&view, origin, 0, 0.7 + extra_degrees.to_radians());
            let target = drag.target_quat(&view, cursor, false).expect("objetivo");
            let expected = Quat::from_axis_angle(Vec3::X, total_degrees.to_radians());
            assert!(
                quat_angle_degrees(target, expected) < 0.1,
                "+{extra_degrees}° debe dar {total_degrees}° continuos: {target:?}"
            );
        }
    }

    #[test]
    fn rotate_drag_wraps_angle_and_snaps_to_fifteen_degrees() {
        let view = test_view(&Camera::new(Vec3::new(1.5, 2.0, 6.0), 0.0, -0.3));
        let mut world = gn_scene::World::new();
        let entity = world.spawn();
        let origin = Vec3::new(0.0, 0.5, 0.0);
        let start = Quat::IDENTITY;

        // De 170° a -170° son +20° cruzando el ±180, no -340°.
        let grab = ring_cursor(&view, origin, 0, 170f32.to_radians());
        let drag = RotateDrag::begin(entity, 0, origin, start, &view, grab).expect("agarra");
        let cursor = ring_cursor(&view, origin, 0, -170f32.to_radians());
        let target = drag.target_quat(&view, cursor, false).expect("objetivo");
        let expected = Quat::from_axis_angle(Vec3::X, 20f32.to_radians());
        assert!(
            quat_angle_degrees(target, expected) < 0.1,
            "wrap: {target:?}"
        );

        // Snap: 37° se ajusta a 30° con Ctrl, y es exacto sin Ctrl.
        let grab = ring_cursor(&view, origin, 0, 0.0);
        let drag = RotateDrag::begin(entity, 0, origin, start, &view, grab).expect("agarra");
        let cursor = ring_cursor(&view, origin, 0, 37f32.to_radians());
        let snapped = drag.target_quat(&view, cursor, true).expect("objetivo");
        let angle = quat_angle_degrees(snapped, start);
        assert!((angle - 30.0).abs() < 0.5, "snap a 30°: {angle}");
        let unsnapped = drag.target_quat(&view, cursor, false).expect("objetivo");
        let angle = quat_angle_degrees(unsnapped, start);
        assert!((angle - 37.0).abs() < 0.5, "sin snap 37°: {angle}");
    }

    #[test]
    fn rotate_drag_edge_on_fallback_still_rotates() {
        // Cámara demo centrada (x=0): el anillo X se ve de canto y el
        // rayo va paralelo a su plano. El respaldo de pantalla debe
        // agarrar y girar al arrastrar a lo largo de la línea.
        let view = test_view(&Camera::new(Vec3::new(0.0, 2.0, 6.0), 0.0, -0.3));
        let mut world = gn_scene::World::new();
        let entity = world.spawn();
        let origin = Vec3::new(0.0, 0.5, 0.0);
        let rings = view.ring_segments(origin);
        let x_ring = rings.iter().find(|ring| ring.axis == 0).expect("anillo X");
        let bottom = x_ring
            .points
            .iter()
            .copied()
            .max_by(|a, b| a.y.partial_cmp(&b.y).expect("y finita"))
            .expect("punto inferior");
        let drag = RotateDrag::begin(entity, 0, origin, Quat::IDENTITY, &view, bottom)
            .expect("agarra de canto por el respaldo");
        let at_grab = drag
            .target_quat(&view, bottom, false)
            .expect("objetivo al agarrar");
        assert!(
            quat_angle_degrees(at_grab, Quat::IDENTITY) < 0.1,
            "sin salto al agarrar de canto: {at_grab:?}"
        );
        let moved = drag
            .target_quat(&view, bottom + Vec2::new(0.0, -30.0), false)
            .expect("objetivo tras arrastrar");
        let angle = quat_angle_degrees(moved, Quat::IDENTITY);
        assert!(
            angle > 3.0 && angle.is_finite(),
            "arrastrar a lo largo de la línea debe girar: {angle}°"
        );
    }

    fn spawn_entity() -> (gn_scene::World, Entity) {
        let mut world = gn_scene::World::new();
        let entity = world.spawn();
        (world, entity)
    }

    #[test]
    fn scale_axis_ratio_has_no_jump_clamps_and_recovers() {
        let view = test_view(&Camera::new(Vec3::new(0.0, 2.0, 6.0), 0.0, -0.3));
        let (_, entity) = spawn_entity();
        let origin = Vec3::new(0.0, 0.5, 0.0);
        let axes = [Vec3::X, Vec3::Y, Vec3::Z];
        let grab = view.project(origin + Vec3::X).expect("punto de agarre");
        let drag = ScaleDrag::begin(
            entity,
            ScaleHandle::Axis(0),
            origin,
            axes,
            [2.0, 1.0, 1.0],
            &view,
            grab,
        )
        .expect("agarra la manija X");
        let at_grab = drag
            .target_scales(&view, grab, false)
            .expect("objetivo al agarrar");
        assert!(
            (at_grab[0] - 2.0).abs() < 1e-2 && at_grab[1] == 1.0 && at_grab[2] == 1.0,
            "sin salto: {at_grab:?}"
        );

        let doubled_px = view.project(origin + Vec3::X * 2.0).expect("punto del eje");
        let doubled = drag
            .target_scales(&view, doubled_px, false)
            .expect("objetivo");
        assert!(
            (doubled[0] - 4.0).abs() < 1e-2,
            "ratio 2 desde 2.0: {doubled:?}"
        );
        assert_eq!([doubled[1], doubled[2]], [1.0, 1.0], "solo cambia X");

        // Más allá del cero: se queda en el mínimo y al volver responde ya.
        let behind_px = view.project(origin - Vec3::X).expect("tras el origen");
        let clamped = drag
            .target_scales(&view, behind_px, false)
            .expect("objetivo");
        assert_eq!(clamped[0], MIN_SCALE, "clamp al mínimo válido: {clamped:?}");
        let recovered = drag
            .target_scales(&view, doubled_px, false)
            .expect("objetivo");
        assert!(
            (recovered[0] - 4.0).abs() < 1e-2,
            "recupera al instante: {recovered:?}"
        );
    }

    #[test]
    fn scale_snap_and_uniform_center_handle() {
        let view = test_view(&Camera::new(Vec3::new(0.0, 2.0, 6.0), 0.0, -0.3));
        let (_, entity) = spawn_entity();
        let origin = Vec3::new(0.0, 0.5, 0.0);
        let axes = [Vec3::X, Vec3::Y, Vec3::Z];
        let center = view.project(origin).expect("centro");

        // Snap 0.1 sobre el valor resultante del eje.
        let grab = view.project(origin + Vec3::X).expect("agarre");
        let drag = ScaleDrag::begin(
            entity,
            ScaleHandle::Axis(0),
            origin,
            axes,
            [1.0, 1.0, 1.0],
            &view,
            grab,
        )
        .expect("agarra");
        let cursor = view
            .project(origin + Vec3::X * 1.37)
            .expect("punto del eje");
        let snapped = drag.target_scales(&view, cursor, true).expect("objetivo");
        assert!(
            (snapped[0] - 1.4).abs() < 1e-3,
            "1.37 ajusta a 1.4: {snapped:?}"
        );

        // Central: sin salto, uniforme ×2 alejando 80 px, clamp y recuperación.
        let drag = ScaleDrag::begin(
            entity,
            ScaleHandle::Uniform,
            origin,
            axes,
            [1.0, 2.0, 3.0],
            &view,
            center + Vec2::new(80.0, 0.0),
        )
        .expect("agarra el centro");
        let at_grab = drag
            .target_scales(&view, center + Vec2::new(80.0, 0.0), false)
            .expect("objetivo al agarrar");
        assert_eq!(at_grab, [1.0, 2.0, 3.0], "sin salto en la central");
        let doubled = drag
            .target_scales(&view, center + Vec2::new(160.0, 0.0), false)
            .expect("objetivo");
        assert!(
            (doubled[0] - 2.0).abs() < 1e-3
                && (doubled[1] - 4.0).abs() < 1e-3
                && (doubled[2] - 6.0).abs() < 1e-3,
            "uniforme ×2: {doubled:?}"
        );
        let clamped = drag.target_scales(&view, center, false).expect("objetivo");
        assert_eq!(clamped, [MIN_SCALE, MIN_SCALE, MIN_SCALE], "clamp uniforme");
        let recovered = drag
            .target_scales(&view, center + Vec2::new(160.0, 0.0), false)
            .expect("objetivo");
        assert!((recovered[0] - 2.0).abs() < 1e-3, "recupera: {recovered:?}");
    }

    #[test]
    fn scale_handles_follow_the_local_axes_of_a_rotated_entity() {
        let view = test_view(&Camera::new(Vec3::new(0.0, 2.0, 6.0), 0.0, -0.3));
        let (_, entity) = spawn_entity();
        let origin = Vec3::new(0.0, 0.5, 0.0);
        // Objeto rotado 90° en Y: su X local apunta a -Z en el mundo.
        let axes = [Vec3::NEG_Z, Vec3::Y, Vec3::X];
        let grab = view.project(origin + axes[0]).expect("agarre");
        let drag = ScaleDrag::begin(
            entity,
            ScaleHandle::Axis(0),
            origin,
            axes,
            [1.0, 1.0, 1.0],
            &view,
            grab,
        )
        .expect("agarra");
        let cursor = view.project(origin + axes[0] * 2.0).expect("punto del eje");
        let target = drag.target_scales(&view, cursor, false).expect("objetivo");
        assert!(
            (target[0] - 2.0).abs() < 1e-2 && target[1] == 1.0 && target[2] == 1.0,
            "escalar la X local con el objeto rotado: {target:?}"
        );
    }

    #[test]
    fn local_axes_global_include_parent_rotation_and_scale() {
        let mut world = gn_scene::World::new();
        let parent = world.spawn();
        world
            .insert(
                parent,
                gn_scene::Transform {
                    rotation: Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
                    scale: Vec3::new(2.0, 1.0, 1.0),
                    ..Default::default()
                },
            )
            .unwrap();
        let child = world.spawn();
        world.insert(child, gn_scene::Transform::default()).unwrap();
        world.set_parent(child, parent).unwrap();
        world.propagate();

        let axes = local_axes_global(&world, child).expect("ejes locales globales");
        // X local del hijo: Ry(90°)·(2,0,0) normalizada = -Z.
        assert!(
            axes[0].distance(Vec3::NEG_Z) < 1e-4,
            "X local: {:?}",
            axes[0]
        );
        assert!(axes[1].distance(Vec3::Y) < 1e-4, "Y local: {:?}", axes[1]);
        assert!(axes[2].distance(Vec3::X) < 1e-4, "Z local: {:?}", axes[2]);
    }

    #[test]
    fn scale_drag_rejects_parallel_rays_and_nan_cursors() {
        let view = test_view(&Camera::new(Vec3::ZERO, 0.0, 0.0));
        let (_, entity) = spawn_entity();
        let origin = Vec3::new(0.0, 0.0, -3.0);
        let axes = [Vec3::X, Vec3::Y, Vec3::Z];
        // Rayo central paralelo al eje Z: la manija Z no agarra ahí.
        let center = view.project(origin).expect("centro");
        assert!(
            ScaleDrag::begin(
                entity,
                ScaleHandle::Axis(2),
                origin,
                axes,
                [1.0, 1.0, 1.0],
                &view,
                center
            )
            .is_none(),
            "rayo paralelo al eje no agarra"
        );
        // Cursor NaN: ningún objetivo, el arrastre no rompe nada.
        let grab = view.project(origin + Vec3::X).expect("agarre");
        let drag = ScaleDrag::begin(
            entity,
            ScaleHandle::Axis(0),
            origin,
            axes,
            [1.0, 1.0, 1.0],
            &view,
            grab,
        )
        .expect("agarra");
        assert_eq!(
            drag.target_scales(&view, Vec2::new(f32::NAN, 0.0), false),
            None
        );
        let uniform = ScaleDrag::begin(
            entity,
            ScaleHandle::Uniform,
            origin,
            axes,
            [1.0, 1.0, 1.0],
            &view,
            center,
        )
        .expect("agarra el centro");
        assert_eq!(
            uniform.target_scales(&view, Vec2::new(f32::NAN, f32::NAN), false),
            None
        );
    }

    #[test]
    fn light_marker_projects_position_and_arrow_with_constant_length() {
        let origin = Vec3::new(0.0, 0.5, 0.0);
        let direction = Vec3::new(0.4, -1.0, 0.3).normalize();
        for camera in [
            Camera::new(Vec3::new(0.0, 2.0, 6.0), 0.0, -0.3),
            Camera::new(Vec3::new(0.0, 2.0, 60.0), 0.0, -0.3),
        ] {
            let view = test_view(&camera);
            let marker = view.light_marker(origin, direction).expect("marcador");
            let center = view.project(origin).expect("origen delante");
            assert!(
                (marker.center - center).length() < 1e-3,
                "el centro es la posición proyectada: {:?} vs {center:?}",
                marker.center
            );
            let len = marker.center.distance(marker.arrow_end);
            assert!(
                (len - LIGHT_MARKER_ARROW_LEN_PX).abs() < 1e-3,
                "la flecha mide {len} px, no {LIGHT_MARKER_ARROW_LEN_PX}"
            );
            let head = view.project(origin + direction).expect("punta delante");
            let toward_head = (head - center).normalize();
            let toward_end = (marker.arrow_end - center).normalize();
            assert!(
                toward_head.dot(toward_end) > 0.999,
                "la flecha apunta hacia donde apunta la luz: {toward_end:?}"
            );
        }
    }

    #[test]
    fn light_marker_arrow_follows_the_global_direction() {
        let view = test_view(&Camera::new(Vec3::new(0.0, 2.0, 6.0), 0.0, -0.3));
        let origin = Vec3::new(0.0, 1.0, 0.0);
        let forward = view
            .light_marker(origin, Vec3::NEG_Z)
            .expect("hacia -Z (a la cámara, en profundidad)");
        let left = view.light_marker(origin, Vec3::NEG_X).expect("hacia -X");
        assert!(
            left.arrow_end.x < left.center.x - 10.0,
            "-X en pantalla va a la izquierda: {:?} -> {:?}",
            left.center,
            left.arrow_end
        );
        assert_ne!(
            forward.arrow_end, left.arrow_end,
            "rotar la luz mueve la flecha"
        );
        // Tras la cámara no hay marcador.
        assert!(
            view.light_marker(Vec3::new(0.0, 1.0, 20.0), Vec3::NEG_Z)
                .is_none(),
            "la luz detrás de la cámara no se pinta"
        );
    }

    /// 5e cierre (casos límite): en el plano de la cámara o detrás no
    /// hay marcador (la proyección devuelve None con profundidad
    /// <= 0); muy lejos el marcador sigue siendo finito y de longitud
    /// constante; una dirección degenerada (cero) deja el disco sin
    /// flecha, sin NaN. Sin marcador no hay nada que dibujar ni agarrar.
    #[test]
    fn light_marker_absent_on_or_behind_the_camera_plane_and_finite_far_away() {
        let camera_pos = Vec3::new(0.0, 2.0, 6.0);
        let view = test_view(&Camera::new(camera_pos, 0.0, -0.3));

        assert!(
            view.light_marker(Vec3::new(0.0, 1.0, 20.0), Vec3::NEG_Z)
                .is_none(),
            "detrás de la cámara: sin marcador"
        );
        assert!(
            view.light_marker(Vec3::new(2.0, 2.0, 6.0), Vec3::NEG_Z)
                .is_none(),
            "justo en el plano de la cámara (profundidad 0 a la derecha): sin marcador"
        );
        assert!(
            view.light_marker(camera_pos, Vec3::NEG_Z).is_none(),
            "exactamente en la posición de la cámara: sin marcador"
        );

        let far = view
            .light_marker(
                Vec3::new(0.0, 0.0, -1000.0),
                Vec3::new(0.4, -1.0, 0.3).normalize(),
            )
            .expect("muy lejos delante sí hay marcador");
        assert!(
            far.center.x.is_finite()
                && far.center.y.is_finite()
                && far.arrow_end.x.is_finite()
                && far.arrow_end.y.is_finite(),
            "lejos: coordenadas finitas, sin NaN: {far:?}"
        );
        let len = far.center.distance(far.arrow_end);
        assert!(
            (len - LIGHT_MARKER_ARROW_LEN_PX).abs() < 1e-3,
            "lejos la flecha sigue midiendo {LIGHT_MARKER_ARROW_LEN_PX} px: {len}"
        );

        let degenerate = view
            .light_marker(Vec3::new(0.0, 1.0, 0.0), Vec3::ZERO)
            .expect("dirección cero: solo el disco");
        assert_eq!(
            degenerate.arrow_end, degenerate.center,
            "sin dirección útil la flecha colapsa al centro"
        );
        assert!(
            degenerate.center.x.is_finite() && degenerate.center.y.is_finite(),
            "sin NaN con dirección cero: {degenerate:?}"
        );
    }

    #[test]
    fn hit_light_marker_covers_disc_and_arrow_shaft() {
        let marker = LightMarker {
            center: Vec2::new(100.0, 100.0),
            arrow_end: Vec2::new(148.0, 100.0),
            kind: LightKind::Directional,
        };
        assert!(
            hit_light_marker(&marker, Vec2::new(100.0, 100.0)),
            "el centro"
        );
        assert!(
            hit_light_marker(
                &marker,
                Vec2::new(100.0, 100.0 + LIGHT_MARKER_HIT_RADIUS_PX - 1.0)
            ),
            "el disco con margen"
        );
        assert!(
            hit_light_marker(&marker, Vec2::new(140.0, 103.0)),
            "el vástago"
        );
        assert!(
            hit_light_marker(&marker, Vec2::new(148.0, 100.0)),
            "la punta"
        );
        assert!(
            !hit_light_marker(&marker, Vec2::new(100.0, 130.0)),
            "fuera del disco"
        );
        assert!(
            !hit_light_marker(&marker, Vec2::new(180.0, 100.0)),
            "más allá de la punta"
        );
    }

    #[test]
    fn light_markers_follow_the_global_transform_of_a_child_light() {
        let mut world = gn_scene::World::new();
        let parent = world.spawn();
        world
            .insert(
                parent,
                gn_scene::Transform {
                    translation: Vec3::new(1.0, 0.0, 0.0),
                    rotation: Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
                    ..Default::default()
                },
            )
            .unwrap();
        let light = world.spawn();
        world
            .insert(
                light,
                gn_scene::Transform {
                    translation: Vec3::new(0.0, 0.0, 2.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world.insert(light, gn_scene::Light::default()).unwrap();
        world.set_parent(light, parent).unwrap();
        world.propagate();

        // Global: Ry(90°) sobre (0,0,2) es (2,0,0); con la traslación
        // del padre, la luz queda en (3,0,0) y su -Z global es -X.
        let view = test_view(&Camera::new(Vec3::new(0.0, 2.0, 6.0), 0.0, -0.3));
        let markers = light_markers(&world, &view);
        assert_eq!(markers.len(), 1, "solo la luz tiene marcador");
        assert_eq!(markers[0].0, light);
        let expected_center = view.project(Vec3::new(3.0, 0.0, 0.0)).expect("delante");
        assert!(
            (markers[0].1.center - expected_center).length() < 1e-3,
            "el centro sigue a la posición global: {:?} vs {expected_center:?}",
            markers[0].1.center
        );
        assert!(
            markers[0].1.arrow_end.x < markers[0].1.center.x - 10.0,
            "la flecha sigue a la dirección global (-X): {:?}",
            markers[0].1
        );
    }

    /// Cada tipo de luz tiene su forma en pantalla: cono del foco,
    /// cuadrado del área y rayos del punto; el hit-test agarra lo que se
    /// dibuja.
    #[test]
    fn light_marker_shapes_differ_by_kind() {
        let base = LightMarker {
            center: Vec2::new(100.0, 100.0),
            arrow_end: Vec2::new(100.0, 52.0),
            kind: LightKind::Spot,
        };
        let cone = base.spot_cone();
        assert_eq!(cone[0], base.center, "el ápice del cono está en el centro");
        let base_center = (cone[1] + cone[2]) / 2.0;
        assert!(
            ((base_center - base.center).length() - SPOT_CONE_LEN_PX).abs() < 1e-3,
            "la base del cono está a {SPOT_CONE_LEN_PX} px"
        );
        assert!(
            (cone[1] - cone[2]).dot(base.screen_dir()).abs() < 1e-3,
            "la base es perpendicular a la dirección"
        );
        assert!(
            hit_light_marker(&base, cone[1]),
            "la arista del cono se agarra"
        );

        let area = LightMarker {
            kind: LightKind::Area,
            ..base
        };
        let square = area.area_square();
        assert_eq!(square[0].x, area.center.x - AREA_MARKER_HALF_PX);
        assert_eq!(square[2].y, area.center.y + AREA_MARKER_HALF_PX);
        assert!(
            hit_light_marker(&area, square[1]),
            "la esquina del cuadrado se agarra"
        );
        assert!(
            !hit_light_marker(&area, area.center + Vec2::new(30.0, 30.0)),
            "lejos del cuadrado no"
        );

        let point = LightMarker {
            kind: LightKind::Point,
            ..base
        };
        for (from, to) in point.point_rays() {
            assert!(
                from.distance(point.center) >= LIGHT_MARKER_RADIUS_PX,
                "los rayos nacen fuera del disco"
            );
            assert!(((to - from).length() - POINT_RAY_LEN_PX).abs() < 1e-3);
        }
        assert!(
            !hit_light_marker(&point, point.center + Vec2::new(0.0, -20.0)),
            "la luz de punto no tiene flecha ni cono que agarrar"
        );
    }

    /// D130: prioridad de manijas, hit del anillo y arrastre 2D (mover,
    /// escalar, rotar).
    #[test]
    fn gizmo2d_hit_priority_and_drag_math() {
        let rect = Gizmo2DRect {
            center: Vec2::new(100.0, 100.0),
            half: Vec2::new(50.0, 20.0),
            rotation: 0.0,
        };
        assert_eq!(
            hit_gizmo2d(&rect, GizmoTool::Move, rect.center, UI_HIT_TOLERANCE_PX),
            Some(Gizmo2DHandle::MoveFree),
            "la manija central manda"
        );
        assert_eq!(
            hit_gizmo2d(
                &rect,
                GizmoTool::Move,
                Vec2::new(100.0 + UI_AXIS_LEN_PX, 100.0),
                UI_HIT_TOLERANCE_PX
            ),
            Some(Gizmo2DHandle::MoveX)
        );
        assert_eq!(
            hit_gizmo2d(
                &rect,
                GizmoTool::Scale,
                rect.point(Vec2::new(50.0, 0.0)),
                UI_HIT_TOLERANCE_PX
            ),
            Some(Gizmo2DHandle::ScaleX)
        );
        let ring = rect.center + Vec2::new(gizmo2d_ring_radius(&rect), 0.0);
        assert_eq!(
            hit_gizmo2d(&rect, GizmoTool::Rotate, ring, UI_HIT_TOLERANCE_PX),
            Some(Gizmo2DHandle::Rotate)
        );

        let start = gn_scene::Transform2D::default();
        assert_eq!(
            drag_transform2d(
                &start,
                Gizmo2DHandle::MoveFree,
                Vec2::ZERO,
                Vec2::new(5.0, -3.0),
                Vec2::ZERO
            )
            .position,
            Vec2::new(5.0, -3.0)
        );
        assert_eq!(
            drag_transform2d(
                &start,
                Gizmo2DHandle::ScaleX,
                Vec2::ZERO,
                Vec2::new(10.0, 0.0),
                Vec2::ZERO
            )
            .size,
            Vec2::new(120.0, 40.0)
        );
        // De (r,0) a (0,r): +90 grados (Y hacia abajo).
        let rotated = drag_transform2d(
            &start,
            Gizmo2DHandle::Rotate,
            Vec2::new(10.0, 0.0),
            Vec2::new(0.0, 10.0),
            Vec2::ZERO,
        );
        assert!((rotated.rotation - 90.0).abs() < 1e-4, "{rotated:?}");
    }
}
