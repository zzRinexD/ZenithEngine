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
    ActiveCollisionTypes, ActiveEvents, ColliderBuilder, ColliderHandle, ColliderSet, ContactPair,
    EventHandler, LockedAxes, PhysicsWorld, Pose, Real, RigidBodyBuilder, RigidBodyHandle,
    RigidBodySet, RigidBodyType, SharedShape, SoftBodySet, SoftBodyTearEvent,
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
    /// Contactos sólidos terminados en el último paso (los dos colliders
    /// dejaron de tocarse): `on_collision_exit` en los scripts.
    collision_exits: Vec<CollisionEvent>,
    /// Solapamientos de disparador terminados en el último paso:
    /// `on_trigger_exit` en los scripts.
    trigger_exits: Vec<CollisionEvent>,
    /// Entidades Dynamic no empujables: cuerpos que el motor mantiene
    /// `Fixed` y cuyo ÚNICO movimiento propio es la gravedad, integrada a
    /// mano (ningún contacto ni impulso externo los mueve).
    non_pushable: HashSet<Entity>,
    /// Subconjunto de `non_pushable` con gravedad activa: caen. Sin
    /// gravedad no se mueven nunca.
    falls: HashSet<Entity>,
    /// Velocidad vertical acumulada de la caída manual de cada no empujable.
    fall_speed: HashMap<Entity, f32>,
    /// No empujables que un script movió con `set_velocity`/`apply_impulse`
    /// (la excepción documentada): pasan a Dynamic y se quedan así, con la
    /// física normal de un cuerpo dinámico.
    script_owned: HashSet<Entity>,
    /// Entidades movidas por un script en el paso siguiente
    /// (`set_velocity`/`apply_impulse`): se respeta su velocidad.
    script_driven: HashSet<Entity>,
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

/// Forma analítica del collider activo para el contorno de depuración.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ColliderOutlineShape {
    /// Caja con semiejes.
    Box { half_extents: Vec3 },
    /// Esfera.
    Sphere { radius: f32 },
    /// Cápsula vertical.
    Capsule { half_height: f32, radius: f32 },
    /// Cualquier otra forma (malla): su caja envolvente en mundo.
    Aabb { min: Vec3, max: Vec3 },
}

/// Descripción neutra (sin tipos de Rapier) del collider activo para
/// dibujar su contorno: pose en mundo y forma reales de la simulación.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColliderOutline {
    pub translation: Vec3,
    pub rotation: Quat,
    pub shape: ColliderOutlineShape,
}

/// Evento crudo de Rapier antes de traducir sus handles a entidades:
/// `(collider A, collider B, ¿es un disparador?, ¿empezó?)`.
type RawCollision = (ColliderHandle, ColliderHandle, bool, bool);

/// Colector de eventos de Rapier: guarda los `Started`/`Stopped` crudos con
/// sus handles de collider; el paso los traduce a entidades.
#[derive(Default)]
struct CollisionCollector {
    events: Mutex<Vec<RawCollision>>,
}

impl CollisionCollector {
    fn take(&self) -> Vec<RawCollision> {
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
        use rapier3d::prelude::CollisionEvent as RapierEvent;
        let raw = match event {
            RapierEvent::Started(first, second, flags) => (first, second, flags, true),
            RapierEvent::Stopped(first, second, flags) => (first, second, flags, false),
        };
        let (first, second, flags, started) = raw;
        let is_sensor = flags.contains(rapier3d::prelude::CollisionEventFlags::SENSOR);
        if let Ok(mut events) = self.events.lock() {
            events.push((first, second, is_sensor, started));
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

/// Escala métrica de la forma: nunca cero (Rapier no admite dimensiones 0).
fn metric_scale(scale: Vec3) -> Vec3 {
    Vec3::new(
        scale.x.abs().max(1e-4),
        scale.y.abs().max(1e-4),
        scale.z.abs().max(1e-4),
    )
}

/// Forma de Rapier de un `Collider` del motor con la escala métrica ya
/// resuelta, y la malla de colisión si la forma es Malla. `None` si una
/// malla no da ninguna forma válida.
fn collider_shape(
    collider: gn_scene::Collider,
    scale: Vec3,
    mesh: Option<&CollisionMesh>,
) -> Option<SharedShape> {
    let scale = metric_scale(scale);
    let shape = match collider.shape {
        ColliderShape::Box => SharedShape::cuboid(0.5 * scale.x, 0.5 * scale.y, 0.5 * scale.z),
        ColliderShape::Sphere => {
            // Uniforme: esfera exacta. Por ejes: elipsoide por envolvente.
            if (scale.x - scale.y).abs() < 1e-4 && (scale.x - scale.z).abs() < 1e-4 {
                SharedShape::ball(0.5 * scale.x)
            } else {
                SharedShape::convex_hull(&ellipsoid_points(0.5 * scale))?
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
            SharedShape::capsule_y(half_height, radius)
        }
        ColliderShape::Mesh => {
            let mesh = mesh?;
            if mesh.vertices.is_empty() {
                // Sin datos de malla: caja unitaria escalada (la entidad
                // tiene el componente Mesh pero no una malla resoluble).
                SharedShape::cuboid(0.5 * scale.x, 0.5 * scale.y, 0.5 * scale.z)
            } else {
                let vertices: Vec<rapier3d::prelude::Vector> = mesh
                    .vertices
                    .iter()
                    .map(|vertex| to_rapier_vec(Vec3::from(*vertex) * scale))
                    .collect();
                if mesh.indices.is_empty() {
                    SharedShape::convex_hull(&vertices)?
                } else {
                    SharedShape::trimesh(vertices, mesh.indices.clone()).ok()?
                }
            }
        }
        ColliderShape::Plane => {
            // Plano finito acotado: losa sólida de 1 m de alto con la
            // superficie superior en Y=0 local y el tamaño métrico (X, Z)
            // del collider. A diferencia de un semiespacio infinito tiene
            // masa finita: funciona en cuerpos estáticos, dinámicos y
            // cinemáticos, y lo que se sale de su borde cae al vacío.
            SharedShape::cuboid(
                0.5 * scale.x.max(1e-3),
                PLANE_THICKNESS * 0.5,
                0.5 * scale.z.max(1e-3),
            )
        }
    };
    Some(shape)
}

/// Collider de Rapier para un `Collider` del motor con la escala global
/// del Transform aplicada, y la malla de colisión si la forma es Malla.
/// Devuelve `None` si una malla no da ninguna forma válida.
fn collider_builder(
    collider: gn_scene::Collider,
    scale: Vec3,
    mesh: Option<&CollisionMesh>,
) -> Option<ColliderBuilder> {
    let shape = collider_shape(collider, scale, mesh)?;
    Some(
        ColliderBuilder::new(shape)
            .friction(collider.friction.max(0.0))
            .restitution(collider.restitution.clamp(0.0, 1.0))
            .sensor(collider.is_trigger)
            .contact_skin(collider.contact_offset.max(0.0))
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
            .normalized_max_corrective_velocity = 0.5;
        // Error lineal permitido explícito (el defecto ya es 0.005): el
        // sesgo de posición no acumula más penetración que esta.
        physics
            .integration_parameters
            .normalized_allowed_linear_error = 0.01;
        let mut bodies = HashMap::new();
        let mut colliders = HashMap::new();
        let mut non_pushable = HashSet::new();
        let mut falls = HashSet::new();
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
            // Un no empujable Dynamic nace SIEMPRE fijo: ningún contacto ni
            // impulso lo mueve. Su gravedad la integra el motor a mano sobre
            // ese cuerpo fijo (ver `integrate_falling_non_pushables`).
            let non_pushable_dynamic =
                matches!(body_type, BodyType::Dynamic) && body.is_some_and(|body| !body.pushable);
            let mut builder = match body_type {
                BodyType::Static => RigidBodyBuilder::fixed(),
                BodyType::Dynamic if non_pushable_dynamic => RigidBodyBuilder::fixed(),
                BodyType::Dynamic => RigidBodyBuilder::dynamic(),
                BodyType::Kinematic => RigidBodyBuilder::kinematic_position_based(),
            }
            .pose(Pose::from_parts(
                to_rapier_vec(translation),
                to_rapier_rotation(rotation),
            ));
            if let Some(body) = body {
                builder = builder.gravity_scale(if body.use_gravity { 1.0 } else { 0.0 });
                if non_pushable_dynamic {
                    non_pushable.insert(entity);
                    if body.use_gravity {
                        falls.insert(entity);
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
                    // Un no empujable es un cuerpo Fixed: para que el aterrizaje
                    // y los contactos con el suelo (también Fixed) sigan
                    // generando eventos `on_collision`/`on_trigger`, su
                    // collider habilita explícitamente los pares Fixed-Fixed.
                    if non_pushable_dynamic {
                        collider_builder = collider_builder.active_collision_types(
                            ActiveCollisionTypes::default() | ActiveCollisionTypes::FIXED_FIXED,
                        );
                    }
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
        // La fase amplia debe conocer los colliders antes del primer paso:
        // la gravedad manual de los no empujables consulta el mundo con un
        // rayo antes de que Rapier avance, y sin esta inicialización el
        // primer rayo no ve el suelo y el cuerpo nace incrustado en él. Se
        // siembran las hojas del BVH sin consumir las banderas de cambios de
        // cuerpos/colliders (el primer paso debe seguir viéndolos nuevos).
        let leaves: Vec<(ColliderHandle, rapier3d::prelude::Aabb)> = physics
            .colliders
            .iter()
            .map(|(handle, collider)| {
                (
                    handle,
                    collider
                        .compute_broad_phase_aabb(&physics.integration_parameters, &physics.bodies),
                )
            })
            .collect();
        for (handle, aabb) in leaves {
            physics
                .broad_phase
                .set_aabb(&physics.integration_parameters, handle, aabb);
        }
        Self {
            world: physics,
            bodies,
            colliders,
            collision_events: Vec::new(),
            collision_exits: Vec::new(),
            trigger_exits: Vec::new(),
            non_pushable,
            falls,
            fall_speed: HashMap::new(),
            script_owned: HashSet::new(),
            script_driven: HashSet::new(),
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

    /// Lleva la pose del cuerpo a la pedida (posición y rotación en mundo),
    /// y con ella la de sus colliders en el acto (sin esperar al siguiente
    /// paso): la malla visual y el collider no se desfasan. Solo lo usa el
    /// anfitrión cuando un script escribe explícitamente
    /// `entity.position/rotation`: es el único camino Transform -> cuerpo
    /// dinámico, nunca una sincronización por frame.
    pub fn set_body_pose(&mut self, entity: Entity, translation: Vec3, rotation: Quat) {
        let Some(handle) = self.bodies.get(&entity).copied() else {
            return;
        };
        let pose = Pose::from_parts(to_rapier_vec(translation), to_rapier_rotation(rotation));
        let Some(body) = self.world.bodies.get_mut(handle) else {
            return;
        };
        body.set_position(pose, true);
        let colliders: Vec<ColliderHandle> = body.colliders().to_vec();
        for collider_handle in colliders {
            if let Some(collider) = self.world.colliders.get_mut(collider_handle) {
                let local = collider
                    .position_wrt_parent()
                    .copied()
                    .unwrap_or(Pose::IDENTITY);
                collider.set_position(pose * local);
            }
        }
    }

    /// Reconstruye el collider de `entity` desde el mundo (offset, escala,
    /// disparador, fricción y rebote): lo que un script cambia en el
    /// componente Collider se aplica en el mismo paso, sin rehacer la
    /// simulación ni perder velocidades.
    pub fn refresh_collider(
        &mut self,
        world: &World,
        entity: Entity,
        meshes: &HashMap<Entity, CollisionMesh>,
    ) {
        let Some(handle) = self.colliders.get(&entity).copied() else {
            return;
        };
        let Some(collider) = world.collider_of(entity) else {
            return;
        };
        let global = world
            .global_transform_of(entity)
            .unwrap_or_else(|| world.transform_of(entity).unwrap_or_default().matrix());
        let (scale, _, _) = global.to_scale_rotation_translation();
        let effective_scale = collider.effective_scale(scale);
        let Some(shape) = collider_shape(collider, effective_scale, meshes.get(&entity)) else {
            return;
        };
        let Some(collider_mut) = self.world.colliders.get_mut(handle) else {
            return;
        };
        collider_mut.set_shape(shape);
        collider_mut.set_sensor(collider.is_trigger);
        collider_mut.set_friction(collider.friction.max(0.0));
        collider_mut.set_restitution(collider.restitution.clamp(0.0, 1.0));
        collider_mut.set_contact_skin(collider.contact_offset.max(0.0));
        let local_center = match collider.shape {
            ColliderShape::Plane => {
                collider.local_rotation() * Vec3::new(0.0, -PLANE_THICKNESS * 0.5, 0.0)
            }
            _ => Vec3::ZERO,
        };
        collider_mut.set_position_wrt_parent(Pose::from_parts(
            to_rapier_vec(collider.offset + local_center),
            to_rapier_rotation(collider.local_rotation()),
        ));
        // Ni huérfanos ni duplicados: un collider de Rapier por entidad.
        debug_assert_eq!(
            self.world.colliders.len(),
            self.colliders.len(),
            "collider huérfano en Rapier tras refrescar"
        );
    }

    /// Colliders vivos en Rapier y colliders mapeados por el motor: deben
    /// coincidir siempre (ni huérfanos ni duplicados).
    pub fn collider_inventory(&self) -> (usize, usize) {
        (self.world.colliders.len(), self.colliders.len())
    }

    /// Contorno del collider REAL de `entity` (pose y forma de Rapier) para
    /// el wireframe de depuración, o `None` si no tiene collider. Es la
    /// fuente única del contorno verde durante el Modo Play: lo que se dibuja
    /// es exactamente lo que colisiona.
    pub fn collider_outline(&self, entity: Entity) -> Option<ColliderOutline> {
        let collider = self.world.colliders.get(*self.colliders.get(&entity)?)?;
        let pose = collider.position();
        let translation = from_rapier_vec(pose.translation);
        let rotation = from_rapier_rotation(pose.rotation);
        let shape = collider.shape();
        let shape = if let Some(cuboid) = shape.as_cuboid() {
            ColliderOutlineShape::Box {
                half_extents: from_rapier_vec(cuboid.half_extents),
            }
        } else if let Some(ball) = shape.as_ball() {
            ColliderOutlineShape::Sphere {
                radius: ball.radius,
            }
        } else if let Some(capsule) = shape.as_capsule() {
            ColliderOutlineShape::Capsule {
                half_height: capsule.half_height(),
                radius: capsule.radius,
            }
        } else {
            let aabb = shape.compute_aabb(&pose);
            ColliderOutlineShape::Aabb {
                min: from_rapier_vec(aabb.mins),
                max: from_rapier_vec(aabb.maxs),
            }
        };
        Some(ColliderOutline {
            translation,
            rotation,
            shape,
        })
    }

    /// Aplica al cuerpo de `entity` los cambios del componente Physics
    /// (gravedad, masa y empujable) en el mismo paso.
    pub fn refresh_body(&mut self, world: &World, entity: Entity) {
        let Some(handle) = self.bodies.get(&entity).copied() else {
            return;
        };
        let Some(component) = world.physics_of(entity) else {
            return;
        };
        if let Some(collider_handle) = self.colliders.get(&entity).copied()
            && let Some(collider) = self.world.colliders.get_mut(collider_handle)
        {
            collider.set_mass(component.mass.max(0.01));
        }
        // Un Dynamic no empujable se mantiene Fixed (D116); el resto sigue
        // su tipo de la escena. Los conjuntos de caída se actualizan igual
        // que en from_world.
        let dynamic = matches!(component.body_type, BodyType::Dynamic);
        let non_pushable = dynamic && !component.pushable;
        if non_pushable {
            self.non_pushable.insert(entity);
            if component.use_gravity {
                self.falls.insert(entity);
            } else {
                self.falls.remove(&entity);
            }
        } else {
            self.non_pushable.remove(&entity);
            self.falls.remove(&entity);
            self.fall_speed.remove(&entity);
        }
        let has_collider = self.colliders.contains_key(&entity);
        let Some(body) = self.world.bodies.get_mut(handle) else {
            return;
        };
        body.set_gravity_scale(if component.use_gravity { 1.0 } else { 0.0 }, true);
        if dynamic {
            body.set_body_type(
                if non_pushable {
                    RigidBodyType::Fixed
                } else {
                    RigidBodyType::Dynamic
                },
                true,
            );
        }
        if let Some(collider_handle) = self.colliders.get(&entity).copied()
            && let Some(collider) = self.world.colliders.get_mut(collider_handle)
        {
            // Si el cuerpo pasa a no empujable (Fixed) o deja de serlo, su
            // collider habilita o retira los pares Fixed-Fixed para que los
            // contactos con el suelo sigan reportándose.
            let types = if non_pushable {
                ActiveCollisionTypes::default() | ActiveCollisionTypes::FIXED_FIXED
            } else {
                ActiveCollisionTypes::default()
            };
            collider.set_active_collision_types(types);
        }
        if !has_collider {
            body.set_additional_mass(component.mass.max(0.01), true);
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
        self.release_to_script(entity);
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
        self.release_to_script(entity);
        if let Some(body) = self.world.bodies.get_mut(handle) {
            body.apply_impulse(to_rapier_vec(impulse), true);
        }
    }

    /// Excepción documentada: un script mueve un no empujable. Se libera a
    /// Dynamic (con su velocidad de caída como velocidad inicial) y se queda
    /// así: a partir de ahí es un cuerpo dinámico normal bajo el script.
    fn release_to_script(&mut self, entity: Entity) {
        if !self.non_pushable.contains(&entity) || self.script_owned.contains(&entity) {
            return;
        }
        let Some(handle) = self.bodies.get(&entity).copied() else {
            return;
        };
        if let Some(body) = self.world.bodies.get_mut(handle) {
            body.set_body_type(rapier3d::prelude::RigidBodyType::Dynamic, true);
            if let Some(speed) = self.fall_speed.remove(&entity) {
                body.set_linvel(rapier3d::prelude::Vector::new(0.0, speed, 0.0), true);
            }
        }
        self.script_owned.insert(entity);
    }

    /// Distancia libre hacia abajo desde la cara inferior del AABB del
    /// collider de `entity` (excluyendo el propio collider y los sensores),
    /// hasta `max_distance`. `None` si no hay nada debajo.
    fn support_distance(&self, entity: Entity, max_distance: f32) -> Option<f32> {
        let collider_handle = self.colliders.get(&entity).copied()?;
        let collider = self.world.colliders.get(collider_handle)?;
        let aabb = collider.compute_aabb();
        let center = (aabb.mins + aabb.maxs) * 0.5;
        let origin = rapier3d::prelude::Vector::new(center.x, aabb.mins.y, center.z);
        let ray =
            rapier3d::prelude::Ray::new(origin, rapier3d::prelude::Vector::new(0.0, -1.0, 0.0));
        let filter = rapier3d::prelude::QueryFilter::new()
            .exclude_collider(collider_handle)
            .exclude_sensors();
        self.world
            .cast_ray(&ray, max_distance, true, filter)
            .map(|(_, toi)| toi)
    }

    /// Penetración vertical de `entity` dentro de un sólido que tiene encima
    /// (su cara superior mira hacia arriba): rayo no sólido hacia arriba
    /// desde la cara inferior del AABB. Solo se considera una corrección
    /// pequeña (hasta 0.5 m) para no confundirla con un techo lejano.
    fn penetration_depth_up(&self, entity: Entity) -> f32 {
        let Some(collider_handle) = self.colliders.get(&entity).copied() else {
            return 0.0;
        };
        let Some(collider) = self.world.colliders.get(collider_handle) else {
            return 0.0;
        };
        let aabb = collider.compute_aabb();
        let center = (aabb.mins + aabb.maxs) * 0.5;
        let origin = rapier3d::prelude::Vector::new(center.x, aabb.mins.y, center.z);
        let filter = rapier3d::prelude::QueryFilter::new()
            .exclude_collider(collider_handle)
            .exclude_sensors();
        // Solo si el borde inferior está DENTRO de un sólido: un rayo hacia
        // arriba desde fuera tocaría la cara inferior de un techo cercano y
        // no es penetración del suelo.
        if self.world.intersect_point(origin, filter).next().is_none() {
            return 0.0;
        }
        let ray =
            rapier3d::prelude::Ray::new(origin, rapier3d::prelude::Vector::new(0.0, 1.0, 0.0));
        match self.world.cast_ray_and_get_normal(&ray, 0.5, false, filter) {
            // Desde dentro de una forma no sólida la normal apunta hacia
            // dentro: salir por la cara superior da normal -Y.
            Some((_, hit)) if hit.normal.y < -0.5 && hit.time_of_impact > 1e-5 => {
                hit.time_of_impact
            }
            _ => 0.0,
        }
    }

    /// Gravedad manual de los no empujables: son cuerpos `Fixed`, así que
    /// ningún contacto puede moverlos; aquí se les integra la caída en Y y se
    /// paran al tocar algo por debajo. Si nacieron ligeramente incrustados
    /// en el suelo, se elevan hasta la superficie.
    fn integrate_falling_non_pushables(&mut self, dt: f32) {
        let entities: Vec<Entity> = self
            .non_pushable
            .iter()
            .filter(|entity| !self.script_owned.contains(entity))
            .copied()
            .collect();
        for entity in entities {
            let Some(handle) = self.bodies.get(&entity).copied() else {
                continue;
            };
            let mut speed = self.fall_speed.get(&entity).copied().unwrap_or(0.0);
            if self.falls.contains(&entity) {
                speed += GRAVITY.y * dt;
            } else {
                speed = 0.0;
            }
            let fall = speed * dt;
            let mut delta = fall;
            let mut lift = 0.0;
            if fall < 0.0
                && let Some(distance) = self.support_distance(entity, -fall + 0.05)
            {
                if -delta >= distance {
                    delta = -distance.max(0.0);
                    speed = 0.0;
                    if distance <= 1e-5 {
                        lift = self.penetration_depth_up(entity);
                    }
                }
            }
            self.fall_speed.insert(entity, speed);
            let movement = delta + lift;
            if movement.abs() <= 1e-6 {
                continue;
            }
            let Some(body) = self.world.bodies.get_mut(handle) else {
                continue;
            };
            let pose = *body.position();
            body.set_position(
                Pose::from_parts(
                    pose.translation + rapier3d::prelude::Vector::new(0.0, movement, 0.0),
                    pose.rotation,
                ),
                true,
            );
        }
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

    /// Contactos sólidos terminados en el último paso (los dos colliders
    /// dejaron de tocarse), vaciando la cola.
    pub fn drain_collision_exits(&mut self) -> Vec<CollisionEvent> {
        std::mem::take(&mut self.collision_exits)
    }

    /// Solapamientos de disparador terminados en el último paso, vaciando
    /// la cola.
    pub fn drain_trigger_exits(&mut self) -> Vec<CollisionEvent> {
        std::mem::take(&mut self.trigger_exits)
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
        // 0. No empujables no movidos por script: son cuerpos fijos y su
        // único movimiento es la gravedad, que el motor integra a mano antes
        // del paso para que la amplia fase use la pose nueva.
        self.integrate_falling_non_pushables(dt);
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
        // 2b. Cuerpos movidos por script: un choque lateral no puede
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
        self.collision_events.clear();
        self.collision_exits.clear();
        self.trigger_exits.clear();
        let by_collider: HashMap<ColliderHandle, Entity> = self
            .colliders
            .iter()
            .map(|(entity, handle)| (*handle, *entity))
            .collect();
        for (first, second, is_sensor, started) in collector.take() {
            let (Some(a), Some(b)) = (by_collider.get(&first), by_collider.get(&second)) else {
                continue;
            };
            let event = CollisionEvent {
                a: *a,
                b: *b,
                kind: if is_sensor {
                    CollisionKind::Trigger
                } else {
                    CollisionKind::Contact
                },
            };
            match (started, is_sensor) {
                // Entradas: contactos y disparadores comparten lista (la
                // distingue `kind`), como hasta ahora.
                (true, _) => self.collision_events.push(event),
                // Salidas: un contacto terminado no es lo mismo que un
                // disparador abandonado; el anfitrión los reparte a
                // `on_collision_exit` y `on_trigger_exit`.
                (false, true) => self.trigger_exits.push(event),
                (false, false) => self.collision_exits.push(event),
            }
        }
        // 3. Dinámicos (y no empujables de caída manual): la simulación
        // manda; se escribe la pose de vuelta al Transform LOCAL conservando
        // la escala de la entidad.
        let mut moved = false;
        for (entity, handle) in &self.bodies {
            let Some(body) = self.world.bodies.get(*handle) else {
                continue;
            };
            let manual_fixed = body.is_fixed()
                && self.non_pushable.contains(entity)
                && !self.script_owned.contains(entity);
            if !body.is_dynamic() && !manual_fixed {
                continue;
            }
            let pose = *body.position();
            let Some(local) = world.transform_of(*entity) else {
                continue;
            };
            let new_global = Mat4::from_rotation_translation(
                from_rapier_rotation(pose.rotation),
                from_rapier_vec(pose.translation),
            );
            // La pose de Rapier es mundial: se convierte al espacio local
            // del padre real (identidad solo si la entidad es raíz), sin
            // asumir que el padre está en el origen. Si la entidad tiene
            // `ParentInverse`, se deshace también para conservar la global.
            let parent_global = world
                .parent_of(*entity)
                .and_then(|parent| world.global_transform_of(parent))
                .unwrap_or(Mat4::IDENTITY);
            let parent_inverse = world.parent_inverse_of(*entity).unwrap_or(Mat4::IDENTITY);
            let new_local = parent_inverse.inverse() * parent_global.inverse() * new_global;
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
        // El cubo que cae es empujable: aquí se mide el camino de contactos
        // del solver; el no empujable tiene su propia regresión en
        // `floor_contact_tests` (Fixed-Fixed con pares habilitados).
        world
            .insert(
                cube,
                Physics {
                    pushable: true,
                    ..Default::default()
                },
            )
            .unwrap();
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
        let (mut world, cube) = world_with_floor_and_falling_cube();
        // Como en el test de contacto: el cuerpo que cae es empujable para
        // recorrer el camino de eventos de un cuerpo dinámico del solver.
        world
            .insert(
                cube,
                Physics {
                    pushable: true,
                    ..Default::default()
                },
            )
            .unwrap();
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

    #[test]
    fn a_trigger_reports_its_exit_when_the_body_leaves() {
        let (mut world, cube) = world_with_floor_and_falling_cube();
        world
            .insert(
                cube,
                Physics {
                    pushable: true,
                    ..Default::default()
                },
            )
            .unwrap();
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
        // El disparador no frena al cubo: cae a través y termina el
        // solapamiento.
        let mut exits = Vec::new();
        for _ in 0..240 {
            simulation.step(&mut world, FIXED_STEP);
            exits.extend(simulation.drain_trigger_exits());
        }
        assert!(
            exits
                .iter()
                .any(|event| event.kind == CollisionKind::Trigger
                    && ((event.a == cube && event.b == floor)
                        || (event.a == floor && event.b == cube))),
            "salida del disparador: {exits:?}"
        );
        assert!(
            simulation.drain_trigger_exits().is_empty(),
            "se entrega una vez"
        );
    }

    #[test]
    fn a_contact_reports_its_exit_when_the_bodies_separate() {
        let (mut world, cube) = world_with_floor_and_falling_cube();
        world
            .insert(
                cube,
                Physics {
                    pushable: true,
                    ..Default::default()
                },
            )
            .unwrap();
        let mut simulation = PhysicsSimulation::from_world(&world, &HashMap::new());
        let mut contacts = Vec::new();
        for _ in 0..240 {
            simulation.step(&mut world, FIXED_STEP);
            contacts.extend(simulation.drain_collision_events());
        }
        assert!(!contacts.is_empty(), "primero hay contacto");
        assert!(simulation.drain_collision_exits().is_empty());
        // Separar el cuerpo del suelo termina el contacto.
        simulation.set_body_pose(cube, Vec3::new(0.0, 10.0, 0.0), Quat::IDENTITY);
        let mut exits = Vec::new();
        for _ in 0..5 {
            simulation.step(&mut world, FIXED_STEP);
            exits.extend(simulation.drain_collision_exits());
        }
        assert!(
            exits
                .iter()
                .any(|event| event.kind == CollisionKind::Contact
                    && (event.a == cube || event.b == cube)),
            "salida del contacto: {exits:?}"
        );
        assert!(
            simulation.drain_collision_exits().is_empty(),
            "se entrega una vez"
        );
    }

    /// Un cambio del componente Collider (escala, offset, disparador) se
    /// aplica a Rapier en el mismo paso con `refresh_collider`.
    #[test]
    fn refreshing_a_collider_applies_scale_offset_and_trigger() {
        let (mut world, cube) = world_with_floor_and_falling_cube();
        world
            .insert(
                cube,
                Physics {
                    pushable: true,
                    ..Default::default()
                },
            )
            .unwrap();
        let floor = world
            .entities()
            .into_iter()
            .find(|entity| world.physics_of(*entity).is_none())
            .expect("suelo");
        let mut simulation = PhysicsSimulation::from_world(&world, &HashMap::new());
        let before = simulation.collider_aabb(cube).expect("collider del cubo");
        let mut collider = world.collider_of(cube).expect("Collider");
        collider.scale = Vec3::splat(2.0);
        collider.offset = Vec3::new(1.0, 0.0, 0.0);
        collider.is_trigger = true;
        world.insert(cube, collider).unwrap();
        simulation.refresh_collider(&world, cube, &HashMap::new());
        // Rapier aplica la pose local nueva en el siguiente paso.
        simulation.step(&mut world, FIXED_STEP);
        let after = simulation.collider_aabb(cube).expect("collider del cubo");
        let size_before = before.1 - before.0;
        let size_after = after.1 - after.0;
        assert!(
            (size_after.x - size_before.x * 2.0).abs() < 1e-3,
            "la escala del collider se aplica: {size_before:?} -> {size_after:?}"
        );
        let center_shift = (after.0 + after.1) * 0.5 - (before.0 + before.1) * 0.5;
        assert!(
            (center_shift.x - 1.0).abs() < 1e-3,
            "el offset mueve el collider: {center_shift:?}"
        );
        // Ya es sensor: el contacto con el suelo se reporta como disparador.
        let mut events = Vec::new();
        for _ in 0..240 {
            simulation.step(&mut world, FIXED_STEP);
            events.extend(simulation.drain_collision_events());
        }
        let involves = |event: &CollisionEvent| {
            (event.a == cube && event.b == floor) || (event.a == floor && event.b == cube)
        };
        assert!(
            events
                .iter()
                .any(|event| event.kind == CollisionKind::Trigger && involves(event)),
            "disparador reportado: {events:?}"
        );
        assert!(
            !events
                .iter()
                .any(|event| event.kind == CollisionKind::Contact && involves(event)),
            "un sensor no genera contacto: {events:?}"
        );
    }

    /// Regresión: refrescar el collider varias veces (escala y offset
    /// distintos) nunca acumula colliders: el cuerpo conserva uno solo y el
    /// AABB activo es el del último estado.
    #[test]
    fn refreshing_a_collider_repeatedly_keeps_a_single_collider() {
        let (mut world, cube) = world_with_floor_and_falling_cube();
        let mut simulation = PhysicsSimulation::from_world(&world, &HashMap::new());
        let body_handle = *simulation.bodies.get(&cube).expect("cuerpo");
        let collider_handle = *simulation.colliders.get(&cube).expect("collider");
        let collider_count = |simulation: &PhysicsSimulation| {
            simulation
                .world
                .bodies
                .get(body_handle)
                .expect("cuerpo")
                .colliders()
                .len()
        };
        assert_eq!(collider_count(&simulation), 1);
        for (scale, offset) in [(2.0, 1.0), (3.0, -2.0), (4.0, 0.5)] {
            let mut collider = world.collider_of(cube).expect("Collider");
            collider.scale = Vec3::splat(scale);
            collider.offset = Vec3::new(offset, 0.0, 0.0);
            world.insert(cube, collider).unwrap();
            simulation.refresh_collider(&world, cube, &HashMap::new());
            assert_eq!(
                collider_count(&simulation),
                1,
                "un solo collider tras refrescar con escala {scale}"
            );
            assert_eq!(
                simulation.colliders.get(&cube),
                Some(&collider_handle),
                "el mapeo del cubo es siempre el mismo handle"
            );
        }
        assert_eq!(
            simulation.collider_inventory(),
            (2, 2),
            "suelo y cubo: un collider de Rapier por entidad, sin huérfanos"
        );
        // La pose local nueva se aplica en el siguiente paso.
        simulation.step(&mut world, FIXED_STEP);
        let (min, max) = simulation.collider_aabb(cube).expect("collider");
        assert!(
            ((max - min).x - 4.0).abs() < 1e-3,
            "el AABB es el del último estado: {:?}",
            max - min
        );
        let center = (min + max) * 0.5;
        assert!(
            (center.x - 0.5).abs() < 1e-3,
            "el offset es el último: {center:?}"
        );
    }

    /// Un cambio del componente Physics (gravedad, empujable) se aplica al
    /// cuerpo en el mismo paso con `refresh_body`.
    #[test]
    fn refreshing_a_body_applies_gravity_and_pushable() {
        let (mut world, cube) = world_with_floor_and_falling_cube();
        let mut simulation = PhysicsSimulation::from_world(&world, &HashMap::new());
        let mut body = world.physics_of(cube).expect("Physics");
        body.use_gravity = false;
        world.insert(cube, body).unwrap();
        simulation.refresh_body(&world, cube);
        for _ in 0..30 {
            simulation.step(&mut world, FIXED_STEP);
        }
        let y = world.transform_of(cube).unwrap().translation.y;
        assert!((y - 3.0).abs() < 1e-3, "sin gravedad no cae: y={y}");
        let mut body = world.physics_of(cube).expect("Physics");
        body.use_gravity = true;
        body.pushable = true;
        world.insert(cube, body).unwrap();
        simulation.refresh_body(&world, cube);
        for _ in 0..30 {
            simulation.step(&mut world, FIXED_STEP);
        }
        let y = world.transform_of(cube).unwrap().translation.y;
        assert!(y < 3.0, "con gravedad vuelve a caer: y={y}");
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
            simulation.non_pushable.contains(&cube) && !simulation.script_owned.contains(&cube),
            "el cubo sigue en el modo inamovible del motor (nunca liberado a Dynamic)"
        );
        assert!(
            simulation.script_owned.contains(&player),
            "el jugador movido por script sí se libera a Dynamic"
        );
    }

    /// Regresión del reporte: un jugador no empujable (el valor por defecto
    /// de `Physics`), movido cada paso por script contra un cubo no
    /// empujable, NO sale volando: antes salía disparado a y ≈ 7.15 en 30
    /// pasos. El cubo tampoco se mueve ni un milímetro.
    #[test]
    fn a_non_pushable_player_pressing_a_non_pushable_cube_never_flies() {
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
                    translation: Vec3::new(-2.0, 0.5, 0.0),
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
        let spawn_y = world.transform_of(player).unwrap().translation.y;
        // Asentar: el cubo cae sus 2,7 mm de gravedad hasta apoyarse.
        for _ in 0..60 {
            simulation.step(&mut world, FIXED_STEP);
        }
        let cube_before = world.transform_of(cube).unwrap().translation;
        let mut max_y = f32::MIN;
        let mut max_speed = 0.0f32;
        for step in 0..120 {
            simulation.set_body_velocity(player, Vec3::new(4.0, 0.0, 0.0));
            simulation.step(&mut world, FIXED_STEP);
            let player_position = world.transform_of(player).unwrap().translation;
            let cube_position = world.transform_of(cube).unwrap().translation;
            assert!(
                (cube_position - cube_before).length() < 1e-3,
                "paso {step}: el cubo no empujable se movió: {cube_before:?} -> {cube_position:?}"
            );
            assert!(
                player_position.y >= 0.0,
                "paso {step}: el jugador atraviesa el suelo: y = {}",
                player_position.y
            );
            assert!(
                player_position.y <= spawn_y + 0.05,
                "paso {step}: el jugador sale volando: y = {}",
                player_position.y
            );
            assert!(
                player_position.x < cube_position.x - 0.6,
                "paso {step}: el jugador atraviesa el cubo: x = {}",
                player_position.x
            );
            max_y = max_y.max(player_position.y);
            max_speed = max_speed.max(
                simulation
                    .body_velocity(player)
                    .map(|velocity| velocity.length())
                    .unwrap_or(0.0),
            );
        }
        assert!(max_y <= spawn_y + 0.05, "altura máxima {max_y}");
        assert!(max_speed < 6.0, "velocidad máxima contenida: {max_speed}");
    }

    /// Dos no empujables en el aire (uno empujado por script en X): no se
    /// atraviesan y el empujado no gana altura de vuelo. Antes, ambos tenían
    /// X/Z bloqueado y se cruzaban resolviendo la presión en Y.
    #[test]
    fn non_pushable_bodies_do_not_cross_each_other() {
        let mut world = World::new();
        let anchor = world.spawn();
        world
            .insert(
                anchor,
                Transform {
                    translation: Vec3::new(0.0, 3.0, 0.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world.insert(anchor, Collider::default()).unwrap();
        world
            .insert(
                anchor,
                Physics {
                    pushable: false,
                    ..Default::default()
                },
            )
            .unwrap();
        let pusher = world.spawn();
        world
            .insert(
                pusher,
                Transform {
                    translation: Vec3::new(-1.5, 3.0, 0.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world.insert(pusher, Collider::default()).unwrap();
        world
            .insert(
                pusher,
                Physics {
                    pushable: false,
                    ..Default::default()
                },
            )
            .unwrap();
        world.propagate();
        let mut simulation = PhysicsSimulation::from_world(&world, &HashMap::new());
        let anchor_before = world.transform_of(anchor).unwrap().translation;
        simulation.set_body_velocity(pusher, Vec3::new(5.0, 0.0, 0.0));
        for step in 0..90 {
            simulation.step(&mut world, FIXED_STEP);
            let anchor_position = world.transform_of(anchor).unwrap().translation;
            let pusher_position = world.transform_of(pusher).unwrap().translation;
            assert!(
                (anchor_position.x - anchor_before.x).abs() < 1e-4
                    && (anchor_position.z - anchor_before.z).abs() < 1e-4,
                "paso {step}: el ancla no se mueve en X/Z: {anchor_position:?}"
            );
            assert!(
                pusher_position.x < anchor_position.x - 0.5,
                "paso {step}: el empujador atraviesa el ancla: {:?}",
                pusher_position
            );
            assert!(
                pusher_position.y <= 3.25,
                "paso {step}: el empujador sale lanzado hacia arriba: {}",
                pusher_position.y
            );
        }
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
            !simulation.script_owned.contains(&capsule),
            "una cápsula empujable movida por script nunca entra en el modo de script de los no empujables"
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
            x_after_impulse > x_after_velocity + 0.05,
            "apply_impulse también lo mueve: {x_after_velocity} -> {x_after_impulse}"
        );
    }
}

#[cfg(test)]
mod floor_contact_tests {
    use super::*;
    use gn_scene::{Collider, ColliderShape, Physics, Transform};

    /// Suelo estático de 10x10 con la cara superior en Y=0 (Plano o caja de
    /// 0.4 m de grosor) y un cuerpo Dynamic por defecto (no empujable) con
    /// la forma pedida, colocado en `spawn`.
    fn floor_and_body(
        floor_shape: ColliderShape,
        body_shape: ColliderShape,
        spawn: Vec3,
    ) -> (World, Entity, Entity) {
        let mut world = World::new();
        let floor = world.spawn();
        let (floor_translation, floor_scale) = match floor_shape {
            ColliderShape::Box => (Vec3::new(0.0, -0.2, 0.0), Vec3::new(10.0, 0.4, 10.0)),
            _ => (Vec3::ZERO, Vec3::new(10.0, 1.0, 10.0)),
        };
        world
            .insert(
                floor,
                Transform {
                    translation: floor_translation,
                    ..Default::default()
                },
            )
            .unwrap();
        world
            .insert(
                floor,
                Collider {
                    shape: floor_shape,
                    scale: floor_scale,
                    ..Default::default()
                },
            )
            .unwrap();
        let body = world.spawn();
        world
            .insert(
                body,
                Transform {
                    translation: spawn,
                    ..Default::default()
                },
            )
            .unwrap();
        world
            .insert(
                body,
                Collider {
                    shape: body_shape,
                    ..Default::default()
                },
            )
            .unwrap();
        world.insert(body, Physics::default()).unwrap();
        world.propagate();
        (world, floor, body)
    }

    fn involves(event: &CollisionEvent, a: Entity, b: Entity) -> bool {
        (event.a == a && event.b == b) || (event.a == b && event.b == a)
    }

    /// Un cuerpo Dynamic no empujable (el valor por defecto de `Physics`)
    /// aterriza en un Plano y en una caja, y `on_collision` recibe el
    /// contacto en ambos casos (antes los pares Fixed-Fixed se filtraban).
    #[test]
    fn a_dynamic_body_reports_contact_when_landing_on_plane_and_box() {
        for floor_shape in [ColliderShape::Plane, ColliderShape::Box] {
            for body_shape in [ColliderShape::Capsule, ColliderShape::Box] {
                let (mut world, floor, body) =
                    floor_and_body(floor_shape, body_shape, Vec3::new(0.0, 1.0, 0.0));
                let mut simulation = PhysicsSimulation::from_world(&world, &HashMap::new());
                let mut contacted = false;
                for _ in 0..120 {
                    simulation.step(&mut world, FIXED_STEP);
                    for event in simulation.drain_collision_events() {
                        if event.kind == CollisionKind::Contact && involves(&event, body, floor) {
                            contacted = true;
                        }
                    }
                }
                assert!(
                    contacted,
                    "contacto cuerpo-suelo reportado ({floor_shape:?}, {body_shape:?})"
                );
                let rest_y = world.transform_of(body).unwrap().translation.y;
                assert!(
                    (rest_y - 0.5).abs() < 2e-3,
                    "descansa sobre Y=0 sin incrustarse ({floor_shape:?}, {body_shape:?}): {rest_y}"
                );
                let (min, _) = simulation.collider_aabb(body).expect("collider del cuerpo");
                assert!(
                    min.y >= -1e-3,
                    "el AABB no penetra el suelo ({floor_shape:?}, {body_shape:?}): {}",
                    min.y
                );
            }
        }
    }

    /// Regresión: el jugador Dynamic (cápsula, Physics por defecto) aterriza
    /// y puede saltar con `apply_impulse(0, 10, 0)` mientras se mueve en X
    /// cada paso; no se queda pegado ni clavado en el suelo, en Plano y caja.
    #[test]
    fn a_landed_player_jumps_with_an_impulse_while_moving_horizontally() {
        for floor_shape in [ColliderShape::Plane, ColliderShape::Box] {
            let (mut world, _floor, player) = floor_and_body(
                floor_shape,
                ColliderShape::Capsule,
                Vec3::new(0.0, 1.0, 0.0),
            );
            let mut simulation = PhysicsSimulation::from_world(&world, &HashMap::new());
            for _ in 0..90 {
                simulation.step(&mut world, FIXED_STEP);
            }
            let rest = world.transform_of(player).unwrap().translation;
            assert!(
                (rest.y - 0.5).abs() < 2e-3,
                "aterrizó en el suelo ({floor_shape:?}): {rest:?}"
            );
            simulation.apply_impulse(player, Vec3::new(0.0, 10.0, 0.0));
            assert!(
                simulation.body_velocity(player).is_some_and(|v| v.y > 0.5),
                "el impulso da velocidad vertical positiva al instante ({floor_shape:?}): {:?}",
                simulation.body_velocity(player)
            );
            let mut max_y = rest.y;
            for step in 0..30 {
                let vy = simulation
                    .body_velocity(player)
                    .map(|velocity| velocity.y)
                    .unwrap_or(0.0);
                simulation.set_body_velocity(player, Vec3::new(3.0, vy, 0.0));
                simulation.step(&mut world, FIXED_STEP);
                let position = world.transform_of(player).unwrap().translation;
                assert!(
                    position.y >= 0.0,
                    "paso {step}: no atraviesa el suelo ({floor_shape:?}): {}",
                    position.y
                );
                max_y = max_y.max(position.y);
            }
            let after = world.transform_of(player).unwrap().translation;
            assert!(
                max_y > rest.y + 0.5,
                "el salto despega del suelo ({floor_shape:?}): {max_y} vs {}",
                rest.y
            );
            assert!(
                after.x > 0.5,
                "el movimiento horizontal continúa durante el salto ({floor_shape:?}): {}",
                after.x
            );
        }
    }

    /// Un cuerpo dinámico hijo de un padre desplazado y rotado 90° en Y: la
    /// pose mundial que devuelve Rapier se convierte al espacio local del
    /// padre real (`parent_global.inverse()`), no asumiendo padre identidad.
    #[test]
    fn dynamic_child_body_pose_uses_the_real_parent_global_matrix() {
        let mut world = World::new();
        let parent = world.spawn();
        world
            .insert(
                parent,
                Transform {
                    translation: Vec3::new(10.0, 2.0, -3.0),
                    rotation: Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
                    scale: Vec3::ONE,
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
        world.insert(child, Collider::default()).unwrap();
        world
            .insert(
                child,
                Physics {
                    use_gravity: false,
                    pushable: true,
                    ..Default::default()
                },
            )
            .unwrap();
        world.propagate();
        let initial_world = world
            .global_transform_of(child)
            .unwrap()
            .transform_point3(Vec3::ZERO);
        assert!(
            (initial_world - Vec3::new(10.0, 2.0, -4.0)).length() < 1e-4,
            "hijo (1,0,0) con padre en (10,2,-3) rotado 90°Y debe nacer en (10,2,-4): {initial_world:?}"
        );

        let mut simulation = PhysicsSimulation::from_world(&world, &HashMap::new());
        simulation.set_body_velocity(child, Vec3::new(0.0, 0.0, -2.0));
        simulation.step(&mut world, FIXED_STEP);
        let (body_translation, body_rotation) = simulation.body_pose(child).expect("cuerpo hijo");
        assert!(
            (body_translation - initial_world).length() > 0.01,
            "el cuerpo dinámico se movió en mundo: {body_translation:?} vs {initial_world:?}"
        );
        let expected_world = Mat4::from_rotation_translation(body_rotation, body_translation);
        let child_global = world.global_transform_of(child).unwrap();
        assert!(
            child_global.abs_diff_eq(expected_world, 1e-3),
            "la global propagada coincide con la pose mundial de Rapier: {child_global:?} vs {expected_world:?}"
        );
        let parent_inverse = world.global_transform_of(parent).unwrap().inverse();
        let local = world.transform_of(child).unwrap();
        assert!(
            (parent_inverse * expected_world).abs_diff_eq(local.matrix(), 1e-3),
            "el Transform local guardado es padre⁻¹ * pose mundial: {local:?}"
        );
    }

    /// Un jugador que nace ligeramente incrustado en el suelo (cara inferior
    /// por debajo de Y=0) se despenetra hasta apoyarse y también puede saltar.
    #[test]
    fn a_player_spawned_inside_the_floor_recovers_and_can_jump() {
        for floor_shape in [ColliderShape::Plane, ColliderShape::Box] {
            for spawn_y in [0.499, 0.49, 0.4] {
                let (mut world, _floor, player) = floor_and_body(
                    floor_shape,
                    ColliderShape::Capsule,
                    Vec3::new(0.0, spawn_y, 0.0),
                );
                let mut simulation = PhysicsSimulation::from_world(&world, &HashMap::new());
                for _ in 0..30 {
                    simulation.step(&mut world, FIXED_STEP);
                }
                let rest_y = world.transform_of(player).unwrap().translation.y;
                assert!(
                    (rest_y - 0.5).abs() < 2e-3,
                    "se despenetra hasta apoyarse ({floor_shape:?}, spawn {spawn_y}): {rest_y}"
                );
                simulation.apply_impulse(player, Vec3::new(0.0, 10.0, 0.0));
                assert!(
                    simulation.body_velocity(player).is_some_and(|v| v.y > 0.5),
                    "puede saltar tras recuperarse ({floor_shape:?}, spawn {spawn_y}): {:?}",
                    simulation.body_velocity(player)
                );
                let mut max_y = rest_y;
                for _ in 0..15 {
                    simulation.step(&mut world, FIXED_STEP);
                    max_y = max_y.max(world.transform_of(player).unwrap().translation.y);
                }
                assert!(
                    max_y > rest_y + 0.5,
                    "el salto gana altura ({floor_shape:?}, spawn {spawn_y}): {max_y} vs {rest_y}"
                );
            }
        }
    }
}
