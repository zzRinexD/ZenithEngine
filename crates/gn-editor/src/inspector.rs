//! Edición de la posición desde el Inspector (etapa 3, D95): operaciones
//! puras sobre el `World`, sin ventana. La edición es «poner la posición
//! de esta entidad a este valor en este eje» sobre el `Transform` **local**
//! (la global se deriva con `propagate()`, como ya hace `gn-scene`); al
//! ser una operación única y sin estado, mañana se podrá envolver tal
//! cual en un comando de undo/redo.

use std::fmt;

use gn_math::{EulerRot, Mat4, Quat, Vec3};
use gn_scene::{Entity, SceneError, Transform, World};

/// Error al intentar editar la posición de una entidad.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EditError {
    /// Valor no válido (NaN o infinito): se conserva el anterior.
    InvalidValue(f32),
    /// Eje fuera de rango (válidos: 0, 1, 2).
    InvalidAxis(usize),
    /// La entidad ya no existe en el mundo.
    StaleEntity,
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EditError::InvalidValue(value) => {
                write!(f, "valor no válido ({value}): escribe un número válido")
            }
            EditError::InvalidAxis(axis) => {
                write!(f, "eje inválido ({axis}): debe ser 0, 1 o 2")
            }
            EditError::StaleEntity => {
                write!(
                    f,
                    "la entidad ya no existe en el mundo: vuelve a seleccionarla"
                )
            }
        }
    }
}

impl std::error::Error for EditError {}

/// Parsea un valor tecleado como posición: solo números finitos valen
/// (texto, NaN e inf/infinito devuelven `None` y no cambian nada).
pub fn parse_position_value(text: &str) -> Option<f32> {
    text.trim()
        .parse::<f32>()
        .ok()
        .filter(|value| value.is_finite())
}

/// Posición local `(x, y, z)` de la entidad, si existe.
pub fn position_of(world: &World, entity: Entity) -> Option<[f32; 3]> {
    let transform = world.transform_of(entity)?;
    Some(transform.translation.to_array())
}

/// Pone el componente `axis` (0=X, 1=Y, 2=Z) de la posición local de
/// `entity` a `value` y propaga las globales. Devuelve `true` si la
/// posición cambió de verdad. Valores no finitos, ejes fuera de rango o
/// entidades inexistentes devuelven error y no tocan el mundo.
pub fn set_position(
    world: &mut World,
    entity: Entity,
    axis: usize,
    value: f32,
) -> Result<bool, EditError> {
    if !value.is_finite() {
        return Err(EditError::InvalidValue(value));
    }
    if axis > 2 {
        return Err(EditError::InvalidAxis(axis));
    }
    modify_transform(world, entity, |transform| match axis {
        0 => transform.translation.x = value,
        1 => transform.translation.y = value,
        _ => transform.translation.z = value,
    })
}

/// Posición global (en el mundo) de la entidad, si existe: la traslación
/// de su matriz global derivada. Es donde se ancla el gizmo (5c, D97).
pub fn global_position_of(world: &World, entity: Entity) -> Option<Vec3> {
    let global = world.global_transform_of(entity)?;
    Some(global.transform_point3(Vec3::ZERO))
}

/// Pone la posición **global** de `entity` a `target` reescribiendo su
/// traslación local: `local = inversa(global del padre) · target` (con
/// padre identidad si es una raíz). Es la operación del arrastre del
/// gizmo de mover (5c, D97): el arrastre pide un objetivo global absoluto
/// calculado desde la foto inicial del arrastre, así que cada frame de
/// arrastre reaplica el mismo objetivo sin acumular errores. Propaga.
/// Componentes no finitas devuelven error y no tocan el mundo.
pub fn set_global_position(
    world: &mut World,
    entity: Entity,
    target: Vec3,
) -> Result<bool, EditError> {
    for component in [target.x, target.y, target.z] {
        if !component.is_finite() {
            return Err(EditError::InvalidValue(component));
        }
    }
    let parent_global = match world.parent_of(entity) {
        Some(parent) => world
            .global_transform_of(parent)
            .ok_or(EditError::StaleEntity)?,
        None => Mat4::IDENTITY,
    };
    let local = parent_global.inverse().transform_point3(target);
    if !local.is_finite() {
        return Err(EditError::InvalidValue(target.x));
    }
    modify_transform(world, entity, |transform| {
        transform.translation = local;
    })
}

/// Rotación actual en grados por eje `[X, Y, Z]` (orden YXZ: X = pitch,
/// Y = yaw, Z = roll), normalizada por `Quat::to_euler` (pitch en
/// [-90, 90], yaw/roll en [-180, 180]).
pub fn rotation_degrees_of(world: &World, entity: Entity) -> Option<[f32; 3]> {
    let transform = world.transform_of(entity)?;
    Some(quat_to_degrees(transform.rotation))
}

/// Pone el eje `axis` (0=X/pitch, 1=Y/yaw, 2=Z/roll) de la rotación a
/// `degrees` grados. La conversión parte de los ángulos actuales derivados
/// del cuaternión y solo sustituye ese eje, así que editar un eje no mueve
/// los valores mostrados de los otros (salvo normalización al rango de
/// arriba). El pitch se limita a [-90, 90]: pedir más allá se clampea para
/// no entrar en la zona de bloqueo de cardán con saltos de representación.
/// Valores no finitos, ejes fuera de rango o entidades inexistentes
/// devuelven error y no tocan el mundo.
pub fn set_rotation_degrees(
    world: &mut World,
    entity: Entity,
    axis: usize,
    degrees: f32,
) -> Result<bool, EditError> {
    if !degrees.is_finite() {
        return Err(EditError::InvalidValue(degrees));
    }
    if axis > 2 {
        return Err(EditError::InvalidAxis(axis));
    }
    let mut transform = world.transform_of(entity).ok_or(EditError::StaleEntity)?;
    let mut angles = quat_to_degrees(transform.rotation);
    angles[axis] = if axis == 0 {
        degrees.clamp(-90.0, 90.0)
    } else {
        degrees
    };
    transform.rotation = degrees_to_quat(angles);
    commit_transform(world, entity, transform)
}

/// Escala actual `(x, y, z)` de la entidad, si existe.
pub fn scale_of(world: &World, entity: Entity) -> Option<[f32; 3]> {
    let transform = world.transform_of(entity)?;
    Some(transform.scale.to_array())
}

/// Pone el componente `axis` de la escala local de `entity` a `value`.
/// Solo se aceptan valores **finitos y > 0**: el 0 haría singular la
/// matriz normal (inversa traspuesta indefinida) y los negativos
/// invertirían el frente de caras sin que el renderer lo compense (el
/// culling lo mostraría del revés). El resto de valores no finitos
/// también se rechaza siempre, conservando el anterior.
pub fn set_scale(
    world: &mut World,
    entity: Entity,
    axis: usize,
    value: f32,
) -> Result<bool, EditError> {
    if !value.is_finite() || value <= 0.0 {
        return Err(EditError::InvalidValue(value));
    }
    if axis > 2 {
        return Err(EditError::InvalidAxis(axis));
    }
    modify_transform(world, entity, |transform| match axis {
        0 => transform.scale.x = value,
        1 => transform.scale.y = value,
        _ => transform.scale.z = value,
    })
}

/// Restablece el `Transform` local: posición (0,0,0), rotación identidad
/// y escala (1,1,1). Devuelve `true` si algo cambió.
pub fn reset_transform(world: &mut World, entity: Entity) -> Result<bool, EditError> {
    modify_transform(world, entity, |transform| {
        *transform = Transform::default();
    })
}

fn quat_to_degrees(rotation: Quat) -> [f32; 3] {
    let (yaw, pitch, roll) = rotation.to_euler(EulerRot::YXZ);
    [pitch.to_degrees(), yaw.to_degrees(), roll.to_degrees()]
}

fn degrees_to_quat(angles: [f32; 3]) -> Quat {
    Quat::from_euler(
        EulerRot::YXZ,
        angles[1].to_radians(),
        angles[0].to_radians(),
        angles[2].to_radians(),
    )
}

/// Aplica `edit` al `Transform` local y propaga; `Ok(false)` si la
/// edición no cambió nada (no se escribe ni se propaga).
fn modify_transform(
    world: &mut World,
    entity: Entity,
    edit: impl FnOnce(&mut Transform),
) -> Result<bool, EditError> {
    let mut transform = world.transform_of(entity).ok_or(EditError::StaleEntity)?;
    let before = transform;
    edit(&mut transform);
    if transform.translation == before.translation
        && transform.rotation == before.rotation
        && transform.scale == before.scale
    {
        return Ok(false);
    }
    commit_transform(world, entity, transform)
}

fn commit_transform(
    world: &mut World,
    entity: Entity,
    transform: Transform,
) -> Result<bool, EditError> {
    world.insert(entity, transform).map_err(|err| match err {
        SceneError::MissingEntity | SceneError::StaleEntity => EditError::StaleEntity,
        SceneError::Cycle => EditError::StaleEntity,
    })?;
    world.propagate();
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gn_math::{Quat, Vec3};
    use gn_scene::Transform;

    fn world_with_entity() -> (World, Entity) {
        let mut world = World::new();
        let entity = world.spawn();
        world
            .insert(
                entity,
                Transform {
                    translation: Vec3::new(1.0, 2.0, 3.0),
                    rotation: Quat::from_rotation_y(0.5),
                    scale: Vec3::new(2.0, 2.0, 2.0),
                },
            )
            .unwrap();
        world.propagate();
        (world, entity)
    }

    #[test]
    fn set_position_updates_local_and_global() {
        let (mut world, entity) = world_with_entity();
        assert!(set_position(&mut world, entity, 0, 9.5).unwrap());
        assert_eq!(position_of(&world, entity), Some([9.5, 2.0, 3.0]));
        let global = world.global_transform_of(entity).expect("global");
        assert_eq!(
            global.transform_point3(Vec3::ZERO),
            Vec3::new(9.5, 2.0, 3.0)
        );
    }

    #[test]
    fn set_position_preserves_rotation_and_scale() {
        let (mut world, entity) = world_with_entity();
        let before = world.transform_of(entity).unwrap();
        assert!(set_position(&mut world, entity, 1, -1.0).unwrap());
        let after = world.transform_of(entity).unwrap();
        assert_eq!(after.rotation, before.rotation);
        assert_eq!(after.scale, before.scale);
        assert_eq!(after.translation.y, -1.0);
    }

    #[test]
    fn set_position_same_value_reports_no_change() {
        let (mut world, entity) = world_with_entity();
        assert!(!set_position(&mut world, entity, 2, 3.0).unwrap());
    }

    #[test]
    fn set_position_rejects_invalid_values_axes_and_stale_entities() {
        let (mut world, entity) = world_with_entity();
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let err = set_position(&mut world, entity, 0, bad).unwrap_err();
            assert!(
                matches!(err, EditError::InvalidValue(value) if value.is_nan() || value.is_infinite()),
                "valor {bad} debe rechazarse: {err}"
            );
        }
        assert_eq!(
            set_position(&mut world, entity, 3, 1.0).unwrap_err(),
            EditError::InvalidAxis(3)
        );
        assert_eq!(position_of(&world, entity), Some([1.0, 2.0, 3.0]));

        world.despawn(entity);
        assert_eq!(
            set_position(&mut world, entity, 0, 1.0).unwrap_err(),
            EditError::StaleEntity
        );
        assert_eq!(position_of(&world, entity), None);
    }

    fn close(actual: [f32; 3], expected: [f32; 3]) -> bool {
        actual
            .iter()
            .zip(expected.iter())
            .all(|(a, e)| (a - e).abs() < 1e-3)
    }

    #[test]
    fn rotation_degrees_roundtrip_and_axis_edit_is_isolated() {
        let (mut world, entity) = world_with_entity();
        // Partir de una rotación conocida (pitch 10, yaw 20, roll 30).
        world
            .insert(
                entity,
                Transform {
                    rotation: degrees_to_quat([10.0, 20.0, 30.0]),
                    ..world.transform_of(entity).unwrap()
                },
            )
            .unwrap();
        world.propagate();
        let shown = rotation_degrees_of(&world, entity).unwrap();
        assert!(close(shown, [10.0, 20.0, 30.0]), "ida y vuelta: {shown:?}");

        // Editar solo el yaw (eje 1) no mueve los otros ejes mostrados.
        assert!(set_rotation_degrees(&mut world, entity, 1, 80.0).unwrap());
        let shown = rotation_degrees_of(&world, entity).unwrap();
        assert!(close(shown, [10.0, 80.0, 30.0]), "tras yaw=80: {shown:?}");

        // Y no toca posición ni escala.
        let transform = world.transform_of(entity).unwrap();
        assert_eq!(transform.translation, Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(transform.scale, Vec3::new(2.0, 2.0, 2.0));
    }

    #[test]
    fn rotation_pitch_is_clamped_and_invalid_values_rejected() {
        let (mut world, entity) = world_with_entity();
        assert!(set_rotation_degrees(&mut world, entity, 0, 120.0).unwrap());
        let shown = rotation_degrees_of(&world, entity).unwrap();
        assert!(
            (shown[0] - 90.0).abs() < 1e-3,
            "el pitch se clampea a 90: {shown:?}"
        );

        for bad in [f32::NAN, f32::INFINITY] {
            assert!(matches!(
                set_rotation_degrees(&mut world, entity, 1, bad).unwrap_err(),
                EditError::InvalidValue(_)
            ));
        }
        assert_eq!(
            set_rotation_degrees(&mut world, entity, 3, 10.0).unwrap_err(),
            EditError::InvalidAxis(3)
        );

        world.despawn(entity);
        assert_eq!(
            set_rotation_degrees(&mut world, entity, 1, 10.0).unwrap_err(),
            EditError::StaleEntity
        );
    }

    #[test]
    fn rotation_at_gimbal_lock_stays_finite() {
        let (mut world, entity) = world_with_entity();
        assert!(set_rotation_degrees(&mut world, entity, 0, 90.0).unwrap());
        assert!(set_rotation_degrees(&mut world, entity, 1, 45.0).unwrap());
        let shown = rotation_degrees_of(&world, entity).unwrap();
        assert!(
            shown.iter().all(|angle| angle.is_finite()),
            "en bloqueo de cardán los ángulos siguen siendo finitos: {shown:?}"
        );
    }

    #[test]
    fn set_scale_accepts_positive_and_rejects_zero_negative_and_non_finite() {
        let (mut world, entity) = world_with_entity();
        assert!(set_scale(&mut world, entity, 0, 3.5).unwrap());
        assert_eq!(scale_of(&world, entity), Some([3.5, 2.0, 2.0]));

        for bad in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert!(matches!(
                set_scale(&mut world, entity, 0, bad).unwrap_err(),
                EditError::InvalidValue(_)
            ));
        }
        assert_eq!(scale_of(&world, entity), Some([3.5, 2.0, 2.0]));
        assert_eq!(
            set_scale(&mut world, entity, 5, 1.0).unwrap_err(),
            EditError::InvalidAxis(5)
        );

        // Escala no toca posición ni rotación.
        let transform = world.transform_of(entity).unwrap();
        assert_eq!(transform.translation, Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(transform.rotation, Quat::from_rotation_y(0.5));

        world.despawn(entity);
        assert_eq!(
            set_scale(&mut world, entity, 0, 1.0).unwrap_err(),
            EditError::StaleEntity
        );
    }

    #[test]
    fn reset_transform_restores_identity() {
        let (mut world, entity) = world_with_entity();
        assert!(reset_transform(&mut world, entity).unwrap());
        let transform = world.transform_of(entity).unwrap();
        assert_eq!(transform.translation, Vec3::ZERO);
        assert_eq!(transform.rotation, Quat::IDENTITY);
        assert_eq!(transform.scale, Vec3::ONE);
        assert!(!reset_transform(&mut world, entity).unwrap());
    }

    #[test]
    fn set_global_position_on_root_matches_local_position() {
        let (mut world, entity) = world_with_entity();
        assert!(set_global_position(&mut world, entity, Vec3::new(5.0, 6.0, 7.0)).unwrap());
        assert_eq!(position_of(&world, entity), Some([5.0, 6.0, 7.0]));
        assert_eq!(
            global_position_of(&world, entity),
            Some(Vec3::new(5.0, 6.0, 7.0))
        );
    }

    #[test]
    fn set_global_position_on_child_of_rotated_parent_converts_to_local() {
        let mut world = World::new();
        let parent = world.spawn();
        world
            .insert(
                parent,
                Transform {
                    rotation: Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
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

        // La inversa convierte el objetivo global a la local correcta:
        // la global pedida se cumple y la local es Ry(-90°) · objetivo.
        assert!(set_global_position(&mut world, child, Vec3::new(2.0, 0.0, -1.0)).unwrap());
        let global = global_position_of(&world, child).expect("global del hijo");
        assert!(
            close(global.to_array(), [2.0, 0.0, -1.0]),
            "global tras fijar: {global:?}"
        );
        let local = position_of(&world, child).expect("local del hijo");
        assert!(close(local, [1.0, 0.0, 2.0]), "local convertida: {local:?}");

        // Un objetivo no finito se rechaza sin tocar el mundo.
        assert!(matches!(
            set_global_position(&mut world, child, Vec3::new(f32::NAN, 0.0, 0.0)).unwrap_err(),
            EditError::InvalidValue(_)
        ));
        let after = global_position_of(&world, child).expect("global tras rechazo");
        assert!(close(after.to_array(), [2.0, 0.0, -1.0]));
    }

    #[test]
    fn parse_position_value_only_accepts_finite_numbers() {
        assert_eq!(parse_position_value("1.5"), Some(1.5));
        assert_eq!(parse_position_value(" -2 "), Some(-2.0));
        assert_eq!(parse_position_value("0"), Some(0.0));
        for bad in [
            "", "abc", "1,5", "NaN", "nan", "inf", "-inf", "infinito", "1e999",
        ] {
            assert_eq!(
                parse_position_value(bad),
                None,
                "{bad:?} debe ignorarse conservando el valor anterior"
            );
        }
    }
}
