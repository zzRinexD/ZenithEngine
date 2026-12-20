//! Escena de demostración del editor (etapa 1, D80) y escena inicial de
//! todo proyecto nuevo: un plano en el suelo, dos cubos, la luz
//! direccional y la cámara principal. El mundo vive en memoria y lo
//! construye esta función pura sobre handles que quien llama subió al
//! renderer; guardar/cargar vive en `scene_io` y en `gn-scene::SceneFile`.

use gn_core::{
    Camera,
    store::{Handle, MaterialTag, MeshTag},
};
use gn_i18n::{I18n, TextKey};
use gn_math::Vec3;
use gn_scene::{
    CameraComponent, Collider, ColliderShape, DirectionalLight, Entity, MeshRenderer, MeshSource,
    Name, Physics, Transform, World,
};

/// Entidades de la escena demo, para referenciarlas desde la Jerarquía.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DemoEntities {
    pub plane: Entity,
    pub cube: Entity,
    pub cube2: Entity,
    pub light: Entity,
    pub camera: Entity,
}

/// Cámara inicial del viewport: la misma pose por defecto que `gn-app`.
/// Es la cámara del editor (navegación), distinta de la entidad cámara
/// de la escena.
pub fn demo_camera() -> Camera {
    Camera::new(Vec3::new(0.0, 2.0, 6.0), 0.0, -0.3)
}

/// Construye la escena por defecto, exactamente con estas cinco
/// entidades: Plano, Cubo 1, Cubo 2, Luz direccional y Cámara. Los
/// nombres visibles salen de `gn-i18n` (son datos de la escena, pero el
/// editor no escribe literales visibles, D66).
pub fn build_demo_scene(
    i18n: I18n,
    plane_mesh: Handle<MeshTag>,
    cube_mesh: Handle<MeshTag>,
    material: Handle<MaterialTag>,
) -> (World, DemoEntities) {
    let mut world = World::new();

    // 1. Plano en el origen, como suelo: Collider de forma Plano (quad
    // acotado con normal +Y y sin grosor útil) y sin Physics. Su tamaño
    // métrico va en el propio Collider (10x10 m); la malla del plano es
    // UNITARIA (1x1 en gn-rhi) y la escala de la entidad es solo su
    // referencia visual. La rejilla del mundo vive en Y=-0.1.
    let plane = world.spawn();
    world
        .insert(plane, Name(i18n.t(TextKey::DemoPlane).to_string()))
        .ok();
    world
        .insert(
            plane,
            Transform {
                scale: Vec3::new(10.0, 0.2, 10.0),
                ..Default::default()
            },
        )
        .ok();
    world
        .insert(
            plane,
            Collider {
                shape: ColliderShape::Plane,
                // Tamaño métrico del suelo: 10x10 m, el mismo que su
                // referencia visual (la escala de la entidad no cuenta).
                scale: Vec3::new(10.0, 1.0, 10.0),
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

    // 2. Cubo 1 apoyado sobre el plano (media altura).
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
    world.insert(cube, Collider::default()).ok();
    world.insert(cube, Physics::default()).ok();
    world
        .insert(
            cube,
            MeshRenderer {
                mesh: cube_mesh.clone(),
                material: material.clone(),
            },
        )
        .ok();
    world.insert(cube, MeshSource::Cube).ok();

    // 3. Cubo 2 al lado del primero, elevado para que al pulsar Play caiga
    // y choque con el suelo al instante.
    let cube2 = world.spawn();
    world
        .insert(cube2, Name(i18n.t(TextKey::DemoCubeSecond).to_string()))
        .ok();
    world
        .insert(
            cube2,
            Transform {
                translation: Vec3::new(2.0, 3.0, -1.0),
                ..Default::default()
            },
        )
        .ok();
    world.insert(cube2, Collider::default()).ok();
    world.insert(cube2, Physics::default()).ok();
    world
        .insert(
            cube2,
            MeshRenderer {
                mesh: cube_mesh,
                material: material.clone(),
            },
        )
        .ok();
    world.insert(cube2, MeshSource::Cube).ok();

    // 4. Luz direccional en el origen. La dirección de propagación es
    // izquierda (-X), abajo (-Y) y hacia la cámara (+Z), a 45° de
    // elevación: así las sombras caen hacia la izquierda y el frente
    // (hacia la cámara), no alejándose. Se construye la dirección y de
    // ella la rotación de la entidad (el Inspector mostrará sus
    // propios ángulos YXZ).
    let light = world.spawn();
    world
        .insert(light, Name(i18n.t(TextKey::DemoLight).to_string()))
        .ok();
    let sun_dir = Vec3::new(-0.5, -std::f32::consts::FRAC_1_SQRT_2, 0.5);
    world
        .insert(
            light,
            Transform {
                translation: Vec3::ZERO,
                rotation: gn_math::light_rotation_from_dir(sun_dir)
                    .unwrap_or(gn_math::Quat::IDENTITY),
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

    // 5. Cámara principal: el valor por defecto ya es perspectiva de 60°
    // con near 0.1 y far 1000; solo se marca como principal. Se coloca
    // en (0, 5, 15) mirando al centro de la escena (0, 0.5, 0): el pitch
    // y el yaw salen de esa mirada en el formato YXZ del motor.
    let camera = world.spawn();
    world
        .insert(camera, Name(i18n.t(TextKey::DemoCamera).to_string()))
        .ok();
    let camera_position = Vec3::new(0.0, 5.0, 15.0);
    let look = (Vec3::new(0.0, 0.5, 0.0) - camera_position).normalize();
    let pitch = look.y.clamp(-1.0, 1.0).asin().to_degrees();
    let yaw = (-look.x).atan2(-look.z).to_degrees();
    world
        .insert(
            camera,
            Transform {
                translation: camera_position,
                rotation: crate::inspector::quat_from_degrees([pitch, yaw, 0.0]),
                ..Default::default()
            },
        )
        .ok();
    world
        .insert(
            camera,
            CameraComponent {
                is_main: true,
                ..Default::default()
            },
        )
        .ok();

    world.propagate();
    (
        world,
        DemoEntities {
            plane,
            cube,
            cube2,
            light,
            camera,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use gn_scene::CameraProjection;

    #[test]
    fn demo_scene_has_the_five_default_entities() {
        let i18n = I18n::spanish();
        let stale_mesh: Handle<MeshTag> = Handle::stale(0, 0);
        let stale_material: Handle<MaterialTag> = Handle::stale(0, 0);
        let (world, entities) =
            build_demo_scene(i18n, stale_mesh.clone(), stale_mesh, stale_material);

        assert_eq!(world.len(), 5, "la escena por defecto tiene 5 entidades");
        assert_eq!(world.name_of(entities.plane).as_deref(), Some("Plano"));
        assert_eq!(world.name_of(entities.cube).as_deref(), Some("Cubo 1"));
        assert_eq!(world.name_of(entities.cube2).as_deref(), Some("Cubo 2"));
        assert_eq!(
            world.name_of(entities.light).as_deref(),
            Some("Luz direccional")
        );
        assert_eq!(world.name_of(entities.camera).as_deref(), Some("Cámara"));
    }

    #[test]
    fn demo_scene_transforms_are_the_specified_ones() {
        let i18n = I18n::spanish();
        let stale_mesh: Handle<MeshTag> = Handle::stale(0, 0);
        let stale_material: Handle<MaterialTag> = Handle::stale(0, 0);
        let (world, entities) =
            build_demo_scene(i18n, stale_mesh.clone(), stale_mesh, stale_material);
        let local = |entity| world.transform_of(entity).expect("transform");

        // Plano en el origen, sin rotación, con la escala estándar del
        // plano (10x10 de suelo, 0.2 de grosor) y Collider de caja.
        let plane = local(entities.plane);
        assert_eq!(plane.translation, Vec3::ZERO);
        assert_eq!(plane.rotation, gn_math::Quat::IDENTITY);
        assert_eq!(plane.scale, Vec3::new(10.0, 0.2, 10.0));
        assert_eq!(
            world.collider_of(entities.plane),
            Some(gn_scene::Collider {
                shape: gn_scene::ColliderShape::Plane,
                scale: Vec3::new(10.0, 1.0, 10.0),
                ..Default::default()
            }),
            "el plano es un suelo finito de 10x10 m"
        );
        assert!(
            world.physics_of(entities.plane).is_none(),
            "el plano es suelo estático fijo: Collider sin Physics"
        );

        // Cubos apoyados sobre el plano, uno al lado del otro; el segundo
        // elevado para caer al pulsar Play. Ambos con Collider y Physics
        // dinámico.
        assert_eq!(local(entities.cube).translation, Vec3::new(0.0, 0.5, 0.0));
        assert_eq!(local(entities.cube2).translation, Vec3::new(2.0, 3.0, -1.0));
        for cube in [entities.cube, entities.cube2] {
            let transform = local(cube);
            assert_eq!(transform.rotation, gn_math::Quat::IDENTITY);
            assert_eq!(transform.scale, Vec3::ONE);
            assert_eq!(
                world.mesh_source_of(cube),
                Some(MeshSource::Cube),
                "el cubo tiene malla de cubo"
            );
            assert!(world.collider_of(cube).is_some(), "el cubo tiene Collider");
            assert_eq!(
                world.physics_of(cube).map(|physics| physics.body_type),
                Some(gn_scene::BodyType::Dynamic),
                "el cubo es un cuerpo dinámico"
            );
        }

        // Luz en el origen, apuntando como un sol de 45° de elevación y
        // azimut 225 (el Euler pedido en la convención de los editores).
        let light = local(entities.light);
        assert_eq!(light.translation, Vec3::ZERO);
        let light_data = world.directional_light().expect("luz direccional");
        let direction = Vec3::from(light_data.direction);
        let expected_sun = Vec3::new(-0.5, -std::f32::consts::FRAC_1_SQRT_2, 0.5);
        assert!(
            (direction - expected_sun).length() < 1e-4,
            "dirección de la luz {direction:?} != {expected_sun:?}"
        );

        // Cámara principal con la pose pedida y la configuración por
        // defecto (perspectiva 60°, near 0.1, far 1000).
        let camera_transform = local(entities.camera);
        assert_eq!(camera_transform.translation, Vec3::new(0.0, 5.0, 15.0));
        let forward = camera_transform.rotation * gn_math::Vec3::NEG_Z;
        let to_center = (Vec3::new(0.0, 0.5, 0.0) - camera_transform.translation).normalize();
        assert!(
            (forward - to_center).length() < 1e-3,
            "la cámara debe mirar al centro de la escena: {forward:?} vs {to_center:?}"
        );
        let camera = world.camera_of(entities.camera).expect("componente cámara");
        assert!(camera.is_main, "marcada como principal");
        assert_eq!(
            camera.projection,
            CameraProjection::Perspective { fov_degrees: 60.0 }
        );
        assert!((camera.near - 0.1).abs() < 1e-6);
        assert!((camera.far - 1000.0).abs() < 1e-6);
        assert_eq!(world.active_camera(), Some(entities.camera));
    }

    #[test]
    fn demo_light_points_where_its_rotation_says() {
        // La dirección de la luz es el -Z global de su Transform.
        let i18n = I18n::spanish();
        let stale: Handle<MeshTag> = Handle::stale(0, 0);
        let (world, entities) = build_demo_scene(
            i18n,
            stale.clone(),
            stale,
            Handle::<MaterialTag>::stale(0, 0),
        );
        let rotation = world
            .transform_of(entities.light)
            .expect("transform de la luz")
            .rotation;
        let light = world.directional_light().expect("luz de la demo");
        let direction = Vec3::from(light.direction);
        let expected = (rotation * gn_math::Vec3::NEG_Z).normalize();
        assert!(
            (direction - expected).length() < 1e-4,
            "dirección {direction:?} != {expected:?}"
        );
    }
}
