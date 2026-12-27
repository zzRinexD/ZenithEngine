//! Historial de deshacer/rehacer del editor (5g, D104).
//!
//! Modelo: pila lineal de **comandos** con su inverso. Cada comando
//! guarda la foto exacta del estado afectado (antes y después) y
//! deshacer es reaplicar la foto «antes»; rehacer, la del «después».
//! Nada de deltas ni de reconstruir por operaciones simétricas: con
//! cuaterniones, reaplicar la foto restaura la orientación bit a bit
//! sin degradarla en ciclos (la rotación nunca pasa por grados, que
//! es una representación con clamp y bloqueo de cardán, D96).
//!
//! **Identidad estable de entidad**: los comandos nunca guardan el
//! `Entity` generacional de `gn-scene`, sino un [`StableEntityId`]
//! lógico que el editor asigna una vez por entidad y no reutiliza
//! nunca. El editor mantiene el registro `StableEntityId -> Entity`
//! vivo; al aplicar un comando se resuelve el id en ese momento. Así,
//! cuando en 5h deshacer un borrado recree la entidad (con un handle
//! generacional nuevo, porque el viejo quedó obsoleto al liberar el
//! índice), el registro apuntará la misma clave estable al handle
//! nuevo **antes** de que se reaplique ningún comando anterior, y
//! esos comandos seguirán encontrando a «su» entidad recreada en vez
//! de apuntar a un handle muerto o, peor, a una entidad distinta que
//! haya reusado el índice. El test
//! `command_resolves_through_the_stable_id_after_recreation` fija
//! este mecanismo: simula el ciclo borrado→recreación y el remapeo
//! del registro, y exige que el comando anterior se aplique sobre la
//! entidad recreada.
//!
//! Enganche futuro (5h/5i, documentado en D104 sin implementar
//! todavía): `CreateEntity`/`DeleteEntities`/`ReparentEntity` serán
//! variantes más de [`Command`] con el mismo principio —ids estables
//! para la entidad, el padre y los hijos, más la instantánea completa
//! de componentes (nombre, transform, malla, luz) para recrear— y el
//! editor las ejecutará a través de su registro: crear registra el
//! id estable contra el handle recién nacido; borrar retira el
//! registro al destruir. Como el historial es lineal, al llegar a un
//! comando su entidad (recreada si hizo falta) ya está registrada.

use std::{collections::HashMap, collections::VecDeque, fmt};

use gn_log::error;

use gn_math::Mat4;
use gn_scene::{
    CameraComponent, Children, Collider, Entity, Folder, Light, MeshRenderer, MeshSource, Name,
    Physics, ScriptEntry, TextureMapping, TextureSource, Transform, Transform2D, Ui, World,
};

use crate::inspector::{
    EditError, LightProperties, light_properties_of, set_light_properties, set_local_transform,
};

/// Máximo de comandos que guarda el historial (5g, D104): un arrastre
/// largo del Inspector o del gizmo es **un** comando, así que 100
/// operaciones cubren de sobra una sesión de edición; al superarlo
/// se olvida el más antiguo (deshacer deja de llegar hasta ahí, sin
/// error). Cada comando de esta etapa es un id y dos `Transform`
/// (36 bytes), sin presión de memoria.
pub const HISTORY_LIMIT: usize = 100;

/// Identidad lógica estable de una entidad en el editor (5g, D104):
/// la asigna el editor al conocer la entidad, no se reutiliza nunca
/// y sobrevive a que la entidad se destruya y se recree (deshacer un
/// borrado en 5h). Es lo que guardan los comandos; el `Entity`
/// generacional solo vive en el registro del editor y en el momento
/// de aplicar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct StableEntityId(pub u64);

/// Registro de identidades estables que el historial necesita para
/// aplicar comandos (5h): resolver un id al handle vivo de ahora y
/// (re)registrar/retirar mapeos al crear y destruir entidades. Lo
/// implementa [`StableRegistry`]; el editor guarda uno solo.
pub trait EntityRegistry {
    /// Handle vivo de un id estable, o `None` si no está registrado.
    fn resolve(&self, id: StableEntityId) -> Option<Entity>;
    /// Apunta la clave estable al handle dado, retirando cualquier
    /// mapeo anterior de esa entidad o de esa clave.
    fn register(&mut self, entity: Entity, id: StableEntityId);
    /// Retira el mapeo de una entidad (al destruirla).
    fn unregister(&mut self, entity: Entity);
}

/// Registro estable del editor (5h): clave lógica <-> handle vivo
/// en ambos sentidos, con contador de claves que nunca se reusa.
/// Al recrear una entidad (deshacer un borrado) la misma clave se
/// remapea al handle nuevo con `register`, y los comandos guardados
/// con esa clave la siguen encontrando.
#[derive(Debug)]
pub struct StableRegistry {
    by_stable: HashMap<StableEntityId, Entity>,
    by_entity: HashMap<Entity, StableEntityId>,
    next: u64,
}

impl Default for StableRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl StableRegistry {
    /// Registro vacío; la primera clave asignada es el 1.
    pub fn new() -> Self {
        Self {
            by_stable: HashMap::new(),
            by_entity: HashMap::new(),
            next: 1,
        }
    }

    /// Registra una entidad conocida con una clave nueva del
    /// contador (al arrancar o al conocerla por primera vez).
    pub fn register_new(&mut self, entity: Entity) -> StableEntityId {
        let id = self.next_id();
        self.register(entity, id);
        id
    }

    /// Reserva la siguiente clave sin registrar nada aún (crear una
    /// entidad nueva: la clave queda suya aunque el spawn falle).
    pub fn next_id(&mut self) -> StableEntityId {
        let id = StableEntityId(self.next);
        self.next += 1;
        id
    }

    /// Clave estable de una entidad viva: la suya si ya está
    /// registrada; si no, se le asigna una nueva y se registra.
    pub fn id_for(&mut self, entity: Entity) -> StableEntityId {
        if let Some(id) = self.by_entity.get(&entity) {
            return *id;
        }
        self.register_new(entity)
    }

    /// Entidades registradas ahora mismo.
    pub fn len(&self) -> usize {
        self.by_stable.len()
    }

    /// ¿Sin ninguna entidad registrada?
    pub fn is_empty(&self) -> bool {
        self.by_stable.is_empty()
    }
}

impl EntityRegistry for StableRegistry {
    fn resolve(&self, id: StableEntityId) -> Option<Entity> {
        self.by_stable.get(&id).copied()
    }

    fn register(&mut self, entity: Entity, id: StableEntityId) {
        if let Some(old_id) = self.by_entity.remove(&entity) {
            self.by_stable.remove(&old_id);
        }
        if let Some(old_entity) = self.by_stable.remove(&id) {
            self.by_entity.remove(&old_entity);
        }
        self.by_stable.insert(id, entity);
        self.by_entity.insert(entity, id);
    }

    fn unregister(&mut self, entity: Entity) {
        if let Some(id) = self.by_entity.remove(&entity) {
            self.by_stable.remove(&id);
        }
    }
}

/// Instantánea completa de una entidad para crearla o recrearla
/// (5h, D106): todo por ids estables, nunca handles vivos (salvo las
/// referencias a recursos GPU, que son handles de contenido y se
/// reutilizan tal cual). Con la lista de sus hermanos se restaura
/// también su posición exacta entre ellos.
#[derive(Debug, Clone, PartialEq)]
pub struct EntitySnapshot {
    /// Clave estable de la entidad.
    pub id: StableEntityId,
    /// Nombre crudo (puede ser vacío).
    pub name: String,
    /// Transform local, si lo tiene.
    pub transform: Option<Transform>,
    /// Componente UI (2D), si lo tiene.
    pub ui: Option<Ui>,
    /// Transform2D (2D), si lo tiene.
    pub transform2d: Option<Transform2D>,
    /// Malla y material, si los tiene.
    pub mesh: Option<MeshRenderer>,
    /// Descriptor semántico de la malla (para guardar la escena), si lo tiene.
    pub mesh_source: Option<MeshSource>,
    /// Descriptor de la textura (componente Texture), si lo tiene.
    pub texture: Option<TextureSource>,
    /// Mapeo UV de la textura, si lo tiene.
    pub texture_mapping: Option<TextureMapping>,
    /// Cámara (componente Camera), si la tiene.
    pub camera: Option<CameraComponent>,
    /// Luz direccional, si la tiene.
    pub light: Option<Light>,
    /// Collider (forma de colisión), si lo tiene.
    pub collider: Option<Collider>,
    /// Physics (dinámica del cuerpo), si lo tiene.
    pub physics: Option<Physics>,
    /// Componentes Script, en orden (vacío = ninguno).
    pub scripts: Vec<ScriptEntry>,
    /// ¿Carpeta organizativa? (se recrea con su marca y sin componentes)
    pub is_folder: bool,
    /// Color del icono si es carpeta: "" estándar, nombre de paleta o
    /// "#RRGGBB".
    pub folder_color: String,
    /// Padre por clave estable, si lo tiene.
    pub parent: Option<StableEntityId>,
    /// Hijos por clave estable, en su orden.
    pub children: Vec<StableEntityId>,
    /// Lista de hijos del padre (incluida esta entidad) en su orden
    /// al fotografiar: permite recolocarla en su sitio exacto.
    pub siblings: Vec<StableEntityId>,
}

/// Foto de los componentes editables de una entidad (los que el panel
/// Componentes puede añadir, quitar o cambiar). Cada categoría es
/// `Option`: `None` = el componente no está.
#[derive(Debug, Clone, PartialEq)]
pub struct EntityComponents {
    pub transform: Option<Transform>,
    pub ui: Option<Ui>,
    pub transform2d: Option<Transform2D>,
    pub mesh: Option<MeshRenderer>,
    pub mesh_source: Option<MeshSource>,
    pub texture: Option<TextureSource>,
    pub texture_mapping: Option<TextureMapping>,
    pub camera: Option<CameraComponent>,
    pub light: Option<Light>,
    pub collider: Option<Collider>,
    pub physics: Option<Physics>,
    /// Componentes Script, en orden (vacío = ninguno).
    pub scripts: Vec<ScriptEntry>,
}

impl EntityComponents {
    /// Foto de la entidad tal como está ahora en el mundo.
    pub fn of(world: &World, entity: Entity) -> Self {
        Self {
            transform: world.transform_of(entity),
            ui: world.ui_of(entity),
            transform2d: world.transform2d_of(entity),
            mesh: world.mesh_renderer_of(entity),
            mesh_source: world.mesh_source_of(entity),
            texture: world.texture_source_of(entity),
            texture_mapping: world.texture_mapping_of(entity),
            camera: world.camera_of(entity),
            light: world.light_of(entity),
            collider: world.collider_of(entity),
            physics: world.physics_of(entity),
            scripts: world.scripts_of(entity),
        }
    }

    /// Escribe la foto en el mundo: inserta lo que tiene y quita lo que
    /// no. El Transform va con su GlobalTransform (invariante de
    /// `gn-scene`).
    pub fn apply(&self, world: &mut World, entity: Entity) {
        // Primero se retira lo 2D que la foto no tenga: una entidad no puede
        // tener Transform 3D y UI/Transform2D a la vez (D127).
        if self.ui.is_none() {
            world.remove::<Ui>(entity);
        }
        if self.transform2d.is_none() {
            world.remove::<Transform2D>(entity);
        }
        match self.transform {
            Some(transform) => {
                let _ = world.insert_transform(entity, transform);
            }
            None => world.remove_transform(entity),
        }
        match &self.mesh {
            Some(mesh) => {
                let _ = world.insert(entity, mesh.clone());
            }
            None => world.remove::<MeshRenderer>(entity),
        }
        match &self.mesh_source {
            Some(source) => {
                let _ = world.insert(entity, source.clone());
            }
            None => world.remove::<MeshSource>(entity),
        }
        match &self.texture {
            Some(texture) => {
                let _ = world.insert(entity, texture.clone());
            }
            None => world.remove::<TextureSource>(entity),
        }
        match &self.texture_mapping {
            Some(mapping) => {
                let _ = world.insert(entity, mapping.clone());
            }
            None => world.remove::<TextureMapping>(entity),
        }
        match self.camera {
            Some(camera) => {
                let _ = world.insert(entity, camera);
            }
            None => world.remove::<CameraComponent>(entity),
        }
        match self.light {
            Some(light) => {
                let _ = world.insert(entity, light);
            }
            None => world.remove::<Light>(entity),
        }
        match self.collider {
            Some(collider) => {
                let _ = world.insert(entity, collider);
            }
            None => world.remove::<Collider>(entity),
        }
        match self.physics {
            Some(physics) => {
                let _ = world.insert(entity, physics);
            }
            None => world.remove::<Physics>(entity),
        }
        if let Some(ui) = self.ui {
            let _ = world.insert(entity, ui);
        }
        if let Some(transform) = self.transform2d {
            let _ = world.insert(entity, transform);
        }
        if let Err(err) = world.set_scripts(entity, self.scripts.clone()) {
            error!("historial: no se pudieron aplicar los scripts: {err}");
        }
        world.propagate();
    }

    /// Ajusta la foto a las reglas de D127 antes de guardarla como «después»:
    /// capa mínima 1 y plano XY cuando la UI es incidental. La foto «antes» no
    /// se toca: es el estado exacto que restaura el deshacer.
    pub fn normalize_2d(&mut self) {
        if let Some(ui) = &mut self.ui {
            ui.layer = ui.layer.max(Ui::MIN_LAYER);
            if ui.presence == gn_scene::UiPresence::Incidental
                && let Some(transform) = &mut self.transform2d
            {
                transform.plane = gn_scene::UiPlane::Xy;
            }
        }
    }
}

/// Error al aplicar un comando del historial.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HistoryError {
    /// El id estable no está en el registro del editor: la entidad no
    /// existe ahora mismo (p. ej. borrada y aún no recreada). El
    /// historial no se mueve: el comando queda donde estaba.
    UnknownEntity(StableEntityId),
    /// El registro apunta a un handle que ya no vive en el mundo.
    StaleEntity(StableEntityId),
    /// La foto a reaplicar no se pudo escribir en el mundo.
    Edit(EditError),
}

impl fmt::Display for HistoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HistoryError::UnknownEntity(id) => write!(
                f,
                "la entidad {} no existe ahora en el registro: no se puede deshacer sobre ella",
                id.0
            ),
            HistoryError::StaleEntity(id) => write!(
                f,
                "la entidad {} ya no existe en el mundo: no se puede deshacer sobre ella",
                id.0
            ),
            HistoryError::Edit(err) => write!(f, "no se pudo reaplicar el cambio: {err}"),
        }
    }
}

impl std::error::Error for HistoryError {}

/// Foto de un hijo compensado, por id estable: su Transform local y su
/// matriz padre-inversa opcional antes y después.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChildTransformPhoto {
    /// Hijo afectado, por su id estable.
    pub id: StableEntityId,
    /// Local antes.
    pub before: Transform,
    /// Local después.
    pub after: Transform,
    /// Matriz padre-inversa antes (si la tenía).
    pub before_parent_inverse: Option<Mat4>,
    /// Matriz padre-inversa después.
    pub after_parent_inverse: Option<Mat4>,
}

/// Un comando deshacible. Hay cambios de `Transform` local (gizmo e
/// Inspector, 5g), de propiedades de luz (4e etapa 2) y estructurales
/// de crear/eliminar con instantánea completa (5h, D106), todos con
/// foto antes/después o instantánea; reparentar/reordenar (5i) se
/// añadirá como variante más sin cambiar el historial (D104).
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// El `Transform` **local** de una entidad pasó de `before` a
    /// `after` (fotografías exactas, cuaternión incluido). Deshacer
    /// reaplica `before`; rehacer, `after`. Restaurar el local exacto
    /// restaura también el global derivado, con padre o sin él.
    SetTransform {
        /// Entidad afectada, por su id estable (nunca el handle).
        entity: StableEntityId,
        /// Foto exacta antes del cambio.
        before: Transform,
        /// Foto exacta después del cambio.
        after: Transform,
    },
    /// Las propiedades editables de una luz direccional pasaron de
    /// `before` a `after` (4e etapa 2): color, intensidad y si
    /// proyecta sombra, fotografiadas enteras como en `SetTransform`.
    SetLightProperties {
        /// Entidad afectada, por su id estable (nunca el handle).
        entity: StableEntityId,
        /// Foto exacta antes del cambio.
        before: LightProperties,
        /// Foto exacta después del cambio.
        after: LightProperties,
    },
    /// Se creó una entidad (5h): deshacer la destruye, rehacer la
    /// recrea desde su instantánea con la misma clave estable.
    CreateEntity {
        /// Instantánea completa de la entidad creada.
        entity: EntitySnapshot,
    },
    /// Se eliminaron entidades con TODOS sus descendientes (5h):
    /// instantáneas en orden preorden (padres antes que hijos).
    /// Deshacer las recrea exactas con sus claves estables; rehacer
    /// vuelve a eliminarlas.
    DeleteEntities {
        /// Instantáneas en preorden de los árboles borrados.
        entities: Vec<EntitySnapshot>,
    },
    /// Se crearon varias entidades de golpe (duplicar un árbol): las
    /// mismas instantáneas que un borrado, al revés. Deshacer las
    /// destruye todas; rehacer las recrea.
    CreateEntities {
        /// Instantáneas en preorden de los árboles creados.
        entities: Vec<EntitySnapshot>,
    },
    /// Reemparentar/reordenar (5i): padre, índice entre hermanos y
    /// `Transform` local pasaron de sus fotos «antes» a las
    /// «después». Las fotos del Transform son exactas y se calcularon
    /// para conservar la matriz global, así que deshacer devuelve el
    /// objeto a su sitio visual.
    Reparent {
        /// Entidad movida, por su id estable.
        entity: StableEntityId,
        /// Padre antes (`None` = raíz).
        before_parent: Option<StableEntityId>,
        /// Padre después (`None` = raíz).
        after_parent: Option<StableEntityId>,
        /// Índice entre hermanos antes.
        before_index: usize,
        /// Índice entre hermanos después.
        after_index: usize,
        /// `Transform` local antes.
        before_transform: Transform,
        /// `Transform` local después.
        after_transform: Transform,
        /// Matriz padre-inversa antes (corrección de cizalladura).
        before_parent_inverse: Option<Mat4>,
        /// Matriz padre-inversa después (al reemparentar se retira).
        after_parent_inverse: Option<Mat4>,
    },
    /// Renombrar una entidad desde la Jerarquía (doble click o F2):
    /// el nombre pasó de `before` a `after`.
    Rename {
        /// Entidad renombrada, por su id estable.
        entity: StableEntityId,
        /// Nombre antes.
        before: String,
        /// Nombre después.
        after: String,
    },
    /// Se movió una entidad conservando la global de sus hijos
    /// directos («Local» del Inspector con hijos): el padre y cada
    /// hijo compensado, con fotos exactas. Deshacer lo devuelve todo.
    SetTransformKeepingChildren {
        /// Entidad editada, por su id estable.
        entity: StableEntityId,
        /// Local del padre antes.
        before: Transform,
        /// Local del padre después.
        after: Transform,
        /// Fotos de cada hijo compensado (local y padre-inversa).
        children: Vec<ChildTransformPhoto>,
    },
    /// Se cambió la matriz padre-inversa de una entidad (limpiarla desde
    /// el Inspector), junto a la foto de su Transform local.
    SetParentInverse {
        /// Entidad afectada, por su id estable.
        entity: StableEntityId,
        /// Matriz padre-inversa antes.
        before_inverse: Option<Mat4>,
        /// Matriz padre-inversa después.
        after_inverse: Option<Mat4>,
        /// Local antes.
        before: Transform,
        /// Local después.
        after: Transform,
    },
    /// Componentes editables de una entidad cambiaron desde el Inspector
    /// (añadir, quitar o cambiar la malla): fotos completas antes y
    /// después, como el resto.
    SetComponents {
        /// Entidad afectada, por su id estable.
        entity: StableEntityId,
        /// Foto antes del cambio.
        before: EntityComponents,
        /// Foto después del cambio.
        after: EntityComponents,
    },
    /// Cambió el color del icono de una carpeta (menú contextual de la
    /// Jerarquía): de `before` a `after` ("" = estándar).
    SetFolderColor {
        /// Carpeta afectada, por su id estable.
        entity: StableEntityId,
        /// Color antes.
        before: String,
        /// Color después.
        after: String,
    },
}

impl Command {
    /// Comando de cambio de transform, o `None` si no cambia nada
    /// (`before == after`: soltar un arrastre donde empezó, confirmar
    /// el mismo valor tecleado, restablecer lo ya restablecido). Los
    /// cambios nulos no se registran (5g).
    pub fn set_transform(
        entity: StableEntityId,
        before: Transform,
        after: Transform,
    ) -> Option<Self> {
        (before != after).then_some(Self::SetTransform {
            entity,
            before,
            after,
        })
    }

    /// Comando de cambio de propiedades de luz, o `None` si no cambia
    /// nada (mismos foto antes y después, p. ej. soltar un campo donde
    /// empezó). Los cambios nulos no se registran.
    pub fn set_light_properties(
        entity: StableEntityId,
        before: LightProperties,
        after: LightProperties,
    ) -> Option<Self> {
        (before != after).then_some(Self::SetLightProperties {
            entity,
            before,
            after,
        })
    }

    /// Comando de creación desde una instantánea (5h).
    pub fn create_entity(entity: EntitySnapshot) -> Self {
        Self::CreateEntity { entity }
    }

    /// Comando de borrado desde instantáneas en preorden (5h):
    /// `None` si la lista está vacía.
    pub fn delete_entities(entities: Vec<EntitySnapshot>) -> Option<Self> {
        (!entities.is_empty()).then_some(Self::DeleteEntities { entities })
    }

    /// Comando de creación múltiple desde instantáneas en preorden
    /// (duplicar un árbol): `None` si la lista está vacía.
    pub fn create_entities(entities: Vec<EntitySnapshot>) -> Option<Self> {
        (!entities.is_empty()).then_some(Self::CreateEntities { entities })
    }

    /// Comando de reemparentar/reordenar (5i), o `None` si no cambia
    /// ni el padre ni el índice entre hermanos.
    #[allow(clippy::too_many_arguments)]
    pub fn reparent(
        entity: StableEntityId,
        before_parent: Option<StableEntityId>,
        after_parent: Option<StableEntityId>,
        before_index: usize,
        after_index: usize,
        before_transform: Transform,
        after_transform: Transform,
        before_parent_inverse: Option<Mat4>,
        after_parent_inverse: Option<Mat4>,
    ) -> Option<Self> {
        (before_parent != after_parent || before_index != after_index).then_some(Self::Reparent {
            entity,
            before_parent,
            after_parent,
            before_index,
            after_index,
            before_transform,
            after_transform,
            before_parent_inverse,
            after_parent_inverse,
        })
    }

    /// Comando de cambio de la matriz padre-inversa (limpiarla), o
    /// `None` si no cambia nada.
    pub fn set_parent_inverse(
        entity: StableEntityId,
        before_inverse: Option<Mat4>,
        after_inverse: Option<Mat4>,
        before: Transform,
        after: Transform,
    ) -> Option<Self> {
        (before_inverse != after_inverse || before != after).then_some(Self::SetParentInverse {
            entity,
            before_inverse,
            after_inverse,
            before,
            after,
        })
    }

    /// Comando de renombrado, o `None` si el nombre no cambia.
    pub fn rename(entity: StableEntityId, before: String, after: String) -> Option<Self> {
        (before != after).then_some(Self::Rename {
            entity,
            before,
            after,
        })
    }

    /// Comando de cambio de componentes del Inspector, o `None` si la
    /// foto no cambia (p. ej. añadir algo ya presente).
    pub fn set_components(
        entity: StableEntityId,
        before: EntityComponents,
        after: EntityComponents,
    ) -> Option<Self> {
        (before != after).then_some(Self::SetComponents {
            entity,
            before,
            after,
        })
    }

    /// Comando de cambio del color de una carpeta, o `None` si no cambia
    /// ("" = estándar).
    pub fn set_folder_color(entity: StableEntityId, before: String, after: String) -> Option<Self> {
        (before != after).then_some(Self::SetFolderColor {
            entity,
            before,
            after,
        })
    }

    /// Comando de una edición local que conservó la global de los hijos,
    /// o `None` si el padre no cambió.
    pub fn set_transform_keeping_children(
        entity: StableEntityId,
        before: Transform,
        after: Transform,
        children: Vec<ChildTransformPhoto>,
    ) -> Option<Self> {
        (before != after || !children.is_empty()).then_some(Self::SetTransformKeepingChildren {
            entity,
            before,
            after,
            children,
        })
    }

    /// Entidad afectada, por su id estable.
    pub fn entity(&self) -> StableEntityId {
        match self {
            Command::SetTransform { entity, .. } | Command::SetLightProperties { entity, .. } => {
                *entity
            }
            Command::SetTransformKeepingChildren { entity, .. } => *entity,
            Command::CreateEntity { entity } => entity.id,
            Command::CreateEntities { entities } => entities
                .first()
                .map_or(StableEntityId(0), |snapshot| snapshot.id),
            Command::DeleteEntities { entities } => entities
                .first()
                .map_or(StableEntityId(0), |snapshot| snapshot.id),
            Command::Reparent { entity, .. } => *entity,
            Command::Rename { entity, .. } => *entity,
            Command::SetParentInverse { entity, .. } => *entity,
            Command::SetComponents { entity, .. } => *entity,
            Command::SetFolderColor { entity, .. } => *entity,
        }
    }

    /// `true` si el comando no cambia nada y no debe registrarse.
    pub fn is_noop(&self) -> bool {
        match self {
            Command::SetTransform { before, after, .. } => before == after,
            Command::SetTransformKeepingChildren { before, after, .. } => before == after,
            Command::SetLightProperties { before, after, .. } => before == after,
            Command::CreateEntity { .. } => false,
            Command::CreateEntities { entities } => entities.is_empty(),
            Command::DeleteEntities { entities } => entities.is_empty(),
            Command::Reparent {
                before_parent,
                after_parent,
                before_index,
                after_index,
                ..
            } => before_parent == after_parent && before_index == after_index,
            Command::Rename { before, after, .. } => before == after,
            Command::SetParentInverse {
                before_inverse,
                after_inverse,
                before,
                after,
                ..
            } => before_inverse == after_inverse && before == after,
            Command::SetComponents { before, after, .. } => before == after,
            Command::SetFolderColor { before, after, .. } => before == after,
        }
    }
}

/// Resultado de reaplicar un comando: qué entidad se tocó y qué foto
/// se reaplicó. Lo consume el editor para refrescar lo dibujado con
/// la misma regla de textura que una edición normal (mover una luz
/// no re-renderiza, rotarla sí, 5e; cualquier propiedad de luz sí
/// cambia la imagen).
#[derive(Debug, Clone, PartialEq)]
pub enum Applied {
    /// Se reaplicó una foto del `Transform` local.
    Transform(AppliedTransform),
    /// Se reaplicó una foto de propiedades de luz.
    LightProperties {
        /// Entidad tocada (handle vivo resuelto en el momento).
        entity: Entity,
        /// Propiedades que había justo antes de reaplicar.
        from: LightProperties,
        /// Foto reaplicada (la que quedó en la luz).
        to: LightProperties,
    },
    /// Se creó (o recreó) una entidad.
    Created {
        /// Entidad recién nacida (handle vivo).
        entity: Entity,
    },
    /// Se eliminaron entidades (handles ya muertos, en el orden de
    /// la instantánea).
    Deleted {
        /// Entidades eliminadas en orden preorden.
        entities: Vec<Entity>,
    },
    /// Se reemparentó o reordenó una entidad (5i).
    Reparented {
        /// Entidad movida (handle vivo resuelto en el momento).
        entity: Entity,
    },
    /// Se renombró una entidad (doble click o F2).
    Renamed {
        /// Entidad renombrada (handle vivo resuelto en el momento).
        entity: Entity,
    },
    /// Se cambió el color del icono de una carpeta.
    FolderColorChanged {
        /// Carpeta afectada (handle vivo resuelto en el momento).
        entity: Entity,
    },
    /// Se movió una entidad conservando la global de sus hijos.
    TransformKeepingChildren {
        /// Entidad editada (handle vivo).
        entity: Entity,
    },
    /// Se cambió la matriz padre-inversa de una entidad.
    ParentInverseChanged {
        /// Entidad tocada (handle vivo).
        entity: Entity,
    },
    /// Se cambiaron componentes editables desde el Inspector.
    ComponentsChanged {
        /// Entidad tocada (handle vivo).
        entity: Entity,
    },
}

/// Detalle de un aplicado de `SetTransform`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AppliedTransform {
    /// Entidad tocada (handle vivo resuelto en el momento).
    pub entity: Entity,
    /// Transform local que había justo antes de reaplicar.
    pub from: Transform,
    /// Foto reaplicada (la que quedó en el mundo).
    pub to: Transform,
}

/// Pila lineal de comandos: lo deshecho va a la pila de rehacer, y
/// registrar un comando nuevo descarta lo que hubiera para rehacer
/// (la rama alternativa deja de existir). Acotada a
/// [`HISTORY_LIMIT`] comandos; al pasar, se olvida el más antiguo.
#[derive(Debug, Clone, Default)]
pub struct History {
    undo_stack: VecDeque<Command>,
    redo_stack: Vec<Command>,
}

impl History {
    /// Historial vacío.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registra un comando como la última acción deshacible y
    /// descarta la pila de rehacer. Devuelve `false` sin tocar nada
    /// (ni siquiera la pila de rehacer) si el comando es nulo.
    pub fn push(&mut self, command: Command) -> bool {
        if command.is_noop() {
            return false;
        }
        self.redo_stack.clear();
        self.undo_stack.push_back(command);
        while self.undo_stack.len() > HISTORY_LIMIT {
            self.undo_stack.pop_front();
        }
        true
    }

    /// ¿Hay algo que deshacer?
    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    /// ¿Hay algo que rehacer?
    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    /// Comandos que se pueden deshacer ahora mismo.
    pub fn undo_len(&self) -> usize {
        self.undo_stack.len()
    }

    /// Comandos que se pueden rehacer ahora mismo.
    pub fn redo_len(&self) -> usize {
        self.redo_stack.len()
    }

    /// Deshace la última acción reaplicando su foto «antes» sobre la
    /// entidad que el registro resuelva **ahora** para su id estable.
    /// Sin nada que deshacer devuelve `Ok(None)` y no toca el mundo.
    /// Si la entidad no se puede resolver o la foto no se puede
    /// escribir, devuelve error y las pilas no se mueven.
    pub fn undo(
        &mut self,
        world: &mut World,
        registry: &mut dyn EntityRegistry,
    ) -> Result<Option<Applied>, HistoryError> {
        let Some(command) = self.undo_stack.back().cloned() else {
            return Ok(None);
        };
        let applied = apply_command(world, registry, &command, true)?;
        self.undo_stack.pop_back();
        self.redo_stack.push(command);
        Ok(Some(applied))
    }

    /// Rehace la última acción deshecha reaplicando su foto
    /// «después». Sin nada que rehacer devuelve `Ok(None)` y no toca
    /// el mundo; con error, las pilas no se mueven.
    pub fn redo(
        &mut self,
        world: &mut World,
        registry: &mut dyn EntityRegistry,
    ) -> Result<Option<Applied>, HistoryError> {
        let Some(command) = self.redo_stack.pop() else {
            return Ok(None);
        };
        // Se reaplica antes de mover el comando a la pila de
        // deshacer: si falla, vuelve a la de rehacer tal cual.
        match apply_command(world, registry, &command, false) {
            Ok(applied) => {
                self.undo_stack.push_back(command);
                Ok(Some(applied))
            }
            Err(err) => {
                self.redo_stack.push(command);
                Err(err)
            }
        }
    }

    /// Ejecuta un comando nuevo y lo registra (5h): aplica su estado
    /// «después» y lo apila para deshacer, descartando el rehacer
    /// como cualquier acción nueva. Un comando nulo no aplica ni
    /// registra (`Ok(None)`).
    pub fn execute(
        &mut self,
        world: &mut World,
        registry: &mut dyn EntityRegistry,
        command: Command,
    ) -> Result<Option<Applied>, HistoryError> {
        if command.is_noop() {
            return Ok(None);
        }
        let applied = apply_command(world, registry, &command, false)?;
        self.push(command);
        Ok(Some(applied))
    }
}

/// Recrea las entidades de `snapshots` (preorden: padres antes que
/// hijos) con sus claves estables (5h). Los padres fuera de la lista
/// se resuelven ANTES de crear nada; si falta alguno no se toca el
/// mundo. Devuelve los handles recién nacidos en el orden entrante.
fn restore_snapshots(
    world: &mut World,
    registry: &mut dyn EntityRegistry,
    snapshots: &[EntitySnapshot],
) -> Result<Vec<Entity>, HistoryError> {
    let inside: Vec<StableEntityId> = snapshots.iter().map(|s| s.id).collect();
    for snapshot in snapshots {
        if let Some(parent) = snapshot.parent
            && !inside.contains(&parent)
            && registry.resolve(parent).is_none()
        {
            return Err(HistoryError::UnknownEntity(parent));
        }
    }
    let mut created = Vec::with_capacity(snapshots.len());
    for snapshot in snapshots {
        // Una foto sin Transform es la de una entidad vacía: se recrea sin él.
        let entity = if snapshot.transform.is_some() {
            world.spawn()
        } else {
            world.spawn_empty()
        };
        let _ = world.insert(entity, Name(snapshot.name.clone()));
        if snapshot.is_folder {
            let _ = world.insert(
                entity,
                Folder {
                    color: snapshot.folder_color.clone(),
                },
            );
        }
        if let Some(transform) = snapshot.transform {
            let _ = world.insert(entity, transform);
        }
        if let Some(ui) = snapshot.ui {
            let _ = world.insert(entity, ui);
        }
        if let Some(transform) = snapshot.transform2d {
            let _ = world.insert(entity, transform);
        }
        if let Some(mesh) = &snapshot.mesh {
            let _ = world.insert(entity, mesh.clone());
        }
        if let Some(mesh_source) = &snapshot.mesh_source {
            let _ = world.insert(entity, mesh_source.clone());
        }
        if let Some(texture) = &snapshot.texture {
            let _ = world.insert(entity, texture.clone());
        }
        if let Some(mapping) = &snapshot.texture_mapping {
            let _ = world.insert(entity, mapping.clone());
        }
        if let Some(camera) = snapshot.camera {
            let _ = world.insert(entity, camera);
        }
        if let Some(light) = snapshot.light {
            let _ = world.insert(entity, light);
        }
        if let Some(collider) = snapshot.collider {
            let _ = world.insert(entity, collider);
        }
        if let Some(physics) = snapshot.physics {
            let _ = world.insert(entity, physics);
        }
        let _ = world.set_scripts(entity, snapshot.scripts.clone());
        registry.register(entity, snapshot.id);
        created.push(entity);
        if let Some(parent_id) = snapshot.parent {
            let parent = registry
                .resolve(parent_id)
                .ok_or(HistoryError::UnknownEntity(parent_id))?;
            world
                .set_parent(entity, parent)
                .map_err(|_| HistoryError::StaleEntity(parent_id))?;
        }
    }
    world.propagate();
    // Orden exacto entre hermanos: la lista fotografiada de cada
    // padre manda sobre el orden de llegada de `set_parent`.
    for snapshot in snapshots {
        if let Some(parent_id) = snapshot.parent {
            let Some(parent) = registry.resolve(parent_id) else {
                continue;
            };
            let children: Vec<Entity> = snapshot
                .siblings
                .iter()
                .filter_map(|id| registry.resolve(*id))
                .collect();
            if !children.is_empty() {
                let _ = world.insert(parent, Children(children));
            }
        }
    }
    world.propagate();
    Ok(created)
}

/// Destruye las entidades de `snapshots` (preorden) y sus claves
/// (5h): primero se resuelven todas (si falta alguna no se toca el
/// mundo), luego se desregistran y se destruyen en orden inverso
/// (hijos antes que padres, para que cada `despawn` sea de una sola
/// entidad y los índices liberados se reusen en orden al recrear).
fn destroy_snapshots(
    world: &mut World,
    registry: &mut dyn EntityRegistry,
    snapshots: &[EntitySnapshot],
) -> Result<Vec<Entity>, HistoryError> {
    let mut resolved = Vec::with_capacity(snapshots.len());
    for snapshot in snapshots {
        let entity = registry
            .resolve(snapshot.id)
            .ok_or(HistoryError::UnknownEntity(snapshot.id))?;
        if !world.contains(entity) {
            return Err(HistoryError::StaleEntity(snapshot.id));
        }
        resolved.push(entity);
    }
    for entity in resolved.iter().rev() {
        registry.unregister(*entity);
        world.despawn(*entity);
    }
    world.propagate();
    Ok(resolved)
}

/// Reaplica la foto de `command` (`before` al deshacer, `after` al
/// rehacer) resolviendo su id estable en `registry` en este momento.
/// Crear/borrar van por `restore_snapshots`/`destroy_snapshots`.
fn apply_command(
    world: &mut World,
    registry: &mut dyn EntityRegistry,
    command: &Command,
    use_before: bool,
) -> Result<Applied, HistoryError> {
    match command {
        Command::CreateEntity { entity: snapshot } => {
            if use_before {
                let destroyed = destroy_snapshots(world, registry, std::slice::from_ref(snapshot))?;
                Ok(Applied::Deleted {
                    entities: destroyed,
                })
            } else {
                let created = restore_snapshots(world, registry, std::slice::from_ref(snapshot))?;
                Ok(Applied::Created { entity: created[0] })
            }
        }
        Command::DeleteEntities { entities } => {
            if use_before {
                let created = restore_snapshots(world, registry, entities)?;
                let entity = created
                    .first()
                    .copied()
                    .ok_or(HistoryError::UnknownEntity(StableEntityId(0)))?;
                Ok(Applied::Created { entity })
            } else {
                let destroyed = destroy_snapshots(world, registry, entities)?;
                Ok(Applied::Deleted {
                    entities: destroyed,
                })
            }
        }
        Command::CreateEntities { entities } => {
            if use_before {
                let destroyed = destroy_snapshots(world, registry, entities)?;
                Ok(Applied::Deleted {
                    entities: destroyed,
                })
            } else {
                let created = restore_snapshots(world, registry, entities)?;
                let entity = created
                    .first()
                    .copied()
                    .ok_or(HistoryError::UnknownEntity(StableEntityId(0)))?;
                Ok(Applied::Created { entity })
            }
        }
        Command::SetTransform {
            before,
            after,
            entity: id,
        } => {
            let entity = registry
                .resolve(*id)
                .ok_or(HistoryError::UnknownEntity(*id))?;
            let from = world
                .transform_of(entity)
                .ok_or(HistoryError::StaleEntity(*id))?;
            let to = if use_before { *before } else { *after };
            set_local_transform(world, entity, to).map_err(HistoryError::Edit)?;
            Ok(Applied::Transform(AppliedTransform { entity, from, to }))
        }
        Command::SetLightProperties {
            before,
            after,
            entity: id,
        } => {
            let entity = registry
                .resolve(*id)
                .ok_or(HistoryError::UnknownEntity(*id))?;
            let from = light_properties_of(world, entity).ok_or(HistoryError::StaleEntity(*id))?;
            let to = if use_before { *before } else { *after };
            set_light_properties(world, entity, to).map_err(HistoryError::Edit)?;
            Ok(Applied::LightProperties { entity, from, to })
        }
        Command::Reparent {
            entity: id,
            before_parent,
            after_parent,
            before_index,
            after_index,
            before_transform,
            after_transform,
            before_parent_inverse,
            after_parent_inverse,
        } => {
            let entity = registry
                .resolve(*id)
                .ok_or(HistoryError::UnknownEntity(*id))?;
            let (parent_id, index, transform, parent_inverse) = if use_before {
                (
                    before_parent,
                    *before_index,
                    *before_transform,
                    *before_parent_inverse,
                )
            } else {
                (
                    after_parent,
                    *after_index,
                    *after_transform,
                    *after_parent_inverse,
                )
            };
            let parent = match parent_id {
                Some(parent_id) => {
                    let parent = registry
                        .resolve(*parent_id)
                        .ok_or(HistoryError::UnknownEntity(*parent_id))?;
                    Some(parent)
                }
                None => None,
            };
            match parent {
                Some(parent) => {
                    // Mismo camino que el arrastre de Jerarquía (D149):
                    // `set_parent_keep_world`/`set_parent_at_keep_world`
                    // conservan la matriz global del hijo al cambiar de
                    // padre y retiran su ParentInverse; después se
                    // reaplica la foto exacta del comando (cuaternión,
                    // local y ParentInverse incluidos, también al
                    // reordenar con corrección).
                    let remaining = world
                        .children(parent)
                        .into_iter()
                        .filter(|child| *child != entity)
                        .count();
                    if index >= remaining {
                        world
                            .set_parent_keep_world(entity, parent)
                            .map_err(|_| HistoryError::StaleEntity(*id))?;
                    } else {
                        world
                            .set_parent_at_keep_world(entity, parent, index)
                            .map_err(|_| HistoryError::StaleEntity(*id))?;
                    }
                }
                None => {
                    let kept = world.local_transform_for_new_parent(entity, None);
                    world
                        .remove_parent(entity)
                        .map_err(|_| HistoryError::StaleEntity(*id))?;
                    if let Some(local) = kept {
                        set_local_transform(world, entity, local).map_err(HistoryError::Edit)?;
                    }
                    world
                        .set_parent_inverse(entity, None)
                        .map_err(|_| HistoryError::StaleEntity(*id))?;
                }
            }
            set_local_transform(world, entity, transform).map_err(HistoryError::Edit)?;
            world
                .set_parent_inverse(entity, parent_inverse)
                .map_err(|_| HistoryError::StaleEntity(*id))?;
            Ok(Applied::Reparented { entity })
        }
        Command::Rename {
            entity: id,
            before,
            after,
        } => {
            let entity = registry
                .resolve(*id)
                .ok_or(HistoryError::UnknownEntity(*id))?;
            let name = if use_before {
                before.clone()
            } else {
                after.clone()
            };
            world
                .insert(entity, Name(name))
                .map_err(|_| HistoryError::StaleEntity(*id))?;
            Ok(Applied::Renamed { entity })
        }
        Command::SetTransformKeepingChildren {
            entity: id,
            before,
            after,
            children,
        } => {
            let entity = registry
                .resolve(*id)
                .ok_or(HistoryError::UnknownEntity(*id))?;
            set_local_transform(world, entity, if use_before { *before } else { *after })
                .map_err(HistoryError::Edit)?;
            for photo in children {
                let child = registry
                    .resolve(photo.id)
                    .ok_or(HistoryError::UnknownEntity(photo.id))?;
                set_local_transform(
                    world,
                    child,
                    if use_before {
                        photo.before
                    } else {
                        photo.after
                    },
                )
                .map_err(HistoryError::Edit)?;
                let inverse = if use_before {
                    photo.before_parent_inverse
                } else {
                    photo.after_parent_inverse
                };
                world
                    .set_parent_inverse(child, inverse)
                    .map_err(|_| HistoryError::StaleEntity(photo.id))?;
            }
            Ok(Applied::TransformKeepingChildren { entity })
        }
        Command::SetParentInverse {
            entity: id,
            before_inverse,
            after_inverse,
            before,
            after,
        } => {
            let entity = registry
                .resolve(*id)
                .ok_or(HistoryError::UnknownEntity(*id))?;
            set_local_transform(world, entity, if use_before { *before } else { *after })
                .map_err(HistoryError::Edit)?;
            world
                .set_parent_inverse(
                    entity,
                    if use_before {
                        *before_inverse
                    } else {
                        *after_inverse
                    },
                )
                .map_err(|_| HistoryError::StaleEntity(*id))?;
            Ok(Applied::ParentInverseChanged { entity })
        }
        Command::SetComponents {
            entity: id,
            before,
            after,
        } => {
            let entity = registry
                .resolve(*id)
                .ok_or(HistoryError::UnknownEntity(*id))?;
            let components = if use_before { before } else { after };
            components.apply(world, entity);
            Ok(Applied::ComponentsChanged { entity })
        }
        Command::SetFolderColor {
            entity: id,
            before,
            after,
        } => {
            let entity = registry
                .resolve(*id)
                .ok_or(HistoryError::UnknownEntity(*id))?;
            let color = if use_before { before } else { after };
            world
                .insert(
                    entity,
                    Folder {
                        color: color.clone(),
                    },
                )
                .map_err(|_| HistoryError::StaleEntity(*id))?;
            Ok(Applied::FolderColorChanged { entity })
        }
    }
}

/// Atajo de teclado del historial (5g): qué pide el usuario, sin
/// aplicar nada. Ctrl+Z deshace; Ctrl+Y y Ctrl+Shift+Z rehacen
/// (los dos gestos habituales). Las repeticiones de tecla no cuentan
/// (un Ctrl+Z mantenido deshace un paso, no todos), y sin Ctrl (o
/// con Alt, otro atajo del sistema) no es un atajo del editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryShortcut {
    /// Ctrl+Z.
    Undo,
    /// Ctrl+Y o Ctrl+Shift+Z.
    Redo,
}

/// Decide el atajo a partir de una pulsación: función pura, la
/// guarda de «con un campo en edición no toca el historial» vive en
/// el editor, que ni llama a esto con el foco en un campo (5g).
pub fn shortcut_for(
    key: eframe::egui::Key,
    modifiers: eframe::egui::Modifiers,
    repeat: bool,
) -> Option<HistoryShortcut> {
    use eframe::egui::Key;
    if repeat || modifiers.alt || !(modifiers.ctrl || modifiers.command) {
        return None;
    }
    match key {
        Key::Z if modifiers.shift => Some(HistoryShortcut::Redo),
        Key::Z => Some(HistoryShortcut::Undo),
        Key::Y => Some(HistoryShortcut::Redo),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gn_core::store::{Handle, MaterialTag, MeshTag};
    use gn_math::{EulerRot, Quat, Vec3};
    use gn_scene::{Light, MeshRenderer, Name, Transform};

    fn transform(x: f32, yaw_degrees: f32, scale: f32) -> Transform {
        Transform {
            translation: Vec3::new(x, x * 2.0, x * 3.0),
            rotation: Quat::from_euler(EulerRot::YXZ, yaw_degrees.to_radians(), 0.2, -0.1),
            scale: Vec3::splat(scale),
        }
    }

    fn world_with(entity: Entity, world: &mut World, transform: Transform) {
        world.insert(entity, transform).unwrap();
        world.propagate();
    }

    fn registry(pairs: &[(u64, Entity)]) -> StableRegistry {
        let mut registry = StableRegistry::new();
        for (id, entity) in pairs {
            registry.register(*entity, StableEntityId(*id));
        }
        registry
    }

    #[test]
    fn push_undo_redo_restores_the_exact_transform() {
        let mut world = World::new();
        let entity = world.spawn();
        let before = transform(1.0, 30.0, 2.0);
        let after = transform(4.0, 75.0, 0.5);
        world_with(entity, &mut world, before);
        let mut entities = registry(&[(7, entity)]);

        let mut history = History::new();
        assert!(!history.can_undo() && !history.can_redo());
        assert!(
            history.push(Command::set_transform(StableEntityId(7), before, after).expect("cambia"))
        );
        // La edición original se aplicó en su momento sobre el mundo.
        set_local_transform(&mut world, entity, after).unwrap();

        let Applied::Transform(applied) = history
            .undo(&mut world, &mut entities)
            .unwrap()
            .expect("deshace")
        else {
            panic!("un SetTransform deshecho es Applied::Transform")
        };
        assert_eq!(applied.entity, entity);
        assert_eq!(applied.from, after);
        assert_eq!(applied.to, before);
        assert_eq!(
            world.transform_of(entity),
            Some(before),
            "deshacer vuelve exactamente a la foto anterior"
        );

        let Applied::Transform(applied) = history
            .redo(&mut world, &mut entities)
            .unwrap()
            .expect("rehace")
        else {
            panic!("un SetTransform rehecho es Applied::Transform")
        };
        assert_eq!(applied.from, before);
        assert_eq!(world.transform_of(entity), Some(after));
        assert!(history.can_undo() && !history.can_redo());
    }

    /// 5i: reemparentar es un comando; deshacer devuelve padre, índice
    /// y Transform exactos, y rehacer lo vuelve a mover.
    #[test]
    fn reparent_undo_restores_parent_index_and_transform() {
        let mut world = World::new();
        let parent_a = world.spawn();
        let parent_b = world.spawn();
        let child = world.spawn();
        for (entity, x) in [(parent_a, 5.0), (parent_b, -5.0), (child, 6.0)] {
            world_with(
                entity,
                &mut world,
                Transform {
                    translation: Vec3::new(x, 0.0, 0.0),
                    ..Default::default()
                },
            );
        }
        world.set_parent(child, parent_a).unwrap();
        world.propagate();
        let mut entities = registry(&[(1, parent_a), (2, parent_b), (3, child)]);

        let before_transform = world.transform_of(child).unwrap();
        let after_transform = world
            .local_transform_for_new_parent(child, Some(parent_b))
            .unwrap();
        let command = Command::reparent(
            StableEntityId(3),
            Some(StableEntityId(1)),
            Some(StableEntityId(2)),
            0,
            0,
            before_transform,
            after_transform,
            None,
            None,
        )
        .expect("cambia de padre");
        let mut history = History::new();
        history
            .execute(&mut world, &mut entities, command)
            .unwrap()
            .expect("aplica");
        assert_eq!(world.parent_of(child), Some(parent_b));
        assert_eq!(world.children(parent_b), vec![child]);

        history
            .undo(&mut world, &mut entities)
            .unwrap()
            .expect("deshace");
        assert_eq!(world.parent_of(child), Some(parent_a));
        assert_eq!(world.children(parent_a), vec![child]);
        assert_eq!(world.transform_of(child), Some(before_transform));

        history
            .redo(&mut world, &mut entities)
            .unwrap()
            .expect("rehace");
        assert_eq!(world.parent_of(child), Some(parent_b));
        assert_eq!(world.transform_of(child), Some(after_transform));

        // Un comando que no cambia ni padre ni índice no se registra.
        assert!(
            Command::reparent(
                StableEntityId(3),
                Some(StableEntityId(2)),
                Some(StableEntityId(2)),
                1,
                1,
                before_transform,
                after_transform,
                None,
                None,
            )
            .is_none()
        );
    }

    /// 4e etapa 2: las propiedades de la luz se deshacen/rehacen con
    /// su foto exacta (color, intensidad y marca de sombra) y un
    /// comando nulo no se registra.
    #[test]
    fn light_properties_undo_and_redo_restores_the_exact_snapshot() {
        use crate::inspector::{LightProperties, light_properties_of, set_light_properties};

        let mut world = World::new();
        let entity = world.spawn();
        world
            .insert(
                entity,
                Light {
                    color: [1.0, 1.0, 1.0],
                    intensity: 0.85,
                    casts_shadow: true,
                    ..Light::default()
                },
            )
            .unwrap();
        let before = LightProperties {
            color: [1.0, 1.0, 1.0],
            intensity: 0.85,
            casts_shadow: true,
            ..light_properties_of(&world, entity).expect("luz")
        };
        let after = LightProperties {
            color: [1.0, 0.85, 0.7],
            intensity: 0.5,
            casts_shadow: false,
            ..before
        };
        let mut entities = registry(&[(9, entity)]);

        assert_eq!(
            Command::set_light_properties(StableEntityId(9), before, before),
            None,
            "sin cambio no hay comando"
        );
        let mut history = History::new();
        assert!(history.push(
            Command::set_light_properties(StableEntityId(9), before, after).expect("cambia")
        ));
        set_light_properties(&mut world, entity, after).unwrap();

        let applied = history
            .undo(&mut world, &mut entities)
            .unwrap()
            .expect("deshace");
        assert_eq!(
            applied,
            Applied::LightProperties {
                entity,
                from: after,
                to: before,
            }
        );
        assert_eq!(light_properties_of(&world, entity), Some(before));
        history.redo(&mut world, &mut entities).unwrap();
        assert_eq!(light_properties_of(&world, entity), Some(after));
    }

    #[test]
    fn pushing_after_undo_discards_redo_but_a_noop_does_not() {
        let mut world = World::new();
        let entity = world.spawn();
        let t0 = transform(0.0, 0.0, 1.0);
        let t1 = transform(1.0, 10.0, 1.0);
        let t2 = transform(2.0, 20.0, 1.0);
        world_with(entity, &mut world, t1);
        let mut entities = registry(&[(1, entity)]);

        let mut history = History::new();
        assert!(history.push(Command::set_transform(StableEntityId(1), t0, t1).unwrap()));
        history.undo(&mut world, &mut entities).unwrap();
        assert!(history.can_redo());

        // Un comando nulo (soltar donde se empezó) no se registra y
        // tampoco borra lo que había para rehacer.
        assert!(!history.push(Command::SetTransform {
            entity: StableEntityId(1),
            before: t0,
            after: t0,
        }));
        assert!(history.can_redo(), "el nulo no descarta el rehacer");

        // Una acción nueva sí lo descarta.
        set_local_transform(&mut world, entity, t2).unwrap();
        assert!(history.push(Command::set_transform(StableEntityId(1), t0, t2).unwrap()));
        assert!(!history.can_redo(), "la acción nueva descarta el rehacer");
        assert_eq!(history.redo(&mut world, &mut entities).unwrap(), None);
        assert_eq!(world.transform_of(entity), Some(t2));
    }

    #[test]
    fn noop_commands_are_not_recorded() {
        let snapshot = transform(1.0, 45.0, 3.0);
        assert_eq!(
            Command::set_transform(StableEntityId(3), snapshot, snapshot),
            None,
            "antes == después no es un comando"
        );
        let mut history = History::new();
        assert!(!history.push(Command::SetTransform {
            entity: StableEntityId(3),
            before: snapshot,
            after: snapshot,
        }));
        assert_eq!(history.undo_len(), 0);
        assert!(!history.can_undo());
    }

    #[test]
    fn history_limit_drops_the_oldest_commands() {
        let mut world = World::new();
        let entity = world.spawn();
        let mut entities = registry(&[(1, entity)]);
        let at = |step: usize| transform(step as f32, step as f32, 1.0);
        world_with(entity, &mut world, at(0));

        let mut history = History::new();
        for step in 0..(HISTORY_LIMIT + 5) {
            set_local_transform(&mut world, entity, at(step + 1)).unwrap();
            assert!(
                history.push(
                    Command::set_transform(StableEntityId(1), at(step), at(step + 1)).unwrap()
                )
            );
        }
        assert_eq!(
            history.undo_len(),
            HISTORY_LIMIT,
            "el historial se queda en el límite"
        );

        // Los 5 más antiguos cayeron: deshacer hasta el fondo deja el
        // transform anterior al comando conservado más antiguo (el
        // paso 5), no el inicial.
        for _ in 0..HISTORY_LIMIT {
            history.undo(&mut world, &mut entities).unwrap();
        }
        assert!(!history.can_undo());
        assert_eq!(
            world.transform_of(entity),
            Some(at(5)),
            "solo se olvidan los más antiguos, en orden"
        );
    }

    #[test]
    fn undo_and_redo_on_an_empty_history_do_nothing() {
        let mut world = World::new();
        let entity = world.spawn();
        let snapshot = transform(1.0, 10.0, 1.0);
        world_with(entity, &mut world, snapshot);
        let mut entities = registry(&[(1, entity)]);

        let mut history = History::new();
        assert_eq!(history.undo(&mut world, &mut entities).unwrap(), None);
        assert_eq!(history.redo(&mut world, &mut entities).unwrap(), None);
        assert_eq!(
            world.transform_of(entity),
            Some(snapshot),
            "sin nada que deshacer/rehacer el mundo no se toca"
        );
    }

    #[test]
    fn rotation_survives_many_undo_redo_cycles_without_degrading() {
        // Cubo (raíz) y luz: la orientación vuelve **exacta** tras
        // cada ciclo, porque se reaplica la foto del cuaternión y no
        // se reconstruye desde grados (que degradaría por el clamp y
        // la ida/vuelta YXZ de D96).
        let mut world = World::new();
        let cube = world.spawn();
        let light = world.spawn();
        world
            .insert(
                light,
                Light {
                    color: [1.0, 1.0, 1.0],
                    intensity: 0.85,
                    casts_shadow: true,
                    ..Light::default()
                },
            )
            .unwrap();
        let cube_before = Transform {
            translation: Vec3::new(0.0, 0.5, 0.0),
            rotation: Quat::from_euler(EulerRot::YXZ, 0.7, 0.3, -0.4),
            scale: Vec3::ONE,
        };
        let cube_after = Transform {
            rotation: Quat::from_axis_angle(Vec3::X, 1.9) * Quat::from_axis_angle(Vec3::Y, -0.8),
            ..cube_before
        };
        let light_before = Transform {
            translation: Vec3::new(2.2, 1.6, 0.0),
            rotation: Quat::from_axis_angle(Vec3::new(1.0, 2.0, 3.0).normalize(), 1.1)
                * Quat::from_axis_angle(Vec3::Y, 0.4),
            scale: Vec3::new(2.0, 3.0, 4.0),
        };
        let light_after = Transform {
            rotation: Quat::from_axis_angle(Vec3::Z, -2.2) * light_before.rotation,
            ..light_before
        };
        world_with(cube, &mut world, cube_after);
        world_with(light, &mut world, light_after);
        let mut entities = registry(&[(1, cube), (2, light)]);

        let mut history = History::new();
        assert!(
            history
                .push(Command::set_transform(StableEntityId(1), cube_before, cube_after).unwrap())
        );
        assert!(
            history.push(
                Command::set_transform(StableEntityId(2), light_before, light_after).unwrap()
            )
        );

        for cycle in 0..20 {
            // Deshacer en orden inverso al registro: luz, luego cubo.
            history.undo(&mut world, &mut entities).unwrap();
            history.undo(&mut world, &mut entities).unwrap();
            assert_eq!(
                world.transform_of(cube),
                Some(cube_before),
                "ciclo {cycle}: la rotación del cubo vuelve exacta"
            );
            assert_eq!(
                world.transform_of(light),
                Some(light_before),
                "ciclo {cycle}: la rotación de la luz vuelve exacta"
            );
            history.redo(&mut world, &mut entities).unwrap();
            history.redo(&mut world, &mut entities).unwrap();
            assert_eq!(
                world.transform_of(cube),
                Some(cube_after),
                "ciclo {cycle}: rehacer tampoco degrada"
            );
            assert_eq!(world.transform_of(light), Some(light_after));
        }
    }

    #[test]
    fn undo_with_parent_restores_the_exact_local_transform() {
        let mut world = World::new();
        let parent = world.spawn();
        world_with(
            parent,
            &mut world,
            Transform {
                translation: Vec3::new(10.0, 0.0, 0.0),
                rotation: Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
                scale: Vec3::splat(2.0),
            },
        );
        let child = world.spawn();
        let before = transform(1.0, 30.0, 1.0);
        let after = transform(4.0, -50.0, 3.0);
        world_with(child, &mut world, before);
        world.set_parent(child, parent).unwrap();
        world.propagate();
        let global_before = crate::inspector::global_position_of(&world, child).expect("global");
        let mut entities = registry(&[(5, child)]);

        let mut history = History::new();
        assert!(history.push(Command::set_transform(StableEntityId(5), before, after).unwrap()));
        set_local_transform(&mut world, child, after).unwrap();

        history.undo(&mut world, &mut entities).unwrap();
        assert_eq!(
            world.transform_of(child),
            Some(before),
            "la local del hijo vuelve exacta"
        );
        assert_eq!(
            crate::inspector::global_position_of(&world, child),
            Some(global_before),
            "y con ella su posición en el mundo (padre intacto)"
        );
    }

    /// Fija el mecanismo anti-ids-muertos de 5g/D104: un comando
    /// anterior a un borrado se sigue aplicando sobre la entidad
    /// recreada porque resuelve su id estable contra el registro en
    /// el momento de aplicar, no guarda el handle viejo. El ciclo
    /// real lo hacen `CreateEntity`/`DeleteEntities` (tests de arriba
    /// y de la UI); aquí se simula a mano el spawn/despawn y el
    /// remapeo del registro.
    #[test]
    fn command_resolves_through_the_stable_id_after_recreation() {
        let mut world = World::new();
        let original = world.spawn();
        let before = transform(1.0, 20.0, 1.0);
        let after = transform(3.0, 65.0, 2.0);
        world_with(original, &mut world, before);
        let mut entities = registry(&[(7, original)]);

        let mut history = History::new();
        assert!(history.push(Command::set_transform(StableEntityId(7), before, after).unwrap()));
        set_local_transform(&mut world, original, after).unwrap();

        // Borrado simulado: el handle generacional muere (su índice
        // puede reusarse) y un spawn posterior nace con otro handle.
        world.despawn(original);
        let recreated = world.spawn();
        assert_ne!(
            recreated, original,
            "el handle recreado es otro (generación nueva)"
        );
        assert!(!world.contains(original), "el handle viejo está muerto");
        // La recreación restaura la foto al borrar y el registro
        // remapea la misma clave estable al handle nuevo.
        world_with(recreated, &mut world, after);
        entities.register(recreated, StableEntityId(7));

        history.undo(&mut world, &mut entities).unwrap();
        assert_eq!(
            world.transform_of(recreated),
            Some(before),
            "el comando anterior encuentra a la entidad recreada por su id estable"
        );
        history.redo(&mut world, &mut entities).unwrap();
        assert_eq!(world.transform_of(recreated), Some(after));

        // Y si la entidad no está en el registro, el comando no se
        // aplica a ciegas: error claro y el historial no se mueve.
        let mut empty = StableRegistry::new();
        assert!(matches!(
            history.undo(&mut world, &mut empty),
            Err(HistoryError::UnknownEntity(StableEntityId(7)))
        ));
        assert!(history.can_undo(), "el fallo no consume el comando");
    }

    #[allow(clippy::too_many_arguments)] // foto completa campo a campo
    fn snap(
        id: u64,
        name: &str,
        transform: Transform,
        mesh: Option<MeshRenderer>,
        light: Option<Light>,
        parent: Option<u64>,
        children: &[u64],
        siblings: &[u64],
    ) -> EntitySnapshot {
        EntitySnapshot {
            id: StableEntityId(id),
            name: name.to_string(),
            transform: Some(transform),
            ui: None,
            transform2d: None,
            mesh,
            mesh_source: None,
            texture: None,
            texture_mapping: None,
            camera: None,
            light,
            collider: None,
            physics: None,
            scripts: Vec::new(),
            is_folder: false,
            folder_color: String::new(),
            parent: parent.map(StableEntityId),
            children: children.iter().map(|c| StableEntityId(*c)).collect(),
            siblings: siblings.iter().map(|s| StableEntityId(*s)).collect(),
        }
    }

    fn mesh_renderer(index: u32) -> MeshRenderer {
        MeshRenderer {
            mesh: Handle::<MeshTag>::stale(index, 1),
            material: Handle::<MaterialTag>::stale(index, 2),
        }
    }

    /// SetComponents: cambiar la composición de una entidad (quitar
    /// Transform, poner Luz) se deshace y rehace con fotos completas.
    #[test]
    fn set_components_command_undoes_and_redoes() {
        let mut world = World::new();
        let entity = world.spawn();
        let transform = Transform {
            translation: gn_math::Vec3::Y,
            ..Default::default()
        };
        world.insert(entity, transform).unwrap();
        let mut registry = StableRegistry::new();
        let id = StableEntityId(1);
        registry.register(entity, id);
        let mut history = History::new();

        let before = EntityComponents::of(&world, entity);
        let mut after = before.clone();
        after.transform = None;
        after.light = Some(Light::default());
        let command = Command::set_components(id, before, after).expect("la composición cambia");
        let applied = history
            .execute(&mut world, &mut registry, command)
            .unwrap()
            .expect("se aplica");
        assert_eq!(applied, Applied::ComponentsChanged { entity });
        assert_eq!(world.transform_of(entity), None);
        assert!(world.light_of(entity).is_some());

        history.undo(&mut world, &mut registry).unwrap();
        assert_eq!(world.transform_of(entity), Some(transform));
        assert!(world.light_of(entity).is_none());

        history.redo(&mut world, &mut registry).unwrap();
        assert_eq!(world.transform_of(entity), None);
        assert!(world.light_of(entity).is_some());
    }

    /// 5h: ejecutar una creación, deshacerla y rehacerla recrea la
    /// entidad con la misma clave estable y la foto exacta.
    #[test]
    fn create_execute_undo_redo_roundtrips_the_snapshot() {
        let mut world = World::new();
        let mut registry = StableRegistry::new();
        let mut history = History::new();
        let snapshot = snap(
            5,
            "Cubo",
            transform(1.0, 30.0, 2.0),
            Some(mesh_renderer(3)),
            None,
            None,
            &[],
            &[],
        );
        // El descriptor semántico de la malla viaja con la foto (para
        // que guardar la escena tras deshacer no lo pierda).
        let snapshot = EntitySnapshot {
            mesh_source: Some(MeshSource::Cube),
            ..snapshot
        };
        let applied = history
            .execute(
                &mut world,
                &mut registry,
                Command::create_entity(snapshot.clone()),
            )
            .unwrap()
            .expect("crea");
        let Applied::Created { entity } = applied else {
            panic!("crear devuelve Applied::Created")
        };
        assert_eq!(world.transform_of(entity), snapshot.transform);
        assert_eq!(world.name_of(entity).as_deref(), Some("Cubo"));
        assert_eq!(world.mesh_renderer_of(entity), snapshot.mesh);
        assert_eq!(world.mesh_source_of(entity), snapshot.mesh_source);
        assert_eq!(registry.resolve(StableEntityId(5)), Some(entity));

        history.undo(&mut world, &mut registry).unwrap();
        assert!(world.entities().is_empty(), "deshacer la creación la borra");
        assert_eq!(registry.resolve(StableEntityId(5)), None);

        history.redo(&mut world, &mut registry).unwrap();
        let recreated = registry.resolve(StableEntityId(5)).expect("recreada");
        assert_eq!(world.transform_of(recreated), snapshot.transform);
        assert_eq!(world.mesh_renderer_of(recreated), snapshot.mesh);
        assert_eq!(world.mesh_source_of(recreated), snapshot.mesh_source);
    }

    /// 5h: la secuencia mover → eliminar → deshacer eliminación →
    /// deshacer movimiento funciona entera: al volver el árbol, el
    /// comando de movimiento anterior encuentra a la hija recreada
    /// por su clave estable y restaura su transform exacto.
    #[test]
    fn delete_subtree_then_undo_delete_then_undo_move_restores_everything() {
        let mut world = World::new();
        let parent = world.spawn();
        let child = world.spawn();
        let grandchild = world.spawn();
        let t_parent = transform(1.0, 10.0, 1.0);
        let t_child = transform(2.0, 20.0, 1.0);
        let t_child_moved = transform(7.0, -40.0, 3.0);
        let t_grandchild = transform(3.0, 30.0, 1.0);
        let light = Light {
            color: [1.0, 0.85, 0.7],
            intensity: 0.7,
            casts_shadow: true,
            ..Light::default()
        };
        world_with(parent, &mut world, t_parent);
        world_with(child, &mut world, t_child_moved);
        world_with(grandchild, &mut world, t_grandchild);
        world.insert(parent, Name("Padre".into())).unwrap();
        world.insert(child, Name("Hija".into())).unwrap();
        world.insert(grandchild, Name("Nieta".into())).unwrap();
        world.insert(parent, mesh_renderer(1)).unwrap();
        world.insert(child, light).unwrap();
        world.insert(grandchild, mesh_renderer(2)).unwrap();
        world.set_parent(child, parent).unwrap();
        world.set_parent(grandchild, child).unwrap();
        world.propagate();
        let mut registry = registry(&[(1, parent), (2, child), (3, grandchild)]);

        // El movimiento se registró antes del borrado (la foto del
        // borrado ya lleva el transform movido).
        let mut history = History::new();
        assert!(
            history
                .push(Command::set_transform(StableEntityId(2), t_child, t_child_moved).unwrap())
        );
        let snapshots = vec![
            snap(
                1,
                "Padre",
                t_parent,
                Some(mesh_renderer(1)),
                None,
                None,
                &[2],
                &[],
            ),
            snap(
                2,
                "Hija",
                t_child_moved,
                None,
                Some(light),
                Some(1),
                &[3],
                &[2],
            ),
            snap(
                3,
                "Nieta",
                t_grandchild,
                Some(mesh_renderer(2)),
                None,
                Some(2),
                &[],
                &[3],
            ),
        ];
        history
            .execute(
                &mut world,
                &mut registry,
                Command::delete_entities(snapshots).expect("borra el árbol"),
            )
            .unwrap();
        assert!(world.entities().is_empty(), "borrar quita el árbol entero");
        assert!(registry.is_empty(), "y retira sus claves");

        history.undo(&mut world, &mut registry).unwrap();
        let p2 = registry.resolve(StableEntityId(1)).expect("padre recreado");
        let c2 = registry.resolve(StableEntityId(2)).expect("hija recreada");
        let g2 = registry.resolve(StableEntityId(3)).expect("nieta recreada");
        assert_eq!(world.transform_of(p2), Some(t_parent));
        assert_eq!(
            world.transform_of(c2),
            Some(t_child_moved),
            "vuelve con el movimiento puesto"
        );
        assert_eq!(world.transform_of(g2), Some(t_grandchild));
        assert_eq!(world.name_of(c2).as_deref(), Some("Hija"));
        assert_eq!(world.mesh_renderer_of(p2), Some(mesh_renderer(1)));
        assert_eq!(world.mesh_renderer_of(g2), Some(mesh_renderer(2)));
        assert_eq!(world.light_of(c2), Some(light));
        assert_eq!(world.parent_of(c2), Some(p2), "mismo padre");
        assert_eq!(world.parent_of(g2), Some(c2));
        assert_eq!(world.children(p2), vec![c2], "mismo orden entre hermanos");

        history.undo(&mut world, &mut registry).unwrap();
        assert_eq!(
            world.transform_of(c2),
            Some(t_child),
            "deshacer el movimiento anterior funciona sobre la recreada"
        );

        history.redo(&mut world, &mut registry).unwrap();
        assert_eq!(world.transform_of(c2), Some(t_child_moved));
        history.redo(&mut world, &mut registry).unwrap();
        assert!(
            world.entities().is_empty(),
            "rehacer el borrado lo elimina otra vez"
        );
        assert!(registry.is_empty());
    }

    #[test]
    fn history_shortcuts_map_ctrl_z_ctrl_shift_z_and_ctrl_y() {
        use eframe::egui::{Key, Modifiers};
        let mods = |ctrl: bool, shift: bool, alt: bool| Modifiers {
            alt,
            ctrl,
            shift,
            mac_cmd: false,
            command: false,
        };
        assert_eq!(
            shortcut_for(Key::Z, mods(true, false, false), false),
            Some(HistoryShortcut::Undo)
        );
        assert_eq!(
            shortcut_for(Key::Z, mods(true, true, false), false),
            Some(HistoryShortcut::Redo),
            "Ctrl+Shift+Z rehace"
        );
        assert_eq!(
            shortcut_for(Key::Y, mods(true, false, false), false),
            Some(HistoryShortcut::Redo),
            "Ctrl+Y rehace"
        );
        assert_eq!(shortcut_for(Key::Z, mods(false, false, false), false), None);
        assert_eq!(
            shortcut_for(Key::Z, mods(true, false, true), false),
            None,
            "Ctrl+Alt+Z no es del editor"
        );
        assert_eq!(
            shortcut_for(Key::Z, mods(true, false, false), true),
            None,
            "una repetición no deshace en cadena"
        );
        assert_eq!(shortcut_for(Key::X, mods(true, false, false), false), None);
    }
}
