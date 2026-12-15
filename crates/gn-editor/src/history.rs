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

use gn_scene::{Entity, Transform, World};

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

/// Un comando deshacible. Hay cambios de `Transform` local (gizmo e
/// Inspector, 5g) y de propiedades de luz (color, intensidad y marca
/// de sombra, 4e etapa 2), ambos con foto antes/después; las
/// variantes estructurales de 5h/5i (`CreateEntity`,
/// `DeleteEntities`, `ReparentEntity`) se añadirán aquí con
/// instantáneas de componentes e ids estables, sin cambiar el
/// historial (D104).
#[derive(Debug, Clone, Copy, PartialEq)]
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

    /// Entidad afectada, por su id estable.
    pub fn entity(&self) -> StableEntityId {
        match self {
            Command::SetTransform { entity, .. } | Command::SetLightProperties { entity, .. } => {
                *entity
            }
        }
    }

    /// `true` si el comando no cambia nada y no debe registrarse.
    pub fn is_noop(&self) -> bool {
        match self {
            Command::SetTransform { before, after, .. } => before == after,
            Command::SetLightProperties { before, after, .. } => before == after,
        }
    }
}

/// Resultado de reaplicar un comando: qué entidad se tocó y qué foto
/// se reaplicó. Lo consume el editor para refrescar lo dibujado con
/// la misma regla de textura que una edición normal (mover una luz
/// no re-renderiza, rotarla sí, 5e; cualquier propiedad de luz sí
/// cambia la imagen).
#[derive(Debug, Clone, Copy, PartialEq)]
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
        entities: &HashMap<StableEntityId, Entity>,
    ) -> Result<Option<Applied>, HistoryError> {
        let Some(command) = self.undo_stack.back().copied() else {
            return Ok(None);
        };
        let applied = apply_command(world, entities, &command, true)?;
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
        entities: &HashMap<StableEntityId, Entity>,
    ) -> Result<Option<Applied>, HistoryError> {
        let Some(command) = self.redo_stack.pop() else {
            return Ok(None);
        };
        // Se reaplica antes de mover el comando a la pila de
        // deshacer: si falla, vuelve a la de rehacer tal cual.
        match apply_command(world, entities, &command, false) {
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
}

/// Reaplica la foto de `command` (`before` al deshacer, `after` al
/// rehacer) resolviendo su id estable en `entities` en este momento.
fn apply_command(
    world: &mut World,
    entities: &HashMap<StableEntityId, Entity>,
    command: &Command,
    use_before: bool,
) -> Result<Applied, HistoryError> {
    let id = command.entity();
    let entity = entities
        .get(&id)
        .copied()
        .ok_or(HistoryError::UnknownEntity(id))?;
    match command {
        Command::SetTransform { before, after, .. } => {
            let from = world
                .transform_of(entity)
                .ok_or(HistoryError::StaleEntity(id))?;
            let to = if use_before { *before } else { *after };
            set_local_transform(world, entity, to).map_err(HistoryError::Edit)?;
            Ok(Applied::Transform(AppliedTransform { entity, from, to }))
        }
        Command::SetLightProperties { before, after, .. } => {
            let from = light_properties_of(world, entity).ok_or(HistoryError::StaleEntity(id))?;
            let to = if use_before { *before } else { *after };
            set_light_properties(world, entity, to).map_err(HistoryError::Edit)?;
            Ok(Applied::LightProperties { entity, from, to })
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
    use gn_math::{EulerRot, Quat, Vec3};
    use gn_scene::{DirectionalLight, Transform};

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

    fn registry(pairs: &[(u64, Entity)]) -> HashMap<StableEntityId, Entity> {
        pairs
            .iter()
            .map(|(id, entity)| (StableEntityId(*id), *entity))
            .collect()
    }

    #[test]
    fn push_undo_redo_restores_the_exact_transform() {
        let mut world = World::new();
        let entity = world.spawn();
        let before = transform(1.0, 30.0, 2.0);
        let after = transform(4.0, 75.0, 0.5);
        world_with(entity, &mut world, before);
        let entities = registry(&[(7, entity)]);

        let mut history = History::new();
        assert!(!history.can_undo() && !history.can_redo());
        assert!(
            history.push(Command::set_transform(StableEntityId(7), before, after).expect("cambia"))
        );
        // La edición original se aplicó en su momento sobre el mundo.
        set_local_transform(&mut world, entity, after).unwrap();

        let Applied::Transform(applied) = history
            .undo(&mut world, &entities)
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
            .redo(&mut world, &entities)
            .unwrap()
            .expect("rehace")
        else {
            panic!("un SetTransform rehecho es Applied::Transform")
        };
        assert_eq!(applied.from, before);
        assert_eq!(world.transform_of(entity), Some(after));
        assert!(history.can_undo() && !history.can_redo());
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
                DirectionalLight {
                    color: [1.0, 1.0, 1.0],
                    intensity: 0.85,
                    casts_shadow: true,
                },
            )
            .unwrap();
        let before = LightProperties {
            color: [1.0, 1.0, 1.0],
            intensity: 0.85,
            casts_shadow: true,
        };
        let after = LightProperties {
            color: [1.0, 0.85, 0.7],
            intensity: 0.5,
            casts_shadow: false,
        };
        let entities = registry(&[(9, entity)]);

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
            .undo(&mut world, &entities)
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
        history.redo(&mut world, &entities).unwrap();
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
        let entities = registry(&[(1, entity)]);

        let mut history = History::new();
        assert!(history.push(Command::set_transform(StableEntityId(1), t0, t1).unwrap()));
        history.undo(&mut world, &entities).unwrap();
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
        assert_eq!(history.redo(&mut world, &entities).unwrap(), None);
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
        let entities = registry(&[(1, entity)]);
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
            history.undo(&mut world, &entities).unwrap();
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
        let entities = registry(&[(1, entity)]);

        let mut history = History::new();
        assert_eq!(history.undo(&mut world, &entities).unwrap(), None);
        assert_eq!(history.redo(&mut world, &entities).unwrap(), None);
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
                DirectionalLight {
                    color: [1.0, 1.0, 1.0],
                    intensity: 0.85,
                    casts_shadow: true,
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
        let entities = registry(&[(1, cube), (2, light)]);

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
            history.undo(&mut world, &entities).unwrap();
            history.undo(&mut world, &entities).unwrap();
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
            history.redo(&mut world, &entities).unwrap();
            history.redo(&mut world, &entities).unwrap();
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
        let entities = registry(&[(5, child)]);

        let mut history = History::new();
        assert!(history.push(Command::set_transform(StableEntityId(5), before, after).unwrap()));
        set_local_transform(&mut world, child, after).unwrap();

        history.undo(&mut world, &entities).unwrap();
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
    /// el momento de aplicar, no guarda el handle viejo. En 5h el
    /// ciclo real lo harán `CreateEntity`/`DeleteEntities`; aquí se
    /// simula a mano el spawn/despawn y el remapeo del registro.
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
        entities.insert(StableEntityId(7), recreated);

        history.undo(&mut world, &entities).unwrap();
        assert_eq!(
            world.transform_of(recreated),
            Some(before),
            "el comando anterior encuentra a la entidad recreada por su id estable"
        );
        history.redo(&mut world, &entities).unwrap();
        assert_eq!(world.transform_of(recreated), Some(after));

        // Y si la entidad no está en el registro, el comando no se
        // aplica a ciegas: error claro y el historial no se mueve.
        let empty = HashMap::new();
        assert!(matches!(
            history.undo(&mut world, &empty),
            Err(HistoryError::UnknownEntity(StableEntityId(7)))
        ));
        assert!(history.can_undo(), "el fallo no consume el comando");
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
