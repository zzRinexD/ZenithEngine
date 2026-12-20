//! Física del motor: Rapier 3D detrás de una fachada propia.
//!
//! Este crate no expone tipos de `rapier3d`, igual que `gn-scene` no
//! expone los de hecs (D44). El editor construye una [`PhysicsSimulation`]
//! a partir de la instantánea del Modo Play, le pasa los `Collider` y
//! `Physics` de cada entidad, la avanza a paso fijo (1/60 s) y devuelve
//! las poses resultantes a los `Transform` del mundo efímero; al parar el
//! Modo Play la simulación se destruye entera.
//!
//! Reglas de tamaño: la forma de un collider es UNITARIA (cubo 1x1x1,
//! esfera de diámetro 1, cápsula de diámetro 1) y el tamaño real sale de
//! multiplicarla por la escala del Transform, sin campos redundantes.

use std::collections::HashMap;

use gn_math::{Mat4, Quat, Vec3};
use gn_scene::{BodyType, ColliderShape, Entity, World};
use rapier3d::prelude::{
    ColliderBuilder, LockedAxes, PhysicsWorld, Pose, RigidBodyBuilder, RigidBodyHandle,
};

/// Gravedad del mundo físico (m/s²), hacia abajo.
pub const GRAVITY: Vec3 = Vec3::new(0.0, -9.81, 0.0);

/// Paso fijo de la simulación: el mismo del bucle del Modo Play.
pub const FIXED_STEP: f32 = 1.0 / 60.0;

/// Malla de colisión en CPU de una entidad (vértices y triángulos de su
/// componente Mesh), para los colliders de forma Malla. El anfitrión la
/// prepara con las cachés que ya tiene (primitivas de `gn-rhi` o glTF
/// cargado con `gn-assets`); aquí solo entra como datos.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CollisionMesh {
    pub vertices: Vec<[f32; 3]>,
    pub indices: Vec<[u32; 3]>,
}

/// Simulación física del Modo Play: cuerpo y collider por entidad sobre un
/// `PhysicsWorld` de Rapier. Se construye de una instantánea y se
/// destruye al parar.
pub struct PhysicsSimulation {
    world: PhysicsWorld,
    /// Cuerpo de cada entidad, para devolver su pose al Transform.
    bodies: HashMap<Entity, RigidBodyHandle>,
}

/// Convierte un vector del motor al tipo de Rapier (glam distinto: por
/// arrays, sin depender de la versión).
fn to_rapier_vec(vector: Vec3) -> rapier3d::prelude::Vector {
    rapier3d::prelude::Vector::from_array(vector.to_array())
}

fn to_rapier_rotation(rotation: Quat) -> rapier3d::prelude::Rotation {
    rapier3d::prelude::Rotation::from_array(rotation.to_array())
}

fn from_rapier_vec(vector: rapier3d::prelude::Vector) -> Vec3 {
    Vec3::from_array(vector.to_array())
}

fn from_rapier_rotation(rotation: rapier3d::prelude::Rotation) -> Quat {
    Quat::from_array(rotation.to_array())
}

/// Puntos de una esfera unitaria (diámetro 1) escalada por `half`: la
/// envolvente convexa de esos puntos aproxima un elipsoide (Rapier no
/// tiene esfera escalable no uniforme).
fn ellipsoid_points(half: Vec3) -> Vec<rapier3d::prelude::Vector> {
    let base = [
        Vec3::X,
        Vec3::NEG_X,
        Vec3::Y,
        Vec3::NEG_Y,
        Vec3::Z,
        Vec3::NEG_Z,
        Vec3::new(1.0, 1.0, 1.0).normalize(),
        Vec3::new(-1.0, 1.0, 1.0).normalize(),
        Vec3::new(1.0, -1.0, 1.0).normalize(),
        Vec3::new(1.0, 1.0, -1.0).normalize(),
        Vec3::new(-1.0, -1.0, 1.0).normalize(),
        Vec3::new(-1.0, -1.0, -1.0).normalize(),
        Vec3::new(1.0, -1.0, -1.0).normalize(),
        Vec3::new(-1.0, 1.0, -1.0).normalize(),
    ];
    base.iter()
        .map(|point| to_rapier_vec(*point * half))
        .collect()
}

/// Collider de Rapier para un `Collider` del motor con la escala global
/// del Transform aplicada, y la malla de colisión si la forma es Malla.
/// Devuelve `None` si una malla no da ninguna forma válida.
fn collider_builder(
    collider: gn_scene::Collider,
    scale: Vec3,
    mesh: Option<&CollisionMesh>,
) -> Option<ColliderBuilder> {
    let scale = Vec3::new(
        scale.x.abs().max(1e-4),
        scale.y.abs().max(1e-4),
        scale.z.abs().max(1e-4),
    );
    let shape = match collider.shape {
        ColliderShape::Box => ColliderBuilder::cuboid(0.5 * scale.x, 0.5 * scale.y, 0.5 * scale.z),
        ColliderShape::Sphere => {
            // Uniforme: esfera exacta. Por ejes: elipsoide por envolvente.
            if (scale.x - scale.y).abs() < 1e-4 && (scale.x - scale.z).abs() < 1e-4 {
                ColliderBuilder::ball(0.5 * scale.x)
            } else {
                ColliderBuilder::convex_hull(&ellipsoid_points(0.5 * scale))?
            }
        }
        ColliderShape::Capsule => {
            let radius = 0.5 * scale.x.max(scale.z);
            let half_height = (0.5 * scale.y - radius).max(0.0);
            ColliderBuilder::capsule_y(half_height, radius)
        }
        ColliderShape::Mesh => {
            let mesh = mesh?;
            if mesh.vertices.is_empty() {
                // Sin datos de malla: caja unitaria escalada (la entidad
                // tiene el componente Mesh pero no una malla resoluble).
                ColliderBuilder::cuboid(0.5 * scale.x, 0.5 * scale.y, 0.5 * scale.z)
            } else {
                let vertices: Vec<rapier3d::prelude::Vector> = mesh
                    .vertices
                    .iter()
                    .map(|vertex| to_rapier_vec(Vec3::from(*vertex) * scale))
                    .collect();
                if mesh.indices.is_empty() {
                    ColliderBuilder::convex_hull(&vertices)?
                } else {
                    ColliderBuilder::trimesh(vertices, mesh.indices.clone()).ok()?
                }
            }
        }
    };
    Some(
        shape
            .friction(collider.friction.max(0.0))
            .restitution(collider.restitution.clamp(0.0, 1.0))
            .sensor(collider.is_trigger),
    )
}

impl PhysicsSimulation {
    /// Construye la simulación de una instantánea del mundo: un cuerpo por
    /// entidad con `Collider`, con `Physics` o con ambos. Sin `Physics`
    /// (o con tipo Estático) el cuerpo es fijo; las mallas de colisión
    /// llegan del anfitrión para la forma Malla.
    pub fn from_world(world: &World, meshes: &HashMap<Entity, CollisionMesh>) -> Self {
        let mut physics = PhysicsWorld::new();
        physics.gravity = to_rapier_vec(GRAVITY);
        physics.integration_parameters.dt = FIXED_STEP;
        let mut bodies = HashMap::new();
        for entity in world.entities() {
            if world.transform_of(entity).is_none() {
                continue;
            }
            let collider = world.collider_of(entity);
            let body = world.physics_of(entity);
            if collider.is_none() && body.is_none() {
                continue;
            }
            let global = world
                .global_transform_of(entity)
                .unwrap_or_else(|| world.transform_of(entity).unwrap_or_default().matrix());
            let (scale, rotation, translation) = global.to_scale_rotation_translation();
            let mut builder = match body.map(|body| body.body_type) {
                None | Some(BodyType::Static) => RigidBodyBuilder::fixed(),
                Some(BodyType::Dynamic) => RigidBodyBuilder::dynamic(),
                Some(BodyType::Kinematic) => RigidBodyBuilder::kinematic_position_based(),
            }
            .pose(Pose::from_parts(
                to_rapier_vec(translation),
                to_rapier_rotation(rotation),
            ));
            if let Some(body) = body {
                builder = builder
                    .gravity_scale(if body.use_gravity { 1.0 } else { 0.0 })
                    // No empujable = máxima dominancia en los contactos:
                    // los demás cuerpos no lo desplazan.
                    .dominance_group(if body.pushable { 0 } else { 127 });
                let mut locked = LockedAxes::empty();
                if body.freeze_rotation[0] {
                    locked |= LockedAxes::ROTATION_LOCKED_X;
                }
                if body.freeze_rotation[1] {
                    locked |= LockedAxes::ROTATION_LOCKED_Y;
                }
                if body.freeze_rotation[2] {
                    locked |= LockedAxes::ROTATION_LOCKED_Z;
                }
                builder = builder.locked_axes(locked);
            }
            let handle = match collider {
                Some(collider) => {
                    let Some(mut collider_builder) =
                        collider_builder(collider, scale, meshes.get(&entity))
                    else {
                        continue;
                    };
                    if let Some(body) = body {
                        collider_builder = collider_builder.mass(body.mass.max(0.01));
                    }
                    let (handle, _) = physics.insert(builder, collider_builder);
                    handle
                }
                None => {
                    // Sin collider, Rapier derivaría la masa de los colliders
                    // adjuntos (0 sin ninguno) y la gravedad no movería el
                    // cuerpo: la masa del componente Physics se aporta al
                    // propio RigidBody para que caiga y acepte impulsos.
                    if let Some(body) = body {
                        builder = builder.additional_mass(body.mass.max(0.01));
                    }
                    physics.insert_body(builder)
                }
            };
            bodies.insert(entity, handle);
        }
        Self {
            world: physics,
            bodies,
        }
    }

    /// ¿Hay algo que simular? (sin cuerpos el paso no hace nada)
    pub fn is_empty(&self) -> bool {
        self.bodies.is_empty()
    }

    /// Entidades con cuerpo en la simulación.
    pub fn entities(&self) -> Vec<Entity> {
        self.bodies.keys().copied().collect()
    }

    /// Pose actual (posición y rotación) del cuerpo de `entity` en la
    /// simulación, si tiene: lectura para el anfitrión y los tests.
    pub fn body_pose(&self, entity: Entity) -> Option<(Vec3, Quat)> {
        let body = self.world.bodies.get(*self.bodies.get(&entity)?)?;
        let pose = body.position();
        Some((
            from_rapier_vec(pose.translation),
            from_rapier_rotation(pose.rotation),
        ))
    }

    /// Un paso fijo de 1/60 s:
    /// 1. los cuerpos cinemáticos toman la pose actual del Transform,
    /// 2. Rapier avanza la simulación con `dt`,
    /// 3. las poses de los cuerpos dinámicos vuelven a los Transform
    ///    locales (y se propaga la jerarquía si algo se movió).
    pub fn step(&mut self, world: &mut World, dt: f32) {
        self.world.integration_parameters.dt = dt.clamp(1e-4, 0.1);
        // 1. Cinemáticos: la escena manda. Se usa la pose GLOBAL (los
        // cuerpos viven en espacio mundo, sin importar su padre).
        for (entity, handle) in &self.bodies {
            let Some(body) = self.world.bodies.get(*handle) else {
                continue;
            };
            if !body.is_kinematic() {
                continue;
            }
            let Some(global) = world.global_transform_of(*entity) else {
                continue;
            };
            let (_, rotation, translation) = global.to_scale_rotation_translation();
            if let Some(body) = self.world.bodies.get_mut(*handle) {
                body.set_next_kinematic_position(Pose::from_parts(
                    to_rapier_vec(translation),
                    to_rapier_rotation(rotation),
                ));
            }
        }
        // 2. Paso de la simulación.
        self.world.step();
        // 3. Dinámicos: la simulación manda; se escribe la pose de vuelta
        // al Transform LOCAL conservando la escala de la entidad.
        let mut moved = false;
        for (entity, handle) in &self.bodies {
            let Some(body) = self.world.bodies.get(*handle) else {
                continue;
            };
            if !body.is_dynamic() {
                continue;
            }
            let pose = *body.position();
            let Some(local) = world.transform_of(*entity) else {
                continue;
            };
            let current_global = world.global_transform_of(*entity).unwrap_or(local.matrix());
            let new_global = Mat4::from_rotation_translation(
                from_rapier_rotation(pose.rotation),
                from_rapier_vec(pose.translation),
            );
            // local * global⁻¹ * global_nueva: la misma cuenta para una
            // raíz (local == global) y para un hijo (conserva el padre).
            let new_local = local.matrix() * current_global.inverse() * new_global;
            let (_, rotation, translation) = new_local.to_scale_rotation_translation();
            let updated = gn_scene::Transform {
                translation,
                rotation,
                scale: local.scale,
            };
            if (updated.translation - local.translation).length() > 1e-5
                || (updated.rotation.dot(local.rotation).abs() - 1.0).abs() > 1e-5
            {
                moved = true;
                let _ = world.insert_transform(*entity, updated);
            }
        }
        if moved {
            world.propagate();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gn_scene::{Collider, Physics, Transform};

    /// Suelo estático de 10x0.2x10 (superficie en y=0.1) y un cubo dinámico
    /// que cae desde y=3.
    fn world_with_floor_and_falling_cube() -> (World, Entity) {
        let mut world = World::new();
        let floor = world.spawn();
        world
            .insert(
                floor,
                Transform {
                    scale: Vec3::new(10.0, 0.2, 10.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world.insert(floor, Collider::default()).unwrap();
        let cube = world.spawn();
        world
            .insert(
                cube,
                Transform {
                    translation: Vec3::new(0.0, 3.0, 0.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world.insert(cube, Collider::default()).unwrap();
        world.insert(cube, Physics::default()).unwrap();
        world.propagate();
        (world, cube)
    }

    #[test]
    fn a_dynamic_box_falls_and_rests_on_the_static_floor() {
        let (mut world, cube) = world_with_floor_and_falling_cube();
        let mut simulation = PhysicsSimulation::from_world(&world, &HashMap::new());
        assert!(!simulation.is_empty());
        for _ in 0..240 {
            simulation.step(&mut world, FIXED_STEP);
        }
        let y = world.transform_of(cube).unwrap().translation.y;
        // Suelo de 0.2 de grosor: superficie en y=0.1; medio cubo = 0.5.
        assert!(
            (y - 0.6).abs() < 0.15,
            "el cubo descansa sobre el suelo (y esperado ~0.6): {y}"
        );
    }

    #[test]
    fn a_trigger_does_not_block_the_fall() {
        let (mut world, cube) = world_with_floor_and_falling_cube();
        // El único collider estático pasa a ser disparador.
        let floor = world
            .entities()
            .into_iter()
            .find(|entity| world.physics_of(*entity).is_none())
            .expect("suelo");
        world
            .insert(
                floor,
                Collider {
                    is_trigger: true,
                    ..Default::default()
                },
            )
            .unwrap();
        let mut simulation = PhysicsSimulation::from_world(&world, &HashMap::new());
        for _ in 0..120 {
            simulation.step(&mut world, FIXED_STEP);
        }
        let y = world.transform_of(cube).unwrap().translation.y;
        assert!(y < 0.0, "un disparador no frena la caída: {y}");
    }

    #[test]
    fn without_gravity_the_body_stays_in_the_air() {
        let (mut world, cube) = world_with_floor_and_falling_cube();
        world
            .insert(
                cube,
                Physics {
                    use_gravity: false,
                    ..Default::default()
                },
            )
            .unwrap();
        let mut simulation = PhysicsSimulation::from_world(&world, &HashMap::new());
        for _ in 0..60 {
            simulation.step(&mut world, FIXED_STEP);
        }
        let y = world.transform_of(cube).unwrap().translation.y;
        assert!((y - 3.0).abs() < 0.05, "sin gravedad no cae: {y}");
    }

    #[test]
    fn frozen_rotation_keeps_the_initial_orientation() {
        let (mut world, cube) = world_with_floor_and_falling_cube();
        let tilt = Quat::from_rotation_x(0.7);
        let transform = Transform {
            translation: Vec3::new(0.0, 3.0, 0.0),
            rotation: tilt,
            ..Default::default()
        };
        world.insert_transform(cube, transform).unwrap();
        world
            .insert(
                cube,
                Physics {
                    freeze_rotation: [true, true, true],
                    ..Default::default()
                },
            )
            .unwrap();
        let mut simulation = PhysicsSimulation::from_world(&world, &HashMap::new());
        for _ in 0..180 {
            simulation.step(&mut world, FIXED_STEP);
        }
        let after = world.transform_of(cube).unwrap();
        assert!(
            after.rotation.dot(tilt).abs() > 0.9999,
            "la rotación congelada no cambia: {:?} vs {tilt:?}",
            after.rotation
        );
    }

    #[test]
    fn kinematic_body_follows_the_world_transform() {
        let mut world = World::new();
        let platform = world.spawn();
        world
            .insert(
                platform,
                Transform {
                    translation: Vec3::new(0.0, 0.0, 0.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world.insert(platform, Collider::default()).unwrap();
        world
            .insert(
                platform,
                Physics {
                    body_type: BodyType::Kinematic,
                    ..Default::default()
                },
            )
            .unwrap();
        world.propagate();
        let mut simulation = PhysicsSimulation::from_world(&world, &HashMap::new());
        world
            .insert_transform(
                platform,
                Transform {
                    translation: Vec3::new(1.0, 2.0, 3.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world.propagate();
        simulation.step(&mut world, FIXED_STEP);
        // Tras un paso, el cuerpo cinemático está en la pose nueva.
        let (translation, _) = simulation.body_pose(platform).expect("cuerpo");
        assert!(
            (translation - Vec3::new(1.0, 2.0, 3.0)).length() < 1e-3,
            "el cinemático sigue al Transform: {translation:?}"
        );
    }

    #[test]
    fn entities_without_physics_or_collider_are_not_simulated() {
        let mut world = World::new();
        let plain = world.spawn();
        world.insert(plain, Transform::default()).unwrap();
        let simulation = PhysicsSimulation::from_world(&world, &HashMap::new());
        assert!(simulation.is_empty());
        assert!(simulation.body_pose(plain).is_none());
    }

    /// Physics sin Collider es independiente: el cuerpo existe con su masa y
    /// la gravedad lo mueve (sin colliders adjuntos Rapier derivaría masa 0).
    #[test]
    fn a_physics_without_collider_falls_by_gravity() {
        let mut world = World::new();
        let ghost = world.spawn();
        world
            .insert(
                ghost,
                Transform {
                    translation: Vec3::new(0.0, 3.0, 0.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world.insert(ghost, Physics::default()).unwrap();
        world.propagate();
        let mut simulation = PhysicsSimulation::from_world(&world, &HashMap::new());
        assert_eq!(simulation.entities(), vec![ghost]);
        for _ in 0..30 {
            simulation.step(&mut world, FIXED_STEP);
        }
        let y = world.transform_of(ghost).unwrap().translation.y;
        assert!(
            y < 2.5,
            "un cuerpo con Physics y sin Collider cae por gravedad: y={y}"
        );
    }
}

#[cfg(test)]
mod mesh_tests {
    use super::*;
    use gn_scene::{Collider, ColliderShape, Physics, Transform};

    /// Vértices y 12 triángulos de un cubo unitario centrado en el origen.
    fn unit_cube_mesh() -> CollisionMesh {
        let mut vertices = Vec::new();
        for x in [-0.5f32, 0.5] {
            for y in [-0.5f32, 0.5] {
                for z in [-0.5f32, 0.5] {
                    vertices.push([x, y, z]);
                }
            }
        }
        // Índices de las caras del cubo (orden no importa para el test).
        let indices = vec![
            [0, 1, 3],
            [0, 3, 2],
            [4, 6, 7],
            [4, 7, 5],
            [0, 4, 5],
            [0, 5, 1],
            [2, 3, 7],
            [2, 7, 6],
            [0, 2, 6],
            [0, 6, 4],
            [1, 5, 7],
            [1, 7, 3],
        ];
        CollisionMesh { vertices, indices }
    }

    fn world_with_floor_and_mesh_cube() -> (World, Entity) {
        let mut world = World::new();
        let floor = world.spawn();
        world
            .insert(
                floor,
                Transform {
                    scale: Vec3::new(10.0, 0.2, 10.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world.insert(floor, Collider::default()).unwrap();
        let cube = world.spawn();
        world
            .insert(
                cube,
                Transform {
                    translation: Vec3::new(0.0, 3.0, 0.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world
            .insert(
                cube,
                Collider {
                    shape: ColliderShape::Mesh,
                    ..Default::default()
                },
            )
            .unwrap();
        world.insert(cube, Physics::default()).unwrap();
        world.propagate();
        (world, cube)
    }

    #[test]
    fn a_mesh_collider_with_indices_rests_on_the_floor() {
        let (mut world, cube) = world_with_floor_and_mesh_cube();
        let mut meshes = HashMap::new();
        meshes.insert(cube, unit_cube_mesh());
        let mut simulation = PhysicsSimulation::from_world(&world, &meshes);
        for _ in 0..240 {
            simulation.step(&mut world, FIXED_STEP);
        }
        let y = world.transform_of(cube).unwrap().translation.y;
        assert!(
            (y - 0.6).abs() < 0.2,
            "el cubo-malla descansa sobre el suelo: {y}"
        );
    }

    #[test]
    fn a_mesh_collider_without_indices_is_a_convex_hull() {
        let (mut world, cube) = world_with_floor_and_mesh_cube();
        let mut mesh = unit_cube_mesh();
        mesh.indices.clear();
        let mut meshes = HashMap::new();
        meshes.insert(cube, mesh);
        let mut simulation = PhysicsSimulation::from_world(&world, &meshes);
        for _ in 0..240 {
            simulation.step(&mut world, FIXED_STEP);
        }
        let y = world.transform_of(cube).unwrap().translation.y;
        assert!((y - 0.6).abs() < 0.2, "la envolvente convexa descansa: {y}");
    }
}
