//! Edición de la posición desde el Inspector (etapa 3, D95): operaciones
//! puras sobre el `World`, sin ventana. La edición es «poner la posición
//! de esta entidad a este valor en este eje» sobre el `Transform` **local**
//! (la global se deriva con `propagate()`, como ya hace `gn-scene`); al
//! ser una operación única y sin estado, mañana se podrá envolver tal
//! cual en un comando de undo/redo.

use std::fmt;

use gn_scene::{Entity, SceneError, World};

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
                write!(
                    f,
                    "valor de posición no válido ({value}): escribe un número finito"
                )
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
    let mut transform = world.transform_of(entity).ok_or(EditError::StaleEntity)?;
    let old = transform.translation;
    match axis {
        0 => transform.translation.x = value,
        1 => transform.translation.y = value,
        _ => transform.translation.z = value,
    }
    if transform.translation == old {
        return Ok(false);
    }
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
