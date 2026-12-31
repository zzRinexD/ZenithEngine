//! Archivo de escena (guardar/cargar): formato versionado en JSON.
//!
//! Los handles de malla, material y entidad son generacionales y no valen
//! entre sesiones (D55), así que el archivo guarda datos semánticos
//! ([`MeshSource`], ids propios) y quien carga reconstruye los handles.
//!
//! El orden de las entidades en el archivo es un recorrido en profundidad
//! desde las raíces (hijos en su orden real): al recargar se crean en ese
//! mismo orden, así que se conservan el orden de las raíces y el de los
//! hermanos sin datos extra.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use gn_math::{Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::{
    Entity, Light, LightKind, Name, ParentInverse, SceneError, Transform, Transform2D, Ui,
    UiAnchor, UiDock, UiPlane, UiPresence, World,
};

/// Versión del formato de archivo de escena. Se rechaza cualquier otra.
pub const SCENE_VERSION: u32 = 1;

/// Descriptor semántico de la malla de una entidad: lo que sí sobrevive a
/// una sesión (el `Handle<MeshTag>` no). El editor lo usa al cargar para
/// volver a pedir la malla viva al renderer.
///
/// En el archivo se escribe como texto: el nombre de la primitiva
/// (`"cube"`) o la ruta relativa al proyecto de un modelo, con barras `/`
/// (`"assets/models/avocado.glb"`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum MeshSource {
    Cube,
    Sphere,
    Capsule,
    Plane,
    /// Componente Mesh presente pero sin fuente asignada: la entidad no
    /// dibuja nada (estado «Ninguno» del Inspector).
    Unassigned,
    /// Modelo cargado de un archivo: ruta relativa a la raíz del
    /// proyecto con barras `/` (igual en Windows y Linux).
    Model(String),
    /// Pieza concreta de un modelo glTF/GLB (índice en `ModelData::pieces`).
    /// Se guarda como `<ruta>#<pieza>`.
    ModelPiece {
        path: String,
        piece: usize,
    },
}

/// ¿La ruta apunta a un modelo glTF/GLB?
fn is_model_path(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("glb") || extension.eq_ignore_ascii_case("gltf")
        })
}

/// Separa `<ruta>#<índice>` si el sufijo es un entero no negativo.
fn split_model_reference(path: &str) -> Option<(&str, usize)> {
    let (base, index) = path.rsplit_once('#')?;
    if base.is_empty() {
        return None;
    }
    Some((base, index.parse::<usize>().ok()?))
}

impl MeshSource {
    /// Texto del descriptor tal como se guarda en el archivo.
    pub fn as_str(&self) -> String {
        match self {
            MeshSource::Cube => "cube".into(),
            MeshSource::Sphere => "sphere".into(),
            MeshSource::Capsule => "capsule".into(),
            MeshSource::Plane => "plane".into(),
            MeshSource::Unassigned => "none".into(),
            MeshSource::Model(path) => path.clone(),
            MeshSource::ModelPiece { path, piece } => format!("{path}#{piece}"),
        }
    }

    /// Ruta del modelo (barras `/`) si la malla viene de un archivo.
    pub fn model_path(&self) -> Option<&str> {
        match self {
            MeshSource::Model(path) | MeshSource::ModelPiece { path, .. } => Some(path),
            _ => None,
        }
    }

    /// Índice de la pieza si la malla referencia una pieza concreta del
    /// modelo (`None` = modelo entero, todas las primitivas).
    pub fn piece_index(&self) -> Option<usize> {
        match self {
            MeshSource::ModelPiece { piece, .. } => Some(*piece),
            _ => None,
        }
    }
}

impl std::str::FromStr for MeshSource {
    type Err = String;

    /// Nombre de una primitiva, ruta de un modelo o `<ruta>#<pieza>` (se
    /// normaliza a barras `/`).
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Ok(match text {
            "cube" => MeshSource::Cube,
            "sphere" => MeshSource::Sphere,
            "capsule" => MeshSource::Capsule,
            "plane" => MeshSource::Plane,
            "none" => MeshSource::Unassigned,
            "" => return Err("descriptor de malla vacío".into()),
            raw => {
                let path = raw.replace('\\', "/");
                if let Some((base, piece)) = split_model_reference(&path) {
                    if is_model_path(base) {
                        return Ok(MeshSource::ModelPiece {
                            path: base.to_string(),
                            piece,
                        });
                    }
                }
                MeshSource::Model(path)
            }
        })
    }
}

impl Serialize for MeshSource {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.as_str())
    }
}

impl<'de> Deserialize<'de> for MeshSource {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

/// Descriptor semántico de la textura de una entidad (componente Texture
/// opcional), como [`MeshSource`]: se guarda como texto («none», ruta de
/// imagen o ruta de modelo, con barras `/`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TextureSource {
    /// Componente Texture presente pero sin fuente: aspecto por defecto.
    Unassigned,
    /// Imagen del proyecto (PNG/JPEG/WebP/TGA).
    Image(String),
    /// Textura base embebida en un modelo glTF/GLB (legado, sin índice).
    Model(String),
    /// Imagen embebida concreta de un modelo glTF/GLB (índice en
    /// `ModelData::images`). Se guarda como `<ruta>#<imagen>`.
    ModelImage { path: String, image: usize },
}

impl TextureSource {
    /// Texto del descriptor tal como se guarda en el archivo.
    pub fn as_str(&self) -> String {
        match self {
            TextureSource::Unassigned => "none".into(),
            TextureSource::Image(path) | TextureSource::Model(path) => path.clone(),
            TextureSource::ModelImage { path, image } => format!("{path}#{image}"),
        }
    }

    /// Ruta del archivo fuente (imagen o modelo), si la hay.
    pub fn path(&self) -> Option<&str> {
        match self {
            TextureSource::Unassigned => None,
            TextureSource::Image(path) | TextureSource::Model(path) => Some(path),
            TextureSource::ModelImage { path, .. } => Some(path),
        }
    }

    /// Índice de la imagen embebida si la textura referencia una concreta.
    pub fn image_index(&self) -> Option<usize> {
        match self {
            TextureSource::ModelImage { image, .. } => Some(*image),
            _ => None,
        }
    }
}

impl std::str::FromStr for TextureSource {
    type Err = String;

    /// «none», una ruta de imagen, una ruta de modelo o `<ruta>#<imagen>`.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text == "none" {
            return Ok(TextureSource::Unassigned);
        }
        if text.is_empty() {
            return Err("descriptor de textura vacío".into());
        }
        let path = text.replace('\\', "/");
        if let Some((base, image)) = split_model_reference(&path) {
            if is_model_path(base) {
                return Ok(TextureSource::ModelImage {
                    path: base.to_string(),
                    image,
                });
            }
        }
        if is_model_path(&path) {
            return Ok(TextureSource::Model(path));
        }
        Ok(TextureSource::Image(path))
    }
}

impl Serialize for TextureSource {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.as_str())
    }
}

impl<'de> Deserialize<'de> for TextureSource {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

/// Modo de repetición de una textura en el espacio UV.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextureWrapMode {
    #[default]
    Repeat,
    Clamp,
}

/// Transformación y modo de mapeo UV de la textura de una entidad.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TextureMapping {
    #[serde(default)]
    pub wrap_mode: TextureWrapMode,
    #[serde(default = "default_uv_tiling")]
    pub uv_tiling: [f32; 2],
    #[serde(default)]
    pub uv_offset: [f32; 2],
    #[serde(default)]
    pub uv_rotation: f32,
}

fn default_uv_tiling() -> [f32; 2] {
    [1.0, 1.0]
}

impl Default for TextureMapping {
    fn default() -> Self {
        Self {
            wrap_mode: TextureWrapMode::default(),
            uv_tiling: [1.0, 1.0],
            uv_offset: [0.0, 0.0],
            uv_rotation: 0.0,
        }
    }
}

/// Pose de cámara guardada con la escena (posición y ángulos de mirada).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CameraPose {
    pub position: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
}

/// Luz serializada (el color es lineal, como en [`Light`]).
/// Los campos nuevos tienen default: las escenas antiguas cargan como
/// direccional.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LightFile {
    #[serde(default)]
    pub kind: LightKindFile,
    pub color: [f32; 3],
    pub intensity: f32,
    #[serde(default = "default_casts_shadow")]
    pub casts_shadow: bool,
    #[serde(default = "default_light_range")]
    pub range: f32,
    #[serde(default = "default_light_inner")]
    pub inner_angle: f32,
    #[serde(default = "default_light_outer")]
    pub outer_angle: f32,
    #[serde(default = "default_light_size")]
    pub size: f32,
}

/// Tipo de luz serializado.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LightKindFile {
    #[default]
    Directional,
    Point,
    Spot,
    Area,
}

fn default_casts_shadow() -> bool {
    true
}

fn default_light_range() -> f32 {
    Light::default().range
}

fn default_light_inner() -> f32 {
    Light::default().inner_angle
}

fn default_light_outer() -> f32 {
    Light::default().outer_angle
}

fn default_light_size() -> f32 {
    Light::default().size
}

impl From<LightKind> for LightKindFile {
    fn from(kind: LightKind) -> Self {
        match kind {
            LightKind::Directional => LightKindFile::Directional,
            LightKind::Point => LightKindFile::Point,
            LightKind::Spot => LightKindFile::Spot,
            LightKind::Area => LightKindFile::Area,
        }
    }
}

impl From<LightKindFile> for LightKind {
    fn from(kind: LightKindFile) -> Self {
        match kind {
            LightKindFile::Directional => LightKind::Directional,
            LightKindFile::Point => LightKind::Point,
            LightKindFile::Spot => LightKind::Spot,
            LightKindFile::Area => LightKind::Area,
        }
    }
}

impl From<Light> for LightFile {
    fn from(light: Light) -> Self {
        Self {
            kind: light.kind.into(),
            color: light.color,
            intensity: light.intensity,
            casts_shadow: light.casts_shadow,
            range: light.range,
            inner_angle: light.inner_angle,
            outer_angle: light.outer_angle,
            size: light.size,
        }
    }
}

impl From<LightFile> for Light {
    fn from(light: LightFile) -> Self {
        Self {
            kind: light.kind.into(),
            color: light.color,
            intensity: light.intensity,
            casts_shadow: light.casts_shadow,
            range: light.range,
            inner_angle: light.inner_angle,
            outer_angle: light.outer_angle,
            size: light.size,
        }
    }
}

fn default_rotation() -> [f32; 4] {
    [0.0, 0.0, 0.0, 1.0]
}

fn default_scale() -> [f32; 3] {
    [1.0, 1.0, 1.0]
}

fn default_contact_offset() -> f32 {
    0.01
}

/// Proyección serializada del componente cámara.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ProjectionFile {
    Perspective { fov_degrees: f32 },
    Orthographic { size: f32 },
}

/// Cámara serializada de una entidad (componente Camera).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CameraFile {
    pub projection: ProjectionFile,
    pub near: f32,
    pub far: f32,
    #[serde(default)]
    pub is_main: bool,
}

impl From<crate::CameraComponent> for CameraFile {
    fn from(camera: crate::CameraComponent) -> Self {
        Self {
            projection: match camera.projection {
                crate::CameraProjection::Perspective { fov_degrees } => {
                    ProjectionFile::Perspective { fov_degrees }
                }
                crate::CameraProjection::Orthographic { size } => {
                    ProjectionFile::Orthographic { size }
                }
            },
            near: camera.near,
            far: camera.far,
            is_main: camera.is_main,
        }
    }
}

impl From<CameraFile> for crate::CameraComponent {
    fn from(camera: CameraFile) -> Self {
        Self {
            projection: match camera.projection {
                ProjectionFile::Perspective { fov_degrees } => {
                    crate::CameraProjection::Perspective { fov_degrees }
                }
                ProjectionFile::Orthographic { size } => {
                    crate::CameraProjection::Orthographic { size }
                }
            },
            near: camera.near,
            far: camera.far,
            is_main: camera.is_main,
        }
    }
}

/// Forma del collider serializada.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColliderShapeFile {
    #[default]
    Box,
    Sphere,
    Capsule,
    Mesh,
    Plane,
}

/// Collider serializado de una entidad (componente Collider).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ColliderFile {
    #[serde(default)]
    pub shape: ColliderShapeFile,
    #[serde(default = "default_friction")]
    pub friction: f32,
    #[serde(default)]
    pub restitution: f32,
    #[serde(default)]
    pub is_trigger: bool,
    /// Transformación local de la colisión respecto a la entidad (campos
    /// opcionales: las escenas anteriores cargan con los valores por
    /// defecto).
    #[serde(default)]
    pub offset: [f32; 3],
    #[serde(default)]
    pub rotation: [f32; 3],
    #[serde(default = "default_scale")]
    pub scale: [f32; 3],
    #[serde(default = "default_contact_offset")]
    pub contact_offset: f32,
}

fn default_friction() -> f32 {
    0.5
}

impl From<crate::Collider> for ColliderFile {
    fn from(collider: crate::Collider) -> Self {
        Self {
            shape: match collider.shape {
                crate::ColliderShape::Box => ColliderShapeFile::Box,
                crate::ColliderShape::Sphere => ColliderShapeFile::Sphere,
                crate::ColliderShape::Capsule => ColliderShapeFile::Capsule,
                crate::ColliderShape::Mesh => ColliderShapeFile::Mesh,
                crate::ColliderShape::Plane => ColliderShapeFile::Plane,
            },
            friction: collider.friction,
            restitution: collider.restitution,
            is_trigger: collider.is_trigger,
            offset: collider.offset.to_array(),
            rotation: collider.rotation,
            scale: collider.scale.to_array(),
            contact_offset: collider.contact_offset,
        }
    }
}

impl From<ColliderFile> for crate::Collider {
    fn from(collider: ColliderFile) -> Self {
        Self {
            shape: match collider.shape {
                ColliderShapeFile::Box => crate::ColliderShape::Box,
                ColliderShapeFile::Sphere => crate::ColliderShape::Sphere,
                ColliderShapeFile::Capsule => crate::ColliderShape::Capsule,
                ColliderShapeFile::Mesh => crate::ColliderShape::Mesh,
                ColliderShapeFile::Plane => crate::ColliderShape::Plane,
            },
            friction: collider.friction,
            restitution: collider.restitution,
            is_trigger: collider.is_trigger,
            offset: Vec3::from(collider.offset),
            rotation: collider.rotation,
            scale: Vec3::from(collider.scale),
            contact_offset: collider.contact_offset,
        }
    }
}

/// Tipo de cuerpo serializado del componente Physics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BodyTypeFile {
    #[default]
    Dynamic,
    Static,
    Kinematic,
}

/// Physics serializado de una entidad (dinámica del cuerpo rígido).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PhysicsFile {
    #[serde(default)]
    pub body_type: BodyTypeFile,
    #[serde(default = "default_mass")]
    pub mass: f32,
    #[serde(default = "default_true")]
    pub use_gravity: bool,
    #[serde(default)]
    pub pushable: bool,
    #[serde(default = "default_freeze_rotation")]
    pub freeze_rotation: [bool; 3],
}

fn default_mass() -> f32 {
    1.0
}

fn default_true() -> bool {
    true
}

fn default_freeze_rotation() -> [bool; 3] {
    [false; 3]
}

impl From<crate::Physics> for PhysicsFile {
    fn from(physics: crate::Physics) -> Self {
        Self {
            body_type: match physics.body_type {
                crate::BodyType::Dynamic => BodyTypeFile::Dynamic,
                crate::BodyType::Static => BodyTypeFile::Static,
                crate::BodyType::Kinematic => BodyTypeFile::Kinematic,
            },
            mass: physics.mass,
            use_gravity: physics.use_gravity,
            pushable: physics.pushable,
            freeze_rotation: physics.freeze_rotation,
        }
    }
}

impl From<PhysicsFile> for crate::Physics {
    fn from(physics: PhysicsFile) -> Self {
        Self {
            body_type: match physics.body_type {
                BodyTypeFile::Dynamic => crate::BodyType::Dynamic,
                BodyTypeFile::Static => crate::BodyType::Static,
                BodyTypeFile::Kinematic => crate::BodyType::Kinematic,
            },
            mass: physics.mass.max(0.01),
            use_gravity: physics.use_gravity,
            pushable: physics.pushable,
            freeze_rotation: physics.freeze_rotation,
        }
    }
}

/// Presencia de UI serializada.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiPresenceFile {
    #[default]
    Incidental,
    Diegetic,
}

/// Plano de UI serializado.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiPlaneFile {
    #[default]
    Xy,
    Xz,
    Zy,
}

/// Ancla de UI serializada (D133): nombre canónico o `{ x, y }`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum UiAnchorFile {
    Name(String),
    XY { x: f32, y: f32 },
    Array([f32; 2]),
}

/// Dock de UI serializado (D133).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiDockFile {
    #[default]
    None,
    Top,
    Bottom,
    Left,
    Right,
    Fill,
}

/// Componente UI serializado (2D, D127).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiFile {
    #[serde(default)]
    pub presence: UiPresenceFile,
    #[serde(default = "default_ui_layer")]
    pub layer: u32,
    /// Escenas anteriores al campo cargan con true (D131).
    #[serde(default = "default_true")]
    pub show_in_viewport: bool,
    /// Ancla dentro del contenedor (D133). Ausente = top_left.
    #[serde(default)]
    pub anchor: Option<UiAnchorFile>,
    /// Acoplamiento al contenedor (D133). Ausente = none.
    #[serde(default)]
    pub dock: UiDockFile,
    /// ¿Participa en navegación por Tab? (D133)
    #[serde(default)]
    pub tab_stop: bool,
    /// Orden de navegación por Tab (D133).
    #[serde(default)]
    pub tab_index: i32,
    /// ¿Recorta visualmente y en hit-testing a sus hijos UI? (D134)
    #[serde(default)]
    pub clip_children: bool,
}

fn default_ui_layer() -> u32 {
    Ui::MIN_LAYER
}

fn default_ui_size() -> [f32; 2] {
    Transform2D::default().size.to_array()
}

/// Transform2D serializado (2D, D127).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Transform2DFile {
    #[serde(default)]
    pub position: [f32; 2],
    #[serde(default)]
    pub position_z: f32,
    #[serde(default = "default_ui_size")]
    pub size: [f32; 2],
    #[serde(default)]
    pub rotation: f32,
    #[serde(default)]
    pub rotation_3d: [f32; 3],
    #[serde(default)]
    pub plane: UiPlaneFile,
}

impl From<UiAnchorFile> for UiAnchor {
    fn from(value: UiAnchorFile) -> Self {
        match value {
            UiAnchorFile::Name(name) => UiAnchor::from_name(&name).unwrap_or_default(),
            UiAnchorFile::XY { x, y } => UiAnchor::from_xy(x, y),
            UiAnchorFile::Array([x, y]) => UiAnchor::from_xy(x, y),
        }
    }
}

impl From<UiAnchor> for UiAnchorFile {
    fn from(value: UiAnchor) -> Self {
        if let Some(name) = value.name() {
            UiAnchorFile::Name(name.to_string())
        } else {
            UiAnchorFile::XY {
                x: value.0.x,
                y: value.0.y,
            }
        }
    }
}

impl From<UiDockFile> for UiDock {
    fn from(value: UiDockFile) -> Self {
        match value {
            UiDockFile::None => UiDock::None,
            UiDockFile::Top => UiDock::Top,
            UiDockFile::Bottom => UiDock::Bottom,
            UiDockFile::Left => UiDock::Left,
            UiDockFile::Right => UiDock::Right,
            UiDockFile::Fill => UiDock::Fill,
        }
    }
}

impl From<UiDock> for UiDockFile {
    fn from(value: UiDock) -> Self {
        match value {
            UiDock::None => UiDockFile::None,
            UiDock::Top => UiDockFile::Top,
            UiDock::Bottom => UiDockFile::Bottom,
            UiDock::Left => UiDockFile::Left,
            UiDock::Right => UiDockFile::Right,
            UiDock::Fill => UiDockFile::Fill,
        }
    }
}

impl From<Ui> for UiFile {
    fn from(ui: Ui) -> Self {
        Self {
            presence: match ui.presence {
                UiPresence::Incidental => UiPresenceFile::Incidental,
                UiPresence::Diegetic => UiPresenceFile::Diegetic,
            },
            layer: ui.layer.max(Ui::MIN_LAYER),
            show_in_viewport: ui.show_in_viewport,
            anchor: Some(UiAnchorFile::from(ui.anchor)),
            dock: UiDockFile::from(ui.dock),
            tab_stop: ui.tab_stop,
            tab_index: ui.tab_index,
            clip_children: ui.clip_children,
        }
    }
}

impl From<UiFile> for Ui {
    fn from(ui: UiFile) -> Self {
        let mut loaded = Ui::new(
            match ui.presence {
                UiPresenceFile::Incidental => UiPresence::Incidental,
                UiPresenceFile::Diegetic => UiPresence::Diegetic,
            },
            ui.layer,
        );
        loaded.show_in_viewport = ui.show_in_viewport;
        loaded.anchor = ui.anchor.map(UiAnchor::from).unwrap_or_default();
        loaded.dock = UiDock::from(ui.dock);
        loaded.tab_stop = ui.tab_stop;
        loaded.tab_index = ui.tab_index;
        loaded.clip_children = ui.clip_children;
        loaded
    }
}

impl From<Transform2D> for Transform2DFile {
    fn from(transform: Transform2D) -> Self {
        Self {
            position: transform.position.to_array(),
            position_z: transform.position_z,
            size: transform.size.to_array(),
            rotation: transform.rotation,
            rotation_3d: transform.rotation_3d,
            plane: match transform.plane {
                UiPlane::Xy => UiPlaneFile::Xy,
                UiPlane::Xz => UiPlaneFile::Xz,
                UiPlane::Zy => UiPlaneFile::Zy,
            },
        }
    }
}

impl From<Transform2DFile> for Transform2D {
    fn from(transform: Transform2DFile) -> Self {
        Self {
            position: transform.position.into(),
            size: transform.size.into(),
            rotation: transform.rotation,
            position_z: transform.position_z,
            rotation_3d: transform.rotation_3d,
            plane: match transform.plane {
                UiPlaneFile::Xy => UiPlane::Xy,
                UiPlaneFile::Xz => UiPlane::Xz,
                UiPlaneFile::Zy => UiPlane::Zy,
            },
        }
    }
}

/// Una entidad del archivo. `id` es el índice de entidad de origen y solo
/// se usa dentro del archivo (`parent` referencia ids del propio archivo).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EntityFile {
    pub id: u32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub parent: Option<u32>,
    #[serde(default)]
    pub translation: [f32; 3],
    #[serde(default = "default_rotation")]
    pub rotation: [f32; 4],
    #[serde(default = "default_scale")]
    pub scale: [f32; 3],
    /// Matriz padre-inversa (corrección de emparentado), columnas de 4x4.
    #[serde(default)]
    pub parent_inverse: Option<[f32; 16]>,
    #[serde(default)]
    pub mesh: Option<MeshSource>,
    /// Textura asignada (componente Texture), si la tiene.
    #[serde(default)]
    pub texture: Option<TextureSource>,
    /// Mapeo UV de la textura asignada, si lo tiene.
    #[serde(default)]
    pub texture_mapping: Option<TextureMapping>,
    #[serde(default)]
    pub light: Option<LightFile>,
    /// Cámara (componente Camera), si la tiene.
    #[serde(default)]
    pub camera: Option<CameraFile>,
    /// Collider (forma de colisión), si lo tiene.
    #[serde(default)]
    pub collider: Option<ColliderFile>,
    /// Physics (dinámica del cuerpo rígido), si lo tiene.
    #[serde(default)]
    pub physics: Option<PhysicsFile>,
    /// Componente UI (2D), si lo tiene.
    #[serde(default)]
    pub ui: Option<UiFile>,
    /// Transform2D (2D), si lo tiene.
    #[serde(default)]
    pub transform2d: Option<Transform2DFile>,
    /// Componentes Script (múltiples), cada uno con su ruta y variables.
    #[serde(default)]
    pub scripts: Vec<crate::ScriptEntry>,
    /// Carpeta de organización (sin componentes espaciales). Las escenas
    /// anteriores al campo cargan como entidades normales.
    #[serde(default)]
    pub is_folder: bool,
    /// Color del icono de la carpeta: "" (estándar), nombre de la paleta
    /// ("blue"...) o "#RRGGBB". Solo tiene sentido con `is_folder`.
    #[serde(default)]
    pub folder_color: String,
}

/// Contenido completo de un archivo de escena.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneFile {
    pub version: u32,
    /// Nombre visible de la escena (D137). Opcional: si está vacío el
    /// título usa el nombre del archivo `.zen` sin extensión.
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub camera: Option<CameraPose>,
    #[serde(default)]
    pub entities: Vec<EntityFile>,
}

impl SceneFile {
    /// Serializa a JSON legible (diff amigable en git).
    pub fn to_json(&self) -> Result<String, SceneError> {
        serde_json::to_string_pretty(self)
            .map_err(|error| SceneError::Malformed(format!("no se pudo serializar: {error}")))
    }

    /// Lee JSON y comprueba la versión del formato.
    pub fn from_json(text: &str) -> Result<Self, SceneError> {
        let scene: SceneFile = serde_json::from_str(text)
            .map_err(|error| SceneError::Malformed(format!("JSON no válido: {error}")))?;
        scene.check_version()?;
        Ok(scene)
    }

    fn check_version(&self) -> Result<(), SceneError> {
        if self.version == SCENE_VERSION {
            Ok(())
        } else {
            Err(SceneError::Malformed(format!(
                "versión de escena {} no soportada (se esperaba {SCENE_VERSION})",
                self.version
            )))
        }
    }
}

/// ¿La entidad del archivo es 2D? (tiene UI o Transform2D)
fn is_2d_file(file: &EntityFile) -> bool {
    file.ui.is_some() || file.transform2d.is_some()
}

/// ¿La entidad del archivo tiene algún componente exclusivo del espacio 3D?
/// (malla, luz, cámara, collider, physics o corrección de emparentado)
fn is_3d_file(file: &EntityFile) -> bool {
    file.mesh.is_some()
        || file.texture.is_some()
        || file.light.is_some()
        || file.camera.is_some()
        || file.collider.is_some()
        || file.physics.is_some()
        || file.parent_inverse.is_some()
}

impl World {
    /// Serializa el mundo entero (jerarquía, transforms, luces y mallas) en
    /// orden profundo desde las raíces. La cámara la aporta el editor.
    pub fn to_scene(&self, camera: Option<CameraPose>) -> SceneFile {
        let mut ordered: Vec<Entity> = Vec::new();
        let mut stack: Vec<Entity> = self.roots().into_iter().rev().collect();
        while let Some(entity) = stack.pop() {
            ordered.push(entity);
            for child in self.children(entity).into_iter().rev() {
                stack.push(child);
            }
        }
        // Defensivo: una entidad solo alcanzable fuera de las raíces (p. ej.
        // con el padre muerto) no se pierde al guardar.
        let seen: HashSet<u32> = ordered.iter().map(|entity| entity.index).collect();
        for entity in self.entities() {
            if !seen.contains(&entity.index) {
                ordered.push(entity);
            }
        }
        SceneFile {
            version: SCENE_VERSION,
            name: String::new(),
            camera,
            entities: ordered
                .into_iter()
                .map(|entity| self.entity_to_file(entity))
                .collect(),
        }
    }

    fn entity_to_file(&self, entity: Entity) -> EntityFile {
        let transform = self.transform_of(entity).unwrap_or_default();
        EntityFile {
            id: entity.index,
            name: self.name_of(entity).unwrap_or_default(),
            parent: self
                .parent_of(entity)
                .filter(|parent| self.contains(*parent))
                .map(|parent| parent.index),
            translation: transform.translation.to_array(),
            rotation: transform.rotation.to_array(),
            scale: transform.scale.to_array(),
            parent_inverse: self.parent_inverse_of(entity).map(|m| m.to_cols_array()),
            mesh: self.mesh_source_of(entity),
            texture: self.texture_source_of(entity),
            texture_mapping: self.texture_mapping_of(entity),
            light: self.light_of(entity).map(LightFile::from),
            camera: self.camera_of(entity).map(CameraFile::from),
            collider: self.collider_of(entity).map(ColliderFile::from),
            physics: self.physics_of(entity).map(PhysicsFile::from),
            ui: self.ui_of(entity).map(UiFile::from),
            transform2d: self.transform2d_of(entity).map(Transform2DFile::from),
            scripts: self.scripts_of(entity),
            is_folder: self.is_folder(entity),
            folder_color: self.folder_color_of(entity).unwrap_or_default(),
        }
    }

    /// Reconstruye un mundo nuevo desde el archivo. Los handles de malla y
    /// material no vienen del archivo: quedan como [`MeshSource`] y el
    /// editor resuelve el `MeshRenderer` real tras cargar.
    pub fn from_scene(scene: &SceneFile) -> Result<Self, SceneError> {
        scene.check_version()?;
        // Una entidad es 2D o 3D, nunca las dos (D127): se valida el archivo
        // entero antes de crear nada.
        for file in &scene.entities {
            if is_2d_file(file) && is_3d_file(file) {
                return Err(SceneError::Malformed(format!(
                    "la entidad {} mezcla componentes espaciales 2D (UI/Transform2D) con 3D",
                    file.id
                )));
            }
        }
        let mut world = World::new();
        let mut by_id: HashMap<u32, Entity> = HashMap::new();
        for file in &scene.entities {
            if by_id.contains_key(&file.id) {
                return Err(SceneError::Malformed(format!(
                    "id de entidad duplicado: {}",
                    file.id
                )));
            }
            // Una entidad 2D no lleva el Transform 3D que trae `spawn`.
            let entity = if is_2d_file(file) {
                world.spawn_empty()
            } else {
                world.spawn()
            };
            by_id.insert(file.id, entity);
        }
        for file in &scene.entities {
            let entity = by_id[&file.id];
            world.insert(entity, Name(file.name.clone()))?;
            if is_2d_file(file) {
                if let Some(ui) = file.ui.clone() {
                    world.insert(entity, Ui::from(ui))?;
                }
                if let Some(transform) = file.transform2d {
                    world.insert(entity, Transform2D::from(transform))?;
                } else if file.ui.is_some() {
                    // Invariante del editor: una UI siempre lleva Transform2D.
                    world.insert(entity, Transform2D::default())?;
                }
            } else {
                world.insert(
                    entity,
                    Transform {
                        translation: Vec3::from(file.translation),
                        rotation: Quat::from_xyzw(
                            file.rotation[0],
                            file.rotation[1],
                            file.rotation[2],
                            file.rotation[3],
                        ),
                        scale: Vec3::from(file.scale),
                    },
                )?;
            }
            if let Some(columns) = file.parent_inverse {
                world.insert(entity, ParentInverse(Mat4::from_cols_array(&columns)))?;
            }
            if let Some(mesh) = &file.mesh {
                world.insert(entity, mesh.clone())?;
            }
            if let Some(texture) = &file.texture {
                world.insert(entity, texture.clone())?;
            }
            if let Some(mapping) = &file.texture_mapping {
                world.insert(entity, mapping.clone())?;
            }
            if let Some(light) = &file.light {
                world.insert(entity, Light::from(*light))?;
            }
            if let Some(camera) = file.camera {
                world.insert(entity, crate::CameraComponent::from(camera))?;
            }
            if let Some(collider) = file.collider {
                world.insert(entity, crate::Collider::from(collider))?;
            }
            if let Some(physics) = file.physics {
                world.insert(entity, crate::Physics::from(physics))?;
            }
            if !file.scripts.is_empty() {
                world.insert(entity, crate::Scripts(file.scripts.clone()))?;
            }
            if file.is_folder {
                world.insert(
                    entity,
                    crate::Folder {
                        color: file.folder_color.clone(),
                    },
                )?;
            }
        }
        // Jerarquía en el orden del archivo: `set_parent` añade al final de la
        // lista de hijos, así que se conserva el orden de hermanos guardado.
        for file in &scene.entities {
            let Some(parent_id) = file.parent else {
                continue;
            };
            let child = by_id[&file.id];
            let parent = *by_id.get(&parent_id).ok_or_else(|| {
                SceneError::Malformed(format!(
                    "la entidad {} referencia al padre {parent_id}, que no está en el archivo",
                    file.id
                ))
            })?;
            world.set_parent(child, parent)?;
        }
        // Nombres únicos (D140): un archivo puede repetir nombres; se
        // rellenan con el siguiente libre.
        world.ensure_unique_names();
        world.propagate();
        Ok(world)
    }

    /// Descriptor semántico de la malla de la entidad, si se le asignó uno.
    pub fn mesh_source_of(&self, entity: Entity) -> Option<MeshSource> {
        let handle = self.he(entity).ok()?;
        self.inner
            .get::<&MeshSource>(handle)
            .ok()
            .map(|source| (*source).clone())
    }

    /// Descriptor de la textura de la entidad (componente Texture), si se
    /// le asignó uno.
    pub fn texture_source_of(&self, entity: Entity) -> Option<TextureSource> {
        let handle = self.he(entity).ok()?;
        self.inner
            .get::<&TextureSource>(handle)
            .ok()
            .map(|source| (*source).clone())
    }

    /// Mapeo UV de la textura de la entidad, si se le asignó uno.
    pub fn texture_mapping_of(&self, entity: Entity) -> Option<TextureMapping> {
        let handle = self.he(entity).ok()?;
        self.inner
            .get::<&TextureMapping>(handle)
            .ok()
            .map(|mapping| (*mapping).clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gn_core::store::{MaterialTag, MeshTag, Store};
    use gn_math::{Quat, Vec2};

    fn test_world() -> World {
        let mut world = World::new();
        let mut meshes: Store<MeshTag> = Store::new(2);
        let mut materials: Store<MaterialTag> = Store::new(2);
        let mesh = meshes.insert(MeshTag, 0);
        let material = materials.insert(MaterialTag, 0);

        // Raíz con dos hijos ordenados y un nieto.
        let parent = world.spawn();
        world.insert(parent, Name("Padre".into())).unwrap();
        world
            .insert(
                parent,
                Transform {
                    translation: Vec3::new(1.0, 2.0, 3.0),
                    rotation: Quat::from_rotation_y(0.5),
                    scale: Vec3::new(2.0, 2.0, 2.0),
                },
            )
            .unwrap();
        world
            .insert(
                parent,
                crate::MeshRenderer {
                    mesh: mesh.clone(),
                    material: material.clone(),
                },
            )
            .unwrap();
        world.insert(parent, MeshSource::Cube).unwrap();
        // Collider y Physics con valores no por defecto: deben sobrevivir al
        // viaje a .zen y volver.
        world
            .insert(
                parent,
                crate::Collider {
                    shape: crate::ColliderShape::Sphere,
                    friction: 0.25,
                    restitution: 0.8,
                    is_trigger: true,
                    offset: Vec3::new(0.5, 1.0, -0.5),
                    rotation: [10.0, 20.0, 30.0],
                    scale: Vec3::new(1.0, 2.0, 1.0),
                    contact_offset: 0.0,
                },
            )
            .unwrap();
        world
            .insert(
                parent,
                crate::Physics {
                    body_type: crate::BodyType::Kinematic,
                    mass: 2.5,
                    use_gravity: false,
                    pushable: true,
                    freeze_rotation: [true, false, true],
                },
            )
            .unwrap();
        // Dos scripts con variables distintas: el orden y los overrides
        // deben sobrevivir al viaje a .zen y volver.
        let mut vars = std::collections::BTreeMap::new();
        vars.insert("velocidad".to_string(), crate::ScriptVarValue::Number(8.0));
        vars.insert(
            "nombre".to_string(),
            crate::ScriptVarValue::String("héroe".to_string()),
        );
        world
            .insert(
                parent,
                crate::Scripts(vec![
                    crate::ScriptEntry {
                        path: "assets/scripts/jugador.lua".into(),
                        vars,
                    },
                    crate::ScriptEntry {
                        path: "assets/scripts/camara.lua".into(),
                        vars: std::collections::BTreeMap::from([(
                            "activa".to_string(),
                            crate::ScriptVarValue::Boolean(true),
                        )]),
                    },
                ]),
            )
            .unwrap();

        let first = world.spawn();
        world.insert(first, Name("Primer hijo".into())).unwrap();
        world
            .insert(
                first,
                Transform {
                    translation: Vec3::new(0.5, -1.0, 0.25),
                    rotation: Quat::from_rotation_x(-0.3),
                    scale: Vec3::new(0.5, 1.5, 2.0),
                },
            )
            .unwrap();
        world
            .insert(
                first,
                crate::MeshRenderer {
                    mesh: mesh.clone(),
                    material: material.clone(),
                },
            )
            .unwrap();
        world.insert(first, MeshSource::Sphere).unwrap();
        world.set_parent(first, parent).unwrap();
        // Matriz padre-inversa para probar que sobrevive.
        world
            .set_parent_inverse(
                first,
                Some(Mat4::from_translation(Vec3::new(0.1, 0.2, 0.3))),
            )
            .unwrap();

        let second = world.spawn();
        world.insert(second, Name("Segundo hijo".into())).unwrap();
        world.set_parent(second, parent).unwrap();

        let grandchild = world.spawn();
        world.insert(grandchild, Name("Nieto".into())).unwrap();
        world.set_parent(grandchild, first).unwrap();

        // Otra raíz: una luz con parámetros no por defecto.
        let light = world.spawn();
        world.insert(light, Name("Sol".into())).unwrap();
        world
            .insert(
                light,
                Transform {
                    translation: Vec3::new(-3.0, 4.0, 0.0),
                    rotation: Quat::from_rotation_z(0.8),
                    scale: Vec3::ONE,
                },
            )
            .unwrap();
        world
            .insert(
                light,
                Light {
                    color: [0.9, 0.8, 0.7],
                    intensity: 2.5,
                    casts_shadow: false,
                    ..Light::default()
                },
            )
            .unwrap();
        world.propagate();
        world
    }

    fn by_name(world: &World, name: &str) -> Entity {
        world
            .entities()
            .into_iter()
            .find(|entity| world.name_of(*entity).as_deref() == Some(name))
            .unwrap_or_else(|| panic!("no existe la entidad {name}"))
    }

    fn load_error(scene: &SceneFile) -> SceneError {
        match World::from_scene(scene) {
            Ok(_) => panic!("se esperaba un error al cargar la escena"),
            Err(error) => error,
        }
    }

    #[test]
    fn scene_roundtrip_preserves_hierarchy_transforms_and_components() {
        let world = test_world();
        let camera = CameraPose {
            position: [5.0, 6.0, 7.0],
            yaw: 0.25,
            pitch: -0.5,
        };
        let scene = world.to_scene(Some(camera));
        let json = scene.to_json().unwrap();
        let parsed = SceneFile::from_json(&json).unwrap();
        assert_eq!(parsed, scene);
        assert_eq!(parsed.camera, Some(camera));

        let loaded = World::from_scene(&parsed).unwrap();
        assert_eq!(loaded.entities().len(), world.entities().len());

        // Jerarquía y orden de hermanos.
        let parent = by_name(&loaded, "Padre");
        assert!(loaded.parent_of(parent).is_none());
        let first = by_name(&loaded, "Primer hijo");
        let second = by_name(&loaded, "Segundo hijo");
        assert_eq!(loaded.parent_of(first), Some(parent));
        assert_eq!(loaded.children(parent), vec![first, second]);
        let grandchild = by_name(&loaded, "Nieto");
        assert_eq!(loaded.parent_of(grandchild), Some(first));

        // Transforms, matriz inversa y luz.
        let original_parent = by_name(&world, "Padre");
        assert_eq!(
            loaded.transform_of(parent),
            world.transform_of(original_parent)
        );
        let original_first = by_name(&world, "Primer hijo");
        assert_eq!(
            loaded.parent_inverse_of(first),
            world.parent_inverse_of(original_first)
        );
        let light = by_name(&loaded, "Sol");
        let original_light = by_name(&world, "Sol");
        assert_eq!(loaded.light_of(light), world.light_of(original_light));
        // Collider y Physics del padre sobreviven al viaje.
        assert_eq!(
            loaded.collider_of(parent),
            world.collider_of(original_parent)
        );
        assert_eq!(loaded.physics_of(parent), world.physics_of(original_parent));
        // Los dos scripts del padre, con orden y variables, sobreviven.
        assert_eq!(loaded.scripts_of(parent), world.scripts_of(original_parent));

        // Las globales recalculadas coinciden.
        for name in ["Padre", "Primer hijo", "Segundo hijo", "Nieto", "Sol"] {
            let a = loaded.global_transform_of(by_name(&loaded, name)).unwrap();
            let b = world.global_transform_of(by_name(&world, name)).unwrap();
            assert!(a.abs_diff_eq(b, 1e-5), "global distinta en {name}");
        }
    }

    #[test]
    fn scene_keeps_mesh_sources_and_ignores_generational_handles() {
        let world = test_world();
        let scene = world.to_scene(None);
        let parent = scene
            .entities
            .iter()
            .find(|entity| entity.name == "Padre")
            .expect("Padre en el archivo");
        assert_eq!(parent.mesh, Some(MeshSource::Cube));
        let first = scene
            .entities
            .iter()
            .find(|entity| entity.name == "Primer hijo")
            .expect("Primer hijo en el archivo");
        assert_eq!(first.mesh, Some(MeshSource::Sphere));

        let loaded = World::from_scene(&scene).unwrap();
        let entity = by_name(&loaded, "Primer hijo");
        assert_eq!(loaded.mesh_source_of(entity), Some(MeshSource::Sphere));
        assert!(loaded.mesh_renderer_of(entity).is_none());
    }

    #[test]
    fn mesh_source_serializes_as_text_and_normalizes_slashes() {
        assert_eq!(
            serde_json::to_string(&MeshSource::Cube).unwrap(),
            "\"cube\""
        );
        assert_eq!(
            serde_json::to_string(&MeshSource::Unassigned).unwrap(),
            "\"none\"",
            "el componente Mesh vacío se guarda explícito"
        );
        assert_eq!(
            serde_json::from_str::<MeshSource>("\"none\"").unwrap(),
            MeshSource::Unassigned
        );
        let model: MeshSource = serde_json::from_str(r#""assets/models/avocado.glb""#).unwrap();
        assert_eq!(model, MeshSource::Model("assets/models/avocado.glb".into()));
        // Las barras invertidas de Windows se normalizan al leer.
        let windows: MeshSource = serde_json::from_str(r#""assets\\models\\avocado.glb""#).unwrap();
        assert_eq!(windows, model);
        assert_eq!(
            serde_json::to_string(&model).unwrap(),
            r#""assets/models/avocado.glb""#
        );
        let piece = MeshSource::ModelPiece {
            path: "assets/models/car_scene.glb".into(),
            piece: 7,
        };
        assert_eq!(
            serde_json::to_string(&piece).unwrap(),
            r#""assets/models/car_scene.glb#7""#
        );
        let parsed: MeshSource =
            serde_json::from_str(r#""assets\\models\\car_scene.glb#7""#).unwrap();
        assert_eq!(parsed, piece);
        assert_eq!(parsed.model_path(), Some("assets/models/car_scene.glb"));
        assert_eq!(parsed.piece_index(), Some(7));
        // Un `#` que no es índice no convierte la ruta en pieza.
        let odd: MeshSource = serde_json::from_str(r#""assets/models/a#b.glb""#).unwrap();
        assert_eq!(odd, MeshSource::Model("assets/models/a#b.glb".into()));
        assert_eq!(
            "".parse::<MeshSource>().unwrap_err(),
            "descriptor de malla vacío"
        );
    }

    #[test]
    fn texture_source_roundtrips_as_text() {
        assert_eq!(
            serde_json::to_string(&TextureSource::Unassigned).unwrap(),
            "\"none\""
        );
        let image: TextureSource = serde_json::from_str(r#""assets/textures/madera.png""#).unwrap();
        assert_eq!(
            image,
            TextureSource::Image("assets/textures/madera.png".into())
        );
        let model: TextureSource = serde_json::from_str(r#""assets/models/avocado.glb""#).unwrap();
        assert_eq!(
            model,
            TextureSource::Model("assets/models/avocado.glb".into())
        );
        // Barras invertidas de Windows normalizadas a `/`.
        let windows: TextureSource =
            serde_json::from_str(r#""assets\\textures\\madera.png""#).unwrap();
        assert_eq!(windows, image);
        let embedded = TextureSource::ModelImage {
            path: "assets/models/car_scene.glb".into(),
            image: 3,
        };
        assert_eq!(
            serde_json::to_string(&embedded).unwrap(),
            r#""assets/models/car_scene.glb#3""#
        );
        let parsed: TextureSource =
            serde_json::from_str(r#""assets/models/car_scene.glb#3""#).unwrap();
        assert_eq!(parsed, embedded);
        assert_eq!(parsed.path(), Some("assets/models/car_scene.glb"));
        assert_eq!(parsed.image_index(), Some(3));
    }

    #[test]
    fn scene_roundtrips_the_texture_component() {
        let mut world = World::new();
        let entity = world.spawn();
        world
            .insert(
                entity,
                TextureSource::Image("assets/textures/madera.png".into()),
            )
            .unwrap();
        world
            .insert(
                entity,
                TextureMapping {
                    wrap_mode: TextureWrapMode::Clamp,
                    uv_tiling: [2.0, 3.0],
                    uv_offset: [0.25, 0.5],
                    uv_rotation: 45.0,
                },
            )
            .unwrap();
        let scene = world.to_scene(None);
        let parsed = SceneFile::from_json(&scene.to_json().unwrap()).unwrap();
        let loaded = World::from_scene(&parsed).unwrap();
        assert_eq!(
            loaded.texture_source_of(loaded.entities()[0]),
            Some(TextureSource::Image("assets/textures/madera.png".into()))
        );
        assert_eq!(
            loaded.texture_mapping_of(loaded.entities()[0]),
            Some(TextureMapping {
                wrap_mode: TextureWrapMode::Clamp,
                uv_tiling: [2.0, 3.0],
                uv_offset: [0.25, 0.5],
                uv_rotation: 45.0,
            })
        );
    }

    #[test]
    fn old_scene_without_texture_mapping_loads_defaults() {
        let json = r#"{"version":1,"entities":[{"id":0,"translation":[0,0,0],"rotation":[0,0,0,1],"scale":[1,1,1],"texture":"assets/textures/madera.png"}]}"#;
        let parsed = SceneFile::from_json(json).unwrap();
        let loaded = World::from_scene(&parsed).unwrap();
        assert_eq!(loaded.texture_mapping_of(loaded.entities()[0]), None);
    }

    #[test]
    fn scene_json_rejects_unknown_version() {
        let error = SceneFile::from_json(r#"{"version": 99, "entities": []}"#).unwrap_err();
        assert!(matches!(error, SceneError::Malformed(_)));
        assert!(error.to_string().contains("versión"));
    }

    #[test]
    fn scene_json_rejects_garbage() {
        let error = SceneFile::from_json("no es json").unwrap_err();
        assert!(matches!(error, SceneError::Malformed(_)));
    }

    #[test]
    fn scene_load_rejects_duplicate_ids() {
        let scene = SceneFile {
            version: SCENE_VERSION,
            name: String::new(),
            camera: None,
            entities: vec![
                EntityFile {
                    id: 0,
                    name: "a".into(),
                    parent: None,
                    translation: [0.0; 3],
                    rotation: default_rotation(),
                    scale: default_scale(),
                    parent_inverse: None,
                    mesh: None,
                    texture: None,
                    texture_mapping: None,
                    camera: None,
                    light: None,
                    collider: None,
                    physics: None,
                    ui: None,
                    transform2d: None,
                    scripts: Vec::new(),
                    is_folder: false,
                    folder_color: String::new(),
                },
                EntityFile {
                    id: 0,
                    name: "b".into(),
                    parent: None,
                    translation: [0.0; 3],
                    rotation: default_rotation(),
                    scale: default_scale(),
                    parent_inverse: None,
                    mesh: None,
                    texture: None,
                    texture_mapping: None,
                    camera: None,
                    light: None,
                    collider: None,
                    physics: None,
                    ui: None,
                    transform2d: None,
                    scripts: Vec::new(),
                    is_folder: false,
                    folder_color: String::new(),
                },
            ],
        };
        let error = load_error(&scene);
        assert!(matches!(error, SceneError::Malformed(_)));
    }

    #[test]
    fn scene_load_rejects_missing_parent() {
        let scene = SceneFile {
            version: SCENE_VERSION,
            name: String::new(),
            camera: None,
            entities: vec![EntityFile {
                id: 0,
                name: "huérfano".into(),
                parent: Some(7),
                translation: [0.0; 3],
                rotation: default_rotation(),
                scale: default_scale(),
                parent_inverse: None,
                mesh: None,
                texture: None,
                texture_mapping: None,
                camera: None,
                light: None,
                collider: None,
                physics: None,
                ui: None,
                transform2d: None,
                scripts: Vec::new(),
                is_folder: false,
                folder_color: String::new(),
            }],
        };
        let error = load_error(&scene);
        assert!(matches!(error, SceneError::Malformed(_)));
    }

    #[test]
    fn scene_load_rejects_cycles() {
        let entity = |id: u32, parent: u32| EntityFile {
            id,
            name: String::new(),
            parent: Some(parent),
            translation: [0.0; 3],
            rotation: default_rotation(),
            scale: default_scale(),
            parent_inverse: None,
            mesh: None,
            texture: None,
            texture_mapping: None,
            camera: None,
            light: None,
            collider: None,
            physics: None,
            ui: None,
            transform2d: None,
            scripts: Vec::new(),
            is_folder: false,
            folder_color: String::new(),
        };
        let scene = SceneFile {
            version: SCENE_VERSION,
            name: String::new(),
            camera: None,
            entities: vec![entity(0, 1), entity(1, 0)],
        };
        assert_eq!(load_error(&scene), SceneError::Cycle);
    }
    #[test]
    fn scene_roundtrips_the_camera_component() {
        let mut world = World::new();
        let entity = world.spawn();
        let camera = crate::CameraComponent {
            projection: crate::CameraProjection::Orthographic { size: 12.5 },
            near: 0.2,
            far: 500.0,
            is_main: true,
        };
        world.insert(entity, camera).unwrap();
        let scene = world.to_scene(None);
        let parsed = SceneFile::from_json(&scene.to_json().unwrap()).unwrap();
        let loaded = World::from_scene(&parsed).unwrap();
        assert_eq!(loaded.camera_of(loaded.entities()[0]), Some(camera));
    }

    /// La forma Plano (semiespacio) viaja como "plane" y vuelve igual.
    #[test]
    fn the_plane_collider_serializes_as_plane() {
        let mut world = World::new();
        let entity = world.spawn();
        world
            .insert(
                entity,
                crate::Collider {
                    shape: crate::ColliderShape::Plane,
                    ..Default::default()
                },
            )
            .unwrap();
        let json = world.to_scene(None).to_json().unwrap();
        assert!(json.contains("\"shape\": \"plane\""), "{json}");
        let parsed = SceneFile::from_json(&json).unwrap();
        let loaded = World::from_scene(&parsed).unwrap();
        assert_eq!(
            loaded
                .collider_of(loaded.entities()[0])
                .map(|collider| collider.shape),
            Some(crate::ColliderShape::Plane)
        );
    }

    /// Los campos de transformación local del collider son opcionales:
    /// una escena anterior sin ellos carga con los valores por defecto,
    /// y con valores propios viajan en el .zen y vuelven igual.
    #[test]
    fn collider_local_transform_is_optional_and_roundtrips() {
        let old = r#"{"version":1,"entities":[{"id":0,"name":"Vieja","collider":{"shape":"box","friction":0.5,"restitution":0.0,"is_trigger":false}}]}"#;
        let world = World::from_scene(&SceneFile::from_json(old).unwrap()).unwrap();
        let collider = world
            .collider_of(world.entities()[0])
            .expect("collider de la escena vieja");
        assert_eq!(collider.offset, Vec3::ZERO, "offset por defecto");
        assert_eq!(collider.rotation, [0.0; 3], "rotación por defecto");
        assert_eq!(collider.scale, Vec3::ONE, "escala por defecto");

        let mut world = World::new();
        let entity = world.spawn();
        let custom = crate::Collider {
            offset: Vec3::new(1.0, 2.0, 3.0),
            rotation: [10.0, 20.0, 30.0],
            scale: Vec3::new(1.0, 2.0, 1.0),
            ..Default::default()
        };
        world.insert(entity, custom).unwrap();
        let json = world.to_scene(None).to_json().unwrap();
        let loaded = World::from_scene(&SceneFile::from_json(&json).unwrap()).unwrap();
        assert_eq!(loaded.collider_of(loaded.entities()[0]), Some(custom));
    }

    /// Las carpetas viajan como `is_folder: true` y las escenas anteriores
    /// (sin el campo) cargan como entidades normales.
    #[test]
    fn folders_serialize_and_old_scenes_stay_entities() {
        let mut world = World::new();
        let folder = world.spawn_folder("Organización");
        let child = world.spawn();
        world.set_parent(child, folder).unwrap();
        let json = world.to_scene(None).to_json().unwrap();
        assert!(json.contains("\"is_folder\": true"), "{json}");
        let loaded = World::from_scene(&SceneFile::from_json(&json).unwrap()).unwrap();
        let loaded_folder = loaded
            .entities()
            .into_iter()
            .find(|entity| loaded.is_folder(*entity))
            .expect("la carpeta vuelve");
        assert_eq!(
            loaded.parent_of(loaded.children(loaded_folder)[0]),
            Some(loaded_folder),
            "sus hijos siguen dentro"
        );

        let old = r#"{"version":1,"entities":[{"id":0,"name":"Vieja"}]}"#;
        let old_world = World::from_scene(&SceneFile::from_json(old).unwrap()).unwrap();
        assert!(
            !old_world.is_folder(old_world.entities()[0]),
            "sin el campo no es carpeta"
        );
    }

    /// El color de carpeta se guarda como nombre de paleta o "#RRGGBB"
    /// (mayúsculas) y por defecto como cadena vacía; vuelve al cargar.
    #[test]
    fn folder_color_serializes_as_name_or_hex() {
        let mut world = World::new();
        let folder = world.spawn_folder("Con color");
        world
            .insert(
                folder,
                crate::Folder {
                    color: "blue".into(),
                },
            )
            .unwrap();
        let json = world.to_scene(None).to_json().unwrap();
        assert!(json.contains("\"folder_color\": \"blue\""), "{json}");
        let loaded = World::from_scene(&SceneFile::from_json(&json).unwrap()).unwrap();
        assert_eq!(
            loaded.folder_color_of(loaded.entities()[0]).as_deref(),
            Some("blue")
        );

        let mut world = World::new();
        let folder = world.spawn_folder("Hex");
        world
            .insert(
                folder,
                crate::Folder {
                    color: "#3777DF".into(),
                },
            )
            .unwrap();
        let json = world.to_scene(None).to_json().unwrap();
        assert!(json.contains("\"folder_color\": \"#3777DF\""), "{json}");
        let loaded = World::from_scene(&SceneFile::from_json(&json).unwrap()).unwrap();
        assert_eq!(
            loaded.resolve_folder_color(loaded.entities()[0]),
            Some([0x37, 0x77, 0xDF])
        );

        // Por defecto se guarda vacío.
        let mut plain = World::new();
        plain.spawn_folder("Sin color");
        assert!(
            plain
                .to_scene(None)
                .to_json()
                .unwrap()
                .contains("\"folder_color\": \"\""),
            "color por defecto vacío"
        );
    }

    /// UI + Transform2D viajan en el .zen y la jerarquía 2D se propaga:
    /// el hijo hereda posición (rotada por el padre) y rotación.
    #[test]
    fn scene_roundtrips_ui_entities_and_2d_hierarchy() {
        let mut world = World::new();
        let parent = world.spawn_empty();
        world.insert(parent, Name("Panel".into())).unwrap();
        world.insert(parent, Ui::default()).unwrap();
        world
            .insert(
                parent,
                Transform2D {
                    position: Vec2::new(10.0, 20.0),
                    rotation: 30.0,
                    ..Default::default()
                },
            )
            .unwrap();
        let child = world.spawn_empty();
        world.insert(child, Name("Texto".into())).unwrap();
        world
            .insert(
                child,
                Ui {
                    presence: UiPresence::Diegetic,
                    layer: 3,
                    show_in_viewport: true,
                    ..Default::default()
                },
            )
            .unwrap();
        world
            .insert(
                child,
                Transform2D {
                    position: Vec2::new(5.0, 0.0),
                    plane: UiPlane::Xz,
                    ..Default::default()
                },
            )
            .unwrap();
        world.set_parent(child, parent).unwrap();
        world.propagate();

        let json = world.to_scene(None).to_json().unwrap();
        assert!(json.contains("\"ui\""), "{json}");
        assert!(json.contains("\"transform2d\""), "{json}");
        let loaded = World::from_scene(&SceneFile::from_json(&json).unwrap()).unwrap();
        let parent = by_name(&loaded, "Panel");
        let child = by_name(&loaded, "Texto");
        assert_eq!(loaded.ui_of(parent), Some(Ui::default()));
        assert!(
            loaded.transform_of(parent).is_none(),
            "una entidad UI no lleva Transform 3D"
        );
        let parent_global = loaded.global_transform2d_of(parent).unwrap();
        assert_eq!(parent_global.rotation, 30.0);

        let child_global = loaded.global_transform2d_of(child).unwrap();
        let (sin, cos) = 30f32.to_radians().sin_cos();
        let expected = Vec2::new(10.0, 20.0) + Vec2::new(cos * 5.0, sin * 5.0);
        assert!(
            (child_global.position - expected).length() < 1e-4,
            "posición 2D heredada y rotada: {:?}",
            child_global.position
        );
        assert_eq!(child_global.rotation, 30.0);
        assert_eq!(
            loaded.transform2d_of(child).unwrap().plane,
            UiPlane::Xz,
            "el plano diegético no se fuerza a XY"
        );
    }

    /// Una UI diegética hija de una entidad 3D hereda la posición mundial del
    /// padre como anclaje, conserva su plano y sobrevive al viaje por .zen.
    #[test]
    fn diegetic_ui_anchors_to_its_3d_parent() {
        let mut world = World::new();
        let anchor = world.spawn();
        world
            .insert(
                anchor,
                Transform {
                    translation: Vec3::new(4.0, 5.0, 6.0),
                    ..Default::default()
                },
            )
            .unwrap();
        let ui = world.spawn_empty();
        world
            .insert(
                ui,
                Ui {
                    presence: UiPresence::Diegetic,
                    layer: 2,
                    show_in_viewport: true,
                    ..Default::default()
                },
            )
            .unwrap();
        world
            .insert(
                ui,
                Transform2D {
                    position: Vec2::new(1.0, 2.0),
                    plane: UiPlane::Zy,
                    ..Default::default()
                },
            )
            .unwrap();
        world.set_parent(ui, anchor).unwrap();
        world.propagate();
        let global = world.global_transform2d_of(ui).unwrap();
        assert_eq!(global.anchor, Vec3::new(5.0, 7.0, 6.0));
        assert_eq!(global.position, Vec2::ZERO);

        let json = world.to_scene(None).to_json().unwrap();
        let loaded = World::from_scene(&SceneFile::from_json(&json).unwrap()).unwrap();
        let ui = loaded
            .entities()
            .into_iter()
            .find(|entity| loaded.ui_of(*entity).is_some())
            .expect("la UI vuelve");
        let global = loaded.global_transform2d_of(ui).unwrap();
        assert_eq!(global.anchor, Vec3::new(5.0, 7.0, 6.0));
        assert_eq!(loaded.transform2d_of(ui).unwrap().plane, UiPlane::Zy);
    }

    /// Mezclar en el archivo componentes 2D y 3D se rechaza con un error
    /// claro, no se carga a medias (D127).
    #[test]
    fn scene_rejects_mixing_2d_and_3d_components() {
        let json = r#"{"version":1,"entities":[{"id":0,"name":"Mixta","ui":{"presence":"incidental","layer":1},"mesh":"cube"}]}"#;
        let scene = SceneFile::from_json(json).unwrap();
        let error = load_error(&scene);
        assert!(matches!(error, SceneError::Malformed(_)), "{error:?}");
        assert!(error.to_string().contains("2D"), "{error}");
    }

    /// D131: show_in_viewport viaja en el .zen; las escenas antiguas sin el
    /// campo cargan con true y un false explícito se conserva.
    #[test]
    fn ui_show_in_viewport_serializes_and_old_scenes_default_true() {
        let old = r#"{"version":1,"entities":[{"id":0,"name":"Vieja","ui":{"presence":"incidental","layer":1},"transform2d":{}}]}"#;
        let loaded = World::from_scene(&SceneFile::from_json(old).unwrap()).unwrap();
        let ui = loaded
            .ui_of(loaded.entities()[0])
            .expect("UI de la escena vieja");
        assert!(ui.show_in_viewport, "sin el campo, true");

        let mut world = World::new();
        let entity = world.spawn_empty();
        world
            .insert(
                entity,
                Ui {
                    show_in_viewport: false,
                    layer: 3,
                    ..Default::default()
                },
            )
            .unwrap();
        let json = world.to_scene(None).to_json().unwrap();
        assert!(json.contains("\"show_in_viewport\": false"), "{json}");
        let loaded = World::from_scene(&SceneFile::from_json(&json).unwrap()).unwrap();
        assert!(!loaded.ui_of(loaded.entities()[0]).unwrap().show_in_viewport);
    }
}
