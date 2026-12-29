//! Edición de la posición desde el Inspector (etapa 3, D95): operaciones
//! puras sobre el `World`, sin ventana. La edición es «poner la posición
//! de esta entidad a este valor en este eje» sobre el `Transform` **local**
//! (la global se deriva con `propagate()`, como ya hace `gn-scene`); al
//! ser una operación única y sin estado, mañana se podrá envolver tal
//! cual en un comando de undo/redo.

use std::fmt;

use gn_math::{EulerRot, Mat4, Quat, Vec2, Vec3};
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
    /// El componente no es compatible con la familia espacial de la entidad
    /// (2D/3D, D127).
    Incompatible,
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
            EditError::Incompatible => write!(
                f,
                "no se pueden mezclar componentes 2D (UI) con 3D en la misma entidad"
            ),
        }
    }
}

impl std::error::Error for EditError {}

/// Formato de un valor del Inspector (5f etapa 2, revisión de
/// interfaz): tres decimales significativos a lo sumo, sin ceros
/// finales innecesarios y sin punto decimal en los enteros («1», no
/// «1.0»), pero conservando los decimales reales («1.1»). Nunca «-0»:
/// un valor interno de −0.0, o tan pequeño que al redondear a tres
/// decimales queda en cero, se muestra como «0». Es solo presentación:
/// el valor guardado no cambia.
pub fn format_editor_value(value: f64) -> String {
    let rounded = (value * 1000.0).round() / 1000.0;
    if rounded == 0.0 {
        return "0".to_string();
    }
    let mut text = format!("{rounded:.3}");
    while text.ends_with('0') {
        text.pop();
    }
    if text.ends_with('.') {
        text.pop();
    }
    text
}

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

/// Matriz efectiva del padre que multiplica al Transform local de
/// `entity` en `propagate_3d`: `global(padre) · ParentInverse`, o
/// identidad si no tiene ninguno de los dos (D149). Incluye la
/// `ParentInverse` de la propia entidad, que es la corrección de
/// emparentado del editor; la global de un hijo es
/// `matriz_padre_efectiva · local.matrix()`.
fn effective_parent_matrix(world: &World, entity: Entity) -> Result<Mat4, EditError> {
    let parent_global = match world.parent_of(entity) {
        Some(parent) => world
            .global_transform_of(parent)
            .ok_or(EditError::StaleEntity)?,
        None => Mat4::IDENTITY,
    };
    let parent_inverse = world.parent_inverse_of(entity).unwrap_or(Mat4::IDENTITY);
    Ok(parent_global * parent_inverse)
}

/// Pone la posición **global** de `entity` a `target` reescribiendo su
/// traslación local: `local = inversa(padre efectivo) · target` (con
/// padre efectivo = `global(padre) · ParentInverse`, identidad en
/// raíces sin corrección, D149). Es la operación del arrastre del gizmo
/// de mover (5c, D97): el arrastre pide un objetivo global absoluto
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
    let parent_effective = effective_parent_matrix(world, entity)?;
    let local = parent_effective.inverse().transform_point3(target);
    if !local.is_finite() {
        return Err(EditError::InvalidValue(target.x));
    }
    modify_transform(world, entity, |transform| {
        transform.translation = local;
    })
}

/// Origen mundial del gizmo para una entidad UI diegética: el ancla 3D
/// calculado por `propagate_2d` (posición local + `position_z` rotados por
/// el padre 3D). Es donde se ancla el gizmo 3D nativo de D153.
pub fn diegetic_anchor_of(world: &World, entity: Entity) -> Option<Vec3> {
    world.global_transform2d_of(entity).map(|g| g.anchor)
}

/// Rotación global (cuaternión) de una entidad UI diegética, derivada de
/// su `rotation_3d` local combinada con la rotación global del padre 3D.
/// `None` si no tiene `Transform2D`.
pub fn diegetic_global_rotation_of(world: &World, entity: Entity) -> Option<Quat> {
    let transform = world.transform2d_of(entity)?;
    let local = quat_from_degrees(transform.rotation_3d);
    let parent_rotation = world
        .parent_of(entity)
        .and_then(|parent| world.global_transform_of(parent))
        .map(|global| global.to_scale_rotation_translation().1)
        .unwrap_or(Quat::IDENTITY);
    Some((parent_rotation * local).normalize())
}

/// Pone el ancla **global** de una entidad UI diegética a `target`
/// reescribiendo su `Transform2D` local (`position`, `position_z`):
/// `local = inversa(padre 3D) · target`. Propaga las globales 2D.
pub fn set_diegetic_global_position(
    world: &mut World,
    entity: Entity,
    target: Vec3,
) -> Result<bool, EditError> {
    for component in [target.x, target.y, target.z] {
        if !component.is_finite() {
            return Err(EditError::InvalidValue(component));
        }
    }
    let mut transform = world
        .transform2d_of(entity)
        .ok_or(EditError::StaleEntity)?;
    let parent_global = world
        .parent_of(entity)
        .and_then(|parent| world.global_transform_of(parent));
    let local = match parent_global {
        Some(parent) => parent.inverse().transform_point3(target),
        None => target,
    };
    if !local.is_finite() {
        return Err(EditError::InvalidValue(target.x));
    }
    let before = transform;
    transform.position = Vec2::new(local.x, local.y);
    transform.position_z = local.z;
    if transform == before {
        return Ok(false);
    }
    world
        .insert(entity, transform)
        .map_err(|err| match err {
            SceneError::MissingEntity | SceneError::StaleEntity | SceneError::Cycle => {
                EditError::StaleEntity
            }
            SceneError::Malformed(_) => EditError::StaleEntity,
            SceneError::IncompatibleSpatial => EditError::Incompatible,
        })?;
    Ok(true)
}

/// Pone el tamaño (ancho, alto en metros) de una entidad UI diegética.
pub fn set_diegetic_size(
    world: &mut World,
    entity: Entity,
    size: Vec2,
) -> Result<bool, EditError> {
    if !size.x.is_finite() || !size.y.is_finite() || size.x <= 0.0 || size.y <= 0.0 {
        return Err(EditError::InvalidValue(size.x));
    }
    let mut transform = world
        .transform2d_of(entity)
        .ok_or(EditError::StaleEntity)?;
    let before = transform;
    transform.size = size;
    if transform == before {
        return Ok(false);
    }
    world
        .insert(entity, transform)
        .map_err(|err| match err {
            SceneError::MissingEntity | SceneError::StaleEntity | SceneError::Cycle => {
                EditError::StaleEntity
            }
            SceneError::Malformed(_) => EditError::StaleEntity,
            SceneError::IncompatibleSpatial => EditError::Incompatible,
        })?;
    Ok(true)
}

/// reescribiendo su `rotation_3d` local (en grados, orden YXZ), combinando
/// con la rotación global del padre 3D. Propaga las globales 2D.
pub fn set_diegetic_global_rotation(
    world: &mut World,
    entity: Entity,
    global_rotation: Quat,
) -> Result<bool, EditError> {
    for component in [
        global_rotation.x,
        global_rotation.y,
        global_rotation.z,
        global_rotation.w,
    ] {
        if !component.is_finite() {
            return Err(EditError::InvalidValue(component));
        }
    }
    if global_rotation.length_squared() < 1e-12 {
        return Err(EditError::InvalidValue(global_rotation.x));
    }
    let mut transform = world
        .transform2d_of(entity)
        .ok_or(EditError::StaleEntity)?;
    let parent_rotation = world
        .parent_of(entity)
        .and_then(|parent| world.global_transform_of(parent))
        .map(|global| global.to_scale_rotation_translation().1)
        .unwrap_or(Quat::IDENTITY);
    let local = (parent_rotation.inverse() * global_rotation.normalize()).normalize();
    let angles = quat_to_degrees(local);
    let before = transform;
    transform.rotation_3d = angles;
    if transform == before {
        return Ok(false);
    }
    world
        .insert(entity, transform)
        .map_err(|err| match err {
            SceneError::MissingEntity | SceneError::StaleEntity | SceneError::Cycle => {
                EditError::StaleEntity
            }
            SceneError::Malformed(_) => EditError::StaleEntity,
            SceneError::IncompatibleSpatial => EditError::Incompatible,
        })?;
    Ok(true)
}


/// reescribiendo su rotación local: `local = inversa(rotación global del
/// padre) · global` (identidad en raíces). Es la operación del arrastre
/// del gizmo de Rotar (5c etapa 2, D98): el arrastre gira en cuaterniones
/// sobre el eje global sin pasar por ángulos, así que cruzar el polo de
/// pitch no salta nada; el Inspector re-deriva sus grados YXZ después.
///
/// Límite con escalado no uniforme del padre: la matriz global de un hijo
/// con padre escalado no uniforme lleva cizalladura y «la» rotación
/// global no está definida de forma única. Aquí se usa la parte de
/// rotación de la global del padre (`to_scale_rotation_translation`), exacta si el
/// escalado del padre es uniforme y la mejor aproximación razonable si
/// no lo es. Cuaternión no finito o degenerado es error sin tocar el
/// mundo.
pub fn set_global_rotation(
    world: &mut World,
    entity: Entity,
    global_rotation: Quat,
) -> Result<bool, EditError> {
    for component in [
        global_rotation.x,
        global_rotation.y,
        global_rotation.z,
        global_rotation.w,
    ] {
        if !component.is_finite() {
            return Err(EditError::InvalidValue(component));
        }
    }
    if global_rotation.length_squared() < 1e-12 {
        return Err(EditError::InvalidValue(global_rotation.x));
    }
    let parent_rotation = effective_parent_matrix(world, entity)?
        .to_scale_rotation_translation()
        .1;
    let local = (parent_rotation.inverse() * global_rotation.normalize()).normalize();
    modify_transform(world, entity, |transform| {
        transform.rotation = local;
    })
}

/// Orientación global (extraída de la matriz global derivada) de la
/// entidad, si existe. Es la foto inicial que guarda un arrastre de
/// Rotar (5c etapa 2, D98).
pub fn global_rotation_of(world: &World, entity: Entity) -> Option<Quat> {
    Some(
        world
            .global_transform_of(entity)?
            .to_scale_rotation_translation()
            .1,
    )
}

/// Rotación actual en grados por eje `[X, Y, Z]` (orden YXZ: X = pitch,
/// Y = yaw, Z = roll), normalizada por `Quat::to_euler` (pitch en
/// [-90, 90], yaw/roll en [-180, 180]).
pub fn rotation_degrees_of(world: &World, entity: Entity) -> Option<[f32; 3]> {
    let transform = world.transform_of(entity)?;
    Some(quat_to_degrees(transform.rotation))
}

/// Componentes del Transform **global** de `entity` descompuestos de
/// su matriz global (posición, rotación y escala), si existe. Es lo
/// que el Inspector muestra en el espacio Global.
pub fn global_components_of(world: &World, entity: Entity) -> Option<Transform> {
    let (scale, rotation, translation) = world
        .global_transform_of(entity)?
        .to_scale_rotation_translation();
    Some(Transform {
        translation,
        rotation,
        scale,
    })
}

/// Transform local que deja la matriz GLOBAL de `entity` en `desired`
/// colgando de su padre actual: `local = inversa(padre efectivo) ·
/// desired` (padre efectivo = `global(padre) · ParentInverse`, D149),
/// descompuesto. Con cizalladura (escala no uniforme del padre) la
/// descomposición es la mejor aproximación, como en el gizmo. No toca
/// el mundo.
fn local_for_global(world: &World, entity: Entity, desired: Mat4) -> Result<Transform, EditError> {
    let parent_effective = effective_parent_matrix(world, entity)?;
    let local = parent_effective.inverse() * desired;
    if !local.is_finite() {
        return Err(EditError::InvalidValue(0.0));
    }
    let (scale, rotation, translation) = local.to_scale_rotation_translation();
    Ok(Transform {
        translation,
        rotation,
        scale,
    })
}

/// Transform local que deja el eje `axis` de la posición GLOBAL de
/// `entity` a `value`, conservando el resto de su Transformación
/// global (rotación y escala). Es la edición del Inspector en el
/// espacio Global.
pub fn local_for_global_position(
    world: &World,
    entity: Entity,
    axis: usize,
    value: f32,
) -> Result<Transform, EditError> {
    if !value.is_finite() {
        return Err(EditError::InvalidValue(value));
    }
    if axis > 2 {
        return Err(EditError::InvalidAxis(axis));
    }
    let mut global = global_components_of(world, entity).ok_or(EditError::StaleEntity)?;
    match axis {
        0 => global.translation.x = value,
        1 => global.translation.y = value,
        _ => global.translation.z = value,
    }
    local_for_global(world, entity, global.matrix())
}

/// Igual con la rotación GLOBAL en grados (orden YXZ); el pitch se
/// limita a [-90, 90] como en el campo local.
pub fn local_for_global_rotation(
    world: &World,
    entity: Entity,
    axis: usize,
    degrees: f32,
) -> Result<Transform, EditError> {
    if !degrees.is_finite() {
        return Err(EditError::InvalidValue(degrees));
    }
    if axis > 2 {
        return Err(EditError::InvalidAxis(axis));
    }
    let mut global = global_components_of(world, entity).ok_or(EditError::StaleEntity)?;
    let mut angles = quat_to_degrees(global.rotation);
    angles[axis] = if axis == 0 {
        degrees.clamp(-90.0, 90.0)
    } else {
        degrees
    };
    global.rotation = quat_from_degrees(angles);
    local_for_global(world, entity, global.matrix())
}

/// Igual con la escala GLOBAL por eje (finita y > 0).
pub fn local_for_global_scale(
    world: &World,
    entity: Entity,
    axis: usize,
    value: f32,
) -> Result<Transform, EditError> {
    if !value.is_finite() || value <= 0.0 {
        return Err(EditError::InvalidValue(value));
    }
    if axis > 2 {
        return Err(EditError::InvalidAxis(axis));
    }
    let mut global = global_components_of(world, entity).ok_or(EditError::StaleEntity)?;
    match axis {
        0 => global.scale.x = value,
        1 => global.scale.y = value,
        _ => global.scale.z = value,
    }
    local_for_global(world, entity, global.matrix())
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
    transform.rotation = quat_from_degrees(angles);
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

/// Pone los tres componentes de la escala local de golpe (arrastre del
/// gizmo de Escalar, 5c etapa 3, D99). Misma regla que `set_scale` para
/// cada componente (finita y > 0), pero atómica: si uno falla no se toca
/// ninguno. El gizmo ya clampea sus objetivos a `>= MIN_SCALE`; esta
/// operación es la última línea de defensa de la regla.
pub fn set_scale_components(
    world: &mut World,
    entity: Entity,
    scales: [f32; 3],
) -> Result<bool, EditError> {
    for value in scales {
        if !value.is_finite() || value <= 0.0 {
            return Err(EditError::InvalidValue(value));
        }
    }
    modify_transform(world, entity, |transform| {
        transform.scale = Vec3::from_array(scales);
    })
}

/// Pone el `Transform` **local** completo de `entity` a la foto dada,
/// tal cual (5g): es la primitiva de deshacer/rehacer del historial,
/// que reaplica instantáneas exactas —cuaternión incluido, sin
/// renormalizar ni pasar por grados— para que volver atrás no
/// degrade la orientación tras ciclos. Valida como el resto de
/// operaciones (finito todo, escala > 0, rotación no degenerada) y
/// no toca el mundo si la foto no vale; propaga como siempre.
pub fn set_local_transform(
    world: &mut World,
    entity: Entity,
    transform: Transform,
) -> Result<bool, EditError> {
    for component in [
        transform.translation.x,
        transform.translation.y,
        transform.translation.z,
        transform.rotation.x,
        transform.rotation.y,
        transform.rotation.z,
        transform.rotation.w,
        transform.scale.x,
        transform.scale.y,
        transform.scale.z,
    ] {
        if !component.is_finite() {
            return Err(EditError::InvalidValue(component));
        }
    }
    if transform.rotation.length_squared() < 1e-12 {
        return Err(EditError::InvalidValue(transform.rotation.x));
    }
    for component in [transform.scale.x, transform.scale.y, transform.scale.z] {
        if component <= 0.0 {
            return Err(EditError::InvalidValue(component));
        }
    }
    modify_transform(world, entity, |current| {
        *current = transform;
    })
}

/// Foto editable de una luz (4e etapa 2): tipo, color lineal,
/// intensidad, parámetros del tipo y marca de sombra. Es el estado que
/// el historial deshace/rehace por completo (sin pasar por el Transform).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LightProperties {
    pub kind: gn_scene::LightKind,
    pub color: [f32; 3],
    pub intensity: f32,
    pub range: f32,
    pub inner_angle: f32,
    pub outer_angle: f32,
    pub size: f32,
    pub casts_shadow: bool,
}

/// Propiedades actuales de la luz de la entidad, si la tiene.
pub fn light_properties_of(world: &World, entity: Entity) -> Option<LightProperties> {
    world.light_of(entity).map(|light| LightProperties {
        kind: light.kind,
        color: light.color,
        intensity: light.intensity,
        range: light.range,
        inner_angle: light.inner_angle,
        outer_angle: light.outer_angle,
        size: light.size,
        casts_shadow: light.casts_shadow,
    })
}

/// Pone las propiedades editables de la luz de `entity` (4e etapa 2):
/// color e intensidad finitos (intensidad además >= 0), alcance positivo,
/// ángulos del cono 0..=180 con interior <= exterior y tamaño no negativo;
/// si no, error sin tocar el mundo. Entidad sin luz o muerta es
/// `StaleEntity`. Devuelve `true` si algo cambió de verdad.
pub fn set_light_properties(
    world: &mut World,
    entity: Entity,
    properties: LightProperties,
) -> Result<bool, EditError> {
    for component in properties.color {
        if !component.is_finite() {
            return Err(EditError::InvalidValue(component));
        }
    }
    if !properties.intensity.is_finite() || properties.intensity < 0.0 {
        return Err(EditError::InvalidValue(properties.intensity));
    }
    if !properties.range.is_finite() || properties.range <= 0.0 {
        return Err(EditError::InvalidValue(properties.range));
    }
    for angle in [properties.inner_angle, properties.outer_angle] {
        if !angle.is_finite() || !(0.0..=180.0).contains(&angle) {
            return Err(EditError::InvalidValue(angle));
        }
    }
    if properties.inner_angle > properties.outer_angle {
        return Err(EditError::InvalidValue(properties.inner_angle));
    }
    if !properties.size.is_finite() || properties.size < 0.0 {
        return Err(EditError::InvalidValue(properties.size));
    }
    let current = light_properties_of(world, entity).ok_or(EditError::StaleEntity)?;
    if current == properties {
        return Ok(false);
    }
    world
        .insert(
            entity,
            gn_scene::Light {
                kind: properties.kind,
                color: properties.color,
                intensity: properties.intensity,
                range: properties.range,
                inner_angle: properties.inner_angle,
                outer_angle: properties.outer_angle,
                size: properties.size,
                casts_shadow: properties.casts_shadow,
            },
        )
        .map_err(|_| EditError::StaleEntity)?;
    Ok(true)
}

/// Restablece solo las propiedades del `Transform` que la entidad
/// muestra (5e): posición y rotación siempre; la escala solo si tiene
/// sentido para sus componentes (una luz conserva la suya, que el
/// Inspector ni siquiera pinta).
pub fn reset_transform_shown(world: &mut World, entity: Entity) -> Result<bool, EditError> {
    let props = world
        .transform_properties(entity)
        .ok_or(EditError::StaleEntity)?;
    modify_transform(world, entity, |transform| {
        if props.position {
            transform.translation = Vec3::ZERO;
        }
        if props.rotation {
            transform.rotation = Quat::IDENTITY;
        }
        if props.scale {
            transform.scale = Vec3::ONE;
        }
    })
}

/// Restablece el `Transform` local: posición (0,0,0), rotación identidad
/// y escala (1,1,1). Devuelve `true` si algo cambió.
pub fn reset_transform(world: &mut World, entity: Entity) -> Result<bool, EditError> {
    modify_transform(world, entity, |transform| {
        *transform = Transform::default();
    })
}

/// Grados por eje `[X, Y, Z]` (orden YXZ) de un cuaternión: el mismo
/// formato que muestran los campos de rotación del Inspector.
pub fn quat_to_degrees(rotation: Quat) -> [f32; 3] {
    let (yaw, pitch, roll) = rotation.to_euler(EulerRot::YXZ);
    [pitch.to_degrees(), yaw.to_degrees(), roll.to_degrees()]
}

/// Cuaternión (orden YXZ) de unos ángulos en grados `[X, Y, Z]`: el
/// inverso del formato que muestran los campos de rotación.
pub fn quat_from_degrees(angles: [f32; 3]) -> Quat {
    Quat::from_euler(
        EulerRot::YXZ,
        angles[1].to_radians(),
        angles[0].to_radians(),
        angles[2].to_radians(),
    )
}

/// Foto de una edición local que conserva la global de los hijos
/// directos (modo «Local» del Inspector cuando la entidad tiene
/// hijos): el padre y cada hijo compensado con su transform local
/// antes/después.
#[derive(Debug, Clone, PartialEq)]
pub struct KeepingChildrenEdit {
    /// Entidad editada.
    pub entity: Entity,
    /// Local del padre antes.
    pub before: Transform,
    /// Local del padre después.
    pub after: Transform,
    /// (hijo, local antes, local después) de cada hijo compensado.
    pub children: Vec<(Entity, Transform, Transform)>,
}

/// Pone el `Transform` local de `entity` a `transform` y compensa a sus
/// hijos directos para que conserven su matriz global (edición «solo
/// él» del Inspector). Devuelve la foto completa para el historial, o
/// `None` si no cambió nada. Valida como `set_local_transform`; si un
/// hijo no se pudiera compensar (escala degenerada), se queda como
/// estaba y no entra en la foto.
pub fn set_local_transform_keeping_children(
    world: &mut World,
    entity: Entity,
    transform: Transform,
) -> Result<Option<KeepingChildrenEdit>, EditError> {
    let before = world.transform_of(entity).ok_or(EditError::StaleEntity)?;
    if before == transform {
        return Ok(None);
    }
    let children_before: Vec<(Entity, Transform)> = world
        .children(entity)
        .into_iter()
        .filter_map(|child| world.transform_of(child).map(|local| (child, local)))
        .collect();
    let mut children_global: Vec<(Entity, Mat4)> = world
        .children(entity)
        .into_iter()
        .filter_map(|child| {
            world
                .global_transform_of(child)
                .map(|global| (child, global))
        })
        .collect();
    set_local_transform_keeping_globals(world, entity, transform, &mut children_global)?;
    let after = world.transform_of(entity).ok_or(EditError::StaleEntity)?;
    let children = children_before
        .into_iter()
        .filter_map(|(child, child_before)| {
            let child_after = world.transform_of(child)?;
            (child_before != child_after).then_some((child, child_before, child_after))
        })
        .collect();
    Ok(Some(KeepingChildrenEdit {
        entity,
        before,
        after,
        children,
    }))
}

/// Pone el `Transform` local de `entity` a `transform` y recoloca a sus
/// hijos directos para conservar las matrices globales dadas
/// (`children_global`, capturadas al EMPEZAR la interacción: anclar ahí
/// evita que el error de descomposición se acumule frame a frame cuando
/// hay cizalladura). Devuelve las fotos (hijo, local antes, local
/// después) aplicadas.
pub fn set_local_transform_keeping_globals(
    world: &mut World,
    entity: Entity,
    transform: Transform,
    children_global: &mut [(Entity, Mat4)],
) -> Result<(), EditError> {
    set_local_transform(world, entity, transform)?;
    let Some(parent_global) = world.global_transform_of(entity) else {
        return Ok(());
    };
    let to_local = parent_global.inverse();
    for (child, global_before) in children_global.iter_mut() {
        let Some(child_local) = world.transform_of(*child) else {
            continue;
        };
        let desired_local = to_local * *global_before;
        let (scale, rotation, translation) = desired_local.to_scale_rotation_translation();
        let child_after = Transform {
            translation,
            rotation,
            scale,
        };
        // Si el TRS reconstruye la matriz exacta, se compensa el local
        // (números limpios en el Inspector). Si haría falta cizalladura
        // (padre con escala no uniforme, hijo girado...) se deja el local
        // intacto y se guarda la matriz padre-inversa: el hijo conserva su
        // global EXACTA sin deformarse. Con la matriz ya puesta se sigue
        // por ella hasta que se limpie al terminar la interacción.
        let has_inverse = world.parent_inverse_of(*child).is_some();
        if !has_inverse && child_after.matrix().abs_diff_eq(desired_local, 1e-4) {
            let _ = set_local_transform(world, *child, child_after);
        } else {
            let inverse = to_local * *global_before * child_local.matrix().inverse();
            if inverse.is_finite() {
                let _ = world.set_parent_inverse(*child, Some(inverse));
            } else if let Some(current) = world.global_transform_of(*child) {
                // Sin solución numérica: se re-ancla donde está para no saltar.
                *global_before = current;
            }
        }
    }
    Ok(())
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
        SceneError::MissingEntity | SceneError::StaleEntity | SceneError::Cycle => {
            EditError::StaleEntity
        }
        // `insert` nunca produce un error de archivo; se trata como entidad
        // inválida para que el match quede exhaustivo sin ocultar el caso.
        SceneError::Malformed(_) => EditError::StaleEntity,
        SceneError::IncompatibleSpatial => EditError::Incompatible,
    })?;
    world.propagate();
    Ok(true)
}

/// Componentes editables desde el panel Componentes (los que se pueden
/// añadir o quitar).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ComponentKind {
    Transform,
    /// Componente UI 2D (presencia y capa).
    Ui,
    /// Transform2D: geometría 2D de una entidad UI.
    Transform2D,
    Mesh,
    Texture,
    Camera,
    Light,
    Collider,
    Physics,
    /// Componente Script: múltiple (se añade una tarjeta por vez), así que
    /// nunca se agota en el menú.
    Script,
}

/// Componentes que se pueden añadir a una entidad con esta composición,
/// en el orden del menú: cada uno es único; Luz, Mesh y Camera son
/// incompatibles entre sí (una luz no tiene geometría, una malla no
/// ilumina y una cámara no es ninguna de las dos), y la Textura necesita
/// una malla. Collider exige Transform y no va con luz ni cámara;
/// Physics exige Transform (y se lleva con Collider).
#[allow(clippy::too_many_arguments)] // composición de la entidad, campo a campo
pub fn addable_components(
    has_transform: bool,
    has_ui: bool,
    has_transform2d: bool,
    has_mesh: bool,
    has_light: bool,
    has_texture: bool,
    has_camera: bool,
    has_collider: bool,
    has_physics: bool,
) -> Vec<ComponentKind> {
    // Una entidad es 2D o 3D, nunca las dos (D127): la familia contraria no
    // aparece en el menú.
    let spatial_2d = has_ui || has_transform2d;
    let spatial_3d = has_transform
        || has_mesh
        || has_light
        || has_texture
        || has_camera
        || has_collider
        || has_physics;
    let mut addable = Vec::new();
    if !has_transform && !spatial_2d {
        addable.push(ComponentKind::Transform);
    }
    if !spatial_3d {
        if !has_ui {
            addable.push(ComponentKind::Ui);
        }
        if !has_transform2d {
            addable.push(ComponentKind::Transform2D);
        }
    }
    if !spatial_2d {
        if !has_mesh && !has_light && !has_camera {
            addable.push(ComponentKind::Mesh);
        }
        if has_mesh && !has_light && !has_texture && !has_camera {
            addable.push(ComponentKind::Texture);
        }
        if !has_camera && !has_mesh && !has_light && !has_texture {
            addable.push(ComponentKind::Camera);
        }
        if !has_light && !has_mesh && !has_camera {
            addable.push(ComponentKind::Light);
        }
        if has_transform && !has_light && !has_camera && !has_collider {
            addable.push(ComponentKind::Collider);
        }
        if has_transform && !has_physics {
            addable.push(ComponentKind::Physics);
        }
    }
    // Script no es único ni exige nada: cualquier entidad no-carpeta puede
    // llevar los que quiera (también una vacía, para scripts globales).
    addable.push(ComponentKind::Script);
    addable
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addable_components_respects_uniqueness_and_compatibility() {
        use ComponentKind::{
            Camera, Collider, Light, Mesh, Physics, Script, Texture, Transform, Transform2D, Ui,
        };
        // Firma: (transform, ui, transform2d, mesh, light, texture, camera,
        // collider, physics).
        assert_eq!(
            addable_components(
                false, false, false, false, false, false, false, false, false
            ),
            vec![Transform, Ui, Transform2D, Mesh, Camera, Light, Script],
            "vacía: lo 3D que no exige Transform y lo 2D; Collider y Physics exigen Transform"
        );
        assert_eq!(
            addable_components(true, false, false, false, false, false, false, false, false),
            vec![Mesh, Camera, Light, Collider, Physics, Script],
            "con Transform ya no se ofrece nada 2D"
        );
        assert_eq!(
            addable_components(true, false, false, false, false, true, false, false, false),
            vec![Mesh, Light, Collider, Physics, Script],
            "sin malla no hay textura (ni cámara con textura presente)"
        );
        assert_eq!(
            addable_components(true, false, false, true, false, false, false, false, false),
            vec![Texture, Collider, Physics, Script],
            "con malla: textura (no cámara ni luz)"
        );
        assert_eq!(
            addable_components(true, false, false, true, false, true, false, false, false),
            vec![Collider, Physics, Script],
            "textura única; con malla no hay cámara"
        );
        assert_eq!(
            addable_components(true, false, false, true, false, true, false, true, true),
            vec![Script],
            "collider, physics y el resto son únicos; Script nunca se agota"
        );
        assert_eq!(
            addable_components(true, false, false, false, true, false, false, false, false),
            vec![Physics, Script],
            "con luz no se añade malla, textura, cámara ni collider; Physics solo exige Transform"
        );
        assert_eq!(
            addable_components(true, false, false, false, false, false, true, false, false),
            vec![Physics, Script],
            "con cámara no se añade malla, textura, luz ni collider"
        );
        // D127: la familia 2D ocupa la entidad y bloquea todo lo 3D.
        assert_eq!(
            addable_components(false, true, true, false, false, false, false, false, false),
            vec![Script],
            "UI + Transform2D: no se ofrece nada más espacial"
        );
        assert_eq!(
            addable_components(false, false, true, false, false, false, false, false, false),
            vec![Ui, Script],
            "solo Transform2D: se ofrece UI"
        );
        assert_eq!(
            addable_components(false, true, false, false, false, false, false, false, false),
            vec![Transform2D, Script],
            "solo UI: se ofrece Transform2D"
        );
    }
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
                    rotation: quat_from_degrees([10.0, 20.0, 30.0]),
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

    /// Padre con traslación, rotación y escala, y un hijo colgando de él:
    /// la base para comprobar las ediciones en el espacio Global.
    fn world_with_parent() -> (World, Entity, Entity) {
        let mut world = World::new();
        let parent = world.spawn();
        world
            .insert(
                parent,
                Transform {
                    translation: Vec3::new(10.0, 0.0, 0.0),
                    rotation: Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
                    scale: Vec3::splat(2.0),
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
        (world, parent, child)
    }

    #[test]
    fn global_edits_rewrite_the_local_transform_to_reach_the_target() {
        let (mut world, _parent, child) = world_with_parent();
        let global_before = global_components_of(&world, child).unwrap();

        // Posición global exacta en Y, conservando X y Z.
        let local = local_for_global_position(&world, child, 1, 7.5).unwrap();
        set_local_transform(&mut world, child, local).unwrap();
        let global_after = global_components_of(&world, child).unwrap();
        assert!(
            (global_after.translation.y - 7.5).abs() < 1e-4,
            "{global_after:?}"
        );
        assert!((global_after.translation.x - global_before.translation.x).abs() < 1e-3);

        // Rotación global pedida en grados.
        let local = local_for_global_rotation(&world, child, 1, 30.0).unwrap();
        set_local_transform(&mut world, child, local).unwrap();
        let shown = quat_to_degrees(global_components_of(&world, child).unwrap().rotation);
        assert!((shown[1] - 30.0).abs() < 1e-2, "{shown:?}");

        // Escala global pedida (el padre escala x2).
        let local = local_for_global_scale(&world, child, 0, 0.5).unwrap();
        set_local_transform(&mut world, child, local).unwrap();
        let scale = global_components_of(&world, child).unwrap().scale;
        assert!((scale.x - 0.5).abs() < 1e-3, "{scale:?}");

        // Errores: ejes y valores inválidos no tocan nada.
        assert_eq!(
            local_for_global_position(&world, child, 3, 1.0).unwrap_err(),
            EditError::InvalidAxis(3)
        );
        assert!(matches!(
            local_for_global_scale(&world, child, 0, 0.0).unwrap_err(),
            EditError::InvalidValue(_)
        ));
        assert!(matches!(
            local_for_global_rotation(&world, child, 0, f32::NAN).unwrap_err(),
            EditError::InvalidValue(_)
        ));
    }

    #[test]
    fn keeping_children_edit_preserves_their_global() {
        let (mut world, parent, child) = world_with_parent();
        let child_global_before = world.global_transform_of(child).unwrap();
        let mut target = world.transform_of(parent).unwrap();
        target.translation.y += 3.0;
        let photo = set_local_transform_keeping_children(&mut world, parent, target)
            .unwrap()
            .expect("el padre cambia");
        assert_eq!(photo.entity, parent);
        assert_eq!(photo.children.len(), 1, "un hijo compensado");
        let (kept, child_before, child_after) = photo.children[0];
        assert_eq!(kept, child);
        assert_ne!(child_before, child_after, "el local del hijo se compensa");
        let child_global_after = world.global_transform_of(child).unwrap();
        assert!(
            child_global_after.abs_diff_eq(child_global_before, 1e-3),
            "la matriz global del hijo no cambia: {child_global_before:?} -> {child_global_after:?}"
        );
        // Repetir el mismo objetivo no genera foto.
        assert!(
            set_local_transform_keeping_children(&mut world, parent, target)
                .unwrap()
                .is_none()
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
    fn reset_shown_transform_resets_only_the_shown_properties() {
        use gn_core::store::{Handle, MaterialTag, MeshTag};
        use gn_scene::{Light, MeshRenderer, Name};

        let mut world = World::new();
        let custom = Transform {
            translation: Vec3::new(1.0, 2.0, 3.0),
            rotation: Quat::from_rotation_y(0.5),
            scale: Vec3::new(2.0, 3.0, 4.0),
        };

        // Luz: se restablecen posición y rotación; la escala (que el
        // Inspector no muestra) queda intacta.
        let light = world.spawn();
        world.insert(light, custom).unwrap();
        world.insert(light, Light::default()).unwrap();
        world.propagate();
        assert!(reset_transform_shown(&mut world, light).unwrap());
        let light_after = world.transform_of(light).unwrap();
        assert_eq!(light_after.translation, Vec3::ZERO);
        assert_eq!(light_after.rotation, Quat::IDENTITY);
        assert_eq!(
            light_after.scale,
            Vec3::new(2.0, 3.0, 4.0),
            "la escala no mostrada no se toca"
        );
        assert!(!reset_transform_shown(&mut world, light).unwrap());

        // Malla: todo lo mostrado se restablece, incluida la escala.
        let mesh = world.spawn();
        world.insert(mesh, custom).unwrap();
        world.insert(mesh, Name("malla".into())).unwrap();
        world
            .insert(
                mesh,
                MeshRenderer {
                    mesh: Handle::<MeshTag>::stale(0, 0),
                    material: Handle::<MaterialTag>::stale(0, 0),
                },
            )
            .unwrap();
        world.propagate();
        assert!(reset_transform_shown(&mut world, mesh).unwrap());
        assert_eq!(world.transform_of(mesh).unwrap(), Transform::default());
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

    fn quat_angle_degrees(a: Quat, b: Quat) -> f32 {
        let dot = (a.dot(b).abs()).clamp(0.0, 1.0);
        2.0 * dot.acos().to_degrees()
    }

    #[test]
    fn set_global_rotation_on_root_sets_the_quaternion() {
        let (mut world, entity) = world_with_entity();
        let target = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
        assert!(set_global_rotation(&mut world, entity, target).unwrap());
        let local = world.transform_of(entity).unwrap().rotation;
        assert!(quat_angle_degrees(local, target) < 1e-3, "local {local:?}");
        let shown = rotation_degrees_of(&world, entity).unwrap();
        assert!(
            close(shown, [0.0, 90.0, 0.0]),
            "yaw 90 en el Inspector: {shown:?}"
        );
        assert!(matches!(
            set_global_rotation(&mut world, entity, Quat::from_xyzw(f32::NAN, 0.0, 0.0, 1.0))
                .unwrap_err(),
            EditError::InvalidValue(_)
        ));
    }

    #[test]
    fn set_global_rotation_with_rotated_scaled_parent_converts_to_local() {
        let mut world = World::new();
        let parent = world.spawn();
        let parent_rotation = Quat::from_euler(gn_math::EulerRot::YXZ, 0.4, 0.3, -0.2);
        world
            .insert(
                parent,
                Transform {
                    rotation: parent_rotation,
                    scale: Vec3::new(3.0, 3.0, 3.0),
                    ..Default::default()
                },
            )
            .unwrap();
        let child = world.spawn();
        world.insert(child, Transform::default()).unwrap();
        world.set_parent(child, parent).unwrap();
        world.propagate();

        // Con escalado uniforme del padre, la global pedida se cumple exacta.
        let target = Quat::from_axis_angle(Vec3::X, 30f32.to_radians());
        assert!(set_global_rotation(&mut world, child, target).unwrap());
        let global = world
            .global_transform_of(child)
            .expect("global del hijo")
            .to_scale_rotation_translation()
            .1;
        assert!(
            quat_angle_degrees(global, target) < 0.1,
            "global {global:?} vs objetivo {target:?}"
        );
        // Y la local es inversa(padre) · objetivo, como manda la fórmula.
        let local = world.transform_of(child).unwrap().rotation;
        let expected = (parent_rotation.inverse() * target).normalize();
        assert!(quat_angle_degrees(local, expected) < 1e-3);
    }

    #[test]
    fn set_global_rotation_with_nonuniform_parent_scale_uses_rotation_part() {
        // Límite documentado en D98: con escalado no uniforme del padre la
        // global lleva cizalladura y no hay una única rotación global; la
        // operación usa la parte de rotación del padre. El test fija esa
        // fórmula exacta para que el límite no se mueva en silencio.
        let mut world = World::new();
        let parent = world.spawn();
        let parent_rotation = Quat::from_rotation_y(1.0);
        world
            .insert(
                parent,
                Transform {
                    rotation: parent_rotation,
                    scale: Vec3::new(3.0, 1.0, 1.0),
                    ..Default::default()
                },
            )
            .unwrap();
        let child = world.spawn();
        world.insert(child, Transform::default()).unwrap();
        world.set_parent(child, parent).unwrap();
        world.propagate();

        let target = Quat::from_axis_angle(Vec3::Z, 20f32.to_radians());
        assert!(set_global_rotation(&mut world, child, target).unwrap());
        let local = world.transform_of(child).unwrap().rotation;
        let expected = (parent_rotation.inverse() * target).normalize();
        assert!(
            quat_angle_degrees(local, expected) < 1e-3,
            "local {local:?} vs inversa(padre)·objetivo {expected:?}"
        );
    }

    /// D149: con un padre trasladado, rotado y escalado, las tres
    /// ediciones globales del Inspector (posición, rotación y escala)
    /// llegan exactas a la global y conservan el resto de componentes.
    #[test]
    fn global_inspector_edits_on_child_of_transformed_parent_are_exact() {
        let mut world = World::new();
        let parent = world.spawn();
        world
            .insert(
                parent,
                Transform {
                    translation: Vec3::new(4.0, -2.0, 7.0),
                    rotation: Quat::from_euler(EulerRot::YXZ, 0.7, -0.35, 0.2),
                    scale: Vec3::splat(2.0),
                },
            )
            .unwrap();
        let child = world.spawn();
        world
            .insert(
                child,
                Transform {
                    translation: Vec3::new(1.0, 0.5, -2.0),
                    rotation: Quat::from_euler(EulerRot::YXZ, -0.3, 0.8, 0.4),
                    scale: Vec3::new(0.5, 1.5, 2.0),
                },
            )
            .unwrap();
        world.set_parent(child, parent).unwrap();
        world.propagate();

        let initial = global_components_of(&world, child).unwrap();

        // Posición global en Y: exacta en el mundo y conserva X, Z,
        // rotación y escala globales.
        let local = local_for_global_position(&world, child, 1, 9.5).unwrap();
        assert!(set_local_transform(&mut world, child, local).unwrap());
        let after_pos = global_components_of(&world, child).unwrap();
        assert!(
            close(
                after_pos.translation.to_array(),
                [initial.translation.x, 9.5, initial.translation.z]
            ),
            "posición global tras editar Y: {:?} (antes {:?})",
            after_pos.translation,
            initial.translation
        );
        assert!(quat_angle_degrees(after_pos.rotation, initial.rotation) < 0.1);
        assert!(close(after_pos.scale.to_array(), initial.scale.to_array()));

        // Rotación global (yaw 30°) conserva posición y escala globales.
        let local = local_for_global_rotation(&world, child, 1, 30.0).unwrap();
        assert!(set_local_transform(&mut world, child, local).unwrap());
        let after_rot = global_components_of(&world, child).unwrap();
        let shown = quat_to_degrees(after_rot.rotation);
        assert!((shown[1] - 30.0).abs() < 1e-2, "yaw global: {shown:?}");
        assert!(close(
            after_rot.translation.to_array(),
            after_pos.translation.to_array()
        ));
        assert!(close(after_rot.scale.to_array(), initial.scale.to_array()));

        // Escala global en X (el padre escala x2) conserva posición y
        // rotación globales.
        let local = local_for_global_scale(&world, child, 0, 1.75).unwrap();
        assert!(set_local_transform(&mut world, child, local).unwrap());
        let after_scale = global_components_of(&world, child).unwrap();
        assert!(
            (after_scale.scale.x - 1.75).abs() < 1e-3,
            "escala global: {:?}",
            after_scale.scale
        );
        assert!(close(
            after_scale.translation.to_array(),
            after_pos.translation.to_array()
        ));
        assert!(quat_angle_degrees(after_scale.rotation, after_rot.rotation) < 0.1);
    }

    /// D149: la `ParentInverse` de la entidad forma parte de la matriz
    /// padre efectiva (`global(padre) · ParentInverse`), también en una
    /// raíz; las ediciones globales la invierten en vez de ignorarla.
    #[test]
    fn global_edits_include_parent_inverse_of_the_entity() {
        let mut world = World::new();
        let parent = world.spawn();
        world
            .insert(
                parent,
                Transform {
                    translation: Vec3::new(-3.0, 1.0, 2.0),
                    rotation: Quat::from_rotation_y(0.6),
                    scale: Vec3::splat(2.0),
                },
            )
            .unwrap();
        let inverse = Mat4::from_scale_rotation_translation(
            Vec3::splat(0.5),
            Quat::from_rotation_x(-0.4),
            Vec3::new(1.5, -0.5, 3.0),
        );
        let child = world.spawn();
        world
            .insert(
                child,
                Transform {
                    translation: Vec3::new(2.0, 0.0, 1.0),
                    rotation: Quat::from_rotation_z(0.3),
                    scale: Vec3::new(1.0, 2.0, 0.5),
                },
            )
            .unwrap();
        world.set_parent(child, parent).unwrap();
        world.set_parent_inverse(child, Some(inverse)).unwrap();
        world.propagate();
        let effective = world.global_transform_of(parent).unwrap() * inverse;
        let local_initial = world.transform_of(child).unwrap();
        assert!(
            world
                .global_transform_of(child)
                .unwrap()
                .abs_diff_eq(effective * local_initial.matrix(), 1e-4),
            "la matriz efectiva reproduce la global de propagate_3d"
        );

        let target = Vec3::new(5.0, -1.0, 2.5);
        assert!(set_global_position(&mut world, child, target).unwrap());
        let global_pos = global_position_of(&world, child).unwrap();
        assert!(global_pos.abs_diff_eq(target, 1e-3), "{global_pos:?}");
        let expected_local = effective.inverse().transform_point3(target);
        assert!(close(
            position_of(&world, child).unwrap(),
            expected_local.to_array()
        ));

        let local = local_for_global_rotation(&world, child, 1, 45.0).unwrap();
        assert!(set_local_transform(&mut world, child, local).unwrap());
        let after_rot = global_components_of(&world, child).unwrap();
        let shown = quat_to_degrees(after_rot.rotation);
        assert!((shown[1] - 45.0).abs() < 1e-2, "yaw global: {shown:?}");
        assert!(close(after_rot.translation.to_array(), target.to_array()));

        let local = local_for_global_scale(&world, child, 0, 1.25).unwrap();
        assert!(set_local_transform(&mut world, child, local).unwrap());
        let after_scale = global_components_of(&world, child).unwrap();
        assert!(
            (after_scale.scale.x - 1.25).abs() < 1e-3,
            "escala global: {:?}",
            after_scale.scale
        );
        assert!(close(after_scale.translation.to_array(), target.to_array()));

        // Raíz con ParentInverse: propagate_3d también aplica la inversa
        // sin padre, así que las ediciones globales deben hacerlo igual.
        let root = world.spawn();
        world
            .insert(
                root,
                Transform {
                    translation: Vec3::new(1.0, 2.0, 3.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world.set_parent_inverse(root, Some(inverse)).unwrap();
        let root_target = Vec3::new(-2.0, 4.0, 1.0);
        assert!(set_global_position(&mut world, root, root_target).unwrap());
        let root_global = global_position_of(&world, root).unwrap();
        assert!(
            root_global.abs_diff_eq(root_target, 1e-3),
            "{root_global:?}"
        );
        let expected_root_local = inverse.inverse().transform_point3(root_target);
        assert!(close(
            position_of(&world, root).unwrap(),
            expected_root_local.to_array()
        ));
        let root_rotation = Quat::from_axis_angle(Vec3::Y, 0.9);
        assert!(set_global_rotation(&mut world, root, root_rotation).unwrap());
        let root_global_rotation = global_components_of(&world, root).unwrap().rotation;
        assert!(quat_angle_degrees(root_global_rotation, root_rotation) < 0.1);
    }

    #[test]
    fn set_scale_components_sets_all_and_preserves_the_rest() {
        let (mut world, entity) = world_with_entity();
        let before = world.transform_of(entity).unwrap();
        assert!(set_scale_components(&mut world, entity, [0.5, 2.0, 3.0]).unwrap());
        let after = world.transform_of(entity).unwrap();
        assert_eq!(after.scale, Vec3::new(0.5, 2.0, 3.0));
        assert_eq!(
            after.translation, before.translation,
            "la posición no se toca"
        );
        assert_eq!(after.rotation, before.rotation, "la rotación no se toca");

        // Atómico: un componente inválido rechaza los tres.
        for bad in [[0.0, 1.0, 1.0], [1.0, -1.0, 1.0], [1.0, 1.0, f32::INFINITY]] {
            assert!(matches!(
                set_scale_components(&mut world, entity, bad).unwrap_err(),
                EditError::InvalidValue(_)
            ));
            assert_eq!(scale_of(&world, entity), Some([0.5, 2.0, 3.0]));
        }
    }

    /// 5d: la luz no tiene malla, pero su Rotación del Inspector manda
    /// sobre la dirección del mundo: identidad apunta a -Z y yaw de
    /// 90 grados a -X (la dirección es el -Z global de la entidad,
    /// D59). Es la misma fuente que lee `render_viewport`.
    #[test]
    fn editing_the_light_rotation_changes_the_world_light_direction() {
        use gn_scene::Light;

        let mut world = World::new();
        let light = world.spawn();
        world.insert(light, Transform::default()).unwrap();
        world.insert(light, Light::default()).unwrap();
        world.propagate();

        let before = world.light().expect("luz del mundo");
        assert!(
            close(before.direction, [0.0, 0.0, -1.0]),
            "identidad = -Z: {:?}",
            before.direction
        );

        assert!(set_rotation_degrees(&mut world, light, 1, 90.0).unwrap());
        let after = world.light().expect("luz del mundo");
        assert!(
            close(after.direction, [-1.0, 0.0, 0.0]),
            "yaw 90 debe girar la dirección a -X: {:?}",
            after.direction
        );
        let angle = Vec3::from(before.direction).angle_between(Vec3::from(after.direction));
        assert!(angle > 1.0, "la dirección gira de verdad: {angle} rad");
    }

    #[test]
    fn set_local_transform_restores_the_exact_snapshot_and_rejects_invalid_ones() {
        let (mut world, entity) = world_with_entity();
        let snapshot = Transform {
            translation: Vec3::new(-1.5, 0.25, 7.0),
            rotation: Quat::from_axis_angle(Vec3::new(1.0, 2.0, 3.0).normalize(), 1.3),
            scale: Vec3::new(0.5, 2.0, 3.25),
        };
        assert!(set_local_transform(&mut world, entity, snapshot).unwrap());
        assert_eq!(world.transform_of(entity), Some(snapshot));
        // Ir y volver deja cada componente igual, cuaternión incluido.
        let other = Transform::default();
        assert!(set_local_transform(&mut world, entity, other).unwrap());
        assert!(set_local_transform(&mut world, entity, snapshot).unwrap());
        assert_eq!(
            world.transform_of(entity),
            Some(snapshot),
            "la foto se reaplica exacta, sin renormalizar"
        );
        assert!(
            !set_local_transform(&mut world, entity, snapshot).unwrap(),
            "la misma foto no es un cambio"
        );

        for bad in [
            Transform {
                translation: Vec3::new(f32::NAN, 0.0, 0.0),
                ..snapshot
            },
            Transform {
                rotation: Quat::IDENTITY * 0.0,
                ..snapshot
            },
            Transform {
                scale: Vec3::new(1.0, 0.0, 1.0),
                ..snapshot
            },
            Transform {
                scale: Vec3::new(1.0, -2.0, 1.0),
                ..snapshot
            },
        ] {
            assert!(matches!(
                set_local_transform(&mut world, entity, bad).unwrap_err(),
                EditError::InvalidValue(_)
            ));
            assert_eq!(
                world.transform_of(entity),
                Some(snapshot),
                "no se toca nada"
            );
        }
    }

    /// 4e etapa 2: las propiedades de la luz se escriben tal cual,
    /// los valores inválidos no tocan el mundo y sin luz es error.
    #[test]
    fn set_light_properties_validates_and_applies() {
        use gn_scene::Light;

        let mut world = World::new();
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
        let plain = world.spawn();

        let updated = LightProperties {
            kind: gn_scene::LightKind::Point,
            color: [1.0, 0.85, 0.7],
            intensity: 0.5,
            range: 8.0,
            inner_angle: 20.0,
            outer_angle: 35.0,
            size: 2.0,
            casts_shadow: false,
        };
        assert!(set_light_properties(&mut world, light, updated).unwrap());
        assert_eq!(light_properties_of(&world, light), Some(updated));
        assert!(
            !set_light_properties(&mut world, light, updated).unwrap(),
            "la misma foto no es un cambio"
        );

        for bad in [
            LightProperties {
                intensity: -1.0,
                ..updated
            },
            LightProperties {
                intensity: f32::NAN,
                ..updated
            },
            LightProperties {
                color: [f32::INFINITY, 0.0, 0.0],
                ..updated
            },
            LightProperties {
                range: 0.0,
                ..updated
            },
            LightProperties {
                inner_angle: 90.0,
                outer_angle: 45.0,
                ..updated
            },
            LightProperties {
                size: -1.0,
                ..updated
            },
        ] {
            assert!(matches!(
                set_light_properties(&mut world, light, bad).unwrap_err(),
                EditError::InvalidValue(_)
            ));
            assert_eq!(
                light_properties_of(&world, light),
                Some(updated),
                "un valor inválido no toca la luz"
            );
        }
        assert_eq!(
            set_light_properties(&mut world, plain, updated).unwrap_err(),
            EditError::StaleEntity,
            "una entidad sin luz no tiene propiedades que poner"
        );
    }

    #[test]
    fn format_editor_value_never_shows_negative_zero() {
        assert_eq!(format_editor_value(-0.0), "0");
        assert_eq!(format_editor_value(0.0), "0");
        assert_eq!(
            format_editor_value(-0.0004),
            "0",
            "redondea a cero a 3 decimales"
        );
        assert_eq!(format_editor_value(0.0004), "0");
        assert_eq!(format_editor_value(1.5), "1.5");
        assert_eq!(
            format_editor_value(2.0),
            "2",
            "los enteros van sin decimales"
        );
        assert_eq!(
            format_editor_value(1.1),
            "1.1",
            "los decimales reales se quedan"
        );
        assert_eq!(format_editor_value(10.0), "10");
        assert_eq!(format_editor_value(-63.4354), "-63.435");
        assert_eq!(format_editor_value(-1.25), "-1.25");
        assert!(!format_editor_value(-0.0).starts_with('-'));
        assert_ne!(format_editor_value(-0.0001), "-0");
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
