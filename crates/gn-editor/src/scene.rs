//! Escena de demostración del editor (etapa 1, D80): un plano en el suelo,
//! un cubo apoyado sobre él y la luz direccional. El mundo vive en memoria y
//! lo construye esta función pura sobre handles que quien llama subió al
//! renderer; guardar/cargar vive en `scene_io` y en `gn-scene::SceneFile`.

use gn_core::{
    Camera,
    store::{Handle, MaterialTag, MeshTag},
};
use gn_i18n::{I18n, TextKey};
use gn_math::{Vec3, light_rotation_from_dir};
use gn_scene::{DirectionalLight, Entity, MeshRenderer, MeshSource, Name, Transform, World};

/// Entidades de la escena demo, para referenciarlas desde la Jerarquía.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DemoEntities {
    pub plane: Entity,
    pub cube: Entity,
    pub light: Entity,
}

/// Cámara inicial del viewport: la misma pose por defecto que `gn-app`.
pub fn demo_camera() -> Camera {
    Camera::new(Vec3::new(0.0, 2.0, 6.0), 0.0, -0.3)
}

/// Construye la escena demo. Los nombres visibles salen de `gn-i18n` (son
/// datos de la escena, pero el editor no escribe literales visibles, D66).
pub fn build_demo_scene(
    i18n: I18n,
    plane_mesh: Handle<MeshTag>,
    cube_mesh: Handle<MeshTag>,
    material: Handle<MaterialTag>,
) -> (World, DemoEntities) {
    let mut world = World::new();

    let plane = world.spawn();
    world
        .insert(plane, Name(i18n.t(TextKey::DemoPlane).to_string()))
        .ok();
    // D83: el plano va 2 cm sobre la rejilla (y=0) para que no peleen en
    // profundidad donde se solapan; el cubo queda hundido 2 cm, invisible.
    world
        .insert(
            plane,
            Transform {
                translation: Vec3::new(0.0, 0.02, 0.0),
                ..Default::default()
            },
        )
        .ok();
    world
        .insert(
            plane,
            MeshRenderer {
                mesh: plane_mesh,
                material: material.clone(),
            },
        )
        .ok();
    world.insert(plane, MeshSource::Plane).ok();

    let cube = world.spawn();
    world
        .insert(cube, Name(i18n.t(TextKey::DemoCube).to_string()))
        .ok();
    world
        .insert(
            cube,
            Transform {
                translation: Vec3::new(0.0, 0.5, 0.0),
                ..Default::default()
            },
        )
        .ok();
    world
        .insert(
            cube,
            MeshRenderer {
                mesh: cube_mesh,
                material: material.clone(),
            },
        )
        .ok();
    world.insert(cube, MeshSource::Cube).ok();

    let light = world.spawn();
    world
        .insert(light, Name(i18n.t(TextKey::DemoLight).to_string()))
        .ok();
    let rotation =
        light_rotation_from_dir(Vec3::new(0.4, -1.0, 0.3)).unwrap_or(gn_math::Quat::IDENTITY);
    // 5e: la luz vive en el mundo 3D del editor (marcador, click y
    // gizmos), a la derecha y por encima del cubo, donde se ve sin
    // estorbar. La posición no cambia la iluminación direccional (solo
    // depende de la rotación), así que la sombra de 5c.1 no se mueve.
    world
        .insert(
            light,
            Transform {
                translation: Vec3::new(2.2, 1.6, 0.0),
                rotation,
                ..Default::default()
            },
        )
        .ok();
    world
        .insert(
            light,
            DirectionalLight {
                color: [1.0, 1.0, 1.0],
                intensity: 0.85,
                casts_shadow: true,
            },
        )
        .ok();

    world.propagate();
    (world, DemoEntities { plane, cube, light })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_scene_has_named_entities_and_a_light() {
        let i18n = I18n::spanish();
        let stale_mesh: Handle<MeshTag> = Handle::stale(0, 0);
        let stale_material: Handle<MaterialTag> = Handle::stale(0, 0);
        let (world, entities) =
            build_demo_scene(i18n, stale_mesh.clone(), stale_mesh, stale_material);

        assert_eq!(world.len(), 3);
        assert_eq!(world.name_of(entities.plane).as_deref(), Some("Plano"));
        assert_eq!(world.name_of(entities.cube).as_deref(), Some("Cubo"));
        assert_eq!(
            world.name_of(entities.light).as_deref(),
            Some("Luz direccional")
        );

        let cube_transform = world
            .transform_of(entities.cube)
            .expect("transform del cubo");
        assert_eq!(cube_transform.translation, Vec3::new(0.0, 0.5, 0.0));

        let light = world
            .directional_light()
            .expect("luz direccional de la demo");
        assert!((light.intensity - 0.85).abs() < 1e-6);
        // 5e: la luz tiene posición visible en el mundo (fuera del
        // cubo), sin cambiar su dirección (abajo se exige la misma).
        let light_transform = world
            .transform_of(entities.light)
            .expect("transform de la luz");
        assert_eq!(light_transform.translation, Vec3::new(2.2, 1.6, 0.0));
        let direction = Vec3::from(light.direction);
        let expected = Vec3::new(0.4, -1.0, 0.3).normalize();
        assert!(
            (direction - expected).length() < 1e-4,
            "dirección {direction:?} != {expected:?}"
        );
    }
}
