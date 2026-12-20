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

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use gn_math::{Mat4, Quat, Vec3};
use gn_scene::{BodyType, Collider, ColliderShape, Entity, World};
use rapier3d::prelude::{
    ActiveEvents, ColliderBuilder, ColliderHandle, ColliderSet, ContactPair, EventHandler,
    LockedAxes, PhysicsWorld, Pose, Real, RigidBodyBuilder, RigidBodyHandle, RigidBodySet,
    SoftBodySet, SoftBodyTearEvent,
};

/// Gravedad del mundo físico (m/s²), hacia abajo.
pub const GRAVITY: Vec3 = Vec3::new(0.0, -9.81, 0.0);

/// Grosor de la losa que representa un `Collider` de forma Plano en
/// Rapier (metros). La cara superior queda en Y=0 local, así que el sólido
/// ocupa 1 m hacia abajo: espesor de sobra para que ningún cuerpo lo
/// atraviese bajo presión.
pub const PLANE_THICKNESS: f32 = 1.0;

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
    /// Collider de cada entidad (lectura de su AABB y futuras consultas).
    colliders: HashMap<Entity, rapier3d::prelude::ColliderHandle>,
    /// Contactos y disparadores empezados en el último paso, pendientes de
    /// que el anfitrión los reparta a los scripts.
    collision_events: Vec<CollisionEvent>,
    /// Entidades Dynamic no empujables con gravedad: caen, se les anula el
    /// impulso lateral/ascendente y al aterrizar pasan a cuerpo fijo.
    non_pushable: HashSet<Entity>,
    /// No empujables que ahora mismo están fijados por el motor (aterrizados
    /// o sin gravedad): se restauran a Dynamic si un script los mueve o si
    /// pierden el apoyo inferior.
    fixed_by_engine: HashSet<Entity>,
    /// Entidades movidas por un script en el paso siguiente
    /// (`set_velocity`/`apply_impulse`): no se les congela ni se les anula
    /// la velocidad.
    script_driven: HashSet<Entity>,
    /// Entidades que un script ha movido explícitamente alguna vez
    /// (`set_velocity`/`apply_impulse`): nunca se congelan al aterrizar, para
    /// no saltar entre Fixed y Dynamic bajo el control del script.
    script_owned: HashSet<Entity>,
    /// Entidades que pidieron desde script velocidad o impulso vertical en
    /// el paso siguiente: ahí el aumento de vy es legítimo.
    script_vertical: HashSet<Entity>,
}

/// Tipo de aviso de colisión: contacto sólido o solapamiento de disparador.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollisionKind {
    /// Contacto sólido entre dos colliders.
    Contact,
    /// Solapamiento con un collider marcado como disparador.
    Trigger,
}

/// Un contacto o disparador que empezó en el último paso, entre dos
/// entidades del mundo (en el orden interno de Rapier).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CollisionEvent {
    pub a: Entity,
    pub b: Entity,
    pub kind: CollisionKind,
}

/// Colector de eventos de Rapier: guarda los `Started` crudos con sus
/// handles de collider; el paso los traduce a entidades.
#[derive(Default)]
struct CollisionCollector {
    events: Mutex<Vec<(ColliderHandle, ColliderHandle, bool)>>,
}

impl CollisionCollector {
    fn take(&self) -> Vec<(ColliderHandle, ColliderHandle, bool)> {
        std::mem::take(&mut self.events.lock().unwrap_or_else(|poison| {
            // Un pánico anterior no puede perder los eventos ya recogidos.
            let mut guard = poison.into_inner();
            guard.clear();
            guard
        }))
    }
}

impl EventHandler for CollisionCollector {
    fn handle_collision_event(
        &self,
        _bodies: &RigidBodySet,
        _colliders: &ColliderSet,
        event: rapier3d::prelude::CollisionEvent,
        _contact_pair: Option<&ContactPair>,
    ) {
        if let rapier3d::prelude::CollisionEvent::Started(first, second, flags) = event {
            let is_sensor = flags.contains(rapier3d::prelude::CollisionEventFlags::SENSOR);
            if let Ok(mut events) = self.events.lock() {
                events.push((first, second, is_sensor));
            }
        }
    }

    fn handle_contact_force_event(
        &self,
        _dt: Real,
        _bodies: &RigidBodySet,
        _colliders: &ColliderSet,
        _contact_pair: &ContactPair,
        _total_force_magnitude: Real,
    ) {
    }

    fn handle_soft_body_tear_event(&self, _soft_bodies: &SoftBodySet, _event: &SoftBodyTearEvent) {}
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
            // Las mismas proporciones que la primitiva visual de gn-rhi
            // (`capsule_mesh(0.25, 0.25, ...)`): radio 0.25 y semialtura de
            // cilindro 0.25 con escala 1 → 0.5 de ancho y 1.0 de alto. El
            // radio usa el mayor de X/Z (Rapier solo tiene cápsula
            // circular); antes se usaba 0.5 y la altura se comía el radio,
            // quedando una esfera ancha y achatada.
            let radius = Collider::CAPSULE_RADIUS * scale.x.max(scale.z);
            let half_height = Collider::CAPSULE_HALF_HEIGHT * scale.y;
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
        ColliderShape::Plane => {
            // Plano finito acotado: losa sólida de 1 m de alto con la
            // superficie superior en Y=0 local y el tamaño métrico (X, Z)
            // del collider. A diferencia de un semiespacio infinito tiene
            // masa finita: funciona en cuerpos estáticos, dinámicos y
            // cinemáticos, y lo que se sale de su borde cae al vacío.
            ColliderBuilder::cuboid(
                0.5 * scale.x.max(1e-3),
                PLANE_THICKNESS * 0.5,
                0.5 * scale.z.max(1e-3),
            )
        }
    };
    Some(
        shape
            .friction(collider.friction.max(0.0))
            .restitution(collider.restitution.clamp(0.0, 1.0))
            .sensor(collider.is_trigger)
            // Contactos y disparadores se reportan al anfitrión (scripts).
            .active_events(ActiveEvents::COLLISION_EVENTS),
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
        // Velocidad máxima de despenetración acotada (por defecto 3.0): un
        // cuerpo que presiona continuamente contra un muro fijo no recibe
        // impulsos explosivos al corregirse la penetración.
        physics
            .integration_parameters
            .normalized_max_corrective_velocity = 2.0;
        // Error lineal permitido explícito (el defecto ya es 0.005): el
        // sesgo de posición no acumula más penetración que esta.
        physics
            .integration_parameters
            .normalized_allowed_linear_error = 0.005;
        let mut bodies = HashMap::new();
        let mut colliders = HashMap::new();
        let mut non_pushable = HashSet::new();
        let mut fixed_by_engine = HashSet::new();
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
            let body_type = body.map(|body| body.body_type).unwrap_or(BodyType::Static);
            // Un no empujable sin gravedad nace directamente fijo: 100%
            // inamovible desde cualquier dirección.
            let fixed_without_gravity = matches!(body_type, BodyType::Dynamic)
                && body.is_some_and(|body| !body.pushable && !body.use_gravity);
            let mut builder = match body_type {
                BodyType::Static => RigidBodyBuilder::fixed(),
                BodyType::Dynamic if fixed_without_gravity => RigidBodyBuilder::fixed(),
                BodyType::Dynamic => RigidBodyBuilder::dynamic(),
                BodyType::Kinematic => RigidBodyBuilder::kinematic_position_based(),
            }
            .pose(Pose::from_parts(
                to_rapier_vec(translation),
                to_rapier_rotation(rotation),
            ));
            if let Some(body) = body {
                builder = builder.gravity_scale(if body.use_gravity { 1.0 } else { 0.0 });
                // Todos los cuerpos con la misma dominancia (0): una
                // dominancia alta en un cuerpo movido por set_velocity hacía
                // que Rapier lo lanzara verticalmente en los choques.
                let non_pushable_dynamic =
                    matches!(body.body_type, BodyType::Dynamic) && !body.pushable;
                if non_pushable_dynamic {
                    if body.use_gravity {
                        non_pushable.insert(entity);
                    } else {
                        fixed_by_engine.insert(entity);
                    }
                }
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
                // No empujable con gravedad: cae en Y pero no se desplaza en
                // horizontal por choques (el solver le da masa inversa 0 en
                // X/Z). Su velocidad puesta desde script sí lo mueve (ver
                // `set_body_velocity`/`apply_impulse`); al aterrizar pasa a
                // cuerpo fijo (ver `step`).
                if non_pushable_dynamic && body.use_gravity {
                    locked |= LockedAxes::TRANSLATION_LOCKED_X | LockedAxes::TRANSLATION_LOCKED_Z;
                }
                builder = builder.locked_axes(locked);
            }
            let handle = match collider {
                Some(collider) => {
                    // Escala métrica de la forma (1.0 = 1 metro): la del
                    // collider, sin la de la entidad (la Malla sí la lleva).
                    let effective_scale = collider.effective_scale(scale);
                    let Some(mut collider_builder) =
                        collider_builder(collider, effective_scale, meshes.get(&entity))
                    else {
                        continue;
                    };
                    // Pose local dentro del cuerpo rígido: el offset va en
                    // metros tal cual (el cuerpo ya lleva la rotación de la
                    // entidad, así que en el mundo se orienta con ella) y la
                    // rotación es la local del collider. La losa del plano
                    // se baja medio grosor para que su superficie quede en
                    // Y=0 del marco del collider.
                    let local_center = match collider.shape {
                        ColliderShape::Plane => {
                            collider.local_rotation() * Vec3::new(0.0, -PLANE_THICKNESS * 0.5, 0.0)
                        }
                        _ => Vec3::ZERO,
                    };
                    collider_builder = collider_builder.position(Pose::from_parts(
                        to_rapier_vec(collider.offset + local_center),
                        to_rapier_rotation(collider.local_rotation()),
                    ));
                    if let Some(body) = body {
                        collider_builder = collider_builder.mass(body.mass.max(0.01));
                    }
                    let (handle, collider_handle) = physics.insert(builder, collider_builder);
                    colliders.insert(entity, collider_handle);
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
            colliders,
            collision_events: Vec::new(),
            non_pushable,
            fixed_by_engine,
            script_driven: HashSet::new(),
            script_owned: HashSet::new(),
            script_vertical: HashSet::new(),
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

    /// Caja envolvente en mundo (mínimo, máximo) del collider de `entity`,
    /// si lo tiene: lectura para el anfitrión y los tests.
    pub fn collider_aabb(&self, entity: Entity) -> Option<(Vec3, Vec3)> {
        let collider = self.world.colliders.get(*self.colliders.get(&entity)?)?;
        let aabb = collider.compute_aabb();
        Some((from_rapier_vec(aabb.mins), from_rapier_vec(aabb.maxs)))
    }

    /// Lleva la pose del cuerpo a la pedida (posición y rotación en mundo).
    /// Solo lo usa el anfitrión cuando un script escribe explícitamente
    /// `entity.position/rotation`: es el único camino Transform -> cuerpo
    /// dinámico, nunca una sincronización por frame.
    pub fn set_body_pose(&mut self, entity: Entity, translation: Vec3, rotation: Quat) {
        let Some(handle) = self.bodies.get(&entity).copied() else {
            return;
        };
        if let Some(body) = self.world.bodies.get_mut(handle) {
            body.set_position(
                Pose::from_parts(to_rapier_vec(translation), to_rapier_rotation(rotation)),
                true,
            );
        }
    }

    /// Velocidad lineal actual del cuerpo de `entity`, si tiene.
    pub fn body_velocity(&self, entity: Entity) -> Option<Vec3> {
        let body = self.world.bodies.get(*self.bodies.get(&entity)?)?;
        Some(from_rapier_vec(body.linvel()))
    }

    /// Fija la velocidad lineal del cuerpo (la API `physics.set_velocity`).
    pub fn set_body_velocity(&mut self, entity: Entity, velocity: Vec3) {
        let Some(handle) = self.bodies.get(&entity).copied() else {
            return;
        };
        // Un cambio vertical pedido por script es legítimo: el clamp tras el
        // paso no lo anula. Solo cuenta un salto de verdad (vy > 0.1): pasar
        // la velocidad actual tras un choque no desbloquea el lanzamiento.
        if velocity.y > 0.1 {
            self.script_vertical.insert(entity);
        }
        self.script_driven.insert(entity);
        self.script_owned.insert(entity);
        self.release_fixed(entity);
        if let Some(body) = self.world.bodies.get_mut(handle) {
            body.set_linvel(to_rapier_vec(velocity), true);
        }
    }

    /// Aplica un impulso al cuerpo (la API `physics.apply_impulse`).
    pub fn apply_impulse(&mut self, entity: Entity, impulse: Vec3) {
        let Some(handle) = self.bodies.get(&entity).copied() else {
            return;
        };
        if impulse.y > 0.0 {
            self.script_vertical.insert(entity);
        }
        self.script_driven.insert(entity);
        self.script_owned.insert(entity);
        self.release_fixed(entity);
        if let Some(body) = self.world.bodies.get_mut(handle) {
            // En un cuerpo con traslación horizontal bloqueada (no
            // empujable) Rapier descarta el impulso en X/Z porque su masa
            // inversa efectiva es 0: el impulso pedido por un script se
            // aplica como cambio directo de velocidad para que el
            // movimiento controlado desde script sí cuente.
            let flags = body.locked_axes();
            let horizontal_locked =
                flags.contains(LockedAxes::TRANSLATION_LOCKED_X | LockedAxes::TRANSLATION_LOCKED_Z);
            if body.is_dynamic() && horizontal_locked {
                let mass = body.mass().max(1e-6);
                let velocity = body.linvel() + to_rapier_vec(impulse) / mass;
                body.set_linvel(velocity, true);
            } else {
                body.apply_impulse(to_rapier_vec(impulse), true);
            }
        }
    }

    /// Devuelve a Dynamic un no empujable que el motor había fijado
    /// (aterrizado o sin gravedad) porque un script lo mueve.
    fn release_fixed(&mut self, entity: Entity) {
        if !self.fixed_by_engine.remove(&entity) {
            return;
        }
        let Some(handle) = self.bodies.get(&entity).copied() else {
            return;
        };
        if let Some(body) = self.world.bodies.get_mut(handle) {
            body.set_body_type(rapier3d::prelude::RigidBodyType::Dynamic, true);
        }
    }

    /// ¿La entidad tiene algo justo debajo (contacto inferior)? Rayo corto
    /// hacia abajo desde el centro de la cara inferior de su collider,
    /// excluyendo el propio collider.
    fn is_supported(&self, entity: Entity) -> bool {
        let Some(collider_handle) = self.colliders.get(&entity).copied() else {
            return false;
        };
        let Some(collider) = self.world.colliders.get(collider_handle) else {
            return false;
        };
        let aabb = collider.compute_aabb();
        let center = (aabb.mins + aabb.maxs) * 0.5;
        let origin = rapier3d::prelude::Vector::new(center.x, aabb.mins.y + 0.01, center.z);
        let ray =
            rapier3d::prelude::Ray::new(origin, rapier3d::prelude::Vector::new(0.0, -1.0, 0.0));
        let filter = rapier3d::prelude::QueryFilter::new().exclude_collider(collider_handle);
        self.world
            .cast_ray(&ray, 0.06, false, filter.exclude_sensors())
            .is_some()
    }

    /// Aplica una fuerza al cuerpo (la API `physics.apply_force`).
    pub fn apply_force(&mut self, entity: Entity, force: Vec3) {
        let Some(handle) = self.bodies.get(&entity).copied() else {
            return;
        };
        if let Some(body) = self.world.bodies.get_mut(handle) {
            body.add_force(to_rapier_vec(force), true);
        }
    }

    /// Contactos y disparadores empezados en el último paso, vaciando la
    /// cola: cada evento se entrega una sola vez.
    pub fn drain_collision_events(&mut self) -> Vec<CollisionEvent> {
        std::mem::take(&mut self.collision_events)
    }

    /// Un paso fijo de 1/60 s:
    /// 1. los cuerpos cinemáticos toman la pose actual del Transform,
    /// 2. Rapier avanza la simulación con `dt`,
    /// 3. las poses de los cuerpos dinámicos vuelven a los Transform
    ///    locales (y se propaga la jerarquía si algo se movió).
    pub fn step(&mut self, world: &mut World, dt: f32) {
        self.world.integration_parameters.dt = dt.clamp(1e-4, 0.1);
        // Control explícito del script en este paso: se respeta su velocidad
        // y un aumento vertical pedido por él no se recorta.
        let driven = std::mem::take(&mut self.script_driven);
        let explicit_vertical = std::mem::take(&mut self.script_vertical);
        // Velocidad vertical antes del paso de los no empujables: un choque
        // lateral no puede regalarles velocidad hacia arriba.
        let mut vertical_before: Vec<(Entity, f32)> = Vec::new();
        for entity in &self.non_pushable {
            if self.fixed_by_engine.contains(entity) {
                continue;
            }
            let Some(handle) = self.bodies.get(entity).copied() else {
                continue;
            };
            let Some(body) = self.world.bodies.get(handle) else {
                continue;
            };
            let velocity = from_rapier_vec(body.linvel());
            vertical_before.push((*entity, velocity.y));
        }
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
        // 2. Paso de la simulación, recogiendo contactos y disparadores.
        let collector = CollisionCollector::default();
        self.world.step_with_events(&(), &collector);
        // 2b. Ningún no empujable gana velocidad hacia arriba por presión
        // lateral: se limita vy al valor previo (nunca por encima de 0), así
        // que la caída por gravedad sigue intacta. Un aumento pedido por el
        // script sí se respeta. (Con rebote, un bote de un no empujable queda
        // suprimido a 0: es el precio de la regla.)
        for (entity, before) in vertical_before {
            if explicit_vertical.contains(&entity) {
                continue;
            }
            let Some(handle) = self.bodies.get(&entity).copied() else {
                continue;
            };
            let Some(body) = self.world.bodies.get_mut(handle) else {
                continue;
            };
            let velocity = from_rapier_vec(body.linvel());
            let ceiling = before.max(0.0);
            if velocity.y > ceiling {
                body.set_linvel(
                    to_rapier_vec(Vec3::new(velocity.x, ceiling, velocity.z)),
                    true,
                );
            }
        }
        // 2b-bis. Cuerpos movidos por script: un choque lateral no puede
        // darles más de 0.2 m/s hacia arriba (salvo salto explícito). Así
        // pasar la vy actual a set_velocity tras un impacto no perpetúa el
        // lanzamiento.
        for entity in &driven {
            if explicit_vertical.contains(entity) {
                continue;
            }
            let Some(handle) = self.bodies.get(entity).copied() else {
                continue;
            };
            let Some(body) = self.world.bodies.get_mut(handle) else {
                continue;
            };
            let velocity = from_rapier_vec(body.linvel());
            if velocity.y > 0.2 {
                body.set_linvel(to_rapier_vec(Vec3::new(velocity.x, 0.2, velocity.z)), true);
            }
        }
        // 2c. Aterrizaje sólido: un no empujable apoyado pasa a cuerpo fijo
        // (no lo mueve nadie, ni desde abajo); si pierde el apoyo vuelve a
        // Dynamic para caer. Un script que lo mueve lo libera antes (ver
        // set_body_velocity/apply_impulse).
        let mut to_land: Vec<Entity> = Vec::new();
        let mut to_release: Vec<Entity> = Vec::new();
        for entity in &self.non_pushable {
            let supported = self.is_supported(*entity);
            if self.fixed_by_engine.contains(entity) {
                if !supported {
                    to_release.push(*entity);
                }
            } else if !driven.contains(entity)
                && !self.script_owned.contains(entity)
                && supported
                && self
                    .body_velocity(*entity)
                    .is_some_and(|velocity| velocity.y <= 0.05)
            {
                to_land.push(*entity);
            }
        }
        for entity in to_land {
            if let Some(handle) = self.bodies.get(&entity).copied()
                && let Some(body) = self.world.bodies.get_mut(handle)
            {
                body.set_body_type(rapier3d::prelude::RigidBodyType::Fixed, true);
                body.set_linvel(Default::default(), true);
                body.set_angvel(Default::default(), true);
            }
            self.fixed_by_engine.insert(entity);
        }
        for entity in to_release {
            if let Some(handle) = self.bodies.get(&entity).copied()
                && let Some(body) = self.world.bodies.get_mut(handle)
            {
                body.set_body_type(rapier3d::prelude::RigidBodyType::Dynamic, true);
            }
            self.fixed_by_engine.remove(&entity);
        }
        self.collision_events.clear();
        let by_collider: HashMap<ColliderHandle, Entity> = self
            .colliders
            .iter()
            .map(|(entity, handle)| (*handle, *entity))
            .collect();
        for (first, second, is_sensor) in collector.take() {
            let (Some(a), Some(b)) = (by_collider.get(&first), by_collider.get(&second)) else {
                continue;
            };
            self.collision_events.push(CollisionEvent {
                a: *a,
                b: *b,
                kind: if is_sensor {
                    CollisionKind::Trigger
                } else {
                    CollisionKind::Contact
                },
            });
        }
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
    /// que cae desde y=3. El tamaño del suelo va en metros en su Collider
    /// (la escala del Transform ya no escala la colisión).
    fn world_with_floor_and_falling_cube() -> (World, Entity) {
        let mut world = World::new();
        let floor = world.spawn();
        world.insert(floor, Transform::default()).unwrap();
        world
            .insert(
                floor,
                Collider {
                    scale: Vec3::new(10.0, 0.2, 10.0),
                    ..Default::default()
                },
            )
            .unwrap();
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

    /// Y de reposo del cubo con un Collider local dado (offset y escala).
    fn resting_y(offset: Vec3, scale: Vec3) -> f32 {
        let (mut world, cube) = world_with_floor_and_falling_cube();
        world
            .insert(
                cube,
                Collider {
                    offset,
                    scale,
                    ..Default::default()
                },
            )
            .unwrap();
        let mut simulation = PhysicsSimulation::from_world(&world, &HashMap::new());
        for _ in 0..240 {
            simulation.step(&mut world, FIXED_STEP);
        }
        world.transform_of(cube).unwrap().translation.y
    }

    /// La transformación local del collider actúa de verdad en Rapier: la
    /// escala local multiplica el tamaño y el offset desplaza la colisión.
    #[test]
    fn collider_local_transform_moves_and_sizes_the_collision() {
        let base = resting_y(Vec3::ZERO, Vec3::ONE);
        let taller = resting_y(Vec3::ZERO, Vec3::new(1.0, 2.0, 1.0));
        assert!(
            (taller - (base + 0.5)).abs() < 0.15,
            "el collider al doble de alto descansa medio cubo más arriba: base {base}, alto {taller}"
        );
        let shifted = resting_y(Vec3::new(0.0, 1.0, 0.0), Vec3::ONE);
        assert!(
            (base - shifted - 1.0).abs() < 0.15,
            "con el collider 1 arriba, el cuerpo descansa 1 más abajo: base {base}, con offset {shifted}"
        );
    }

    /// Las unidades del Collider son metros reales: con una entidad escalada
    /// a 10, un offset de 1 m desplaza 1 m (no 10) y una escala de 1 mide 1 m
    /// (no 10).
    #[test]
    fn collider_units_are_metric_regardless_of_the_entity_scale() {
        let mut world = World::new();
        let entity = world.spawn();
        world
            .insert(
                entity,
                Transform {
                    translation: Vec3::new(0.0, 5.0, 0.0),
                    scale: Vec3::splat(10.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world
            .insert(
                entity,
                Collider {
                    offset: Vec3::new(0.0, 1.0, 0.0),
                    scale: Vec3::ONE,
                    ..Default::default()
                },
            )
            .unwrap();
        world.propagate();
        let simulation = PhysicsSimulation::from_world(&world, &HashMap::new());
        let (min, max) = simulation.collider_aabb(entity).expect("AABB del collider");
        let size = max - min;
        assert!(
            (size - Vec3::ONE).length() < 1e-4,
            "la caja mide 1 m aunque la entidad esté a escala 10: {size:?}"
        );
        let center = (min + max) * 0.5;
        assert!(
            (center - Vec3::new(0.0, 6.0, 0.0)).length() < 1e-4,
            "el offset de 1 m sube el centro a y=6 (no a 15): {center:?}"
        );
    }

    /// La cápsula del collider mide lo mismo que la primitiva visual de
    /// gn-rhi (`capsule_mesh(0.25, 0.25)`): AABB de 0.5 de ancho y 1.0 de
    /// alto con escala 1, nunca más ancha que alta.
    #[test]
    fn capsule_collider_matches_the_visual_capsule_primitive() {
        let mut world = World::new();
        let entity = world.spawn();
        world.insert(entity, Transform::default()).unwrap();
        world
            .insert(
                entity,
                Collider {
                    shape: ColliderShape::Capsule,
                    ..Default::default()
                },
            )
            .unwrap();
        world.propagate();
        let simulation = PhysicsSimulation::from_world(&world, &HashMap::new());
        let (min, max) = simulation
            .collider_aabb(entity)
            .expect("AABB de la cápsula");
        let size = max - min;
        let expected_radius = 2.0 * Collider::CAPSULE_RADIUS;
        let expected_height = 2.0 * (Collider::CAPSULE_RADIUS + Collider::CAPSULE_HALF_HEIGHT);
        assert!(
            (size.x - expected_radius).abs() < 1e-4 && (size.z - expected_radius).abs() < 1e-4,
            "ancho = diámetro de la primitiva ({expected_radius}): {size:?}"
        );
        assert!(
            (size.y - expected_height).abs() < 1e-4,
            "alto = alto total de la primitiva ({expected_height}): {size:?}"
        );
        assert!(size.y > size.x, "nunca más ancha que alta: {size:?}");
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

    #[test]
    fn velocity_can_be_set_and_read_back() {
        let (world, cube) = world_with_floor_and_falling_cube();
        let mut simulation = PhysicsSimulation::from_world(&world, &HashMap::new());
        simulation.set_body_velocity(cube, Vec3::new(1.0, 0.0, 0.0));
        let velocity = simulation.body_velocity(cube).expect("cuerpo");
        assert!((velocity - Vec3::new(1.0, 0.0, 0.0)).length() < 1e-4);
    }

    #[test]
    fn a_falling_cube_reports_a_contact_with_the_floor() {
        let (mut world, cube) = world_with_floor_and_falling_cube();
        let floor = world
            .entities()
            .into_iter()
            .find(|entity| world.physics_of(*entity).is_none())
            .expect("suelo");
        let mut simulation = PhysicsSimulation::from_world(&world, &HashMap::new());
        let mut contacts = Vec::new();
        for _ in 0..240 {
            simulation.step(&mut world, FIXED_STEP);
            contacts.extend(simulation.drain_collision_events());
        }
        assert!(
            contacts.iter().any(|event| {
                event.kind == CollisionKind::Contact
                    && ((event.a == cube && event.b == floor)
                        || (event.a == floor && event.b == cube))
            }),
            "contacto cubo-suelo: {contacts:?}"
        );
        // Se entrega una sola vez: la cola queda vacía.
        assert!(simulation.drain_collision_events().is_empty());
    }

    #[test]
    fn a_trigger_reports_a_trigger_event_instead_of_a_contact() {
        let (mut world, _cube) = world_with_floor_and_falling_cube();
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
        let mut events = Vec::new();
        for _ in 0..120 {
            simulation.step(&mut world, FIXED_STEP);
            events.extend(simulation.drain_collision_events());
        }
        assert!(
            events
                .iter()
                .any(|event| event.kind == CollisionKind::Trigger),
            "disparador reportado como Trigger: {events:?}"
        );
        assert!(
            !events
                .iter()
                .any(|event| event.kind == CollisionKind::Contact),
            "un disparador no genera contacto sólido: {events:?}"
        );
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
        world.insert(floor, Transform::default()).unwrap();
        world
            .insert(
                floor,
                Collider {
                    scale: Vec3::new(10.0, 0.2, 10.0),
                    ..Default::default()
                },
            )
            .unwrap();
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

#[cfg(test)]
mod plane_tests {
    use super::*;
    use gn_scene::{Collider, ColliderShape, Physics, Transform};

    /// Suelo de forma Plano de 10x10 m y un cubo dinámico que cae.
    fn world_with_plane_floor() -> (World, Entity) {
        let mut world = World::new();
        let floor = world.spawn();
        world.insert(floor, Transform::default()).unwrap();
        world
            .insert(
                floor,
                Collider {
                    shape: ColliderShape::Plane,
                    scale: Vec3::new(10.0, 1.0, 10.0),
                    ..Default::default()
                },
            )
            .unwrap();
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

    /// El plano finito para al cubo dentro de sus 10x10 m: superficie en
    /// Y=0 y cubo de medio lado 0.5 → descansa en y≈0.5.
    #[test]
    fn a_finite_plane_stops_a_falling_cube() {
        let (mut world, cube) = world_with_plane_floor();
        let mut simulation = PhysicsSimulation::from_world(&world, &HashMap::new());
        for _ in 0..240 {
            simulation.step(&mut world, FIXED_STEP);
        }
        let y = world.transform_of(cube).unwrap().translation.y;
        assert!(
            (y - 0.5).abs() < 0.1,
            "el cubo descansa sobre el plano (y≈0.5): {y}"
        );
    }

    /// Fuera del borde del plano no hay colisión: el cubo cae al vacío.
    #[test]
    fn outside_the_plane_bounds_the_cube_falls_through() {
        let (mut world, cube) = world_with_plane_floor();
        world
            .insert_transform(
                cube,
                Transform {
                    translation: Vec3::new(8.0, 3.0, 0.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world.propagate();
        let mut simulation = PhysicsSimulation::from_world(&world, &HashMap::new());
        for _ in 0..120 {
            simulation.step(&mut world, FIXED_STEP);
        }
        let y = world.transform_of(cube).unwrap().translation.y;
        assert!(y < 0.0, "fuera del borde cae al vacío: {y}");
    }

    /// El plano finito tiene masa: un Collider Plano con Physics Dinámico
    /// se simula como cualquier otro cuerpo (antes el semiespacio infinito
    /// lo prohibía).
    #[test]
    fn a_dynamic_plane_falls_without_panicking() {
        let mut world = World::new();
        let plane = world.spawn();
        world
            .insert(
                plane,
                Transform {
                    translation: Vec3::new(0.0, 5.0, 0.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world
            .insert(
                plane,
                Collider {
                    shape: ColliderShape::Plane,
                    ..Default::default()
                },
            )
            .unwrap();
        world.insert(plane, Physics::default()).unwrap();
        world.propagate();
        let mut simulation = PhysicsSimulation::from_world(&world, &HashMap::new());
        for _ in 0..60 {
            simulation.step(&mut world, FIXED_STEP);
        }
        let y = world.transform_of(plane).unwrap().translation.y;
        assert!(y < 4.9, "un plano dinámico cae por gravedad: {y}");
    }
}

#[cfg(test)]
mod rotation_tests {
    use super::*;
    use gn_scene::{Collider, Transform};

    /// La rotación local del Collider llega a Rapier: una caja fina de
    /// 2x0.2x0.2 girada 45° en Y tiene un AABB de ancho exacto
    /// 2·(cos45·1 + sin45·0.1) en X y Z, y conserva su alto.
    #[test]
    fn collider_local_rotation_reaches_rapier() {
        let mut world = World::new();
        let entity = world.spawn();
        world.insert(entity, Transform::default()).unwrap();
        world
            .insert(
                entity,
                Collider {
                    scale: Vec3::new(2.0, 0.2, 0.2),
                    rotation: [0.0, 45.0, 0.0],
                    ..Default::default()
                },
            )
            .unwrap();
        world.propagate();
        let simulation = PhysicsSimulation::from_world(&world, &HashMap::new());
        let (min, max) = simulation.collider_aabb(entity).expect("AABB del collider");
        let size = max - min;
        let diagonal = std::f32::consts::FRAC_1_SQRT_2;
        let expected = 2.0 * (diagonal * 1.0 + diagonal * 0.1);
        assert!(
            (size.x - expected).abs() < 1e-4,
            "ancho X girado 45°: {} vs {expected}",
            size.x
        );
        assert!(
            (size.z - expected).abs() < 1e-4,
            "ancho Z girado 45°: {} vs {expected}",
            size.z
        );
        assert!((size.y - 0.2).abs() < 1e-4, "alto intacto: {}", size.y);
    }
}

#[cfg(test)]
mod pushable_tests {
    use super::*;
    use gn_scene::{Collider, ColliderShape, Physics, Transform};

    /// Suelo estático (plano de 10x10 con superficie en Y=0), el cubo de
    /// pruebas en el origen (alto 2 para ver la caída) y un empujador
    /// esférico a la izquierda (una caja a velocidad trepa por las esquinas y
    /// el resultado dependería de la fase del choque, ajeno a esta regla).
    /// `pushable` configura solo el cubo de pruebas.
    fn world_with_floor_and_two_cubes(pushable: bool) -> (World, Entity, Entity) {
        let mut world = World::new();
        let floor = world.spawn();
        world.insert(floor, Transform::default()).unwrap();
        world
            .insert(
                floor,
                Collider {
                    shape: ColliderShape::Plane,
                    scale: Vec3::new(10.0, 1.0, 10.0),
                    ..Default::default()
                },
            )
            .unwrap();
        let target = world.spawn();
        world
            .insert(
                target,
                Transform {
                    translation: Vec3::new(0.0, 2.0, 0.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world.insert(target, Collider::default()).unwrap();
        world
            .insert(
                target,
                Physics {
                    pushable,
                    mass: 1.0,
                    ..Default::default()
                },
            )
            .unwrap();
        let pusher = world.spawn();
        world
            .insert(
                pusher,
                Transform {
                    translation: Vec3::new(-2.0, 0.5, 0.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world
            .insert(
                pusher,
                Collider {
                    shape: ColliderShape::Sphere,
                    ..Default::default()
                },
            )
            .unwrap();
        world
            .insert(
                pusher,
                Physics {
                    mass: 1.0,
                    // El empujador es un cuerpo normal (el «jugador»): si
                    // fuera no empujable no podría desplazar nada.
                    pushable: true,
                    ..Default::default()
                },
            )
            .unwrap();
        world.propagate();
        (world, target, pusher)
    }

    /// Deja caer los cuerpos al suelo (el de pruebas parte de y=2).
    fn settle(world: &mut World, simulation: &mut PhysicsSimulation) {
        for _ in 0..60 {
            simulation.step(world, FIXED_STEP);
        }
    }

    #[test]
    fn a_non_pushable_dynamic_body_falls_but_is_not_pushed() {
        let (mut world, target, pusher) = world_with_floor_and_two_cubes(false);
        // El empujador arranca a 0.2 del contacto para que su recorrido
        // demuestre que lo frena el cubo y no la distancia.
        world
            .insert_transform(
                pusher,
                Transform {
                    translation: Vec3::new(-1.2, 0.5, 0.0),
                    ..Default::default()
                },
            )
            .unwrap();
        let mut simulation = PhysicsSimulation::from_world(&world, &HashMap::new());
        settle(&mut world, &mut simulation);
        let resting = world.transform_of(target).unwrap();
        assert!(
            resting.translation.y < 1.0,
            "cae por gravedad hasta el suelo: {}",
            resting.translation.y
        );
        let x_before = resting.translation.x;
        let z_before = resting.translation.z;

        simulation.set_body_velocity(pusher, Vec3::new(3.0, 0.0, 0.0));
        for _ in 0..120 {
            simulation.step(&mut world, FIXED_STEP);
        }

        let after = world.transform_of(target).unwrap();
        assert!(
            (after.translation.x - x_before).abs() < 1e-3,
            "el cubo no empujable no se mueve en X: {} vs {x_before}",
            after.translation.x
        );
        assert!(
            (after.translation.z - z_before).abs() < 1e-3,
            "ni en Z: {} vs {z_before}",
            after.translation.z
        );
        let pusher_x = world.transform_of(pusher).unwrap().translation.x;
        assert!(
            pusher_x < after.translation.x - 0.9,
            "el empujador choca y se queda antes del cubo, sin traspasarlo: empujador {:?}, cubo {:?}",
            world.transform_of(pusher).unwrap().translation,
            after.translation
        );

        // A velocidad alta el cubo sigue sin desplazarse, nunca.
        simulation.set_body_velocity(pusher, Vec3::new(6.0, 0.0, 0.0));
        for _ in 0..120 {
            simulation.step(&mut world, FIXED_STEP);
        }
        let after = world.transform_of(target).unwrap();
        assert!(
            (after.translation.x - x_before).abs() < 1e-3,
            "ni con un impacto rápido se desplaza: {} vs {x_before}",
            after.translation.x
        );
    }

    #[test]
    fn a_pushable_dynamic_body_is_displaced_by_a_pusher() {
        let (mut world, target, pusher) = world_with_floor_and_two_cubes(true);
        let mut simulation = PhysicsSimulation::from_world(&world, &HashMap::new());
        settle(&mut world, &mut simulation);
        let x_before = world.transform_of(target).unwrap().translation.x;

        simulation.set_body_velocity(pusher, Vec3::new(6.0, 0.0, 0.0));
        for _ in 0..120 {
            simulation.step(&mut world, FIXED_STEP);
        }

        let x_after = world.transform_of(target).unwrap().translation.x;
        assert!(
            x_after > x_before + 0.1,
            "el cubo empujable se desplaza en la dirección del impacto: {x_before} -> {x_after}"
        );
    }

    /// Presión lateral continua (`set_velocity` cada paso) contra un cubo no
    /// empujable apoyado en el suelo: ni el cubo ni el empujador salen
    /// disparados hacia arriba, y el cubo no se mueve.
    #[test]
    fn a_velocity_driven_pusher_does_not_launch_against_a_non_pushable_body() {
        let (mut world, target, pusher) = world_with_floor_and_two_cubes(false);
        world
            .insert_transform(
                pusher,
                Transform {
                    translation: Vec3::new(-1.2, 0.5, 0.0),
                    ..Default::default()
                },
            )
            .unwrap();
        let mut simulation = PhysicsSimulation::from_world(&world, &HashMap::new());
        settle(&mut world, &mut simulation);
        let target_before = world.transform_of(target).unwrap().translation;
        for _ in 0..180 {
            // El «jugador» insiste contra el cubo en cada paso.
            simulation.set_body_velocity(pusher, Vec3::new(3.0, 0.0, 0.0));
            simulation.step(&mut world, FIXED_STEP);
        }
        let target_after = world.transform_of(target).unwrap().translation;
        let pusher_after = world.transform_of(pusher).unwrap().translation;
        assert!(
            (target_after.x - target_before.x).abs() < 1e-3,
            "el cubo no se desplaza en X: {} vs {}",
            target_after.x,
            target_before.x
        );
        assert!(
            (target_after.z - target_before.z).abs() < 1e-3,
            "ni en Z: {} vs {}",
            target_after.z,
            target_before.z
        );
        assert!(
            target_after.y < target_before.y + 0.05,
            "el cubo no sale disparado hacia arriba: {} -> {}",
            target_before.y,
            target_after.y
        );
        assert!(
            pusher_after.y < 0.75,
            "el empujador no sale disparado hacia arriba: {}",
            pusher_after.y
        );
    }

    /// Dos no empujables: un cubo apoyado en el suelo y un jugador cápsula
    /// que se mueve lateralmente contra él con `set_velocity` durante 120
    /// pasos. El cubo no se mueve en X/Y/Z y el jugador no sale volando
    /// hacia arriba (se queda a nivel del suelo).
    #[test]
    fn two_non_pushable_bodies_do_not_move_or_launch_each_other() {
        let mut world = World::new();
        let floor = world.spawn();
        world.insert(floor, Transform::default()).unwrap();
        world
            .insert(
                floor,
                Collider {
                    shape: ColliderShape::Plane,
                    scale: Vec3::new(10.0, 1.0, 10.0),
                    ..Default::default()
                },
            )
            .unwrap();
        let cube = world.spawn();
        world
            .insert(
                cube,
                Transform {
                    translation: Vec3::new(0.0, 0.5, 0.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world.insert(cube, Collider::default()).unwrap();
        world
            .insert(
                cube,
                Physics {
                    pushable: false,
                    mass: 1.0,
                    ..Default::default()
                },
            )
            .unwrap();
        let player = world.spawn();
        world
            .insert(
                player,
                Transform {
                    translation: Vec3::new(-1.5, 0.5, 0.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world
            .insert(
                player,
                Collider {
                    shape: ColliderShape::Capsule,
                    ..Default::default()
                },
            )
            .unwrap();
        world
            .insert(
                player,
                Physics {
                    pushable: false,
                    mass: 1.0,
                    ..Default::default()
                },
            )
            .unwrap();
        world.propagate();
        let mut simulation = PhysicsSimulation::from_world(&world, &HashMap::new());
        for _ in 0..60 {
            simulation.step(&mut world, FIXED_STEP);
        }
        let cube_before = world.transform_of(cube).unwrap().translation;
        let player_y_before = world.transform_of(player).unwrap().translation.y;
        for _ in 0..120 {
            simulation.set_body_velocity(player, Vec3::new(3.0, 0.0, 0.0));
            simulation.step(&mut world, FIXED_STEP);
        }
        let cube_after = world.transform_of(cube).unwrap().translation;
        let player_after = world.transform_of(player).unwrap().translation;
        assert!(
            (cube_after - cube_before).length() < 1e-3,
            "el cubo no se mueve en X/Y/Z: {cube_before:?} -> {cube_after:?}"
        );
        assert!(
            player_after.y < player_y_before + 0.05,
            "el jugador no sale volando hacia arriba: {} -> {}",
            player_y_before,
            player_after.y
        );
        assert!(
            player_after.y < 0.75,
            "el jugador se queda a nivel del suelo: {}",
            player_after.y
        );
        assert!(
            simulation.fixed_by_engine.contains(&cube),
            "el cubo apoyado queda fijo de verdad (no solo con velocidad limitada)"
        );
    }

    /// Suelo `Collider::Plane` (sólido de 1 m), cubo no empujable encima y
    /// cápsula Dynamic empujable presionando contra él con `set_velocity`
    /// durante 200 pasos: la cápsula nunca atraviesa el suelo (y >= 0) ni
    /// sale lanzada hacia arriba (y < 2).
    #[test]
    fn a_script_driven_capsule_never_crosses_the_plane_floor() {
        let mut world = World::new();
        let floor = world.spawn();
        world.insert(floor, Transform::default()).unwrap();
        world
            .insert(
                floor,
                Collider {
                    shape: ColliderShape::Plane,
                    scale: Vec3::new(10.0, 1.0, 10.0),
                    ..Default::default()
                },
            )
            .unwrap();
        let cube = world.spawn();
        world
            .insert(
                cube,
                Transform {
                    translation: Vec3::new(0.0, 0.5, 0.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world.insert(cube, Collider::default()).unwrap();
        world
            .insert(
                cube,
                Physics {
                    pushable: false,
                    mass: 1.0,
                    ..Default::default()
                },
            )
            .unwrap();
        let capsule = world.spawn();
        world
            .insert(
                capsule,
                Transform {
                    translation: Vec3::new(-1.5, 0.5, 0.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world
            .insert(
                capsule,
                Collider {
                    shape: ColliderShape::Capsule,
                    ..Default::default()
                },
            )
            .unwrap();
        world
            .insert(
                capsule,
                Physics {
                    pushable: true,
                    mass: 1.0,
                    ..Default::default()
                },
            )
            .unwrap();
        world.propagate();
        let mut simulation = PhysicsSimulation::from_world(&world, &HashMap::new());
        // El suelo es un sólido de 1 m con la cara superior en Y=0.
        let (floor_min, floor_max) = simulation.collider_aabb(floor).expect("AABB del suelo");
        assert!(
            floor_max.y.abs() < 1e-4,
            "la cara superior del suelo queda en Y=0: {}",
            floor_max.y
        );
        assert!(
            (floor_max.y - floor_min.y - 1.0).abs() < 1e-4,
            "el sólido bajo el suelo tiene 1 m de espesor: {}",
            floor_max.y - floor_min.y
        );
        let mut min_y = f32::MAX;
        let mut max_y = f32::MIN;
        for _ in 0..200 {
            simulation.set_body_velocity(capsule, Vec3::new(3.0, 0.0, 0.0));
            simulation.step(&mut world, FIXED_STEP);
            let y = world.transform_of(capsule).unwrap().translation.y;
            min_y = min_y.min(y);
            max_y = max_y.max(y);
        }
        assert!(
            min_y >= 0.0,
            "la cápsula nunca atraviesa el suelo: y mínima {min_y}"
        );
        assert!(
            max_y < 2.0,
            "ni sale lanzada hacia arriba: y máxima {max_y}"
        );
        assert!(
            !simulation.fixed_by_engine.contains(&capsule),
            "una cápsula movida por script nunca se congela en Fixed"
        );
    }

    /// Caso exacto del usuario: Plano en (0,0,0), obstáculo no empujable en
    /// (2,0.5,0) y jugador cápsula empujable con `freeze_rotation` al que
    /// cada paso se le fija velocidad horizontal de 6 m/s. Durante 300 pasos
    /// el jugador nunca atraviesa el suelo (y >= 0) ni sale lanzado
    /// (y < 1.5), y nunca gana altura sobre su spawn.
    ///
    /// Nota: la cápsula mide 1 m de alto (radio 0.25 + semialtura 0.25), así
    /// que descansa con el centro en y = 0.5; la ventana 0.8..=1.2 de la
    /// petición supone una cápsula de 2 m. El invariante equivalente es no
    /// ganar altura (y <= spawn + margen) además de los topes duros.
    #[test]
    fn a_velocity_driven_player_pressing_a_fixed_obstacle_never_launches_nor_crosses_the_floor() {
        let mut world = World::new();
        let floor = world.spawn();
        world.insert(floor, Transform::default()).unwrap();
        world
            .insert(
                floor,
                Collider {
                    shape: ColliderShape::Plane,
                    scale: Vec3::new(10.0, 1.0, 10.0),
                    ..Default::default()
                },
            )
            .unwrap();
        let obstacle = world.spawn();
        world
            .insert(
                obstacle,
                Transform {
                    translation: Vec3::new(2.0, 0.5, 0.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world.insert(obstacle, Collider::default()).unwrap();
        world
            .insert(
                obstacle,
                Physics {
                    body_type: BodyType::Dynamic,
                    pushable: false,
                    use_gravity: true,
                    ..Default::default()
                },
            )
            .unwrap();
        let player = world.spawn();
        world
            .insert(
                player,
                Transform {
                    translation: Vec3::new(0.0, 1.0, 0.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world
            .insert(
                player,
                Collider {
                    shape: ColliderShape::Capsule,
                    ..Default::default()
                },
            )
            .unwrap();
        world
            .insert(
                player,
                Physics {
                    body_type: BodyType::Dynamic,
                    pushable: true,
                    freeze_rotation: [true, true, true],
                    ..Default::default()
                },
            )
            .unwrap();
        world.propagate();
        let mut simulation = PhysicsSimulation::from_world(&world, &HashMap::new());
        let spawn_y = world.transform_of(player).unwrap().translation.y;
        let mut min_y = f32::MAX;
        let mut max_y = f32::MIN;
        for step in 0..300 {
            let vy = simulation
                .body_velocity(player)
                .map(|velocity| velocity.y)
                .unwrap_or(0.0);
            simulation.set_body_velocity(player, Vec3::new(6.0, vy, 0.0));
            simulation.step(&mut world, FIXED_STEP);
            let position = world.transform_of(player).unwrap().translation;
            assert!(
                position.y >= 0.0,
                "paso {step}: el jugador atraviesa el suelo: y = {}",
                position.y
            );
            assert!(
                position.y < 1.5,
                "paso {step}: el jugador sale lanzado: y = {}",
                position.y
            );
            assert!(
                position.y <= spawn_y + 0.05,
                "paso {step}: el jugador gana altura sobre su spawn: y = {}",
                position.y
            );
            min_y = min_y.min(position.y);
            max_y = max_y.max(position.y);
        }
        // Reposo estable en el suelo: centro de la cápsula de 1 m.
        let resting_y = world.transform_of(player).unwrap().translation.y;
        assert!(
            (resting_y - 0.5).abs() < 0.1,
            "descansa sobre el suelo (y ≈ 0.5): {resting_y} (mín {min_y}, máx {max_y})"
        );
    }
    /// La excepción documentada: la velocidad o el impulso puestos por un
    /// script sí mueven en X/Z a un cuerpo no empujable.
    #[test]
    fn a_script_velocity_and_impulse_move_a_non_pushable_body() {
        let (mut world, target, _pusher) = world_with_floor_and_two_cubes(false);
        let mut simulation = PhysicsSimulation::from_world(&world, &HashMap::new());
        settle(&mut world, &mut simulation);

        simulation.set_body_velocity(target, Vec3::new(2.0, 0.0, 0.0));
        for _ in 0..30 {
            simulation.step(&mut world, FIXED_STEP);
        }
        let x_after_velocity = world.transform_of(target).unwrap().translation.x;
        assert!(
            x_after_velocity > 0.1,
            "set_velocity mueve al no empujable: {x_after_velocity}"
        );

        simulation.apply_impulse(target, Vec3::new(1.0, 0.0, 0.0));
        for _ in 0..30 {
            simulation.step(&mut world, FIXED_STEP);
        }
        let x_after_impulse = world.transform_of(target).unwrap().translation.x;
        assert!(
            x_after_impulse > x_after_velocity + 0.1,
            "apply_impulse también lo mueve: {x_after_velocity} -> {x_after_impulse}"
        );
    }
}
