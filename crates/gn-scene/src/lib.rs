//! Escena y ECS (hito 3a).
//!
//! `World` envuelve `hecs` y **ningún tipo de `hecs` aparece en la API pública**
//! (D44): `Entity` es un newtype propio sobre un `u32` y se mantiene el mapeo
//! interno a/desde `hecs::Entity`. Los componentes son structs simples.
//!
//! Jerarquía: `Parent`/`Children`, `set_parent`/`remove_parent` con rechazo de
//! ciclos y auto-parentesco, `despawn` recursivo y propagación de
//! `GlobalTransform = padre * local` en orden topológico (iterativo hasta
//! estabilizar; recalcular todo cada frame es aceptable, deuda conocida).

use std::{any::TypeId, collections::HashMap, fmt};

use gn_core::store::{Handle, MaterialTag, MeshTag};
use gn_math::{Mat3, Mat4, Quat, Vec2, Vec3, Vec4};
use hecs::Entity as HecsEntity;
use serde::{Deserialize, Serialize};

mod scene_file;

pub use scene_file::{
    CameraPose, EntityFile, LightFile, MeshSource, SCENE_VERSION, SceneFile, TextureMapping,
    TextureSource, TextureWrapMode,
};

/// Identificador de entidad propio (no expone `hecs`): índice + generación.
/// Un handle viejo (generación distinta) es inválido tras reutilizar su índice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Entity {
    index: u32,
    generation: u32,
}

impl Entity {
    /// Índice interno de la entidad: el id que se guarda en `.zen` y que
    /// usa el editor como identidad (los scripts lo ven como número).
    pub fn index(self) -> u32 {
        self.index
    }
}

/// Transformación local (traducción, rotación, escala).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform {
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}

impl Default for Transform {
    fn default() -> Self {
        Self {
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        }
    }
}

impl Transform {
    /// Matriz local a partir de escala, rotación y traslación.
    pub fn matrix(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(self.scale, self.rotation, self.translation)
    }
}

/// Matriz global calculada (mundo).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlobalTransform(pub Mat4);

/// Presencia de una UI (Fase 1 del sistema de UI, D127).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UiPresence {
    /// HUD o interfaz de pantalla: vive en el plano XY de la pantalla.
    #[default]
    Incidental,
    /// Interfaz en el mundo 3D: puede elegir plano y anclarse a un padre 3D.
    Diegetic,
}

/// Plano 2D sobre el que se dibuja una UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UiPlane {
    /// Ejes X e Y (pantalla). Único válido con [`UiPresence::Incidental`].
    #[default]
    Xy,
    /// Ejes X y Z (suelo).
    Xz,
    /// Ejes Z e Y (pared lateral).
    Zy,
}

impl UiPlane {
    /// Normal del plano en espacio 3D (eje que no pertenece al plano).
    pub fn normal(self) -> Vec3 {
        match self {
            UiPlane::Xy => Vec3::Z,
            UiPlane::Xz => Vec3::Y,
            UiPlane::Zy => Vec3::X,
        }
    }

    /// Ejes (u, v) del plano en espacio 3D (columna mayor primero).
    pub fn axes(self) -> (Vec3, Vec3) {
        match self {
            UiPlane::Xy => (Vec3::X, Vec3::Y),
            UiPlane::Xz => (Vec3::X, Vec3::Z),
            UiPlane::Zy => (Vec3::Z, Vec3::Y),
        }
    }
}

impl UiPlane {
    /// Plano efectivo según la presencia: una UI incidental siempre es XY.
    pub fn effective(self, presence: UiPresence) -> Self {
        match presence {
            UiPresence::Incidental => UiPlane::Xy,
            UiPresence::Diegetic => self,
        }
    }
}

/// Punto de anclaje normalizado (0.0..1.0) dentro del contenedor (D133).
/// `(0,0)` es la esquina superior izquierda y `(1,1)` la inferior derecha.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UiAnchor(pub Vec2);

impl UiAnchor {
    pub const TOP_LEFT: Self = Self(Vec2::new(0.0, 0.0));
    pub const TOP_CENTER: Self = Self(Vec2::new(0.5, 0.0));
    pub const TOP_RIGHT: Self = Self(Vec2::new(1.0, 0.0));
    pub const CENTER_LEFT: Self = Self(Vec2::new(0.0, 0.5));
    pub const CENTER: Self = Self(Vec2::new(0.5, 0.5));
    pub const CENTER_RIGHT: Self = Self(Vec2::new(1.0, 0.5));
    pub const BOTTOM_LEFT: Self = Self(Vec2::new(0.0, 1.0));
    pub const BOTTOM_CENTER: Self = Self(Vec2::new(0.5, 1.0));
    pub const BOTTOM_RIGHT: Self = Self(Vec2::new(1.0, 1.0));

    /// Nombre canónico del ancla, si coincide con uno predefinido.
    pub fn name(self) -> Option<&'static str> {
        let p = self.0;
        let close = |a: f32, b: f32| (a - b).abs() < 1e-5;
        Some(if close(p.x, 0.0) && close(p.y, 0.0) {
            "top_left"
        } else if close(p.x, 0.5) && close(p.y, 0.0) {
            "top_center"
        } else if close(p.x, 1.0) && close(p.y, 0.0) {
            "top_right"
        } else if close(p.x, 0.0) && close(p.y, 0.5) {
            "center_left"
        } else if close(p.x, 0.5) && close(p.y, 0.5) {
            "center"
        } else if close(p.x, 1.0) && close(p.y, 0.5) {
            "center_right"
        } else if close(p.x, 0.0) && close(p.y, 1.0) {
            "bottom_left"
        } else if close(p.x, 0.5) && close(p.y, 1.0) {
            "bottom_center"
        } else if close(p.x, 1.0) && close(p.y, 1.0) {
            "bottom_right"
        } else {
            return None;
        })
    }

    /// Parsea un nombre canónico de ancla.
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "top_left" => Self::TOP_LEFT,
            "top_center" => Self::TOP_CENTER,
            "top_right" => Self::TOP_RIGHT,
            "center_left" => Self::CENTER_LEFT,
            "center" => Self::CENTER,
            "center_right" => Self::CENTER_RIGHT,
            "bottom_left" => Self::BOTTOM_LEFT,
            "bottom_center" => Self::BOTTOM_CENTER,
            "bottom_right" => Self::BOTTOM_RIGHT,
            _ => return None,
        })
    }

    /// Crea un ancla a partir de componentes normalizados (0.0..1.0).
    pub fn from_xy(x: f32, y: f32) -> Self {
        Self(Vec2::new(x.clamp(0.0, 1.0), y.clamp(0.0, 1.0)))
    }
}

impl Default for UiAnchor {
    fn default() -> Self {
        Self::TOP_LEFT
    }
}

/// Acoplamiento de una UI a su contenedor (D133).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UiDock {
    /// Sin acoplamiento: la posición se resuelve por ancla.
    #[default]
    None,
    /// Borde superior: estira el ancho al contenedor.
    Top,
    /// Borde inferior: estira el ancho al contenedor.
    Bottom,
    /// Borde izquierdo: estira el alto al contenedor.
    Left,
    /// Borde derecho: estira el alto al contenedor.
    Right,
    /// Rellena el contenedor completo.
    Fill,
}

impl UiDock {
    /// Nombre canónico para Lua/serialización.
    pub fn as_str(self) -> &'static str {
        match self {
            UiDock::None => "none",
            UiDock::Top => "top",
            UiDock::Bottom => "bottom",
            UiDock::Left => "left",
            UiDock::Right => "right",
            UiDock::Fill => "fill",
        }
    }

    /// Parsea el nombre canónico.
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "none" => UiDock::None,
            "top" => UiDock::Top,
            "bottom" => UiDock::Bottom,
            "left" => UiDock::Left,
            "right" => UiDock::Right,
            "fill" => UiDock::Fill,
            _ => return None,
        })
    }
}

/// Componente UI: presencia y capa de dibujo macro. Es exclusivo con los
/// componentes espaciales 3D (Transform, Mesh, Collider, Physics, Light,
/// Camera): una entidad es 2D o 3D, nunca las dos.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ui {
    pub presence: UiPresence,
    /// Capa de dibujo: 1 es la base y los números mayores se dibujan encima.
    pub layer: u32,
    /// ¿Se previsualiza en el Viewport del editor (D131)? No afecta al Modo
    /// Play ni al runtime: solo a la vista de edición y a la selección 2D.
    pub show_in_viewport: bool,
    /// Ancla normalizada dentro del contenedor (D133).
    pub anchor: UiAnchor,
    /// Acoplamiento al contenedor (D133).
    pub dock: UiDock,
    /// ¿Participa en la navegación por Tab/Shift+Tab? (D133)
    pub tab_stop: bool,
    /// Orden explícito de navegación por teclado (D133).
    pub tab_index: i32,
    /// ¿Recorta visualmente y en hit-testing a sus hijos UI? (D134)
    pub clip_children: bool,
}

impl Ui {
    /// Capa mínima válida.
    pub const MIN_LAYER: u32 = 1;

    /// UI con presencia y capa dadas, normalizadas (capa >= 1 y plano XY
    /// forzado si es incidental).
    pub fn new(presence: UiPresence, layer: u32) -> Self {
        Self {
            presence,
            layer: layer.max(Self::MIN_LAYER),
            show_in_viewport: true,
            anchor: UiAnchor::default(),
            dock: UiDock::default(),
            tab_stop: false,
            tab_index: 0,
            clip_children: false,
        }
    }
}

impl Default for Ui {
    fn default() -> Self {
        Self {
            presence: UiPresence::Incidental,
            layer: Self::MIN_LAYER,
            show_in_viewport: true,
            anchor: UiAnchor::default(),
            dock: UiDock::default(),
            tab_stop: false,
            tab_index: 0,
            clip_children: false,
        }
    }
}

/// Transformación 2D local de una entidad UI: posición, tamaño, rotación
/// (un solo eje, en grados) y plano de dibujo.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform2D {
    pub position: Vec2,
    /// Componente Z de la posición (metros) para UI diegética.
    pub position_z: f32,
    /// Tamaño del rectángulo en unidades 2D.
    pub size: Vec2,
    /// Rotación en grados sobre el eje normal al plano (UI incidental).
    pub rotation: f32,
    /// Rotación 3D en grados Euler (rx, ry, rz) para UI diegética.
    pub rotation_3d: [f32; 3],
    pub plane: UiPlane,
}

impl Default for Transform2D {
    fn default() -> Self {
        Self {
            position: Vec2::ZERO,
            position_z: 0.0,
            size: Vec2::new(100.0, 40.0),
            rotation: 0.0,
            rotation_3d: [0.0; 3],
            plane: UiPlane::Xy,
        }
    }
}

/// Transformación 2D global calculada: posición y rotación acumuladas y el
/// punto de anclaje 3D cuando una UI diegética cuelga de una entidad 3D.
///
/// `position` es la **esquina superior izquierda** del rectángulo resuelto
/// (origen de la entidad 2D); el rect se dibuja desde ahí hacia la derecha y
/// abajo y se gira alrededor de su centro (D130/D133).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlobalTransform2D {
    pub position: Vec2,
    pub rotation: f32,
    /// Posición mundial del padre 3D como punto de anclaje (cero si no hay).
    pub anchor: Vec3,
    /// Tamaño resuelto tras aplicar `dock`/layout (D133).
    pub size: Vec2,
    /// Matriz lineal mundial del padre 3D (rotación + escala) que se aplica
    /// a los ejes del plano para que el panel gire y escale con su padre.
    /// Identidad si no hay padre 3D (o si el padre es UI).
    pub basis: Mat3,
}

impl Default for GlobalTransform2D {
    fn default() -> Self {
        Self {
            position: Vec2::ZERO,
            rotation: 0.0,
            anchor: Vec3::ZERO,
            size: Vec2::new(100.0, 40.0),
            basis: Mat3::IDENTITY,
        }
    }
}

impl GlobalTransform2D {
    /// Centro del rectángulo resuelto: esquina superior izquierda más la
    /// mitad girada por la rotación. Es el punto de dibujo, hit-test y
    /// pivote de rotación.
    pub fn rect_center(&self) -> Vec2 {
        self.position + rotate_2d(self.size * 0.5, self.rotation)
    }
}

/// Gira un vector 2D `degrees` grados (Y hacia abajo, la convención de la UI).
pub fn rotate_2d(point: Vec2, degrees: f32) -> Vec2 {
    let (sin, cos) = degrees.to_radians().sin_cos();
    Vec2::new(cos * point.x - sin * point.y, sin * point.x + cos * point.y)
}

/// Resuelve posición y tamaño de un rectángulo UI dentro de un contenedor
/// según ancla y dock (D133). `container` es el tamaño del contenedor; si
/// alguno de sus ejes no es positivo, no se aplica layout responsivo y se
/// devuelve la posición/tamaño locales sin cambios.
pub fn resolve_ui_layout(
    local_position: Vec2,
    local_size: Vec2,
    anchor: UiAnchor,
    dock: UiDock,
    container: Vec2,
) -> (Vec2, Vec2) {
    if container.x <= 0.0 || container.y <= 0.0 {
        return (local_position, local_size);
    }
    let size = match dock {
        UiDock::None => local_size,
        UiDock::Top | UiDock::Bottom => Vec2::new(container.x, local_size.y),
        UiDock::Left | UiDock::Right => Vec2::new(local_size.x, container.y),
        UiDock::Fill => container,
    };
    let position = match dock {
        UiDock::None => container * anchor.0 - size * anchor.0 + local_position,
        UiDock::Top => Vec2::new(0.0, local_position.y),
        UiDock::Bottom => Vec2::new(0.0, container.y - size.y + local_position.y),
        UiDock::Left => Vec2::new(local_position.x, 0.0),
        UiDock::Right => Vec2::new(container.x - size.x + local_position.x, 0.0),
        UiDock::Fill => Vec2::ZERO,
    };
    (position, size)
}

/// Referencia al padre.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Parent(pub Entity);

/// Corrección opcional de emparentado (matriz padre-inversa): la global
/// se compone como `global del padre · parent_inverse · local`. La pone
/// el editor solo cuando conservar la matriz global de un hijo no cabe
/// en un Transform TRS (cizalladura) y se retira al reemparentar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ParentInverse(pub Mat4);

/// Lista de hijos.
#[derive(Debug, Clone, PartialEq)]
pub struct Children(pub Vec<Entity>);

/// Renderizador de malla: handles generacionales (índice + generación) a la
/// malla y al material. Un slot reutilizado ya no puede aliasarse en silencio:
/// `Store::get` devuelve `None` para un handle de generación anterior (D55).
/// Los marcadores viven en `gn-core`, así que `gn-scene` no depende de
/// `gn-rhi` ni de Vulkan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeshRenderer {
    pub mesh: Handle<MeshTag>,
    pub material: Handle<MaterialTag>,
}

/// Tipo de luz del componente [`Light`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LightKind {
    /// Luz infinita (sol): sin atenuación, dirección = -Z global.
    #[default]
    Directional,
    /// Luz de punto: emite en todas direcciones desde su posición.
    Point,
    /// Luz focal (spot): cono alrededor del -Z global.
    Spot,
    /// Luz de cuadrado (área): emite desde un cuadrado en su plano local.
    Area,
}

impl LightKind {
    /// Nombre corto estable (el que se guarda en `.zen` y usa la API).
    pub fn as_str(self) -> &'static str {
        match self {
            LightKind::Directional => "directional",
            LightKind::Point => "point",
            LightKind::Spot => "spot",
            LightKind::Area => "area",
        }
    }

    /// Tipo por su nombre corto (`"point"`...); `None` si no se reconoce.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "directional" => Some(LightKind::Directional),
            "point" => Some(LightKind::Point),
            "spot" => Some(LightKind::Spot),
            "area" => Some(LightKind::Area),
            _ => None,
        }
    }
}

/// Luz del mundo: tipo, color lineal e intensidad.
///
/// - Direccional: la dirección de propagación es el -Z local (D59).
/// - Punto, foco y área: se usan la posición global y un alcance (`range`).
/// - Foco: el cono se abre alrededor del -Z local, entre `inner_angle` y
///   `outer_angle` (grados).
/// - Área: cuadrado de lado `size` en el plano XY local.
///
/// Con varias luces (4e, D105) cada una ilumina por su cuenta y se suman;
/// `casts_shadow` marca candidatas y la regla determinista de cuál
/// proyecta sombra vive en el renderer (direccionales, puntos, focos y
/// áreas hasta el máximo de mapas; las demás iluminan sin sombra).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Light {
    pub kind: LightKind,
    pub color: [f32; 3],
    pub intensity: f32,
    /// Alcance en unidades del mundo (punto, foco y área).
    pub range: f32,
    /// Ángulo interior del cono del foco (grados, luz plena).
    pub inner_angle: f32,
    /// Ángulo exterior del cono del foco (grados, donde se apaga).
    pub outer_angle: f32,
    /// Lado del cuadrado de la luz de área.
    pub size: f32,
    /// ¿Puede proyectar sombra? Por defecto `true` (como la única luz
    /// de antes de 4e). Si hay varias marcadas, manda la primera.
    pub casts_shadow: bool,
}

impl Default for Light {
    fn default() -> Self {
        Self {
            kind: LightKind::Directional,
            color: [1.0, 1.0, 1.0],
            intensity: 1.0,
            range: 10.0,
            inner_angle: 30.0,
            outer_angle: 45.0,
            size: 1.0,
            casts_shadow: true,
        }
    }
}

impl Light {
    /// Luz de un tipo con valores pensados para verse al crearla: la
    /// direccional mantiene la intensidad clásica (1) y las de punto,
    /// foco y área usan atenuación inversa al cuadrado (intensidad 10).
    pub fn of_kind(kind: LightKind) -> Self {
        Self {
            kind,
            intensity: match kind {
                LightKind::Directional => 1.0,
                LightKind::Point | LightKind::Spot | LightKind::Area => 10.0,
            },
            ..Self::default()
        }
    }
}

/// Proyección del componente cámara.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CameraProjection {
    /// Perspectiva con campo de visión vertical en grados.
    Perspective { fov_degrees: f32 },
    /// Ortográfica con la altura visible del mundo.
    Orthographic { size: f32 },
}

/// Forma de un `Collider`. La forma sigue a la primitiva visual de la
/// entidad (cubo 1x1x1, esfera de diámetro 1, cápsula de 0.5 de diámetro y
/// 1 de alto, malla de la entidad): el tamaño real sale de multiplicarla
/// por la escala del Transform, sin campos redundantes de radio, alto o
/// tamaño.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ColliderShape {
    /// Caja: cubo unitario.
    #[default]
    Box,
    /// Esfera: diámetro unitario (escalada por eje puede ser un elipsoide).
    Sphere,
    /// Cápsula: la misma forma que la primitiva visual (diámetro 0.5 y alto
    /// total 1.0 con escala 1) y eje vertical.
    Capsule,
    /// Malla de la entidad (trimesh o envolvente convexa de sus vértices).
    Mesh,
    /// Plano finito: quad acotado en su plano local Y=0 (normal +Y),
    /// escalable en X y Z con el Transform. En Rapier es una losa fina:
    /// funciona en cuerpos estáticos, dinámicos y cinemáticos.
    Plane,
}

/// Componente Collider (forma de colisión): sin `Physics`, la entidad es
/// un obstáculo estático fijo. Exige `Transform`; no va con luz ni
/// cámara. Lleva además una transformación LOCAL propia (desplazamiento,
/// rotación y escala respecto a la entidad) para centrar o ajustar la
/// colisión sin tocar la malla visual.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Collider {
    pub shape: ColliderShape,
    pub friction: f32,
    /// Rebote: 0 = no rebota, 1 = rebote perfecto.
    pub restitution: f32,
    /// Disparador: detecta solapamiento sin bloquear el paso.
    pub is_trigger: bool,
    /// Desplazamiento local respecto al Transform de la entidad.
    pub offset: Vec3,
    /// Rotación local en grados Euler `[X, Y, Z]` (orden YXZ, como el
    /// Inspector del Transform).
    pub rotation: [f32; 3],
    /// Multiplicador de tamaño local de la colisión.
    pub scale: Vec3,
    /// Margen de vacío alrededor del collider: distancia mínima a la que
    /// otro collider puede acercarse sin tocarse realmente. Por defecto 0.1.
    pub contact_offset: f32,
}

impl Default for Collider {
    fn default() -> Self {
        Self {
            shape: ColliderShape::Box,
            friction: 0.5,
            restitution: 0.0,
            is_trigger: false,
            offset: Vec3::ZERO,
            rotation: [0.0; 3],
            scale: Vec3::ONE,
            contact_offset: 0.01,
        }
    }
}

impl Collider {
    /// Radio de la primitiva visual de la cápsula (`gn-rhi::capsule_mesh`
    /// se genera con estos valores): 0.25 con escala 1, o sea 0.5 de
    /// diámetro. Fuente única para la malla visual, Rapier y el wireframe.
    pub const CAPSULE_RADIUS: f32 = 0.25;
    /// Semialtura del cilindro de la cápsula: alto total
    /// `2 * (CAPSULE_RADIUS + CAPSULE_HALF_HEIGHT)` = 1.0 con escala 1.
    pub const CAPSULE_HALF_HEIGHT: f32 = 0.25;

    /// Rotación local como cuaternión (grados Euler YXZ, el mismo
    /// formato que muestra el Inspector).
    pub fn local_rotation(&self) -> Quat {
        Quat::from_euler(
            gn_math::EulerRot::YXZ,
            self.rotation[1].to_radians(),
            self.rotation[0].to_radians(),
            self.rotation[2].to_radians(),
        )
    }

    /// Matriz local de la colisión respecto a la entidad (offset,
    /// rotación y escala del Collider).
    pub fn local_matrix(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(self.scale, self.local_rotation(), self.offset)
    }

    /// Escala métrica de la forma (1.0 = 1 metro): la del propio
    /// Collider, sin la escala de la entidad. Excepción: la forma Malla,
    /// cuyos vértices son los del modelo visual, que sí lleva la escala
    /// global de la entidad.
    pub fn effective_scale(&self, entity_global_scale: Vec3) -> Vec3 {
        match self.shape {
            ColliderShape::Mesh => entity_global_scale * self.scale,
            _ => self.scale,
        }
    }

    /// Matriz de dibujo del contorno en espacio mundo: rotación y
    /// traslación de la entidad, offset en metros rotado por ella (sin
    /// escalar) y rotación y escala métrica del collider.
    pub fn wireframe_matrix(&self, entity_global: Mat4) -> Mat4 {
        let (entity_scale, entity_rotation, entity_translation) =
            entity_global.to_scale_rotation_translation();
        Mat4::from_rotation_translation(entity_rotation, entity_translation)
            * Mat4::from_translation(self.offset)
            * Mat4::from_quat(self.local_rotation())
            * Mat4::from_scale(self.effective_scale(entity_scale))
    }
}

/// Tipo de cuerpo rígido del componente `Physics`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BodyType {
    /// Lo mueve la simulación (gravedad, choques).
    #[default]
    Dynamic,
    /// Nunca se mueve: paredes y suelo.
    Static,
    /// Lo mueve el juego (scripts) y empuja a los demás sin recibir.
    Kinematic,
}

/// Componente Physics (dinámica del cuerpo rígido): acompaña a un
/// `Collider` y exige `Transform`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Physics {
    pub body_type: BodyType,
    /// Masa en kg (mínimo 0.01).
    pub mass: f32,
    pub use_gravity: bool,
    /// ¿Pueden empujarlo otros cuerpos? Si no (y es Dynamic), no lo mueve
    /// ningún contacto en ningún eje: solo la gravedad lo mueve (D116); la
    /// velocidad que le ponga un script sí lo mueve (excepción documentada).
    pub pushable: bool,
    /// Bloqueo de rotación por eje: X, Y, Z.
    pub freeze_rotation: [bool; 3],
}

impl Default for Physics {
    fn default() -> Self {
        Self {
            body_type: BodyType::Dynamic,
            mass: 1.0,
            use_gravity: true,
            pushable: false,
            freeze_rotation: [false; 3],
        }
    }
}

/// Componente cámara: cómo ve la escena su entidad. La posición y la
/// orientación vienen del `Transform` (la escala se ignora). Es
/// exclusivo con malla, textura y luz.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraComponent {
    pub projection: CameraProjection,
    /// Plano cercano de recorte.
    pub near: f32,
    /// Plano lejano de recorte.
    pub far: f32,
    /// ¿Marcada como cámara principal? Con varias, manda la primera
    /// marcada; sin ninguna, la primera con Transform.
    pub is_main: bool,
}

impl Default for CameraComponent {
    fn default() -> Self {
        Self {
            projection: CameraProjection::Perspective { fov_degrees: 60.0 },
            near: 0.1,
            far: 1000.0,
            is_main: false,
        }
    }
}

impl CameraComponent {
    /// Matriz vista-proyección para `aspect` a partir de la matriz
    /// global de la entidad (la vista es su inversa sin escala).
    ///
    /// Reverse-Z de Vulkan (near→1, far→0) en la convención única del
    /// motor (D47, NDC Y-up y profundidad [0,1]): se usan las
    /// proyecciones de glam con los planos de recorte intercambiados,
    /// que es exactamente el mapeo inverso de profundidad (sin escribir
    /// matrices propias).
    pub fn view_projection(&self, global: &Mat4, aspect: f32) -> Mat4 {
        let (view, projection) = self.view_and_projection(global, aspect);
        projection * view
    }

    /// Vista y proyección por separado (el renderer las usa en su UBO de
    /// cámara): la vista es la inversa sin escala de `global`.
    pub fn view_and_projection(&self, global: &Mat4, aspect: f32) -> (Mat4, Mat4) {
        let (_, rotation, translation) = global.to_scale_rotation_translation();
        let view = Mat4::from_rotation_translation(rotation, translation).inverse();
        let near = self.near.max(1e-4);
        let far = self.far.max(near + 1e-4);
        let aspect = aspect.max(1e-4);
        let projection = match self.projection {
            CameraProjection::Perspective { fov_degrees } => {
                gn_math::camera::rh::proj::directx::perspective(
                    fov_degrees.clamp(10.0, 150.0).to_radians(),
                    aspect,
                    far,
                    near,
                )
            }
            CameraProjection::Orthographic { size } => {
                let half_height = size.max(0.01) * 0.5;
                let half_width = half_height * aspect;
                gn_math::camera::rh::proj::directx::orthographic(
                    -half_width,
                    half_width,
                    -half_height,
                    half_height,
                    far,
                    near,
                )
            }
        };
        (view, projection)
    }

    /// Desproyecta un punto del cursor (píxeles físicos dentro del viewport)
    /// al rayo mundial (origen en la posición de la cámara, dirección
    /// normalizada) usando la inversa de `view_proj`. El viewport se da en
    /// píxeles (`width`, `height`); `aspect = width/height`.
    pub fn ray_from_screen(&self, cursor_px: Vec2, viewport_size: Vec2) -> (Vec3, Vec3) {
        self.ray_from_screen_with_global(cursor_px, viewport_size, &Mat4::IDENTITY)
    }

    /// Variante que recibe la matriz global de la cámara (se usa para obtener
    /// su traslación/rotación; la escala se ignora).
    pub fn ray_from_screen_with_global(
        &self,
        cursor_px: Vec2,
        viewport_size: Vec2,
        camera_global: &Mat4,
    ) -> (Vec3, Vec3) {
        let width = viewport_size.x.max(1.0);
        let height = viewport_size.y.max(1.0);
        let aspect = width / height;
        let global = if camera_global == &Mat4::IDENTITY {
            camera_global
        } else {
            camera_global
        };
        let (view, projection) = self.view_and_projection(global, aspect);
        let view_proj = projection * view;
        let inv = view_proj.inverse();
        let ndc_x = (cursor_px.x / width) * 2.0 - 1.0;
        let ndc_y = 1.0 - 2.0 * (cursor_px.y / height);
        // Punto cercano del rayo en NDC (reverse-Z: z=1 cerca).
        let near = inv * Vec4::new(ndc_x, ndc_y, 1.0, 1.0);
        let near = if near.w.abs() > 1e-8 {
            near.truncate() / near.w
        } else {
            near.truncate()
        };
        let (_, _, translation) = global.to_scale_rotation_translation();
        let dir = (near - translation).normalize_or_zero();
        (translation, dir)
    }

    /// Alias de [`Self::ray_from_screen_with_global`].
    pub fn ray_from_cursor(
        &self,
        cursor_px: Vec2,
        viewport_size: Vec2,
        camera_global: &Mat4,
    ) -> (Vec3, Vec3) {
        self.ray_from_screen_with_global(cursor_px, viewport_size, camera_global)
    }

    /// Alias de [`Self::ray_from_screen_with_global`].
    pub fn screen_ray(
        &self,
        cursor_px: Vec2,
        viewport_size: Vec2,
        camera_global: &Mat4,
    ) -> (Vec3, Vec3) {
        self.ray_from_screen_with_global(cursor_px, viewport_size, camera_global)
    }

    /// Alias de [`Self::ray_from_screen_with_global`].
    pub fn cursor_ray(
        &self,
        cursor_px: Vec2,
        viewport_size: Vec2,
        camera_global: &Mat4,
    ) -> (Vec3, Vec3) {
        self.ray_from_screen_with_global(cursor_px, viewport_size, camera_global)
    }
}

/// Qué propiedades del `Transform` tienen sentido para una entidad
/// según sus componentes (5e): la posición y la rotación casi siempre;
/// la escala no para una luz direccional (una luz no tiene tamaño, el
/// brillo va en la intensidad). Es la única fuente de esa regla: el
/// Inspector no pinta la fila de Escala de una luz y el gizmo no dibuja
/// manijas de escala para ella, consultando ambos esta estructura. Un
/// componente nuevo sin tamaño (mañana, la cámara) añadirá aquí su caso.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransformProperties {
    pub position: bool,
    pub rotation: bool,
    pub scale: bool,
}

/// Luz resuelta del mundo: tipo, geometría en espacio mundo y aspecto.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LightData {
    pub kind: LightKind,
    /// Dirección de propagación en mundo (direccional y foco).
    pub direction: [f32; 3],
    /// Posición en mundo (punto, foco y área).
    pub position: [f32; 3],
    pub color: [f32; 3],
    pub intensity: f32,
    pub range: f32,
    pub inner_angle: f32,
    pub outer_angle: f32,
    pub size: f32,
    /// ¿Está marcada para proyectar sombra? (4e, D105; la regla de
    /// cuál luz sombrea de verdad vive en el renderer).
    pub casts_shadow: bool,
}
/// Referencia CPU Lambert (lineal): albedo * (ambient + color*intensity*max(0,dot(N,-L))).
pub fn lambert(
    normal: [f32; 3],
    light_dir: [f32; 3],
    albedo: [f32; 3],
    ambient: f32,
    color: [f32; 3],
    intensity: f32,
) -> [f32; 3] {
    let n = Vec3::from(normal).normalize_or_zero();
    let l = Vec3::from(light_dir).normalize_or_zero();
    let ndotl = n.dot(-l).max(0.0);
    let mut out = [0.0f32; 3];
    for i in 0..3 {
        out[i] = albedo[i] * (ambient + color[i] * intensity * ndotl);
    }
    out
}

/// Decide el motivo de redibujado ante un cambio de escena (D59/4a.3).
/// `model_event`: Some(true)=cargado, Some(false)=descargado.
pub fn scene_change_reason(
    prev_light: Option<LightData>,
    new_light: Option<LightData>,
    model_event: Option<bool>,
) -> Option<gn_core::redraw::RedrawReason> {
    if prev_light != new_light || model_event.is_some() {
        Some(gn_core::redraw::RedrawReason::SceneChanged)
    } else {
        None
    }
}
/// Matriz normal 3x3 (inversa traspuesta) del modelo, para escala no uniforme.
pub fn normal_matrix(model: Mat4) -> Mat4 {
    let upper = Mat4::from_cols(
        model.x_axis.truncate().extend(0.0),
        model.y_axis.truncate().extend(0.0),
        model.z_axis.truncate().extend(0.0),
        Vec3::ZERO.extend(1.0),
    );
    upper.inverse().transpose()
}
/// Nombre legible.
#[derive(Debug, Clone, PartialEq)]
pub struct Name(pub String);

/// Parte «sufijo numérico» de un nombre ya tomado: para «Plano 2» es
/// («Plano», 2, forma « espacio ») y para «Jugador (2)» es
/// («Jugador», 2, forma « paréntesis »). `None` si el nombre no termina
/// en un número.
fn numbered_suffix(base: &str) -> Option<(String, u32, bool)> {
    let trimmed = base.trim_end();
    if let Some(open) = trimmed.rfind(" (") {
        let number = trimmed[open + 2..].trim_end_matches(')').trim();
        if let Ok(n) = number.parse::<u32>() {
            return Some((trimmed[..open].trim_end().to_string(), n, true));
        }
    }
    if let Some(space) = trimmed.rfind(' ') {
        if let Ok(n) = trimmed[space + 1..].parse::<u32>() {
            return Some((trimmed[..space].trim_end().to_string(), n, false));
        }
    }
    None
}

/// Genera el siguiente nombre único para una copia a partir de `base`
/// (D140), consultando `is_taken` (el mundo y las copias ya generadas
/// cuentan). Si `base` está libre se devuelve tal cual; si no:
/// - base con sufijo numérico («Plano 2») → «Plano 3», «Plano 4»…;
/// - base nominal sin número («Jugador») → «Jugador (2)», «Jugador (3)»….
pub fn unique_name(base: &str, is_taken: impl for<'a> Fn(&'a str) -> bool) -> String {
    if !is_taken(base) {
        return base.to_string();
    }
    if let Some((stem, number, paren)) = numbered_suffix(base) {
        let mut next = number + 1;
        loop {
            let candidate = if paren {
                format!("{stem} ({next})")
            } else {
                format!("{stem} {next}")
            };
            if !is_taken(&candidate) {
                return candidate;
            }
            next += 1;
        }
    }
    let mut next = 2u32;
    loop {
        let candidate = format!("{base} ({next})");
        if !is_taken(&candidate) {
            return candidate;
        }
        next += 1;
    }
}

/// Rectángulo 2D que participa en el hit-test de UI, con su orden de dibujo.
///
/// `position` es el centro del rectángulo (pivote de la rotación) en el
/// espacio 2D de su plano; `order` es el índice en el recorrido jerárquico de
/// dibujo (mayor = dibujado después = encima).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UiHitRect {
    pub entity: Entity,
    pub position: Vec2,
    pub size: Vec2,
    /// Rotación en grados sobre la normal del plano.
    pub rotation: f32,
    /// Capa macro: mayor se dibuja encima.
    pub layer: u32,
    /// Desempate dentro de la capa por orden jerárquico.
    pub order: u32,
    /// ¿Se dibuja?
    pub visible: bool,
    /// ¿Acepta eventos?
    pub enabled: bool,
    /// Rectángulo de recorte heredado de un padre con `clip_children`
    /// (min, max en el mismo espacio). `None` = sin recorte (D134).
    pub clip_rect: Option<(Vec2, Vec2)>,
}

impl UiHitRect {
    /// ¿El punto cae dentro del rectángulo rotado?
    pub fn contains(&self, point: Vec2) -> bool {
        if self.size.x <= 0.0 || self.size.y <= 0.0 {
            return false;
        }
        // Se lleva el punto al espacio local girando -rotation.
        let (sin, cos) = (-self.rotation).to_radians().sin_cos();
        let local = point - self.position;
        let rotated = Vec2::new(cos * local.x - sin * local.y, sin * local.x + cos * local.y);
        let inside = rotated.x.abs() <= self.size.x * 0.5 && rotated.y.abs() <= self.size.y * 0.5;
        if !inside {
            return false;
        }
        if let Some((min, max)) = self.clip_rect {
            return point.x >= min.x && point.y >= min.y && point.x <= max.x && point.y <= max.y;
        }
        true
    }
}

/// Entidad que recibe el puntero en `point`: la de capa mayor y, a igual
/// capa, la dibujada después (orden jerárquico). Ignora las invisibles o
/// deshabilitadas (D128).
pub fn hit_test_ui(rects: &[UiHitRect], point: Vec2) -> Option<Entity> {
    rects
        .iter()
        .filter(|rect| rect.visible && rect.enabled && rect.contains(point))
        .max_by_key(|rect| (rect.layer, rect.order))
        .map(|rect| rect.entity)
}

/// Evento de ratón de UI generado por [`UiInputState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiInputEvent {
    /// El cursor entró en la entidad.
    HoverEnter(Entity),
    /// El cursor salió de la entidad.
    HoverExit(Entity),
    /// Clic izquierdo pulsado dentro.
    Pressed(Entity),
    /// Clic izquierdo soltado (en la entidad que lo recibió).
    Released(Entity),
    /// Pulsado y soltado dentro de la misma entidad.
    Click(Entity),
}

/// Estado de la interacción de ratón con la UI entre frames: qué elemento
/// está bajo el cursor y cuál recibió la pulsación. La tubería es inversa a
/// la del dibujo (D128): el elemento superior consume el evento.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UiInputState {
    hovered: Option<Entity>,
    pressed: Option<Entity>,
}

impl UiInputState {
    /// Elemento bajo el cursor en el último frame.
    pub fn hovered(&self) -> Option<Entity> {
        self.hovered
    }

    /// Elemento que recibió la última pulsación sin soltar.
    pub fn pressed(&self) -> Option<Entity> {
        self.pressed
    }

    /// Procesa un frame de ratón y devuelve los eventos en orden de entrega.
    ///
    /// `cursor` es la posición en el espacio 2D (None si el cursor salió de
    /// la ventana); `left_down` es el estado del botón y `left_pressed`/
    /// `left_released` sus flancos. Los rectángulos vienen en orden de dibujo.
    pub fn update(
        &mut self,
        rects: &[UiHitRect],
        cursor: Option<Vec2>,
        left_down: bool,
        left_pressed: bool,
        left_released: bool,
    ) -> Vec<UiInputEvent> {
        let hovered = cursor.and_then(|point| hit_test_ui(rects, point));
        let mut events = Vec::new();
        if hovered != self.hovered {
            if let Some(previous) = self.hovered {
                events.push(UiInputEvent::HoverExit(previous));
            }
            if let Some(current) = hovered {
                events.push(UiInputEvent::HoverEnter(current));
            }
            self.hovered = hovered;
        }
        if left_pressed && let Some(entity) = hovered {
            events.push(UiInputEvent::Pressed(entity));
            self.pressed = Some(entity);
        }
        if left_released && let Some(entity) = self.pressed.take() {
            events.push(UiInputEvent::Released(entity));
            if hovered == Some(entity) {
                events.push(UiInputEvent::Click(entity));
            }
        }
        // El botón manda: si ya no está pulsado, no hay pulsación pendiente.
        if !left_down && !left_released {
            self.pressed = None;
        }
        events
    }
}

/// Marca de Carpeta (Folder): entidad solo organizativa, sin componentes
/// espaciales ni de dibujo. Sus hijos conservan sus coordenadas de mundo
/// (una carpeta es transparente en la propagación, igual que una entidad
/// sin `Transform`). En el archivo `.zen` viaja como `is_folder` y su
/// color como `folder_color`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Folder {
    /// Color del icono en la Jerarquía: vacío = estándar de carpeta; un
    /// nombre de [`Folder::PALETTE`] ("blue"...) o "#RRGGBB".
    pub color: String,
}

impl Folder {
    /// Paleta rápida de la Jerarquía: nombre clave (lo que se guarda en
    /// `.zen`) y su RGB.
    pub const PALETTE: [(&'static str, [u8; 3]); 9] = [
        ("red", [229, 72, 77]),
        ("orange", [245, 148, 62]),
        ("yellow", [240, 200, 80]),
        ("green", [74, 200, 110]),
        ("cyan", [64, 200, 214]),
        ("blue", [90, 150, 245]),
        ("purple", [170, 120, 240]),
        ("pink", [240, 120, 190]),
        ("gray", [160, 160, 160]),
    ];

    /// Color RGB del icono: traduce tanto un nombre de la paleta como un
    /// código "#RRGGBB" (con o sin mayúsculas). `None` si está vacío o es
    /// inválido: entonces se usa el color estándar de carpeta.
    pub fn resolve_folder_color(&self) -> Option<[u8; 3]> {
        if let Some((_, rgb)) = Self::PALETTE.iter().find(|(name, _)| *name == self.color) {
            return Some(*rgb);
        }
        let hex = self.color.strip_prefix('#')?;
        if hex.len() != 6 || !hex.chars().all(|character| character.is_ascii_hexdigit()) {
            return None;
        }
        let channel = |index: usize| u8::from_str_radix(&hex[index..index + 2], 16).ok();
        Some([channel(0)?, channel(2)?, channel(4)?])
    }
}

/// Valor de una variable pública de un script Lua: solo los tipos simples
/// que el Inspector sabe editar (number, boolean y string).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ScriptVarValue {
    Number(f64),
    Boolean(bool),
    String(String),
}

/// Un componente Script: ruta relativa del archivo `.lua` y los valores
/// personalizados de sus variables públicas (lo que se guarda en `.zen`
/// como `"path"` y `"vars"`). Una entidad puede tener varios.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ScriptEntry {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub path: String,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub vars: std::collections::BTreeMap<String, ScriptVarValue>,
}

/// Lista de componentes Script de una entidad, en orden (múltiples por
/// entidad, sin límite: `hecs` solo admite un componente por tipo).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Scripts(pub Vec<ScriptEntry>);

/// Errores de escena.
#[derive(Debug, Clone, PartialEq)]
pub enum SceneError {
    /// Se intentó crear un ciclo o auto-parentesco.
    Cycle,
    /// La entidad no existe.
    MissingEntity,
    /// El handle pertenece a una generación anterior (índice reutilizado).
    StaleEntity,
    /// El archivo de escena no es válido (JSON roto, versión desconocida,
    /// ids duplicados, padre inexistente...). El texto dice qué se esperaba.
    Malformed(String),
    /// Se intentó mezclar componentes espaciales 2D (UI, Transform2D) con
    /// exclusivos 3D (Transform, Mesh, Collider, Physics, luz o cámara).
    IncompatibleSpatial,
}

impl fmt::Display for SceneError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SceneError::Cycle => {
                write!(
                    f,
                    "no se puede emparentar: crearía un ciclo o auto-parentesco"
                )
            }
            SceneError::MissingEntity => write!(f, "la entidad no existe en el mundo"),
            SceneError::StaleEntity => write!(
                f,
                "el handle de entidad es de una generación anterior (su índice fue reutilizado)"
            ),
            SceneError::Malformed(reason) => {
                write!(f, "archivo de escena no válido: {reason}")
            }
            SceneError::IncompatibleSpatial => write!(
                f,
                "una entidad no puede mezclar componentes espaciales 2D (UI, Transform2D) con 3D (Transform, Mesh, Collider, Physics, luz o cámara)"
            ),
        }
    }
}

impl std::error::Error for SceneError {}

/// ¿El tipo es un componente espacial 2D (UI o Transform2D)?
fn is_spatial_2d<T: 'static>() -> bool {
    let id = TypeId::of::<T>();
    id == TypeId::of::<Ui>() || id == TypeId::of::<Transform2D>()
}

/// ¿El tipo es un componente exclusivo del espacio 3D? Transform, malla
/// (renderer, fuente y textura), Collider, Physics, luz y cámara (D127).
fn is_spatial_3d<T: 'static>() -> bool {
    let id = TypeId::of::<T>();
    id == TypeId::of::<Transform>()
        || id == TypeId::of::<MeshRenderer>()
        || id == TypeId::of::<MeshSource>()
        || id == TypeId::of::<TextureSource>()
        || id == TypeId::of::<Collider>()
        || id == TypeId::of::<Physics>()
        || id == TypeId::of::<Light>()
        || id == TypeId::of::<CameraComponent>()
}

/// Mundo de escena que envuelve `hecs`.
pub struct World {
    inner: hecs::World,
    to_hecs: HashMap<u32, HecsEntity>,
    to_id: HashMap<HecsEntity, u32>,
    /// Generación actual por índice (se incrementa al liberar el índice).
    generations: Vec<u32>,
    /// Índices libres para reutilizar.
    free: Vec<u32>,
    next: u32,
    /// Tamaño del viewport/ventana usado para resolver anchor/dock (D133).
    ui_viewport: Vec2,
}

impl Default for World {
    fn default() -> Self {
        Self::new()
    }
}

impl World {
    pub fn new() -> Self {
        Self {
            inner: hecs::World::new(),
            to_hecs: HashMap::new(),
            to_id: HashMap::new(),
            generations: Vec::new(),
            free: Vec::new(),
            next: 0,
            ui_viewport: Vec2::ZERO,
        }
    }

    /// Fija el tamaño del viewport/ventana para resolver layout UI (D133).
    /// Un tamaño no positivo desactiva la resolución de anchor/dock.
    pub fn set_ui_viewport(&mut self, width: f32, height: f32) {
        let next = Vec2::new(width, height);
        if self.ui_viewport != next {
            self.ui_viewport = next;
            self.propagate_2d();
        }
    }

    /// Tamaño del viewport/ventana usado por el layout UI.
    pub fn ui_viewport(&self) -> Vec2 {
        self.ui_viewport
    }

    /// Traduce un `Entity` a `hecs::Entity`, validando la generación.
    fn he(&self, e: Entity) -> Result<HecsEntity, SceneError> {
        let Some(&generation) = self.generations.get(e.index as usize) else {
            return Err(SceneError::MissingEntity);
        };
        if generation != e.generation {
            return Err(SceneError::StaleEntity);
        }
        self.to_hecs
            .get(&e.index)
            .copied()
            .ok_or(SceneError::MissingEntity)
    }

    /// Reserva un índice de entidad (reutilizando libres) para un handle nuevo.
    fn allocate_index(&mut self) -> u32 {
        if let Some(index) = self.free.pop() {
            index
        } else {
            let index = self.next;
            self.next += 1;
            self.generations.push(0);
            index
        }
    }

    /// Ata un handle de `hecs` a su índice propio y devuelve la entidad.
    fn bind(&mut self, index: u32, handle: HecsEntity) -> Entity {
        self.to_hecs.insert(index, handle);
        self.to_id.insert(handle, index);
        Entity {
            index,
            generation: self.generations[index as usize],
        }
    }

    /// Crea una entidad con `Transform` y `GlobalTransform` por defecto.
    pub fn spawn(&mut self) -> Entity {
        let index = self.allocate_index();
        let handle = self.inner.spawn((
            Transform::default(),
            GlobalTransform(Mat4::IDENTITY),
            Children(Vec::new()),
            Name(String::new()),
        ));
        self.bind(index, handle)
    }

    /// Crea una entidad SIN `Transform` (ni `GlobalTransform`), sin malla
    /// ni luz: la «entidad vacía» del editor. Conserva el nombre y la
    /// lista de hijos internos que la Jerarquía necesita.
    pub fn spawn_empty(&mut self) -> Entity {
        let index = self.allocate_index();
        let handle = self
            .inner
            .spawn((Children(Vec::new()), Name(String::new())));
        self.bind(index, handle)
    }

    /// Crea una Carpeta (Folder) organizativa con nombre: ni Transform,
    /// ni malla, ni luz, ni cámara, ni collider, ni física. Solo agrupa.
    pub fn spawn_folder(&mut self, name: impl Into<String>) -> Entity {
        let entity = self.spawn_empty();
        let _ = self.insert(entity, Name(name.into()));
        let _ = self.insert(entity, Folder::default());
        entity
    }

    /// ¿Es la entidad una Carpeta de organización?
    pub fn is_folder(&self, entity: Entity) -> bool {
        self.he(entity)
            .is_ok_and(|handle| self.inner.get::<&Folder>(handle).is_ok())
    }

    /// La carpeta de la entidad (con su color), si es una carpeta.
    pub fn folder_of(&self, entity: Entity) -> Option<Folder> {
        let handle = self.he(entity).ok()?;
        self.inner
            .get::<&Folder>(handle)
            .ok()
            .map(|folder| (*folder).clone())
    }

    /// Color guardado de la carpeta ("" si no tiene), si es una carpeta.
    pub fn folder_color_of(&self, entity: Entity) -> Option<String> {
        self.folder_of(entity).map(|folder| folder.color)
    }

    /// Color RGB resuelto del icono de la carpeta, si tiene uno válido.
    pub fn resolve_folder_color(&self, entity: Entity) -> Option<[u8; 3]> {
        self.folder_of(entity)?.resolve_folder_color()
    }

    /// Inserta o reemplaza un componente.
    ///
    /// Rechaza con [`SceneError::IncompatibleSpatial`] mezclar componentes
    /// espaciales 2D (UI, Transform2D) con 3D (Transform, malla, Collider,
    /// Physics, luz o cámara). Tras insertar UI/Transform2D normaliza sus
    /// valores (capa >= 1, plano XY si la UI es incidental), crea su
    /// `GlobalTransform2D` y recalcula las globales 2D.
    pub fn insert<T: hecs::Component>(
        &mut self,
        e: Entity,
        component: T,
    ) -> Result<(), SceneError> {
        let handle = self.he(e)?;
        self.check_spatial_mix::<T>(handle)?;
        self.inner
            .insert_one(handle, component)
            .map_err(|_| SceneError::MissingEntity)?;
        // Invariante (D55/D149 revisado en #4.1): un `Transform` siempre
        // va acompañado de su `GlobalTransform` derivado y la propagación
        // jerárquica (TRS) se recalcula en el acto, así que insertar un
        // `Transform` genérico (p. ej. al añadir el componente desde el
        // Inspector o al restaurar una escena) no deja la entidad sin
        // matriz global ni a sus hijos sin propagar.
        if TypeId::of::<T>() == TypeId::of::<Transform>() {
            if !self
                .inner
                .satisfies::<&GlobalTransform>(handle)
                .unwrap_or(false)
            {
                let _ = self
                    .inner
                    .insert_one(handle, GlobalTransform(Mat4::IDENTITY));
            }
            self.propagate();
        } else if is_spatial_2d::<T>() {
            self.normalize_2d(handle);
            self.propagate_2d();
        }
        Ok(())
    }

    /// ¿La entidad tiene algún componente espacial 2D (UI o Transform2D)?
    pub fn has_spatial_2d(&self, e: Entity) -> bool {
        self.he(e).is_ok_and(|handle| self.spatial_2d(handle))
    }

    /// ¿La entidad tiene algún componente espacial 3D (Transform, malla,
    /// Collider, Physics, luz o cámara)?
    pub fn has_spatial_3d(&self, e: Entity) -> bool {
        self.he(e).is_ok_and(|handle| self.spatial_3d(handle))
    }

    fn spatial_2d(&self, handle: HecsEntity) -> bool {
        self.inner.satisfies::<&Ui>(handle).unwrap_or(false)
            || self
                .inner
                .satisfies::<&Transform2D>(handle)
                .unwrap_or(false)
    }

    fn spatial_3d(&self, handle: HecsEntity) -> bool {
        self.inner.satisfies::<&Transform>(handle).unwrap_or(false)
            || self
                .inner
                .satisfies::<&MeshRenderer>(handle)
                .unwrap_or(false)
            || self.inner.satisfies::<&MeshSource>(handle).unwrap_or(false)
            || self.inner.satisfies::<&Light>(handle).unwrap_or(false)
            || self.inner.satisfies::<&Collider>(handle).unwrap_or(false)
            || self.inner.satisfies::<&Physics>(handle).unwrap_or(false)
            || self
                .inner
                .satisfies::<&CameraComponent>(handle)
                .unwrap_or(false)
    }

    /// Rechaza insertar un componente espacial de una familia en una entidad
    /// que ya tiene la otra (D127).
    fn check_spatial_mix<T: 'static>(&self, handle: HecsEntity) -> Result<(), SceneError> {
        if is_spatial_2d::<T>() && self.spatial_3d(handle) {
            return Err(SceneError::IncompatibleSpatial);
        }
        if is_spatial_3d::<T>() && self.spatial_2d(handle) {
            return Err(SceneError::IncompatibleSpatial);
        }
        Ok(())
    }

    /// Normaliza UI/Transform2D recién insertados: capa mínima, plano
    /// efectivo (XY si la presencia es incidental) y `GlobalTransform2D`.
    fn normalize_2d(&mut self, handle: HecsEntity) {
        if let Ok(mut ui) = self.inner.get::<&mut Ui>(handle) {
            ui.layer = ui.layer.max(Ui::MIN_LAYER);
        }
        let presence = self.inner.get::<&Ui>(handle).map(|ui| ui.presence).ok();
        if let Ok(mut transform) = self.inner.get::<&mut Transform2D>(handle) {
            // Sin componente UI no se restringe el plano.
            if let Some(presence) = presence {
                transform.plane = transform.plane.effective(presence);
            }
        }
        if self
            .inner
            .satisfies::<&Transform2D>(handle)
            .unwrap_or(false)
            && !self
                .inner
                .satisfies::<&GlobalTransform2D>(handle)
                .unwrap_or(false)
        {
            let _ = self.inner.insert_one(handle, GlobalTransform2D::default());
        }
    }

    /// Quita un componente de la entidad (si lo tiene). No propaga: quien
    /// lo necesite llama a [`World::propagate`] después. Quitar `Transform2D`
    /// quita también su `GlobalTransform2D` derivado.
    pub fn remove<T: hecs::Component>(&mut self, e: Entity) {
        self.remove_component::<T>(e);
        if TypeId::of::<T>() == TypeId::of::<Transform2D>() {
            self.remove_component::<GlobalTransform2D>(e);
            self.propagate_2d();
        }
    }

    /// Pone el `Transform` de la entidad. El `GlobalTransform` derivado
    /// vive siempre junto a él: si falta se añade, y se propaga para que
    /// la matriz global sea correcta en el acto.
    pub fn insert_transform(&mut self, e: Entity, transform: Transform) -> Result<(), SceneError> {
        let handle = self.he(e)?;
        if self.spatial_2d(handle) {
            return Err(SceneError::IncompatibleSpatial);
        }
        self.inner
            .insert_one(handle, transform)
            .map_err(|_| SceneError::MissingEntity)?;
        if !matches!(self.inner.satisfies::<&GlobalTransform>(handle), Ok(true)) {
            self.inner
                .insert_one(handle, GlobalTransform(Mat4::IDENTITY))
                .map_err(|_| SceneError::MissingEntity)?;
        }
        self.propagate();
        Ok(())
    }

    /// Quita el `Transform` de la entidad (y su `GlobalTransform`): sus
    /// hijos pasan a heredar la identidad/origen del espacio.
    pub fn remove_transform(&mut self, e: Entity) {
        self.remove_component::<Transform>(e);
        self.remove_component::<GlobalTransform>(e);
        self.propagate();
    }

    fn remove_component<T: hecs::Component>(&mut self, e: Entity) {
        if let Ok(handle) = self.he(e) {
            let _ = self.inner.remove_one::<T>(handle);
        }
    }

    /// Padre de la entidad, si lo tiene (aditivo para el gizmo 5c: convertir
    /// posiciones globales a locales sin exponer `hecs`).
    pub fn parent_of(&self, e: Entity) -> Option<Entity> {
        let handle = self.to_hecs.get(&e.index).copied()?;
        self.inner.get::<&Parent>(handle).ok().map(|p| p.0)
    }

    fn children_of(&self, e: Entity) -> Vec<Entity> {
        let Ok(handle) = self.he(e) else {
            return Vec::new();
        };
        // Solo hijos vivos (5h): `despawn` no reescribe la lista del
        // padre, así que un hijo destruido quedaría listado como
        // fila fantasma en la Jerarquía si no se filtrara aquí.
        self.inner
            .get::<&Children>(handle)
            .map(|c| {
                c.0.iter()
                    .copied()
                    .filter(|child| self.contains(*child))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn global_of(&self, e: Entity) -> Option<Mat4> {
        let handle = self.to_hecs.get(&e.index).copied()?;
        self.inner.get::<&GlobalTransform>(handle).ok().map(|g| g.0)
    }

    /// `true` si `candidate` es descendiente de `ancestor` (o el mismo).
    fn is_descendant(&self, mut candidate: Entity, ancestor: Entity) -> bool {
        let mut guard = 0;
        loop {
            if candidate == ancestor {
                return true;
            }
            let Some(parent) = self.parent_of(candidate) else {
                return false;
            };
            candidate = parent;
            guard += 1;
            if guard > 100_000 {
                return false;
            }
        }
    }

    /// Fija el padre de `child`, quitándolo del padre anterior.
    /// Rechaza ciclos y auto-parentesco.
    pub fn set_parent(&mut self, child: Entity, parent: Entity) -> Result<(), SceneError> {
        if child == parent {
            return Err(SceneError::Cycle);
        }
        // Si `child` ya es ancestro de `parent`, emparentar crearía un ciclo.
        if self.is_descendant(parent, child) {
            return Err(SceneError::Cycle);
        }
        // Aseguramos que ambos existen.
        self.he(child)?;
        self.he(parent)?;

        self.remove_parent(child)?;

        self.insert(child, Parent(parent))?;
        let mut siblings = self.children_of(parent);
        if !siblings.contains(&child) {
            siblings.push(child);
        }
        self.insert(parent, Children(siblings))?;
        Ok(())
    }

    /// Quita el padre de `child` (si tiene).
    pub fn remove_parent(&mut self, child: Entity) -> Result<(), SceneError> {
        self.he(child)?;
        if let Some(parent) = self.parent_of(child) {
            let mut siblings = self.children_of(parent);
            siblings.retain(|c| *c != child);
            let _ = self.insert(parent, Children(siblings));
        }
        self.remove_component::<Parent>(child);
        Ok(())
    }

    /// Matriz padre-inversa de la entidad, si la tiene (corrección de
    /// emparentado del editor).
    pub fn parent_inverse_of(&self, e: Entity) -> Option<Mat4> {
        let handle = self.to_hecs.get(&e.index).copied()?;
        self.inner
            .get::<&ParentInverse>(handle)
            .ok()
            .map(|inverse| inverse.0)
    }

    /// Pone o quita (`None`) la matriz padre-inversa y propaga.
    pub fn set_parent_inverse(
        &mut self,
        e: Entity,
        inverse: Option<Mat4>,
    ) -> Result<(), SceneError> {
        self.he(e)?;
        match inverse {
            Some(matrix) => self.insert(e, ParentInverse(matrix))?,
            None => self.remove_component::<ParentInverse>(e),
        }
        self.propagate();
        Ok(())
    }

    /// Fija el padre de `child` insertándolo en `index` entre los hijos
    /// del padre (0 = primero; se recorta al final). Mismas reglas que
    /// [`World::set_parent`]: rechaza ciclos y auto-parentesco. Sirve
    /// para reordenar hermanos (mismo padre, otro índice) y para
    /// emparentar en una posición concreta. El índice se interpreta
    /// sobre la lista de hermanos **sin** `child`.
    pub fn set_parent_at(
        &mut self,
        child: Entity,
        parent: Entity,
        index: usize,
    ) -> Result<(), SceneError> {
        if child == parent {
            return Err(SceneError::Cycle);
        }
        // Si `child` ya es ancestro de `parent`, emparentar crearía un ciclo.
        if self.is_descendant(parent, child) {
            return Err(SceneError::Cycle);
        }
        self.he(child)?;
        self.he(parent)?;
        self.remove_parent(child)?;
        self.insert(child, Parent(parent))?;
        let mut siblings = self.children_of(parent);
        siblings.retain(|c| *c != child);
        let index = index.min(siblings.len());
        siblings.insert(index, child);
        self.insert(parent, Children(siblings))?;
        Ok(())
    }

    /// Como [`World::set_parent`] pero conservando la posición/rotación/escala
    /// mundiales del hijo: recalcula su `Transform` local con
    /// [`World::local_transform_for_new_parent`] antes de emparentar y retira
    /// cualquier `ParentInverse` previo. Así el hijo no salta en la escena.
    pub fn set_parent_keep_world(
        &mut self,
        child: Entity,
        parent: Entity,
    ) -> Result<(), SceneError> {
        // Valida antes de tocar el `Transform`: si el emparentado falla por
        // ciclo o entidad inexistente, el hijo queda exactamente como estaba.
        if child == parent || self.is_descendant(parent, child) {
            return Err(SceneError::Cycle);
        }
        self.he(child)?;
        self.he(parent)?;
        let new_local = self.local_transform_for_new_parent(child, Some(parent));
        self.set_parent(child, parent)?;
        if let Some(transform) = new_local {
            self.insert_transform(child, transform)?;
        }
        self.set_parent_inverse(child, None)?;
        self.propagate();
        Ok(())
    }

    /// Versión con índice de [`World::set_parent_keep_world`].
    pub fn set_parent_at_keep_world(
        &mut self,
        child: Entity,
        parent: Entity,
        index: usize,
    ) -> Result<(), SceneError> {
        if child == parent || self.is_descendant(parent, child) {
            return Err(SceneError::Cycle);
        }
        self.he(child)?;
        self.he(parent)?;
        let new_local = self.local_transform_for_new_parent(child, Some(parent));
        self.set_parent_at(child, parent, index)?;
        if let Some(transform) = new_local {
            self.insert_transform(child, transform)?;
        }
        self.set_parent_inverse(child, None)?;
        self.propagate();
        Ok(())
    }

    /// `Transform` local que conserva la matriz global actual de
    /// `entity` si pasa a colgar de `new_parent` (`None` = raíz): al
    /// reemparentar, el objeto no salta en la escena. Descompone la
    /// matriz resultante; con cizalladura (escala no uniforme del
    /// padre) es la mejor aproximación, como en el gizmo.
    pub fn local_transform_for_new_parent(
        &self,
        entity: Entity,
        new_parent: Option<Entity>,
    ) -> Option<Transform> {
        let global = self.global_of(entity)?;
        let parent_global = new_parent
            .and_then(|parent| self.global_of(parent))
            .unwrap_or(Mat4::IDENTITY);
        let local = parent_global.inverse() * global;
        let (scale, rotation, translation) = local.to_scale_rotation_translation();
        Some(Transform {
            translation,
            rotation,
            scale,
        })
    }

    fn remove_one(&mut self, e: Entity) {
        if let Some(handle) = self.to_hecs.remove(&e.index) {
            self.to_id.remove(&handle);
            let _ = self.inner.despawn(handle);
            // Invalida el handle: incrementa la generación y libera el índice.
            if let Some(generation) = self.generations.get_mut(e.index as usize) {
                *generation += 1;
            }
            self.free.push(e.index);
        }
    }

    /// Destruye `e` y recursivamente todos sus descendientes.
    pub fn despawn(&mut self, e: Entity) {
        if self.he(e).is_err() {
            return;
        }
        let mut to_remove = vec![e];
        let mut i = 0;
        while i < to_remove.len() {
            let current = to_remove[i];
            i += 1;
            to_remove.extend(self.children_of(current));
        }
        for entity in to_remove {
            self.remove_one(entity);
        }
    }

    /// Recalcula las globales del mundo: `GlobalTransform` (3D) y
    /// `GlobalTransform2D` (UI, D127).
    pub fn propagate(&mut self) {
        self.propagate_3d();
        self.propagate_2d();
    }

    /// Matriz global 2D de la entidad, si existe.
    fn global_2d_of(&self, e: Entity) -> Option<GlobalTransform2D> {
        let handle = self.to_hecs.get(&e.index).copied()?;
        self.inner
            .get::<&GlobalTransform2D>(handle)
            .ok()
            .map(|global| *global)
    }

    /// Recalcula `GlobalTransform2D` en orden topológico.
    ///
    /// - Hijo de otra UI: hereda posición (rotada por el padre) y rotación.
    /// - Hijo diegético de una entidad 3D: hereda la posición mundial del
    ///   padre como anclaje y conserva su plano 2D.
    pub fn propagate_2d(&mut self) {
        let passes = self.to_hecs.len() + 1;
        for _ in 0..passes {
            let mut updates: Vec<(HecsEntity, GlobalTransform2D)> = Vec::new();
            let mut changed = false;
            for (handle, (local, parent, ui, global)) in self
                .inner
                .query::<(
                    &Transform2D,
                    Option<&Parent>,
                    Option<&Ui>,
                    &GlobalTransform2D,
                )>()
                .iter()
            {
                let layout_anchor = ui.map(|ui| ui.anchor).unwrap_or_default();
                let dock = ui.map(|ui| ui.dock).unwrap_or_default();
                let mut next = GlobalTransform2D {
                    position: local.position,
                    rotation: local.rotation,
                    anchor: Vec3::ZERO,
                    size: local.size,
                    basis: Mat3::IDENTITY,
                };
                let is_diegetic = ui.is_some_and(|u| u.presence == UiPresence::Diegetic);
                // D153: el posicionamiento 3D nativo solo aplica cuando el
                // padre es 3D (o no hay padre). Un hijo diegético de un padre
                // 2D sigue la jerarquía 2D clásica.
                let parent_is_2d = parent.and_then(|p| self.global_2d_of(p.0)).is_some();
                let diegetic_3d = is_diegetic && !parent_is_2d;
                if diegetic_3d {
                    let local_pos = Vec3::new(local.position.x, local.position.y, local.position_z);
                    let (rx, ry, rz) = (
                        local.rotation_3d[0].to_radians(),
                        local.rotation_3d[1].to_radians(),
                        local.rotation_3d[2].to_radians(),
                    );
                    let rot_quat = if local.rotation_3d == [0.0; 3] {
                        Quat::from_rotation_z(local.rotation.to_radians())
                    } else {
                        Quat::from_euler(gn_math::EulerRot::YXZ, ry, rx, rz)
                    };
                    let parent_global = parent.and_then(|p| self.global_of(p.0));
                    let world_pos = parent_global
                        .map(|pg| pg.transform_point3(local_pos))
                        .unwrap_or(local_pos);
                    let parent_basis = parent_global
                        .map(|pg| Mat3::from_mat4(pg))
                        .unwrap_or(Mat3::IDENTITY);
                    next.position = Vec2::ZERO;
                    next.rotation = 0.0;
                    next.anchor = world_pos;
                    next.size = local.size;
                    next.basis = parent_basis * Mat3::from_quat(rot_quat);
                } else if let Some(parent) = parent {
                    if let Some(parent_global) = self.global_2d_of(parent.0) {
                        let (resolved_pos, resolved_size) = resolve_ui_layout(
                            local.position,
                            local.size,
                            layout_anchor,
                            dock,
                            parent_global.size,
                        );
                        next.position = parent_global.position
                            + rotate_2d(resolved_pos, parent_global.rotation);
                        next.rotation = parent_global.rotation + local.rotation;
                        next.anchor = parent_global.anchor;
                        next.size = resolved_size;
                        // Hereda la base lineal (rotación/escala) del padre UI.
                        next.basis = parent_global.basis;
                    } else {
                        let (resolved_pos, resolved_size) = resolve_ui_layout(
                            local.position,
                            local.size,
                            layout_anchor,
                            dock,
                            self.ui_viewport,
                        );
                        next.position = resolved_pos;
                        next.rotation = local.rotation;
                        next.size = resolved_size;
                    }
                } else {
                    let (resolved_pos, resolved_size) = resolve_ui_layout(
                        local.position,
                        local.size,
                        layout_anchor,
                        dock,
                        self.ui_viewport,
                    );
                    next.position = resolved_pos;
                    next.rotation = local.rotation;
                    next.size = resolved_size;
                }
                if next != *global {
                    changed = true;
                }
                updates.push((handle, next));
            }
            if updates.is_empty() {
                break;
            }
            for (handle, value) in updates {
                if let Ok(mut global) = self.inner.get::<&mut GlobalTransform2D>(handle) {
                    *global = value;
                }
            }
            if !changed {
                break;
            }
        }
    }

    /// Recalcula `GlobalTransform` de todas las entidades en orden topológico.
    /// Se itera hasta estabilizar (acepta recurse; deuda conocida).
    fn propagate_3d(&mut self) {
        let passes = self.to_hecs.len() + 1;
        for _ in 0..passes {
            let mut updates: Vec<(HecsEntity, Mat4)> = Vec::new();
            let mut changed = false;
            for (handle, (local, parent, parent_inverse, global)) in self
                .inner
                .query::<(
                    &Transform,
                    Option<&Parent>,
                    Option<&ParentInverse>,
                    &GlobalTransform,
                )>()
                .iter()
            {
                let parent_matrix = parent
                    .and_then(|p| self.global_of(p.0))
                    .unwrap_or(Mat4::IDENTITY);
                let inverse_matrix = parent_inverse
                    .map(|inverse| inverse.0)
                    .unwrap_or(Mat4::IDENTITY);
                let new_global = parent_matrix * inverse_matrix * local.matrix();
                if !new_global.abs_diff_eq(global.0, 1e-6) {
                    changed = true;
                }
                updates.push((handle, new_global));
            }
            if updates.is_empty() {
                break;
            }
            for (handle, matrix) in updates {
                if let Ok(mut global) = self.inner.get::<&mut GlobalTransform>(handle) {
                    global.0 = matrix;
                }
            }
            if !changed {
                break;
            }
        }
    }

    /// Matrices globales de las entidades con `(GlobalTransform, MeshRenderer)`.
    pub fn models(&self) -> Vec<Mat4> {
        self.inner
            .query::<(&GlobalTransform, &MeshRenderer)>()
            .iter()
            .map(|(_, (global, _))| global.0)
            .collect()
    }

    /// Instancias a dibujar: (global, handle de malla, handle de material).
    /// Se devuelven clones fuertes: el renderer puede usarlos aunque la escena
    /// cambie a mitad de frame.
    pub fn instances(&self) -> Vec<(Mat4, Handle<MeshTag>, Handle<MaterialTag>)> {
        self.inner
            .query::<(&GlobalTransform, &MeshRenderer)>()
            .iter()
            .map(|(_, (global, mesh))| (global.0, mesh.mesh.clone(), mesh.material.clone()))
            .collect()
    }

    /// Todas las entidades vivas, ordenadas por índice (orden estable para
    /// listados como la Jerarquía del editor, D80).
    pub fn entities(&self) -> Vec<Entity> {
        let mut entities: Vec<Entity> = self
            .to_hecs
            .keys()
            .copied()
            .filter_map(|index| {
                let generation = *self.generations.get(index as usize)?;
                Some(Entity { index, generation })
            })
            .collect();
        entities.sort_by_key(|entity| entity.index);
        entities
    }

    /// `true` si la entidad existe (handle no obsoleto ni liberado).
    pub fn contains(&self, entity: Entity) -> bool {
        self.he(entity).is_ok()
    }

    /// Raíces de la jerarquía: entidades vivas sin padre, en orden de índice.
    pub fn roots(&self) -> Vec<Entity> {
        self.entities()
            .into_iter()
            .filter(|entity| self.parent_of(*entity).is_none())
            .collect()
    }

    /// Entidades en orden de dibujo jerárquico: recorrido en profundidad
    /// desde las raíces, padres antes que hijos y hermanos en su orden real.
    /// Es el desempate de la UI cuando dos elementos comparten capa
    /// (D127/D128): el que aparece después se dibuja encima.
    pub fn draw_order(&self) -> Vec<Entity> {
        let mut ordered = Vec::new();
        let mut stack: Vec<Entity> = self.roots().into_iter().rev().collect();
        while let Some(entity) = stack.pop() {
            ordered.push(entity);
            for child in self.children(entity).into_iter().rev() {
                stack.push(child);
            }
        }
        ordered
    }

    /// Hijos directos de `entity` en el orden en que se emparentaron.
    /// Vacío si no existe o no tiene hijos.
    pub fn children(&self, entity: Entity) -> Vec<Entity> {
        self.children_of(entity)
    }

    /// Nombre legible de la entidad (`Name`), si existe y lo tiene.
    /// `None` si la entidad no existe o nunca se le dio nombre.
    pub fn name_of(&self, entity: Entity) -> Option<String> {
        let handle = self.he(entity).ok()?;
        let name = self.inner.get::<&Name>(handle).ok()?;
        Some(name.0.clone())
    }

    /// ¿Alguna entidad del mundo tiene este nombre exacto?
    pub fn name_exists(&self, name: &str) -> bool {
        self.entities()
            .iter()
            .any(|entity| self.name_of(*entity).as_deref() == Some(name))
    }

    /// Nombre único para una entidad nueva a partir de `base` (D140):
    /// si `base` está libre se usa tal cual; si no, la siguiente variante
    /// disponible: para bases con sufijo numérico («Plano 2» →
    /// «Plano 3») y para nombres nominales sin número («Jugador» →
    /// «Jugador (2)»).
    pub fn unique_name(&self, base: &str) -> String {
        let is_taken = |name: &str| self.name_exists(name);
        unique_name(base, is_taken)
    }

    /// Garantiza nombres únicos: los duplicados se rellenan con el
    /// siguiente nombre libre (ver [`World::unique_name`]).
    pub fn ensure_unique_names(&mut self) {
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        for entity in self.entities() {
            let Some(name) = self.name_of(entity) else {
                continue;
            };
            if !name.trim().is_empty() && seen.contains(&name) {
                let unique = self.unique_name(&name);
                let _ = self.insert(entity, Name(unique.clone()));
                seen.insert(unique);
                continue;
            }
            seen.insert(name);
        }
    }

    /// `MeshRenderer` de la entidad (malla + material), si existe.
    pub fn mesh_renderer_of(&self, entity: Entity) -> Option<MeshRenderer> {
        let handle = self.he(entity).ok()?;
        let renderer = self.inner.get::<&MeshRenderer>(handle).ok()?;
        Some((*renderer).clone())
    }

    /// Luz de la entidad, si existe (para la sección de componentes del
    /// Inspector, D96).
    pub fn light_of(&self, entity: Entity) -> Option<Light> {
        let handle = self.he(entity).ok()?;
        let light = self.inner.get::<&Light>(handle).ok()?;
        Some(*light)
    }

    /// Matriz global (mundo) de la entidad, si existe. Es la que pinta el
    /// renderer; para el picking por entidad del editor (D84).
    pub fn global_transform_of(&self, entity: Entity) -> Option<Mat4> {
        self.global_of(entity)
    }

    /// Alias explícito de [`World::global_transform_of`] (mundo).
    pub fn world_transform_of(&self, entity: Entity) -> Option<Mat4> {
        self.global_of(entity)
    }

    /// Alias explícito de [`World::transform_of`] (local).
    pub fn local_transform_of(&self, entity: Entity) -> Option<Transform> {
        self.transform_of(entity)
    }

    /// Propiedades del `Transform` con sentido para la entidad según
    /// sus componentes (5e), o `None` si la entidad no existe o no
    /// tiene `Transform`. Una entidad con luz direccional no se escala
    /// (aunque también tenga malla: manda la luz).
    pub fn transform_properties(&self, entity: Entity) -> Option<TransformProperties> {
        self.transform_of(entity)?;
        Some(TransformProperties {
            position: true,
            rotation: true,
            // Ni una luz ni una cámara tienen tamaño: su escala no se edita.
            scale: self.light_of(entity).is_none() && self.camera_of(entity).is_none(),
        })
    }

    /// Transform local de la entidad, si existe.
    pub fn transform_of(&self, entity: Entity) -> Option<Transform> {
        let handle = self.he(entity).ok()?;
        let transform = self.inner.get::<&Transform>(handle).ok()?;
        Some(*transform)
    }

    /// Componente UI de la entidad, si existe.
    pub fn ui_of(&self, entity: Entity) -> Option<Ui> {
        let handle = self.he(entity).ok()?;
        self.inner.get::<&Ui>(handle).ok().map(|ui| *ui)
    }

    /// Transform2D local de la entidad, si existe.
    pub fn transform2d_of(&self, entity: Entity) -> Option<Transform2D> {
        let handle = self.he(entity).ok()?;
        self.inner
            .get::<&Transform2D>(handle)
            .ok()
            .map(|transform| *transform)
    }

    /// Global 2D calculada de la entidad (posición, rotación y anclaje), si existe.
    pub fn global_transform2d_of(&self, entity: Entity) -> Option<GlobalTransform2D> {
        self.global_2d_of(entity)
    }

    /// Rectángulo de recorte efectivo para `entity` heredado de los
    /// ancestros con `Ui.clip_children == true` (D134). Es la intersección
    /// de los AABB (en coordenadas del plano, sin rotar) de cada contenedor
    /// recortador. `None` si ningún ancestro recorta. Se calcula a partir
    /// de las `GlobalTransform2D` ya propagadas.
    pub fn ui_clip_rect(&self, entity: Entity) -> Option<(Vec2, Vec2)> {
        // UI diegética: los rectángulos de recorte de los ancestros se
        // expresan en sus propios planos; se transforman al plano del hijo.
        let is_diegetic = self
            .ui_of(entity)
            .is_some_and(|ui| ui.presence == UiPresence::Diegetic);
        if is_diegetic {
            return self.ui_clip_rect_diegetic(entity);
        }
        let mut result: Option<(Vec2, Vec2)> = None;
        let mut current = entity;
        let mut ancestors: Vec<Entity> = Vec::new();
        while let Some(parent) = self.parent_of(current) {
            ancestors.push(parent);
            current = parent;
        }
        // De la raíz al padre inmediato: cada contenedor recortador aplica
        // su AABB en coordenadas del plano.
        for ancestor in ancestors.iter().rev() {
            let Some(ui) = self.ui_of(*ancestor) else {
                continue;
            };
            if !ui.clip_children {
                continue;
            }
            let Some(global) = self.global_transform2d_of(*ancestor) else {
                continue;
            };
            let half = global.size * 0.5;
            let center = global.rect_center();
            let corners = [
                center + rotate_2d(Vec2::new(-half.x, -half.y), global.rotation),
                center + rotate_2d(Vec2::new(half.x, -half.y), global.rotation),
                center + rotate_2d(Vec2::new(half.x, half.y), global.rotation),
                center + rotate_2d(Vec2::new(-half.x, half.y), global.rotation),
            ];
            let mut min = Vec2::splat(f32::INFINITY);
            let mut max = Vec2::splat(f32::NEG_INFINITY);
            for corner in corners {
                min = min.min(corner);
                max = max.max(corner);
            }
            result = Some(match result {
                None => (min, max),
                Some((prev_min, prev_max)) => (prev_min.max(min), prev_max.min(max)),
            });
        }
        result
    }

    /// Clip rect para UI diegética: transforma el rectángulo de cada ancestro
    /// con `clip_children` desde su plano al plano del hijo.
    pub fn ui_clip_rect_diegetic(&self, entity: Entity) -> Option<(Vec2, Vec2)> {
        let plane_of = |e: Entity| {
            self.transform2d_of(e)
                .map(|t| t.plane)
                .unwrap_or(UiPlane::Xy)
        };
        let axes_of = |plane: UiPlane| plane.axes();
        let eg = self.global_transform2d_of(entity)?;
        let e_plane = plane_of(entity);
        let (eu, ev) = axes_of(e_plane);
        let mut result: Option<(Vec2, Vec2)> = None;
        let mut current = entity;
        let mut ancestors: Vec<Entity> = Vec::new();
        while let Some(parent) = self.parent_of(current) {
            ancestors.push(parent);
            current = parent;
        }
        for ancestor in ancestors.iter().rev() {
            let Some(anc_ui) = self.ui_of(*ancestor) else {
                continue;
            };
            if !anc_ui.clip_children {
                continue;
            }
            // Solo ancestros diegéticos son transformables; los incidentales
            // no aportan clip en el espacio del plano hijo.
            let anc_diegetic = anc_ui.presence == UiPresence::Diegetic;
            if !anc_diegetic {
                continue;
            }
            let Some(ag) = self.global_transform2d_of(*ancestor) else {
                continue;
            };
            let a_plane = plane_of(*ancestor);
            let (au, av) = axes_of(a_plane);
            // Esquinas del rectángulo del ancestro (origen sup-izq → 0..size).
            let corners = [
                Vec2::new(0.0, 0.0),
                Vec2::new(ag.size.x, 0.0),
                Vec2::new(ag.size.x, ag.size.y),
                Vec2::new(0.0, ag.size.y),
            ];
            let mut min = Vec2::splat(f32::INFINITY);
            let mut max = Vec2::splat(f32::NEG_INFINITY);
            for corner in corners {
                let world = ag.anchor + ag.basis * (au * corner.x + av * corner.y);
                let local = eg.basis.inverse() * (world - eg.anchor);
                let u = local.dot(eu);
                let v = local.dot(ev);
                min = min.min(Vec2::new(u, v));
                max = max.max(Vec2::new(u, v));
            }
            result = Some(match result {
                None => (min, max),
                Some((pmin, pmax)) => (pmin.max(min), pmax.min(max)),
            });
        }
        result
    }

    /// Todas las luces del mundo (4e, D105), en el orden de `entities()`
    /// (por índice de entidad: determinista). La dirección es el -Z global
    /// (si no hay `GlobalTransform`, (0,0,-1)) y la posición la traslación
    /// global. Sin límite aquí: que el render use como máximo 8 es decisión
    /// del renderer.
    pub fn lights(&self) -> Vec<LightData> {
        self.entities()
            .into_iter()
            .filter_map(|entity| {
                let light = self.light_of(entity)?;
                let global = self.global_transform_of(entity);
                let direction = global
                    .map(|g| {
                        (g * Vec4::new(0.0, 0.0, -1.0, 0.0))
                            .truncate()
                            .normalize_or_zero()
                    })
                    .unwrap_or(Vec3::new(0.0, 0.0, -1.0));
                let position = global
                    .map(|g| g.to_scale_rotation_translation().2)
                    .unwrap_or(Vec3::ZERO);
                Some(LightData {
                    kind: light.kind,
                    direction: direction.into(),
                    position: position.into(),
                    color: light.color,
                    intensity: light.intensity,
                    range: light.range,
                    inner_angle: light.inner_angle,
                    outer_angle: light.outer_angle,
                    size: light.size,
                    casts_shadow: light.casts_shadow,
                })
            })
            .collect()
    }

    /// Primera luz del mundo (D59): la primera de [`Self::lights`] en el
    /// orden de `entities()`. Sin luces devuelve `None`.
    pub fn light(&self) -> Option<LightData> {
        self.lights().into_iter().next()
    }

    /// Cámara de la entidad, si la tiene.
    pub fn camera_of(&self, entity: Entity) -> Option<CameraComponent> {
        let handle = self.he(entity).ok()?;
        self.inner
            .get::<&CameraComponent>(handle)
            .ok()
            .map(|camera| *camera)
    }

    /// Collider de la entidad, si lo tiene.
    pub fn collider_of(&self, entity: Entity) -> Option<Collider> {
        let handle = self.he(entity).ok()?;
        self.inner.get::<&Collider>(handle).ok().map(|shape| *shape)
    }

    /// Componente Physics de la entidad, si lo tiene.
    pub fn physics_of(&self, entity: Entity) -> Option<Physics> {
        let handle = self.he(entity).ok()?;
        self.inner
            .get::<&Physics>(handle)
            .ok()
            .map(|physics| *physics)
    }

    /// Componentes Script de la entidad, en orden. Vacío si no tiene.
    pub fn scripts_of(&self, entity: Entity) -> Vec<ScriptEntry> {
        let handle = match self.he(entity) {
            Ok(handle) => handle,
            Err(_) => return Vec::new(),
        };
        self.inner
            .get::<&Scripts>(handle)
            .map(|scripts| scripts.0.clone())
            .unwrap_or_default()
    }

    /// Escribe la lista de scripts de la entidad: una lista vacía quita el
    /// componente entero.
    pub fn set_scripts(
        &mut self,
        entity: Entity,
        scripts: Vec<ScriptEntry>,
    ) -> Result<(), SceneError> {
        if scripts.is_empty() {
            self.remove_component::<Scripts>(entity);
            Ok(())
        } else {
            self.insert(entity, Scripts(scripts))
        }
    }

    /// Cámara activa para la vista previa: la primera marcada como
    /// principal que tenga Transform; si ninguna lo está, la primera
    /// cámara con Transform. Una cámara sin Transform no puede ver nada.
    pub fn active_camera(&self) -> Option<Entity> {
        let candidates: Vec<Entity> = self
            .entities()
            .into_iter()
            .filter(|entity| {
                self.camera_of(*entity).is_some() && self.transform_of(*entity).is_some()
            })
            .collect();
        candidates
            .iter()
            .copied()
            .find(|entity| self.camera_of(*entity).is_some_and(|camera| camera.is_main))
            .or_else(|| candidates.first().copied())
    }
    /// Número de entidades vivas.
    pub fn len(&self) -> usize {
        self.to_hecs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.to_hecs.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: Vec3, b: Vec3) -> bool {
        (a - b).length() < 1e-4
    }

    #[test]
    fn mesh_renderer_stale_handle_does_not_alias_reused_slot() {
        use gn_core::store::Store;

        let mut meshes: Store<MeshTag> = Store::new(2);
        let mut materials: Store<MaterialTag> = Store::new(2);
        let old_mesh = meshes.insert(MeshTag, 0);
        let old_material = materials.insert(MaterialTag, 0);
        let renderer = MeshRenderer {
            mesh: old_mesh.clone(),
            material: old_material.clone(),
        };
        drop(old_mesh);
        drop(old_material);
        let _ = meshes.collect_all();
        let _ = materials.collect_all();
        let new_mesh = meshes.insert(MeshTag, 3);
        let new_material = materials.insert(MaterialTag, 3);
        assert_eq!(new_mesh.index(), renderer.mesh.index());
        assert_ne!(new_mesh.generation(), renderer.mesh.generation());
        assert!(
            meshes.get(&renderer.mesh).is_none(),
            "un handle viejo no debe resolver a la malla nueva"
        );
        assert!(materials.get(&renderer.material).is_none());
        assert_eq!(meshes.get(&new_mesh), Some(&MeshTag));
        assert_eq!(materials.get(&new_material), Some(&MaterialTag));
    }

    #[test]
    fn spawn_and_despawn() {
        let mut world = World::new();
        let e = world.spawn();
        assert_eq!(world.len(), 1);
        world.despawn(e);
        assert!(world.is_empty());
    }

    #[test]
    fn stale_handle_after_index_reuse_is_rejected() {
        let mut world = World::new();
        let old = world.spawn();
        world.despawn(old);
        // Se reutiliza el índice (mundo vacío → free tiene ese índice).
        let new = world.spawn();
        assert_eq!(old.index, new.index, "debe reutilizar el índice liberado");
        assert_ne!(old.generation, new.generation, "la generación debe cambiar");
        // Operaciones con el handle viejo → error claro, no afectan al nuevo.
        let err = world
            .insert(old, Name("viejo".into()))
            .expect_err("el handle viejo debe fallar");
        assert_eq!(err, SceneError::StaleEntity);
        // El nuevo sigue vivo y operable.
        world.insert(new, Name("nuevo".into())).unwrap();
        assert_eq!(world.len(), 1);
    }

    #[test]
    fn reject_self_parent() {
        let mut world = World::new();
        let a = world.spawn();
        assert_eq!(world.set_parent(a, a), Err(SceneError::Cycle));
    }

    #[test]
    fn reject_cycle() {
        let mut world = World::new();
        let a = world.spawn();
        let b = world.spawn();
        world.set_parent(b, a).unwrap();
        // a -> b crearía ciclo (b ya es descendiente de a... b es hijo de a).
        assert_eq!(world.set_parent(a, b), Err(SceneError::Cycle));
    }

    #[test]
    fn set_parent_at_inserts_in_order_and_moves_between_parents() {
        let mut world = World::new();
        let parent = world.spawn();
        let a = world.spawn();
        let b = world.spawn();
        let c = world.spawn();
        world.set_parent(a, parent).unwrap();
        world.set_parent(b, parent).unwrap();
        assert_eq!(world.children(parent), vec![a, b]);
        // c entra en medio.
        world.set_parent_at(c, parent, 1).unwrap();
        assert_eq!(world.children(parent), vec![a, c, b]);
        // Reordenar b a la cabeza.
        world.set_parent_at(b, parent, 0).unwrap();
        assert_eq!(world.children(parent), vec![b, a, c]);
        // Mover c a otro padre en el índice 0.
        let other = world.spawn();
        world.set_parent_at(c, other, 0).unwrap();
        assert_eq!(world.children(other), vec![c]);
        assert_eq!(world.children(parent), vec![b, a]);
        // Las mismas reglas de ciclo que set_parent.
        assert_eq!(world.set_parent_at(parent, b, 0), Err(SceneError::Cycle));
        assert_eq!(
            world.set_parent_at(parent, parent, 0),
            Err(SceneError::Cycle)
        );
    }

    #[test]
    fn parent_inverse_corrects_the_global_matrix() {
        let mut world = World::new();
        let parent = world.spawn();
        world
            .insert(
                parent,
                Transform {
                    translation: Vec3::new(2.0, 0.0, 0.0),
                    ..Default::default()
                },
            )
            .unwrap();
        let child = world.spawn();
        world
            .insert(
                child,
                Transform {
                    translation: Vec3::new(1.0, 0.0, 0.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world.set_parent(child, parent).unwrap();
        world.propagate();
        let normal = world.global_of(child).unwrap();
        assert!((normal.transform_point3(Vec3::ZERO).x - 3.0).abs() < 1e-6);

        // Una inversa que anula al padre deja la global en el local puro.
        world
            .set_parent_inverse(
                child,
                Some(Mat4::from_translation(Vec3::new(-2.0, 0.0, 0.0))),
            )
            .unwrap();
        let corrected = world.global_of(child).unwrap();
        assert!(
            (corrected.transform_point3(Vec3::ZERO).x - 1.0).abs() < 1e-6,
            "la padre-inversa corrige la global: {corrected:?}"
        );
        assert_eq!(world.parent_inverse_of(child).is_some(), true);

        // Quitarla vuelve a la composición normal.
        world.set_parent_inverse(child, None).unwrap();
        assert!(
            (world
                .global_of(child)
                .unwrap()
                .transform_point3(Vec3::ZERO)
                .x
                - 3.0)
                .abs()
                < 1e-6
        );
        assert!(world.parent_inverse_of(child).is_none());
    }

    #[test]
    fn local_transform_for_new_parent_keeps_the_global_matrix() {
        let mut world = World::new();
        let parent = world.spawn();
        world
            .insert(
                parent,
                Transform {
                    translation: Vec3::new(10.0, 0.0, 0.0),
                    ..Default::default()
                },
            )
            .unwrap();
        let child = world.spawn();
        world
            .insert(
                child,
                Transform {
                    translation: Vec3::new(12.0, 0.0, 0.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world.propagate();
        let global_before = world.global_of(child).unwrap();
        let local = world
            .local_transform_for_new_parent(child, Some(parent))
            .unwrap();
        assert!(
            (local.translation.x - 2.0).abs() < 1e-5,
            "local respecto al padre: {local:?}"
        );
        world.set_parent(child, parent).unwrap();
        world.insert(child, local).unwrap();
        world.propagate();
        let global_after = world.global_of(child).unwrap();
        assert!(
            global_after.abs_diff_eq(global_before, 1e-5),
            "la matriz global no cambia al reemparentar: {global_before:?} -> {global_after:?}"
        );
    }

    #[test]
    fn world_and_local_transform_aliases_round_trip_with_rotated_scaled_parent() {
        let mut world = World::new();
        let parent = world.spawn();
        let parent_translation = Vec3::new(5.0, 1.0, -3.0);
        let parent_rotation =
            Quat::from_rotation_y(std::f32::consts::FRAC_PI_2) * Quat::from_rotation_x(0.3);
        let parent_scale = Vec3::splat(2.0);
        world
            .insert(
                parent,
                Transform {
                    translation: parent_translation,
                    rotation: parent_rotation,
                    scale: parent_scale,
                },
            )
            .unwrap();
        let child = world.spawn();
        let local = Transform {
            translation: Vec3::new(1.0, 2.0, 3.0),
            rotation: Quat::from_rotation_z(0.5),
            scale: Vec3::new(0.5, 1.5, 1.0),
        };
        world.insert(child, local).unwrap();
        world.set_parent(child, parent).unwrap();
        world.propagate();

        let expected_world = Transform {
            translation: parent_rotation * (parent_scale * local.translation) + parent_translation,
            rotation: (parent_rotation * local.rotation).normalize(),
            scale: parent_scale * local.scale,
        };
        let world_matrix = world.world_transform_of(child).unwrap();
        assert!(
            world_matrix.abs_diff_eq(expected_world.matrix(), 1e-4),
            "world_transform_of debe ser padre * local: {world_matrix:?} vs {:?}",
            expected_world.matrix()
        );
        assert_eq!(world.local_transform_of(child), Some(local));

        // Round-trip: local -> mundo (descompuesto) -> local.
        let decomposed = world.local_transform_for_new_parent(child, None).unwrap();
        assert!(
            approx(decomposed.translation, expected_world.translation),
            "traslación mundial: {decomposed:?}"
        );
        assert!(
            (decomposed.rotation.dot(expected_world.rotation).abs() - 1.0).abs() < 1e-4,
            "rotación mundial: {decomposed:?}"
        );
        assert!(
            approx(decomposed.scale, expected_world.scale),
            "escala mundial: {decomposed:?}"
        );
    }

    #[test]
    fn set_parent_keep_world_preserves_the_world_transform_when_reparenting() {
        let mut world = World::new();
        let parent_a = world.spawn();
        world
            .insert(
                parent_a,
                Transform {
                    translation: Vec3::new(4.0, -2.0, 7.0),
                    rotation: Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
                    scale: Vec3::splat(2.0),
                },
            )
            .unwrap();
        let parent_b = world.spawn();
        world
            .insert(
                parent_b,
                Transform {
                    translation: Vec3::new(-6.0, 3.0, 1.0),
                    rotation: Quat::from_rotation_x(-0.8),
                    scale: Vec3::splat(0.5),
                },
            )
            .unwrap();
        let child = world.spawn();
        world
            .insert(
                child,
                Transform {
                    translation: Vec3::new(1.0, 2.0, 3.0),
                    rotation: Quat::from_rotation_z(0.5),
                    scale: Vec3::new(0.5, 1.5, 1.0),
                },
            )
            .unwrap();
        world.propagate();
        let before = world.world_transform_of(child).unwrap();

        // Raíz -> padre rotado y escalado.
        world.set_parent_keep_world(child, parent_a).unwrap();
        let after_a = world.world_transform_of(child).unwrap();
        assert!(
            after_a.abs_diff_eq(before, 1e-4),
            "el hijo no salta al emparentar: {before:?} -> {after_a:?}"
        );
        let local_a = world.local_transform_of(child).unwrap();
        assert!(
            world
                .local_transform_for_new_parent(child, Some(parent_a))
                .unwrap()
                .matrix()
                .abs_diff_eq(local_a.matrix(), 1e-4),
            "el Transform local aplicado coincide con local_transform_for_new_parent"
        );

        // Cambio de padre rotado/escalado a otro distinto con índice.
        let sibling = world.spawn();
        world.set_parent(sibling, parent_b).unwrap();
        world.set_parent_at_keep_world(child, parent_b, 0).unwrap();
        let after_b = world.world_transform_of(child).unwrap();
        assert!(
            after_b.abs_diff_eq(before, 1e-4),
            "el hijo no salta al cambiar de padre: {before:?} -> {after_b:?}"
        );
        assert_eq!(world.children(parent_b), vec![child, sibling]);
        assert!(world.parent_inverse_of(child).is_none());
    }

    #[test]
    fn despawn_is_recursive() {
        let mut world = World::new();
        let parent = world.spawn();
        let child = world.spawn();
        let grandchild = world.spawn();
        world.set_parent(child, parent).unwrap();
        world.set_parent(grandchild, child).unwrap();
        assert_eq!(world.len(), 3);
        world.despawn(parent);
        assert!(world.is_empty(), "no deben quedar huérfanos");
    }

    #[test]
    fn rotation_propagates_to_child() {
        let mut world = World::new();
        let parent = world.spawn();
        let child = world.spawn();
        world.set_parent(child, parent).unwrap();
        world
            .insert(
                parent,
                Transform {
                    rotation: Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
                    ..Default::default()
                },
            )
            .unwrap();
        world
            .insert(
                child,
                Transform {
                    translation: Vec3::new(2.0, 0.0, 0.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world.propagate();
        let global = world.global_of(child).unwrap();
        let position = global.transform_point3(Vec3::ZERO);
        assert!(
            approx(position, Vec3::new(0.0, 0.0, -2.0)),
            "hijo (2,0,0) con padre rotado 90°Y debe quedar en (0,0,-2), salió {position:?}"
        );
    }

    #[test]
    fn parent_scale_doubles_child_position() {
        let mut world = World::new();
        let parent = world.spawn();
        let child = world.spawn();
        world.set_parent(child, parent).unwrap();
        world
            .insert(
                parent,
                Transform {
                    scale: Vec3::splat(2.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world
            .insert(
                child,
                Transform {
                    translation: Vec3::new(2.0, 0.0, 0.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world.propagate();
        let position = world.global_of(child).unwrap().transform_point3(Vec3::ZERO);
        assert!(
            approx(position, Vec3::new(4.0, 0.0, 0.0)),
            "con escala 2 el hijo (2,0,0) debe ir a (4,0,0), salió {position:?}"
        );
    }

    #[test]
    fn child_created_before_parent_propagates() {
        let mut world = World::new();
        let child = world.spawn();
        let parent = world.spawn();
        world.set_parent(child, parent).unwrap();
        world
            .insert(
                parent,
                Transform {
                    translation: Vec3::new(0.0, 5.0, 0.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world
            .insert(
                child,
                Transform {
                    translation: Vec3::new(1.0, 0.0, 0.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world.propagate();
        let position = world.global_of(child).unwrap().transform_point3(Vec3::ZERO);
        assert!(
            approx(position, Vec3::new(1.0, 5.0, 0.0)),
            "hijo creado antes que el padre debe propagar, salió {position:?}"
        );
    }
}

#[test]
fn padre_trasladado_desplaza_al_hijo_en_bloque() {
    let mut world = World::new();
    let parent = world.spawn();
    let child = world.spawn();
    world.set_parent(child, parent).unwrap();
    world
        .insert(
            parent,
            Transform {
                translation: Vec3::new(10.0, 0.0, 0.0),
                ..Default::default()
            },
        )
        .unwrap();
    world
        .insert(
            child,
            Transform {
                translation: Vec3::new(0.0, 5.0, 0.0),
                ..Default::default()
            },
        )
        .unwrap();
    world.propagate();
    let position = world.global_of(child).unwrap().transform_point3(Vec3::ZERO);
    assert!(
        (position - Vec3::new(10.0, 5.0, 0.0)).length() < 1e-4,
        "padre (10,0,0) + hijo (0,5,0) -> (10,5,0), salio {position:?}"
    );
}

#[test]
fn padre_rotado_90_grados_en_y_orbita_al_hijo() {
    let mut world = World::new();
    let parent = world.spawn();
    let child = world.spawn();
    world.set_parent(child, parent).unwrap();
    world
        .insert(
            parent,
            Transform {
                rotation: Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
                ..Default::default()
            },
        )
        .unwrap();
    world
        .insert(
            child,
            Transform {
                translation: Vec3::new(1.0, 0.0, 0.0),
                ..Default::default()
            },
        )
        .unwrap();
    world.propagate();
    let position = world.global_of(child).unwrap().transform_point3(Vec3::ZERO);
    assert!(
        (position - Vec3::new(0.0, 0.0, -1.0)).length() < 1e-4,
        "padre rotado 90Y con hijo (1,0,0) -> (0,0,-1), salio {position:?}"
    );
}

#[test]
fn padre_escalado_2_duplica_posicion_y_escala_del_hijo() {
    let mut world = World::new();
    let parent = world.spawn();
    let child = world.spawn();
    world.set_parent(child, parent).unwrap();
    world
        .insert(
            parent,
            Transform {
                scale: Vec3::splat(2.0),
                ..Default::default()
            },
        )
        .unwrap();
    world
        .insert(
            child,
            Transform {
                translation: Vec3::new(1.0, 2.0, 3.0),
                scale: Vec3::ONE,
                ..Default::default()
            },
        )
        .unwrap();
    world.propagate();
    let global = world.global_of(child).unwrap();
    let position = global.transform_point3(Vec3::ZERO);
    let scale = global.to_scale_rotation_translation().0;
    assert!(
        (position - Vec3::new(2.0, 4.0, 6.0)).length() < 1e-4,
        "padre escala 2 duplica la posicion local: {position:?}"
    );
    assert!(
        (scale - Vec3::splat(2.0)).length() < 1e-4,
        "padre escala 2 duplica la escala del hijo: {scale:?}"
    );
}

#[cfg(test)]
mod light_tests {
    use super::*;

    fn close(a: [f32; 3], b: [f32; 3]) -> bool {
        (Vec3::from(a) - Vec3::from(b)).length() < 1e-4
    }

    #[test]
    fn lambert_facing_back_and_perpendicular() {
        let albedo = [0.5, 0.25, 0.75];
        let l = [0.0, 0.0, -1.0];
        let facing = lambert([0.0, 0.0, 1.0], l, albedo, 0.1, [1.0, 1.0, 1.0], 0.9);
        let back = lambert([0.0, 0.0, -1.0], l, albedo, 0.1, [1.0, 1.0, 1.0], 0.9);
        let side = lambert([1.0, 0.0, 0.0], l, albedo, 0.1, [1.0, 1.0, 1.0], 0.9);
        assert!(close(facing, [0.5, 0.25, 0.75]));
        assert!(close(back, [0.05, 0.025, 0.075]));
        assert!(close(side, [0.05, 0.025, 0.075]));
    }

    #[test]
    fn normal_matrix_handles_nonuniform_scale_and_rotation() {
        let model = Mat4::from_scale(Vec3::new(1.0, 1.0, 3.0)) * Mat4::from_rotation_y(0.7);
        let nm = normal_matrix(model);
        let n = nm.transform_vector3(Vec3::new(0.0, 0.0, 1.0)).normalize();
        assert!((n.length() - 1.0).abs() < 1e-4);
        let surface = model
            .transform_vector3(Vec3::new(1.0, 0.0, 0.0))
            .normalize();
        assert!(n.dot(surface).abs() < 1e-4);
    }
}

#[cfg(test)]
mod light_world_tests {
    use super::*;

    fn light_entity(world: &mut World, pos: Vec3, rot: Quat) -> Entity {
        let e = world.spawn();
        world
            .insert(
                e,
                Transform {
                    translation: pos,
                    rotation: rot,
                    ..Default::default()
                },
            )
            .ok();
        world
            .insert(
                e,
                Light {
                    color: [1.0, 1.0, 1.0],
                    intensity: 0.8,
                    casts_shadow: true,
                    ..Light::default()
                },
            )
            .ok();
        world.propagate();
        e
    }

    #[test]
    fn scene_change_reason_cases() {
        use gn_core::redraw::RedrawReason;
        let a = Some(LightData {
            kind: LightKind::Directional,
            direction: [0.0, 0.0, -1.0],
            position: [0.0; 3],
            color: [1.0, 1.0, 1.0],
            intensity: 1.0,
            range: 10.0,
            inner_angle: 30.0,
            outer_angle: 45.0,
            size: 1.0,
            casts_shadow: true,
        });
        let b = Some(LightData {
            kind: LightKind::Directional,
            direction: [1.0, 0.0, 0.0],
            position: [0.0; 3],
            color: [1.0, 1.0, 1.0],
            intensity: 1.0,
            range: 10.0,
            inner_angle: 30.0,
            outer_angle: 45.0,
            size: 1.0,
            casts_shadow: true,
        });
        assert_eq!(scene_change_reason(a, a, None), None);
        assert_eq!(
            scene_change_reason(a, b, None),
            Some(RedrawReason::SceneChanged)
        );
        assert_eq!(
            scene_change_reason(a, a, Some(true)),
            Some(RedrawReason::SceneChanged)
        );
        assert_eq!(
            scene_change_reason(a, a, Some(false)),
            Some(RedrawReason::SceneChanged)
        );
    }

    #[test]
    fn light_without_transform_uses_minus_z() {
        let mut world = World::new();
        let e = world.spawn();
        world
            .insert(
                e,
                Light {
                    color: [1.0, 1.0, 1.0],
                    intensity: 0.5,
                    casts_shadow: true,
                    ..Light::default()
                },
            )
            .ok();
        world.propagate();
        let l = world.light().unwrap();
        assert!((Vec3::from(l.direction) - Vec3::new(0.0, 0.0, -1.0)).length() < 1e-4);
        assert_eq!(l.intensity, 0.5);
    }
    #[test]
    fn no_light_returns_none() {
        let world = World::new();
        assert!(world.light().is_none());
    }

    #[test]
    fn rotation_zero_direction_is_minus_z() {
        let mut world = World::new();
        light_entity(&mut world, Vec3::ZERO, Quat::IDENTITY);
        let l = world.light().unwrap();
        assert!((Vec3::from(l.direction) - Vec3::new(0.0, 0.0, -1.0)).length() < 1e-4);
    }

    #[test]
    fn known_rotation_direction_raw() {
        let mut world = World::new();
        light_entity(
            &mut world,
            Vec3::ZERO,
            Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
        );
        let l = world.light().unwrap();
        assert!((Vec3::from(l.direction) - Vec3::new(-1.0, 0.0, 0.0)).length() < 1e-4);
    }

    #[test]
    fn two_lights_uses_first() {
        let mut world = World::new();
        light_entity(&mut world, Vec3::ZERO, Quat::IDENTITY);
        let e2 = world.spawn();
        world
            .insert(
                e2,
                Light {
                    color: [0.0, 1.0, 0.0],
                    intensity: 0.1,
                    casts_shadow: false,
                    ..Light::default()
                },
            )
            .ok();
        world.propagate();
        let l = world.light().unwrap();
        assert_eq!(l.intensity, 0.8);
    }

    /// 4e (D105): `directional_lights` devuelve todas las luces en el
    /// orden de `entities()` (índice de entidad), con su dirección
    /// global, color, intensidad y marca de sombra; sin luces, vacío.
    /// `directional_light` sigue siendo la primera de esa lista.
    #[test]
    fn directional_lights_returns_all_in_entity_order() {
        let mut world = World::new();
        assert!(world.lights().is_empty());
        assert!(world.light().is_none());

        // Una entidad sin luz entre medias no altera el orden.
        let _plain = world.spawn();
        let first = light_entity(&mut world, Vec3::ZERO, Quat::IDENTITY);
        let second = world.spawn();
        world
            .insert(
                second,
                Transform {
                    rotation: Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
                    ..Default::default()
                },
            )
            .unwrap();
        world
            .insert(
                second,
                Light {
                    color: [0.0, 1.0, 0.5],
                    intensity: 0.3,
                    casts_shadow: false,
                    ..Light::default()
                },
            )
            .unwrap();
        let third = world.spawn();
        world.insert(third, Transform::default()).unwrap();
        world
            .insert(
                third,
                Light {
                    color: [0.25, 0.5, 1.0],
                    intensity: 1.4,
                    casts_shadow: true,
                    ..Light::default()
                },
            )
            .unwrap();
        world.propagate();

        let lights = world.lights();
        assert_eq!(lights.len(), 3, "las tres luces del mundo: {lights:?}");
        assert_eq!(lights[0].intensity, 0.8);
        assert_eq!(lights[0].color, [1.0, 1.0, 1.0]);
        assert!(lights[0].casts_shadow);
        assert!(
            (Vec3::from(lights[0].direction) - Vec3::new(0.0, 0.0, -1.0)).length() < 1e-4,
            "la primera (identidad) apunta a -Z: {:?}",
            lights[0].direction
        );
        assert_eq!(lights[1].color, [0.0, 1.0, 0.5]);
        assert!(!lights[1].casts_shadow);
        assert!(
            (Vec3::from(lights[1].direction) - Vec3::new(-1.0, 0.0, 0.0)).length() < 1e-4,
            "la segunda (yaw 90°) apunta a -X: {:?}",
            lights[1].direction
        );
        assert_eq!(lights[2].intensity, 1.4);
        assert!(lights[2].casts_shadow);
        assert_eq!(
            world.light(),
            Some(lights[0]),
            "la primera de la lista es la luz histórica (D59)"
        );
        let _ = (first, second, third);
    }

    /// Tipos de luz: la posición global alimenta punto, foco y área; la
    /// direccional solo usa la dirección (-Z global).
    #[test]
    fn light_kinds_resolve_position_and_direction() {
        let mut world = World::new();
        let point = world.spawn();
        world
            .insert(
                point,
                Transform {
                    translation: Vec3::new(1.0, 2.0, 3.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world
            .insert(
                point,
                Light {
                    kind: LightKind::Point,
                    range: 7.0,
                    ..Light::default()
                },
            )
            .unwrap();
        let spot = world.spawn();
        world
            .insert(
                spot,
                Transform {
                    translation: Vec3::new(-1.0, 0.0, 0.0),
                    rotation: Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
                    ..Default::default()
                },
            )
            .unwrap();
        world
            .insert(
                spot,
                Light {
                    kind: LightKind::Spot,
                    inner_angle: 20.0,
                    outer_angle: 35.0,
                    ..Light::default()
                },
            )
            .unwrap();
        world.propagate();
        let lights = world.lights();
        assert_eq!(lights[0].kind, LightKind::Point);
        assert_eq!(lights[0].position, [1.0, 2.0, 3.0]);
        assert_eq!(lights[0].range, 7.0);
        assert_eq!(lights[1].kind, LightKind::Spot);
        assert_eq!(lights[1].position, [-1.0, 0.0, 0.0]);
        assert_eq!(lights[1].inner_angle, 20.0);
        assert_eq!(lights[1].outer_angle, 35.0);
        assert!((Vec3::from(lights[1].direction) - Vec3::new(-1.0, 0.0, 0.0)).length() < 1e-4);
    }

    /// El tipo y sus parámetros viajan al `.zen`; una escena antigua sin
    /// `kind` carga como direccional.
    #[test]
    fn light_kinds_and_parameters_survive_the_file() {
        let mut world = World::new();
        for (index, kind) in [
            LightKind::Directional,
            LightKind::Point,
            LightKind::Spot,
            LightKind::Area,
        ]
        .into_iter()
        .enumerate()
        {
            let entity = world.spawn();
            world.insert(entity, Transform::default()).unwrap();
            world
                .insert(
                    entity,
                    Light {
                        kind,
                        color: [0.1 * index as f32, 0.5, 0.9],
                        intensity: 2.0 + index as f32,
                        range: 5.0 + index as f32,
                        inner_angle: 15.0 + index as f32,
                        outer_angle: 40.0 + index as f32,
                        size: 1.5 + index as f32,
                        casts_shadow: index % 2 == 0,
                    },
                )
                .unwrap();
        }
        world.propagate();
        let json = world.to_scene(None).to_json().unwrap();
        let loaded = World::from_scene(&crate::SceneFile::from_json(&json).unwrap()).unwrap();
        let before: Vec<Light> = world
            .entities()
            .into_iter()
            .filter_map(|entity| world.light_of(entity))
            .collect();
        let after: Vec<Light> = loaded
            .entities()
            .into_iter()
            .filter_map(|entity| loaded.light_of(entity))
            .collect();
        assert_eq!(before, after, "tipo y parámetros sobreviven al archivo");

        let old = r#"{"version":1,"entities":[{"id":0,"light":{"color":[1.0,1.0,1.0],"intensity":2.0}}]}"#;
        let old_world = World::from_scene(&crate::SceneFile::from_json(old).unwrap()).unwrap();
        let light = old_world.light_of(old_world.entities()[0]).expect("luz");
        assert_eq!(
            light.kind,
            LightKind::Directional,
            "escena antigua = direccional"
        );
        assert_eq!(light.intensity, 2.0);
        assert!(light.casts_shadow);
    }
}

#[cfg(test)]
mod editor_api_tests {
    use super::*;

    #[test]
    fn entities_roots_children_name_and_transform() {
        let mut world = World::new();
        let root = world.spawn();
        world.insert(root, Name("raíz".into())).unwrap();
        let child = world.spawn();
        world.insert(child, Name("hija".into())).unwrap();
        world
            .insert(
                child,
                Transform {
                    translation: Vec3::new(1.0, 2.0, 3.0),
                    ..Default::default()
                },
            )
            .unwrap();
        let lone = world.spawn();
        world.set_parent(child, root).unwrap();

        assert_eq!(world.entities(), vec![root, child, lone]);
        assert_eq!(world.roots(), vec![root, lone]);
        assert_eq!(world.children(root), vec![child]);
        assert!(world.children(lone).is_empty());
        assert!(world.contains(child));
        assert_eq!(world.name_of(child).as_deref(), Some("hija"));
        assert_eq!(world.name_of(lone).as_deref(), Some(""));
        let transform = world.transform_of(child).expect("transform de la hija");
        assert_eq!(transform.translation, Vec3::new(1.0, 2.0, 3.0));
        assert!(world.mesh_renderer_of(child).is_none());
        assert!(world.global_transform_of(child).is_some());

        let mesh: Handle<MeshTag> = Handle::stale(3, 1);
        let material: Handle<MaterialTag> = Handle::stale(4, 2);
        world
            .insert(
                lone,
                MeshRenderer {
                    mesh: mesh.clone(),
                    material: material.clone(),
                },
            )
            .unwrap();
        let renderer = world
            .mesh_renderer_of(lone)
            .expect("MeshRenderer de la suelta");
        assert_eq!(renderer.mesh, mesh);
        assert_eq!(renderer.material, material);

        assert!(world.light_of(lone).is_none());
        let light = Light {
            color: [1.0, 0.5, 0.25],
            intensity: 0.7,
            casts_shadow: false,
            ..Light::default()
        };
        world.insert(lone, light).unwrap();
        assert_eq!(world.light_of(lone), Some(light));

        world.despawn(root);
        assert!(!world.contains(root));
        assert!(!world.contains(child), "el hijo cae con el padre");
        assert!(world.name_of(child).is_none());
        assert!(world.transform_of(child).is_none());
        assert_eq!(world.entities(), vec![lone]);
    }

    /// La transformación local del Collider se combina con la de la
    /// entidad: el offset desplaza, la rotación orienta y la escala
    /// multiplica (la efectiva es global × local).
    /// Una carpeta no aporta transformación: sus hijos conservan sus
    /// coordenadas de mundo aunque la carpeta cuelgue de un padre movido.
    #[test]
    fn folder_is_transparent_for_global_transforms() {
        let mut world = World::new();
        let moved = world.spawn();
        world
            .insert_transform(
                moved,
                Transform {
                    translation: Vec3::new(5.0, 0.0, 0.0),
                    ..Default::default()
                },
            )
            .unwrap();
        let folder = world.spawn_folder("Carpeta");
        world.set_parent(folder, moved).unwrap();
        let child = world.spawn();
        world
            .insert_transform(
                child,
                Transform {
                    translation: Vec3::new(1.0, 2.0, 3.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world.set_parent(child, folder).unwrap();
        world.propagate();
        let (_, _, translation) = world
            .global_transform_of(child)
            .expect("global del hijo")
            .to_scale_rotation_translation();
        assert!(
            (translation - Vec3::new(1.0, 2.0, 3.0)).length() < 1e-5,
            "la carpeta no desplaza a sus hijos: {translation:?}"
        );
        assert!(world.is_folder(folder));
        assert!(
            world.transform_of(folder).is_none(),
            "una carpeta no tiene Transform"
        );
        assert!(world.light_of(folder).is_none());
    }

    /// La paleta y los hexadecimales se resuelven; "" e inválidos no.
    #[test]
    fn folder_color_resolves_names_and_hex() {
        let resolve = |color: &str| {
            Folder {
                color: color.to_string(),
            }
            .resolve_folder_color()
        };
        assert_eq!(resolve(""), None, "vacío = color estándar");
        assert_eq!(resolve("blue"), Some([90, 150, 245]));
        assert_eq!(resolve("red"), Some([229, 72, 77]));
        assert_eq!(resolve("#3777DF"), Some([0x37, 0x77, 0xDF]));
        assert_eq!(
            resolve("#3777df"),
            Some([0x37, 0x77, 0xDF]),
            "acepta minúsculas"
        );
        assert_eq!(resolve("#GGGGGG"), None, "hex inválido");
        assert_eq!(resolve("naranja"), None, "nombre desconocido");
        assert_eq!(resolve("#12345"), None, "hex corto");
    }

    #[test]
    fn collider_local_transform_combines_with_the_entity() {
        let collider = Collider {
            offset: Vec3::new(1.0, 0.0, 0.0),
            rotation: [0.0, 90.0, 0.0],
            scale: Vec3::new(1.0, 2.0, 1.0),
            ..Default::default()
        };
        let point = collider.local_matrix().transform_point3(Vec3::X);
        assert!(
            (point - Vec3::new(1.0, 0.0, -1.0)).length() < 1e-5,
            "offset y rotación YXZ aplicados: {point:?}"
        );
        assert_eq!(
            collider.effective_scale(Vec3::splat(2.0)),
            Vec3::new(1.0, 2.0, 1.0),
            "la escala del collider es métrica: no la multiplica la de la entidad"
        );
        // La excepción es la forma Malla: sus vértices son los del modelo
        // visual, que sí está escalado.
        let mesh_collider = Collider {
            shape: ColliderShape::Mesh,
            ..collider
        };
        assert_eq!(
            mesh_collider.effective_scale(Vec3::splat(2.0)),
            Vec3::new(2.0, 4.0, 2.0)
        );
        // El offset va en metros: la escala de la entidad no lo multiplica,
        // pero su rotación sí lo orienta.
        let offset_collider = Collider {
            offset: Vec3::X,
            ..Default::default()
        };
        let point = offset_collider
            .wireframe_matrix(gn_math::Mat4::from_scale(Vec3::splat(10.0)))
            .transform_point3(Vec3::ZERO);
        assert!(
            (point - Vec3::X).length() < 1e-5,
            "con escala 10 el offset sigue siendo 1: {point:?}"
        );
        let point = offset_collider
            .wireframe_matrix(gn_math::Mat4::from_rotation_y(std::f32::consts::FRAC_PI_2))
            .transform_point3(Vec3::ZERO);
        assert!(
            (point - Vec3::new(0.0, 0.0, -1.0)).length() < 1e-5,
            "la rotación de la entidad orienta el offset: {point:?}"
        );
    }

    #[test]
    fn transform_properties_follow_the_components() {
        use super::TransformProperties;

        let mut world = World::new();
        let plain = world.spawn();
        let mesh = world.spawn();
        world
            .insert(
                mesh,
                MeshRenderer {
                    mesh: Handle::<MeshTag>::stale(0, 0),
                    material: Handle::<MaterialTag>::stale(0, 0),
                },
            )
            .unwrap();
        let light = world.spawn();
        world.insert(light, Light::default()).unwrap();
        let both = world.spawn();
        world
            .insert(
                both,
                MeshRenderer {
                    mesh: Handle::<MeshTag>::stale(0, 0),
                    material: Handle::<MaterialTag>::stale(0, 0),
                },
            )
            .unwrap();
        world.insert(both, Light::default()).unwrap();

        let all = TransformProperties {
            position: true,
            rotation: true,
            scale: true,
        };
        assert_eq!(world.transform_properties(plain), Some(all), "vacía: todo");
        assert_eq!(world.transform_properties(mesh), Some(all), "malla: todo");
        assert_eq!(
            world.transform_properties(light),
            Some(TransformProperties {
                position: true,
                rotation: true,
                scale: false,
            }),
            "luz: sin escala (una luz no tiene tamaño)"
        );
        assert_eq!(
            world.transform_properties(both).map(|props| props.scale),
            Some(false),
            "malla y luz a la vez: manda la luz, sin escala"
        );

        world.despawn(light);
        assert_eq!(
            world.transform_properties(light),
            None,
            "entidad muerta: sin propiedades"
        );
    }

    /// Entidad vacía: sin Transform; sus hijos heredan identidad. Añadir
    /// y quitar Transform lo mete y lo saca del espacio.
    #[test]
    fn empty_entity_has_no_transform_and_children_fall_back_to_identity() {
        let mut world = World::new();
        let parent = world.spawn_empty();
        assert_eq!(world.transform_of(parent), None);
        assert_eq!(world.global_transform_of(parent), None);

        let child = world.spawn();
        world
            .insert(
                child,
                Transform {
                    translation: Vec3::new(1.0, 2.0, 3.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world.set_parent(child, parent).unwrap();
        world.propagate();
        assert!(
            world
                .global_transform_of(child)
                .unwrap()
                .abs_diff_eq(Mat4::from_translation(Vec3::new(1.0, 2.0, 3.0)), 1e-6),
            "un padre sin Transform no aporta espacio: identidad"
        );

        // Añadirlo lo hace participar (y crea su GlobalTransform).
        world
            .insert_transform(
                parent,
                Transform {
                    translation: Vec3::new(10.0, 0.0, 0.0),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(world.global_transform_of(parent).is_some());
        assert!(
            world
                .global_transform_of(child)
                .unwrap()
                .abs_diff_eq(Mat4::from_translation(Vec3::new(11.0, 2.0, 3.0)), 1e-6),
            "con Transform, el hijo se compone con el padre"
        );

        // Quitarlo lo deja fuera otra vez.
        world.remove_transform(parent);
        assert_eq!(world.transform_of(parent), None);
        assert_eq!(world.global_transform_of(parent), None);
        assert!(
            world
                .global_transform_of(child)
                .unwrap()
                .abs_diff_eq(Mat4::from_translation(Vec3::new(1.0, 2.0, 3.0)), 1e-6),
            "sin Transform vuelve a la identidad"
        );
    }
    #[test]
    fn camera_view_projection_is_reverse_z_and_ignores_scale() {
        use crate::{CameraComponent, CameraProjection};
        let camera = CameraComponent {
            projection: CameraProjection::Perspective { fov_degrees: 60.0 },
            near: 0.1,
            far: 100.0,
            is_main: false,
        };
        let view_proj = camera.view_projection(&Mat4::IDENTITY, 16.0 / 9.0);
        let depth = |z: f32| {
            let clip = view_proj * Vec4::new(0.0, 0.0, z, 1.0);
            clip.z / clip.w
        };
        assert!(
            (depth(-0.1) - 1.0).abs() < 1e-3,
            "near → 1: {}",
            depth(-0.1)
        );
        assert!(depth(-100.0).abs() < 1e-3, "far → 0: {}", depth(-100.0));
        assert!(depth(-1.0) > depth(-10.0), "más cerca = más profundidad");

        // La escala del Transform no afecta a la vista de la cámara.
        let scaled = Mat4::from_scale(Vec3::splat(10.0));
        assert_eq!(
            camera.view_projection(&Mat4::IDENTITY, 1.0),
            camera.view_projection(&scaled, 1.0),
            "la escala se ignora"
        );
    }

    #[test]
    fn orthographic_camera_maps_size_to_the_vertical_range() {
        use crate::{CameraComponent, CameraProjection};
        let camera = CameraComponent {
            projection: CameraProjection::Orthographic { size: 10.0 },
            near: 0.1,
            far: 100.0,
            is_main: false,
        };
        let view_proj = camera.view_projection(&Mat4::IDENTITY, 1.0);
        let ndc_y = |y: f32| {
            let clip = view_proj * Vec4::new(0.0, y, -1.0, 1.0);
            clip.y / clip.w
        };
        assert!(
            (ndc_y(5.0) - 1.0).abs() < 1e-4,
            "media altura visible arriba"
        );
        assert!((ndc_y(-5.0) + 1.0).abs() < 1e-4, "y abajo");
    }

    #[test]
    fn active_camera_prefers_main_then_first_with_transform() {
        use crate::CameraComponent;
        let mut world = World::new();
        let first = world.spawn();
        world.insert(first, CameraComponent::default()).unwrap();
        let main = world.spawn();
        world
            .insert(
                main,
                CameraComponent {
                    is_main: true,
                    ..Default::default()
                },
            )
            .unwrap();
        let no_transform = world.spawn_empty();
        world
            .insert(no_transform, CameraComponent::default())
            .unwrap();
        assert_eq!(world.active_camera(), Some(main), "la principal manda");

        // Sin ninguna principal: la primera con Transform (por índice).
        world.insert(main, CameraComponent::default()).unwrap();
        assert_eq!(world.active_camera(), Some(first));

        // Sin cámaras con Transform no hay cámara activa.
        world.remove_transform(first);
        world.remove_transform(main);
        assert_eq!(world.active_camera(), None);
    }

    /// D127: una entidad es 2D o 3D, nunca las dos. El rechazo es limpio
    /// (`IncompatibleSpatial`) y no deja el componente a medias.
    #[test]
    fn spatial_2d_and_3d_components_are_mutually_exclusive() {
        let mut world = World::new();
        let ui = world.spawn_empty();
        world.insert(ui, Ui::default()).unwrap();
        world.insert(ui, Transform2D::default()).unwrap();
        assert_eq!(
            world.insert(ui, Transform::default()),
            Err(SceneError::IncompatibleSpatial)
        );
        assert_eq!(
            world.insert_transform(ui, Transform::default()),
            Err(SceneError::IncompatibleSpatial)
        );
        assert!(!world.has_spatial_3d(ui));
        for component in [
            world.insert(ui, Collider::default()),
            world.insert(ui, Physics::default()),
            world.insert(ui, Light::default()),
            world.insert(ui, CameraComponent::default()),
        ] {
            assert_eq!(component, Err(SceneError::IncompatibleSpatial));
        }

        // Entidad 3D normal: UI y Transform2D rechazados.
        let cube = world.spawn();
        assert_eq!(
            world.insert(cube, Ui::default()),
            Err(SceneError::IncompatibleSpatial)
        );
        assert_eq!(
            world.insert(cube, Transform2D::default()),
            Err(SceneError::IncompatibleSpatial)
        );
        assert!(world.has_spatial_3d(cube));
        assert!(!world.has_spatial_2d(cube));
    }

    /// D127: incidental fija el plano XY; diegética elige XY/XZ/ZY y la capa
    /// nunca baja de 1.
    #[test]
    fn incidental_ui_forces_xy_and_diegetic_keeps_its_plane() {
        let mut world = World::new();
        let ui = world.spawn_empty();
        world.insert(ui, Ui::default()).unwrap();
        world
            .insert(
                ui,
                Transform2D {
                    plane: UiPlane::Xz,
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(
            world.transform2d_of(ui).unwrap().plane,
            UiPlane::Xy,
            "incidental siempre XY"
        );

        world
            .insert(
                ui,
                Ui {
                    presence: UiPresence::Diegetic,
                    layer: 0,
                    show_in_viewport: true,
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(world.ui_of(ui).unwrap().layer, 1, "capa mínima 1");
        world
            .insert(
                ui,
                Transform2D {
                    plane: UiPlane::Zy,
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(
            world.transform2d_of(ui).unwrap().plane,
            UiPlane::Zy,
            "diegética elige plano"
        );

        world
            .insert(
                ui,
                Ui {
                    presence: UiPresence::Incidental,
                    layer: 2,
                    show_in_viewport: true,
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(
            world.transform2d_of(ui).unwrap().plane,
            UiPlane::Xy,
            "volver a incidental vuelve a fijar XY"
        );
    }

    /// D128: el hit-test respeta capa y, a igual capa, el orden jerárquico;
    /// ignora invisibles/deshabilitadas y tiene en cuenta la rotación.
    #[test]
    fn hit_test_respects_layer_order_visibility_and_rotation() {
        let mut world = World::new();
        let bottom = world.spawn_empty();
        let top = world.spawn_empty();
        let rect = |entity, layer, order, visible, enabled| UiHitRect {
            entity,
            position: Vec2::ZERO,
            size: Vec2::new(100.0, 50.0),
            rotation: 0.0,
            layer,
            order,
            visible,
            enabled,
            clip_rect: None,
        };
        assert_eq!(
            hit_test_ui(
                &[rect(bottom, 1, 10, true, true), rect(top, 2, 0, true, true)],
                Vec2::ZERO
            ),
            Some(top),
            "la capa manda sobre el orden"
        );
        assert_eq!(
            hit_test_ui(
                &[rect(bottom, 1, 0, true, true), rect(top, 1, 5, true, true)],
                Vec2::ZERO
            ),
            Some(top),
            "misma capa: gana el dibujado después"
        );
        assert_eq!(
            hit_test_ui(&[rect(top, 2, 0, false, true)], Vec2::ZERO),
            None,
            "invisible no captura"
        );
        assert_eq!(
            hit_test_ui(&[rect(top, 2, 0, true, false)], Vec2::ZERO),
            None,
            "deshabilitada no captura"
        );
        assert_eq!(
            hit_test_ui(&[rect(top, 2, 0, true, true)], Vec2::new(60.0, 0.0)),
            None,
            "fuera del rectángulo"
        );
        // Rotada 90 grados: el alto (50) pasa a ser el ancho y viceversa.
        let rotated = UiHitRect {
            rotation: 90.0,
            ..rect(top, 1, 0, true, true)
        };
        assert_eq!(hit_test_ui(&[rotated], Vec2::new(0.0, 45.0)), Some(top));
        assert_eq!(hit_test_ui(&[rotated], Vec2::new(45.0, 0.0)), None);
    }

    /// D128: el orden de dibujo es en profundidad desde las raíces y es el
    /// desempate entre elementos de la misma capa.
    #[test]
    fn draw_order_is_depth_first_and_ties_are_broken_by_it() {
        let mut world = World::new();
        let first = world.spawn_empty();
        let child = world.spawn_empty();
        let second = world.spawn_empty();
        world.set_parent(child, first).unwrap();
        assert_eq!(world.draw_order(), vec![first, child, second]);
        let rect = |entity, order| UiHitRect {
            entity,
            position: Vec2::ZERO,
            size: Vec2::splat(10.0),
            rotation: 0.0,
            layer: 1,
            order,
            visible: true,
            enabled: true,
            clip_rect: None,
        };
        assert_eq!(
            hit_test_ui(&[rect(first, 0), rect(child, 1)], Vec2::ZERO),
            Some(child)
        );
        assert_eq!(
            hit_test_ui(
                &[rect(first, 0), rect(child, 1), rect(second, 2)],
                Vec2::ZERO
            ),
            Some(second)
        );
    }

    /// D128: la máquina de entrada emite hover, pulsación, suelta y click
    /// solo al elemento superior, y no hay click si se suelta fuera.
    #[test]
    fn ui_input_state_emits_hover_press_release_and_click() {
        let mut world = World::new();
        let bottom = world.spawn_empty();
        let top = world.spawn_empty();
        let rect = |entity, layer| UiHitRect {
            entity,
            position: Vec2::ZERO,
            size: Vec2::splat(10.0),
            rotation: 0.0,
            layer,
            order: 0,
            visible: true,
            enabled: true,
            clip_rect: None,
        };
        let rects = [rect(bottom, 1), rect(top, 2)];
        let mut input = UiInputState::default();
        assert_eq!(
            input.update(&rects, Some(Vec2::ZERO), false, false, false),
            vec![UiInputEvent::HoverEnter(top)]
        );
        assert_eq!(
            input.update(&rects, Some(Vec2::ZERO), true, true, false),
            vec![UiInputEvent::Pressed(top)]
        );
        assert_eq!(
            input.update(&rects, Some(Vec2::ZERO), false, false, true),
            vec![UiInputEvent::Released(top), UiInputEvent::Click(top)]
        );
        assert_eq!(
            input.update(&rects, Some(Vec2::new(50.0, 0.0)), false, false, false),
            vec![UiInputEvent::HoverExit(top)]
        );

        // Pulsar dentro y soltar fuera: suelta sin click.
        let _ = input.update(&rects, Some(Vec2::ZERO), false, false, false);
        let _ = input.update(&rects, Some(Vec2::ZERO), true, true, false);
        assert_eq!(
            input.update(&rects, Some(Vec2::new(50.0, 0.0)), false, false, true),
            vec![UiInputEvent::HoverExit(top), UiInputEvent::Released(top)]
        );
    }

    /// D130: `position` es la esquina superior izquierda; el centro del
    /// rectángulo suma la mitad del tamaño girada.
    #[test]
    fn rect_center_offsets_half_the_size_rotated() {
        let global = GlobalTransform2D {
            position: Vec2::new(10.0, 20.0),
            rotation: 0.0,
            anchor: Vec3::ZERO,
            size: Vec2::new(100.0, 40.0),
            basis: Mat3::IDENTITY,
        };
        assert_eq!(global.rect_center(), Vec2::new(60.0, 40.0));
        let rotated = GlobalTransform2D {
            rotation: 90.0,
            ..global
        };
        let center = rotated.rect_center();
        // (50, 20) girado 90° con Y hacia abajo = (-20, 50).
        assert!(
            (center - Vec2::new(-10.0, 70.0)).length() < 1e-4,
            "{center:?}"
        );
    }

    /// D133: anchor/dock se resuelven respecto al viewport y se recalculan al
    /// cambiar el tamaño de ventana.
    #[test]
    fn anchor_and_dock_resolve_against_viewport_size() {
        let mut world = World::new();
        world.set_ui_viewport(1280.0, 720.0);

        // Anchor bottom_right: desplazamiento (-10,-20) desde la esquina
        // inferior derecha, sin deformar el elemento.
        let anchored = world.spawn_empty();
        world
            .insert(
                anchored,
                Ui {
                    anchor: UiAnchor::BOTTOM_RIGHT,
                    ..Default::default()
                },
            )
            .unwrap();
        world
            .insert(
                anchored,
                Transform2D {
                    position: Vec2::new(-10.0, -20.0),
                    size: Vec2::new(100.0, 40.0),
                    ..Default::default()
                },
            )
            .unwrap();

        // Anchor center: centrado sin desplazamiento.
        let centered = world.spawn_empty();
        world
            .insert(
                centered,
                Ui {
                    anchor: UiAnchor::CENTER,
                    ..Default::default()
                },
            )
            .unwrap();
        world
            .insert(
                centered,
                Transform2D {
                    position: Vec2::ZERO,
                    size: Vec2::new(100.0, 40.0),
                    ..Default::default()
                },
            )
            .unwrap();

        // Dock top: pegado arriba, ancho completo del viewport.
        let top = world.spawn_empty();
        world
            .insert(
                top,
                Ui {
                    dock: UiDock::Top,
                    ..Default::default()
                },
            )
            .unwrap();
        world
            .insert(
                top,
                Transform2D {
                    position: Vec2::new(0.0, 5.0),
                    size: Vec2::new(80.0, 30.0),
                    ..Default::default()
                },
            )
            .unwrap();

        // Dock fill: rellena el viewport completo.
        let fill = world.spawn_empty();
        world
            .insert(
                fill,
                Ui {
                    dock: UiDock::Fill,
                    ..Default::default()
                },
            )
            .unwrap();
        world
            .insert(
                fill,
                Transform2D {
                    position: Vec2::ZERO,
                    size: Vec2::new(1.0, 1.0),
                    ..Default::default()
                },
            )
            .unwrap();

        world.propagate();

        let g_anchored = world.global_transform2d_of(anchored).unwrap();
        assert_eq!(g_anchored.position, Vec2::new(1170.0, 660.0));
        assert_eq!(g_anchored.size, Vec2::new(100.0, 40.0));

        let g_center = world.global_transform2d_of(centered).unwrap();
        assert_eq!(g_center.position, Vec2::new(590.0, 340.0));

        let g_top = world.global_transform2d_of(top).unwrap();
        assert_eq!(g_top.position, Vec2::new(0.0, 5.0));
        assert_eq!(g_top.size, Vec2::new(1280.0, 30.0));

        let g_fill = world.global_transform2d_of(fill).unwrap();
        assert_eq!(g_fill.position, Vec2::ZERO);
        assert_eq!(g_fill.size, Vec2::new(1280.0, 720.0));

        // Cambia el viewport: la posición/tamaño se resuelven de nuevo.
        world.set_ui_viewport(1920.0, 1080.0);

        let g_anchored = world.global_transform2d_of(anchored).unwrap();
        assert_eq!(
            g_anchored.position,
            Vec2::new(1810.0, 1020.0),
            "bottom_right conserva desplazamiento relativo"
        );
        assert_eq!(g_anchored.size, Vec2::new(100.0, 40.0), "sin deformar");

        let g_center = world.global_transform2d_of(centered).unwrap();
        assert_eq!(g_center.position, Vec2::new(910.0, 520.0));

        let g_top = world.global_transform2d_of(top).unwrap();
        assert_eq!(g_top.size, Vec2::new(1920.0, 30.0), "dock top estira ancho");

        let g_fill = world.global_transform2d_of(fill).unwrap();
        assert_eq!(g_fill.size, Vec2::new(1920.0, 1080.0));
    }
}

/// Intersección rayo 3D ↔ plano UI diegético (D134). Devuelve las
/// coordenadas locales 2D (esquina superior izquierda = (0,0)) si el rayo
/// golpea dentro del rectángulo, o `None` en caso contrario. `anchor` es el
/// origen mundial del rect, `rotation_deg` la rotación en el plano.
pub fn ray_intersect_ui_plane(
    plane: UiPlane,
    ray_origin: Vec3,
    ray_dir: Vec3,
    anchor: Vec3,
    rotation_deg: f32,
    size: Vec2,
    basis: Mat3,
) -> Option<Vec2> {
    let (u_axis, v_axis) = plane.axes();
    // Ejes y normal transformados por la base del padre 3D.
    let u_world = basis * u_axis;
    let v_world = basis * v_axis;
    let normal = u_world.cross(v_world).normalize_or_zero();
    if normal.length_squared() < 1e-12 {
        return None;
    }
    let denom = ray_dir.dot(normal);
    if denom.abs() < 1e-6 {
        return None;
    }
    let t = (anchor - ray_origin).dot(normal) / denom;
    if t < 0.0 {
        return None;
    }
    let hit = ray_origin + ray_dir * t;
    // Coordenadas en el plano deshaciendo la base.
    let local = basis.inverse() * (hit - anchor);
    let du = local.dot(u_axis);
    let dv = local.dot(v_axis);
    // Rotación inversa en el plano.
    let rad = -rotation_deg.to_radians();
    let (c, s) = (rad.cos(), rad.sin());
    let u = c * du + s * dv;
    let v = -s * du + c * dv;
    if u < 0.0 || v < 0.0 || u > size.x || v > size.y {
        return None;
    }
    Some(Vec2::new(u, v))
}

#[cfg(test)]
mod diegetic_raycast_tests {
    use super::*;
    #[test]
    fn ray_hits_xy_plane_center() {
        let hit = ray_intersect_ui_plane(
            UiPlane::Xy,
            Vec3::new(50.0, 25.0, 10.0),
            Vec3::new(0.0, 0.0, -1.0),
            Vec3::ZERO,
            0.0,
            Vec2::new(100.0, 50.0),
            Mat3::IDENTITY,
        );
        assert!(hit.is_some());
        let h = hit.unwrap();
        assert!((h.x - 50.0).abs() < 1e-3);
        assert!((h.y - 25.0).abs() < 1e-3);
    }
    #[test]
    fn ray_hits_rotated_panel_45deg() {
        // Panel rotado 45° en el plano XY vía basis (rotation_3d).
        let basis = Mat3::from_rotation_z(45.0_f32.to_radians());
        let size = Vec2::new(100.0, 50.0);
        // Rayo vertical sobre el centro del panel rotado (anchor 0,0).
        let hit = ray_intersect_ui_plane(
            UiPlane::Xy,
            Vec3::new(0.0, 0.0, 10.0),
            Vec3::new(0.0, 0.0, -1.0),
            Vec3::ZERO,
            0.0,
            size,
            basis,
        );
        assert!(
            hit.is_some(),
            "el rayo debe golpear el centro del panel rotado"
        );
    }
    #[test]
    fn ray_hits_rotated_panel_90deg_via_rotation_deg() {
        let size = Vec2::new(100.0, 50.0);
        // Rotación en el plano (rotation_deg) 90°.
        let hit = ray_intersect_ui_plane(
            UiPlane::Xy,
            Vec3::new(25.0, -25.0, 10.0),
            Vec3::new(0.0, 0.0, -1.0),
            Vec3::ZERO,
            90.0,
            size,
            Mat3::IDENTITY,
        );
        assert!(hit.is_some(), "el rayo debe golpear el panel rotado 90°");
    }
    #[test]
    fn ray_misses_outside_rect() {
        let hit = ray_intersect_ui_plane(
            UiPlane::Xy,
            Vec3::new(200.0, 25.0, 10.0),
            Vec3::new(0.0, 0.0, -1.0),
            Vec3::ZERO,
            0.0,
            Vec2::new(100.0, 50.0),
            Mat3::IDENTITY,
        );
        assert!(hit.is_none());
    }
}

/// Resolucion virtual fija para UI incidental (HUD 2D).
pub const VIRTUAL_UI_WIDTH: f32 = 1000.0;
pub const VIRTUAL_UI_HEIGHT: f32 = 1000.0;

/// Proyecta un `UiHitRect` del lienzo virtual 1000x1000 al área de juego.
pub fn project_virtual_ui_to_screen(
    mut rect: UiHitRect,
    game_area: (f32, f32, f32, f32),
) -> UiHitRect {
    let (gx, gy, gw, gh) = game_area;
    if gw == 0.0 || gh == 0.0 {
        return rect;
    }
    let sx = gw / 1000.0;
    let sy = gh / 1000.0;
    rect.position.x = gx + rect.position.x * sx;
    rect.position.y = gy + rect.position.y * sy;
    rect.size.x *= sx;
    rect.size.y *= sy;
    if let Some((min, max)) = rect.clip_rect {
        rect.clip_rect = Some((
            Vec2::new(gx + min.x * sx, gy + min.y * sy),
            Vec2::new(gx + max.x * sx, gy + max.y * sy),
        ));
    }
    rect
}
