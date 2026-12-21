//! Aplicación del editor sobre eframe/egui (D80).
//!
//! La conversación con la ventana vive solo aquí: la lógica (escena,
//! jerarquía, navegación) está en módulos puros y el renderer Vulkan no
//! depende de la ventana porque dibuja offscreen y devuelve píxeles.
//! Repintado bajo demanda: el viewport solo se re-renderiza cuando la
//! cámara se mueve, cambia el tamaño del panel o es el primer frame;
//! mientras dura la navegación con el botón derecho se pide repintado
//! continuo (equivalente editor a `HeldAction::CameraNav`, D67).

use std::sync::Arc;

use eframe::egui;
use gn_core::store::{Handle, MaterialTag, MeshTag};
use gn_i18n::{I18n, TextKey};
use gn_log::{debug, error, info, warn};
use gn_platform::KeyEvent;
use gn_rhi::{Context, DrawItem, PickItem, Renderer, plane_mesh};
use gn_scene::World;
use winit::keyboard::KeyCode;

use crate::{
    hierarchy,
    history::EntityRegistry as _,
    nav::ViewportNav,
    project::ProjectFileKind,
    scene,
    selection::{Selection, click_pixel, entity_at_color, pick_items},
};

/// Argumentos de línea de comandos del editor ya parseados (4e etapa 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EditorFlags {
    /// Salir tras N frames (modo humo, como siempre).
    pub exit_after_frames: Option<u64>,
    /// Añadir una segunda luz con sombra a la escena demo al arrancar
    /// (`--second-light`): la escena por defecto no cambia sin el flag.
    pub second_light: bool,
    /// Añadir un padre con dos hijos a la demo al arrancar
    /// (`--demo-hierarchy`, 5h): sin el flag, la demo es la de siempre.
    pub demo_hierarchy: bool,
}

/// Argumentos de línea de comandos ya sin el nombre del programa.
pub fn parse_exit_after_frames(args: &[String]) -> Result<Option<u64>, String> {
    parse_editor_flags(args).map(|flags| flags.exit_after_frames)
}

/// Parsea los flags del editor: `--exit-after-frames N` (humo) y
/// `--second-light` (4e etapa 2: segunda luz con sombra al arrancar).
pub fn parse_editor_flags(args: &[String]) -> Result<EditorFlags, String> {
    let mut flags = EditorFlags::default();
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if arg == "--exit-after-frames" {
            let value = args
                .get(index + 1)
                .ok_or_else(|| "--exit-after-frames necesita un valor (frames >= 1)".to_string())?;
            let frames: u64 = value.parse().map_err(|_| {
                format!("--exit-after-frames debe ser un entero >= 1 (recibido {value})")
            })?;
            if frames == 0 {
                return Err("--exit-after-frames debe ser un entero >= 1 (recibido 0)".to_string());
            }
            flags.exit_after_frames = Some(frames);
            index += 2;
        } else if arg == "--second-light" {
            flags.second_light = true;
            index += 1;
        } else if arg == "--demo-hierarchy" {
            flags.demo_hierarchy = true;
            index += 1;
        } else {
            return Err(format!(
                "argumento no reconocido: {arg} (uso: gn-editor [--exit-after-frames N] [--second-light] [--demo-hierarchy])"
            ));
        }
    }
    Ok(flags)
}

/// Traduce una tecla de egui (física si está disponible) a `KeyCode` de
/// winit, solo para las teclas de movimiento de `MOVEMENT_KEYS` (D57/D73).
/// El resto devuelve `None`: la navegación es la única entrada de teclado
/// del viewport en esta etapa.
fn winit_code(key: egui::Key) -> Option<KeyCode> {
    use KeyCode as W;
    Some(match key {
        egui::Key::A => W::KeyA,
        egui::Key::S => W::KeyS,
        egui::Key::D => W::KeyD,
        egui::Key::W => W::KeyW,
        egui::Key::E => W::KeyE,
        egui::Key::Q => W::KeyQ,
        egui::Key::C => W::KeyC,
        egui::Key::Space => W::Space,
        egui::Key::ShiftLeft => W::ShiftLeft,
        egui::Key::ControlLeft => W::ControlLeft,
        _ => return None,
    })
}

/// Todas las luces del mundo convertidas al espejo del renderer
/// (4e etapa 2): el Viewport ilumina con todas, cada una con su
/// marca de sombra, en el orden de `World::directional_lights`.
fn directional_lights_for_renderer(world: &World) -> Vec<gn_rhi::DirectionalLightData> {
    world
        .directional_lights()
        .into_iter()
        .map(|luz| gn_rhi::DirectionalLightData {
            direction: luz.direction,
            color: luz.color,
            intensity: luz.intensity,
            casts_shadow: luz.casts_shadow,
        })
        .collect()
}

/// ¿Hay que recrear la textura del viewport en vez de actualizarla con
/// `TextureHandle::set`? Sí cuando el tamaño cambia (D81).
fn texture_recreate_needed(current: (u32, u32), new: (u32, u32)) -> bool {
    current != new
}

/// Delta de ratón para la cámara: el movimiento relativo (`MouseMoved`)
/// manda cuando el cursor está capturado por grab (ahí la posición no se
/// mueve); si no hay eventos relativos, se usa el delta del puntero.
fn choose_delta(mouse_moved: (f32, f32), pointer_delta: (f32, f32)) -> (f32, f32) {
    if mouse_moved != (0.0, 0.0) {
        mouse_moved
    } else {
        pointer_delta
    }
}

/// Objeto creable desde el menú de la Jerarquía (5h).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CreateKind {
    /// Entidad sin componentes (ni Transform ni malla).
    Empty,
    /// Carpeta organizativa: agrupa entidades, sin componentes.
    Folder,
    /// Cámara: Transform + componente Camera.
    Camera,
    Cube,
    Sphere,
    Capsule,
    Plane,
    Light,
}

impl CreateKind {
    /// Descriptor semántico de la malla del tipo (para guardar la
    /// escena): la luz no tiene malla.
    fn mesh_source(self) -> Option<gn_scene::MeshSource> {
        match self {
            CreateKind::Empty => None,
            CreateKind::Folder => None,
            CreateKind::Camera => None,
            CreateKind::Cube => Some(gn_scene::MeshSource::Cube),
            CreateKind::Sphere => Some(gn_scene::MeshSource::Sphere),
            CreateKind::Capsule => Some(gn_scene::MeshSource::Capsule),
            CreateKind::Plane => Some(gn_scene::MeshSource::Plane),
            CreateKind::Light => None,
        }
    }

    /// Tipo creable que reconstruye una malla guardada, si es una
    /// primitiva (los modelos se resuelven por ruta, no por tipo).
    fn from_mesh_source(source: &gn_scene::MeshSource) -> Option<Self> {
        Some(match source {
            gn_scene::MeshSource::Cube => CreateKind::Cube,
            gn_scene::MeshSource::Sphere => CreateKind::Sphere,
            gn_scene::MeshSource::Capsule => CreateKind::Capsule,
            gn_scene::MeshSource::Plane => CreateKind::Plane,
            gn_scene::MeshSource::Model(_) | gn_scene::MeshSource::Unassigned => return None,
        })
    }
}

/// Acción elegida en el menú Archivo, aplicada tras la pasada de paneles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileAction {
    Save,
    Open,
    OpenProject,
    NewProject,
}

/// Pestaña del área central: el Viewport libre del editor, la vista previa
/// de la cámara de la escena o un archivo Lua abierto en el editor de
/// código (por su ruta relativa al proyecto, con barras `/`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
enum CentralTab {
    #[default]
    Viewport,
    Camera,
    Lua(String),
}

/// Paso fijo de la simulación del Modo Play (base para física y scripts).
const FIXED_STEP: f32 = 1.0 / 60.0;

/// Modo Play activo: un mundo de simulación efímero clonado de la escena.
/// El mundo del editor no se toca: al parar se descarta esta copia.
struct PlayMode {
    /// Copia efímera de la escena.
    world: gn_scene::World,
    /// Simulación física del snapshot (Rapier): se crea al arrancar y se
    /// destruye con el PlayMode al parar.
    physics: Option<gn_physics::PhysicsSimulation>,
    /// Máquinas de Lua del Play (una instancia por componente Script): se
    /// crean al arrancar y se destruyen enteras al parar.
    scripts: gn_script::ScriptManager,
    /// Entrada congelada del frame que ven los scripts (vacía en pausa).
    input: gn_script::InputSnapshot,
    /// Reloj acumulado de la simulación en segundos (`time.elapsed`).
    elapsed: f64,
    /// Último error de script, que el editor enseña en la barra de estado.
    last_script_error: Option<String>,
    /// Pestaña abierta al pulsar Play (se restaura al parar).
    previous_tab: CentralTab,
    /// Acumulador del bucle de paso fijo.
    accumulator: f32,
    /// ¿Simulación en pausa? El tiempo se congela pero la escena se
    /// sigue pudiendo inspeccionar.
    paused: bool,
    /// Pasos fijos ejecutados (tests y profiler futuro).
    fixed_steps: u64,
    /// Audio del Modo Play: mezclador, caché de muestras y oyente. Se
    /// destruye con el Play (al parar se detienen todos los canales); sin
    /// dispositivo de salida queda en silencio sin romper nada.
    audio: gn_audio::AudioEngine,
    /// Raíz del proyecto contra la que se resuelven las rutas de audio de
    /// los scripts (`assets/audio/...`).
    asset_root: std::path::PathBuf,
    /// Handle de audio repartido por Lua -> handle del motor de audio.
    audio_handles: std::collections::HashMap<u64, u64>,
    /// Mallas de colisión en CPU de la copia del Play: si un script cambia el
    /// Collider, el collider de Rapier se reconstruye con la misma forma.
    collision_meshes: std::collections::HashMap<gn_scene::Entity, gn_physics::CollisionMesh>,
}

impl PlayMode {
    fn new(world: gn_scene::World) -> Self {
        Self {
            world,
            physics: None,
            scripts: gn_script::ScriptManager::new(),
            input: gn_script::InputSnapshot::default(),
            elapsed: 0.0,
            last_script_error: None,
            previous_tab: CentralTab::Viewport,
            accumulator: 0.0,
            paused: false,
            fixed_steps: 0,
            audio: gn_audio::AudioEngine::new(),
            asset_root: std::path::PathBuf::new(),
            audio_handles: std::collections::HashMap::new(),
            collision_meshes: std::collections::HashMap::new(),
        }
    }

    /// Guarda la entrada del frame (el editor la captura de egui; en pausa
    /// llega vacía). Los scripts la ven como `input`.
    fn set_input(&mut self, input: gn_script::InputSnapshot) {
        self.input = input;
    }

    /// Estado de las entidades tal como lo ven los scripts: Transform
    /// global (posición y rotación) + escala local + velocidad del cuerpo.
    fn script_context(&self, delta: f32) -> gn_script::FrameContext {
        gn_script::FrameContext {
            delta,
            elapsed: self.elapsed,
            input: self.input.clone(),
            entities: self
                .world
                .entities()
                .into_iter()
                .map(|entity| {
                    let global = self
                        .world
                        .global_transform_of(entity)
                        .or_else(|| self.world.transform_of(entity).map(|local| local.matrix()))
                        .unwrap_or(gn_math::Mat4::IDENTITY);
                    let (_, rotation, translation) = global.to_scale_rotation_translation();
                    let scale = self
                        .world
                        .transform_of(entity)
                        .map(|local| local.scale)
                        .unwrap_or(gn_math::Vec3::ONE);
                    gn_script::EntityState {
                        id: u64::from(entity.index()),
                        name: self.world.name_of(entity).unwrap_or_default(),
                        position: translation.to_array(),
                        rotation: crate::inspector::quat_to_degrees(rotation),
                        scale: scale.to_array(),
                        velocity: self
                            .physics
                            .as_ref()
                            .and_then(|physics| physics.body_velocity(entity))
                            .map(|velocity| velocity.to_array()),
                        collider: self.world.collider_of(entity).map(|collider| {
                            gn_script::ColliderState {
                                offset: collider.offset.to_array(),
                                scale: collider.scale.to_array(),
                                is_trigger: collider.is_trigger,
                            }
                        }),
                        light: self.world.directional_light_of(entity).map(|light| {
                            gn_script::LightState {
                                color: light.color,
                                intensity: light.intensity,
                                // Las DirectionalLight no tienen rango;
                                // reservado para una futura PointLight.
                                range: None,
                            }
                        }),
                        physics: self.world.physics_of(entity).map(|physics| {
                            gn_script::PhysicsState {
                                use_gravity: physics.use_gravity,
                                mass: physics.mass,
                                pushable: physics.pushable,
                            }
                        }),
                    }
                })
                .collect(),
        }
    }

    /// Llama `start()` en cada script (al arrancar el Play).
    fn start_scripts(&mut self) {
        let context = self.script_context(0.0);
        let reports = self.scripts.start(&context);
        self.handle_script_reports(reports);
    }

    /// Aplica lo pedido por los scripts de una tanda: imprime sus logs,
    /// guarda el error (sin parar el Play) y ejecuta sus órdenes.
    fn handle_script_reports(&mut self, reports: Vec<gn_script::CallReport>) {
        let mut commands = Vec::new();
        for report in reports {
            for log in report.logs {
                match log.level {
                    gn_script::LogLevel::Info => info!("[script] {}", log.message),
                    gn_script::LogLevel::Warn => warn!("[script] {}", log.message),
                    gn_script::LogLevel::Error => error!("[script] {}", log.message),
                }
            }
            if let Some(error) = report.error {
                error!("script: {}", error);
                self.last_script_error = Some(error);
            }
            commands.extend(report.commands);
        }
        self.apply_script_commands(commands);
    }

    /// Ejecuta las órdenes de los scripts sobre el mundo efímero y su física.
    fn apply_script_commands(&mut self, commands: Vec<gn_script::HostCommand>) {
        for command in commands {
            match command {
                gn_script::HostCommand::SetName { entity, name } => {
                    if let Some(entity) = self.entity_by_id(entity) {
                        let _ = self.world.insert(entity, gn_scene::Name(name));
                    }
                }
                gn_script::HostCommand::SetPosition { entity, position } => {
                    if let Some(entity) = self.entity_by_id(entity) {
                        let _ = crate::inspector::set_global_position(
                            &mut self.world,
                            entity,
                            gn_math::Vec3::from_array(position),
                        );
                        self.sync_body_pose(entity);
                    }
                }
                gn_script::HostCommand::SetRotation { entity, rotation } => {
                    if let Some(entity) = self.entity_by_id(entity) {
                        let _ = crate::inspector::set_global_rotation(
                            &mut self.world,
                            entity,
                            crate::inspector::quat_from_degrees(rotation),
                        );
                        self.sync_body_pose(entity);
                    }
                }
                gn_script::HostCommand::SetScale { entity, scale } => {
                    if let Some(entity) = self.entity_by_id(entity) {
                        let _ =
                            crate::inspector::set_scale_components(&mut self.world, entity, scale);
                    }
                }
                gn_script::HostCommand::Translate { entity, delta } => {
                    if let Some(entity) = self.entity_by_id(entity)
                        && let Some(global) = self.world.global_transform_of(entity)
                    {
                        let target = global.transform_point3(gn_math::Vec3::ZERO)
                            + gn_math::Vec3::from_array(delta);
                        let _ =
                            crate::inspector::set_global_position(&mut self.world, entity, target);
                        self.sync_body_pose(entity);
                    }
                }
                gn_script::HostCommand::Rotate { entity, delta } => {
                    if let Some(entity) = self.entity_by_id(entity)
                        && let Some(global) = self.world.global_transform_of(entity)
                    {
                        let (_, rotation, _) = global.to_scale_rotation_translation();
                        let _ = crate::inspector::set_global_rotation(
                            &mut self.world,
                            entity,
                            rotation * crate::inspector::quat_from_degrees(delta),
                        );
                        self.sync_body_pose(entity);
                    }
                }
                gn_script::HostCommand::SetVelocity { entity, velocity } => {
                    if let Some(entity) = self.entity_by_id(entity)
                        && let Some(physics) = &mut self.physics
                    {
                        physics.set_body_velocity(entity, gn_math::Vec3::from_array(velocity));
                    }
                }
                gn_script::HostCommand::ApplyImpulse { entity, impulse } => {
                    if let Some(entity) = self.entity_by_id(entity)
                        && let Some(physics) = &mut self.physics
                    {
                        physics.apply_impulse(entity, gn_math::Vec3::from_array(impulse));
                    }
                }
                gn_script::HostCommand::ApplyForce { entity, force } => {
                    if let Some(entity) = self.entity_by_id(entity)
                        && let Some(physics) = &mut self.physics
                    {
                        physics.apply_force(entity, gn_math::Vec3::from_array(force));
                    }
                }
                gn_script::HostCommand::SetColliderOffset { entity, offset } => {
                    if let Some(target) = self.entity_by_id(entity)
                        && let Some(mut collider) = self.world.collider_of(target)
                    {
                        collider.offset = gn_math::Vec3::from_array(offset);
                        let _ = self.world.insert(target, collider);
                        self.refresh_physics_collider(target);
                    }
                }
                gn_script::HostCommand::SetColliderScale { entity, scale } => {
                    if let Some(target) = self.entity_by_id(entity)
                        && let Some(mut collider) = self.world.collider_of(target)
                    {
                        collider.scale = gn_math::Vec3::from_array(scale);
                        let _ = self.world.insert(target, collider);
                        self.refresh_physics_collider(target);
                    }
                }
                gn_script::HostCommand::SetColliderTrigger { entity, is_trigger } => {
                    if let Some(target) = self.entity_by_id(entity)
                        && let Some(mut collider) = self.world.collider_of(target)
                    {
                        collider.is_trigger = is_trigger;
                        let _ = self.world.insert(target, collider);
                        self.refresh_physics_collider(target);
                    }
                }
                gn_script::HostCommand::SetLightColor { entity, color } => {
                    // El renderer relee las luces del mundo en cada frame:
                    // cambiar el componente ya se ve en el Viewport.
                    if let Some(target) = self.entity_by_id(entity)
                        && let Some(mut light) = self.world.directional_light_of(target)
                    {
                        light.color = color;
                        let _ = self.world.insert(target, light);
                    }
                }
                gn_script::HostCommand::SetLightIntensity { entity, intensity } => {
                    if let Some(target) = self.entity_by_id(entity)
                        && let Some(mut light) = self.world.directional_light_of(target)
                    {
                        light.intensity = intensity;
                        let _ = self.world.insert(target, light);
                    }
                }
                gn_script::HostCommand::SetPhysicsGravity {
                    entity,
                    use_gravity,
                } => {
                    if let Some(target) = self.entity_by_id(entity)
                        && let Some(mut body) = self.world.physics_of(target)
                    {
                        body.use_gravity = use_gravity;
                        let _ = self.world.insert(target, body);
                        self.refresh_physics_body(target);
                    }
                }
                gn_script::HostCommand::SetPhysicsMass { entity, mass } => {
                    if let Some(target) = self.entity_by_id(entity)
                        && let Some(mut body) = self.world.physics_of(target)
                    {
                        body.mass = mass;
                        let _ = self.world.insert(target, body);
                        self.refresh_physics_body(target);
                    }
                }
                gn_script::HostCommand::SetPhysicsPushable { entity, pushable } => {
                    if let Some(target) = self.entity_by_id(entity)
                        && let Some(mut body) = self.world.physics_of(target)
                    {
                        body.pushable = pushable;
                        let _ = self.world.insert(target, body);
                        self.refresh_physics_body(target);
                    }
                }
                gn_script::HostCommand::AudioPlay {
                    handle,
                    path,
                    volume,
                    looping,
                } => {
                    let absolute = self.asset_path(&path);
                    let played = if looping {
                        self.audio.play_loop(&absolute, volume)
                    } else {
                        self.audio.play(&absolute, volume)
                    };
                    if let Some(engine) = played {
                        self.audio_handles.insert(handle, engine);
                    }
                }
                gn_script::HostCommand::AudioPlayAt {
                    handle,
                    path,
                    position,
                    volume,
                    max_dist,
                    looping: _,
                } => {
                    let absolute = self.asset_path(&path);
                    let options = gn_audio::SoundOptions::new(
                        volume,
                        max_dist.unwrap_or(gn_audio::DEFAULT_MAX_DISTANCE),
                    );
                    if let Some(engine) =
                        self.audio
                            .play_at(&absolute, gn_math::Vec3::from_array(position), options)
                    {
                        self.audio_handles.insert(handle, engine);
                    }
                }
                gn_script::HostCommand::AudioPlayOn {
                    handle,
                    path,
                    entity,
                    volume,
                    max_dist,
                    looping,
                } => {
                    let absolute = self.asset_path(&path);
                    let options = gn_audio::SoundOptions::new(
                        volume,
                        max_dist.unwrap_or(gn_audio::DEFAULT_MAX_DISTANCE),
                    );
                    let position = self.entity_position(entity).unwrap_or_default();
                    let played = if looping {
                        self.audio.loop_on(&absolute, entity, position, options)
                    } else {
                        self.audio.play_on(&absolute, entity, position, options)
                    };
                    if let Some(engine) = played {
                        self.audio_handles.insert(handle, engine);
                    }
                }
                gn_script::HostCommand::AudioStop { handle } => {
                    if let Some(engine) = self.audio_handles.remove(&handle) {
                        self.audio.stop(engine);
                    }
                }
                gn_script::HostCommand::AudioPause { handle } => {
                    if let Some(engine) = self.audio_handles.get(&handle) {
                        self.audio.pause(*engine);
                    }
                }
                gn_script::HostCommand::AudioResume { handle } => {
                    if let Some(engine) = self.audio_handles.get(&handle) {
                        self.audio.resume(*engine);
                    }
                }
                gn_script::HostCommand::AudioSetVolume { handle, volume } => {
                    if let Some(engine) = self.audio_handles.get(&handle) {
                        self.audio.set_volume(*engine, volume);
                    }
                }
                gn_script::HostCommand::AudioStopAll => {
                    self.audio.stop_all();
                    self.audio_handles.clear();
                }
            }
        }
        self.world.propagate();
    }

    /// Único camino Transform -> cuerpo dinámico: una escritura explícita de
    /// un script sobre `entity.position/rotation` (o translate/rotate)
    /// lleva la pose al cuerpo físico. El resto del Play solo sincroniza
    /// Kinematic (escena -> cuerpo) y escribe de vuelta la pose simulada
    /// (cuerpo -> escena); nunca se sobreescribe un cuerpo Dynamic con el
    /// Transform cada frame.
    fn sync_body_pose(&mut self, entity: gn_scene::Entity) {
        let Some(global) = self.world.global_transform_of(entity) else {
            return;
        };
        let (_, rotation, translation) = global.to_scale_rotation_translation();
        if let Some(physics) = &mut self.physics {
            physics.set_body_pose(entity, translation, rotation);
        }
    }

    /// Reconstruye el collider de Rapier tras un cambio del componente
    /// Collider hecho por un script (forma, offset, escala y sensor).
    fn refresh_physics_collider(&mut self, entity: gn_scene::Entity) {
        if let Some(physics) = &mut self.physics {
            physics.refresh_collider(&self.world, entity, &self.collision_meshes);
        }
    }

    /// Aplica al cuerpo de Rapier los cambios del componente Physics.
    fn refresh_physics_body(&mut self, entity: gn_scene::Entity) {
        if let Some(physics) = &mut self.physics {
            physics.refresh_body(&self.world, entity);
        }
    }

    /// Handle vivo del índice con el que los scripts identifican a una
    /// entidad (el índice no cambia mientras la entidad vive).
    fn entity_by_id(&self, id: u64) -> Option<gn_scene::Entity> {
        self.world
            .entities()
            .into_iter()
            .find(|entity| u64::from(entity.index()) == id)
    }

    /// Reparte los contactos y disparadores del paso a los scripts de las
    /// dos entidades implicadas (`on_collision`/`on_trigger`).
    fn dispatch_collision_events(&mut self, events: Vec<gn_physics::CollisionEvent>) {
        for event in events {
            let name_a = self.world.name_of(event.a).unwrap_or_default();
            let name_b = self.world.name_of(event.b).unwrap_or_default();
            let event_for = |other: String| match event.kind {
                gn_physics::CollisionKind::Contact => gn_script::ScriptEvent::Collision { other },
                gn_physics::CollisionKind::Trigger => gn_script::ScriptEvent::Trigger { other },
            };
            let context = self.script_context(gn_physics::FIXED_STEP);
            let reports =
                self.scripts
                    .event(u64::from(event.a.index()), &event_for(name_b), &context);
            self.handle_script_reports(reports);
            let context = self.script_context(gn_physics::FIXED_STEP);
            let reports =
                self.scripts
                    .event(u64::from(event.b.index()), &event_for(name_a), &context);
            self.handle_script_reports(reports);
        }
    }

    /// Reparte las salidas de contacto o de disparador del paso a los
    /// scripts de las dos entidades implicadas (`on_collision_exit` /
    /// `on_trigger_exit`).
    fn dispatch_collision_exits(&mut self, events: Vec<gn_physics::CollisionEvent>, trigger: bool) {
        for event in events {
            let name_a = self.world.name_of(event.a).unwrap_or_default();
            let name_b = self.world.name_of(event.b).unwrap_or_default();
            let event_for = |other: String| {
                if trigger {
                    gn_script::ScriptEvent::TriggerExit { other }
                } else {
                    gn_script::ScriptEvent::CollisionExit { other }
                }
            };
            let context = self.script_context(gn_physics::FIXED_STEP);
            let reports =
                self.scripts
                    .event(u64::from(event.a.index()), &event_for(name_b), &context);
            self.handle_script_reports(reports);
            let context = self.script_context(gn_physics::FIXED_STEP);
            let reports =
                self.scripts
                    .event(u64::from(event.b.index()), &event_for(name_a), &context);
            self.handle_script_reports(reports);
        }
    }

    /// Avanza el bucle: `update` por frame y `fixed_update` a paso fijo
    /// con acumulador (determinista para la física futura). Si va muy
    /// retrasado se descarta el exceso en vez de acumular pasos.
    fn update(&mut self, dt: f32) {
        // La pausa del Play pausa también los sonidos activos.
        self.audio.set_paused(self.paused);
        if self.paused {
            // En pausa el reloj de simulación no corre.
            return;
        }
        self.elapsed += f64::from(dt);
        // update(dt) de los scripts una vez por frame, antes de los pasos.
        let context = self.script_context(dt);
        let reports = self.scripts.update(&context);
        self.handle_script_reports(reports);
        self.accumulator += dt;
        let mut steps = 0;
        while self.accumulator >= FIXED_STEP && steps < 8 {
            self.fixed_update();
            self.accumulator -= FIXED_STEP;
            steps += 1;
        }
        if steps == 8 {
            self.accumulator = 0.0;
        }
        self.sync_audio();
    }

    /// Sincroniza el audio con la escena del frame: el oyente (y sus oídos)
    /// sigue a la cámara principal activa y los sonidos ligados a entidades
    /// reciben la posición nueva de cada una.
    fn sync_audio(&mut self) {
        if let Some(camera) = self.world.active_camera()
            && let Some(global) = self.world.global_transform_of(camera)
        {
            let (_, rotation, translation) = global.to_scale_rotation_translation();
            self.audio
                .set_listener(gn_audio::Listener::from_camera(translation, rotation));
        }
        let positions: std::collections::HashMap<u64, gn_math::Vec3> = self
            .world
            .entities()
            .into_iter()
            .filter_map(|entity| {
                let global = self.world.global_transform_of(entity)?;
                Some((
                    u64::from(entity.index()),
                    global.to_scale_rotation_translation().2,
                ))
            })
            .collect();
        self.audio.update_followed(&positions);
        // Un canal terminado suelta también su mapeo de handle de Lua.
        let audio = &self.audio;
        self.audio_handles
            .retain(|_, engine| audio.kind_of(*engine).is_some());
    }

    /// Ruta absoluta de un archivo pedido por un script: si no es absoluta
    /// se resuelve contra la raíz del proyecto.
    fn asset_path(&self, path: &str) -> std::path::PathBuf {
        let path = std::path::Path::new(path);
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.asset_root.join(path)
        }
    }

    /// Posición global de una entidad por el id que ven los scripts.
    fn entity_position(&self, id: u64) -> Option<gn_math::Vec3> {
        let entity = self
            .world
            .entities()
            .into_iter()
            .find(|entity| u64::from(entity.index()) == id)?;
        let global = self.world.global_transform_of(entity)?;
        Some(global.to_scale_rotation_translation().2)
    }

    /// Un paso fijo de simulación: scripts (`fixed_update`), física y
    /// eventos de colisión a los scripts.
    fn fixed_update(&mut self) {
        let context = self.script_context(FIXED_STEP);
        let reports = self.scripts.fixed_update(&context);
        self.handle_script_reports(reports);
        // El préstamo de la física termina al recoger las tres colas:
        // después se reparten a los scripts.
        let (enters, contact_exits, trigger_exits) = match &mut self.physics {
            Some(physics) => {
                physics.step(&mut self.world, FIXED_STEP);
                (
                    physics.drain_collision_events(),
                    physics.drain_collision_exits(),
                    physics.drain_trigger_exits(),
                )
            }
            None => (Vec::new(), Vec::new(), Vec::new()),
        };
        self.dispatch_collision_events(enters);
        self.dispatch_collision_exits(contact_exits, false);
        self.dispatch_collision_exits(trigger_exits, true);
        self.fixed_steps += 1;
    }

    /// Avanza exactamente un paso fijo (1/60 s) y queda en pausa: el
    /// botón de paso inspecciona la simulación fotograma a fotograma.
    fn step(&mut self) {
        self.paused = true;
        // Un paso a paso también deja el audio en pausa: lo que arranque un
        // script en este paso no debe sonar hasta reanudar.
        self.audio.set_paused(true);
        self.fixed_update();
    }
}

/// Acción que sustituye la escena actual: con cambios sin guardar se
/// queda pendiente hasta elegir Guardar, Descartar o Cancelar.
#[derive(Debug, Clone, PartialEq, Eq)]
enum PendingFileAction {
    OpenScene(std::path::PathBuf),
    OpenProject(std::path::PathBuf),
    NewProject(std::path::PathBuf),
}

/// Fallo al asignar una textura: se distingue el caso «modelo sin
/// textura» para avisarlo en la UI con i18n.
#[derive(Debug, Clone, PartialEq, Eq)]
enum TextureError {
    /// El modelo elegido no trae textura base embebida (ruta).
    NoEmbeddedTexture(std::path::PathBuf),
    /// Cualquier otro fallo (texto ya explicativo).
    Load(String),
}

impl std::fmt::Display for TextureError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TextureError::NoEmbeddedTexture(path) => {
                write!(f, "{} no tiene textura embebida", path.display())
            }
            TextureError::Load(reason) => write!(f, "{reason}"),
        }
    }
}

/// Contenido del menú contextual de la Jerarquía (5h): los cinco
/// objetos creables (la luz deshabilitada al llegar a las 8) y, si
/// el click fue sobre una fila, «Eliminar». Deja la acción elegida
/// en los locales que pasa quien llama.
#[allow(clippy::too_many_arguments)]
fn hierarchy_create_menu(
    ui: &mut egui::Ui,
    i18n: I18n,
    can_add_light: bool,
    target: Option<gn_scene::Entity>,
    pending_create: &mut Option<CreateKind>,
    pending_delete: &mut Option<gn_scene::Entity>,
    pending_duplicate: &mut Option<gn_scene::Entity>,
    folder_color: Option<&str>,
    pending_folder_color: &mut Option<gn_scene::Entity>,
) {
    let mut item = |ui: &mut egui::Ui, kind: CreateKind, text_key: TextKey| {
        if ui.button(i18n.t(text_key)).clicked() {
            *pending_create = Some(kind);
        }
    };
    item(ui, CreateKind::Empty, TextKey::DemoEmpty);
    item(ui, CreateKind::Folder, TextKey::DemoFolder);
    item(ui, CreateKind::Camera, TextKey::DemoCamera);
    item(ui, CreateKind::Cube, TextKey::PrimitiveCube);
    item(ui, CreateKind::Sphere, TextKey::DemoSphere);
    item(ui, CreateKind::Capsule, TextKey::DemoCapsule);
    item(ui, CreateKind::Plane, TextKey::DemoPlane);
    if ui
        .add_enabled(can_add_light, egui::Button::new(i18n.t(TextKey::DemoLight)))
        .clicked()
    {
        *pending_create = Some(CreateKind::Light);
    }
    if let Some(entity) = target {
        ui.separator();
        if ui.button(i18n.t(TextKey::DuplicateEntity)).clicked() {
            *pending_duplicate = Some(entity);
        }
        if ui.button(i18n.t(TextKey::DeleteEntity)).clicked() {
            *pending_delete = Some(entity);
        }
        // Color del icono, solo para carpetas: abre el popup persistente
        // (paleta, selector visual, RGB y HEX) que se cierra con Esc o
        // clic fuera. El color elegido ahí sí puede confirmarse
        // tranquilamente: el popup no pertenece al menú contextual.
        if folder_color.is_some() {
            ui.separator();
            if ui.button(i18n.t(TextKey::FolderColor)).clicked() {
                *pending_folder_color = Some(entity);
            }
        }
    }
}

/// Edición pedida desde el Inspector (5b), aplicada tras pintar el panel.
#[derive(Debug, Clone)]
enum InspectorEdit {
    Position(usize, f32),
    Rotation(usize, f32),
    Scale(usize, f32),
    /// Transform local completo: edición en el espacio Global, ya
    /// convertida desde el valor global pedido.
    Transform(gn_scene::Transform),
    Reset,
    /// Añadir un componente desde el botón + del panel.
    AddComponent(crate::inspector::ComponentKind),
    /// Quitar un componente desde su cabecera.
    RemoveComponent(crate::inspector::ComponentKind),
    /// Fuente de malla elegida en el componente Mesh (selector o
    /// soltando un modelo del Explorador).
    SetMeshSource(gn_scene::MeshSource),
    /// Textura elegida en el componente Texture (selector o soltando un
    /// archivo del Explorador).
    SetTextureSource(gn_scene::TextureSource),
    /// Propiedades de la cámara editadas (un comando por interacción).
    SetCamera(gn_scene::CameraComponent),
    /// Color completo de la luz desde el selector flotante.
    LightColorAll([f32; 3]),
    /// Intensidad de la luz (4e etapa 2).
    LightIntensity(f32),
    /// Casilla «Proyecta sombra» de la luz (4e etapa 2).
    LightShadow(bool),
    /// Collider editado en el Inspector (un comando por interacción).
    SetCollider(gn_scene::Collider),
    /// Physics editado en el Inspector (un comando por interacción).
    SetPhysics(gn_scene::Physics),
    /// Lista completa de componentes Script tras una acción de sus tarjetas
    /// (asignar archivo, crear, recargar, borrar, duplicar, reordenar o
    /// editar una variable): un solo comando de historial.
    SetScripts(Vec<gn_scene::ScriptEntry>),
    /// Limpiar la matriz padre-inversa de la entidad seleccionada.
    ClearParentInverse,
}

/// Altura de una fila de la Jerarquía en puntos (5d): cómoda para
/// leer y para acertar con el cursor, sin ser una lista de líneas.
const HIERARCHY_ROW_HEIGHT: f32 = 18.0;

/// Tamaño inicial pedido al crear la ventana (puntos de egui).
const INITIAL_WINDOW_SIZE: [f32; 2] = [1280.0, 800.0];

/// Cada cuánto se compara el disco con el árbol del Explorador mientras la
/// ventana tiene foco (D120): archivos externos aparecen casi al instante
/// sin un watcher del sistema ni escanear en cada frame.
const EXPLORER_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(250);

/// Indentación por nivel de profundidad en la Jerarquía (5d).
const HIERARCHY_INDENT: f32 = 10.0;

/// Popup de creación de un script `.lua` abierto desde una tarjeta del
/// Inspector: nombre en curso y tarjeta (entidad + índice) que lo recibirá.
#[derive(Debug, Clone)]
struct CreatingScript {
    entity: gn_scene::Entity,
    index: usize,
    name: String,
}

/// Acción del menú ⋮ de una tarjeta de Script.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScriptCardAction {
    Remove,
    Duplicate,
    MoveUp,
    MoveDown,
}

/// Valor por defecto de una variable pública como tipo serializable del
/// componente Script.
fn script_var_default(var: &gn_script::PublicVar) -> gn_scene::ScriptVarValue {
    match &var.default {
        gn_script::ScriptValue::Number(number) => gn_scene::ScriptVarValue::Number(*number),
        gn_script::ScriptValue::Boolean(boolean) => gn_scene::ScriptVarValue::Boolean(*boolean),
        gn_script::ScriptValue::String(text) => gn_scene::ScriptVarValue::String(text.clone()),
    }
}

/// Renombrado en curso de una fila de la Jerarquía (doble click o F2).
#[derive(Debug, Clone)]
struct Renaming {
    entity: gn_scene::Entity,
    /// Texto en curso del campo.
    buffer: String,
    /// Nombre al empezar: cancelar lo deja intacto y el comando lo usa.
    before: String,
    /// Pedir foco y seleccionar todo en el primer frame del campo.
    focus: bool,
}

/// Estado del popup de color de carpeta (menú contextual de la Jerarquía):
/// se aplica en vivo al mundo y al cerrarse se registra UN comando de
/// historial con el color inicial y el final.
#[derive(Debug, Clone)]
struct FolderColorEditor {
    /// Carpeta que se colorea.
    entity: gn_scene::Entity,
    /// Color guardado al abrir ("" = estándar), para el comando.
    before: String,
    /// RGB en edición.
    rgb: [u8; 3],
    /// HSV en edición (h, s, v en 0..1): se conserva entre frames para que
    /// el matiz no salte al cruzar blancos/negros (RGB no guarda el matiz).
    hsv: [f32; 3],
    /// Texto HEX en edición, sincronizado con `rgb`.
    hex: String,
    /// Posición del popup (bajo la fila de la carpeta).
    pos: egui::Pos2,
    /// Frame en el que se abrió: el clic de apertura no debe cerrarlo.
    opened_at: u64,
}

/// Última geometría pintada de la Jerarquía: rects de cada fila visible
/// tal como quedaron en pantalla, para que los tests de UI apunten a
/// filas y flechas reales sin buscar textos en la salida de egui.
#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
struct HierarchyLayoutRow {
    entity: gn_scene::Entity,
    rect: egui::Rect,
    arrow_rect: Option<egui::Rect>,
    icon_rect: egui::Rect,
    selected: bool,
    /// La fila está plegada y la selección vive dentro de ella.
    selected_hidden: bool,
}

/// Zona de soltado de una fila de la Jerarquía al arrastrar otra (5i):
/// antes de la fila, dentro (Como hijo) o después.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DropZone {
    Before,
    Into,
    After,
}

/// Pista visual del soltado (5i): marco alrededor de la fila al
/// emparentar dentro, línea horizontal al insertar antes/después. En
/// gris si el destino es inválido (ciclo o la propia fila).
fn paint_drop_indicator(painter: &egui::Painter, rect: egui::Rect, zone: DropZone, invalid: bool) {
    let color = if invalid {
        crate::theme::TEXT_MUTED
    } else {
        crate::theme::ACCENT
    };
    match zone {
        DropZone::Into => {
            painter.rect_stroke(
                rect.shrink(1.0),
                egui::CornerRadius::same(3),
                egui::Stroke::new(2.0, color),
                egui::StrokeKind::Inside,
            );
        }
        DropZone::Before | DropZone::After => {
            let y = if zone == DropZone::Before {
                rect.top()
            } else {
                rect.bottom()
            };
            painter.line_segment(
                [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
                egui::Stroke::new(2.0, color),
            );
        }
    }
}

/// Pinta el contenido visual de una fila de la Jerarquía (5d) en
/// `rect`: fondo de selección o hover, flecha, icono y nombre
/// recortado. Se usa para la fila real y para la copia flotante que
/// sigue al cursor mientras se arrastra. Devuelve los rects de la
/// flecha (si la fila tiene hijos) y del icono.
fn paint_hierarchy_row(
    ui: &egui::Ui,
    painter: &egui::Painter,
    rect: egui::Rect,
    row: &crate::hierarchy::HierarchyRow,
    label: Option<&str>,
    is_selected: bool,
    hovered: bool,
    collapsed: bool,
    selected_hidden: bool,
) -> (Option<egui::Rect>, egui::Rect) {
    if is_selected {
        painter.rect_filled(
            rect,
            egui::CornerRadius::same(3),
            ui.visuals().selection.bg_fill,
        );
    } else if hovered {
        painter.rect_filled(
            rect,
            egui::CornerRadius::same(3),
            ui.visuals().widgets.hovered.weak_bg_fill,
        );
    }
    let indent = row.depth as f32 * HIERARCHY_INDENT;
    let arrow_rect = row.has_children.then(|| {
        egui::Rect::from_min_size(
            egui::pos2(rect.min.x + indent + 1.0, rect.center().y - 7.0),
            egui::vec2(14.0, 14.0),
        )
    });
    if let Some(arrow) = arrow_rect {
        draw_hierarchy_arrow(
            painter,
            arrow,
            collapsed,
            if selected_hidden {
                crate::theme::SELECTION_HIDDEN
            } else {
                crate::theme::TEXT_NORMAL
            },
        );
    }
    let icon_rect = egui::Rect::from_min_size(
        egui::pos2(rect.min.x + indent + 14.0, rect.center().y - 8.0),
        egui::vec2(16.0, 16.0),
    );
    draw_hierarchy_icon(
        painter,
        icon_rect,
        row.kind,
        row.folder_color
            .map(|[r, g, b]| egui::Color32::from_rgb(r, g, b)),
    );
    let text_color = if is_selected {
        crate::theme::SELECTION_TEXT
    } else {
        crate::theme::TEXT_NORMAL
    };
    let row_font = egui::FontId::proportional(11.5);
    let text_x = icon_rect.max.x + 3.0;
    if let Some(label) = label {
        let display = fit_row_label(ui, label, &row_font, rect.max.x - text_x - 6.0);
        painter.text(
            egui::pos2(text_x, rect.center().y),
            egui::Align2::LEFT_CENTER,
            display.as_str(),
            row_font,
            text_color,
        );
    }
    if selected_hidden {
        painter.circle_filled(
            egui::pos2(rect.max.x - 12.0, rect.center().y),
            3.5,
            crate::theme::SELECTION_HIDDEN,
        );
    }
    (arrow_rect, icon_rect)
}

/// Pinta el contenido visual de una fila del Explorador: fondo de
/// selección o hover, flecha de carpeta, icono por tipo y nombre
/// recortado. Devuelve los rects de la flecha (si tiene hijos) y del
/// icono, que anclan el renombrado en línea.
fn paint_explorer_row(
    ui: &egui::Ui,
    painter: &egui::Painter,
    rect: egui::Rect,
    row: &crate::explorer::ExplorerRow,
    is_selected: bool,
    is_current: bool,
    hovered: bool,
    folded: bool,
    renaming: bool,
) -> (Option<egui::Rect>, egui::Rect) {
    if is_selected {
        painter.rect_filled(
            rect,
            egui::CornerRadius::same(3),
            ui.visuals().selection.bg_fill,
        );
    } else if hovered {
        painter.rect_filled(
            rect,
            egui::CornerRadius::same(3),
            ui.visuals().widgets.hovered.weak_bg_fill,
        );
    }
    let indent = row.depth as f32 * HIERARCHY_INDENT;
    let arrow_rect = row.has_children.then(|| {
        egui::Rect::from_min_size(
            egui::pos2(rect.min.x + indent + 1.0, rect.center().y - 9.0),
            egui::vec2(18.0, 18.0),
        )
    });
    if let Some(arrow) = arrow_rect {
        draw_hierarchy_arrow(painter, arrow, folded, crate::theme::TEXT_NORMAL);
    }
    let icon_rect = egui::Rect::from_min_size(
        egui::pos2(rect.min.x + indent + 21.0, rect.center().y - 8.0),
        egui::vec2(16.0, 16.0),
    );
    draw_explorer_icon(painter, icon_rect, row.kind);
    if !renaming {
        let text_color = if is_selected {
            crate::theme::SELECTION_TEXT
        } else if is_current {
            // La escena abierta se distingue del resto sin seleccionarla.
            crate::theme::ACCENT_TEXT
        } else {
            crate::theme::TEXT_NORMAL
        };
        let row_font = egui::FontId::proportional(14.0);
        let text_x = icon_rect.max.x + 6.0;
        let display = fit_row_label(ui, &row.name, &row_font, rect.max.x - text_x - 6.0);
        painter.text(
            egui::pos2(text_x, rect.center().y),
            egui::Align2::LEFT_CENTER,
            display.as_str(),
            row_font,
            text_color,
        );
    }
    (arrow_rect, icon_rect)
}

/// Acciones que una tarjeta o fila del Explorador deja pendientes para
/// aplicar tras la pasada de UI (mutan disco o mundo).
#[derive(Debug, Default)]
struct ExplorerActions {
    /// Abrir la escena indicada.
    open: Option<std::path::PathBuf>,
    /// Abrir el archivo Lua indicado en el editor de código.
    open_script: Option<std::path::PathBuf>,
    /// Entrar en la carpeta indicada.
    enter_dir: Option<std::path::PathBuf>,
    /// Crear una escena en la carpeta indicada.
    new: Option<std::path::PathBuf>,
    /// Empezar a renombrar la entrada indicada.
    rename: Option<std::path::PathBuf>,
    /// Pedir confirmación para borrar la entrada indicada.
    delete: Option<std::path::PathBuf>,
    /// Mover `origen` dentro de `destino`.
    move_to: Option<(std::path::PathBuf, std::path::PathBuf)>,
    /// Resultado del renombrado en línea (`true` = confirmar).
    finish_rename: Option<bool>,
}

/// Pinta una tarjeta del Explorador (vista de cuadrícula): fondo de
/// selección o hover, borde de acento si es la escena abierta, icono
/// centrado arriba y nombre debajo. Devuelve los rects del icono y del
/// texto (ancla del renombrado en línea).
fn paint_explorer_card(
    ui: &egui::Ui,
    rect: egui::Rect,
    row: &crate::explorer::ExplorerRow,
    icon_size: f32,
    is_selected: bool,
    is_current: bool,
    hovered: bool,
    renaming: bool,
) -> (egui::Rect, egui::Rect) {
    let painter = ui.painter();
    // Cada entrada es una tarjeta redondeada (no un icono flotando en el
    // panel): fondo propio, azul al seleccionar y borde sutil.
    let background = if is_selected {
        crate::theme::ACCENT
    } else if hovered {
        crate::theme::HOVER_BG
    } else {
        crate::theme::EXPLORER_CARD_BG
    };
    painter.rect_filled(rect, egui::CornerRadius::same(6), background);
    let border = if is_selected {
        egui::Stroke::new(1.5, crate::theme::ACCENT_TEXT)
    } else if is_current {
        egui::Stroke::new(1.0, crate::theme::ACCENT)
    } else {
        egui::Stroke::new(1.0, crate::theme::SURFACE_BORDER)
    };
    painter.rect_stroke(
        rect,
        egui::CornerRadius::same(6),
        border,
        egui::StrokeKind::Inside,
    );
    let icon_rect = egui::Rect::from_center_size(
        egui::pos2(rect.center().x, rect.top() + 6.0 + icon_size / 2.0),
        egui::vec2(icon_size, icon_size),
    );
    draw_explorer_icon(painter, icon_rect, row.kind);
    let text_rect = egui::Rect::from_min_max(
        egui::pos2(rect.left() + 3.0, icon_rect.bottom() + 3.0),
        egui::pos2(rect.right() - 3.0, rect.bottom() - 2.0),
    );
    if !renaming {
        let text_color = if is_selected {
            crate::theme::SELECTION_TEXT
        } else {
            crate::theme::TEXT_NORMAL
        };
        let font = egui::FontId::proportional(12.0);
        let display = fit_row_label(ui, &row.name, &font, text_rect.width());
        painter.text(
            text_rect.center_top(),
            egui::Align2::CENTER_TOP,
            display.as_str(),
            font,
            text_color,
        );
    }
    (icon_rect, text_rect)
}

/// Arrastrar y soltar de una entrada del Explorador: la fila se arrastra
/// con su ruta relativa y una carpeta (o la raíz, ruta vacía) es destino.
/// Devuelve `(origen, destino)` si se soltó en un destino válido.
fn explorer_dnd(
    ui: &egui::Ui,
    response: &egui::Response,
    rect: egui::Rect,
    path: &std::path::Path,
    is_folder: bool,
) -> Option<(std::path::PathBuf, std::path::PathBuf)> {
    response.dnd_set_drag_payload(path.to_path_buf());
    let dragged = response.dnd_hover_payload::<std::path::PathBuf>()?;
    let valid = is_folder && crate::explorer::can_move_into(dragged.as_path(), path);
    paint_drop_indicator(ui.painter(), rect, DropZone::Into, !valid);
    if !valid {
        ui.ctx().set_cursor_icon(egui::CursorIcon::NotAllowed);
    }
    // El payload se consume SIEMPRE al soltar (aunque el destino sea
    // inválido): si no, quedaría vivo para el siguiente arrastre.
    let dropped = response.dnd_release_payload::<std::path::PathBuf>()?;
    valid.then(|| (dropped.as_path().to_path_buf(), path.to_path_buf()))
}

/// Campo de texto del renombrado en línea del Explorador. Devuelve
/// `Some(true)` al confirmar (Enter o perder el foco), `Some(false)` al
/// cancelar con Escape, o `None` mientras se edita.
fn explorer_rename_field(
    ui: &mut egui::Ui,
    renaming: &mut crate::explorer::ExplorerRenaming,
    text_rect: egui::Rect,
) -> Option<bool> {
    let field = ui.put(
        text_rect,
        egui::TextEdit::singleline(&mut renaming.buffer).id(ui
            .scope_id()
            .with(("explorer_rename", renaming.path.clone()))),
    );
    if renaming.focus {
        field.request_focus();
        if let Some(mut edit_state) = egui::text_edit::TextEditState::load(ui.ctx(), field.id) {
            edit_state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::two(
                    egui::text::CCursor::new(0),
                    egui::text::CCursor::new(renaming.buffer.chars().count()),
                )));
            edit_state.store(ui.ctx(), field.id);
        }
        renaming.focus = false;
    }
    let (escape, enter) = ui.input(|input| {
        (
            input.key_pressed(egui::Key::Escape),
            input.key_pressed(egui::Key::Enter),
        )
    });
    let lost = field.lost_focus();
    if escape {
        Some(false)
    } else if enter || lost {
        Some(true)
    } else {
        None
    }
}

/// Botón de alternar la vista del Explorador: dibuja lo que se verá al
/// pulsar (lista si ahora hay cuadrícula y al revés).
fn explorer_view_button(ui: &mut egui::Ui, view: crate::explorer::ExplorerView) -> egui::Response {
    use crate::explorer::ExplorerView;
    let (rect, response) = ui.allocate_exact_size(egui::vec2(22.0, 22.0), egui::Sense::click());
    let painter = ui.painter();
    let color = if response.hovered() {
        crate::theme::TEXT_NORMAL
    } else {
        crate::theme::TEXT_MUTED
    };
    match view {
        // En cuadrícula el botón ofrece la lista: tres líneas.
        ExplorerView::Grid => {
            for step in 0..3 {
                let y = rect.center().y - 4.0 + step as f32 * 4.0;
                painter.line_segment(
                    [
                        egui::pos2(rect.center().x - 5.0, y),
                        egui::pos2(rect.center().x + 5.0, y),
                    ],
                    egui::Stroke::new(1.5, color),
                );
            }
        }
        // En lista el botón ofrece la cuadrícula: cuatro cuadros.
        ExplorerView::List => {
            for (dx, dy) in [(-4.0, -4.0), (1.0, -4.0), (-4.0, 1.0), (1.0, 1.0)] {
                painter.rect_filled(
                    egui::Rect::from_min_size(
                        egui::pos2(rect.center().x + dx, rect.center().y + dy),
                        egui::vec2(3.5, 3.5),
                    ),
                    egui::CornerRadius::same(1),
                    color,
                );
            }
        }
    }
    response
}

/// Icono del Explorador por tipo de entrada, dibujado con el painter
/// (sin glifos de fuente): carpeta amarilla, escena con rejilla azul,
/// imagen verde, modelo como cubo isométrico y archivo genérico gris.
fn draw_explorer_icon(
    painter: &egui::Painter,
    rect: egui::Rect,
    kind: crate::project::ProjectFileKind,
) {
    use crate::project::ProjectFileKind;
    let center = rect.center();
    // Referencia de 16 pt: el dibujo escala con la tarjeta (zoom).
    let s = (rect.width() / 16.0).max(0.25);
    let at = |dx: f32, dy: f32| egui::pos2(center.x + dx * s, center.y + dy * s);
    match kind {
        ProjectFileKind::Folder => {
            let color = crate::theme::SUN_YELLOW;
            painter.rect_filled(
                egui::Rect::from_min_size(at(-6.0, -5.5), egui::vec2(6.0, 3.0) * s),
                egui::CornerRadius::same(1),
                color,
            );
            painter.rect_filled(
                egui::Rect::from_min_max(at(-6.5, -3.0), at(6.5, 5.0)),
                egui::CornerRadius::same(2),
                color,
            );
        }
        ProjectFileKind::Scene => {
            let color = crate::theme::ACCENT_TEXT;
            painter.rect_stroke(
                egui::Rect::from_center_size(center, egui::vec2(12.0, 12.0) * s),
                egui::CornerRadius::same(2),
                egui::Stroke::new(1.25 * s, color),
                egui::StrokeKind::Inside,
            );
            for step in -1..=1 {
                let y = center.y + step as f32 * 3.0 * s;
                painter.line_segment(
                    [
                        egui::pos2(center.x - 4.0 * s, y),
                        egui::pos2(center.x + 4.0 * s, y),
                    ],
                    egui::Stroke::new(1.0 * s, color),
                );
            }
        }
        ProjectFileKind::Image => {
            let color = crate::theme::FILE_IMAGE;
            let frame = egui::Rect::from_center_size(center, egui::vec2(12.0, 10.0) * s);
            painter.rect_stroke(
                frame,
                egui::CornerRadius::same(2),
                egui::Stroke::new(1.25 * s, color),
                egui::StrokeKind::Inside,
            );
            painter.add(egui::Shape::convex_polygon(
                vec![
                    at(-4.5, 4.0),
                    at(-1.0, -1.5),
                    at(2.0, 2.0),
                    at(4.5, -0.5),
                    at(4.5, 4.0),
                ],
                color,
                egui::Stroke::NONE,
            ));
            painter.circle_filled(at(2.0, -2.5), 1.25 * s, color);
        }
        ProjectFileKind::Model => {
            painter.add(egui::Shape::convex_polygon(
                vec![at(0.0, -6.0), at(6.0, -3.0), at(0.0, 0.0), at(-6.0, -3.0)],
                crate::theme::MESH_ICON_TOP,
                egui::Stroke::NONE,
            ));
            painter.add(egui::Shape::convex_polygon(
                vec![at(-6.0, -3.0), at(0.0, 0.0), at(0.0, 6.0), at(-6.0, 3.0)],
                crate::theme::MESH_ICON_LEFT,
                egui::Stroke::NONE,
            ));
            painter.add(egui::Shape::convex_polygon(
                vec![at(0.0, 0.0), at(6.0, -3.0), at(6.0, 3.0), at(0.0, 6.0)],
                crate::theme::MESH_ICON_RIGHT,
                egui::Stroke::NONE,
            ));
        }
        ProjectFileKind::Script => {
            // Página con dos chevrones: el símbolo de código.
            let color = crate::theme::FILE_SCRIPT;
            let page = egui::Rect::from_center_size(center, egui::vec2(10.0, 13.0) * s);
            painter.rect_stroke(
                page,
                egui::CornerRadius::same(2),
                egui::Stroke::new(1.25 * s, color),
                egui::StrokeKind::Inside,
            );
            let chevron = egui::Stroke::new(1.25 * s, color);
            painter.line_segment([at(-1.5, 0.0), at(-3.5, 2.0)], chevron);
            painter.line_segment([at(-3.5, 2.0), at(-1.5, 4.0)], chevron);
            painter.line_segment([at(1.5, 0.0), at(3.5, 2.0)], chevron);
            painter.line_segment([at(3.5, 2.0), at(1.5, 4.0)], chevron);
        }
        ProjectFileKind::Audio => {
            // Nota musical: cabeza, plica y bandera.
            let color = crate::theme::FILE_AUDIO;
            painter.circle_filled(at(-2.0, 3.5), 2.2 * s, color);
            painter.line_segment(
                [at(0.0, 3.5), at(0.0, -4.5)],
                egui::Stroke::new(1.5 * s, color),
            );
            painter.line_segment(
                [at(0.0, -4.5), at(4.0, -5.5)],
                egui::Stroke::new(1.5 * s, color),
            );
        }
        ProjectFileKind::Other => {
            let color = crate::theme::TEXT_MUTED;
            let page = egui::Rect::from_center_size(center, egui::vec2(10.0, 13.0) * s);
            painter.rect_stroke(
                page,
                egui::CornerRadius::same(2),
                egui::Stroke::new(1.25 * s, color),
                egui::StrokeKind::Inside,
            );
            for dy in [-2.0, 1.5] {
                painter.line_segment(
                    [
                        egui::pos2(page.left() + 2.5 * s, center.y + dy * s),
                        egui::pos2(page.right() - 2.5 * s, center.y + dy * s),
                    ],
                    egui::Stroke::new(1.0 * s, color),
                );
            }
        }
    }
}

/// Dirección en pantalla (x derecha, y abajo) y profundidad en espacio
/// vista de los ejes del mundo, para el gizmo de orientación del Viewport.
fn axis_screen_dirs(camera: &gn_core::Camera) -> [(gn_math::Vec2, f32); 3] {
    let view = camera.view();
    [gn_math::Vec3::X, gn_math::Vec3::Y, gn_math::Vec3::Z].map(|axis| {
        let in_view = view.transform_vector3(axis);
        (gn_math::Vec2::new(in_view.x, -in_view.y), in_view.z)
    })
}

/// Primera escena (`.zen`) del árbol del Explorador en profundidad:
/// la escena principal de reserva cuando no existe `scenes/principal.zen`.
fn first_scene(entry: &crate::project::ProjectEntry) -> Option<std::path::PathBuf> {
    if entry.kind == ProjectFileKind::Scene {
        return Some(entry.path.clone());
    }
    entry.children.iter().find_map(first_scene)
}

/// Esquinas (plano cercano y lejano) del frustum visual de una cámara
/// para el Viewport: la forma real (perspectiva u ortográfica) con
/// profundidades acotadas para que el dibujo quepa en pantalla.
/// Esquinas del frustum real de la cámara (plano cercano en 0-3, lejano en
/// 4-7) invirtiendo la MISMA view_projection que renderiza la pestaña
/// Cámara: fuente única de verdad, sin trigonometría paralela que pueda
/// desfasarse de eje, apertura o aspecto.
fn camera_frustum_corners(
    camera: &gn_scene::CameraComponent,
    global: &gn_math::Mat4,
    aspect: f32,
    near_depth: f32,
    far_depth: f32,
) -> [gn_math::Vec3; 8] {
    let shaped = gn_scene::CameraComponent {
        near: near_depth,
        far: far_depth,
        ..*camera
    };
    let inverse = shaped.view_projection(global, aspect).inverse();
    let mut corners = [gn_math::Vec3::ZERO; 8];
    let mut index = 0;
    // NDC de Vulkan reverse-Z: cerca en z=1, lejos en z=0, x/y en [-1,1].
    for z in [1.0f32, 0.0] {
        for (x, y) in [(-1.0f32, -1.0f32), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
            let point = inverse * gn_math::Vec4::new(x, y, z, 1.0);
            corners[index] = point.truncate() / point.w;
            index += 1;
        }
    }
    corners
}

/// Distancia máxima a la que se dibuja el frustum de una cámara
/// seleccionada (su far real puede ser enorme).
const MAX_FRUSTUM_DISTANCE: f32 = 1000.0;

/// Plano de recorte delante de la cámara del editor para no proyectar
/// segmentos que quedan detrás de ella.
const VIEW_CLIP_NEAR: f32 = 0.05;

/// Recorta un segmento de mundo contra el plano cercano de la cámara del
/// editor (en espacio vista) para que no se invierta ni se dispare al
/// proyectarlo: devuelve el tramo visible, si queda alguno.
fn clip_segment_to_view(
    view: &gn_math::Mat4,
    near: f32,
    a: gn_math::Vec3,
    b: gn_math::Vec3,
) -> Option<(gn_math::Vec3, gn_math::Vec3)> {
    let va = view.transform_point3(a);
    let vb = view.transform_point3(b);
    // En espacio vista RH la cámara mira a -Z: delante es -z > near.
    let da = -va.z - near;
    let db = -vb.z - near;
    if da < 0.0 && db < 0.0 {
        return None;
    }
    if da >= 0.0 && db >= 0.0 {
        return Some((a, b));
    }
    let t = da / (da - db);
    let cut = a.lerp(b, t);
    if da >= 0.0 {
        Some((a, cut))
    } else {
        Some((cut, b))
    }
}

/// Máximo de aristas dibujadas del contorno de una malla de colisión:
/// un modelo con miles de triángulos no puede inundar el Viewport.
const MAX_COLLISION_EDGES: usize = 4000;

/// Clave de caché de una fuente de malla (para no recargar su malla de
/// colisión en cada frame del contorno).
fn mesh_cache_key(source: &gn_scene::MeshSource) -> Option<String> {
    match source {
        gn_scene::MeshSource::Unassigned => None,
        gn_scene::MeshSource::Cube => Some("cube".into()),
        gn_scene::MeshSource::Sphere => Some("sphere".into()),
        gn_scene::MeshSource::Capsule => Some("capsule".into()),
        gn_scene::MeshSource::Plane => Some("plane".into()),
        gn_scene::MeshSource::Model(path) => Some(format!("model:{path}")),
    }
}

/// Aristas únicas (espacio local) de una malla de colisión para su
/// contorno wireframe: índice menor primero, sin repetir las aristas
/// compartidas entre triángulos y con tope.
fn collision_mesh_edges(mesh: &gn_physics::CollisionMesh) -> Vec<(gn_math::Vec3, gn_math::Vec3)> {
    let mut seen = std::collections::HashSet::new();
    let mut edges = Vec::new();
    for triangle in &mesh.indices {
        for (a, b) in [
            (triangle[0], triangle[1]),
            (triangle[1], triangle[2]),
            (triangle[2], triangle[0]),
        ] {
            let key = if a < b { (a, b) } else { (b, a) };
            if !seen.insert(key) {
                continue;
            }
            let (Some(from), Some(to)) =
                (mesh.vertices.get(a as usize), mesh.vertices.get(b as usize))
            else {
                continue;
            };
            edges.push((gn_math::Vec3::from(*from), gn_math::Vec3::from(*to)));
            if edges.len() >= MAX_COLLISION_EDGES {
                return edges;
            }
        }
    }
    edges
}

/// Segmentos en mundo del contorno de una forma de colisión con la
/// matriz global dada: caja (las 12 aristas), esfera (3 círculos
/// ortogonales, elipsoide si la escala no es uniforme), cápsula (dos
/// ecuadores, semiesferas en dos planos y cuatro generatrices), plano
/// (rejilla en su plano local y flecha de la normal) o malla (su caja
/// envolvente simplificada, la del Transform; el Viewport dibuja sus
/// aristas reales cuando tiene los datos). La forma sigue a la primitiva
/// visual y la matriz incluye la escala, salvo en la cápsula, que deriva
/// sus medidas de la escala descompuesta con las mismas constantes que
/// usan la malla visual y el collider real de gn-physics.
fn collider_wireframe(
    shape: gn_scene::ColliderShape,
    global: gn_math::Mat4,
) -> Vec<(gn_math::Vec3, gn_math::Vec3)> {
    use gn_scene::ColliderShape;
    let mut segments: Vec<(gn_math::Vec3, gn_math::Vec3)> = Vec::new();
    match shape {
        ColliderShape::Box | ColliderShape::Mesh => {
            let mut corners = Vec::with_capacity(8);
            for x in [-0.5f32, 0.5] {
                for y in [-0.5f32, 0.5] {
                    for z in [-0.5f32, 0.5] {
                        corners.push(global.transform_point3(gn_math::Vec3::new(x, y, z)));
                    }
                }
            }
            // Aristas: pares de esquinas que difieren en un solo bit
            // (índice = x + 2y + 4z).
            for a in 0..8usize {
                for bit in [1usize, 2, 4] {
                    if a & bit == 0 {
                        segments.push((corners[a], corners[a | bit]));
                    }
                }
            }
        }
        ColliderShape::Sphere => {
            const STEPS: usize = 24;
            for plane in 0..3 {
                let point = |step: usize| {
                    let angle = std::f32::consts::TAU * step as f32 / STEPS as f32;
                    let (sin, cos) = angle.sin_cos();
                    let local = match plane {
                        0 => gn_math::Vec3::new(0.5 * cos, 0.5 * sin, 0.0),
                        1 => gn_math::Vec3::new(0.5 * cos, 0.0, 0.5 * sin),
                        _ => gn_math::Vec3::new(0.0, 0.5 * cos, 0.5 * sin),
                    };
                    global.transform_point3(local)
                };
                for step in 0..STEPS {
                    segments.push((point(step), point(step + 1)));
                }
            }
        }
        ColliderShape::Capsule => {
            // Mismas medidas que la primitiva visual y que el collider de
            // gn-physics (constantes compartidas en gn-scene): radio 0.25 y
            // semialtura de cilindro 0.25 con escala 1.
            let (scale, rotation, translation) = global.to_scale_rotation_translation();
            let radius = gn_scene::Collider::CAPSULE_RADIUS * scale.x.abs().max(scale.z.abs());
            let half_height = gn_scene::Collider::CAPSULE_HALF_HEIGHT * scale.y.abs();
            let pose = gn_math::Mat4::from_rotation_translation(rotation, translation);
            const STEPS: usize = 24;
            // Ecuadores de las dos semiesferas (unión con el cilindro).
            for y in [half_height, -half_height] {
                let points: Vec<gn_math::Vec3> = (0..=STEPS)
                    .map(|step| {
                        let angle = std::f32::consts::TAU * step as f32 / STEPS as f32;
                        pose.transform_point3(gn_math::Vec3::new(
                            radius * angle.cos(),
                            y,
                            radius * angle.sin(),
                        ))
                    })
                    .collect();
                for pair in points.windows(2) {
                    segments.push((pair[0], pair[1]));
                }
            }
            // Semiesferas: un arco por plano (XY y ZY) en cada extremo, del
            // ecuador al polo.
            const ARC_STEPS: usize = STEPS / 2;
            for direction in [1.0f32, -1.0] {
                for plane in 0..2 {
                    let points: Vec<gn_math::Vec3> = (0..=ARC_STEPS)
                        .map(|step| {
                            let angle =
                                std::f32::consts::FRAC_PI_2 * step as f32 / ARC_STEPS as f32;
                            let (sin, cos) = angle.sin_cos();
                            let y = direction * (half_height + radius * sin);
                            let local = if plane == 0 {
                                gn_math::Vec3::new(radius * cos, y, 0.0)
                            } else {
                                gn_math::Vec3::new(0.0, y, radius * cos)
                            };
                            pose.transform_point3(local)
                        })
                        .collect();
                    for pair in points.windows(2) {
                        segments.push((pair[0], pair[1]));
                    }
                }
            }
            // Cuatro generatrices del cilindro entre los dos ecuadores.
            for (dx, dz) in [(radius, 0.0), (-radius, 0.0), (0.0, radius), (0.0, -radius)] {
                segments.push((
                    pose.transform_point3(gn_math::Vec3::new(dx, half_height, dz)),
                    pose.transform_point3(gn_math::Vec3::new(dx, -half_height, dz)),
                ));
            }
        }
        ColliderShape::Plane => {
            // Cuadrado de referencia en el plano local Y=0 (rejilla 5x5)
            // más una flecha corta en +Y, la normal del semiespacio (el
            // sólido queda por debajo). La rejilla se escala con el
            // Transform; la flecha usa solo rotación y una longitud fija
            // para verse siempre.
            const LINES: usize = 5;
            for index in 0..LINES {
                let t = index as f32 / (LINES - 1) as f32 - 0.5;
                segments.push((
                    global.transform_point3(gn_math::Vec3::new(-0.5, 0.0, t)),
                    global.transform_point3(gn_math::Vec3::new(0.5, 0.0, t)),
                ));
                segments.push((
                    global.transform_point3(gn_math::Vec3::new(t, 0.0, -0.5)),
                    global.transform_point3(gn_math::Vec3::new(t, 0.0, 0.5)),
                ));
            }
            let (_, rotation, translation) = global.to_scale_rotation_translation();
            let normal = rotation * gn_math::Vec3::Y;
            let tip = translation + normal;
            segments.push((translation, tip));
            let side = rotation * gn_math::Vec3::X * 0.15;
            segments.push((tip, tip - normal * 0.3 + side));
            segments.push((tip, tip - normal * 0.3 - side));
        }
    }
    segments
}

/// Fusiona las primitivas de un modelo en una sola malla (los índices se
/// desplazan por primitiva): una entidad del editor = una malla, como
/// pide el formato de escena. Se conservan todos los vértices.
fn merge_primitives(
    model: &gn_assets::ModelData,
) -> (Vec<[f32; 3]>, Vec<[f32; 3]>, Vec<[f32; 2]>, Vec<u32>) {
    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut uvs = Vec::new();
    let mut indices = Vec::new();
    for primitive in &model.primitives {
        let base = positions.len() as u32;
        positions.extend_from_slice(&primitive.positions);
        normals.extend_from_slice(&primitive.normals);
        uvs.extend_from_slice(&primitive.uvs);
        indices.extend(primitive.indices.iter().map(|index| index + base));
    }
    (positions, normals, uvs, indices)
}

/// Flecha de plegar/desplegar de una fila con hijos (5d): triángulo
/// pintado (sin glifos de fuente), a la derecha si está plegada y
/// hacia abajo si está desplegada.
fn draw_hierarchy_arrow(
    painter: &egui::Painter,
    rect: egui::Rect,
    collapsed: bool,
    color: egui::Color32,
) {
    let center = rect.center();
    let points = if collapsed {
        vec![
            egui::pos2(center.x - 2.0, center.y - 4.0),
            egui::pos2(center.x - 2.0, center.y + 4.0),
            egui::pos2(center.x + 4.0, center.y),
        ]
    } else {
        vec![
            egui::pos2(center.x - 4.0, center.y - 2.0),
            egui::pos2(center.x + 4.0, center.y - 2.0),
            egui::pos2(center.x, center.y + 4.0),
        ]
    };
    painter.add(egui::Shape::convex_polygon(
        points,
        color,
        egui::Stroke::NONE,
    ));
}

/// Icono pequeño por tipo de entidad (5d), dibujado con el painter:
/// nada de glifos que la fuente de egui pudiera no tener (saldrían
/// cuadrados). Cada tipo se distingue a simple vista por forma y color:
/// cubo isométrico con tres caras para la malla, sol con rayos para la
/// luz y círculo hueco para las demás.
fn draw_hierarchy_icon(
    painter: &egui::Painter,
    rect: egui::Rect,
    kind: crate::hierarchy::HierarchyIconKind,
    folder_color: Option<egui::Color32>,
) {
    use crate::hierarchy::HierarchyIconKind;
    let center = rect.center();
    match kind {
        HierarchyIconKind::Mesh => {
            let at = |dx: f32, dy: f32| egui::pos2(center.x + dx, center.y + dy);
            let edge = egui::Stroke::new(0.75, crate::theme::VIEWPORT_FRAME_BG);
            // Cara superior clara, izquierda media, derecha oscura.
            painter.add(egui::Shape::convex_polygon(
                vec![at(0.0, -6.0), at(6.0, -3.0), at(0.0, 0.0), at(-6.0, -3.0)],
                crate::theme::MESH_ICON_TOP,
                edge,
            ));
            painter.add(egui::Shape::convex_polygon(
                vec![at(-6.0, -3.0), at(0.0, 0.0), at(0.0, 6.0), at(-6.0, 3.0)],
                crate::theme::MESH_ICON_LEFT,
                edge,
            ));
            painter.add(egui::Shape::convex_polygon(
                vec![at(0.0, 0.0), at(6.0, -3.0), at(6.0, 3.0), at(0.0, 6.0)],
                crate::theme::MESH_ICON_RIGHT,
                edge,
            ));
        }
        HierarchyIconKind::Light => {
            let yellow = crate::theme::SUN_YELLOW;
            painter.circle_filled(center, 3.5, yellow);
            for step in 0..8 {
                let angle = step as f32 * std::f32::consts::FRAC_PI_4;
                let (sin, cos) = angle.sin_cos();
                let dir = egui::vec2(cos, sin);
                painter.line_segment(
                    [center + dir * 5.0, center + dir * 7.5],
                    egui::Stroke::new(1.5, yellow),
                );
            }
        }
        HierarchyIconKind::Folder => {
            // El color elegido para la carpeta tiñe el icono; sin color,
            // el estándar del tema.
            let color = folder_color.unwrap_or(crate::theme::FOLDER_ICON);
            let at = |dx: f32, dy: f32| egui::pos2(center.x + dx, center.y + dy);
            // Pestaña y cuerpo de la carpeta.
            painter.rect_filled(
                egui::Rect::from_min_size(at(-5.0, -5.0), egui::vec2(5.0, 2.5)),
                egui::CornerRadius::same(1),
                color,
            );
            painter.rect_filled(
                egui::Rect::from_min_max(at(-5.5, -3.0), at(5.5, 4.5)),
                egui::CornerRadius::same(1),
                color,
            );
        }
        HierarchyIconKind::Empty => {
            let gray = crate::theme::TEXT_MUTED;
            painter.circle_stroke(center, 5.0, egui::Stroke::new(1.5, gray));
            painter.circle_filled(center, 1.25, gray);
        }
    }
}

/// Título discreto de un panel (5f etapa 2): texto pequeño en
/// seminegrita y color atenuado sobre el fondo del panel, con un
/// separador sutil debajo. Los títulos grandes de egui competían con
/// el contenido; esto es una etiqueta de sección, no un titular.
/// Icono de cabecera de panel (dibujado con el painter, sin glifos).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PanelIcon {
    Hierarchy,
    Components,
    Explorer,
}

fn draw_panel_icon(painter: &egui::Painter, rect: egui::Rect, icon: PanelIcon) {
    let color = crate::theme::ACCENT;
    let c = rect.center();
    let at = |dx: f32, dy: f32| egui::pos2(c.x + dx, c.y + dy);
    match icon {
        PanelIcon::Hierarchy => {
            // Nodo raíz con dos hijos conectados: el árbol de la escena.
            for (dx, dy) in [(0.0, -4.0), (-3.5, 4.0), (3.5, 4.0)] {
                painter.rect_filled(
                    egui::Rect::from_center_size(at(dx, dy), egui::vec2(2.5, 2.5)),
                    egui::CornerRadius::same(1),
                    color,
                );
            }
            let line = egui::Stroke::new(1.0, color);
            painter.line_segment([at(0.0, -2.75), at(0.0, 0.0)], line);
            painter.line_segment([at(-3.5, 0.0), at(3.5, 0.0)], line);
            painter.line_segment([at(-3.5, 0.0), at(-3.5, 2.75)], line);
            painter.line_segment([at(3.5, 0.0), at(3.5, 2.75)], line);
        }
        PanelIcon::Components => {
            // Deslizadores: tres raíles con su bola.
            for (dy, knob) in [(-4.0, 2.5), (0.0, -2.0), (4.0, 1.0)] {
                painter.line_segment([at(-5.0, dy), at(5.0, dy)], egui::Stroke::new(1.25, color));
                painter.circle_filled(at(knob, dy), 1.6, color);
            }
        }
        PanelIcon::Explorer => {
            // Carpeta con su pestaña.
            painter.rect_filled(
                egui::Rect::from_min_size(at(-5.0, -4.5), egui::vec2(5.0, 2.5)),
                egui::CornerRadius::same(1),
                color,
            );
            painter.rect_filled(
                egui::Rect::from_min_max(at(-5.5, -2.5), at(5.5, 4.5)),
                egui::CornerRadius::same(2),
                color,
            );
        }
    }
}

/// Cabecera de panel con forma de pestaña: fondo de superficie, icono de
/// acento, título en seminegrita y una acción opcional a la derecha.
fn panel_tab_header(
    ui: &mut egui::Ui,
    text: &str,
    icon: PanelIcon,
    action: impl FnOnce(&mut egui::Ui, egui::Rect),
) {
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 24.0), egui::Sense::hover());
    ui.painter().rect_filled(
        rect,
        egui::CornerRadius {
            nw: 5,
            ne: 5,
            sw: 0,
            se: 0,
        },
        crate::theme::SURFACE_BG,
    );
    let icon_rect = egui::Rect::from_center_size(
        egui::pos2(rect.left() + 14.0, rect.center().y),
        egui::vec2(12.0, 12.0),
    );
    draw_panel_icon(ui.painter(), icon_rect, icon);
    ui.painter().text(
        egui::pos2(icon_rect.right() + 7.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        text,
        egui::FontId::new(
            11.5,
            egui::FontFamily::Name(crate::theme::FONT_SEMIBOLD.into()),
        ),
        crate::theme::TEXT_NORMAL,
    );
    action(ui, rect);
    ui.add_space(4.0);
}

fn panel_title(ui: &mut egui::Ui, text: &str, icon: PanelIcon) {
    panel_tab_header(ui, text, icon, |_, _| {});
}

/// Botón de menú con la MISMA cápsula que el grupo de controles de
/// simulación (mismos colores y borde): texto que abre un menú
/// desplegable. Al pasar el cursor solo se aviva el texto.
fn flat_menu_button(ui: &mut egui::Ui, text: &str, contents: impl FnOnce(&mut egui::Ui)) {
    let font = egui::FontId::proportional(13.0);
    let galley =
        ui.painter()
            .layout_no_wrap(text.to_string(), font.clone(), crate::theme::TEXT_NORMAL);
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(galley.size().x + 20.0, 24.0),
        egui::Sense::click(),
    );
    ui.painter().rect(
        rect,
        egui::CornerRadius::same(6),
        crate::theme::CONTROL_BAR_BG,
        egui::Stroke::new(2.0, crate::theme::CONTROL_BAR_BORDER),
        egui::StrokeKind::Inside,
    );
    let color = if response.hovered() {
        crate::theme::TEXT_NORMAL
    } else {
        crate::theme::TEXT_MUTED
    };
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        text,
        font,
        color,
    );
    egui::Popup::menu(&response).show(|ui| contents(ui));
}

/// Igual que [`panel_title`] pero con una acción alineada a la derecha
/// de la pestaña (el botón + del Inspector).
fn panel_title_with_action(
    ui: &mut egui::Ui,
    text: &str,
    icon: PanelIcon,
    action: impl FnOnce(&mut egui::Ui),
) {
    panel_tab_header(ui, text, icon, |ui, rect| {
        let action_rect = egui::Rect::from_min_max(
            egui::pos2(rect.right() - 28.0, rect.top()),
            egui::pos2(rect.right() - 4.0, rect.bottom()),
        );
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(action_rect)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        action(&mut child);
    });
}

/// Pinta la píldora del interruptor (pista y bola) centrada en `center`,
/// en acento cuando está activa.
fn draw_switch_pill(painter: &egui::Painter, center: egui::Pos2, value: bool) {
    let track = egui::Rect::from_center_size(center, egui::vec2(24.0, 13.0));
    let fill = if value {
        crate::theme::ACCENT
    } else {
        crate::theme::FIELD_BG
    };
    painter.rect_filled(track, egui::CornerRadius::same(7), fill);
    let knob_x = if value {
        track.right() - 6.5
    } else {
        track.left() + 6.5
    };
    painter.circle_filled(
        egui::pos2(knob_x, track.center().y),
        4.5,
        if value {
            crate::theme::SELECTION_TEXT
        } else {
            crate::theme::TEXT_MUTED
        },
    );
}

/// Interruptor tipo píldora (checkbox moderno): pista redondeada y bola,
/// en acento cuando está activo. Devuelve la respuesta del click.
fn toggle_switch(ui: &mut egui::Ui, value: &mut bool, text: &str) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 20.0), egui::Sense::click());
    if response.clicked() {
        *value = !*value;
    }
    draw_switch_pill(
        ui.painter(),
        egui::pos2(rect.left() + 12.0, rect.center().y),
        *value,
    );
    ui.painter().text(
        egui::pos2(rect.left() + 32.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        text,
        egui::FontId::proportional(12.5),
        crate::theme::TEXT_NORMAL,
    );
    response
}

/// Fila de opción del desplegable de ajustes: texto a la izquierda y
/// píldora a la derecha; el click en cualquier parte alterna.
fn settings_toggle_row(ui: &mut egui::Ui, value: &mut bool, text: &str) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 22.0), egui::Sense::click());
    if response.clicked() {
        *value = !*value;
    }
    ui.painter().text(
        rect.left_center(),
        egui::Align2::LEFT_CENTER,
        text,
        egui::FontId::proportional(13.0),
        crate::theme::TEXT_NORMAL,
    );
    draw_switch_pill(
        ui.painter(),
        egui::pos2(rect.right() - 12.0, rect.center().y),
        *value,
    );
    response
}

/// Engranaje de ajustes del área central: icono dibujado con el painter
/// (sin glifos que la fuente pudiera no tener).
fn gear_button(ui: &mut egui::Ui) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), egui::Sense::click());
    let color = if response.hovered() {
        crate::theme::TEXT_NORMAL
    } else {
        crate::theme::TEXT_MUTED
    };
    let center = rect.center();
    let painter = ui.painter();
    // Dientes: ocho radios cortos alrededor de la pista.
    for tooth in 0..8 {
        let angle = std::f32::consts::TAU * tooth as f32 / 8.0;
        let dir = egui::vec2(angle.cos(), angle.sin());
        painter.line_segment(
            [center + dir * 4.5, center + dir * 6.5],
            egui::Stroke::new(1.6, color),
        );
    }
    painter.circle_stroke(center, 4.5, egui::Stroke::new(1.6, color));
    painter.circle_filled(center, 1.6, color);
    response
}

/// Texto "#RRGGBB" en mayúsculas de un RGB.
fn hex_of(rgb: [u8; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2])
}

/// RGB de un texto HEX con o sin «#» (cualquier caja), si es válido.
fn parse_hex(text: &str) -> Option<[u8; 3]> {
    let hex = text.trim().trim_start_matches('#');
    if hex.len() != 6 || !hex.chars().all(|character| character.is_ascii_hexdigit()) {
        return None;
    }
    let channel = |index: usize| u8::from_str_radix(&hex[index..index + 2], 16).ok();
    Some([channel(0)?, channel(2)?, channel(4)?])
}

/// Valor que se guarda en el .zen para un RGB: "" si es el color estándar
/// de carpeta, el nombre de la paleta si coincide exacto, o "#RRGGBB".
fn folder_color_value(rgb: [u8; 3]) -> String {
    let standard = crate::theme::FOLDER_ICON;
    if rgb == [standard.r(), standard.g(), standard.b()] {
        return String::new();
    }
    if let Some((name, _)) = gn_scene::Folder::PALETTE
        .iter()
        .find(|(_, color)| *color == rgb)
    {
        return (*name).to_string();
    }
    hex_of(rgb)
}

/// Fija el RGB del popup y resincroniza HEX y HSV (al cambiar desde la
/// paleta, los campos RGB o el HEX: ahí sí el matiz sale del color).
fn set_editor_rgb(editor: &mut FolderColorEditor, rgb: [u8; 3]) {
    use egui::ecolor::Hsva;
    editor.rgb = rgb;
    editor.hex = hex_of(rgb);
    let hsva = Hsva::from(egui::Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
    editor.hsv = [hsva.h, hsva.s, hsva.v];
}

/// Cuadrado de saturación/brillo del popup: degradado de blanco a matiz en
/// horizontal y a negro en vertical, esquinas redondeadas y el indicador
/// circular blanco. Arrastrar actualiza SOLO saturación y valor: el matiz
/// guardado no se recalcula desde RGB y no salta al cruzar grises.
/// Devuelve si cambió el color.
fn sv_picker(ui: &mut egui::Ui, editor: &mut FolderColorEditor, size: egui::Vec2) -> bool {
    use egui::ecolor::Hsva;
    let hue = editor.hsv[0];
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
    let mut saturation = editor.hsv[1];
    let mut value = editor.hsv[2];
    let mut changed = false;
    if let Some(pos) = response.interact_pointer_pos() {
        saturation = ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
        value = 1.0 - ((pos.y - rect.top()) / rect.height()).clamp(0.0, 1.0);
        changed = true;
    }
    // Degradado SV como textura pequeña (matiz fijo): horizontal blanco→matiz,
    // vertical →negro.
    const N: usize = 16;
    let mut pixels = Vec::with_capacity(N * N);
    for yi in 0..N {
        let v = 1.0 - yi as f32 / (N - 1) as f32;
        for xi in 0..N {
            let s = xi as f32 / (N - 1) as f32;
            pixels.push(egui::Color32::from(Hsva::new(hue, s, v, 1.0)));
        }
    }
    let texture = ui.ctx().load_texture_cached(
        "folder_color_sv",
        response.id.with(hue.to_bits()),
        egui::ColorImage::new([N, N], pixels),
        egui::TextureOptions::LINEAR,
    );
    // Medio texel de margen para que los bordes muestren el color exacto.
    let inset = 0.5 / N as f32;
    let uv = egui::Rect::from_min_max(
        egui::pos2(inset, inset),
        egui::pos2(1.0 - inset, 1.0 - inset),
    );
    let painter = ui.painter();
    painter.add(
        egui::epaint::RectShape::filled(rect, egui::CornerRadius::same(4), egui::Color32::WHITE)
            .with_texture(texture.id(), uv),
    );
    painter.rect_stroke(
        rect,
        egui::CornerRadius::same(4),
        egui::Stroke::new(1.0, crate::theme::BORDER),
        egui::StrokeKind::Inside,
    );
    // Indicador circular blanco en (saturación, 1 - valor).
    let indicator = egui::pos2(
        rect.left() + saturation * rect.width(),
        rect.top() + (1.0 - value) * rect.height(),
    );
    painter.circle_stroke(indicator, 6.0, egui::Stroke::new(2.0, egui::Color32::WHITE));
    if changed {
        editor.hsv = [hue, saturation, value];
        let color = egui::Color32::from(Hsva::new(hue, saturation, value, 1.0));
        editor.rgb = [color.r(), color.g(), color.b()];
        editor.hex = hex_of(editor.rgb);
    }
    changed
}

/// Barra horizontal de matiz del popup, con su marcador vertical blanco.
/// Arrastrar actualiza SOLO el matiz (saturación y valor se conservan).
/// Devuelve si cambió el color.
fn hue_bar(ui: &mut egui::Ui, editor: &mut FolderColorEditor, size: egui::Vec2) -> bool {
    use egui::ecolor::Hsva;
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
    let mut hue = editor.hsv[0];
    let mut changed = false;
    if let Some(pos) = response.interact_pointer_pos() {
        hue = ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
        changed = true;
    }
    const N: usize = 36;
    let pixels: Vec<egui::Color32> = (0..N)
        .map(|index| {
            let h = index as f32 / (N - 1) as f32;
            egui::Color32::from(Hsva::new(h, 1.0, 1.0, 1.0))
        })
        .collect();
    let texture = ui.ctx().load_texture_cached(
        "folder_color_hue",
        response.id,
        egui::ColorImage::new([N, 1], pixels),
        egui::TextureOptions::LINEAR,
    );
    let uv = egui::Rect::from_min_max(
        egui::pos2(0.5 / N as f32, 0.5),
        egui::pos2(1.0 - 0.5 / N as f32, 0.5),
    );
    let painter = ui.painter();
    painter.add(
        egui::epaint::RectShape::filled(rect, egui::CornerRadius::same(4), egui::Color32::WHITE)
            .with_texture(texture.id(), uv),
    );
    painter.rect_stroke(
        rect,
        egui::CornerRadius::same(4),
        egui::Stroke::new(1.0, crate::theme::BORDER),
        egui::StrokeKind::Inside,
    );
    let x = rect.left() + hue * rect.width();
    painter.line_segment(
        [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
        egui::Stroke::new(2.0, egui::Color32::WHITE),
    );
    if changed {
        editor.hsv[0] = hue;
        let color = egui::Color32::from(Hsva::new(hue, editor.hsv[1], editor.hsv[2], 1.0));
        editor.rgb = [color.r(), color.g(), color.b()];
        editor.hex = hex_of(editor.rgb);
    }
    changed
}
/// Caja de un canal RGB (R, G o B) con estilo de cápsula oscura, la letra
/// del canal a la izquierda y su valor editable: devuelve si cambió.
fn channel_box(
    ui: &mut egui::Ui,
    i18n: I18n,
    rgb: &mut [u8; 3],
    channel: usize,
    width: f32,
) -> bool {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 26.0), egui::Sense::hover());
    ui.painter().rect(
        rect,
        egui::CornerRadius::same(4),
        crate::theme::FIELD_BG,
        egui::Stroke::new(1.0, crate::theme::SURFACE_BORDER),
        egui::StrokeKind::Inside,
    );
    let key = [TextKey::ChannelR, TextKey::ChannelG, TextKey::ChannelB][channel];
    ui.painter().text(
        egui::pos2(rect.left() + 8.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        i18n.t(key),
        egui::FontId::proportional(12.0),
        axis_color(channel),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(egui::Rect::from_min_max(
                egui::pos2(rect.left() + 22.0, rect.top()),
                egui::pos2(rect.right() - 4.0, rect.bottom()),
            ))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    // La caja ya está pintada: el DragValue va sin fondo propio.
    let visuals = child.visuals_mut();
    for widgets in [
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        widgets.bg_fill = egui::Color32::TRANSPARENT;
        widgets.weak_bg_fill = egui::Color32::TRANSPARENT;
        widgets.bg_stroke = egui::Stroke::NONE;
    }
    child
        .add(
            egui::DragValue::new(&mut rgb[channel])
                .range(0..=255)
                .speed(1.0),
        )
        .changed()
}

/// Pestaña del área central con forma de pestaña de navegador: fondo de
/// panel con subrayado de acento cuando está activa; texto atenuado si no.
fn central_tab(ui: &mut egui::Ui, text: &str, selected: bool) -> egui::Response {
    let font = egui::FontId::proportional(13.0);
    let galley =
        ui.painter()
            .layout_no_wrap(text.to_string(), font.clone(), crate::theme::TEXT_NORMAL);
    let size = egui::vec2(galley.size().x + 24.0, 24.0);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let background = if selected {
        crate::theme::PANEL_BG
    } else if response.hovered() {
        crate::theme::HOVER_BG
    } else {
        egui::Color32::TRANSPARENT
    };
    ui.painter().rect_filled(
        rect,
        egui::CornerRadius {
            nw: 6,
            ne: 6,
            sw: 0,
            se: 0,
        },
        background,
    );
    if selected {
        ui.painter().line_segment(
            [
                egui::pos2(rect.left() + 6.0, rect.bottom()),
                egui::pos2(rect.right() - 6.0, rect.bottom()),
            ],
            egui::Stroke::new(2.0, crate::theme::ACCENT),
        );
    }
    let color = if selected {
        crate::theme::TEXT_NORMAL
    } else {
        crate::theme::TEXT_MUTED
    };
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        text,
        font,
        color,
    );
    response
}

/// Pestaña del área central de un archivo Lua abierto: nombre del archivo,
/// punto • si hay cambios sin guardar y × para cerrarla. Devuelve (click en
/// la pestaña, click en la ×).
fn lua_tab(ui: &mut egui::Ui, name: &str, modified: bool, selected: bool) -> (bool, bool) {
    let font = egui::FontId::proportional(13.0);
    let label = if modified {
        format!("{name} •")
    } else {
        name.to_string()
    };
    let galley =
        ui.painter()
            .layout_no_wrap(label.clone(), font.clone(), crate::theme::TEXT_NORMAL);
    let size = egui::vec2(galley.size().x + 34.0, 24.0);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let background = if selected {
        crate::theme::PANEL_BG
    } else if response.hovered() {
        crate::theme::HOVER_BG
    } else {
        egui::Color32::TRANSPARENT
    };
    ui.painter().rect_filled(
        rect,
        egui::CornerRadius {
            nw: 6,
            ne: 6,
            sw: 0,
            se: 0,
        },
        background,
    );
    if selected {
        ui.painter().line_segment(
            [
                egui::pos2(rect.left() + 6.0, rect.bottom()),
                egui::pos2(rect.right() - 6.0, rect.bottom()),
            ],
            egui::Stroke::new(2.0, crate::theme::ACCENT),
        );
    }
    let color = if selected {
        crate::theme::TEXT_NORMAL
    } else {
        crate::theme::TEXT_MUTED
    };
    ui.painter().text(
        egui::pos2(rect.left() + 10.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        font,
        color,
    );
    let close_rect = egui::Rect::from_center_size(
        egui::pos2(rect.right() - 11.0, rect.center().y),
        egui::vec2(14.0, 14.0),
    );
    let close_response = ui.interact(
        close_rect,
        response.id.with("lua_tab_close"),
        egui::Sense::click(),
    );
    let close_color = if close_response.hovered() {
        crate::theme::TEXT_NORMAL
    } else {
        crate::theme::TEXT_MUTED
    };
    let stroke = egui::Stroke::new(1.2, close_color);
    for (from, to) in [
        (
            egui::pos2(close_rect.left() + 3.0, close_rect.top() + 3.0),
            egui::pos2(close_rect.right() - 3.0, close_rect.bottom() - 3.0),
        ),
        (
            egui::pos2(close_rect.right() - 3.0, close_rect.top() + 3.0),
            egui::pos2(close_rect.left() + 3.0, close_rect.bottom() - 3.0),
        ),
    ] {
        ui.painter().line_segment([from, to], stroke);
    }
    (
        response.clicked() && !close_response.hovered(),
        close_response.clicked(),
    )
}

/// Botón de Play/Stop de la barra superior: triángulo (▶) o cuadrado (■)
/// pintados, sin glifos de fuente. Devuelve la respuesta del click.
fn play_button(ui: &mut egui::Ui, playing: bool, i18n: I18n) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(26.0, 20.0), egui::Sense::click());
    // Plano sobre la barra: solo se resalta al pasar el cursor.
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(3), crate::theme::HOVER_BG);
    }
    let center = rect.center();
    if playing {
        ui.painter().rect_filled(
            egui::Rect::from_center_size(center, egui::vec2(8.0, 8.0)),
            egui::CornerRadius::same(1),
            crate::theme::STOP_RED,
        );
    } else {
        ui.painter().add(egui::Shape::convex_polygon(
            vec![
                egui::pos2(center.x - 3.5, center.y - 5.0),
                egui::pos2(center.x - 3.5, center.y + 5.0),
                egui::pos2(center.x + 5.0, center.y),
            ],
            crate::theme::PLAY_GREEN,
            egui::Stroke::NONE,
        ));
    }
    response.on_hover_text(if playing {
        i18n.t(TextKey::StopPlay)
    } else {
        i18n.t(TextKey::Play)
    })
}

/// Botón pintado de pausa (dos barras): solo activo en Modo Play; en
/// pausa se resalta con el acento.
fn pause_button(ui: &mut egui::Ui, playing: bool, paused: bool, i18n: I18n) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(26.0, 20.0), egui::Sense::click());
    if playing && paused {
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(3), crate::theme::ACCENT);
    } else if playing && response.hovered() {
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(3), crate::theme::HOVER_BG);
    }
    let color = if !playing {
        crate::theme::TEXT_MUTED.gamma_multiply(0.4)
    } else if paused {
        crate::theme::SELECTION_TEXT
    } else {
        crate::theme::TEXT_NORMAL
    };
    for offset in [-3.0, 3.0] {
        ui.painter().rect_filled(
            egui::Rect::from_center_size(
                rect.center() + egui::vec2(offset, 0.0),
                egui::vec2(3.0, 10.0),
            ),
            egui::CornerRadius::same(1),
            color,
        );
    }
    response.on_hover_text(if paused {
        i18n.t(TextKey::Resume)
    } else {
        i18n.t(TextKey::Pause)
    })
}

/// Botón pintado de avanzar un paso (triángulo + barra final): solo
/// activo en Modo Play.
fn step_button(ui: &mut egui::Ui, playing: bool, i18n: I18n) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(26.0, 20.0), egui::Sense::click());
    if playing && response.hovered() {
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(3), crate::theme::HOVER_BG);
    }
    let color = if playing {
        crate::theme::TEXT_NORMAL
    } else {
        crate::theme::TEXT_MUTED.gamma_multiply(0.4)
    };
    ui.painter().add(egui::Shape::convex_polygon(
        vec![
            egui::pos2(rect.center().x - 6.0, rect.center().y - 5.0),
            egui::pos2(rect.center().x - 6.0, rect.center().y + 5.0),
            egui::pos2(rect.center().x + 1.0, rect.center().y),
        ],
        color,
        egui::Stroke::NONE,
    ));
    ui.painter().rect_filled(
        egui::Rect::from_center_size(
            egui::pos2(rect.center().x + 4.0, rect.center().y),
            egui::vec2(2.5, 10.0),
        ),
        egui::CornerRadius::same(1),
        color,
    );
    response.on_hover_text(i18n.t(TextKey::Step))
}

/// Fila «etiqueta + DragValue» del Inspector: devuelve si la interacción
/// se confirmó (soltar el arrastre, confirmar el texto o cambiar sin
/// arrastrar), para agruparla en un solo comando de historial.
fn numeric_inspector_row(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f32,
    speed: f32,
    range: std::ops::RangeInclusive<f32>,
) -> bool {
    let mut committed = false;
    ui.horizontal(|ui| {
        ui.label(label);
        let response = ui.add(
            egui::DragValue::new(value)
                .speed(speed)
                .range(range)
                .update_while_editing(false),
        );
        committed = response.drag_stopped()
            || response.lost_focus()
            || (response.changed() && !response.dragged());
    });
    committed
}

/// Fila X/Y/Z del Inspector para la transformación local de un Collider:
/// misma mecánica que las filas del Transform (etiqueta a ancho fijo
/// compartido, cajas exactas con `vec3_field` y recorte dentro de su
/// caja). `enabled_axes` deshabilita ejes sueltos (la escala Y de un
/// Plano). Devuelve (cambió, empezó, terminó) para aplicar en vivo y
/// agrupar la interacción en un solo comando de historial.
fn collider_vec3_row(
    ui: &mut egui::Ui,
    i18n: I18n,
    label: TextKey,
    values: &mut [f32; 3],
    enabled_axes: [bool; 3],
    label_width: f32,
    field_width: f32,
    rects: &mut Vec<egui::Rect>,
) -> (bool, bool, bool) {
    let mut changed = false;
    let mut started = false;
    let mut ended = false;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = INSPECTOR_ROW_GAP;
        // Etiqueta a la izquierda de su columna fija (como el Transform).
        let font = egui::FontId::proportional(INSPECTOR_ROW_FONT);
        let galley = ui.painter().layout_no_wrap(
            i18n.t(label).to_string(),
            font.clone(),
            crate::theme::TEXT_MUTED,
        );
        let (label_rect, _) = ui.allocate_exact_size(
            egui::vec2(label_width, galley.size().y),
            egui::Sense::hover(),
        );
        ui.painter().text(
            label_rect.left_center(),
            egui::Align2::LEFT_CENTER,
            i18n.t(label),
            font,
            crate::theme::TEXT_MUTED,
        );
        for (axis, value) in values.iter_mut().enumerate() {
            ui.add_enabled_ui(enabled_axes[axis], |ui| {
                let outcome = vec3_field(
                    ui,
                    i18n,
                    axis,
                    [TextKey::AxisX, TextKey::AxisY, TextKey::AxisZ][axis],
                    value,
                    field_width,
                    rects,
                );
                changed |= outcome.edit.is_some();
                started |= outcome.started;
                ended |= outcome.ended;
            });
        }
    });
    (changed, started, ended)
}

/// Texto de un componente en el menú del + del Inspector.
fn component_text_key(kind: crate::inspector::ComponentKind) -> TextKey {
    use crate::inspector::ComponentKind;
    match kind {
        ComponentKind::Transform => TextKey::ComponentTransform,
        ComponentKind::Mesh => TextKey::ComponentMesh,
        ComponentKind::Texture => TextKey::ComponentTexture,
        ComponentKind::Camera => TextKey::ComponentCamera,
        ComponentKind::Light => TextKey::ComponentLight,
        ComponentKind::Collider => TextKey::ComponentCollider,
        ComponentKind::Physics => TextKey::ComponentPhysics,
        ComponentKind::Script => TextKey::ComponentScript,
    }
}

/// Texto del selector de malla: nombre traducido de la primitiva,
/// «Ninguno» o el nombre del archivo del modelo.
fn mesh_source_label(i18n: I18n, source: &gn_scene::MeshSource) -> String {
    match source {
        gn_scene::MeshSource::Cube => i18n.t(TextKey::PrimitiveCube).to_string(),
        gn_scene::MeshSource::Sphere => i18n.t(TextKey::DemoSphere).to_string(),
        gn_scene::MeshSource::Capsule => i18n.t(TextKey::DemoCapsule).to_string(),
        gn_scene::MeshSource::Plane => i18n.t(TextKey::DemoPlane).to_string(),
        gn_scene::MeshSource::Unassigned => i18n.t(TextKey::Unassigned).to_string(),
        gn_scene::MeshSource::Model(path) => std::path::Path::new(path)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.clone()),
    }
}

/// Texto del selector de textura: «Ninguno» o el nombre del archivo.
fn texture_source_label(i18n: I18n, texture: &gn_scene::TextureSource) -> String {
    match texture {
        gn_scene::TextureSource::Unassigned => i18n.t(TextKey::Unassigned).to_string(),
        gn_scene::TextureSource::Image(path) | gn_scene::TextureSource::Model(path) => {
            std::path::Path::new(path)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.clone())
        }
    }
}

/// Descriptor de textura de un archivo soltado: modelo si es glTF/GLB,
/// imagen si no (la validez se comprobó antes).
fn texture_source_from_path(path: &std::path::Path) -> gn_scene::TextureSource {
    let text = path.to_string_lossy().replace('\\', "/");
    if crate::project::is_loadable_model(path) {
        gn_scene::TextureSource::Model(text)
    } else {
        gn_scene::TextureSource::Image(text)
    }
}

/// Etiqueta de una fila de la Jerarquía recortada con elipsis para
/// no salirse del panel (5f ajuste: a 150 pt de panel los nombres
/// largos y las sangrías profundas no caben enteros). Mide con las
/// fuentes reales de la Ui; si ni la elipsis cabe, no se pinta texto.
fn fit_row_label(ui: &egui::Ui, label: &str, font: &egui::FontId, max_width: f32) -> String {
    if max_width <= 0.0 {
        return String::new();
    }
    let width_of = |text: &str| {
        ui.ctx().fonts_mut(|fonts| {
            fonts
                .layout_job(egui::text::LayoutJob::simple(
                    text.to_string(),
                    font.clone(),
                    crate::theme::TEXT_NORMAL,
                    f32::INFINITY,
                ))
                .size()
                .x
        })
    };
    if width_of(label) <= max_width {
        return label.to_string();
    }
    let ellipsis = "…";
    if width_of(ellipsis) > max_width {
        return String::new();
    }
    let mut prefix = String::new();
    for c in label.chars() {
        let candidate = format!("{prefix}{c}{ellipsis}");
        if width_of(&candidate) <= max_width {
            prefix.push(c);
        } else {
            break;
        }
    }
    format!("{prefix}{ellipsis}")
}

/// Color por eje en el Inspector y el gizmo: X rojo, Y verde, Z azul
/// (los de siempre, centralizados en el tema por 5f).
fn axis_color(axis: usize) -> egui::Color32 {
    match axis {
        0 => crate::theme::AXIS_X,
        1 => crate::theme::AXIS_Y,
        _ => crate::theme::AXIS_Z,
    }
}

/// Pinta los segmentos del gizmo (5c) sobre el Viewport: línea gruesa y
/// punta de flecha por eje, con el eje activo (resaltado o agarrado) en
/// trazo más grueso. En overlay 2D de egui tras la textura: antialiased,
/// de tamaño constante en pantalla y siempre encima de la escena (D97).
fn draw_gizmo(
    painter: &egui::Painter,
    segments: &[crate::gizmo::AxisSegment],
    active: Option<usize>,
) {
    for segment in segments {
        let color = axis_color(segment.axis);
        let width = if active == Some(segment.axis) {
            5.0
        } else {
            3.0
        };
        let from = egui::pos2(segment.from.x, segment.from.y);
        let to = egui::pos2(segment.to.x, segment.to.y);
        painter.line_segment([from, to], egui::Stroke::new(width, color));
        let delta = to - from;
        let len = delta.length();
        if len < 2.0 {
            painter.circle_filled(from, 3.0, color);
            continue;
        }
        let dir = delta / len;
        let tip = to + dir * 3.0;
        let base = to - dir * 9.0;
        let perp = egui::vec2(-dir.y, dir.x) * 5.0;
        painter.add(egui::Shape::convex_polygon(
            vec![tip, base + perp, base - perp],
            color,
            egui::Stroke::NONE,
        ));
    }
}

/// Pinta los anillos de Rotar (5c etapa 2) como elipses cerradas sobre
/// el Viewport, con el anillo activo en trazo más grueso. Mismo overlay
/// que en Mover: antialiased, tamaño constante y siempre encima (D98).
fn draw_rings(painter: &egui::Painter, rings: &[crate::gizmo::RingSegment], active: Option<usize>) {
    for ring in rings {
        let color = axis_color(ring.axis);
        let width = if active == Some(ring.axis) { 5.0 } else { 3.0 };
        let points: Vec<egui::Pos2> = ring
            .points
            .iter()
            .map(|point| egui::pos2(point.x, point.y))
            .collect();
        painter.add(egui::Shape::closed_line(
            points,
            egui::Stroke::new(width, color),
        ));
    }
}

/// Pinta las manijas de Escalar (5c etapa 3): línea por eje local con un
/// cuadrado de color en la punta y el cuadrado central (gris, blanco al
/// resaltarlo) bien distinguible de las de eje. Mismo overlay que Mover
/// y Rotar (D99).
#[allow(clippy::too_many_arguments)]
fn draw_scale_handles(
    painter: &egui::Painter,
    segments: &[crate::gizmo::AxisSegment],
    center: Option<egui::Pos2>,
    hover: Option<crate::gizmo::GizmoHover>,
    active_axis: Option<usize>,
) {
    for segment in segments {
        let color = axis_color(segment.axis);
        let width = if active_axis == Some(segment.axis) {
            5.0
        } else {
            3.0
        };
        let from = egui::pos2(segment.from.x, segment.from.y);
        let to = egui::pos2(segment.to.x, segment.to.y);
        painter.line_segment([from, to], egui::Stroke::new(width, color));
        let tip_rect = egui::Rect::from_center_size(to, egui::vec2(11.0, 11.0));
        painter.rect_filled(tip_rect, egui::CornerRadius::same(2), color);
        painter.rect_stroke(
            tip_rect,
            egui::CornerRadius::same(2),
            egui::Stroke::new(1.5, crate::theme::VIEWPORT_FRAME_BG),
            egui::StrokeKind::Inside,
        );
    }
    if let Some(center) = center {
        let uniform_hovered = hover == Some(crate::gizmo::GizmoHover::Uniform);
        let size = if uniform_hovered { 18.0 } else { 14.0 };
        let fill = if uniform_hovered {
            crate::theme::ACCENT_TEXT
        } else {
            crate::theme::TEXT_NORMAL
        };
        let rect = egui::Rect::from_center_size(center, egui::vec2(size, size));
        painter.rect_filled(rect, egui::CornerRadius::same(2), fill);
        painter.rect_stroke(
            rect,
            egui::CornerRadius::same(2),
            egui::Stroke::new(1.5, crate::theme::VIEWPORT_FRAME_BG),
            egui::StrokeKind::Inside,
        );
    }
}

/// Icono dibujado de una herramienta del Viewport (5f etapa 2), sin
/// glifos de fuente: Mover son cuatro flechas desde el centro, Rotar
/// un arco con punta y Escalar un cuadrado con esquinas marcadas. El
/// color lo pone el estado del botón (activo: sobre el acento).
fn draw_tool_icon(
    painter: &egui::Painter,
    rect: egui::Rect,
    tool: crate::gizmo::GizmoTool,
    color: egui::Color32,
) {
    use crate::gizmo::GizmoTool;
    let center = rect.center();
    let stroke = egui::Stroke::new(2.0, color);
    match tool {
        GizmoTool::Move => {
            for dir in [
                egui::vec2(1.0, 0.0),
                egui::vec2(-1.0, 0.0),
                egui::vec2(0.0, 1.0),
                egui::vec2(0.0, -1.0),
            ] {
                let tip = center + dir * 8.5;
                painter.line_segment([center + dir * 2.5, tip], stroke);
                let base = tip - dir * 4.0;
                let perp = egui::vec2(-dir.y, dir.x) * 2.8;
                painter.add(egui::Shape::convex_polygon(
                    vec![tip, base + perp, base - perp],
                    color,
                    egui::Stroke::NONE,
                ));
            }
            painter.circle_filled(center, 2.0, color);
        }
        GizmoTool::Rotate => {
            let radius = 7.5;
            let start = -0.7f32;
            let sweep = 4.4f32;
            let points: Vec<egui::Pos2> = (0..=20)
                .map(|i| {
                    let angle = start + sweep * i as f32 / 20.0;
                    center + egui::vec2(angle.cos(), angle.sin()) * radius
                })
                .collect();
            painter.add(egui::Shape::line(points, stroke));
            let end_angle = start + sweep;
            let tip = center + egui::vec2(end_angle.cos(), end_angle.sin()) * radius;
            let tangent = egui::vec2(-end_angle.sin(), end_angle.cos());
            let base = tip - tangent * 5.0;
            let perp = egui::vec2(-tangent.y, tangent.x) * 3.0;
            painter.add(egui::Shape::convex_polygon(
                vec![tip, base + perp, base - perp],
                color,
                egui::Stroke::NONE,
            ));
        }
        GizmoTool::Scale => {
            let square = egui::Rect::from_center_size(center, egui::vec2(11.0, 11.0));
            painter.rect_stroke(
                square,
                egui::CornerRadius::same(1),
                stroke,
                egui::StrokeKind::Inside,
            );
            for corner in [
                square.left_top(),
                square.right_top(),
                square.left_bottom(),
                square.right_bottom(),
            ] {
                painter.rect_filled(
                    egui::Rect::from_center_size(corner, egui::vec2(3.5, 3.5)),
                    egui::CornerRadius::same(1),
                    color,
                );
            }
        }
    }
}

/// Pinta el marcador de una luz direccional en el Viewport (5e):
/// disco solar amarillo con borde oscuro y una flecha en la dirección
/// de la luz (triángulo en la punta). Mismo overlay que el gizmo
/// (D97): tamaño constante en pantalla y siempre encima de la escena.
/// Seleccionada lleva un anillo blanco exterior y el disco crece un
/// poco; bajo el cursor (sin seleccionar) lleva un anillo fino claro.
fn draw_light_marker(
    painter: &egui::Painter,
    marker: &crate::gizmo::LightMarker,
    selected: bool,
    hovered: bool,
) {
    let yellow = crate::theme::SUN_YELLOW;
    let center = egui::pos2(marker.center.x, marker.center.y);
    let end = egui::pos2(marker.arrow_end.x, marker.arrow_end.y);
    let delta = end - center;
    if delta.length() > 2.0 {
        let dir = delta / delta.length();
        painter.line_segment(
            [center + dir * 6.0, end],
            egui::Stroke::new(if selected { 4.5 } else { 3.5 }, yellow),
        );
        let tip = end;
        let base = end - dir * 9.0;
        let perp = egui::vec2(-dir.y, dir.x) * 5.0;
        painter.add(egui::Shape::convex_polygon(
            vec![tip, base + perp, base - perp],
            yellow,
            egui::Stroke::new(1.0, crate::theme::VIEWPORT_FRAME_BG),
        ));
    }
    let radius = if selected {
        crate::gizmo::LIGHT_MARKER_RADIUS_PX + 2.0
    } else {
        crate::gizmo::LIGHT_MARKER_RADIUS_PX
    };
    if selected {
        painter.circle_stroke(
            center,
            radius + 3.0,
            egui::Stroke::new(2.0, crate::theme::TEXT_NORMAL),
        );
    } else if hovered {
        painter.circle_stroke(
            center,
            radius + 2.0,
            egui::Stroke::new(1.5, crate::theme::TEXT_NORMAL),
        );
    }
    painter.circle_filled(center, radius, yellow);
    painter.circle_stroke(
        center,
        radius,
        egui::Stroke::new(1.5, crate::theme::VIEWPORT_FRAME_BG),
    );
}

/// Sección plegable del Inspector (5b): cabecera con flecha animada,
/// icono de componente, nombre y botón opcional a la derecha; click en la
/// cabecera pliega/despliega. Devuelve el valor del cuerpo y si se pulsó
/// el botón.
/// Resultado de una sección plegable del Inspector: lo que devolvió su
/// cuerpo (si se pintó) y qué botones de la cabecera se pulsaron.
struct SectionResult<R> {
    body: Option<R>,
    /// Botón opcional de la cabecera (icono de restablecer).
    button: bool,
    /// Rect del icono de restablecer en la última pasada (tests de UI).
    button_rect: Option<egui::Rect>,
    /// Botón ⋮ de eliminar el componente.
    remove: bool,
}

/// Icono de restablecer: flecha circular en sentido horario (arco de
/// ~300° con punta triangular tangente). Se pinta a mano para no
/// depender de que la fuente tenga el glifo.
fn draw_reset_icon(painter: &egui::Painter, rect: egui::Rect, color: egui::Color32) {
    let center = rect.center();
    let radius = 5.0;
    let start = -std::f32::consts::FRAC_PI_2 + 0.35;
    // Hueco amplio entre cola y punta: con un arco casi cerrado la
    // flecha se tocaba a sí misma.
    let sweep = std::f32::consts::TAU - 1.3;
    let steps = 24;
    let points: Vec<egui::Pos2> = (0..=steps)
        .map(|step| {
            let angle = start + sweep * step as f32 / steps as f32;
            center + egui::vec2(angle.cos(), angle.sin()) * radius
        })
        .collect();
    painter.add(egui::Shape::line(points, egui::Stroke::new(1.4, color)));
    // Punta en el extremo del arco, tangente al círculo (sentido horario).
    let end_angle = start + sweep;
    let end = center + egui::vec2(end_angle.cos(), end_angle.sin()) * radius;
    let dir = egui::vec2(-end_angle.sin(), end_angle.cos());
    let normal = egui::vec2(-dir.y, dir.x);
    painter.add(egui::Shape::convex_polygon(
        vec![
            end + dir * 3.5,
            end - dir * 1.0 + normal * 2.2,
            end - dir * 1.0 - normal * 2.2,
        ],
        color,
        egui::Stroke::NONE,
    ));
}

/// Icono «Editar código»: `</>` pintado a mano (chevrones y barra) para no
/// depender de los glifos de la fuente.
fn draw_code_icon(painter: &egui::Painter, rect: egui::Rect, color: egui::Color32) {
    let rect = rect.shrink(3.0);
    let stroke = egui::Stroke::new(1.3, color);
    let top = rect.top() + 2.0;
    let bottom = rect.bottom() - 2.0;
    let middle = rect.center().y;
    painter.add(egui::Shape::line(
        vec![
            egui::pos2(rect.left() + 3.0, top),
            egui::pos2(rect.left(), middle),
            egui::pos2(rect.left() + 3.0, bottom),
        ],
        stroke,
    ));
    painter.add(egui::Shape::line(
        vec![
            egui::pos2(rect.right() - 3.0, top),
            egui::pos2(rect.right(), middle),
            egui::pos2(rect.right() - 3.0, bottom),
        ],
        stroke,
    ));
    painter.add(egui::Shape::line_segment(
        [
            egui::pos2(rect.center().x + 2.0, bottom),
            egui::pos2(rect.center().x - 2.0, top),
        ],
        stroke,
    ));
}

/// Icono de la cabecera de una sección del Inspector: cuadrado de color
/// (componente genérico, como hasta ahora) o cruz de flechas (Transform,
/// que es lo que la sección mueve y lo que se ve en la referencia).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SectionIcon {
    Square,
    Move,
}

/// Icono de mover de la cabecera del Transform: cruz de cuatro flechas
/// dentro del rect asignado, pintada a mano (sin glifos de fuente).
fn draw_move_icon(painter: &egui::Painter, rect: egui::Rect, color: egui::Color32) {
    let center = rect.center();
    let reach = rect.width() * 0.5 - 1.0;
    let stroke = egui::Stroke::new(1.3, color);
    for dir in [
        egui::vec2(1.0, 0.0),
        egui::vec2(-1.0, 0.0),
        egui::vec2(0.0, 1.0),
        egui::vec2(0.0, -1.0),
    ] {
        let tip = center + dir * reach;
        painter.line_segment([center, tip - dir * 2.0], stroke);
        let base = tip - dir * 3.0;
        let perp = egui::vec2(-dir.y, dir.x) * 1.6;
        painter.add(egui::Shape::convex_polygon(
            vec![tip, base + perp, base - perp],
            color,
            egui::Stroke::NONE,
        ));
    }
}

fn collapsible_section<R>(
    ui: &mut egui::Ui,
    salt: &str,
    icon_color: egui::Color32,
    icon: SectionIcon,
    title: &str,
    reset_label: Option<&str>,
    removable: bool,
    body: impl FnOnce(&mut egui::Ui) -> R,
) -> SectionResult<R> {
    let mut state = egui::containers::collapsing_header::CollapsingState::load_with_default_open(
        ui.ctx(),
        ui.scope_id().with(salt),
        true,
    );
    let mut reset_clicked = false;
    let mut reset_rect = None;
    let mut remove_clicked = false;
    // Con wrap: en paneles estrechos (150 pt) el botón de la derecha
    // baja a su propia línea en vez de desbordar (5f ajuste).
    let header = egui::Frame::new()
        .fill(crate::theme::COMPONENT_HEADER_BG)
        .corner_radius(egui::CornerRadius::same(4))
        .inner_margin(egui::Margin::symmetric(4, 2))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let (rect, response) =
                    ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::click());
                if response.clicked() {
                    state.toggle(ui);
                }
                let openness = state.openness(ui.ctx());
                let center = rect.center();
                let radius = 5.0;
                let base = [
                    egui::vec2(-radius * 0.6, -radius),
                    egui::vec2(-radius * 0.6, radius),
                    egui::vec2(radius, 0.0),
                ];
                let angle = openness * std::f32::consts::FRAC_PI_2;
                let (sin, cos) = angle.sin_cos();
                let points: Vec<egui::Pos2> = base
                    .iter()
                    .map(|point| {
                        center
                            + egui::vec2(
                                point.x * cos - point.y * sin,
                                point.x * sin + point.y * cos,
                            )
                    })
                    .collect();
                ui.painter().add(egui::Shape::convex_polygon(
                    points,
                    crate::theme::TEXT_NORMAL,
                    egui::Stroke::NONE,
                ));
                let (icon_rect, _) =
                    ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
                match icon {
                    SectionIcon::Square => {
                        ui.painter().rect_filled(
                            icon_rect.shrink(1.0),
                            egui::CornerRadius::same(2),
                            icon_color,
                        );
                    }
                    SectionIcon::Move => draw_move_icon(ui.painter(), icon_rect, icon_color),
                }
                // Color explícito: el `.strong()` sin color resuelve al
                // color fuerte de los visuales, que en este tema es el fg del
                // widget activo (texto oscuro sobre el acento de selección,
                // #121212) — invisible sobre el fondo del panel. Medido por
                // contraste en el test de cabeceras (4e revisión punto 2).
                ui.label(
                    egui::RichText::new(title)
                        .strong()
                        .color(crate::theme::TEXT_NORMAL),
                );
                if reset_label.is_some() || removable {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if removable {
                            let (rect, response) = ui
                                .allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::click());
                            let color = if response.hovered() {
                                crate::theme::TEXT_NORMAL
                            } else {
                                crate::theme::TEXT_MUTED
                            };
                            // Tres puntos verticales (⋮) pintados: nada de glifos
                            // que la fuente pudiera no tener.
                            for step in 0..3 {
                                ui.painter().circle_filled(
                                    egui::pos2(
                                        rect.center().x,
                                        rect.center().y - 4.0 + step as f32 * 4.0,
                                    ),
                                    1.3,
                                    color,
                                );
                            }
                            if response.clicked() {
                                remove_clicked = true;
                            }
                        }
                        if let Some(label) = reset_label {
                            let (rect, response) = ui
                                .allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::click());
                            let color = if response.hovered() {
                                crate::theme::TEXT_NORMAL
                            } else {
                                crate::theme::TEXT_MUTED
                            };
                            draw_reset_icon(ui.painter(), rect, color);
                            reset_rect = Some(rect);
                            if response.on_hover_text(label).clicked() {
                                reset_clicked = true;
                            }
                        }
                    });
                }
            })
        })
        .inner;
    let body_response = state.show_body_indented(&header.response, ui, body);
    SectionResult {
        body: body_response.map(|response| response.inner),
        button: reset_clicked,
        button_rect: reset_rect,
        remove: remove_clicked,
    }
}

/// Resultado de un campo X/Y/Z en una pasada (5g): la edición si el
/// valor cambió en este frame, y si la interacción con el campo
/// empezó (agarrar para arrastrar o ganar el foco al teclear) o
/// terminó (soltar o perder el foco) en este frame. El historial usa
/// el principio/fin para agrupar toda la interacción en un comando.
#[derive(Debug, Clone, Copy)]
struct FieldOutcome {
    edit: Option<(usize, f32)>,
    started: bool,
    ended: bool,
}

/// Ancho en pantalla que ocupa un texto del Inspector con la fuente
/// real con la que se pinta (4e revisión): la decisión de apilar o no
/// una fila se toma contra esto, no contra un umbral fijo, porque un
/// `DragValue` pide el ancho de SU texto y puede desbordar el panel
/// si el campo es más estrecho que el valor (medido: el campo de
/// Intensidad con 12345.678 salía con 173 pt de rect).
fn editor_text_width(ui: &egui::Ui, text: &str, font: egui::FontId) -> f32 {
    ui.ctx().fonts_mut(|fonts| {
        fonts
            .layout_job(egui::text::LayoutJob::simple(
                text.to_string(),
                font,
                crate::theme::TEXT_NORMAL,
                f32::INFINITY,
            ))
            .size()
            .x
    })
}

/// Disposición de una fila X/Y/Z del Inspector (4e revisión): en
/// línea con su etiqueta, etiqueta arriba con los campos en línea, o
/// todo apilado. Se decide por el ancho disponible (los valores no
/// influyen) y se mantiene mientras dura la interacción (sin saltos
/// al arrastrar).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowLayout {
    Inline,
    LabelAbove,
    Stacked,
}

/// Espacio de edición del Transform (Inspector) y de los gizmos
/// (Viewport): local («solo él») o global («con sus hijos»). El
/// conmutador es compartido y arranca en Global, como el gizmo de
/// siempre.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum TransformSpace {
    Local,
    #[default]
    Global,
}

/// Disposición decidida para un grupo de filas X/Y/Z de una misma
/// sección: un único modo, un ancho de etiqueta y un ancho de
/// campo compartidos, para que las columnas X/Y/Z queden alineadas
/// entre filas.
#[derive(Debug, Clone, Copy, PartialEq)]
struct RowGroupLayout {
    mode: RowLayout,
    label_width: f32,
    field_width: f32,
}

/// Letra de las filas X/Y/Z del Inspector (etiqueta y valor): más
/// pequeña que el cuerpo para que la sección respire.
const INSPECTOR_ROW_FONT: f32 = 11.5;

/// Separación horizontal entre la etiqueta y los campos (y entre los
/// campos) de una fila X/Y/Z.
const INSPECTOR_ROW_GAP: f32 = 4.0;

/// Separación vertical entre filas X/Y/Z: la disposición en línea es
/// más baja que la de etiqueta arriba, así que la sección respira con
/// un hueco mayor para no perder legibilidad.
const INSPECTOR_ROW_SPACING_Y: f32 = 10.0;

/// Ancho mínimo de la caja de un campo X/Y/Z para que la fila siga
/// siendo usable: por debajo de esto se pasa a etiqueta arriba o se
/// apila. La caja incluye la letra del eje, sus márgenes y la
/// separación (unos 27 pt), así que 44 deja ~17 para el valor: cabe un
/// número corto y, si no, se recorta. Igual que antes, un valor muy
/// largo se recorta DENTRO de su campo: el ancho lo decide la sección,
/// nunca los valores. Es fijo a propósito: el Transform de una luz (sin
/// Escala) y el de una malla deben verse exactamente iguales al mismo
/// tamaño de ventana.
const MIN_FIELD_WIDTH: f32 = 44.0;

/// Ancho máximo de una caja X/Y/Z en la disposición en línea: los
/// campos se quedan compactos a la derecha y el espacio sobrante se lo
/// lleva la etiqueta (antes se estiraban a todo el ancho y la fila
/// parecía una tabla).
const MAX_FIELD_WIDTH: f32 = 64.0;

/// Decisión pura de la disposición de un grupo de filas: con el
/// ancho disponible y la etiqueta ya medidos, elige el modo más
/// holgado que deje campos usables y el ancho de campo que le
/// corresponde. `previous` congela el modo mientras dura la
/// interacción. Los valores no entran en la decisión: un número
/// largo se recorta dentro de su campo antes que cambiar la
/// disposición de la sección.
fn decide_row_layout(
    available: f32,
    label_width: f32,
    previous: Option<RowLayout>,
) -> (RowLayout, f32) {
    // Huecos de INSPECTOR_ROW_GAP entre campos (3 con la etiqueta
    // delante, 2 sin ella). La letra del eje va DENTRO de la caja del
    // campo (estilo Prowl), así que no reserva ancho aparte.
    let inline_field = ((available - label_width - 3.0 * INSPECTOR_ROW_GAP) / 3.0).max(20.0);
    let label_above_field = ((available - 2.0 * INSPECTOR_ROW_GAP) / 3.0).max(20.0);
    let stacked_field = available.max(20.0);
    let candidate = if inline_field >= MIN_FIELD_WIDTH {
        RowLayout::Inline
    } else if label_above_field >= MIN_FIELD_WIDTH {
        RowLayout::LabelAbove
    } else {
        RowLayout::Stacked
    };
    let mode = previous.unwrap_or(candidate);
    let field_width = match mode {
        // Compacto: más allá de MAX_FIELD_WIDTH el sobrante es de la
        // etiqueta, que empuja los campos a la derecha.
        RowLayout::Inline => inline_field.min(MAX_FIELD_WIDTH),
        RowLayout::LabelAbove => label_above_field,
        RowLayout::Stacked => stacked_field,
    };
    (mode, field_width)
}

/// Mide la etiqueta más ancha del grupo y decide su disposición
/// compartida. -16: el área de scroll reserva su scrollbar y el ancho
/// disponible la sobreestima (medido: el último campo asomaba ~8 pt
/// por la derecha del interior). `label_font` es la fuente con la que
/// se pintan las etiquetas de ese grupo: se mide con la misma.
fn row_group_layout(
    ui: &egui::Ui,
    i18n: I18n,
    labels: &[TextKey],
    previous: Option<RowLayout>,
    label_font: egui::FontId,
) -> RowGroupLayout {
    let available = (ui.available_width() - 16.0).max(0.0);
    let label_width = labels
        .iter()
        .map(|&label| editor_text_width(ui, i18n.t(label), label_font.clone()))
        .fold(0.0f32, f32::max);
    let (mode, field_width) = decide_row_layout(available, label_width, previous);
    RowGroupLayout {
        mode,
        label_width,
        field_width,
    }
}

/// Un campo X/Y/Z del Inspector (5f etapa 2, estilo Prowl en la
/// revisión de interfaz): una sola caja con la letra del eje como
/// prefijo del propio `DragValue` (así conserva su fondo, borde y hover
/// nativos) y el ancho EXACTO que decidió la disposición. Devuelve
/// `(eje, valor)` si cambió en este frame. El `changed` del DragValue
/// va en la respuesta interna del scope (`.inner`), no en la del
/// contenedor (`.response`): leer la segunda perdía toda edición
/// (arreglo 5b, verificado headless).
fn vec3_field(
    ui: &mut egui::Ui,
    i18n: I18n,
    axis: usize,
    axis_label: TextKey,
    value: &mut f32,
    field_width: f32,
    rects: &mut Vec<egui::Rect>,
) -> FieldOutcome {
    let key = axis_label;
    let response = ui
        .scope(|ui| {
            ui.set_width(field_width);
            // El DragValue no se deja encoger (crece con el texto), así
            // que se le da un hijo del tamaño EXACTO, se recorta su
            // pintado a esa caja y el padre avanza solo ese tamaño: la
            // fila mide siempre lo que decidió la disposición, con
            // cualquier valor.
            let start = ui.cursor().min;
            let clip =
                egui::Rect::from_min_size(start, egui::vec2(field_width, ui.available_height()));
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(clip)
                    // Arriba: el clip ocupa todo el alto restante del panel
                    // y centrar el contenido lo dibujaba al fondo, lejos
                    // de su fila.
                    .layout(egui::Layout::left_to_right(egui::Align::Min)),
            );
            child.set_clip_rect(clip);
            // Caja y texto más pequeños que el cuerpo: la fila respira.
            child.spacing_mut().button_padding = egui::vec2(8.0, 2.0);
            child.style_mut().text_styles.insert(
                egui::TextStyle::Button,
                egui::FontId::proportional(INSPECTOR_ROW_FONT),
            );
            let response = child.add_sized(
                [field_width, 0.0],
                egui::DragValue::new(value)
                    .prefix(
                        egui::RichText::new(format!("{} ", i18n.t(key)))
                            .color(axis_color(axis))
                            .font(egui::FontId::proportional(INSPECTOR_ROW_FONT)),
                    )
                    .speed(0.1)
                    .max_decimals(3)
                    // Nunca «-0.0»: el formateador redondea a
                    // cero y lo pinta como «0.0» (5f etapa 2).
                    .custom_formatter(|value, _range| crate::inspector::format_editor_value(value))
                    // Sin esto, lo tecleado se aplica tecla a
                    // tecla: un intermedio parseado que las
                    // operaciones puras rechacen (la escala 0)
                    // deja el mundo con el valor anterior y
                    // egui descarta el texto por obsoleto,
                    // cancelando la edición al primer carácter.
                    .update_while_editing(false)
                    .min_size(egui::vec2(field_width, 0.0)),
            );
            let rect = egui::Rect::from_min_size(
                egui::pos2(start.x, response.rect.min.y),
                egui::vec2(field_width, response.rect.height()),
            );
            ui.advance_cursor_after_rect(rect);
            rects.push(rect);
            response
        })
        .inner;
    FieldOutcome {
        edit: response.changed().then_some((axis, *value)),
        started: response.drag_started() || response.gained_focus(),
        ended: response.drag_stopped() || response.lost_focus(),
    }
}

/// Campo numérico único del Inspector (intensidad de la luz, 4e
/// etapa 2): el mismo `DragValue` que las filas X/Y/Z (velocidad,
/// 3 decimales, sin «-0.0», sin aplicar lo tecleado hasta confirmar
/// —arreglo 12229e9—) y el mismo ciclo de interacción
/// (empezar/terminar) para agruparlo en un comando. Devuelve
/// (cambió, empezó, terminó).
fn scalar_field(
    ui: &mut egui::Ui,
    value: &mut f32,
    field_width: f32,
    rects: &mut Vec<egui::Rect>,
) -> (bool, bool, bool) {
    let response = ui
        .scope(|ui| {
            ui.set_width(field_width);
            ui.add_sized(
                [field_width, 0.0],
                egui::DragValue::new(value)
                    .speed(0.1)
                    .max_decimals(3)
                    .custom_formatter(|value, _range| crate::inspector::format_editor_value(value))
                    .update_while_editing(false)
                    .min_size(egui::vec2(field_width, 0.0)),
            )
        })
        .inner;
    rects.push(response.rect);
    (
        response.changed(),
        response.drag_started() || response.gained_focus(),
        response.drag_stopped() || response.lost_focus(),
    )
}

/// Fila X/Y/Z del Inspector (5b, adaptada a paneles estrechos en
/// 5f, a valores largos en 4e revisión y a columnas compartidas en
/// la revisión de interfaz): dibuja la fila con la disposición ya decidida para su grupo
/// (`layout`, ver `row_group_layout`) y devuelve el primer eje cuyo
/// valor cambió y si algún campo empezó o terminó su interacción (5g).
fn vec3_edit_row(
    ui: &mut egui::Ui,
    i18n: I18n,
    label: TextKey,
    axis_labels: [TextKey; 3],
    values: &mut [f32; 3],
    rects: &mut Vec<egui::Rect>,
    layout: RowGroupLayout,
) -> (Option<(usize, f32)>, bool, bool) {
    match layout.mode {
        RowLayout::Inline => {
            let mut changed = None;
            let mut started = false;
            let mut ended = false;
            // horizontal_top: con el centrado vertical por defecto de
            // egui, los tops de una misma fila salían a distinta altura
            // en fracciones de punto (medido: 155.5/156.2/156.6).
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = INSPECTOR_ROW_GAP;
                // Etiqueta a la izquierda y campos compactos pegados a la
                // derecha: la etiqueta absorbe el ancho sobrante de la fila
                // (los campos ya no se estiran a todo el ancho). Se reserva
                // lo mismo que la decisión (-16, scrollbar): el último
                // campo no asoma por la derecha.
                let row_width = (ui.available_width() - 16.0).max(0.0);
                let label_width = (row_width - 3.0 * layout.field_width - 3.0 * INSPECTOR_ROW_GAP)
                    .max(layout.label_width);
                ui.add_sized(
                    [label_width, 0.0],
                    egui::Label::new(
                        egui::RichText::new(i18n.t(label))
                            .color(crate::theme::TEXT_MUTED)
                            .font(egui::FontId::proportional(INSPECTOR_ROW_FONT)),
                    ),
                );
                for (axis, value) in values.iter_mut().enumerate() {
                    let outcome = vec3_field(
                        ui,
                        i18n,
                        axis,
                        axis_labels[axis],
                        value,
                        layout.field_width,
                        rects,
                    );
                    started |= outcome.started;
                    ended |= outcome.ended;
                    if changed.is_none() {
                        changed = outcome.edit;
                    }
                }
            });
            (changed, started, ended)
        }
        RowLayout::LabelAbove => {
            let mut changed = None;
            let mut started = false;
            let mut ended = false;
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.x = INSPECTOR_ROW_GAP;
                ui.label(
                    egui::RichText::new(i18n.t(label))
                        .color(crate::theme::TEXT_MUTED)
                        .font(egui::FontId::proportional(INSPECTOR_ROW_FONT)),
                );
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = INSPECTOR_ROW_GAP;
                    for (axis, value) in values.iter_mut().enumerate() {
                        let outcome = vec3_field(
                            ui,
                            i18n,
                            axis,
                            axis_labels[axis],
                            value,
                            layout.field_width,
                            rects,
                        );
                        started |= outcome.started;
                        ended |= outcome.ended;
                        if changed.is_none() {
                            changed = outcome.edit;
                        }
                    }
                });
            });
            (changed, started, ended)
        }
        RowLayout::Stacked => {
            let mut changed = None;
            let mut started = false;
            let mut ended = false;
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.x = INSPECTOR_ROW_GAP;
                ui.label(
                    egui::RichText::new(i18n.t(label))
                        .color(crate::theme::TEXT_MUTED)
                        .font(egui::FontId::proportional(INSPECTOR_ROW_FONT)),
                );
                for (axis, value) in values.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = INSPECTOR_ROW_GAP;
                        let outcome = vec3_field(
                            ui,
                            i18n,
                            axis,
                            axis_labels[axis],
                            value,
                            layout.field_width,
                            rects,
                        );
                        started |= outcome.started;
                        ended |= outcome.ended;
                        if changed.is_none() {
                            changed = outcome.edit;
                        }
                    });
                }
            });
            (changed, started, ended)
        }
    }
}

pub struct EditorApp {
    i18n: I18n,
    // Orden de declaración = orden de destrucción: el renderer (con el
    // allocator GPU) cae antes que el contexto, como en `gn-app`.
    renderer: Option<Renderer>,
    /// Solo mantiene vivo el dispositivo Vulkan hasta soltar el renderer.
    #[allow(dead_code)]
    context: Option<Arc<Context>>,
    world: World,
    camera: gn_core::Camera,
    nav: ViewportNav,
    draw_items: Vec<DrawItem>,
    viewport_texture: Option<egui::TextureHandle>,
    /// Tamaño de la textura de egui actual (D81: `set` solo si no cambia).
    texture_size: (u32, u32),
    /// Último `CursorGrab` enviado a la ventana (D81).
    cursor_grabbed: bool,
    /// Foco de ventana visto en el frame anterior: la captura se suelta al
    /// PERDERLO (flanco), no mientras nunca se haya tenido. Al arrancar,
    /// egui puede no haber visto aún ningún foco (su `focused` es solo
    /// eventos) y soltar por nivel rompía la captura del primer click.
    window_had_focus: bool,
    /// Selección única del editor (D84/D97): la pone el click en el
    /// Viewport o en una fila de la Jerarquía (5d) y la leen ambas, el
    /// Inspector, el contorno y el gizmo. No hay selección paralela.
    selection: Selection,
    /// Plegados de la Jerarquía (5d etapa 1): qué filas con hijos están
    /// plegadas. Plegar no cambia la selección.
    hierarchy_state: crate::hierarchy::HierarchyState,
    /// Geometría de la última pasada de la Jerarquía (tests de UI).
    #[allow(dead_code)]
    hierarchy_layout: Vec<HierarchyLayoutRow>,
    /// Rect de la fila virtual «Mundo» en la última pasada (tests de UI).
    #[allow(dead_code)]
    world_row_rect: Option<egui::Rect>,
    /// Renombrado en curso en la Jerarquía (doble click o F2), si lo hay.
    renaming: Option<Renaming>,
    /// Rectángulos que egui asignó a cada panel en la última pasada
    /// (5f etapa 2, tests de UI de la distribución).
    #[allow(dead_code)]
    shown_panels: Option<crate::layout::PanelLayout>,
    /// Rectángulos de los campos X/Y/Z del Inspector en la última
    /// pasada (5f etapa 2, tests de alineación).
    #[allow(dead_code)]
    inspector_field_rects: Vec<egui::Rect>,
    /// Rectángulos y habilitación de los botones de herramienta en la
    /// última pasada del Viewport (5f etapa 2, tests de UI).
    #[allow(dead_code)]
    tool_button_rects: Vec<(crate::gizmo::GizmoTool, egui::Rect, bool)>,
    /// Posición de la última pulsación izquierda (para distinguir click de
    /// arrastre): sin desplazamiento al soltar = selección.
    click_press: Option<egui::Pos2>,
    /// Herramienta activa del gizmo del Viewport (5c): Mover, Rotar, Escalar.
    tool: crate::gizmo::GizmoTool,
    /// Elemento del gizmo bajo el cursor en este frame (resaltado), si lo hay.
    gizmo_hover: Option<crate::gizmo::GizmoHover>,
    /// Arrastre del gizmo en curso: existe entre agarrar y soltar, y ese
    /// intervalo es una sola operación lógica (futura unidad de undo, D97).
    gizmo_drag: Option<crate::gizmo::GizmoDrag>,
    /// Foto exacta al agarrar el gizmo (5g): al soltar se contrasta con la
    /// actual y el arrastre entero se registra como un solo comando (o
    /// ninguno si no cambió nada). Lleva también el local de los hijos
    /// directos: en Local se les compensa y el comando debe devolverlos.
    gizmo_drag_before: Option<(
        gn_scene::Transform,
        Vec<(gn_scene::Entity, gn_scene::Transform, Option<gn_math::Mat4>)>,
    )>,
    /// Globales de los hijos al empezar el arrastre del gizmo: la
    /// compensación se ancla ahí para que el error de descomposición
    /// (cizalladura) no se acumule frame a frame.
    gizmo_children_global: Vec<(gn_scene::Entity, gn_math::Mat4)>,
    /// Historial de deshacer/rehacer (5g, D104). La selección no
    /// forma parte de él: deshacer nunca toca la selección.
    history: crate::history::History,
    /// Registro de identidad estable (5g/5h, D104/D106): clave lógica
    /// <-> handle vivo. Los comandos guardan la clave; el handle se
    /// resuelve al aplicar, para que recrear una entidad no deje
    /// comandos apuntando a un handle muerto.
    registry: crate::history::StableRegistry,
    /// Malla del plano ya subida (5h): la reutiliza cada plano creado.
    plane_mesh_handle: Handle<MeshTag>,
    /// Esfera subida la primera vez que se crea una (5h): se comparte
    /// entre todas las esferas y sobrevive a borrarlas.
    sphere_mesh_handle: Option<Handle<MeshTag>>,
    /// Cápsula subida la primera vez que se crea una (5h), igual.
    capsule_mesh_handle: Option<Handle<MeshTag>>,
    /// Foto del `Transform` al empezar la interacción actual con un
    /// campo del Inspector (arrastre del campo o entrada en edición
    /// de texto, 5g): al terminar la interacción esa foto y la actual
    /// forman un solo comando. Lleva también el local y la matriz
    /// padre-inversa de los hijos directos: en Local se les compensa y
    /// el comando debe devolverlos. `None` fuera de una interacción.
    inspector_before: Option<(
        gn_scene::Entity,
        gn_scene::Transform,
        Vec<(gn_scene::Entity, gn_scene::Transform, Option<gn_math::Mat4>)>,
    )>,
    /// Globales de los hijos al empezar la interacción del Inspector: se
    /// ancla la compensación ahí (mismo motivo que en el gizmo).
    inspector_children_global: Vec<(gn_scene::Entity, gn_math::Mat4)>,
    /// La interacción del Inspector terminó en la pasada de paneles
    /// en curso (soltar el campo o perder el foco): el anfitrión lo
    /// cierra registrando el comando tras aplicar la edición del
    /// frame, y como red la propia pasada siguiente lo cierra al
    /// empezar si nadie lo hizo.
    inspector_end_pending: bool,
    /// Igual para la interacción con los campos de la luz (4e etapa
    /// 2): foto de sus propiedades al empezar (arrastre de campo o
    /// tecleo) y cierre al terminar, un comando por interacción.
    inspector_light_before: Option<(gn_scene::Entity, crate::inspector::LightProperties)>,
    inspector_light_end_pending: bool,
    /// Igual para la transformación local del Collider: foto del collider al
    /// empezar el arrastre o el tecleo y cierre al terminar, un comando por
    /// interacción (los valores intermedios se aplican en vivo).
    inspector_collider_before: Option<(gn_scene::Entity, gn_scene::Collider)>,
    inspector_collider_end_pending: bool,
    /// Texto en edición del nombre de una carpeta en la cabecera del Inspector
    /// (se conserva entre frames mientras se teclea).
    inspector_folder_name: Option<(gn_scene::Entity, String)>,
    /// Popup de color de carpeta abierto, si lo hay.
    folder_color_editor: Option<FolderColorEditor>,
    /// Disposición compartida de las filas X/Y/Z del Transform en el
    /// Inspector: una sola para Posición, Rotación y Escala,
    /// congelada mientras se interactúa con cualquiera de ellas.
    transform_row_layout: Option<RowLayout>,
    /// Espacio con el que se editan los campos del Transform: local
    /// (respecto al padre) o global (respecto al mundo).
    transform_space: TransformSpace,
    /// Rects del conmutador Local/Global en la última pasada (tests de UI).
    #[allow(dead_code)]
    space_toggle_rects: Vec<(TransformSpace, egui::Rect)>,
    /// Rect del icono de restablecer del Transform en la última pasada
    /// (tests de UI).
    #[allow(dead_code)]
    reset_button_rect: Option<egui::Rect>,
    /// Rects de las pestañas Global/Local del Viewport en la última
    /// pasada (tests de UI), por espacio.
    #[allow(dead_code)]
    space_tabs_rects: Vec<(TransformSpace, egui::Rect)>,
    /// Disposición de la fila de color de la luz (está sola en su
    /// sección): misma regla de congelado durante su interacción.
    light_row_layout: Option<RowLayout>,
    /// Estado del selector de color flotante de la luz (swatch +
    /// popup HEX/HSV): abierto o no, texto HEX en curso y rects para
    /// los tests de UI.
    color_picker: crate::color_picker::ColorPickerState,
    active_inspector_row: Option<TextKey>,
    /// Rectángulos de los campos de la luz en la última pasada
    /// (tests de UI de la etapa 2).
    #[allow(dead_code)]
    light_field_rects: Vec<egui::Rect>,
    /// Rect de la casilla «Proyecta sombra» en la última pasada.
    #[allow(dead_code)]
    light_shadow_rect: Option<egui::Rect>,
    /// Último rect del Viewport en puntos de egui: ancla la proyección del
    /// gizmo y la usa la prueba de UI sin ventana para apuntar al cursor.
    viewport_rect: Option<egui::Rect>,
    /// Ítems de picking cacheados (D87): la escena no cambia en la etapa 2;
    /// la etapa 3 lo invalidará al editar transformaciones.
    pick_items_cache: Option<Vec<PickItem>>,
    viewport_size: (u32, u32),
    viewport_dirty: bool,
    viewport_renders: u64,
    /// Proyecto abierto (una carpeta con manifiesto), si lo hay: el
    /// Explorador navega su árbol y las escenas se crean dentro.
    project: Option<crate::project::Project>,
    /// Árbol escaneado del proyecto para el Explorador (se rescaniza
    /// tras cada operación de archivos).
    explorer_tree: Option<crate::project::ProjectEntry>,
    /// Estado del Explorador: plegados, selección y renombrado.
    explorer: crate::explorer::ExplorerState,
    /// Ruta pendiente de confirmación en el modal de borrado.
    pending_delete: Option<std::path::PathBuf>,
    /// Caché en memoria de modelos por ruta relativa (barras `/`): el
    /// mismo modelo compartido por varias entidades se lee y sube a
    /// Vulkan una sola vez.
    model_cache: std::collections::HashMap<String, Handle<MeshTag>>,
    /// Caché de imágenes decodificadas de los modelos cargados.
    image_cache: gn_assets::ImageCache,
    /// Caché en memoria de materiales con textura por fuente (barras `/`):
    /// la misma imagen (o la textura embebida del mismo modelo) se
    /// decodifica y sube a la GPU una sola vez.
    texture_cache: std::collections::HashMap<String, Handle<MaterialTag>>,
    /// Último aviso del componente Texture (p. ej. modelo sin textura),
    /// ya en texto; se limpia al siguiente cambio correcto.
    texture_notice: Option<String>,
    /// Rects de las filas del Explorador en la última pasada (tests de UI).
    #[allow(dead_code)]
    explorer_layout: Vec<(std::path::PathBuf, egui::Rect)>,
    /// Instantánea del mundo tal como se guardó o cargó por última vez
    /// (sin la cámara: moverla no es una edición). `None` desactiva el
    /// aviso de cambios sin guardar.
    saved_world_json: Option<String>,
    /// Acción que sustituye la escena actual, esperando la decisión del
    /// aviso de cambios sin guardar.
    pending_switch: Option<PendingFileAction>,
    /// Ruta del archivo de escena guardado o abierto por última vez:
    /// Guardar vuelve a escribir ahí sin diálogo.
    scene_path: Option<std::path::PathBuf>,
    /// Pestaña activa del área central (Viewport libre, vista de cámara o
    /// un archivo Lua en el editor de código).
    central_tab: CentralTab,
    /// Archivos Lua abiertos como pestañas del área central, en orden.
    lua_tabs: Vec<crate::code_editor::LuaDocument>,
    /// Ruta de la pestaña Lua pendiente de cerrar con cambios sin guardar
    /// (esperando la confirmación del aviso).
    pending_lua_close: Option<String>,
    /// Archivo Lua que una tarjeta Script pidió abrir: se abre tras la
    /// pasada de UI del Inspector.
    pending_open_script: Option<String>,
    /// Aviso efímero de la barra de estado (p. ej. «Guardado: x.lua») y el
    /// instante de egui en que expira.
    status_notice: Option<(String, f64)>,
    /// Último chequeo automático del árbol del Explorador (D120): cada
    /// ~250 ms con la ventana enfocada se compara el disco con el árbol.
    last_explorer_poll: std::time::Instant,
    /// Rectángulos de los campos X/Y/Z de la transformación local del
    /// Collider en la última pasada (tests de alineación).
    #[allow(dead_code)]
    collider_field_rects: Vec<egui::Rect>,
    /// Rect del botón Restablecer de la transformación local del Collider
    /// en la última pasada (tests de alineación).
    #[allow(dead_code)]
    collider_reset_rect: Option<egui::Rect>,
    /// Opción del engranaje: dibujar el contorno de las formas de
    /// colisión en el Viewport.
    show_colliders: bool,
    /// Aristas locales por fuente de malla, para el contorno de los
    /// colliders de forma Malla (no se recargan en cada frame).
    collision_edges_cache: std::collections::HashMap<String, Vec<(gn_math::Vec3, gn_math::Vec3)>>,
    /// Modo Play activo (mundo efímero en ejecución), si lo hay.
    play: Option<PlayMode>,
    /// Último aviso del Modo Play (sin cámara activa, error de snapshot).
    play_notice: Option<String>,
    /// Caché de variables públicas por ruta de script: la lista detectada
    /// o el error legible de Lua. Se invalida con ↻ o al cambiar de archivo.
    script_vars_cache: std::collections::HashMap<String, Result<Vec<gn_script::PublicVar>, String>>,
    /// Último aviso del componente Script (crear, asignar, error).
    script_notice: Option<String>,
    /// Popup de creación de script abierto, si lo hay.
    creating_script: Option<CreatingScript>,
    /// Foto previa de los scripts al empezar a editar una variable en vivo
    /// (se registra como un comando al terminar la interacción).
    script_var_before: Option<(gn_scene::Entity, Vec<gn_scene::ScriptEntry>)>,
    frames: u64,
    exit_after_frames: Option<u64>,
}

impl EditorApp {
    /// Empieza a renombrar `entity` en la Jerarquía (doble click o F2):
    /// la fila pasa a un campo de texto con el nombre actual y todo
    /// seleccionado. Si había otro renombrado en curso, se confirma.
    fn start_rename(&mut self, entity: gn_scene::Entity) {
        if self
            .renaming
            .as_ref()
            .is_some_and(|renaming| renaming.entity == entity)
        {
            return;
        }
        self.finish_rename(true);
        let name = self.world.name_of(entity).unwrap_or_default();
        self.renaming = Some(Renaming {
            entity,
            buffer: name.clone(),
            before: name,
            focus: true,
        });
    }

    /// Cierra el renombrado en curso: con `commit` guarda el texto
    /// recortado si cambió de verdad (vacío o igual no hace nada) como
    /// UN comando del historial; sin él lo descarta.
    fn finish_rename(&mut self, commit: bool) {
        let Some(renaming) = self.renaming.take() else {
            return;
        };
        if !commit {
            return;
        }
        let name = renaming.buffer.trim().to_string();
        if name.is_empty() || name == renaming.before {
            return;
        }
        let entity = renaming.entity;
        let entity_id = self.registry.id_for(entity);
        let Some(command) =
            crate::history::Command::rename(entity_id, renaming.before.clone(), name.clone())
        else {
            return;
        };
        match self
            .history
            .execute(&mut self.world, &mut self.registry, command)
        {
            Ok(Some(_)) => info!("jerarquía: renombrada a {name}"),
            Ok(None) => {}
            Err(err) => error!("jerarquía: no se pudo renombrar: {err}"),
        }
    }

    /// Panel Jerarquía (5d): una fila por entidad visible, clicable.
    /// Click en la fila selecciona esa entidad en la selección única
    /// (la misma que usa el Viewport: contorno, gizmo e Inspector) y
    /// marca el Viewport sucio para repintarlo este mismo frame;
    /// pasar el cursor solo pinta el resaltado de hover en egui y no
    /// ensucia el Viewport ni pide repintado de la escena. Click en la
    /// flecha pliega/despliega sin tocar la selección: si la selección
    /// queda oculta, su fila ancestro plegada lo marca
    /// (`selected_hidden`) y la selección se conserva.
    fn hierarchy_panel(&mut self, ui: &mut egui::Ui) {
        // En Modo Play la edición está congelada: el panel se ve pero no
        // responde.
        if self.play.is_some() {
            ui.disable();
        }
        panel_title(ui, self.i18n.t(TextKey::Hierarchy), PanelIcon::Hierarchy);
        let unnamed = self.i18n.t(TextKey::UnnamedEntity);
        // Todo cuelga de la raíz virtual «Mundo»: un nivel más de
        // sangría y nada si el Mundo está plegado.
        let mut rows = hierarchy::visible_rows(&self.world, &self.hierarchy_state);
        if self.hierarchy_state.is_world_collapsed() {
            rows.clear();
        }
        for row in &mut rows {
            row.depth += 1;
        }
        let selected = self.selection.selected();
        let pointer_pos = ui.ctx().input(|input| input.pointer.interact_pos());
        self.hierarchy_layout.clear();
        // 5h: menú contextual (crear siempre; eliminar solo sobre una
        // fila). La luz se deshabilita al llegar a las 8 del renderer.
        let i18n = self.i18n;
        let can_add_light = self.world.directional_lights().len() < gn_rhi::MAX_DIRECTIONAL_LIGHTS;
        let mut pending_create: Option<CreateKind> = None;
        let mut pending_delete: Option<gn_scene::Entity> = None;
        let mut pending_duplicate: Option<gn_scene::Entity> = None;
        let mut pending_folder_color: Option<gn_scene::Entity> = None;
        // 5i: arrastre/soltado resuelto tras la pasada (muta el mundo).
        let mut pending_reparent: Option<(gn_scene::Entity, Option<gn_scene::Entity>, usize)> =
            None;
        // Un modelo arrastrado desde el Explorador se suelta aquí: en el
        // vacío o «Mundo» → raíz; sobre una fila → hijo.
        let mut pending_model_drop: Option<(std::path::PathBuf, Option<gn_scene::Entity>)> = None;
        // Un .lua soltado sobre una fila se añade como componente Script.
        let mut pending_script_drop: Option<(std::path::PathBuf, gn_scene::Entity)> = None;
        // ¿Hay un modelo válido sobre el panel? Se resalta entero.
        let mut model_payload_over = false;
        let panel_rect = ui.max_rect();

        // Raíz «Mundo» (fila virtual, nombre por gn-i18n): todo objeto
        // cuelga de ella y nunca queda fuera. No es una entidad: no se
        // selecciona ni se renombra; su flecha pliega la escena entera y
        // soltar sobre ella mueve a la raíz.
        let world_collapsed = self.hierarchy_state.is_world_collapsed();
        let (world_rect, world_response) = ui.allocate_exact_size(
            egui::vec2(ui.available_width().max(1.0), HIERARCHY_ROW_HEIGHT),
            egui::Sense::click(),
        );
        self.world_row_rect = Some(world_rect);
        if world_response.hovered() {
            ui.painter().rect_filled(
                world_rect,
                egui::CornerRadius::same(3),
                ui.visuals().widgets.hovered.weak_bg_fill,
            );
        }
        let world_arrow = egui::Rect::from_min_size(
            egui::pos2(world_rect.min.x + 1.0, world_rect.center().y - 7.0),
            egui::vec2(14.0, 14.0),
        );
        draw_hierarchy_arrow(
            ui.painter(),
            world_arrow,
            world_collapsed,
            crate::theme::TEXT_NORMAL,
        );
        ui.painter().text(
            egui::pos2(world_rect.min.x + 18.0, world_rect.center().y),
            egui::Align2::LEFT_CENTER,
            i18n.t(TextKey::WorldRoot),
            egui::FontId::proportional(11.5),
            crate::theme::TEXT_NORMAL,
        );
        if world_response.clicked() {
            self.hierarchy_state.toggle_world();
            ui.ctx().request_repaint();
        }
        if world_response
            .dnd_hover_payload::<gn_scene::Entity>()
            .is_some()
        {
            paint_drop_indicator(ui.painter(), world_rect, DropZone::Into, false);
            if let Some(dropped) = world_response.dnd_release_payload::<gn_scene::Entity>() {
                pending_reparent = Some((*dropped, None, 0));
            }
        }
        if let Some(payload) = world_response.dnd_hover_payload::<std::path::PathBuf>() {
            let valid = crate::project::is_loadable_model(payload.as_path());
            model_payload_over |= valid;
            paint_drop_indicator(ui.painter(), world_rect, DropZone::Into, !valid);
            if !valid {
                ui.ctx().set_cursor_icon(egui::CursorIcon::NotAllowed);
            }
            if let Some(dropped) = world_response.dnd_release_payload::<std::path::PathBuf>()
                && valid
            {
                pending_model_drop = Some((dropped.as_path().to_path_buf(), None));
            }
        }

        egui::ScrollArea::vertical()
            .id_salt("hierarchy_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for row in &rows {
                    let width = ui.available_width().max(1.0);
                    let (rect, response) = ui.allocate_exact_size(
                        egui::vec2(width, HIERARCHY_ROW_HEIGHT),
                        egui::Sense::click_and_drag(),
                    );
                    // 5i: la fila se arrastra con su Entity como payload;
                    // soltarla sobre otra emparenta o reordena según la
                    // zona (tercio superior = antes, centro = dentro,
                    // tercio inferior = después).
                    response.dnd_set_drag_payload(row.entity);
                    if let Some(dragged) = response.dnd_hover_payload::<gn_scene::Entity>() {
                        let pointer_y = pointer_pos.map(|pos| pos.y).unwrap_or(rect.center().y);
                        let third = rect.height() / 3.0;
                        let zone = if pointer_y < rect.top() + third {
                            DropZone::Before
                        } else if pointer_y > rect.bottom() - third {
                            DropZone::After
                        } else {
                            DropZone::Into
                        };
                        let target_parent = match zone {
                            DropZone::Into => Some(row.entity),
                            DropZone::Before | DropZone::After => self.world.parent_of(row.entity),
                        };
                        let invalid = target_parent.is_some_and(|parent| {
                            parent == *dragged
                                || crate::hierarchy::is_ancestor_of(&self.world, *dragged, parent)
                        });
                        paint_drop_indicator(ui.painter(), rect, zone, invalid);
                        if invalid {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::NotAllowed);
                        }
                        // El payload se consume SIEMPRE al soltar (aunque el
                        // destino sea inválido): si no, quedaría vivo y el
                        // siguiente arrastre lo reutilizaría.
                        if let Some(dropped) = response.dnd_release_payload::<gn_scene::Entity>()
                            && !invalid
                        {
                            let index = match (zone, target_parent) {
                                (DropZone::Into, Some(parent)) => self.world.children(parent).len(),
                                (DropZone::Into, None) => 0,
                                (DropZone::Before | DropZone::After, Some(parent)) => {
                                    let siblings = self.world.children(parent);
                                    let target_index = siblings
                                        .iter()
                                        .position(|child| *child == row.entity)
                                        .unwrap_or(0);
                                    target_index + usize::from(zone == DropZone::After)
                                }
                                // Reordenar raíces no está soportado (el
                                // orden de raíces es el de los índices):
                                // soltar ahí mueve a la raíz.
                                (DropZone::Before | DropZone::After, None) => 0,
                            };
                            pending_reparent = Some((*dropped, target_parent, index));
                        }
                    }
                    if let Some(payload) = response.dnd_hover_payload::<std::path::PathBuf>() {
                        let is_lua = crate::project::is_lua_path(payload.as_path());
                        let valid = is_lua || crate::project::is_loadable_model(payload.as_path());
                        model_payload_over |= valid;
                        paint_drop_indicator(ui.painter(), rect, DropZone::Into, !valid);
                        if !valid {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::NotAllowed);
                        }
                        if let Some(dropped) = response.dnd_release_payload::<std::path::PathBuf>()
                            && valid
                        {
                            if is_lua {
                                pending_script_drop =
                                    Some((dropped.as_path().to_path_buf(), row.entity));
                            } else {
                                pending_model_drop =
                                    Some((dropped.as_path().to_path_buf(), Some(row.entity)));
                            }
                        }
                    }
                    let is_selected = selected == Some(row.entity);
                    let selected_hidden = selected.is_some_and(|entity| {
                        self.hierarchy_state.is_collapsed(row.entity)
                            && hierarchy::is_ancestor_of(&self.world, row.entity, entity)
                    });
                    let label = hierarchy::display_label(&self.world, row.entity, unnamed);
                    let collapsed = self.hierarchy_state.is_collapsed(row.entity);
                    let renaming_here = self
                        .renaming
                        .as_ref()
                        .is_some_and(|renaming| renaming.entity == row.entity);
                    let (arrow_rect, icon_rect) = paint_hierarchy_row(
                        ui,
                        ui.painter(),
                        rect,
                        row,
                        if renaming_here {
                            None
                        } else {
                            Some(label.as_str())
                        },
                        is_selected,
                        response.hovered(),
                        collapsed,
                        selected_hidden,
                    );
                    // Renombrado en curso: un campo de texto ocupa el hueco
                    // del nombre, con todo seleccionado al entrar. Enter o
                    // perder el foco confirman; Escape cancela.
                    if renaming_here {
                        let renaming = self.renaming.as_mut().expect("renombrando esta fila");
                        let text_rect = egui::Rect::from_min_max(
                            egui::pos2(icon_rect.max.x + 6.0, rect.top() + 2.0),
                            egui::pos2(rect.right() - 6.0, rect.bottom() - 2.0),
                        );
                        let field = ui.put(
                            text_rect,
                            egui::TextEdit::singleline(&mut renaming.buffer)
                                .id(ui.scope_id().with(("rename_field", row.entity))),
                        );
                        if renaming.focus {
                            field.request_focus();
                            if let Some(mut edit_state) =
                                egui::text_edit::TextEditState::load(ui.ctx(), field.id)
                            {
                                edit_state.cursor.set_char_range(Some(
                                    egui::text::CCursorRange::two(
                                        egui::text::CCursor::new(0),
                                        egui::text::CCursor::new(renaming.buffer.chars().count()),
                                    ),
                                ));
                                edit_state.store(ui.ctx(), field.id);
                            }
                            renaming.focus = false;
                        }
                        let (escape, enter) = ui.input(|input| {
                            (
                                input.key_pressed(egui::Key::Escape),
                                input.key_pressed(egui::Key::Enter),
                            )
                        });
                        let lost = field.lost_focus();
                        if escape {
                            self.finish_rename(false);
                        } else if enter || lost {
                            self.finish_rename(true);
                        }
                    }
                    // La selección vive dentro de esta fila plegada: un
                    // punto naranja la avisa sin invadir el resaltado de
                    // la fila (que no es la seleccionada).
                    if selected_hidden {
                        response
                            .clone()
                            .on_hover_text(self.i18n.t(TextKey::HierarchySelectedHidden));
                    }
                    // Copia flotante que sigue al cursor por encima de todo
                    // mientras se arrastra (el hueco de la fila se conserva:
                    // los destinos no se mueven bajo el puntero).
                    if response.dragged()
                        && let Some(pointer) = ui.ctx().pointer_interact_pos()
                    {
                        let ghost_rect = egui::Rect::from_center_size(pointer, rect.size());
                        let layer = egui::LayerId::new(
                            egui::Order::Tooltip,
                            ui.scope_id().with(("hierarchy_ghost", row.entity)),
                        );
                        let ghost = ui.ctx().layer_painter(layer);
                        ghost.rect_filled(
                            ghost_rect,
                            egui::CornerRadius::same(3),
                            crate::theme::HOVER_BG,
                        );
                        let _ = paint_hierarchy_row(
                            ui,
                            &ghost,
                            ghost_rect,
                            row,
                            Some(label.as_str()),
                            false,
                            true,
                            collapsed,
                            false,
                        );
                        ghost.rect_stroke(
                            ghost_rect,
                            egui::CornerRadius::same(3),
                            egui::Stroke::new(1.0, crate::theme::ACCENT),
                            egui::StrokeKind::Inside,
                        );
                        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                    }
                    response
                        .clone()
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    let row_entity = row.entity;
                    let folder_color = self.world.folder_color_of(row_entity);
                    response.clone().context_menu(|ui| {
                        hierarchy_create_menu(
                            ui,
                            i18n,
                            can_add_light,
                            Some(row_entity),
                            &mut pending_create,
                            &mut pending_delete,
                            &mut pending_duplicate,
                            folder_color.as_deref(),
                            &mut pending_folder_color,
                        );
                    });
                    self.hierarchy_layout.push(HierarchyLayoutRow {
                        entity: row.entity,
                        rect,
                        arrow_rect,
                        icon_rect,
                        selected: is_selected,
                        selected_hidden,
                    });
                    if response.clicked() {
                        // La fila no se queda con el foco de teclado: la
                        // Jerarquía no tiene entrada de teclado y, con el
                        // foco aquí, `egui_wants_keyboard_input` bloquearía
                        // los atajos W/E/R del Viewport (5d).
                        response.surrender_focus();
                        let on_arrow = arrow_rect.is_some_and(|arrow| {
                            pointer_pos.is_some_and(|pos| arrow.contains(pos))
                        });
                        if on_arrow {
                            self.hierarchy_state.toggle(row.entity);
                            // La lista cambia al frame siguiente: se pide
                            // un repintado de UI para verlo en el acto (el
                            // Viewport no se ensucia: la selección no cambió).
                            ui.ctx().request_repaint();
                        } else if self.selection.select(Some(row.entity)) {
                            // Mismo arreglo que en el Viewport (D86): el
                            // contorno y el gizmo nuevos se ven este frame.
                            self.viewport_dirty = true;
                            info!("selección: {label} (Jerarquía)");
                        }
                    }
                    // Doble click en la fila: renombrar (la primera
                    // pulsación ya seleccionó la entidad).
                    if response.double_clicked() {
                        self.start_rename(row.entity);
                    }
                }
                // Espacio vacío bajo las filas: el mismo menú de
                // creación, sin «Eliminar». Un relleno clicable tras
                // las filas (el fondo bajo el ScrollArea no recibe
                // los clicks: queda tapado por el área de scroll).
                let filler_height = ui.available_height().max(48.0);
                let (filler_rect, filler_response) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width().max(1.0), filler_height),
                    egui::Sense::click(),
                );
                // 5i: soltar en el vacío devuelve la entidad arrastrada a la raíz.
                if filler_response
                    .dnd_hover_payload::<gn_scene::Entity>()
                    .is_some()
                {
                    ui.painter().rect_stroke(
                        filler_rect.shrink(1.0),
                        egui::CornerRadius::same(3),
                        egui::Stroke::new(1.0, crate::theme::ACCENT),
                        egui::StrokeKind::Inside,
                    );
                    if let Some(dropped) = filler_response.dnd_release_payload::<gn_scene::Entity>()
                    {
                        pending_reparent = Some((*dropped, None, 0));
                    }
                }
                if let Some(payload) = filler_response.dnd_hover_payload::<std::path::PathBuf>() {
                    let valid = crate::project::is_loadable_model(payload.as_path());
                    model_payload_over |= valid;
                    paint_drop_indicator(ui.painter(), filler_rect, DropZone::Into, !valid);
                    if !valid {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::NotAllowed);
                    }
                    if let Some(dropped) =
                        filler_response.dnd_release_payload::<std::path::PathBuf>()
                        && valid
                    {
                        pending_model_drop = Some((dropped.as_path().to_path_buf(), None));
                    }
                }
                filler_response.clone().context_menu(|ui| {
                    hierarchy_create_menu(
                        ui,
                        i18n,
                        can_add_light,
                        None,
                        &mut pending_create,
                        &mut pending_delete,
                        &mut pending_duplicate,
                        None,
                        &mut pending_folder_color,
                    );
                });
            });
        // Resaltado del panel entero mientras se arrastra un modelo válido.
        if model_payload_over {
            ui.painter().rect_stroke(
                panel_rect.shrink(1.0),
                egui::CornerRadius::same(4),
                egui::Stroke::new(1.5, crate::theme::ACCENT),
                egui::StrokeKind::Inside,
            );
        }
        if let Some(kind) = pending_create {
            self.execute_create_kind(kind);
        }
        if let Some(entity) = pending_duplicate {
            self.duplicate_entity(entity);
        }
        if let Some(entity) = pending_folder_color {
            let anchor = egui::pos2(panel_rect.left() + 8.0, panel_rect.top() + 56.0);
            self.open_folder_color_editor(entity, anchor);
        }
        if let Some(entity) = pending_delete {
            self.execute_delete_entity(entity);
        }
        if let Some((entity, parent, index)) = pending_reparent {
            self.execute_reparent(entity, parent, index);
        }
        if let Some((model, parent)) = pending_model_drop {
            self.drop_model_into_hierarchy(&model, parent);
        }
        if let Some((script, entity)) = pending_script_drop {
            self.drop_script_into_entity(&script, entity);
        }
        // Popup de color de carpeta (si está abierto): flota sobre todo.
        self.folder_color_popup(ui.ctx());
    }

    /// Panel Componentes (Inspector 5b): nombre y secciones plegables
    /// (Transform editable; Malla y Luz en solo lectura). Devuelve la
    /// edicion pedida para aplicarla tras el panel. Extraido de ui() para
    /// poder probarlo headless con eventos sinteticos (arreglo 5b-bis).
    fn inspector_panel(&mut self, ui: &mut egui::Ui) -> Option<(gn_scene::Entity, InspectorEdit)> {
        // En Modo Play la edición está congelada: el panel se ve pero no
        // responde.
        if self.play.is_some() {
            ui.disable();
        }
        // 5g: red de cierre de la interacción anterior si el
        // anfitrión no la cerró en su frame (p. ej. al perder el
        // foco sin edición en el frame del cierre).
        if self.inspector_end_pending {
            self.finish_inspector_interaction();
        }
        if self.inspector_light_end_pending {
            self.finish_light_interaction();
        }
        if self.inspector_collider_end_pending {
            self.finish_collider_interaction();
        }
        self.inspector_field_rects.clear();
        let mut pending_add: Option<crate::inspector::ComponentKind> = None;
        match self.selection.selected() {
            Some(entity) => {
                if self.world.is_folder(entity) {
                    // Una carpeta no admite componentes: sin botón +.
                    panel_title(ui, self.i18n.t(TextKey::Components), PanelIcon::Components);
                } else {
                    let addable = crate::inspector::addable_components(
                        self.world.transform_of(entity).is_some(),
                        self.world.mesh_source_of(entity).is_some()
                            || self.world.mesh_renderer_of(entity).is_some(),
                        self.world.directional_light_of(entity).is_some(),
                        self.world.texture_source_of(entity).is_some(),
                        self.world.camera_of(entity).is_some(),
                        self.world.collider_of(entity).is_some(),
                        self.world.physics_of(entity).is_some(),
                    );
                    panel_title_with_action(
                        ui,
                        self.i18n.t(TextKey::Components),
                        PanelIcon::Components,
                        |ui| {
                            // Siempre presente (aunque no haya nada que añadir) para
                            // que la altura de la fila no dependa de la selección.
                            ui.add_enabled_ui(!addable.is_empty(), |ui| {
                                ui.menu_button("+", |ui| {
                                    for kind in &addable {
                                        if ui
                                            .button(self.i18n.t(component_text_key(*kind)))
                                            .clicked()
                                        {
                                            pending_add = Some(*kind);
                                            ui.close();
                                        }
                                    }
                                });
                            });
                        },
                    );
                }
            }
            None => panel_title(ui, self.i18n.t(TextKey::Components), PanelIcon::Components),
        }
        let Some(entity) = self.selection.selected() else {
            ui.label(self.i18n.t(TextKey::NoSelection));
            return None;
        };
        if let Some(kind) = pending_add {
            return Some((entity, InspectorEdit::AddComponent(kind)));
        }
        if self.world.is_folder(entity) {
            // Carpeta: lo único editable es su nombre, aquí en la cabecera.
            let before = self.world.name_of(entity).unwrap_or_default();
            let mut buffer = match &self.inspector_folder_name {
                Some((edited, text)) if *edited == entity => text.clone(),
                _ => before.clone(),
            };
            let response = ui.add(
                egui::TextEdit::singleline(&mut buffer)
                    .desired_width(f32::INFINITY)
                    .hint_text(self.i18n.t(TextKey::UnnamedEntity)),
            );
            if response.changed() {
                self.inspector_folder_name = Some((entity, buffer.clone()));
            }
            if response.lost_focus() {
                let after = buffer.trim().to_string();
                self.inspector_folder_name = None;
                if !after.is_empty() && after != before {
                    let id = self.registry.id_for(entity);
                    if let Some(command) =
                        crate::history::Command::rename(id, before, after.clone())
                    {
                        match self
                            .history
                            .execute(&mut self.world, &mut self.registry, command)
                        {
                            Ok(Some(_)) => info!("inspector: carpeta renombrada a {after}"),
                            Ok(None) => {}
                            Err(err) => error!("inspector: no se pudo renombrar: {err}"),
                        }
                    }
                }
            }
            ui.add_space(4.0);
            ui.separator();
            ui.add_space(8.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    egui::RichText::new(self.i18n.t(TextKey::FolderNoComponents))
                        .color(crate::theme::TEXT_MUTED),
                );
            });
            return None;
        }
        ui.label(
            egui::RichText::new(hierarchy::display_label(
                &self.world,
                entity,
                self.i18n.t(TextKey::UnnamedEntity),
            ))
            .font(egui::FontId::new(
                15.0,
                egui::FontFamily::Name(crate::theme::FONT_SEMIBOLD.into()),
            ))
            .color(crate::theme::TEXT_NORMAL),
        );
        ui.add_space(2.0);
        ui.separator();
        ui.add_space(4.0);

        // Cabecera fija (título con +, nombre de la entidad): el cuerpo de
        // tarjetas va en su propio ScrollArea para que nunca se salga del
        // panel con muchos componentes o secciones desplegadas.
        let mut edit = None;
        egui::ScrollArea::vertical()
            .id_salt("inspector_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // Margen derecho: la barra de desplazamiento no tapa los
                // botones ⋮ ni los bordes de las tarjetas.
                ui.set_max_width((ui.available_width() - 6.0).max(0.0));
                edit = self.inspector_body(ui, entity);
            });
        edit
    }

    /// Cuerpo del Inspector (dentro de su ScrollArea): las tarjetas de los
    /// componentes de la entidad seleccionada.
    fn inspector_body(
        &mut self,
        ui: &mut egui::Ui,
        entity: gn_scene::Entity,
    ) -> Option<(gn_scene::Entity, InspectorEdit)> {
        if let Some(transform) = self.world.transform_of(entity) {
            // Los campos editan el espacio elegido: local («solo él») o global,
            // que es la transformación del mundo descompuesta. El conmutador
            // solo existe si hay hijos a los que arrastrar; una hoja (tenga o
            // no padre) se edita siempre en Global: su Local solo tiene
            // sentido como opción de un padre.
            let has_children = !self.world.children(entity).is_empty();
            let global_space = !has_children || self.transform_space == TransformSpace::Global;
            let global = global_space
                .then(|| crate::inspector::global_components_of(&self.world, entity))
                .flatten();
            let mut position = global
                .map(|global| global.translation.to_array())
                .unwrap_or(transform.translation.to_array());
            let mut rotation = match global {
                Some(global) => crate::inspector::quat_to_degrees(global.rotation),
                None => {
                    crate::inspector::rotation_degrees_of(&self.world, entity).unwrap_or_default()
                }
            };
            let mut scale = global
                .map(|global| global.scale.to_array())
                .unwrap_or(transform.scale.to_array());
            // 5e: solo se pintan las filas con sentido para esta
            // entidad (la luz no tiene fila de Escala). Sin
            // propiedades (no debería pasar con Transform presente)
            // se muestra todo, como hasta hoy.
            let props =
                self.world
                    .transform_properties(entity)
                    .unwrap_or(gn_scene::TransformProperties {
                        position: true,
                        rotation: true,
                        scale: true,
                    });
            let i18n = self.i18n;
            let mut field_rects: Vec<egui::Rect> = Vec::new();
            // 5g: principio/fin de interacción de los campos, para
            // agrupar el arrastre o el tecleo en un solo comando.
            let mut field_started = false;
            let mut field_ended = false;
            let section = collapsible_section(
                ui,
                "inspector_transform",
                crate::theme::ACCENT_TEXT,
                SectionIcon::Move,
                i18n.t(TextKey::ComponentTransform),
                Some(i18n.t(TextKey::Reset)),
                true,
                |ui| {
                    let mut edit = None;
                    // Filas en línea más bajas que las apiladas: un hueco
                    // vertical mayor entre ellas para que la sección respire.
                    ui.spacing_mut().item_spacing.y = INSPECTOR_ROW_SPACING_Y;
                    // El conmutador solo tiene sentido si la entidad puede
                    // arrastrar hijos: sin hijos, campos normales.
                    self.space_toggle_rects.clear();
                    if has_children {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            let mut toggles = Vec::new();
                            for (space, key) in [
                                (TransformSpace::Local, TextKey::TransformSpaceLocal),
                                (TransformSpace::Global, TextKey::TransformSpaceGlobal),
                            ] {
                                let response =
                                    ui.selectable_label(self.transform_space == space, i18n.t(key));
                                toggles.push((space, response.rect));
                                if response.clicked() {
                                    self.transform_space = space;
                                }
                            }
                            self.space_toggle_rects = toggles;
                        });
                    }
                    // Revisión de interfaz: las tres filas X/Y/Z del Transform comparten UNA
                    // sola disposición (modo, ancho de etiqueta y de campo)
                    // para que las columnas queden alineadas entre filas; se
                    // congela mientras se interactúa con cualquiera de ellas.
                    let mut group_labels = Vec::new();
                    if props.position {
                        group_labels.push(TextKey::Position);
                    }
                    if props.rotation {
                        group_labels.push(TextKey::Rotation);
                    }
                    if props.scale {
                        group_labels.push(TextKey::Scale);
                    }
                    let previous = if matches!(
                        self.active_inspector_row,
                        Some(TextKey::Position | TextKey::Rotation | TextKey::Scale)
                    ) {
                        self.transform_row_layout
                    } else {
                        None
                    };
                    let layout = row_group_layout(
                        ui,
                        i18n,
                        &group_labels,
                        previous,
                        egui::FontId::proportional(INSPECTOR_ROW_FONT),
                    );
                    self.transform_row_layout = Some(layout.mode);
                    if props.position {
                        let (changed, started, ended) = vec3_edit_row(
                            ui,
                            i18n,
                            TextKey::Position,
                            [TextKey::AxisX, TextKey::AxisY, TextKey::AxisZ],
                            &mut position,
                            &mut field_rects,
                            layout,
                        );
                        if started {
                            self.active_inspector_row = Some(TextKey::Position);
                        }
                        if ended && self.active_inspector_row == Some(TextKey::Position) {
                            self.active_inspector_row = None;
                        }
                        field_started |= started;
                        field_ended |= ended;
                        if let Some((axis, value)) = changed {
                            edit = if global_space {
                                self.global_edit(TextKey::Position, axis, value)
                            } else {
                                Some(InspectorEdit::Position(axis, value))
                            };
                        }
                    }
                    if props.rotation {
                        let (changed, started, ended) = vec3_edit_row(
                            ui,
                            i18n,
                            TextKey::Rotation,
                            [TextKey::AxisX, TextKey::AxisY, TextKey::AxisZ],
                            &mut rotation,
                            &mut field_rects,
                            layout,
                        );
                        if started {
                            self.active_inspector_row = Some(TextKey::Rotation);
                        }
                        if ended && self.active_inspector_row == Some(TextKey::Rotation) {
                            self.active_inspector_row = None;
                        }
                        field_started |= started;
                        field_ended |= ended;
                        if let Some((axis, value)) = changed {
                            edit = if global_space {
                                self.global_edit(TextKey::Rotation, axis, value)
                            } else {
                                Some(InspectorEdit::Rotation(axis, value))
                            };
                        }
                    }
                    if props.scale {
                        let (changed, started, ended) = vec3_edit_row(
                            ui,
                            i18n,
                            TextKey::Scale,
                            [TextKey::AxisX, TextKey::AxisY, TextKey::AxisZ],
                            &mut scale,
                            &mut field_rects,
                            layout,
                        );
                        if started {
                            self.active_inspector_row = Some(TextKey::Scale);
                        }
                        if ended && self.active_inspector_row == Some(TextKey::Scale) {
                            self.active_inspector_row = None;
                        }
                        field_started |= started;
                        field_ended |= ended;
                        if let Some((axis, value)) = changed {
                            edit = if global_space {
                                self.global_edit(TextKey::Scale, axis, value)
                            } else {
                                Some(InspectorEdit::Scale(axis, value))
                            };
                        }
                    }
                    // Parental (solo lectura): la transformación global del
                    // padre, con el mismo formato que los campos.
                    if let Some(parent) = self.world.parent_of(entity)
                        && let Some(parent_global) =
                            crate::inspector::global_components_of(&self.world, parent)
                    {
                        ui.separator();
                        let numbers = |values: [f32; 3]| {
                            values
                                .iter()
                                .map(|value| crate::inspector::format_editor_value(*value as f64))
                                .collect::<Vec<_>>()
                                .join(", ")
                        };
                        ui.label(
                            egui::RichText::new(i18n.t(TextKey::Parental))
                                .color(crate::theme::TEXT_MUTED)
                                .small(),
                        );
                        ui.label(
                            egui::RichText::new(format!(
                                "({}) · ({})° · ({})",
                                numbers(parent_global.translation.to_array()),
                                numbers(crate::inspector::quat_to_degrees(parent_global.rotation)),
                                numbers(parent_global.scale.to_array()),
                            ))
                            .color(crate::theme::TEXT_MUTED)
                            .small(),
                        );
                    }
                    // La corrección de emparentado (cizalladura) se puede
                    // limpiar: se dobla en el local con la mejor aproximación.
                    if self.world.parent_inverse_of(entity).is_some()
                        && ui
                            .small_button(i18n.t(TextKey::ClearParentInverse))
                            .clicked()
                    {
                        edit = Some(InspectorEdit::ClearParentInverse);
                    }
                    edit
                },
            );
            let transform_edit = section.body;
            let reset_clicked = section.button;
            self.reset_button_rect = section.button_rect;
            if section.remove {
                return Some((
                    entity,
                    InspectorEdit::RemoveComponent(crate::inspector::ComponentKind::Transform),
                ));
            }
            self.inspector_field_rects = field_rects;
            // 5g: al empezar una interacción se guarda la foto exacta
            // actual (la edición de este frame aún no se ha aplicado:
            // el anfitrión la aplica tras el panel); al terminar se
            // pide el cierre tras aplicar. Si ya había foto de una
            // interacción anterior no se sobrescribe.
            if field_started
                && self.inspector_before.is_none()
                && let Some(current) = self.world.transform_of(entity)
            {
                let children = self
                    .world
                    .children(entity)
                    .into_iter()
                    .filter_map(|child| {
                        self.world
                            .transform_of(child)
                            .map(|local| (child, local, self.world.parent_inverse_of(child)))
                    })
                    .collect();
                // Ancla de la compensación en Local: globales de los hijos
                // tal como están al empezar (no se re-capturan cada frame).
                self.inspector_children_global = self
                    .world
                    .children(entity)
                    .into_iter()
                    .filter_map(|child| {
                        self.world
                            .global_transform_of(child)
                            .map(|global| (child, global))
                    })
                    .collect();
                self.inspector_before = Some((entity, current, children));
            }
            if field_ended && self.inspector_before.is_some() {
                self.inspector_end_pending = true;
            }
            if reset_clicked {
                return Some((entity, InspectorEdit::Reset));
            }
            if let Some(edit) = transform_edit.flatten() {
                return Some((entity, edit));
            }
        }

        if self.world.mesh_source_of(entity).is_some()
            || self.world.mesh_renderer_of(entity).is_some()
        {
            let i18n = self.i18n;
            let source = self.world.mesh_source_of(entity);
            let models = self
                .explorer_tree
                .as_ref()
                .map(|tree| tree.loadable_models())
                .unwrap_or_default();
            let mut chosen: Option<gn_scene::MeshSource> = None;
            let section = collapsible_section(
                ui,
                "inspector_mesh",
                crate::theme::TEXT_MUTED,
                SectionIcon::Square,
                i18n.t(TextKey::ComponentMesh),
                None,
                true,
                |ui| {
                    let selected_text = match &source {
                        Some(source) => mesh_source_label(i18n, source),
                        None => i18n.t(TextKey::Unassigned).to_string(),
                    };
                    let combo = egui::ComboBox::from_id_salt("mesh_source_combo")
                        .selected_text(selected_text)
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_label(
                                    matches!(
                                        &source,
                                        Some(gn_scene::MeshSource::Unassigned) | None
                                    ),
                                    i18n.t(TextKey::Unassigned),
                                )
                                .clicked()
                            {
                                chosen = Some(gn_scene::MeshSource::Unassigned);
                            }
                            for (key, primitive) in [
                                (TextKey::PrimitiveCube, gn_scene::MeshSource::Cube),
                                (TextKey::DemoSphere, gn_scene::MeshSource::Sphere),
                                (TextKey::DemoCapsule, gn_scene::MeshSource::Capsule),
                                (TextKey::DemoPlane, gn_scene::MeshSource::Plane),
                            ] {
                                if ui
                                    .selectable_label(
                                        source.as_ref() == Some(&primitive),
                                        i18n.t(key),
                                    )
                                    .clicked()
                                {
                                    chosen = Some(primitive);
                                }
                            }
                            if !models.is_empty() {
                                ui.separator();
                                for model in &models {
                                    let path = model.to_string_lossy().replace('\\', "/");
                                    let candidate = gn_scene::MeshSource::Model(path.clone());
                                    let name = model
                                        .file_name()
                                        .map(|name| name.to_string_lossy().into_owned())
                                        .unwrap_or_else(|| path.clone());
                                    if ui
                                        .selectable_label(source.as_ref() == Some(&candidate), name)
                                        .on_hover_text(path)
                                        .clicked()
                                    {
                                        chosen = Some(candidate);
                                    }
                                }
                            }
                        });
                    // Arrastrar un modelo del Explorador y soltarlo sobre
                    // el campo también lo asigna.
                    let response = combo.response;
                    if let Some(payload) = response.dnd_hover_payload::<std::path::PathBuf>() {
                        let valid = crate::project::is_loadable_model(payload.as_path());
                        paint_drop_indicator(ui.painter(), response.rect, DropZone::Into, !valid);
                        if !valid {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::NotAllowed);
                        }
                        if let Some(dropped) = response.dnd_release_payload::<std::path::PathBuf>()
                            && valid
                        {
                            chosen = Some(gn_scene::MeshSource::Model(
                                dropped.as_path().to_string_lossy().replace('\\', "/"),
                            ));
                        }
                    }
                },
            );
            if let Some(source) = chosen {
                return Some((entity, InspectorEdit::SetMeshSource(source)));
            }
            if section.remove {
                return Some((
                    entity,
                    InspectorEdit::RemoveComponent(crate::inspector::ComponentKind::Mesh),
                ));
            }
        }

        if self.world.texture_source_of(entity).is_some() {
            let i18n = self.i18n;
            let texture = self.world.texture_source_of(entity);
            let images = self
                .explorer_tree
                .as_ref()
                .map(|tree| tree.loadable_images())
                .unwrap_or_default();
            let models = self
                .explorer_tree
                .as_ref()
                .map(|tree| tree.loadable_models())
                .unwrap_or_default();
            let mesh_model = self
                .world
                .mesh_source_of(entity)
                .and_then(|source| match source {
                    gn_scene::MeshSource::Model(path) => Some(path),
                    _ => None,
                });
            let notice = self.texture_notice.clone();
            let mut chosen: Option<gn_scene::TextureSource> = None;
            let section = collapsible_section(
                ui,
                "inspector_texture",
                crate::theme::FILE_IMAGE,
                SectionIcon::Square,
                i18n.t(TextKey::ComponentTexture),
                None,
                true,
                |ui| {
                    let selected_text = match &texture {
                        Some(texture) => texture_source_label(i18n, texture),
                        None => i18n.t(TextKey::Unassigned).to_string(),
                    };
                    let combo = egui::ComboBox::from_id_salt("texture_source_combo")
                        .selected_text(selected_text)
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_label(
                                    matches!(
                                        &texture,
                                        Some(gn_scene::TextureSource::Unassigned) | None
                                    ),
                                    i18n.t(TextKey::Unassigned),
                                )
                                .clicked()
                            {
                                chosen = Some(gn_scene::TextureSource::Unassigned);
                            }
                            for image in &images {
                                let path = image.to_string_lossy().replace('\\', "/");
                                let candidate = gn_scene::TextureSource::Image(path.clone());
                                let name = image
                                    .file_name()
                                    .map(|name| name.to_string_lossy().into_owned())
                                    .unwrap_or_else(|| path.clone());
                                if ui
                                    .selectable_label(texture.as_ref() == Some(&candidate), name)
                                    .on_hover_text(path)
                                    .clicked()
                                {
                                    chosen = Some(candidate);
                                }
                            }
                            if !models.is_empty() {
                                ui.separator();
                                for model in &models {
                                    let path = model.to_string_lossy().replace('\\', "/");
                                    let candidate = gn_scene::TextureSource::Model(path.clone());
                                    let name = model
                                        .file_name()
                                        .map(|name| name.to_string_lossy().into_owned())
                                        .unwrap_or_else(|| path.clone());
                                    if ui
                                        .selectable_label(
                                            texture.as_ref() == Some(&candidate),
                                            name,
                                        )
                                        .on_hover_text(path)
                                        .clicked()
                                    {
                                        chosen = Some(candidate);
                                    }
                                }
                            }
                        });
                    if let Some(model) = &mesh_model
                        && ui.button(i18n.t(TextKey::UseModelTexture)).clicked()
                    {
                        chosen = Some(gn_scene::TextureSource::Model(model.clone()));
                    }
                    if let Some(notice) = &notice {
                        ui.label(egui::RichText::new(notice).color(crate::theme::ERROR_TEXT));
                    }
                    // Soltar una imagen o un modelo del Explorador sobre el
                    // campo también lo asigna.
                    let response = combo.response;
                    if let Some(payload) = response.dnd_hover_payload::<std::path::PathBuf>() {
                        let path = payload.as_path();
                        let valid = crate::project::is_image_path(path)
                            || crate::project::is_loadable_model(path);
                        paint_drop_indicator(ui.painter(), response.rect, DropZone::Into, !valid);
                        if !valid {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::NotAllowed);
                        }
                        if let Some(dropped) = response.dnd_release_payload::<std::path::PathBuf>()
                            && valid
                        {
                            chosen = Some(texture_source_from_path(dropped.as_path()));
                        }
                    }
                },
            );
            if let Some(texture) = chosen {
                return Some((entity, InspectorEdit::SetTextureSource(texture)));
            }
            if section.remove {
                return Some((
                    entity,
                    InspectorEdit::RemoveComponent(crate::inspector::ComponentKind::Texture),
                ));
            }
        }

        if let Some(camera) = self.world.camera_of(entity) {
            let i18n = self.i18n;
            let mut edited = camera;
            let mut commit = false;
            let section = collapsible_section(
                ui,
                "inspector_camera",
                crate::theme::ACCENT_TEXT,
                SectionIcon::Square,
                i18n.t(TextKey::ComponentCamera),
                None,
                true,
                |ui| {
                    ui.horizontal(|ui| {
                        ui.label(i18n.t(TextKey::Projection));
                        egui::ComboBox::from_id_salt("camera_projection")
                            .selected_text(match edited.projection {
                                gn_scene::CameraProjection::Perspective { .. } => {
                                    i18n.t(TextKey::Perspective)
                                }
                                gn_scene::CameraProjection::Orthographic { .. } => {
                                    i18n.t(TextKey::Orthographic)
                                }
                            })
                            .show_ui(ui, |ui| {
                                if ui
                                    .selectable_label(
                                        matches!(
                                            edited.projection,
                                            gn_scene::CameraProjection::Perspective { .. }
                                        ),
                                        i18n.t(TextKey::Perspective),
                                    )
                                    .clicked()
                                    && !matches!(
                                        edited.projection,
                                        gn_scene::CameraProjection::Perspective { .. }
                                    )
                                {
                                    edited.projection = gn_scene::CameraProjection::Perspective {
                                        fov_degrees: 60.0,
                                    };
                                    commit = true;
                                }
                                if ui
                                    .selectable_label(
                                        matches!(
                                            edited.projection,
                                            gn_scene::CameraProjection::Orthographic { .. }
                                        ),
                                        i18n.t(TextKey::Orthographic),
                                    )
                                    .clicked()
                                    && !matches!(
                                        edited.projection,
                                        gn_scene::CameraProjection::Orthographic { .. }
                                    )
                                {
                                    edited.projection =
                                        gn_scene::CameraProjection::Orthographic { size: 10.0 };
                                    commit = true;
                                }
                            });
                    });
                    // Un comando por interacción: al soltar el arrastre, al
                    // confirmar el texto o al cambiar sin arrastrar.
                    match &mut edited.projection {
                        gn_scene::CameraProjection::Perspective { fov_degrees } => {
                            commit |= numeric_inspector_row(
                                ui,
                                i18n.t(TextKey::FieldOfView),
                                fov_degrees,
                                1.0,
                                10.0..=150.0,
                            );
                        }
                        gn_scene::CameraProjection::Orthographic { size } => {
                            commit |= numeric_inspector_row(
                                ui,
                                i18n.t(TextKey::OrthographicSize),
                                size,
                                0.1,
                                0.1..=1000.0,
                            );
                        }
                    }
                    commit |= numeric_inspector_row(
                        ui,
                        i18n.t(TextKey::NearPlane),
                        &mut edited.near,
                        0.01,
                        0.001..=1000.0,
                    );
                    commit |= numeric_inspector_row(
                        ui,
                        i18n.t(TextKey::FarPlane),
                        &mut edited.far,
                        1.0,
                        0.002..=100000.0,
                    );
                    if toggle_switch(ui, &mut edited.is_main, i18n.t(TextKey::MainCamera)).clicked()
                    {
                        commit = true;
                    }
                    commit.then_some(edited)
                },
            );
            if let Some(camera) = section.body.flatten() {
                return Some((entity, InspectorEdit::SetCamera(camera)));
            }
            if section.remove {
                return Some((
                    entity,
                    InspectorEdit::RemoveComponent(crate::inspector::ComponentKind::Camera),
                ));
            }
        }

        if let Some(light) = self.world.directional_light_of(entity) {
            // 4e etapa 2: color, intensidad y sombra EDITABLES, con la
            // misma agrupación por interacción que el Transform (un
            // arrastre de campo = un comando; teclear y confirmar =
            // otro; la casilla al momento = otro).
            let i18n = self.i18n;
            let mut color = light.color;
            let mut intensity = light.intensity;
            let mut casts_shadow = light.casts_shadow;
            let mut light_field_rects: Vec<egui::Rect> = Vec::new();
            let mut light_started = false;
            let mut light_ended = false;
            let mut shadow_rect: Option<egui::Rect> = None;
            let section = collapsible_section(
                ui,
                "inspector_light",
                crate::theme::SUN_YELLOW,
                SectionIcon::Square,
                i18n.t(TextKey::ComponentLight),
                None,
                true,
                |ui| {
                    let mut edit = None;
                    let previous = if matches!(
                        self.active_inspector_row,
                        Some(TextKey::LightColor | TextKey::LightIntensity)
                    ) {
                        self.light_row_layout
                    } else {
                        None
                    };
                    // Una sola rejilla para Color e Intensidad: columna de
                    // etiqueta común (la más ancha de las dos) y el mismo
                    // ancho de campo para R/G/B e Intensidad. Sus etiquetas se
                    // pintan con la fuente del cuerpo: con esa se miden.
                    let body_font = ui
                        .style()
                        .text_styles
                        .get(&egui::TextStyle::Body)
                        .cloned()
                        .unwrap_or_else(|| egui::FontId::proportional(13.5));
                    let layout = row_group_layout(
                        ui,
                        i18n,
                        &[TextKey::LightColor, TextKey::LightIntensity],
                        previous,
                        body_font,
                    );
                    self.light_row_layout = Some(layout.mode);
                    // Color con selector flotante (swatch + popup HEX/HSV):
                    // la fila conserva la columna de etiqueta del grupo y el
                    // hueco de la letra del eje, como la fila de Intensidad.
                    let (changed, started, ended) = match layout.mode {
                        RowLayout::Inline => {
                            ui.horizontal_top(|ui| {
                                ui.spacing_mut().item_spacing.x = 2.0;
                                ui.add_sized(
                                    [layout.label_width, 0.0],
                                    egui::Label::new(i18n.t(TextKey::LightColor)),
                                );
                                ui.add_space(12.0);
                                crate::color_picker::show_light_color(
                                    ui,
                                    i18n,
                                    &mut color,
                                    &mut self.color_picker,
                                )
                            })
                            .inner
                        }
                        RowLayout::LabelAbove | RowLayout::Stacked => {
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.x = 2.0;
                                ui.label(i18n.t(TextKey::LightColor));
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 2.0;
                                    ui.add_space(12.0);
                                    crate::color_picker::show_light_color(
                                        ui,
                                        i18n,
                                        &mut color,
                                        &mut self.color_picker,
                                    )
                                })
                                .inner
                            })
                            .inner
                        }
                    };
                    if started {
                        self.active_inspector_row = Some(TextKey::LightColor);
                    }
                    if ended && self.active_inspector_row == Some(TextKey::LightColor) {
                        self.active_inspector_row = None;
                    }
                    light_started |= started;
                    light_ended |= ended;
                    if changed {
                        edit = Some(InspectorEdit::LightColorAll(color));
                    }
                    // Intensidad con la misma estructura que la fila Color:
                    // misma columna de etiqueta, mismo ancho de campo y el
                    // campo en la primera columna (bajo R, tras el hueco de
                    // la letra del eje).
                    let (changed, started, ended) = match layout.mode {
                        RowLayout::Inline => {
                            ui.horizontal_top(|ui| {
                                ui.spacing_mut().item_spacing.x = 2.0;
                                ui.add_sized(
                                    [layout.label_width, 0.0],
                                    egui::Label::new(i18n.t(TextKey::LightIntensity)),
                                );
                                ui.add_space(12.0);
                                scalar_field(
                                    ui,
                                    &mut intensity,
                                    layout.field_width,
                                    &mut light_field_rects,
                                )
                            })
                            .inner
                        }
                        RowLayout::LabelAbove | RowLayout::Stacked => {
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.x = 2.0;
                                ui.label(i18n.t(TextKey::LightIntensity));
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 2.0;
                                    ui.add_space(12.0);
                                    scalar_field(
                                        ui,
                                        &mut intensity,
                                        layout.field_width,
                                        &mut light_field_rects,
                                    )
                                })
                                .inner
                            })
                            .inner
                        }
                    };
                    if started {
                        self.active_inspector_row = Some(TextKey::LightIntensity);
                    }
                    if ended && self.active_inspector_row == Some(TextKey::LightIntensity) {
                        self.active_inspector_row = None;
                    }
                    light_started |= started;
                    light_ended |= ended;
                    if changed {
                        edit = Some(InspectorEdit::LightIntensity(intensity));
                    }
                    let checkbox =
                        toggle_switch(ui, &mut casts_shadow, i18n.t(TextKey::ShadowCasting));
                    shadow_rect = Some(checkbox.rect);
                    if checkbox.clicked() {
                        edit = Some(InspectorEdit::LightShadow(casts_shadow));
                    }
                    edit
                },
            );
            let light_edit = section.body;
            if section.remove {
                return Some((
                    entity,
                    InspectorEdit::RemoveComponent(crate::inspector::ComponentKind::Light),
                ));
            }
            self.light_field_rects = light_field_rects;
            self.light_shadow_rect = shadow_rect;
            if light_started
                && self.inspector_light_before.is_none()
                && let Some(current) = crate::inspector::light_properties_of(&self.world, entity)
            {
                self.inspector_light_before = Some((entity, current));
            }
            if light_ended && self.inspector_light_before.is_some() {
                self.inspector_light_end_pending = true;
            }
            if let Some(edit) = light_edit.flatten() {
                return Some((entity, edit));
            }
        }

        if let Some(collider) = self.world.collider_of(entity) {
            let i18n = self.i18n;
            let mut edited = collider;
            let mut commit = false;
            let section = collapsible_section(
                ui,
                "inspector_collider",
                crate::theme::AXIS_Y,
                SectionIcon::Square,
                i18n.t(TextKey::ComponentCollider),
                None,
                true,
                |ui| {
                    ui.horizontal(|ui| {
                        ui.label(i18n.t(TextKey::ColliderShape));
                        egui::ComboBox::from_id_salt("collider_shape")
                            .selected_text(match edited.shape {
                                gn_scene::ColliderShape::Box => i18n.t(TextKey::ShapeBox),
                                gn_scene::ColliderShape::Sphere => i18n.t(TextKey::ShapeSphere),
                                gn_scene::ColliderShape::Capsule => i18n.t(TextKey::ShapeCapsule),
                                gn_scene::ColliderShape::Mesh => i18n.t(TextKey::ShapeMesh),
                                gn_scene::ColliderShape::Plane => i18n.t(TextKey::ShapePlane),
                            })
                            .show_ui(ui, |ui| {
                                for (shape, key) in [
                                    (gn_scene::ColliderShape::Box, TextKey::ShapeBox),
                                    (gn_scene::ColliderShape::Sphere, TextKey::ShapeSphere),
                                    (gn_scene::ColliderShape::Capsule, TextKey::ShapeCapsule),
                                    (gn_scene::ColliderShape::Mesh, TextKey::ShapeMesh),
                                    (gn_scene::ColliderShape::Plane, TextKey::ShapePlane),
                                ] {
                                    if ui
                                        .selectable_label(edited.shape == shape, i18n.t(key))
                                        .clicked()
                                        && edited.shape != shape
                                    {
                                        edited.shape = shape;
                                        commit = true;
                                    }
                                }
                            });
                    });
                    // El tamaño sale del Transform: aquí solo las
                    // propiedades del material del collider.
                    commit |= numeric_inspector_row(
                        ui,
                        i18n.t(TextKey::Friction),
                        &mut edited.friction,
                        0.01,
                        0.0..=10.0,
                    );
                    commit |= numeric_inspector_row(
                        ui,
                        i18n.t(TextKey::Restitution),
                        &mut edited.restitution,
                        0.01,
                        0.0..=1.0,
                    );
                    if toggle_switch(ui, &mut edited.is_trigger, i18n.t(TextKey::IsTrigger))
                        .clicked()
                    {
                        commit = true;
                    }
                    // Transformación local de la colisión respecto a la
                    // entidad (centrar un modelo descentrado, ajustar el
                    // tamaño sin deformar la malla visual).
                    ui.add_space(4.0);
                    let mut offset = edited.offset.to_array();
                    let mut rotation = edited.rotation;
                    let mut scale = edited.scale.to_array();
                    let mut collider_rects: Vec<egui::Rect> = Vec::new();
                    let mut collider_reset: Option<egui::Rect> = None;
                    let mut row_changed = false;
                    let mut row_started = false;
                    let mut row_ended = false;
                    ui.collapsing(i18n.t(TextKey::ColliderTransform), |ui| {
                        // Mismo reparto que las filas del Transform: una
                        // etiqueta a ancho fijo (la más larga) y tres cajas
                        // iguales que caben en el ancho del panel.
                        let available = (ui.available_width() - 16.0).max(0.0);
                        let label_width =
                            [TextKey::ColliderOffset, TextKey::Rotation, TextKey::Scale]
                                .iter()
                                .map(|key| {
                                    editor_text_width(
                                        ui,
                                        i18n.t(*key),
                                        egui::FontId::proportional(INSPECTOR_ROW_FONT),
                                    )
                                })
                                .fold(0.0f32, f32::max);
                        let field_width =
                            ((available - label_width - 3.0 * INSPECTOR_ROW_GAP) / 3.0).max(20.0);
                        for (label, values, enabled_axes) in [
                            (TextKey::ColliderOffset, &mut offset, [true; 3]),
                            (TextKey::Rotation, &mut rotation, [true; 3]),
                            // El plano es finito: se escala en X y Z; su
                            // grosor (Y) es fijo.
                            (
                                TextKey::Scale,
                                &mut scale,
                                if edited.shape == gn_scene::ColliderShape::Plane {
                                    [true, false, true]
                                } else {
                                    [true; 3]
                                },
                            ),
                        ] {
                            let (changed, started, ended) = collider_vec3_row(
                                ui,
                                i18n,
                                label,
                                values,
                                enabled_axes,
                                label_width,
                                field_width,
                                &mut collider_rects,
                            );
                            row_changed |= changed;
                            row_started |= started;
                            row_ended |= ended;
                        }
                        // Restablecer alineado al borde derecho, pegado a
                        // la última fila: un contenedor de alto explícito
                        // (un `with_layout` suelto consumiría todo el alto
                        // restante de la subsección).
                        ui.add_space(4.0);
                        let reset = ui
                            .allocate_ui_with_layout(
                                egui::vec2(ui.available_width(), 20.0),
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| ui.small_button(i18n.t(TextKey::Reset)),
                            )
                            .inner;
                        collider_reset = Some(reset.rect);
                        if reset.clicked() {
                            offset = [0.0; 3];
                            rotation = [0.0; 3];
                            scale = [1.0; 3];
                            commit = true;
                        }
                    });
                    self.collider_field_rects = collider_rects;
                    self.collider_reset_rect = collider_reset;
                    edited.offset = gn_math::Vec3::from(offset);
                    edited.rotation = rotation;
                    edited.scale = gn_math::Vec3::from(scale);
                    // Los valores intermedios del arrastre se aplican en vivo
                    // (el contorno gira ya), y el comando se registra al
                    // terminar la interacción: un solo paso de historial.
                    if row_started
                        && self.inspector_collider_before.is_none()
                        && let Some(current) = self.world.collider_of(entity)
                    {
                        self.inspector_collider_before = Some((entity, current));
                    }
                    if row_ended && self.inspector_collider_before.is_some() {
                        self.inspector_collider_end_pending = true;
                    }
                    (row_changed || commit).then_some(edited)
                },
            );
            if let Some(collider) = section.body.flatten() {
                return Some((entity, InspectorEdit::SetCollider(collider)));
            }
            if section.remove {
                return Some((
                    entity,
                    InspectorEdit::RemoveComponent(crate::inspector::ComponentKind::Collider),
                ));
            }
        }

        if let Some(physics) = self.world.physics_of(entity) {
            let i18n = self.i18n;
            let mut edited = physics;
            let mut commit = false;
            let section = collapsible_section(
                ui,
                "inspector_physics",
                crate::theme::ACCENT_TEXT,
                SectionIcon::Square,
                i18n.t(TextKey::ComponentPhysics),
                None,
                true,
                |ui| {
                    ui.horizontal(|ui| {
                        ui.label(i18n.t(TextKey::BodyType));
                        egui::ComboBox::from_id_salt("physics_body_type")
                            .selected_text(match edited.body_type {
                                gn_scene::BodyType::Dynamic => i18n.t(TextKey::BodyDynamic),
                                gn_scene::BodyType::Static => i18n.t(TextKey::BodyStatic),
                                gn_scene::BodyType::Kinematic => i18n.t(TextKey::BodyKinematic),
                            })
                            .show_ui(ui, |ui| {
                                for (body_type, key) in [
                                    (gn_scene::BodyType::Dynamic, TextKey::BodyDynamic),
                                    (gn_scene::BodyType::Static, TextKey::BodyStatic),
                                    (gn_scene::BodyType::Kinematic, TextKey::BodyKinematic),
                                ] {
                                    if ui
                                        .selectable_label(
                                            edited.body_type == body_type,
                                            i18n.t(key),
                                        )
                                        .clicked()
                                        && edited.body_type != body_type
                                    {
                                        edited.body_type = body_type;
                                        commit = true;
                                    }
                                }
                            });
                    });
                    commit |= numeric_inspector_row(
                        ui,
                        i18n.t(TextKey::Mass),
                        &mut edited.mass,
                        0.1,
                        0.01..=100000.0,
                    );
                    if toggle_switch(ui, &mut edited.use_gravity, i18n.t(TextKey::UseGravity))
                        .clicked()
                    {
                        commit = true;
                    }
                    if toggle_switch(ui, &mut edited.pushable, i18n.t(TextKey::Pushable)).clicked()
                    {
                        commit = true;
                    }
                    ui.horizontal(|ui| {
                        ui.label(i18n.t(TextKey::FreezeRotation));
                        for (axis, key) in [
                            (0, TextKey::AxisX),
                            (1, TextKey::AxisY),
                            (2, TextKey::AxisZ),
                        ] {
                            if ui
                                .checkbox(&mut edited.freeze_rotation[axis], i18n.t(key))
                                .changed()
                            {
                                commit = true;
                            }
                        }
                    });
                    commit.then_some(edited)
                },
            );
            if let Some(physics) = section.body.flatten() {
                return Some((entity, InspectorEdit::SetPhysics(physics)));
            }
            if section.remove {
                return Some((
                    entity,
                    InspectorEdit::RemoveComponent(crate::inspector::ComponentKind::Physics),
                ));
            }
        }

        if let Some(edit) = self.script_sections(ui, entity) {
            return Some((entity, edit));
        }

        None
    }

    #[allow(dead_code)] // los tests construyen el editor por aquí
    fn new(i18n: I18n, exit_after_frames: Option<u64>) -> Result<Self, gn_rhi::RhiError> {
        Self::new_with_options(i18n, exit_after_frames, false)
    }

    /// Como `new`, con la opción de arrancar con una segunda luz con
    /// sombra en la escena demo (`--second-light`, 4e etapa 2): la
    /// escena por defecto no cambia sin el flag.
    fn new_with_options(
        i18n: I18n,
        exit_after_frames: Option<u64>,
        second_light: bool,
    ) -> Result<Self, gn_rhi::RhiError> {
        Self::new_with_flags(
            i18n,
            EditorFlags {
                exit_after_frames,
                second_light,
                demo_hierarchy: false,
            },
        )
    }

    /// Constructor completo con flags (5h): `--second-light` y
    /// `--demo-hierarchy` solo amplían la escena demo; sin ellos es
    /// la escena de siempre.
    fn new_with_flags(i18n: I18n, flags: EditorFlags) -> Result<Self, gn_rhi::RhiError> {
        let EditorFlags {
            exit_after_frames,
            second_light,
            demo_hierarchy,
        } = flags;
        let context = Arc::new(Context::new_headless()?);
        let mut renderer = Renderer::new_headless(context.clone(), 64, 64, false, false, false)?;
        // 5c.1 (D100): con sombras, como en gn-app y con la misma
        // calidad de 4c.5 (el renderer nace con el flag activo, PCF 2 y
        // spread 2.0, y aquí no se toca ninguno). El pase de 4096² + PCF
        // de 32 taps se paga solo en los renders del Viewport bajo
        // demanda: en reposo no se re-renderiza, contra lo que temía
        // D81, cuyo lag dominante era `convert_capture` (D82). La caché
        // de sombras sigue siendo 4c.6.
        renderer.set_shadows_enabled(true);

        let Some((vertices, indices)) = plane_mesh(1.0, 1.0, 1.0, 1.0) else {
            return Err(gn_rhi::RhiError::MissingRequirement(
                "plane_mesh: tamaño o teselado inválidos para el plano de la demo".into(),
            ));
        };
        let positions: Vec<[f32; 3]> = vertices.iter().map(|vertex| vertex.position).collect();
        let normals: Vec<[f32; 3]> = vertices.iter().map(|vertex| vertex.normal).collect();
        let uvs: Vec<[f32; 2]> = vertices.iter().map(|vertex| vertex.uv).collect();
        let indices: Vec<u32> = indices.into_iter().map(u32::from).collect();
        let plane = renderer.upload_mesh(&positions, &normals, &uvs, &indices)?;
        let cube_mesh: Handle<MeshTag> = renderer.cube_mesh();
        let material: Handle<MaterialTag> = renderer.default_material();

        let (mut world, _demo) =
            scene::build_demo_scene(i18n, plane.clone(), cube_mesh.clone(), material.clone());
        if second_light {
            // 4e etapa 2: contraluz especular a la principal (misma
            // altura, lado opuesto) con sombra, para ver dos sombras
            // sin tocar la escena por defecto.
            let contraluz = world.spawn();
            let rotation = gn_math::light_rotation_from_dir(gn_math::Vec3::new(-0.4, -1.0, -0.3))
                .unwrap_or(gn_math::Quat::IDENTITY);
            world
                .insert(
                    contraluz,
                    gn_scene::Name(i18n.t(TextKey::DemoLightSecondary).to_string()),
                )
                .ok();
            world
                .insert(
                    contraluz,
                    gn_scene::Transform {
                        translation: gn_math::Vec3::new(-2.2, 1.6, 0.0),
                        rotation,
                        ..Default::default()
                    },
                )
                .ok();
            world
                .insert(
                    contraluz,
                    gn_scene::DirectionalLight {
                        color: [1.0, 0.85, 0.7],
                        intensity: 0.7,
                        casts_shadow: true,
                    },
                )
                .ok();
            world.propagate();
        }
        if demo_hierarchy {
            // 5h: padre con dos hijos para probar el borrado en
            // cascada sin esperar al reparentado (5i). Hijos con
            // escala 0.5: uno encima del padre y otro a su lado.
            let padre = world.spawn();
            world
                .insert(
                    padre,
                    gn_scene::Name(i18n.t(TextKey::DemoParent).to_string()),
                )
                .ok();
            world
                .insert(
                    padre,
                    gn_scene::Transform {
                        translation: gn_math::Vec3::new(-1.5, 0.5, 0.0),
                        ..Default::default()
                    },
                )
                .ok();
            world
                .insert(
                    padre,
                    gn_scene::MeshRenderer {
                        mesh: cube_mesh.clone(),
                        material: material.clone(),
                    },
                )
                .ok();
            world.insert(padre, gn_scene::MeshSource::Cube).ok();
            for (suffix, translation) in [
                ("", gn_math::Vec3::new(0.0, 1.0, 0.0)),
                (" 2", gn_math::Vec3::new(1.0, 0.0, 0.0)),
            ] {
                let hijo = world.spawn();
                world
                    .insert(
                        hijo,
                        gn_scene::Name(format!("{}{suffix}", i18n.t(TextKey::DemoChild))),
                    )
                    .ok();
                world
                    .insert(
                        hijo,
                        gn_scene::Transform {
                            translation,
                            scale: gn_math::Vec3::splat(0.5),
                            ..Default::default()
                        },
                    )
                    .ok();
                world
                    .insert(
                        hijo,
                        gn_scene::MeshRenderer {
                            mesh: cube_mesh.clone(),
                            material: material.clone(),
                        },
                    )
                    .ok();
                world.insert(hijo, gn_scene::MeshSource::Cube).ok();
                world.set_parent(hijo, padre).ok();
            }
            world.propagate();
        }
        // 5g: identidad estable de las entidades iniciales (D104):
        // claves 1.. en el orden de `entities()`; las que nazcan
        // después reciben la suya al registrarse (`stable_id_for`).
        let mut registry = crate::history::StableRegistry::new();
        for entity in world.entities() {
            registry.register_new(entity);
        }
        let draw_items = world
            .instances()
            .into_iter()
            .map(|(model, mesh, material)| DrawItem {
                mesh,
                material,
                model,
            })
            .collect();
        // Punto de partida del aviso de cambios sin guardar: el mundo tal
        // cual se acaba de construir (la cámara no cuenta como edición).
        let saved_world_json = world.to_scene(None).to_json().ok();

        Ok(Self {
            i18n,
            renderer: Some(renderer),
            context: Some(context),
            world,
            camera: scene::demo_camera(),
            nav: ViewportNav::new(),
            draw_items,
            viewport_texture: None,
            texture_size: (0, 0),
            cursor_grabbed: false,
            window_had_focus: false,
            selection: Selection::new(),
            hierarchy_state: crate::hierarchy::HierarchyState::new(),
            hierarchy_layout: Vec::new(),
            world_row_rect: None,
            renaming: None,
            shown_panels: None,
            inspector_field_rects: Vec::new(),
            tool_button_rects: Vec::new(),
            click_press: None,
            tool: crate::gizmo::GizmoTool::Move,
            gizmo_hover: None,
            gizmo_drag: None,
            gizmo_drag_before: None,
            gizmo_children_global: Vec::new(),
            history: crate::history::History::new(),
            registry,
            plane_mesh_handle: plane,
            sphere_mesh_handle: None,
            capsule_mesh_handle: None,
            inspector_before: None,
            inspector_children_global: Vec::new(),
            inspector_end_pending: false,
            inspector_light_before: None,
            inspector_light_end_pending: false,
            inspector_collider_before: None,
            inspector_collider_end_pending: false,
            inspector_folder_name: None,
            folder_color_editor: None,
            transform_row_layout: None,
            transform_space: TransformSpace::Global,
            space_toggle_rects: Vec::new(),
            reset_button_rect: None,
            space_tabs_rects: Vec::new(),
            light_row_layout: None,
            color_picker: crate::color_picker::ColorPickerState::default(),
            active_inspector_row: None,
            light_field_rects: Vec::new(),
            light_shadow_rect: None,
            viewport_rect: None,
            pick_items_cache: None,
            viewport_size: (0, 0),
            viewport_dirty: true,
            viewport_renders: 0,
            project: None,
            explorer_tree: None,
            explorer: crate::explorer::ExplorerState::new(),
            pending_delete: None,
            model_cache: std::collections::HashMap::new(),
            image_cache: gn_assets::ImageCache::new(2),
            texture_cache: std::collections::HashMap::new(),
            texture_notice: None,
            explorer_layout: Vec::new(),
            saved_world_json,
            pending_switch: None,
            scene_path: None,
            central_tab: CentralTab::Viewport,
            lua_tabs: Vec::new(),
            pending_lua_close: None,
            pending_open_script: None,
            status_notice: None,
            last_explorer_poll: std::time::Instant::now(),
            show_colliders: false,
            collider_field_rects: Vec::new(),
            collider_reset_rect: None,
            collision_edges_cache: std::collections::HashMap::new(),
            play: None,
            play_notice: None,
            script_vars_cache: std::collections::HashMap::new(),
            script_notice: None,
            creating_script: None,
            script_var_before: None,
            frames: 0,
            exit_after_frames,
        })
    }

    /// Tras una edición del Transform que cambió algo: se reconstruyen
    /// los ítems de dibujo y se invalida la caché de picking. Si la
    /// edición afecta a la textura del Viewport (`texture_affected`),
    /// se ensucia para repintarla este mismo frame (y volver a reposar);
    /// si no (mover una luz: la iluminación direccional solo depende de
    /// su rotación, 5e), solo cambia el overlay de egui y la textura
    /// queda intacta, sin re-render.
    fn refresh_after_transform_edit(&mut self, texture_affected: bool) {
        self.draw_items = self
            .world
            .instances()
            .into_iter()
            .map(|(model, mesh, material)| DrawItem {
                mesh,
                material,
                model,
            })
            .collect();
        self.pick_items_cache = None;
        if texture_affected {
            self.viewport_dirty = true;
        }
    }

    /// ¿Esta entidad se dibuja en la textura del Viewport (5e)? Solo
    /// si tiene malla: la posición o la escala de una luz no aparecen
    /// en la imagen (su marcador es overlay de egui), y mover o
    /// escalar entidades sin malla tampoco dibuja nada nuevo.
    fn draws_in_texture(&self, entity: gn_scene::Entity) -> bool {
        self.world.mesh_renderer_of(entity).is_some()
    }

    /// ¿Rotar esta entidad cambia la textura del Viewport (5e)? Si
    /// tiene malla (su silueta gira) o luz direccional (su dirección
    /// cambia la iluminación y la sombra, como ya pasaba en 5d).
    fn rotation_affects_texture(&self, entity: gn_scene::Entity) -> bool {
        self.world.mesh_renderer_of(entity).is_some()
            || self.world.directional_light_of(entity).is_some()
    }

    /// Carpeta inicial de los diálogos de escena: la raíz del proyecto
    /// abierto si lo hay; si no, la local de escenas; si no existe, el
    /// directorio actual del proceso.
    fn scene_dialog_dir(&self) -> std::path::PathBuf {
        if let Some(project) = &self.project {
            return project.root().to_path_buf();
        }
        let scenes = std::path::Path::new(crate::scene_io::SCENES_DIR);
        if scenes.is_dir() {
            return scenes.to_path_buf();
        }
        std::env::current_dir().unwrap_or_else(|_| scenes.to_path_buf())
    }

    /// Guarda la escena en `path` (crea la carpeta si hace falta) y
    /// devuelve la ruta efectiva, ya con extensión. La cámara viaja con
    /// la escena.
    fn save_scene_to(&mut self, path: &std::path::Path) -> Result<std::path::PathBuf, String> {
        let path = crate::scene_io::with_scene_extension(path);
        let pose = crate::scene_io::camera_pose(&self.camera);
        let scene = self.world.to_scene(Some(pose));
        let json = scene.to_json().map_err(|error| error.to_string())?;
        crate::scene_io::write_scene(&path, &json)?;
        // Lo guardado pasa a ser el punto de partida del aviso de cambios.
        self.saved_world_json = self.world_json();
        Ok(path)
    }

    /// Guardar del menú/atajo: escribe en el archivo actual si lo hay;
    /// si no, pide ruta con el diálogo nativo. Devuelve si se guardó.
    fn save_scene(&mut self) -> bool {
        let path = match &self.scene_path {
            Some(path) => Some(path.clone()),
            None => {
                let directory = self.scene_dialog_dir();
                crate::scene_io::save_dialog(&directory, self.i18n.t(TextKey::SceneFileType))
            }
        };
        let Some(path) = path else {
            return false;
        };
        match self.save_scene_to(&path) {
            Ok(path) => {
                info!("escena: guardada en {}", path.display());
                self.scene_path = Some(path);
                true
            }
            Err(err) => {
                error!("escena: no se pudo guardar {}: {err}", path.display());
                false
            }
        }
    }

    /// Abrir del menú/atajo: elige archivo con el diálogo nativo y lo
    /// carga (con el aviso de cambios sin guardar si hace falta).
    fn open_scene(&mut self) {
        let directory = self.scene_dialog_dir();
        let Some(path) =
            crate::scene_io::open_dialog(&directory, self.i18n.t(TextKey::SceneFileType))
        else {
            return;
        };
        self.request_switch(PendingFileAction::OpenScene(path));
    }

    /// Carga `path` sustituyendo mundo, cámara, selección e historial.
    /// Es atómica: si algo falla (archivo, formato o mallas sin renderer
    /// que las resuelva), el editor queda exactamente como estaba.
    fn load_scene_from(&mut self, path: &std::path::Path) -> Result<(), String> {
        let text = crate::scene_io::read_scene(path)?;
        let scene = gn_scene::SceneFile::from_json(&text).map_err(|error| error.to_string())?;
        let mut world = gn_scene::World::from_scene(&scene).map_err(|error| error.to_string())?;
        self.resolve_scene_world(&mut world)?;
        self.world = world;
        if let Some(pose) = scene.camera {
            self.camera = crate::scene_io::camera_from_pose(pose);
        }
        // Nada de la sesión anterior sobrevive: selección, historial,
        // registro de identidad estable, renombrado y arrastres.
        self.selection = Selection::new();
        self.history = crate::history::History::new();
        self.registry = crate::history::StableRegistry::new();
        self.hierarchy_state = crate::hierarchy::HierarchyState::default();
        self.renaming = None;
        self.color_picker = crate::color_picker::ColorPickerState::default();
        self.inspector_before = None;
        self.inspector_light_before = None;
        self.inspector_collider_before = None;
        self.gizmo_drag = None;
        self.scene_path = Some(path.to_path_buf());
        self.refresh_after_transform_edit(true);
        // La escena recién cargada es el punto de partida del aviso.
        self.saved_world_json = self.world_json();
        info!("escena: cargada desde {}", path.display());
        Ok(())
    }

    /// Resuelve los recursos vivos (mallas y texturas) de un mundo recién
    /// deserializado con las cachés del editor, sin tocar su estado. Lo
    /// comparten cargar escena y el snapshot del Modo Play.
    fn resolve_scene_world(&mut self, world: &mut gn_scene::World) -> Result<(), String> {
        // La malla guardada es semántica: se pide el handle vivo al
        // renderer (y el material por defecto, el único que existe).
        let material = self
            .renderer
            .as_ref()
            .map(|renderer| renderer.default_material());
        for entity in world.entities() {
            let Some(source) = world.mesh_source_of(entity) else {
                continue;
            };
            let mesh = match &source {
                gn_scene::MeshSource::Model(path) => self.model_mesh_handle(path)?,
                // Componente Mesh sin asignar: existe pero no dibuja.
                gn_scene::MeshSource::Unassigned => continue,
                primitive => {
                    let Some(kind) = CreateKind::from_mesh_source(primitive) else {
                        continue;
                    };
                    self.mesh_handle_for_kind(kind)
                        .map_err(|error| error.to_string())?
                }
            };
            let Some(material) = material.clone() else {
                return Err("la escena tiene mallas y no hay contexto gráfico".into());
            };
            world
                .insert(entity, gn_scene::MeshRenderer { mesh, material })
                .map_err(|error| error.to_string())?;
        }
        // Texturas por referencia: se resuelven tras las mallas, con la
        // caché por fuente compartida. Una textura que no se puede cargar
        // no rompe la carga: se avisa y la entidad queda con el material
        // por defecto.
        for entity in world.entities() {
            let Some(texture) = world.texture_source_of(entity) else {
                continue;
            };
            let (gn_scene::TextureSource::Image(path) | gn_scene::TextureSource::Model(path)) =
                &texture
            else {
                continue;
            };
            let Some(mut renderer) = world.mesh_renderer_of(entity) else {
                continue;
            };
            match self.texture_material(path) {
                Ok(material) => {
                    renderer.material = material;
                    world
                        .insert(entity, renderer)
                        .map_err(|error| error.to_string())?;
                }
                Err(err) => warn!("escena: textura de {path}: {err}"),
            }
        }
        world.propagate();
        Ok(())
    }

    /// Mallas de colisión en CPU de las entidades con Collider de forma
    /// Malla: la malla de su componente Mesh, resuelta con las mismas
    /// rutas que el renderer (primitivas de gn-rhi, modelos glTF del
    /// proyecto).
    fn collision_meshes(
        &mut self,
        world: &gn_scene::World,
    ) -> std::collections::HashMap<gn_scene::Entity, gn_physics::CollisionMesh> {
        let mut meshes = std::collections::HashMap::new();
        for entity in world.entities() {
            let Some(collider) = world.collider_of(entity) else {
                continue;
            };
            if collider.shape != gn_scene::ColliderShape::Mesh {
                continue;
            }
            let Some(source) = world.mesh_source_of(entity) else {
                continue;
            };
            if let Some(mesh) = self.collision_mesh_for(&source) {
                meshes.insert(entity, mesh);
            }
        }
        meshes
    }

    /// Vértices e índices en CPU de una fuente de malla, para el collider
    /// de forma Malla (la escala la aplica gn-physics).
    fn collision_mesh_for(
        &mut self,
        source: &gn_scene::MeshSource,
    ) -> Option<gn_physics::CollisionMesh> {
        let (vertices, indices): (Vec<[f32; 3]>, Vec<u32>) = match source {
            gn_scene::MeshSource::Unassigned => return None,
            gn_scene::MeshSource::Cube => (
                gn_rhi::cube_vertices()
                    .iter()
                    .map(|vertex| vertex.position)
                    .collect(),
                gn_rhi::cube_indices()
                    .iter()
                    .map(|index| u32::from(*index))
                    .collect(),
            ),
            gn_scene::MeshSource::Plane => {
                let (vertices, indices) = gn_rhi::plane_mesh(1.0, 1.0, 1.0, 1.0)?;
                (
                    vertices.iter().map(|vertex| vertex.position).collect(),
                    indices.iter().map(|index| u32::from(*index)).collect(),
                )
            }
            gn_scene::MeshSource::Sphere => {
                let (vertices, indices) = gn_rhi::sphere_mesh(0.5, 24, 16)?;
                (
                    vertices.iter().map(|vertex| vertex.position).collect(),
                    indices,
                )
            }
            gn_scene::MeshSource::Capsule => {
                let (vertices, indices) = gn_rhi::capsule_mesh(
                    gn_scene::Collider::CAPSULE_RADIUS,
                    gn_scene::Collider::CAPSULE_HALF_HEIGHT,
                    24,
                    8,
                )?;
                (
                    vertices.iter().map(|vertex| vertex.position).collect(),
                    indices,
                )
            }
            gn_scene::MeshSource::Model(relative) => {
                let path = match &self.project {
                    Some(project) => project.absolute(std::path::Path::new(relative)),
                    None => std::path::PathBuf::from(relative),
                };
                let model = gn_assets::load_gltf_cached(&path, &mut self.image_cache).ok()?;
                let (positions, _, _, indices) = merge_primitives(&model);
                (positions, indices)
            }
        };
        let indices = indices
            .chunks_exact(3)
            .map(|triangle| [triangle[0], triangle[1], triangle[2]])
            .collect();
        Some(gn_physics::CollisionMesh { vertices, indices })
    }

    /// Aristas locales del contorno de la malla de colisión de `source`,
    /// con caché por fuente: el contorno de la forma Malla se resuelve
    /// una vez y luego solo se transforma.
    fn collision_edges_for(
        &mut self,
        source: &gn_scene::MeshSource,
    ) -> Vec<(gn_math::Vec3, gn_math::Vec3)> {
        let Some(key) = mesh_cache_key(source) else {
            return Vec::new();
        };
        if let Some(edges) = self.collision_edges_cache.get(&key) {
            return edges.clone();
        }
        let Some(mesh) = self.collision_mesh_for(source) else {
            return Vec::new();
        };
        let edges = collision_mesh_edges(&mesh);
        self.collision_edges_cache.insert(key, edges.clone());
        edges
    }

    /// Captura la entrada del Modo Play para los scripts: solo con la
    /// pestaña Cámara activa (la vista de juego), la ventana enfocada y sin
    /// pausa. En cualquier otra pestaña se entrega entrada vacía, para que
    /// inspeccionar con la cámara libre (WASD, Espacio) no mueva al jugador.
    fn apply_play_input(&mut self, ctx: &egui::Context) {
        let camera_tab = self.central_tab == CentralTab::Camera;
        let Some(play) = &mut self.play else {
            return;
        };
        let focused = ctx.input(|input| input.viewport().focused.unwrap_or(input.focused));
        if crate::scripting::play_captures_input(camera_tab, focused, play.paused) {
            play.set_input(crate::scripting::input_snapshot(ctx));
        } else {
            play.set_input(gn_script::InputSnapshot::default());
        }
    }

    /// Arranca el Modo Play sobre una copia efímera de la escena: el mundo
    /// del editor y el archivo no se tocan. Sin cámara activa con
    /// Transform no arranca y deja el aviso. Devuelve si está en marcha.
    fn start_play(&mut self) -> bool {
        if self.play.is_some() {
            return true;
        }
        if self.world.active_camera().is_none() {
            self.play_notice = Some(self.i18n.t(TextKey::NoActiveCameraForPlay).to_string());
            return false;
        }
        let scene = self.world.to_scene(None);
        let mut world = match gn_scene::World::from_scene(&scene) {
            Ok(world) => world,
            Err(err) => {
                self.play_notice = Some(err.to_string());
                return false;
            }
        };
        if let Err(err) = self.resolve_scene_world(&mut world) {
            self.play_notice = Some(err);
            return false;
        }
        // Una luz direccional no es un cuerpo físico: el Play nunca la
        // simula. Si en el editor se le añadió Collider o Physics, se
        // descartan en la copia efímera: solo un script adjunto puede
        // moverla, con sus comandos de Transform (D119).
        for entity in world.entities() {
            if world.directional_light_of(entity).is_some() {
                world.remove::<gn_scene::Collider>(entity);
                world.remove::<gn_scene::Physics>(entity);
            }
        }
        // Mallas de colisión en CPU de los colliders de forma Malla (los
        // modelos se cargan con la caché del editor; las primitivas, de
        // sus generadores).
        let collision_meshes = self.collision_meshes(&world);
        info!("play: modo iniciado ({} entidades)", world.entities().len());
        let previous_tab = self.central_tab.clone();
        // La simulación se ve en la pestaña Cámara (se restaura al parar).
        self.central_tab = CentralTab::Camera;
        self.viewport_dirty = true;
        let mut play = PlayMode::new(world);
        // Los scripts piden audio con rutas relativas al proyecto abierto.
        play.asset_root = self
            .project
            .as_ref()
            .map(|project| project.root().to_path_buf())
            .unwrap_or_default();
        play.collision_meshes = collision_meshes;
        let physics =
            gn_physics::PhysicsSimulation::from_world(&play.world, &play.collision_meshes);
        play.physics = Some(physics);
        let (scripts, script_errors) = self.build_scripts_for(&play.world);
        play.scripts = scripts;
        if let Some(first) = script_errors.first() {
            play.last_script_error = Some(first.clone());
        }
        play.previous_tab = previous_tab;
        play.start_scripts();
        self.play = Some(play);
        self.play_notice = None;
        true
    }

    /// Construye las máquinas de Lua del Play: una instancia por componente
    /// Script de la escena efímera, con su código leído del disco y sus
    /// variables personalizadas. Devuelve también los errores de lectura
    /// (un archivo que ya no existe) para la barra de estado.
    fn build_scripts_for(
        &self,
        world: &gn_scene::World,
    ) -> (gn_script::ScriptManager, Vec<String>) {
        let mut manager = gn_script::ScriptManager::new();
        let mut errors = Vec::new();
        let mut count = 0usize;
        for entity in world.entities() {
            for entry in world.scripts_of(entity) {
                if entry.path.trim().is_empty() {
                    continue;
                }
                let absolute = match &self.project {
                    Some(project) => project.absolute(std::path::Path::new(&entry.path)),
                    None => std::path::PathBuf::from(&entry.path),
                };
                let source = match std::fs::read_to_string(&absolute) {
                    Ok(source) => source,
                    Err(err) => {
                        let message = format!("{}: {err}", entry.path);
                        error!("script: no se pudo leer {}", absolute.display());
                        errors.push(message);
                        continue;
                    }
                };
                let vars = entry
                    .vars
                    .iter()
                    .map(|(name, value)| {
                        let value = match value {
                            gn_scene::ScriptVarValue::Number(number) => {
                                gn_script::ScriptValue::Number(*number)
                            }
                            gn_scene::ScriptVarValue::Boolean(boolean) => {
                                gn_script::ScriptValue::Boolean(*boolean)
                            }
                            gn_scene::ScriptVarValue::String(text) => {
                                gn_script::ScriptValue::String(text.clone())
                            }
                        };
                        (name.clone(), value)
                    })
                    .collect();
                manager.add(gn_script::ScriptSpec {
                    entity: u64::from(entity.index()),
                    path: entry.path.clone(),
                    source,
                    vars,
                });
                count += 1;
            }
        }
        if count > 0 {
            info!("play: {} instancias de script", count);
        }
        (manager, errors)
    }

    /// Suelta un `.lua` sobre una entidad de la Jerarquía: añade un
    /// componente Script (deshacible) con esa ruta.
    fn drop_script_into_entity(&mut self, path: &std::path::Path, entity: gn_scene::Entity) {
        if self.world.is_folder(entity) {
            debug!("scripts: una carpeta no admite componentes");
            return;
        }
        let relative_path = crate::scripting::script_path_display(
            path,
            self.project.as_ref().map(|project| project.root()),
        );
        let mut scripts = self.world.scripts_of(entity);
        if scripts.iter().any(|entry| entry.path == relative_path) {
            info!("scripts: {} ya está en la entidad", relative_path);
            return;
        }
        scripts.push(gn_scene::ScriptEntry {
            path: relative_path.clone(),
            vars: Default::default(),
        });
        let before = crate::history::EntityComponents::of(&self.world, entity);
        let mut after = before.clone();
        after.scripts = scripts;
        self.script_vars_cache.remove(&relative_path);
        if self.commit_components_change(entity, before, after) {
            info!("scripts: {} añadido a la entidad", relative_path);
        }
    }

    /// Detiene el Modo Play: el mundo efímero se destruye y el editor queda
    /// exactamente como estaba (el mundo original nunca se tocó).
    fn stop_play(&mut self) {
        if let Some(mut play) = self.play.take() {
            // Parar suelta todos los canales de audio del Play en el acto.
            play.audio.stop_all();
            self.central_tab = play.previous_tab.clone();
            // La textura es compartida con la vista de juego: hay que
            // repintarla desde la cámara del editor ya mismo (si no, se
            // queda la última imagen de la cámara de juego hasta mover).
            self.viewport_dirty = true;
            info!("play: modo detenido");
        }
    }

    /// Alterna el Modo Play desde el botón o F5: al arrancar, la ventana
    /// lleva el nombre del proyecto o de la escena; al parar, el título
    /// normal del editor.
    fn toggle_play(&mut self, ctx: &egui::Context) {
        if self.play.is_some() {
            self.stop_play();
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(
                self.i18n.t(TextKey::AppTitle).to_string(),
            ));
            // El editor recupera el foco al parar el juego.
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        } else if self.start_play() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(self.play_window_title()));
        }
    }

    /// Título de ventana mientras se juega: el nombre del proyecto abierto o,
    /// sin proyecto, el de la escena.
    fn play_window_title(&self) -> String {
        if let Some(project) = &self.project {
            return project.name().to_string();
        }
        self.scene_path
            .as_ref()
            .and_then(|path| path.file_stem())
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.i18n.t(TextKey::AppTitle).to_string())
    }

    /// Abrir proyecto del menú: elige la carpeta con el diálogo nativo y
    /// la abre (con el aviso de cambios sin guardar si hace falta).
    fn open_project(&mut self) {
        let directory = self.scene_dialog_dir();
        let Some(dir) = rfd::FileDialog::new()
            .set_directory(directory)
            .pick_folder()
        else {
            return;
        };
        self.request_switch(PendingFileAction::OpenProject(dir));
    }

    /// Nuevo proyecto del menú: elige la carpeta donde crearlo.
    fn new_project(&mut self) {
        let directory = self.scene_dialog_dir();
        let Some(dir) = rfd::FileDialog::new()
            .set_directory(directory)
            .pick_folder()
        else {
            return;
        };
        self.request_switch(PendingFileAction::NewProject(dir));
    }

    /// JSON del mundo actual (sin cámara): la unidad de comparación del
    /// aviso de cambios sin guardar.
    fn world_json(&self) -> Option<String> {
        self.world.to_scene(None).to_json().ok()
    }

    /// ¿Hay ediciones del mundo sin guardar? Solo cuenta el mundo, no la
    /// cámara (se guarda con la escena, pero moverla no es una edición);
    /// además, los archivos Lua del editor de código con cambios sin
    /// guardar, que se perderían al cambiar de proyecto. Sin instantánea no
    /// se puede afirmar que haya cambios: no se avisa.
    fn has_unsaved_changes(&self) -> bool {
        if self.lua_tabs.iter().any(|tab| tab.is_modified()) {
            return true;
        }
        match (&self.saved_world_json, self.world_json()) {
            (Some(saved), Some(current)) => *saved != current,
            _ => false,
        }
    }

    /// Guarda todos los archivos Lua con cambios del editor de código.
    /// Devuelve si todos se guardaron (alguno puede fallar por permisos).
    fn save_all_lua_tabs(&mut self, now: f64) -> bool {
        let mut all_saved = true;
        for index in 0..self.lua_tabs.len() {
            if self.lua_tabs[index].is_modified() && !self.save_lua_tab(index, now) {
                all_saved = false;
            }
        }
        all_saved
    }

    /// Pide una acción que sustituye la escena: con cambios sin guardar
    /// queda pendiente del aviso; si no, se aplica ya.
    fn request_switch(&mut self, action: PendingFileAction) {
        if self.has_unsaved_changes() {
            self.pending_switch = Some(action);
        } else {
            self.apply_switch(action);
        }
    }

    /// Aplica una acción que sustituye la escena (ya confirmada).
    fn apply_switch(&mut self, action: PendingFileAction) {
        match action {
            PendingFileAction::OpenScene(path) => {
                if let Err(err) = self.load_scene_from(&path) {
                    error!("escena: no se pudo abrir {}: {err}", path.display());
                }
            }
            PendingFileAction::OpenProject(dir) => match self.open_project_from(&dir) {
                Ok(()) => self.load_main_scene(),
                Err(err) => error!("proyecto: no se pudo abrir {}: {err}", dir.display()),
            },
            PendingFileAction::NewProject(dir) => self.create_project_in(&dir),
        }
    }

    /// Crea un proyecto en `dir` (nombre = nombre de la carpeta), lo abre
    /// y crea/abre su escena principal, que nace con la escena por
    /// defecto del editor (no vacía).
    fn create_project_in(&mut self, dir: &std::path::Path) {
        let name = dir
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("Proyecto")
            .to_string();
        match crate::project::Project::create(dir, name) {
            Ok(project) => {
                info!("proyecto: creado «{}» en {}", project.name(), dir.display());
                // Proyecto nuevo: arranca con el valor por defecto del manifiesto.
                self.show_colliders = project.manifest().show_colliders;
                self.project = Some(project);
                self.explorer = crate::explorer::ExplorerState::new();
                self.reset_lua_tabs();
                self.rescan_explorer();
                let scenes = std::path::Path::new("scenes");
                if let Some(scene) = self.create_default_scene_named(scenes, "principal") {
                    if let Err(err) = self.load_scene_from(&scene) {
                        error!("proyecto: no se pudo abrir la escena principal: {err}");
                    }
                }
            }
            Err(err) => error!("proyecto: no se pudo crear en {}: {err}", dir.display()),
        }
    }

    /// Mundo de la escena por defecto del editor (las cinco entidades de
    /// `build_demo_scene`) con los handles reales del renderer abierto.
    /// Es el mismo mundo que arranca sin proyecto, para que una escena
    /// nueva y el arranque en blanco no puedan divergir.
    fn default_scene_world(&self) -> Option<gn_scene::World> {
        let renderer = self.renderer.as_ref()?;
        let (world, _) = crate::scene::build_demo_scene(
            self.i18n,
            self.plane_mesh_handle.clone(),
            renderer.cube_mesh(),
            renderer.default_material(),
        );
        Some(world)
    }

    /// Crea en `dir_relative` del proyecto una escena con la escena por
    /// defecto (las cinco entidades iniciales) y devuelve su ruta
    /// absoluta (no cambia la escena abierta).
    fn create_default_scene_named(
        &mut self,
        dir_relative: &std::path::Path,
        base: &str,
    ) -> Option<std::path::PathBuf> {
        let project = self.project.as_ref()?;
        let dir = project.absolute(dir_relative);
        let path = crate::project::unique_scene_path(&dir, base);
        let Some(world) = self.default_scene_world() else {
            error!("proyecto: no hay renderer para montar la escena por defecto");
            return None;
        };
        let json = match world.to_scene(None).to_json() {
            Ok(json) => json,
            Err(err) => {
                error!("proyecto: no se pudo serializar la escena por defecto: {err}");
                return None;
            }
        };
        match crate::scene_io::write_scene(&path, &json) {
            Ok(()) => {
                info!("explorador: creada {}", path.display());
                self.explorer.expand(dir_relative);
                self.rescan_explorer();
                Some(path)
            }
            Err(err) => {
                error!("explorador: no se pudo crear la escena: {err}");
                None
            }
        }
    }

    /// Carga la escena principal del proyecto abierto: `scenes/principal.zen`
    /// si existe; si no, la primera `.zen` del árbol; si no hay ninguna,
    /// no cambia nada.
    fn load_main_scene(&mut self) {
        let Some(project) = &self.project else {
            return;
        };
        let principal = project.absolute(std::path::Path::new("scenes/principal.zen"));
        let path = if principal.is_file() {
            Some(principal)
        } else {
            self.explorer_tree
                .as_ref()
                .and_then(first_scene)
                .map(|relative| project.absolute(&relative))
        };
        if let Some(path) = path {
            if let Err(err) = self.load_scene_from(&path) {
                error!(
                    "proyecto: no se pudo abrir la escena principal {}: {err}",
                    path.display()
                );
            }
        }
    }

    /// Abre el proyecto de `dir` y escanea su árbol para el Explorador.
    /// No toca la escena abierta.
    fn open_project_from(&mut self, dir: &std::path::Path) -> Result<(), String> {
        let project = crate::project::Project::open(dir).map_err(|error| error.to_string())?;
        self.explorer_tree = Some(project.scan());
        self.explorer = crate::explorer::ExplorerState::new();
        // Las pestañas de código del proyecto anterior ya no valen: sus
        // rutas relativas apuntarían a otro sitio.
        self.reset_lua_tabs();
        // La elección de mostrar colisiones vive con el proyecto.
        self.show_colliders = project.manifest().show_colliders;
        info!(
            "proyecto: abierto «{}» en {}",
            project.name(),
            dir.display()
        );
        self.project = Some(project);
        Ok(())
    }

    /// Vuelve a escanear la carpeta del proyecto (tras crear, renombrar
    /// o borrar) y limpia del estado las rutas que ya no existen.
    fn rescan_explorer(&mut self) {
        let Some(tree) = self.project.as_ref().map(|project| project.scan()) else {
            return;
        };
        self.explorer.prune(&tree);
        self.explorer_tree = Some(tree);
    }

    /// Refresco automático del Explorador (D120): cada
    /// [`EXPLORER_POLL_INTERVAL`] con la ventana enfocada se re-escanea el
    /// proyecto y solo se aplica si el árbol cambió. Así un archivo copiado
    /// o creado desde fuera del editor aparece casi al instante.
    fn poll_explorer(&mut self, ctx: &egui::Context) {
        if self.project.is_none() {
            return;
        }
        let focused = ctx.input(|input| input.viewport().focused.unwrap_or(input.focused));
        if !focused {
            return;
        }
        let elapsed = self.last_explorer_poll.elapsed();
        if elapsed < EXPLORER_POLL_INTERVAL {
            ctx.request_repaint_after(EXPLORER_POLL_INTERVAL - elapsed);
            return;
        }
        self.last_explorer_poll = std::time::Instant::now();
        let Some(project) = &self.project else {
            return;
        };
        let tree = project.scan();
        if self.explorer_tree.as_ref() != Some(&tree) {
            self.explorer.prune(&tree);
            self.explorer_tree = Some(tree);
            info!("explorador: árbol actualizado desde el disco");
        }
        // El siguiente chequeo necesita otro repintado aunque no haya eventos.
        ctx.request_repaint_after(EXPLORER_POLL_INTERVAL);
    }

    /// Crea una escena vacía con nombre libre en `dir_relative` del
    /// proyecto y devuelve su ruta absoluta (no cambia la escena abierta).
    fn create_scene_named(
        &mut self,
        dir_relative: &std::path::Path,
        base: &str,
    ) -> Option<std::path::PathBuf> {
        let project = self.project.as_ref()?;
        let dir = project.absolute(dir_relative);
        let path = crate::project::unique_scene_path(&dir, base);
        match crate::project::create_empty_scene(&path) {
            Ok(()) => {
                info!("explorador: creada {}", path.display());
                self.explorer.expand(dir_relative);
                self.rescan_explorer();
                Some(path)
            }
            Err(err) => {
                error!("explorador: no se pudo crear la escena: {err}");
                None
            }
        }
    }

    /// Crea una escena vacía en la carpeta `dir_relative` del proyecto
    /// (raíz si está vacía) y empieza a renombrarla en línea.
    fn create_scene_in(&mut self, dir_relative: &std::path::Path) {
        let base = self.i18n.t(TextKey::NewScene);
        let Some(path) = self.create_scene_named(dir_relative, base) else {
            return;
        };
        let relative = self
            .project
            .as_ref()
            .map(|project| project.relative(&path))
            .unwrap_or_default();
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.explorer.start_rename(&relative, name);
    }

    /// Abre en el editor la escena `relative` del proyecto (con el aviso
    /// de cambios sin guardar si hace falta).
    fn open_scene_from_explorer(&mut self, relative: &std::path::Path) {
        let Some(project) = &self.project else {
            return;
        };
        let path = project.absolute(relative);
        self.request_switch(PendingFileAction::OpenScene(path));
    }

    /// Importa archivos o carpetas soltados desde el sistema operativo en
    /// la carpeta `target` del proyecto, sin pisar (sufijo numérico), y
    /// deja el resultado a la vista: navega a la carpeta y selecciona lo
    /// importado.
    fn import_external_files(&mut self, sources: &[std::path::PathBuf], target: &std::path::Path) {
        let Some(project) = &self.project else {
            warn!("importar: no hay proyecto abierto; se ignoran los archivos soltados");
            return;
        };
        let target_dir = project.absolute(target);
        let mut imported = Vec::new();
        for source in sources {
            match crate::project::import_path(source, &target_dir) {
                Ok(mut destinations) => imported.append(&mut destinations),
                Err(err) => error!("importar: {}: {err}", source.display()),
            }
        }
        if imported.is_empty() {
            return;
        }
        info!(
            "importar: {} entrada(s) en {}",
            imported.len(),
            target_dir.display()
        );
        self.explorer.expand(target);
        self.rescan_explorer();
        self.explorer.set_current_dir(target.to_path_buf());
        // La selección es única: se deja seleccionada la primera entrada
        // importada (las demás quedan visibles en la carpeta).
        if let Some(first) = imported.first() {
            let relative = self
                .project
                .as_ref()
                .map(|project| project.relative(first))
                .unwrap_or_default();
            self.explorer.select(Some(relative));
        }
    }

    /// Mueve `source` dentro de la carpeta `target` del proyecto (raíz si
    /// está vacía): renombra en disco, sigue la ruta activa si el archivo
    /// movido (o una carpeta que lo contiene) era la escena abierta y
    /// rescaniza. Nunca pisa un destino existente.
    fn move_entry_to(&mut self, source: &std::path::Path, target: &std::path::Path) {
        let Some(project) = self.project.as_ref() else {
            return;
        };
        let from = project.absolute(source);
        let Some(name) = from.file_name() else {
            return;
        };
        let to = project.absolute(target).join(name);
        if to.exists() {
            error!(
                "explorador: no se mueve {}: ya existe {}",
                from.display(),
                to.display()
            );
            return;
        }
        match crate::project::rename_entry(&from, &to) {
            Ok(()) => {
                // La ruta activa sigue al archivo movido, también si se movió
                // una carpeta que lo contiene.
                let moved_scene = self.scene_path.as_ref().and_then(|scene| {
                    scene.strip_prefix(&from).ok().map(|rest| {
                        if rest.as_os_str().is_empty() {
                            to.clone()
                        } else {
                            to.join(rest)
                        }
                    })
                });
                if let Some(moved) = moved_scene {
                    self.scene_path = Some(moved);
                }
                info!("explorador: movido {} a {}", from.display(), to.display());
                self.rescan_explorer();
            }
            Err(err) => error!("explorador: {err}"),
        }
    }

    /// Termina el renombrado del Explorador: con `commit`, renombra en
    /// disco (sanea el nombre, conserva la extensión y no pisa otro
    /// archivo) y actualiza la ruta de la escena si era la abierta.
    fn finish_explorer_rename(&mut self, commit: bool) {
        let Some(renaming) = self.explorer.take_rename() else {
            return;
        };
        if !commit {
            return;
        }
        let Some(project) = &self.project else {
            return;
        };
        let from = project.absolute(&renaming.path);
        let to = match crate::project::renamed_entry_path(&from, &renaming.buffer) {
            Ok(to) => to,
            Err(err) => {
                error!("explorador: no se renombra: {err}");
                return;
            }
        };
        if to == from {
            return;
        }
        match crate::project::rename_entry(&from, &to) {
            Ok(()) => {
                if self.scene_path.as_deref() == Some(from.as_path()) {
                    self.scene_path = Some(to.clone());
                }
                info!(
                    "explorador: renombrado {} a {}",
                    from.display(),
                    to.display()
                );
                self.rescan_explorer();
            }
            Err(err) => error!("explorador: {err}"),
        }
    }

    /// Panel Explorador: pinta el árbol del proyecto abierto con plegado,
    /// selección, renombrado en línea y menú contextual (crear escena,
    /// renombrar y eliminar). Sin proyecto muestra el marcador de siempre.
    /// Panel Explorador: barra superior (buscador, miga de pan, vista y
    /// zoom), árbol de carpetas a la izquierda y contenido (cuadrícula o
    /// lista) a la derecha. Sin proyecto muestra el marcador de siempre.
    fn explorer_panel(&mut self, ui: &mut egui::Ui) {
        // En Modo Play la edición está congelada: el panel se ve pero no
        // responde.
        if self.play.is_some() {
            ui.disable();
        }
        panel_title(ui, self.i18n.t(TextKey::Explorer), PanelIcon::Explorer);
        let Some(root_name) = self.explorer_tree.as_ref().map(|tree| tree.name.clone()) else {
            ui.label(
                egui::RichText::new(self.i18n.t(TextKey::ExplorerPlaceholder))
                    .color(crate::theme::TEXT_MUTED),
            );
            return;
        };
        let i18n = self.i18n;
        let pointer_pos = ui.ctx().input(|input| input.pointer.interact_pos());

        // Archivos arrastrados desde el sistema operativo: al soltarlos se
        // copian en la carpeta bajo el cursor (árbol o tarjeta) o en la
        // carpeta abierta; el resaltado se pinta al final del panel. La
        // disposición usada es la de la pasada anterior (aún no se limpió).
        let panel_rect = ui.max_rect();
        let external_hover = ui.ctx().input(|input| !input.raw.hovered_files.is_empty());
        let dropped_paths: Vec<std::path::PathBuf> = ui.ctx().input(|input| {
            input
                .raw
                .dropped_files
                .iter()
                .map(|file| file.path().to_path_buf())
                .collect()
        });
        if !dropped_paths.is_empty() && self.play.is_none() {
            let target = pointer_pos
                .and_then(|pos| {
                    self.explorer_layout
                        .iter()
                        .rev()
                        .find(|(_, rect)| rect.contains(pos))
                        .map(|(path, _)| path.clone())
                })
                .filter(|path| {
                    self.explorer_tree
                        .as_ref()
                        .and_then(|tree| tree.find(path))
                        .is_some_and(|entry| entry.is_folder())
                })
                .unwrap_or_else(|| self.explorer.current_dir().to_path_buf());
            self.import_external_files(&dropped_paths, &target);
        }

        // Barra superior: buscador, miga de pan, vista y zoom.
        ui.horizontal(|ui| {
            let mut search = self.explorer.search().to_string();
            let field = ui.add(
                egui::TextEdit::singleline(&mut search)
                    .hint_text(i18n.t(TextKey::Search))
                    .desired_width(130.0),
            );
            if field.changed() {
                self.explorer.set_search(search);
            }
            ui.separator();
            let segments = crate::explorer::breadcrumb(self.explorer.current_dir());
            for (index, segment) in segments.iter().enumerate() {
                if index > 0 {
                    ui.label(egui::RichText::new("/").color(crate::theme::TEXT_MUTED));
                }
                let label = if index == 0 {
                    root_name.clone()
                } else {
                    segment
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default()
                };
                if ui
                    .link(egui::RichText::new(label).color(crate::theme::TEXT_NORMAL))
                    .clicked()
                {
                    self.explorer.set_current_dir(segment.clone());
                    self.explorer.select(None);
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut zoom = self.explorer.zoom();
                if ui
                    .add(egui::Slider::new(&mut zoom, 0.0..=1.0).show_value(false))
                    .on_hover_text(i18n.t(TextKey::IconSize))
                    .changed()
                {
                    self.explorer.set_zoom(zoom);
                }
                let view = self.explorer.view();
                let tooltip = match view {
                    crate::explorer::ExplorerView::Grid => i18n.t(TextKey::ViewList),
                    crate::explorer::ExplorerView::List => i18n.t(TextKey::ViewGrid),
                };
                if explorer_view_button(ui, view)
                    .on_hover_text(tooltip)
                    .clicked()
                {
                    self.explorer.toggle_view();
                }
            });
        });
        ui.separator();

        let (tree_rows, entries) = match &self.explorer_tree {
            Some(tree) => (
                crate::explorer::folder_rows(tree, &self.explorer),
                crate::explorer::folder_entries(
                    tree,
                    self.explorer.current_dir(),
                    self.explorer.search(),
                ),
            ),
            None => return,
        };
        let mut actions = ExplorerActions::default();
        self.explorer_layout.clear();

        let available = ui.available_size();
        let tree_width = (available.x * 0.3).clamp(120.0, 240.0);
        ui.horizontal_top(|ui| {
            // Árbol de carpetas: navega la carpeta actual.
            ui.allocate_ui_with_layout(
                egui::vec2(tree_width, available.y),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    // Zona interna del panel: un tono propio bajo el árbol.
                    ui.painter().rect_filled(
                        ui.max_rect(),
                        egui::CornerRadius::same(3),
                        crate::theme::INNER_BG,
                    );
                    egui::ScrollArea::vertical()
                        .id_salt("explorer_tree_scroll")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            for row in &tree_rows {
                                let (rect, response) = ui.allocate_exact_size(
                                    egui::vec2(ui.available_width().max(1.0), HIERARCHY_ROW_HEIGHT),
                                    egui::Sense::click_and_drag(),
                                );
                                let is_selected =
                                    self.explorer.selected() == Some(row.path.as_path());
                                let is_current = self.explorer.current_dir() == row.path;
                                let folded = self.explorer.is_folded(&row.path);
                                let (arrow_rect, _) = paint_explorer_row(
                                    ui,
                                    ui.painter(),
                                    rect,
                                    row,
                                    is_selected,
                                    is_current,
                                    response.hovered(),
                                    folded,
                                    false,
                                );
                                if let Some(moved) =
                                    explorer_dnd(ui, &response, rect, &row.path, true)
                                {
                                    actions.move_to = Some(moved);
                                }
                                if response.clicked() {
                                    response.surrender_focus();
                                    let on_arrow = arrow_rect.is_some_and(|arrow| {
                                        pointer_pos.is_some_and(|pos| arrow.contains(pos))
                                    });
                                    if on_arrow {
                                        self.explorer.toggle(&row.path);
                                    } else {
                                        // Navegar no selecciona: el azul es
                                        // para lo que eliges, no para la
                                        // carpeta abierta (esa va en acento).
                                        self.explorer.expand(&row.path);
                                        self.explorer.set_current_dir(row.path.clone());
                                        self.explorer.select(None);
                                    }
                                    ui.ctx().request_repaint();
                                }
                                // También es zona de destino al importar del SO.
                                self.explorer_layout.push((row.path.clone(), rect));
                            }
                        });
                },
            );
            ui.separator();
            // Contenido: cuadrícula de tarjetas o lista de filas.
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), available.y),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("explorer_scroll")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let grid = self.explorer.view() == crate::explorer::ExplorerView::Grid;
                            let icon_size = 24.0 + self.explorer.zoom() * 40.0;
                            let columns = if grid {
                                let cell = icon_size + 24.0;
                                (((ui.available_width() + 6.0) / (cell + 6.0)).floor() as usize)
                                    .max(1)
                            } else {
                                1
                            };
                            for chunk in entries.chunks(columns) {
                                if grid {
                                    ui.horizontal(|ui| {
                                        for row in chunk {
                                            self.explorer_entry(
                                                ui,
                                                row,
                                                true,
                                                icon_size,
                                                &mut actions,
                                            );
                                        }
                                    });
                                } else {
                                    for row in chunk {
                                        self.explorer_entry(
                                            ui,
                                            row,
                                            false,
                                            icon_size,
                                            &mut actions,
                                        );
                                    }
                                }
                            }
                            // Espacio vacío: destino de arrastre a la raíz y
                            // menú para crear una escena en la carpeta actual.
                            let filler_height = ui.available_height().max(48.0);
                            let (filler_rect, filler_response) = ui.allocate_exact_size(
                                egui::vec2(ui.available_width().max(1.0), filler_height),
                                egui::Sense::click(),
                            );
                            if let Some(moved) = explorer_dnd(
                                ui,
                                &filler_response,
                                filler_rect,
                                std::path::Path::new(""),
                                true,
                            ) {
                                actions.move_to = Some(moved);
                            }
                            // Click en el vacío: se limpia la selección (el
                            // azul del Explorador va de elegir, no de estar).
                            if filler_response.clicked() {
                                self.explorer.select(None);
                            }
                            filler_response.context_menu(|ui| {
                                if ui.button(i18n.t(TextKey::NewScene)).clicked() {
                                    actions.new = Some(self.explorer.current_dir().to_path_buf());
                                    ui.close();
                                }
                            });
                        });
                },
            );
        });

        // Contador discreto de lo que muestra la carpeta actual, flotando
        // abajo a la derecha del panel: a la derecha de la columna del
        // árbol, así que no pisa sus filas al expandir carpetas.
        let count = entries.len();
        let noun = if count == 1 {
            i18n.t(TextKey::ElementOne)
        } else {
            i18n.t(TextKey::ElementMany)
        };
        ui.painter().text(
            egui::pos2(panel_rect.right() - 8.0, panel_rect.bottom() - 3.0),
            egui::Align2::RIGHT_BOTTOM,
            format!("{count} {noun}"),
            egui::FontId::proportional(11.0),
            crate::theme::TEXT_MUTED,
        );

        // Zona válida para soltar archivos externos: borde y aviso.
        if external_hover && pointer_pos.is_some_and(|pos| panel_rect.contains(pos)) {
            ui.painter().rect_stroke(
                panel_rect.shrink(1.0),
                egui::CornerRadius::same(4),
                egui::Stroke::new(2.0, crate::theme::ACCENT),
                egui::StrokeKind::Inside,
            );
            ui.painter().text(
                egui::pos2(panel_rect.center().x, panel_rect.top() + 8.0),
                egui::Align2::CENTER_TOP,
                i18n.t(TextKey::DropToImport),
                egui::FontId::proportional(14.0),
                crate::theme::ACCENT_TEXT,
            );
        }

        // Acciones fuera de la pasada de UI (mutan disco o mundo).
        if let Some(commit) = actions.finish_rename {
            self.finish_explorer_rename(commit);
        }
        if let Some(dir) = actions.enter_dir {
            self.explorer.set_current_dir(dir);
            self.explorer.select(None);
        }
        if let Some(path) = actions.open {
            self.open_scene_from_explorer(&path);
        }
        if let Some(path) = actions.open_script {
            let display = path.to_string_lossy().replace('\\', "/");
            self.open_lua_tab(&display);
        }
        if let Some(dir) = actions.new {
            self.create_scene_in(&dir);
        }
        if let Some(path) = actions.rename {
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            self.explorer.start_rename(&path, name);
        }
        if let Some(path) = actions.delete {
            self.pending_delete = Some(path);
        }
        if let Some((source, target)) = actions.move_to {
            self.move_entry_to(&source, &target);
        }

        // Modal de confirmación de borrado (una carpeta borra su contenido).
        if let Some(relative) = self.pending_delete.clone() {
            let shown = self
                .project
                .as_ref()
                .map(|project| project.relative(&project.absolute(&relative)))
                .unwrap_or_else(|| relative.clone());
            let mut confirmed = false;
            let mut cancelled = false;
            egui::Window::new(self.i18n.t(TextKey::Delete))
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .show(ui.ctx(), |ui| {
                    ui.label(shown.display().to_string());
                    ui.horizontal(|ui| {
                        if ui.button(self.i18n.t(TextKey::Delete)).clicked() {
                            confirmed = true;
                        }
                        if ui.button(self.i18n.t(TextKey::Cancel)).clicked() {
                            cancelled = true;
                        }
                    });
                });
            if confirmed {
                self.pending_delete = None;
                let Some(project) = &self.project else {
                    return;
                };
                let absolute = project.absolute(&relative);
                match crate::project::delete_entry(&absolute) {
                    Ok(()) => {
                        if self
                            .scene_path
                            .as_ref()
                            .is_some_and(|scene| scene.starts_with(&absolute))
                        {
                            warn!(
                                "explorador: se eliminó la escena abierta {}",
                                absolute.display()
                            );
                            self.scene_path = None;
                        }
                        info!("explorador: eliminado {}", absolute.display());
                        // Las pestañas de código del archivo borrado (o de
                        // su carpeta) se cierran con él.
                        let deleted: Vec<String> = self
                            .lua_tabs
                            .iter()
                            .filter(|tab| std::path::Path::new(&tab.path).starts_with(&relative))
                            .map(|tab| tab.path.clone())
                            .collect();
                        for path in deleted {
                            self.close_lua_tab(&path);
                        }
                        self.rescan_explorer();
                    }
                    Err(err) => error!("explorador: {err}"),
                }
            } else if cancelled {
                self.pending_delete = None;
            }
        }
    }

    /// Escena abierta relativa al proyecto, para resaltarla en el Explorador.
    fn current_scene_relative(&self) -> Option<std::path::PathBuf> {
        let project = self.project.as_ref()?;
        let scene = self.scene_path.as_ref()?;
        Some(project.relative(scene))
    }

    /// Pinta y gestiona una entrada del contenido del Explorador (tarjeta
    /// en cuadrícula o fila en lista): renombrado en línea, arrastrar y
    /// soltar, menú contextual, click y doble click. Lo que toca disco o
    /// mundo se deja en `actions` y se aplica tras la pasada de UI.
    fn explorer_entry(
        &mut self,
        ui: &mut egui::Ui,
        row: &crate::explorer::ExplorerRow,
        card: bool,
        icon_size: f32,
        actions: &mut ExplorerActions,
    ) {
        let size = if card {
            egui::vec2(icon_size + 24.0, icon_size + 28.0)
        } else {
            egui::vec2(ui.available_width().max(1.0), HIERARCHY_ROW_HEIGHT)
        };
        let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
        let is_selected = self.explorer.selected() == Some(row.path.as_path());
        let is_current = self.current_scene_relative().as_deref() == Some(row.path.as_path());
        let renaming_here = self
            .explorer
            .renaming()
            .is_some_and(|renaming| renaming.path == row.path);
        let is_folder = row.kind == ProjectFileKind::Folder;
        let text_rect = if card {
            let (_, text_rect) = paint_explorer_card(
                ui,
                rect,
                row,
                icon_size,
                is_selected,
                is_current,
                response.hovered(),
                renaming_here,
            );
            text_rect
        } else {
            let flat = crate::explorer::ExplorerRow {
                has_children: false,
                ..row.clone()
            };
            let (_, icon_rect) = paint_explorer_row(
                ui,
                ui.painter(),
                rect,
                &flat,
                is_selected,
                is_current,
                response.hovered(),
                false,
                renaming_here,
            );
            egui::Rect::from_min_max(
                egui::pos2(icon_rect.max.x + 6.0, rect.top() + 2.0),
                egui::pos2(rect.right() - 6.0, rect.bottom() - 2.0),
            )
        };
        if renaming_here && let Some(renaming) = self.explorer.renaming_mut() {
            actions.finish_rename = explorer_rename_field(ui, renaming, text_rect);
        }
        if card {
            // El nombre puede venir recortado con «…»: el completo, al pasar.
            response.clone().on_hover_text(&row.name);
        }
        if let Some(moved) = explorer_dnd(ui, &response, rect, &row.path, is_folder) {
            actions.move_to = Some(moved);
        }
        // Copia flotante que sigue al cursor por encima de toda la
        // interfaz mientras se arrastra una entrada del Explorador.
        if response.dragged()
            && let Some(pointer) = ui.ctx().pointer_interact_pos()
        {
            let ghost_rect = egui::Rect::from_min_size(
                pointer + egui::vec2(14.0, 10.0),
                egui::vec2(170.0, HIERARCHY_ROW_HEIGHT),
            );
            let layer = egui::LayerId::new(
                egui::Order::Tooltip,
                ui.scope_id().with(("explorer_ghost", row.path.clone())),
            );
            let ghost = ui.ctx().layer_painter(layer);
            ghost.rect_filled(
                ghost_rect,
                egui::CornerRadius::same(3),
                crate::theme::HOVER_BG,
            );
            ghost.rect_stroke(
                ghost_rect,
                egui::CornerRadius::same(3),
                egui::Stroke::new(1.0, crate::theme::ACCENT),
                egui::StrokeKind::Inside,
            );
            let icon_rect = egui::Rect::from_min_size(
                egui::pos2(ghost_rect.left() + 5.0, ghost_rect.center().y - 8.0),
                egui::vec2(16.0, 16.0),
            );
            draw_explorer_icon(&ghost, icon_rect, row.kind);
            let font = egui::FontId::proportional(13.0);
            let display = fit_row_label(ui, &row.name, &font, ghost_rect.width() - 32.0);
            ghost.text(
                egui::pos2(icon_rect.right() + 6.0, ghost_rect.center().y),
                egui::Align2::LEFT_CENTER,
                display,
                font,
                crate::theme::TEXT_NORMAL,
            );
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        let path = row.path.clone();
        let i18n = self.i18n;
        response.clone().context_menu(|ui| {
            if is_folder && ui.button(i18n.t(TextKey::NewScene)).clicked() {
                actions.new = Some(path.clone());
                ui.close();
            }
            if ui.button(i18n.t(TextKey::Rename)).clicked() {
                actions.rename = Some(path.clone());
                ui.close();
            }
            if ui.button(i18n.t(TextKey::Delete)).clicked() {
                actions.delete = Some(path.clone());
                ui.close();
            }
        });
        response
            .clone()
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if response.clicked() {
            // Sin foco de teclado: con el foco aquí se bloquearían los
            // atajos del Viewport.
            response.surrender_focus();
            if is_folder {
                // Un click en una carpeta entra en ella (como el árbol).
                actions.enter_dir = Some(row.path.clone());
            } else {
                self.explorer.select(Some(row.path.clone()));
            }
        }
        if response.double_clicked() {
            if is_folder {
                actions.enter_dir = Some(row.path.clone());
            } else if row.kind == ProjectFileKind::Scene {
                actions.open = Some(row.path.clone());
            } else if row.kind == ProjectFileKind::Script && crate::project::is_lua_path(&row.path)
            {
                actions.open_script = Some(row.path.clone());
            }
        }
        self.explorer_layout.push((row.path.clone(), rect));
    }

    /// Clave estable de una entidad viva (5g, D104): la suya si ya
    /// está registrada; si es una entidad nueva que el registro aún
    /// no conoce (p. ej. creada por código fuera del flujo normal),
    /// se le asigna una clave nueva y se registra en los dos sentidos.
    fn stable_id_for(&mut self, entity: gn_scene::Entity) -> crate::history::StableEntityId {
        self.registry.id_for(entity)
    }

    /// Registra `id -> entity` en ambos sentidos, retirando antes
    /// cualquier mapeo anterior de esa entidad o de esa clave. Es el
    /// punto único de remapeo: cuando en 5h deshacer un borrado
    /// recree una entidad con un handle nuevo, esta función apuntará
    /// su misma clave estable al handle nuevo y los comandos
    /// anteriores la seguirán encontrando (D104).
    #[allow(dead_code)]
    fn register_stable_id(&mut self, entity: gn_scene::Entity, id: crate::history::StableEntityId) {
        crate::history::EntityRegistry::register(&mut self.registry, entity, id);
    }

    /// Retira una entidad del registro estable (5g, D104): lo usará
    /// el borrado de 5h al destruir. Los comandos de esa entidad
    /// quedan en el historial con su clave: si se recrea, el remapeo
    /// los vuelve a conectar; mientras tanto no resuelven a nadie.
    #[allow(dead_code)]
    fn unregister_stable_id(&mut self, entity: gn_scene::Entity) {
        crate::history::EntityRegistry::unregister(&mut self.registry, entity);
    }

    /// Registra en el historial el cambio de `Transform` de una
    /// entidad entre la foto `before` y la que hay ahora (5g): un
    /// solo comando por interacción completa (arrastre del gizmo,
    /// arrastre o tecleo en un campo, Restablecer), y ninguno si la
    /// foto final es igual a la inicial.
    fn record_transform_change(&mut self, entity: gn_scene::Entity, before: gn_scene::Transform) {
        let Some(after) = self.world.transform_of(entity) else {
            return;
        };
        let id = self.stable_id_for(entity);
        if let Some(command) = crate::history::Command::set_transform(id, before, after)
            && self.history.push(command)
        {
            info!(
                "historial: cambio registrado en {} ({} para deshacer)",
                self.world.name_of(entity).unwrap_or_default(),
                self.history.undo_len()
            );
        }
    }

    /// Cierra la interacción en curso con un campo del Inspector
    /// (5g): la foto inicial guardada al empezar y la actual forman
    /// un comando (o ninguno, si no cambió nada). Idempotente.
    fn finish_inspector_interaction(&mut self) {
        self.inspector_end_pending = false;
        if let Some((entity, before, children_before)) = self.inspector_before.take() {
            self.record_transform_change_with_children(entity, before, children_before);
        }
        self.inspector_children_global.clear();
    }

    /// Registra el cambio de la interacción del Inspector: si en Local
    /// se compensaron hijos, el comando lleva al padre y a los hijos en
    /// una sola foto (un Ctrl+Z lo devuelve todo).
    fn record_transform_change_with_children(
        &mut self,
        entity: gn_scene::Entity,
        before: gn_scene::Transform,
        children_before: Vec<(gn_scene::Entity, gn_scene::Transform, Option<gn_math::Mat4>)>,
    ) {
        // Si al final la corrección de cizalladura ya no hace falta, se
        // dobla en el local y se retira: números limpios tras el gesto.
        for (child, ..) in &children_before {
            self.normalize_parent_inverse(*child);
        }
        let changed_children: Vec<(
            gn_scene::Entity,
            gn_scene::Transform,
            gn_scene::Transform,
            Option<gn_math::Mat4>,
            Option<gn_math::Mat4>,
        )> = children_before
            .iter()
            .filter_map(|(child, child_before, inverse_before)| {
                let child_after = self.world.transform_of(*child)?;
                let inverse_after = self.world.parent_inverse_of(*child);
                (*child_before != child_after || *inverse_before != inverse_after).then_some((
                    *child,
                    *child_before,
                    child_after,
                    *inverse_before,
                    inverse_after,
                ))
            })
            .collect();
        if changed_children.is_empty() {
            self.record_transform_change(entity, before);
            return;
        }
        let Some(after) = self.world.transform_of(entity) else {
            return;
        };
        let entity_id = self.stable_id_for(entity);
        let children: Vec<_> = changed_children
            .into_iter()
            .map(
                |(child, child_before, child_after, inverse_before, inverse_after)| {
                    crate::history::ChildTransformPhoto {
                        id: self.stable_id_for(child),
                        before: child_before,
                        after: child_after,
                        before_parent_inverse: inverse_before,
                        after_parent_inverse: inverse_after,
                    }
                },
            )
            .collect();
        if let Some(command) = crate::history::Command::set_transform_keeping_children(
            entity_id, before, after, children,
        ) && self.history.push(command)
        {
            info!(
                "historial: cambio con hijos registrado en {} ({} para deshacer)",
                self.world.name_of(entity).unwrap_or_default(),
                self.history.undo_len()
            );
        }
    }

    /// Si la matriz padre-inversa de `child` ya cabe en un Transform TRS
    /// exacto, la dobla en el local y la retira (tras el gesto, el
    /// Inspector vuelve a tener números representables).
    fn normalize_parent_inverse(&mut self, child: gn_scene::Entity) {
        if self.world.parent_inverse_of(child).is_none() {
            return;
        }
        let Some(global) = self.world.global_transform_of(child) else {
            return;
        };
        let parent_global = self
            .world
            .parent_of(child)
            .and_then(|parent| self.world.global_transform_of(parent))
            .unwrap_or(gn_math::Mat4::IDENTITY);
        let desired = parent_global.inverse() * global;
        let (scale, rotation, translation) = desired.to_scale_rotation_translation();
        let after = gn_scene::Transform {
            translation,
            rotation,
            scale,
        };
        if after.matrix().abs_diff_eq(desired, 1e-4) {
            let _ = crate::inspector::set_local_transform(&mut self.world, child, after);
            let _ = self.world.set_parent_inverse(child, None);
        }
    }

    /// ¿Reaplicar `from -> to` sobre esta entidad cambia la textura
    /// del Viewport (5g)? La misma regla que al editar a mano (5e):
    /// rotación con malla o luz sí (iluminación y sombra), posición o
    /// escala solo con malla; mover una luz sigue sin re-renderizar.
    fn transform_change_affects_texture(
        &self,
        entity: gn_scene::Entity,
        from: gn_scene::Transform,
        to: gn_scene::Transform,
    ) -> bool {
        if from.rotation != to.rotation {
            self.rotation_affects_texture(entity)
        } else {
            self.draws_in_texture(entity)
        }
    }

    /// Aplica un atajo de historial (5g, D104): deshace o rehace un
    /// paso reaplicando la foto exacta, y refresca lo dibujado igual
    /// que una edición normal (textura si toca, contorno y caché de
    /// picking siempre). La selección no se toca nunca. Devuelve
    /// `true` si aplicó un paso (el llamante pide el repintado de UI
    /// para que el Inspector pinte el valor restaurado en el acto).
    fn apply_history_shortcut(&mut self, shortcut: crate::history::HistoryShortcut) -> bool {
        use crate::history::HistoryShortcut;
        let result = match shortcut {
            HistoryShortcut::Undo => self.history.undo(&mut self.world, &mut self.registry),
            HistoryShortcut::Redo => self.history.redo(&mut self.world, &mut self.registry),
        };
        match result {
            Ok(Some(applied)) => {
                let entity = match applied {
                    crate::history::Applied::Transform(applied) => {
                        let affected = self.transform_change_affects_texture(
                            applied.entity,
                            applied.from,
                            applied.to,
                        );
                        self.refresh_after_transform_edit(affected);
                        applied.entity
                    }
                    crate::history::Applied::LightProperties { entity, .. } => {
                        // Cualquier propiedad de luz cambia la imagen
                        // (iluminación y, si proyecta, su sombra).
                        self.refresh_after_transform_edit(true);
                        entity
                    }
                    crate::history::Applied::Created { entity } => {
                        self.refresh_after_transform_edit(true);
                        entity
                    }
                    crate::history::Applied::Deleted { entities } => {
                        self.refresh_after_transform_edit(true);
                        entities
                            .first()
                            .copied()
                            .expect("un borrado aplicado nunca lleva la lista vacía")
                    }
                    crate::history::Applied::Reparented { entity } => {
                        self.refresh_after_transform_edit(true);
                        entity
                    }
                    crate::history::Applied::Renamed { entity } => {
                        // El nombre no cambia la imagen de la escena.
                        self.refresh_after_transform_edit(false);
                        entity
                    }
                    crate::history::Applied::TransformKeepingChildren { entity } => {
                        self.refresh_after_transform_edit(true);
                        entity
                    }
                    crate::history::Applied::ParentInverseChanged { entity } => {
                        self.refresh_after_transform_edit(true);
                        entity
                    }
                    crate::history::Applied::ComponentsChanged { entity } => {
                        self.refresh_after_transform_edit(true);
                        entity
                    }
                    crate::history::Applied::FolderColorChanged { entity } => {
                        // El color de la carpeta solo afecta a la Jerarquía.
                        self.refresh_after_transform_edit(false);
                        entity
                    }
                };
                info!(
                    "historial: {} en {}",
                    match shortcut {
                        HistoryShortcut::Undo => "deshacer",
                        HistoryShortcut::Redo => "rehacer",
                    },
                    self.world.name_of(entity).unwrap_or_default()
                );
                true
            }
            Ok(None) => false,
            Err(err) => {
                error!(
                    "historial: no se pudo {}: {err}",
                    match shortcut {
                        HistoryShortcut::Undo => "deshacer",
                        HistoryShortcut::Redo => "rehacer",
                    }
                );
                false
            }
        }
    }

    /// Registra en el historial el cambio de propiedades de luz
    /// entre la foto `before` y la actual (4e etapa 2): un comando
    /// por interacción completa, ninguno si no cambió nada.
    fn record_light_change(
        &mut self,
        entity: gn_scene::Entity,
        before: crate::inspector::LightProperties,
    ) {
        let Some(after) = crate::inspector::light_properties_of(&self.world, entity) else {
            return;
        };
        let id = self.stable_id_for(entity);
        if let Some(command) = crate::history::Command::set_light_properties(id, before, after)
            && self.history.push(command)
        {
            info!(
                "historial: luz actualizada en {} ({} para deshacer)",
                self.world.name_of(entity).unwrap_or_default(),
                self.history.undo_len()
            );
        }
    }

    /// Cierra la interacción en curso con los campos de la luz
    /// (4e etapa 2): foto inicial contra la actual, un comando.
    fn finish_light_interaction(&mut self) {
        self.inspector_light_end_pending = false;
        if let Some((entity, before)) = self.inspector_light_before.take() {
            self.record_light_change(entity, before);
        }
    }

    /// Aplica unas propiedades de luz completas con refresco (4e
    /// etapa 2): cualquier cambio en la luz altera la imagen
    /// (iluminación y, si proyecta, su sombra vía caché del renderer).
    fn apply_light_properties_edit(
        &mut self,
        entity: gn_scene::Entity,
        properties: crate::inspector::LightProperties,
    ) -> Result<bool, crate::inspector::EditError> {
        let changed = crate::inspector::set_light_properties(&mut self.world, entity, properties)?;
        if changed {
            self.refresh_after_transform_edit(true);
        }
        Ok(changed)
    }

    fn apply_light_color_all_edit(
        &mut self,
        entity: gn_scene::Entity,
        color: [f32; 3],
    ) -> Result<bool, crate::inspector::EditError> {
        let mut properties = crate::inspector::light_properties_of(&self.world, entity)
            .ok_or(crate::inspector::EditError::StaleEntity)?;
        properties.color = color;
        self.apply_light_properties_edit(entity, properties)
    }

    fn apply_light_intensity_edit(
        &mut self,
        entity: gn_scene::Entity,
        value: f32,
    ) -> Result<bool, crate::inspector::EditError> {
        let mut properties = crate::inspector::light_properties_of(&self.world, entity)
            .ok_or(crate::inspector::EditError::StaleEntity)?;
        properties.intensity = value;
        self.apply_light_properties_edit(entity, properties)
    }

    fn apply_light_shadow_edit(
        &mut self,
        entity: gn_scene::Entity,
        casts_shadow: bool,
    ) -> Result<bool, crate::inspector::EditError> {
        let mut properties = crate::inspector::light_properties_of(&self.world, entity)
            .ok_or(crate::inspector::EditError::StaleEntity)?;
        properties.casts_shadow = casts_shadow;
        self.apply_light_properties_edit(entity, properties)
    }

    /// Handle de GPU de la malla de un tipo creable (5h): el cubo y
    /// el plano ya están subidos; esfera y cápsula se generan y
    /// suben la primera vez y se comparten después (borrar una
    /// entidad nunca libera la malla común mientras el editor la
    /// guarda, y el renderer las tiene por contenido en su caché).
    fn mesh_handle_for_kind(
        &mut self,
        kind: CreateKind,
    ) -> Result<Handle<MeshTag>, gn_rhi::RhiError> {
        match kind {
            CreateKind::Cube => Ok(self
                .renderer
                .as_ref()
                .map(|renderer| renderer.cube_mesh())
                .ok_or_else(|| {
                    gn_rhi::RhiError::MissingRequirement(
                        "crear un Cubo sin renderer: el editor no tiene contexto gráfico".into(),
                    )
                })?),
            CreateKind::Plane => Ok(self.plane_mesh_handle.clone()),
            CreateKind::Sphere => {
                if let Some(handle) = &self.sphere_mesh_handle {
                    return Ok(handle.clone());
                }
                let (vertices, indices) = gn_rhi::sphere_mesh(0.5, 24, 16).ok_or_else(|| {
                    gn_rhi::RhiError::MissingRequirement(
                        "sphere_mesh: radio o segmentos inválidos".into(),
                    )
                })?;
                let handle = self.upload_generated_mesh(&vertices, &indices)?;
                self.sphere_mesh_handle = Some(handle.clone());
                Ok(handle)
            }
            CreateKind::Capsule => {
                if let Some(handle) = &self.capsule_mesh_handle {
                    return Ok(handle.clone());
                }
                let (vertices, indices) = gn_rhi::capsule_mesh(
                    gn_scene::Collider::CAPSULE_RADIUS,
                    gn_scene::Collider::CAPSULE_HALF_HEIGHT,
                    24,
                    8,
                )
                .ok_or_else(|| {
                    gn_rhi::RhiError::MissingRequirement(
                        "capsule_mesh: radio, altura o segmentos inválidos".into(),
                    )
                })?;
                let handle = self.upload_generated_mesh(&vertices, &indices)?;
                self.capsule_mesh_handle = Some(handle.clone());
                Ok(handle)
            }
            CreateKind::Light => Err(gn_rhi::RhiError::MissingRequirement(
                "una luz no tiene malla".into(),
            )),
            CreateKind::Empty => Err(gn_rhi::RhiError::MissingRequirement(
                "una entidad vacía no tiene malla".into(),
            )),
            CreateKind::Folder => Err(gn_rhi::RhiError::MissingRequirement(
                "una carpeta no tiene malla".into(),
            )),
            CreateKind::Camera => Err(gn_rhi::RhiError::MissingRequirement(
                "una cámara no tiene malla".into(),
            )),
        }
    }

    fn upload_generated_mesh(
        &mut self,
        vertices: &[gn_rhi::Vertex],
        indices: &[u32],
    ) -> Result<Handle<MeshTag>, gn_rhi::RhiError> {
        let positions: Vec<[f32; 3]> = vertices.iter().map(|vertex| vertex.position).collect();
        let normals: Vec<[f32; 3]> = vertices.iter().map(|vertex| vertex.normal).collect();
        let uvs: Vec<[f32; 2]> = vertices.iter().map(|vertex| vertex.uv).collect();
        self.renderer
            .as_mut()
            .ok_or_else(|| {
                gn_rhi::RhiError::MissingRequirement(
                    "subir una malla sin renderer: el editor no tiene contexto gráfico".into(),
                )
            })?
            .upload_mesh(&positions, &normals, &uvs, indices)
            .map(|handle| handle.cast::<MeshTag>())
    }

    /// Handle de la malla de un modelo, con caché por ruta: dos entidades
    /// con el mismo modelo comparten la lectura del archivo y la subida a
    /// Vulkan. La ruta es relativa a la raíz del proyecto (barras `/`).
    fn model_mesh_handle(&mut self, relative: &str) -> Result<Handle<MeshTag>, String> {
        if let Some(handle) = self.model_cache.get(relative) {
            return Ok(handle.clone());
        }
        let path = match &self.project {
            Some(project) => project.absolute(std::path::Path::new(relative)),
            None => std::path::PathBuf::from(relative),
        };
        let model = gn_assets::load_gltf_cached(&path, &mut self.image_cache)
            .map_err(|error| format!("no se pudo cargar el modelo {}: {error}", path.display()))?;
        let (positions, normals, uvs, indices) = merge_primitives(&model);
        let handle = self
            .renderer
            .as_mut()
            .ok_or_else(|| {
                "cargar un modelo sin renderer: el editor no tiene contexto gráfico".to_string()
            })?
            .upload_mesh(&positions, &normals, &uvs, &indices)
            .map_err(|error| error.to_string())?
            .cast::<MeshTag>();
        self.model_cache
            .insert(relative.to_string(), handle.clone());
        info!(
            "modelo: {relative} cargado ({} primitivas, {} vértices)",
            model.primitives.len(),
            positions.len()
        );
        Ok(handle)
    }

    /// Material con la textura de `source` (imagen del proyecto o textura
    /// base embebida en un modelo glTF/GLB), con caché por ruta: la misma
    /// fuente se decodifica y sube a Vulkan una sola vez.
    fn texture_material(&mut self, source: &str) -> Result<Handle<MaterialTag>, TextureError> {
        if let Some(handle) = self.texture_cache.get(source) {
            return Ok(handle.clone());
        }
        let path = match &self.project {
            Some(project) => project.absolute(std::path::Path::new(source)),
            None => std::path::PathBuf::from(source),
        };
        let image = if crate::project::is_loadable_model(&path) {
            let model =
                gn_assets::load_gltf_cached(&path, &mut self.image_cache).map_err(|error| {
                    TextureError::Load(format!("no se pudo cargar {}: {error}", path.display()))
                })?;
            let index = model
                .materials
                .iter()
                .find_map(|material| material.base_color_texture)
                .ok_or_else(|| TextureError::NoEmbeddedTexture(path.clone()))?;
            model.images.get(index).cloned().ok_or_else(|| {
                TextureError::Load(format!("textura {index} ausente en {}", path.display()))
            })?
        } else {
            gn_assets::load_image(&path).map_err(|error| TextureError::Load(error.to_string()))?
        };
        let handle = self
            .renderer
            .as_mut()
            .ok_or_else(|| {
                TextureError::Load(
                    "subir una textura sin renderer: el editor no tiene contexto gráfico"
                        .to_string(),
                )
            })?
            .upload_material(
                [1.0, 1.0, 1.0, 1.0],
                Some((&image.pixels, image.width, image.height)),
            )
            .map_err(|error| TextureError::Load(error.to_string()))?;
        self.texture_cache
            .insert(source.to_string(), handle.clone());
        info!(
            "textura: {source} subida ({}x{})",
            image.width, image.height
        );
        Ok(handle)
    }

    /// Cambia la textura del componente Texture (selector o soltando un
    /// archivo): resuelve el material con la caché por fuente y lo
    /// registra como un comando del historial. Una fuente que no se puede
    /// cargar no cambia nada: deja el aviso para la UI.
    fn apply_texture_source_change(
        &mut self,
        entity: gn_scene::Entity,
        texture: gn_scene::TextureSource,
    ) -> Result<bool, crate::inspector::EditError> {
        let before = crate::history::EntityComponents::of(&self.world, entity);
        let material = match &texture {
            gn_scene::TextureSource::Unassigned => self
                .renderer
                .as_ref()
                .map(|renderer| renderer.default_material()),
            gn_scene::TextureSource::Image(path) | gn_scene::TextureSource::Model(path) => {
                match self.texture_material(path) {
                    Ok(material) => Some(material),
                    Err(err) => {
                        error!("inspector: {err}");
                        self.texture_notice = Some(match &err {
                            TextureError::NoEmbeddedTexture(path) => format!(
                                "{}: {}",
                                self.i18n.t(TextKey::NoEmbeddedTexture),
                                path.file_name()
                                    .map(|name| name.to_string_lossy().into_owned())
                                    .unwrap_or_default()
                            ),
                            TextureError::Load(_) => err.to_string(),
                        });
                        return Ok(false);
                    }
                }
            }
        };
        self.texture_notice = None;
        let mut after = before.clone();
        after.texture = Some(texture);
        if let Some(mesh) = &mut after.mesh
            && let Some(material) = material
        {
            mesh.material = material;
        }
        Ok(self.commit_components_change(entity, before, after))
    }

    /// Suelta un modelo del Explorador en la Jerarquía: crea la entidad
    /// (deshacible) en la raíz o como hija de `parent`, con su malla, su
    /// descriptor de ruta (para guardarla) y Transform en el origen.
    fn drop_model_into_hierarchy(
        &mut self,
        relative: &std::path::Path,
        parent: Option<gn_scene::Entity>,
    ) {
        // El archivo guarda siempre barras `/`.
        let display = relative.to_string_lossy().replace('\\', "/");
        let mesh = match self.model_mesh_handle(&display) {
            Ok(handle) => handle,
            Err(err) => {
                error!("jerarquía: no se pudo cargar el modelo: {err}");
                return;
            }
        };
        let Some(material) = self
            .renderer
            .as_ref()
            .map(|renderer| renderer.default_material())
        else {
            error!("jerarquía: sin renderer no hay material para el modelo");
            return;
        };
        let stem = relative
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();
        let name = self.unique_entity_name(&stem);
        let id = self.registry.next_id();
        let parent_id = parent.map(|entity| self.stable_id_for(entity));
        let existing: Vec<gn_scene::Entity> = parent
            .map(|entity| self.world.children(entity))
            .unwrap_or_default();
        let mut siblings: Vec<crate::history::StableEntityId> = existing
            .into_iter()
            .map(|child| self.stable_id_for(child))
            .collect();
        // La foto del padre debe incluir a la nueva al final o la
        // reordenación al recrearla la dejaría fuera de la lista.
        siblings.push(id);
        let snapshot = crate::history::EntitySnapshot {
            id,
            name: name.clone(),
            transform: Some(gn_scene::Transform::default()),
            mesh: Some(gn_scene::MeshRenderer { mesh, material }),
            mesh_source: Some(gn_scene::MeshSource::Model(display)),
            texture: None,
            camera: None,
            light: None,
            collider: None,
            physics: None,
            scripts: Vec::new(),
            is_folder: false,
            folder_color: String::new(),
            parent: parent_id,
            children: Vec::new(),
            siblings,
        };
        match self.history.execute(
            &mut self.world,
            &mut self.registry,
            crate::history::Command::create_entity(snapshot),
        ) {
            Ok(Some(crate::history::Applied::Created { entity })) => {
                if let Some(parent) = parent {
                    self.hierarchy_state.expand(parent);
                }
                self.refresh_after_transform_edit(true);
                self.selection.select(Some(entity));
                self.tool = crate::gizmo::GizmoTool::Move;
                info!("jerarquía: creada {name} desde el Explorador");
            }
            Ok(_) => {}
            Err(err) => error!("jerarquía: no se pudo crear {name}: {err}"),
        }
    }

    /// Nombre libre para una entidad nueva (5h): el base tal cual si
    /// nadie lo usa en el mundo; si no, «base 2», «base 3», …
    fn unique_entity_name(&self, base: &str) -> String {
        let taken = |name: &str| {
            self.world
                .entities()
                .iter()
                .any(|entity| self.world.name_of(*entity).as_deref() == Some(name))
        };
        if !taken(base) {
            return base.to_string();
        }
        let mut suffix = 2u32;
        while taken(&format!("{base} {suffix}")) {
            suffix += 1;
        }
        format!("{base} {suffix}")
    }

    /// Crea una entidad en la raíz (5h), la selecciona con Mover y
    /// registra la creación: todo nace en (0, 0.5, 0) con rotación
    /// nula y escala 1, sea el tipo que sea.
    fn execute_create_kind(&mut self, kind: CreateKind) -> Option<gn_scene::Entity> {
        let (mesh, light, base_key) = match kind {
            CreateKind::Cube => {
                let handle = match self.mesh_handle_for_kind(kind) {
                    Ok(handle) => handle,
                    Err(err) => {
                        error!("jerarquía: no se pudo crear el Cubo: {err}");
                        return None;
                    }
                };
                let material = self.renderer.as_ref()?.default_material();
                (
                    Some(gn_scene::MeshRenderer {
                        mesh: handle,
                        material,
                    }),
                    None,
                    TextKey::PrimitiveCube,
                )
            }
            CreateKind::Sphere | CreateKind::Capsule | CreateKind::Plane => {
                let handle = match self.mesh_handle_for_kind(kind) {
                    Ok(handle) => handle,
                    Err(err) => {
                        error!("jerarquía: no se pudo crear el objeto: {err}");
                        return None;
                    }
                };
                let material = self.renderer.as_ref()?.default_material();
                let key = match kind {
                    CreateKind::Sphere => TextKey::DemoSphere,
                    CreateKind::Capsule => TextKey::DemoCapsule,
                    _ => TextKey::DemoPlane,
                };
                (
                    Some(gn_scene::MeshRenderer {
                        mesh: handle,
                        material,
                    }),
                    None,
                    key,
                )
            }
            CreateKind::Empty => (None, None, TextKey::DemoEmpty),
            CreateKind::Folder => (None, None, TextKey::DemoFolder),
            CreateKind::Camera => (None, None, TextKey::DemoCamera),
            CreateKind::Light => (
                None,
                Some(gn_scene::DirectionalLight {
                    color: [1.0, 1.0, 1.0],
                    intensity: 0.85,
                    casts_shadow: true,
                }),
                TextKey::DemoLight,
            ),
        };
        let name = self.unique_entity_name(self.i18n.t(base_key));
        // Una entidad vacía nace sin Transform; el plano con la escala
        // estándar de su malla unitaria (10x10 de suelo) y el resto en
        // (0, 0.5, 0) sin escala.
        let transform = match kind {
            CreateKind::Empty => None,
            CreateKind::Folder => None,
            CreateKind::Plane => Some(gn_scene::Transform {
                translation: gn_math::Vec3::new(0.0, 0.5, 0.0),
                scale: gn_math::Vec3::new(10.0, 0.2, 10.0),
                ..Default::default()
            }),
            _ => Some(gn_scene::Transform {
                translation: gn_math::Vec3::new(0.0, 0.5, 0.0),
                ..Default::default()
            }),
        };
        let snapshot = crate::history::EntitySnapshot {
            id: self.registry.next_id(),
            name: name.clone(),
            transform,
            mesh,
            mesh_source: kind.mesh_source(),
            texture: None,
            camera: (kind == CreateKind::Camera).then(gn_scene::CameraComponent::default),
            light,
            collider: None,
            physics: None,
            scripts: Vec::new(),
            is_folder: kind == CreateKind::Folder,
            folder_color: String::new(),
            parent: None,
            children: Vec::new(),
            siblings: Vec::new(),
        };
        match self.history.execute(
            &mut self.world,
            &mut self.registry,
            crate::history::Command::create_entity(snapshot),
        ) {
            Ok(Some(crate::history::Applied::Created { entity })) => {
                self.refresh_after_transform_edit(true);
                self.selection.select(Some(entity));
                self.tool = crate::gizmo::GizmoTool::Move;
                info!("jerarquía: creada {name} en la raíz y seleccionada");
                Some(entity)
            }
            Ok(_) => None,
            Err(err) => {
                error!("jerarquía: no se pudo crear {name}: {err}");
                None
            }
        }
    }

    /// Instantánea de una entidad para el historial (5h): componentes
    /// tal cual y familia por claves estables (padre, hijos en orden
    /// y lista de hermanos para recolocarla exacta).
    fn capture_snapshot(&mut self, entity: gn_scene::Entity) -> crate::history::EntitySnapshot {
        let parent = self.world.parent_of(entity);
        let parent_id = parent.map(|entity| self.stable_id_for(entity));
        let siblings = parent.map_or_else(Vec::new, |parent| {
            self.world
                .children(parent)
                .into_iter()
                .map(|child| self.stable_id_for(child))
                .collect()
        });
        let children: Vec<gn_scene::Entity> = self.world.children(entity);
        crate::history::EntitySnapshot {
            id: self.stable_id_for(entity),
            name: self.world.name_of(entity).unwrap_or_default(),
            transform: self.world.transform_of(entity),
            mesh: self.world.mesh_renderer_of(entity),
            mesh_source: self.world.mesh_source_of(entity),
            texture: self.world.texture_source_of(entity),
            camera: self.world.camera_of(entity),
            light: self.world.directional_light_of(entity),
            collider: self.world.collider_of(entity),
            physics: self.world.physics_of(entity),
            scripts: self.world.scripts_of(entity),
            is_folder: self.world.is_folder(entity),
            folder_color: self.world.folder_color_of(entity).unwrap_or_default(),
            parent: parent_id,
            children: children
                .into_iter()
                .map(|child| self.stable_id_for(child))
                .collect(),
            siblings,
        }
    }

    /// Instantáneas del árbol en preorden (padre antes que hijos).
    fn capture_subtree(
        &mut self,
        entity: gn_scene::Entity,
        out: &mut Vec<crate::history::EntitySnapshot>,
    ) {
        out.push(self.capture_snapshot(entity));
        for child in self.world.children(entity) {
            self.capture_subtree(child, out);
        }
    }

    /// Duplica una entidad y todo su subárbol (p. ej. una carpeta con sus
    /// hijos) como hermanas justo detrás del original: claves estables
    /// nuevas, nombres únicos y UN solo comando del historial.
    fn duplicate_entity(&mut self, entity: gn_scene::Entity) {
        if !self.world.contains(entity) {
            return;
        }
        let mut original = Vec::new();
        self.capture_subtree(entity, &mut original);
        if original.is_empty() {
            return;
        }
        // Clave nueva para cada copia, para remapear los lazos internos.
        let mut remap = std::collections::HashMap::new();
        for snapshot in &original {
            remap.insert(snapshot.id, self.registry.next_id());
        }
        let mut copies = Vec::with_capacity(original.len());
        for snapshot in &original {
            let mut copy = snapshot.clone();
            copy.id = remap[&snapshot.id];
            copy.name = self.unique_entity_name(&snapshot.name);
            // La raíz conserva el padre original; los hijos, su copia.
            copy.parent = snapshot.parent.map(|id| *remap.get(&id).unwrap_or(&id));
            copy.children = snapshot
                .children
                .iter()
                .map(|id| *remap.get(id).unwrap_or(id))
                .collect();
            copies.push(copy);
        }
        // Hermanos: los nodos internos heredan la lista de su padre ya
        // remapeada (sus hermanos son las copias); la raíz copiada conserva
        // los hermanos originales y su copia entra justo detrás.
        for (index, snapshot) in original.iter().enumerate().skip(1) {
            copies[index].siblings = snapshot
                .siblings
                .iter()
                .map(|id| *remap.get(id).unwrap_or(id))
                .collect();
        }
        let mut root_siblings = original[0].siblings.clone();
        let position = root_siblings
            .iter()
            .position(|id| *id == original[0].id)
            .map(|position| position + 1)
            .unwrap_or(root_siblings.len());
        root_siblings.insert(position, copies[0].id);
        copies[0].siblings = root_siblings;
        let Some(command) = crate::history::Command::create_entities(copies) else {
            return;
        };
        match self
            .history
            .execute(&mut self.world, &mut self.registry, command)
        {
            Ok(Some(crate::history::Applied::Created { entity })) => {
                self.refresh_after_transform_edit(true);
                self.selection.select(Some(entity));
                info!(
                    "jerarquía: duplicada {}",
                    self.world.name_of(entity).unwrap_or_default()
                );
            }
            Ok(_) => {}
            Err(err) => error!("jerarquía: no se pudo duplicar: {err}"),
        }
    }

    /// Cambia el color del icono de una carpeta como UN comando del
    /// historial ("" = estándar, nombre de paleta o "#RRGGBB"). Solo lo usan
    /// los tests: en producción el popup previsualiza en el mundo y registra
    /// el comando al cerrar (`close_folder_color_editor`).
    #[cfg(test)]
    fn execute_folder_color_change(&mut self, entity: gn_scene::Entity, color: String) {
        let Some(before) = self.world.folder_color_of(entity) else {
            return;
        };
        let id = self.stable_id_for(entity);
        let Some(command) = crate::history::Command::set_folder_color(id, before, color.clone())
        else {
            return;
        };
        match self
            .history
            .execute(&mut self.world, &mut self.registry, command)
        {
            Ok(Some(_)) => info!("jerarquía: carpeta coloreada ({color:?})"),
            Ok(None) => {}
            Err(err) => error!("jerarquía: no se pudo cambiar el color: {err}"),
        }
    }

    /// Abre el popup de color de la carpeta `entity` en `pos`.
    fn open_folder_color_editor(&mut self, entity: gn_scene::Entity, pos: egui::Pos2) {
        let Some(folder) = self.world.folder_of(entity) else {
            return;
        };
        let standard = crate::theme::FOLDER_ICON;
        let rgb =
            folder
                .resolve_folder_color()
                .unwrap_or([standard.r(), standard.g(), standard.b()]);
        let hsva = egui::ecolor::Hsva::from(egui::Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
        self.folder_color_editor = Some(FolderColorEditor {
            entity,
            before: folder.color,
            rgb,
            hsv: [hsva.h, hsva.s, hsva.v],
            hex: hex_of(rgb),
            pos,
            opened_at: self.frames,
        });
    }

    /// Aplica el color en edición al mundo (vista previa en vivo, sin
    /// historial): el icono de la Jerarquía se tiñe al momento.
    fn preview_folder_color(&mut self, editor: &FolderColorEditor) {
        let _ = self.world.insert(
            editor.entity,
            gn_scene::Folder {
                color: folder_color_value(editor.rgb),
            },
        );
    }

    /// Cierra el popup registrando UN comando con el color inicial y el
    /// final (el mundo ya tiene el final por la vista previa).
    fn close_folder_color_editor(&mut self, editor: FolderColorEditor) {
        let after = self
            .world
            .folder_color_of(editor.entity)
            .unwrap_or_default();
        if after == editor.before {
            return;
        }
        let id = self.stable_id_for(editor.entity);
        if let Some(command) =
            crate::history::Command::set_folder_color(id, editor.before, after.clone())
            && self.history.push(command)
        {
            info!("jerarquía: carpeta coloreada ({after:?})");
        }
    }

    /// Popup persistente de color de carpeta: paleta rápida, selector
    /// visual embebido y campos RGB/HEX sincronizados. Se cierra con Esc o
    /// con un clic fuera (nunca al interactuar dentro).
    fn folder_color_popup(&mut self, ctx: &egui::Context) {
        let Some(mut editor) = self.folder_color_editor.take() else {
            return;
        };
        let i18n = self.i18n;
        let mut changed = false;
        let frame = egui::Frame::new()
            .fill(crate::theme::SURFACE_BG)
            .stroke(egui::Stroke::new(1.0, crate::theme::SURFACE_BORDER))
            .corner_radius(egui::CornerRadius::same(6))
            .inner_margin(egui::Margin::same(5))
            .shadow(egui::epaint::Shadow {
                offset: [4, 6],
                blur: 14,
                spread: 0,
                color: egui::Color32::from_black_alpha(160),
            });
        let area = egui::Area::new(egui::Id::unique("folder_color_editor"))
            .order(egui::Order::Foreground)
            .fixed_pos(editor.pos)
            // Tamaño pedido del popup (212 de ancho): el contenido se limita a
            // 194 + márgenes y no crece con las filas de muestras.
            .default_size(egui::vec2(212.0, 480.0))
            .show(ctx, |ui| {
                frame.show(ui, |ui| {
                    ui.set_width(194.0);
                    // Paleta rapida en cuadricula 5x2: Predeterminado + los 9
                    // con nombre, muestras grandes y borde blanco en la elegida.
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 6.0;
                        let standard = crate::theme::FOLDER_ICON;
                        let mut entries: Vec<([u8; 3], TextKey)> = vec![(
                            [standard.r(), standard.g(), standard.b()],
                            TextKey::FolderColorDefault,
                        )];
                        let names = [
                            TextKey::FolderColorRed,
                            TextKey::FolderColorOrange,
                            TextKey::FolderColorYellow,
                            TextKey::FolderColorGreen,
                            TextKey::FolderColorCyan,
                            TextKey::FolderColorBlue,
                            TextKey::FolderColorPurple,
                            TextKey::FolderColorPink,
                            TextKey::FolderColorGray,
                        ];
                        for ((_, rgb), key) in gn_scene::Folder::PALETTE.iter().zip(names) {
                            entries.push((*rgb, key));
                        }
                        for row in entries.chunks(5) {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                for (rgb, key) in row {
                                    let (rect, response) = ui.allocate_exact_size(
                                        egui::vec2(34.0, 22.0),
                                        egui::Sense::click(),
                                    );
                                    ui.painter().rect_filled(
                                        rect,
                                        egui::CornerRadius::same(4),
                                        egui::Color32::from_rgb(rgb[0], rgb[1], rgb[2]),
                                    );
                                    let stroke = if editor.rgb == *rgb {
                                        egui::Stroke::new(2.0, egui::Color32::WHITE)
                                    } else {
                                        egui::Stroke::new(1.0, crate::theme::BORDER)
                                    };
                                    ui.painter().rect_stroke(
                                        rect,
                                        egui::CornerRadius::same(4),
                                        stroke,
                                        egui::StrokeKind::Inside,
                                    );
                                    if response.on_hover_text(i18n.t(*key)).clicked() {
                                        set_editor_rgb(&mut editor, *rgb);
                                        changed = true;
                                    }
                                }
                            });
                        }
                    });
                    ui.add_space(8.0);
                    // Cuadrado SV y barra de matiz con tamaño explícito.
                    if sv_picker(ui, &mut editor, egui::vec2(194.0, 210.0)) {
                        editor.hex = hex_of(editor.rgb);
                        changed = true;
                    }
                    ui.add_space(4.0);
                    if hue_bar(ui, &mut editor, egui::vec2(194.0, 14.0)) {
                        editor.hex = hex_of(editor.rgb);
                        changed = true;
                    }
                    ui.add_space(8.0);
                    // R, G y B repartidos a lo ancho, en capsulas oscuras.
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let width = (ui.available_width() - 12.0) / 3.0;
                        for channel in 0..3 {
                            if channel_box(ui, i18n, &mut editor.rgb, channel, width) {
                                let rgb = editor.rgb;
                                set_editor_rgb(&mut editor, rgb);
                                changed = true;
                            }
                        }
                    });
                    ui.add_space(6.0);
                    // HEX: etiqueta a la izquierda y campo con el resto.
                    ui.horizontal(|ui| {
                        ui.label(i18n.t(TextKey::HexField));
                        let width = ui.available_width();
                        if ui
                            .add(egui::TextEdit::singleline(&mut editor.hex).desired_width(width))
                            .changed()
                            && let Some(rgb) = parse_hex(&editor.hex)
                        {
                            // Se conserva el texto tecleado; el matiz sí se
                            // resincroniza desde el color nuevo.
                            editor.rgb = rgb;
                            let hsva = egui::ecolor::Hsva::from(egui::Color32::from_rgb(
                                rgb[0], rgb[1], rgb[2],
                            ));
                            editor.hsv = [hsva.h, hsva.s, hsva.v];
                            changed = true;
                        }
                    });
                });
            });
        // Cierre: Esc o clic fuera del popup (el clic de apertura no cuenta).
        let escape = ctx.input(|input| input.key_pressed(egui::Key::Escape));
        let clicked_outside = self.frames > editor.opened_at
            && ctx.input(|input| {
                input.pointer.any_click()
                    && input
                        .pointer
                        .interact_pos()
                        .is_some_and(|pos| !area.response.rect.contains(pos))
            });
        if changed {
            self.preview_folder_color(&editor);
        }
        if escape || clicked_outside {
            self.close_folder_color_editor(editor);
        } else {
            self.folder_color_editor = Some(editor);
        }
    }

    /// Elimina una entidad y TODOS sus descendientes (5h) como un
    /// comando: deshacer los devuelve exactos con sus claves. Si la
    /// selección estaba dentro del árbol, se limpia al momento.
    /// Mueve `entity` bajo `new_parent` (`None` = raíz) en el índice
    /// `index`, conservando su matriz global y registrándolo como UN
    /// comando del historial (5i). Un destino que crearía un ciclo se
    /// rechaza (el arrastre ya lo marca inválido).
    fn execute_reparent(
        &mut self,
        entity: gn_scene::Entity,
        new_parent: Option<gn_scene::Entity>,
        index: usize,
    ) {
        if !self.world.contains(entity) {
            return;
        }
        if new_parent.is_some_and(|parent| {
            parent == entity || crate::hierarchy::is_ancestor_of(&self.world, entity, parent)
        }) {
            return;
        }
        let before_parent = self.world.parent_of(entity);
        let before_index = before_parent
            .map(|parent| {
                self.world
                    .children(parent)
                    .iter()
                    .position(|child| *child == entity)
                    .unwrap_or(0)
            })
            .unwrap_or(0);
        let before_transform = self.world.transform_of(entity).unwrap_or_default();
        let before_parent_inverse = self.world.parent_inverse_of(entity);
        let after_transform = self
            .world
            .local_transform_for_new_parent(entity, new_parent)
            .unwrap_or(before_transform);
        // Cambiar de padre retira la matriz padre-inversa (regla del motor):
        // la nueva foto local ya la lleva doblada. Reordenar sin cambiar de
        // padre la conserva.
        let after_parent_inverse = if new_parent == before_parent {
            before_parent_inverse
        } else {
            None
        };
        // El índice es sobre la lista de destino SIN la entidad: si se
        // mueve dentro del mismo padre y estaba antes del hueco, la
        // lista encoge uno.
        let mut after_index = index;
        if before_parent == new_parent && before_index < after_index {
            after_index -= 1;
        }
        let entity_id = self.registry.id_for(entity);
        let before_parent_id = before_parent.map(|parent| self.registry.id_for(parent));
        let after_parent_id = new_parent.map(|parent| self.registry.id_for(parent));
        let Some(command) = crate::history::Command::reparent(
            entity_id,
            before_parent_id,
            after_parent_id,
            before_index,
            after_index,
            before_transform,
            after_transform,
            before_parent_inverse,
            after_parent_inverse,
        ) else {
            return;
        };
        let name = self.world.name_of(entity).unwrap_or_default();
        match self
            .history
            .execute(&mut self.world, &mut self.registry, command)
        {
            Ok(Some(_)) => {
                if let Some(parent) = new_parent {
                    self.hierarchy_state.expand(parent);
                }
                self.refresh_after_transform_edit(true);
                info!("jerarquía: movida {name} en el árbol");
            }
            Ok(None) => {}
            Err(err) => error!("jerarquía: no se pudo mover {name}: {err}"),
        }
    }

    fn execute_delete_entity(&mut self, entity: gn_scene::Entity) {
        if !self.world.contains(entity) {
            return;
        }
        let selected = self.selection.selected();
        let name = self.world.name_of(entity).unwrap_or_default();
        let mut snapshots = Vec::new();
        self.capture_subtree(entity, &mut snapshots);
        let deleted_ids: Vec<crate::history::StableEntityId> =
            snapshots.iter().map(|snapshot| snapshot.id).collect();
        match self.history.execute(
            &mut self.world,
            &mut self.registry,
            crate::history::Command::DeleteEntities {
                entities: snapshots,
            },
        ) {
            Ok(Some(crate::history::Applied::Deleted { .. })) => {
                if selected.is_some_and(|selected| {
                    deleted_ids
                        .iter()
                        .any(|id| self.registry.resolve(*id) == Some(selected))
                        || !self.world.contains(selected)
                }) {
                    self.selection.select(None);
                }
                self.gizmo_drag = None;
                self.gizmo_drag_before = None;
                self.refresh_after_transform_edit(true);
                info!("jerarquía: eliminada {name} y su descendencia");
            }
            Ok(_) => {}
            Err(err) => error!("jerarquía: no se pudo eliminar {name}: {err}"),
        }
    }

    /// Aplica una edición del Inspector **registrándola** (5g): el
    /// anfitrión de `editor_panels` pasa por aquí, no por los
    /// `apply_*` directos. Si hay una interacción de campo en curso
    /// (foto guardada en `inspector_before`), la edición se aplica en
    /// vivo sin registrar todavía —al terminar la interacción,
    /// `finish_inspector_interaction` registra el conjunto como un
    /// comando—; si no la hay (el valor tecleado que se confirma en
    /// un frame posterior a perder el foco, o el botón Restablecer),
    /// se registra en el acto capturando la foto previa a esta
    /// edición. Sin cambio no se registra nada.
    fn apply_inspector_edit_recorded(
        &mut self,
        entity: gn_scene::Entity,
        edit: InspectorEdit,
    ) -> Result<bool, crate::inspector::EditError> {
        let before = self.world.transform_of(entity);
        let before_light = crate::inspector::light_properties_of(&self.world, entity);
        let before_collider = self.world.collider_of(entity);
        let changed = match edit {
            InspectorEdit::Position(axis, value) => {
                self.apply_position_edit(entity, axis, value)?
            }
            InspectorEdit::Rotation(axis, value) => {
                self.apply_rotation_edit(entity, axis, value)?
            }
            InspectorEdit::Scale(axis, value) => self.apply_scale_edit(entity, axis, value)?,
            InspectorEdit::Transform(transform) => self.apply_transform_edit(entity, transform)?,
            InspectorEdit::Reset => self.apply_reset_transform(entity)?,
            InspectorEdit::LightColorAll(color) => {
                self.apply_light_color_all_edit(entity, color)?
            }
            InspectorEdit::LightIntensity(value) => {
                self.apply_light_intensity_edit(entity, value)?
            }
            InspectorEdit::LightShadow(casts_shadow) => {
                self.apply_light_shadow_edit(entity, casts_shadow)?
            }
            InspectorEdit::ClearParentInverse => self.apply_clear_parent_inverse(entity)?,
            InspectorEdit::AddComponent(kind) => self.apply_component_change(entity, kind, true)?,
            InspectorEdit::RemoveComponent(kind) => {
                self.apply_component_change(entity, kind, false)?
            }
            InspectorEdit::SetMeshSource(source) => {
                self.apply_mesh_source_change(entity, source)?
            }
            InspectorEdit::SetTextureSource(texture) => {
                self.apply_texture_source_change(entity, texture)?
            }
            InspectorEdit::SetCamera(camera) => self.apply_camera_change(entity, camera)?,
            InspectorEdit::SetCollider(collider) => self.apply_collider_live(entity, collider)?,
            InspectorEdit::SetPhysics(physics) => self.apply_physics_change(entity, physics)?,
            InspectorEdit::SetScripts(scripts) => self.apply_scripts_change(entity, scripts)?,
        };
        if changed
            && self.inspector_before.is_none()
            && let Some(before) = before
        {
            self.record_transform_change(entity, before);
        }
        if changed
            && self.inspector_light_before.is_none()
            && let Some(before) = before_light
        {
            self.record_light_change(entity, before);
        }
        if changed
            && self.inspector_collider_before.is_none()
            && let Some(before) = before_collider
        {
            self.record_collider_change(entity, before);
        }
        Ok(changed)
    }

    /// Añade o quita un componente del Inspector como un comando del
    /// historial: foto completa antes y después, aplicada en el acto.
    fn apply_component_change(
        &mut self,
        entity: gn_scene::Entity,
        kind: crate::inspector::ComponentKind,
        add: bool,
    ) -> Result<bool, crate::inspector::EditError> {
        use crate::inspector::ComponentKind;
        // Una carpeta organizativa no admite componentes: se bloquea aquí
        // también por código, no solo ocultando el botón +.
        if self.world.is_folder(entity) {
            debug!("inspector: la carpeta no admite componentes ({kind:?})");
            return Ok(false);
        }
        let before = crate::history::EntityComponents::of(&self.world, entity);
        let mut after = before.clone();
        match kind {
            ComponentKind::Transform => {
                after.transform = add.then(gn_scene::Transform::default);
            }
            ComponentKind::Mesh => {
                if add {
                    // Malla vacía: existe el componente pero no dibuja.
                    after.mesh = None;
                    after.mesh_source = Some(gn_scene::MeshSource::Unassigned);
                } else {
                    after.mesh = None;
                    after.mesh_source = None;
                    // La textura cuelga de la malla: se va con ella.
                    after.texture = None;
                }
            }
            ComponentKind::Texture => {
                if add {
                    after.texture = Some(gn_scene::TextureSource::Unassigned);
                } else {
                    after.texture = None;
                    // Sin componente Texture vuelve el material por defecto.
                    if let Some(mesh) = &mut after.mesh
                        && let Some(renderer) = self.renderer.as_ref()
                    {
                        mesh.material = renderer.default_material();
                    }
                }
            }
            ComponentKind::Light => {
                after.light = add.then(gn_scene::DirectionalLight::default);
            }
            ComponentKind::Camera => {
                after.camera = add.then(gn_scene::CameraComponent::default);
            }
            ComponentKind::Collider => {
                after.collider = add.then(gn_scene::Collider::default);
            }
            ComponentKind::Physics => {
                after.physics = add.then(gn_scene::Physics::default);
            }
            ComponentKind::Script => {
                if add {
                    after.scripts.push(gn_scene::ScriptEntry::default());
                } else {
                    after.scripts.clear();
                }
            }
        }
        Ok(self.commit_components_change(entity, before, after))
    }

    /// Aplica un cambio de propiedades de la cámara como un comando del
    /// historial (un paso por interacción confirmada).
    fn apply_camera_change(
        &mut self,
        entity: gn_scene::Entity,
        camera: gn_scene::CameraComponent,
    ) -> Result<bool, crate::inspector::EditError> {
        let before = crate::history::EntityComponents::of(&self.world, entity);
        let mut after = before.clone();
        after.camera = Some(camera);
        Ok(self.commit_components_change(entity, before, after))
    }

    /// Aplica el Collider en vivo (arrastre o tecleo en curso) sin tocar el
    /// historial: el comando se registra al terminar la interacción con la
    /// foto inicial (`record_collider_change`).
    fn apply_collider_live(
        &mut self,
        entity: gn_scene::Entity,
        collider: gn_scene::Collider,
    ) -> Result<bool, crate::inspector::EditError> {
        let changed = self.world.collider_of(entity) != Some(collider);
        if changed {
            let _ = self.world.insert(entity, collider);
            self.refresh_after_transform_edit(true);
        }
        Ok(changed)
    }

    /// Registra en el historial el cambio del Collider entre la foto
    /// `before` y la actual: un comando por interacción completa.
    fn record_collider_change(&mut self, entity: gn_scene::Entity, before: gn_scene::Collider) {
        let Some(after) = self.world.collider_of(entity) else {
            return;
        };
        let mut before_components = crate::history::EntityComponents::of(&self.world, entity);
        before_components.collider = Some(before);
        let mut after_components = before_components.clone();
        after_components.collider = Some(after);
        let id = self.stable_id_for(entity);
        if let Some(command) =
            crate::history::Command::set_components(id, before_components, after_components)
            && self.history.push(command)
        {
            info!(
                "historial: collider actualizado en {} ({} para deshacer)",
                self.world.name_of(entity).unwrap_or_default(),
                self.history.undo_len()
            );
        }
    }

    /// Cierra la interacción en curso con los campos del Collider: foto
    /// inicial contra la actual, un comando.
    fn finish_collider_interaction(&mut self) {
        self.inspector_collider_end_pending = false;
        if let Some((entity, before)) = self.inspector_collider_before.take() {
            self.record_collider_change(entity, before);
        }
    }

    /// Aplica un cambio del Physics como un comando del historial (un
    /// paso por interacción confirmada).
    fn apply_physics_change(
        &mut self,
        entity: gn_scene::Entity,
        physics: gn_scene::Physics,
    ) -> Result<bool, crate::inspector::EditError> {
        let before = crate::history::EntityComponents::of(&self.world, entity);
        let mut after = before.clone();
        after.physics = Some(physics);
        Ok(self.commit_components_change(entity, before, after))
    }

    /// Aplica la lista completa de scripts como un comando del historial
    /// (asignar archivo, crear, recargar, borrar, duplicar, reordenar o
    /// restablecer una variable: un paso por acción).
    fn apply_scripts_change(
        &mut self,
        entity: gn_scene::Entity,
        scripts: Vec<gn_scene::ScriptEntry>,
    ) -> Result<bool, crate::inspector::EditError> {
        let before = crate::history::EntityComponents::of(&self.world, entity);
        let mut after = before.clone();
        after.scripts = scripts;
        Ok(self.commit_components_change(entity, before, after))
    }

    /// Escribe los scripts en el mundo sin tocar el historial: es la edición
    /// en vivo de una variable mientras se arrastra o se teclea. La foto de
    /// partida se guarda en `script_var_before` y el comando se registra al
    /// terminar (`finish_script_var_edit`).
    fn apply_scripts_live(&mut self, entity: gn_scene::Entity, scripts: &[gn_scene::ScriptEntry]) {
        if self.script_var_before.is_none() {
            self.script_var_before = Some((entity, self.world.scripts_of(entity)));
        }
        if self.world.scripts_of(entity) != scripts {
            let _ = self.world.set_scripts(entity, scripts.to_vec());
        }
    }

    /// Cierra la interacción con una variable de script: un comando con la
    /// foto inicial y la actual.
    fn finish_script_var_edit(&mut self) {
        let Some((entity, before)) = self.script_var_before.take() else {
            return;
        };
        let after = self.world.scripts_of(entity);
        if before == after {
            return;
        }
        let mut before_components = crate::history::EntityComponents::of(&self.world, entity);
        before_components.scripts = before;
        let mut after_components = before_components.clone();
        after_components.scripts = after;
        if let Some(command) = crate::history::Command::set_components(
            self.stable_id_for(entity),
            before_components,
            after_components,
        ) && self.history.push(command)
        {
            info!(
                "historial: variable de script editada en {} ({} para deshacer)",
                self.world.name_of(entity).unwrap_or_default(),
                self.history.undo_len()
            );
        }
    }

    /// Variables públicas de un script, detectadas y cacheadas por ruta.
    /// ↻ borra la entrada de la caché y fuerza la siguiente detección.
    fn script_vars_for(&mut self, relative: &str) -> Result<Vec<gn_script::PublicVar>, String> {
        if let Some(cached) = self.script_vars_cache.get(relative) {
            return cached.clone();
        }
        let result = self.detect_script_vars(relative);
        self.script_vars_cache
            .insert(relative.to_string(), result.clone());
        result
    }

    /// Ejecuta el script en un entorno aislado y devuelve sus variables
    /// públicas (number, boolean y string del nivel superior).
    fn detect_script_vars(&self, relative: &str) -> Result<Vec<gn_script::PublicVar>, String> {
        let path = match &self.project {
            Some(project) => project.absolute(std::path::Path::new(relative)),
            None => std::path::PathBuf::from(relative),
        };
        let source = std::fs::read_to_string(&path)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        gn_script::detect_public_vars(&source).map_err(|error| format!("{relative}: {error}"))
    }

    /// Descarta todas las pestañas de código abiertas (cambio de proyecto:
    /// sus rutas relativas ya no significan lo mismo).
    fn reset_lua_tabs(&mut self) {
        self.lua_tabs.clear();
        self.pending_lua_close = None;
        self.pending_open_script = None;
        if matches!(self.central_tab, CentralTab::Lua(_)) {
            self.central_tab = CentralTab::Viewport;
            self.viewport_dirty = true;
        }
    }

    /// Abre el archivo Lua en una pestaña del área central (o enfoca la que
    /// ya lo tiene abierto, sin duplicarla). La ruta se normaliza a barras
    /// `/` relativa al proyecto.
    fn open_lua_tab(&mut self, path: &str) {
        let relative = crate::scripting::script_path_display(
            std::path::Path::new(path),
            self.project.as_ref().map(|project| project.root()),
        );
        if !crate::project::is_lua_path(std::path::Path::new(&relative)) {
            debug!("editor de código: {relative} no es un .lua");
            return;
        }
        if self.lua_tabs.iter().any(|tab| tab.path == relative) {
            self.central_tab = CentralTab::Lua(relative);
            return;
        }
        let absolute = match &self.project {
            Some(project) => project.absolute(std::path::Path::new(&relative)),
            None => std::path::PathBuf::from(&relative),
        };
        match std::fs::read_to_string(&absolute) {
            Ok(text) => {
                info!("editor de código: abierto {relative}");
                self.lua_tabs.push(crate::code_editor::LuaDocument {
                    path: relative.clone(),
                    saved_text: text.clone(),
                    text,
                    ..Default::default()
                });
                self.central_tab = CentralTab::Lua(relative);
            }
            Err(error) => error!(
                "editor de código: no se pudo leer {}: {error}",
                absolute.display()
            ),
        }
    }

    /// Pide cerrar la pestaña Lua: directo si no hay cambios, con el aviso
    /// de cambios sin guardar si los hay.
    fn request_close_lua_tab(&mut self, path: &str) {
        let modified = self
            .lua_tabs
            .iter()
            .find(|tab| tab.path == path)
            .is_some_and(|tab| tab.is_modified());
        if modified {
            self.pending_lua_close = Some(path.to_string());
        } else {
            self.close_lua_tab(path);
        }
    }

    /// Cierra la pestaña Lua y, si era la activa, abre la vecina (o vuelve
    /// al Viewport).
    fn close_lua_tab(&mut self, path: &str) {
        let Some(index) = self.lua_tabs.iter().position(|tab| tab.path == path) else {
            return;
        };
        self.lua_tabs.remove(index);
        if matches!(&self.central_tab, CentralTab::Lua(open) if open == path) {
            let neighbour = index
                .saturating_sub(1)
                .min(self.lua_tabs.len().saturating_sub(1));
            self.central_tab = self
                .lua_tabs
                .get(neighbour)
                .map(|tab| CentralTab::Lua(tab.path.clone()))
                .unwrap_or(CentralTab::Viewport);
            self.viewport_dirty = true;
        }
        info!("editor de código: cerrado {path}");
    }

    /// Guarda el documento Lua en disco, re-deteca sus variables públicas
    /// (las tarjetas Script de la escena que apunten al archivo se
    /// actualizan conservando sus valores personalizados) y deja la
    /// confirmación discreta en la barra de estado. Devuelve si se guardó.
    fn save_lua_tab(&mut self, index: usize, now: f64) -> bool {
        let Some(document) = self.lua_tabs.get(index) else {
            return false;
        };
        let path = document.path.clone();
        let text = document.text.clone();
        let absolute = match &self.project {
            Some(project) => project.absolute(std::path::Path::new(&path)),
            None => std::path::PathBuf::from(&path),
        };
        match std::fs::write(&absolute, &text) {
            Ok(()) => {
                if let Some(document) = self.lua_tabs.get_mut(index) {
                    document.saved_text = text;
                }
                self.refresh_script_vars_for(&path);
                // Un guardado puede crear el archivo (se borró por fuera) o
                // simplemente mantenerlo al día en el Explorador.
                self.rescan_explorer();
                let name = crate::scripting::script_file_name(&path).unwrap_or(path.clone());
                self.status_notice = Some((
                    format!("{}: {name}", self.i18n.t(TextKey::Saved)),
                    now + 3.0,
                ));
                info!("editor de código: guardado {path}");
                true
            }
            Err(error) => {
                error!(
                    "editor de código: no se pudo guardar {}: {error}",
                    absolute.display()
                );
                self.status_notice = Some((format!("{path}: {error}"), now + 5.0));
                false
            }
        }
    }

    /// Re-detecta las variables públicas de `relative` y refresca la caché
    /// que leen todas las tarjetas Script del Inspector: los valores ya
    /// personalizados viven en la escena y no se tocan.
    fn refresh_script_vars_for(&mut self, relative: &str) {
        self.script_vars_cache.remove(relative);
        let detected = self.detect_script_vars(relative);
        if let Err(error) = &detected {
            warn!("script: no se pudieron releer las variables de {relative}: {error}");
        }
        self.script_vars_cache
            .insert(relative.to_string(), detected);
    }

    /// ¿La pestaña activa del área central es el editor de código de un
    /// archivo Lua? Con su TextEdit con el foco, Ctrl+S es del editor de
    /// código (lo consume `lua_editor`) y no del atajo global de escena.
    fn code_tab_focused(&self) -> bool {
        matches!(self.central_tab, CentralTab::Lua(_))
    }

    /// Pestaña de código activa: barra de herramientas, editor y guardado.
    fn lua_tab_panel(&mut self, ui: &mut egui::Ui, path: &str) {
        let Some(index) = self.lua_tabs.iter().position(|tab| tab.path == path) else {
            // La pestaña ya no existe: el centro vuelve al Viewport.
            self.central_tab = CentralTab::Viewport;
            return;
        };
        let i18n = self.i18n;
        let action = {
            let document = &mut self.lua_tabs[index];
            crate::code_editor::lua_editor(ui, document, i18n)
        };
        if action.save {
            let now = ui.ctx().input(|input| input.time);
            self.save_lua_tab(index, now);
        }
    }

    /// Crea `assets/scripts/<nombre>.lua` con la plantilla y devuelve su ruta
    /// relativa (barras `/`), o `None` con el aviso puesto en `script_notice`.
    fn create_script_file(&mut self, name: &str) -> Option<String> {
        let Some(project) = &self.project else {
            self.script_notice = Some(self.i18n.t(TextKey::ScriptNoProject).to_string());
            return None;
        };
        let Some(sanitized) = crate::project::sanitize_file_name(name) else {
            self.script_notice = Some(format!("nombre de script no válido: {name}"));
            return None;
        };
        let file_name = if sanitized.to_ascii_lowercase().ends_with(".lua") {
            sanitized
        } else {
            format!("{sanitized}.lua")
        };
        let relative = std::path::PathBuf::from("assets/scripts").join(&file_name);
        let absolute = project.absolute(&relative);
        if absolute.exists() {
            self.script_notice = Some(format!("{} ya existe", absolute.display()));
            return None;
        }
        if let Some(parent) = absolute.parent()
            && let Err(error) = std::fs::create_dir_all(parent)
        {
            self.script_notice = Some(format!("no se pudo crear {}: {error}", parent.display()));
            return None;
        }
        if let Err(error) = std::fs::write(&absolute, crate::scripting::SCRIPT_TEMPLATE) {
            self.script_notice = Some(format!(
                "no se pudo escribir {}: {error}",
                absolute.display()
            ));
            return None;
        }
        let relative_display = relative.to_string_lossy().replace('\\', "/");
        info!("script: creado {}", relative_display);
        self.script_notice = None;
        // El archivo nuevo aparece YA en el Explorador, sin esperar al
        // chequeo periódico.
        self.rescan_explorer();
        Some(relative_display)
    }

    /// Tarjetas del componente Script (múltiples por entidad): selector de
    /// archivo, crear/recargar, variables públicas y acciones por tarjeta.
    /// Devuelve un único `SetScripts` si una acción cambió la lista.
    fn script_sections(
        &mut self,
        ui: &mut egui::Ui,
        entity: gn_scene::Entity,
    ) -> Option<InspectorEdit> {
        let mut scripts = self.world.scripts_of(entity);
        if scripts.is_empty() {
            return None;
        }
        let i18n = self.i18n;
        let available = self
            .explorer_tree
            .as_ref()
            .map(|tree| tree.loadable_scripts())
            .unwrap_or_default();
        let mut edited = false;
        let mut card_action: Option<(usize, ScriptCardAction)> = None;

        for index in 0..scripts.len() {
            let path = scripts[index].path.clone();
            let title = crate::scripting::script_file_name(&path)
                .unwrap_or_else(|| i18n.t(TextKey::NoScript).to_string());
            ui.add_space(4.0);
            // Cabecera propia (no la de collapsible_section): ⋮ y ↻ viven
            // aquí, como pide el componente.
            egui::Frame::new()
                .fill(crate::theme::COMPONENT_HEADER_BG)
                .corner_radius(egui::CornerRadius::same(4))
                .inner_margin(egui::Margin::symmetric(4, 2))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        let (icon_rect, _) =
                            ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
                        ui.painter().rect_filled(
                            icon_rect.shrink(1.0),
                            egui::CornerRadius::same(2),
                            crate::theme::ACCENT_TEXT,
                        );
                        ui.label(
                            egui::RichText::new(title)
                                .strong()
                                .color(crate::theme::TEXT_NORMAL),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let (rect, response) = ui
                                .allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::click());
                            let color = if response.hovered() {
                                crate::theme::TEXT_NORMAL
                            } else {
                                crate::theme::TEXT_MUTED
                            };
                            for step in 0..3 {
                                ui.painter().circle_filled(
                                    egui::pos2(
                                        rect.center().x,
                                        rect.center().y - 4.0 + step as f32 * 4.0,
                                    ),
                                    1.3,
                                    color,
                                );
                            }
                            egui::Popup::menu(&response).show(|ui| {
                                if ui.button(i18n.t(TextKey::DuplicateEntity)).clicked() {
                                    card_action = Some((index, ScriptCardAction::Duplicate));
                                    ui.close();
                                }
                                if ui.button(i18n.t(TextKey::MoveUp)).clicked() {
                                    card_action = Some((index, ScriptCardAction::MoveUp));
                                    ui.close();
                                }
                                if ui.button(i18n.t(TextKey::MoveDown)).clicked() {
                                    card_action = Some((index, ScriptCardAction::MoveDown));
                                    ui.close();
                                }
                                ui.separator();
                                if ui.button(i18n.t(TextKey::Delete)).clicked() {
                                    card_action = Some((index, ScriptCardAction::Remove));
                                    ui.close();
                                }
                            });
                            let (rect, response) = ui
                                .allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::click());
                            let color = if response.hovered() {
                                crate::theme::TEXT_NORMAL
                            } else {
                                crate::theme::TEXT_MUTED
                            };
                            draw_reset_icon(ui.painter(), rect, color);
                            if response.on_hover_text(i18n.t(TextKey::Reload)).clicked() {
                                self.script_vars_cache.remove(&path);
                            }
                            // Abre el .lua asignado en una pestaña del área
                            // central (se aplica tras la pasada del panel).
                            let (rect, response) = ui
                                .allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::click());
                            let color = if response.hovered() {
                                crate::theme::TEXT_NORMAL
                            } else {
                                crate::theme::TEXT_MUTED
                            };
                            draw_code_icon(ui.painter(), rect, color);
                            if response.on_hover_text(i18n.t(TextKey::Edit)).clicked()
                                && !path.is_empty()
                            {
                                self.pending_open_script = Some(path.clone());
                            }
                        });
                    });
                });
            egui::Frame::new()
                .inner_margin(egui::Margin {
                    left: 10,
                    right: 6,
                    top: 4,
                    bottom: 6,
                })
                .show(ui, |ui| {
                    // Soltar un .lua del Explorador sobre la tarjeta.
                    let drop_rect = ui.available_rect_before_wrap();
                    let drop_response = ui.interact(
                        drop_rect,
                        ui.scope_id().with(("script_drop", entity, index)),
                        egui::Sense::hover(),
                    );
                    if let Some(payload) = drop_response.dnd_hover_payload::<std::path::PathBuf>() {
                        let valid = crate::project::is_lua_path(payload.as_path());
                        paint_drop_indicator(
                            ui.painter(),
                            drop_response.rect,
                            DropZone::Into,
                            !valid,
                        );
                        if !valid {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::NotAllowed);
                        }
                        if let Some(dropped) =
                            drop_response.dnd_release_payload::<std::path::PathBuf>()
                            && valid
                        {
                            let relative_path = crate::scripting::script_path_display(
                                dropped.as_path(),
                                self.project.as_ref().map(|project| project.root()),
                            );
                            self.script_vars_cache.remove(&path);
                            self.script_vars_cache.remove(&relative_path);
                            scripts[index].path = relative_path;
                            scripts[index].vars.clear();
                            edited = true;
                        }
                    }
                    // Selector de los .lua del proyecto.
                    let selected_text = crate::scripting::script_file_name(&path)
                        .unwrap_or_else(|| i18n.t(TextKey::NoScript).to_string());
                    egui::ComboBox::from_id_salt(("script_source", entity, index))
                        .selected_text(selected_text)
                        .show_ui(ui, |ui| {
                            if available.is_empty() {
                                ui.label(i18n.t(TextKey::NoScript));
                            }
                            for script in &available {
                                let display = script.to_string_lossy().replace('\\', "/");
                                let name = crate::scripting::script_file_name(&display)
                                    .unwrap_or_else(|| display.clone());
                                if ui
                                    .selectable_label(path == display, name)
                                    .on_hover_text(&display)
                                    .clicked()
                                    && path != display
                                {
                                    self.script_vars_cache.remove(&path);
                                    self.script_vars_cache.remove(&display);
                                    scripts[index].path = display;
                                    scripts[index].vars.clear();
                                    edited = true;
                                }
                            }
                        });
                    if ui
                        .button(format!("+ {}", i18n.t(TextKey::CreateScript)))
                        .clicked()
                    {
                        self.creating_script = Some(CreatingScript {
                            entity,
                            index,
                            name: String::new(),
                        });
                    }
                    if path.is_empty() {
                        return;
                    }
                    // Variables públicas del script (detectadas del fuente).
                    match self.script_vars_for(&path) {
                        Ok(vars) if vars.is_empty() => {}
                        Ok(vars) => {
                            ui.add_space(2.0);
                            ui.label(
                                egui::RichText::new(i18n.t(TextKey::ScriptVariables))
                                    .small()
                                    .color(crate::theme::TEXT_MUTED),
                            );
                            for var in vars {
                                let current = scripts[index]
                                    .vars
                                    .get(&var.name)
                                    .filter(|value| {
                                        std::mem::discriminant(*value)
                                            == std::mem::discriminant(&script_var_default(&var))
                                    })
                                    .cloned()
                                    .unwrap_or_else(|| script_var_default(&var));
                                ui.horizontal(|ui| {
                                    ui.label(&var.name);
                                    let mut ended = false;
                                    match (&var.default, current) {
                                        (
                                            gn_script::ScriptValue::Number(_),
                                            gn_scene::ScriptVarValue::Number(n),
                                        ) => {
                                            let mut value = n;
                                            let response = ui.add(
                                                egui::DragValue::new(&mut value)
                                                    .speed(0.1)
                                                    .update_while_editing(false),
                                            );
                                            if response.changed() {
                                                scripts[index].vars.insert(
                                                    var.name.clone(),
                                                    gn_scene::ScriptVarValue::Number(value),
                                                );
                                                self.apply_scripts_live(entity, &scripts);
                                            }
                                            ended =
                                                response.drag_stopped() || response.lost_focus();
                                        }
                                        (
                                            gn_script::ScriptValue::Boolean(_),
                                            gn_scene::ScriptVarValue::Boolean(b),
                                        ) => {
                                            let mut value = b;
                                            if toggle_switch(ui, &mut value, "").clicked() {
                                                scripts[index].vars.insert(
                                                    var.name.clone(),
                                                    gn_scene::ScriptVarValue::Boolean(value),
                                                );
                                                self.apply_scripts_live(entity, &scripts);
                                                ended = true;
                                            }
                                        }
                                        (
                                            gn_script::ScriptValue::String(_),
                                            gn_scene::ScriptVarValue::String(text),
                                        ) => {
                                            let mut value = text.clone();
                                            let response = ui.add(
                                                egui::TextEdit::singleline(&mut value)
                                                    .desired_width(
                                                        (ui.available_width() - 24.0).max(60.0),
                                                    ),
                                            );
                                            if response.changed() {
                                                scripts[index].vars.insert(
                                                    var.name.clone(),
                                                    gn_scene::ScriptVarValue::String(value),
                                                );
                                                self.apply_scripts_live(entity, &scripts);
                                            }
                                            ended = response.lost_focus();
                                        }
                                        _ => {}
                                    }
                                    if scripts[index].vars.contains_key(&var.name) {
                                        let (rect, response) = ui.allocate_exact_size(
                                            egui::vec2(16.0, 16.0),
                                            egui::Sense::click(),
                                        );
                                        let color = if response.hovered() {
                                            crate::theme::TEXT_NORMAL
                                        } else {
                                            crate::theme::TEXT_MUTED
                                        };
                                        draw_reset_icon(ui.painter(), rect, color);
                                        if response.on_hover_text(i18n.t(TextKey::Reset)).clicked()
                                        {
                                            scripts[index].vars.remove(&var.name);
                                            edited = true;
                                        }
                                    }
                                    if ended {
                                        self.finish_script_var_edit();
                                    }
                                });
                            }
                        }
                        Err(err) => {
                            ui.label(egui::RichText::new(err).color(crate::theme::ERROR_TEXT));
                        }
                    }
                });
        }
        if let Some((index, action)) = card_action
            && index < scripts.len()
        {
            match action {
                ScriptCardAction::Remove => {
                    scripts.remove(index);
                }
                ScriptCardAction::Duplicate => {
                    let copy = scripts[index].clone();
                    scripts.insert(index + 1, copy);
                }
                ScriptCardAction::MoveUp => {
                    if index > 0 {
                        scripts.swap(index, index - 1);
                    }
                }
                ScriptCardAction::MoveDown => {
                    if index + 1 < scripts.len() {
                        scripts.swap(index, index + 1);
                    }
                }
            }
            edited = true;
        }
        if let Some(notice) = self.script_notice.clone() {
            ui.add_space(2.0);
            ui.label(egui::RichText::new(notice).color(crate::theme::ERROR_TEXT));
        }
        self.creating_script_popup(ui, entity, &mut scripts, &mut edited);
        edited.then_some(InspectorEdit::SetScripts(scripts))
    }

    /// Popup de «Crear script»: pide el nombre, escribe el archivo en
    /// `assets/scripts/` y lo asigna a la tarjeta que lo pidió.
    fn creating_script_popup(
        &mut self,
        ui: &mut egui::Ui,
        entity: gn_scene::Entity,
        scripts: &mut Vec<gn_scene::ScriptEntry>,
        edited: &mut bool,
    ) {
        let Some(mut creating) = self.creating_script.take() else {
            return;
        };
        // La selección cambió con el popup abierto: se cancela (el índice
        // apuntaría a la tarjeta de otra entidad).
        if creating.entity != entity {
            return;
        }
        let i18n = self.i18n;
        let mut open = true;
        let mut confirm = false;
        let mut cancel = false;
        egui::Window::new(i18n.t(TextKey::CreateScript))
            .collapsible(false)
            .resizable(false)
            // Centrado en la pantalla del editor, no en una esquina.
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .open(&mut open)
            .show(ui.ctx(), |ui| {
                ui.label(i18n.t(TextKey::ScriptName));
                let response = ui.add(
                    egui::TextEdit::singleline(&mut creating.name)
                        .hint_text("script")
                        .desired_width(180.0),
                );
                if response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                    confirm = true;
                }
                ui.horizontal(|ui| {
                    if ui.button(i18n.t(TextKey::Create)).clicked() {
                        confirm = true;
                    }
                    if ui.button(i18n.t(TextKey::Cancel)).clicked() {
                        cancel = true;
                    }
                });
            });
        if confirm {
            if let Some(path) = self.create_script_file(&creating.name) {
                if let Some(entry) = scripts.get_mut(creating.index) {
                    entry.path = path;
                    entry.vars.clear();
                }
                *edited = true;
            }
        } else if open && !cancel {
            self.creating_script = Some(creating);
        }
    }

    /// Registra y aplica una foto nueva de componentes de la entidad (si
    /// cambió de verdad): un solo comando de historial.
    fn commit_components_change(
        &mut self,
        entity: gn_scene::Entity,
        before: crate::history::EntityComponents,
        after: crate::history::EntityComponents,
    ) -> bool {
        let Some(command) = crate::history::Command::set_components(
            self.stable_id_for(entity),
            before,
            after.clone(),
        ) else {
            return false;
        };
        after.apply(&mut self.world, entity);
        let changed = self.history.push(command);
        if changed {
            self.refresh_after_transform_edit(true);
            info!(
                "componentes: editados en {}",
                self.world.name_of(entity).unwrap_or_default()
            );
        }
        changed
    }

    /// Cambia la fuente de malla del componente Mesh (selector o soltando
    /// un modelo): resuelve el handle con la caché por ruta y lo registra
    /// como un comando del historial. Un modelo que no se puede cargar no
    /// cambia nada (el error se registra).
    fn apply_mesh_source_change(
        &mut self,
        entity: gn_scene::Entity,
        source: gn_scene::MeshSource,
    ) -> Result<bool, crate::inspector::EditError> {
        let before = crate::history::EntityComponents::of(&self.world, entity);
        let mut after = before.clone();
        after.mesh = match &source {
            gn_scene::MeshSource::Unassigned => None,
            gn_scene::MeshSource::Model(path) => match self.model_mesh_handle(path) {
                Ok(mesh) => self
                    .renderer
                    .as_ref()
                    .map(|renderer| gn_scene::MeshRenderer {
                        mesh,
                        material: renderer.default_material(),
                    }),
                Err(err) => {
                    error!("inspector: {err}");
                    return Ok(false);
                }
            },
            primitive => match CreateKind::from_mesh_source(primitive) {
                Some(kind) => match self.mesh_handle_for_kind(kind) {
                    Ok(mesh) => self
                        .renderer
                        .as_ref()
                        .map(|renderer| gn_scene::MeshRenderer {
                            mesh,
                            material: renderer.default_material(),
                        }),
                    Err(err) => {
                        error!("inspector: no se pudo asignar la malla: {err}");
                        return Ok(false);
                    }
                },
                None => return Ok(false),
            },
        };
        after.mesh_source = Some(source);
        // Si ya tenía textura, la malla nueva conserva su material.
        if let Some(texture) = &after.texture
            && let Some(path) = texture.path()
        {
            match self.texture_material(path) {
                Ok(material) => {
                    if let Some(mesh) = &mut after.mesh {
                        mesh.material = material;
                    }
                }
                Err(err) => error!("inspector: {err}"),
            }
        }
        Ok(self.commit_components_change(entity, before, after))
    }

    /// ¿La edición local debe conservar la global de los hijos? Solo en el
    /// espacio Local y con hijos: «mover solo él».
    fn local_edit_keeps_children(&self, entity: gn_scene::Entity) -> bool {
        self.transform_space == TransformSpace::Local && !self.world.children(entity).is_empty()
    }

    /// Aplica una edición local conservando la GLOBAL anclada de los hijos
    /// («solo él»). Devuelve si el padre cambió.
    fn apply_local_keeping_children(
        &mut self,
        entity: gn_scene::Entity,
        target: gn_scene::Transform,
    ) -> Result<bool, crate::inspector::EditError> {
        // Ancla: si no hay una interacción en curso que la haya fijado, se
        // toma la primera vez y se reutiliza (no se acumula el error).
        if self.inspector_children_global.is_empty() && !self.world.children(entity).is_empty() {
            self.inspector_children_global = self
                .world
                .children(entity)
                .into_iter()
                .filter_map(|child| {
                    self.world
                        .global_transform_of(child)
                        .map(|global| (child, global))
                })
                .collect();
        }
        let before = self.world.transform_of(entity);
        crate::inspector::set_local_transform_keeping_globals(
            &mut self.world,
            entity,
            target,
            &mut self.inspector_children_global,
        )?;
        Ok(self.world.transform_of(entity) != before)
    }

    /// Aplica una edición de posición del Inspector (etapa 3).
    fn apply_position_edit(
        &mut self,
        entity: gn_scene::Entity,
        axis: usize,
        value: f32,
    ) -> Result<bool, crate::inspector::EditError> {
        let changed = if self.local_edit_keeps_children(entity) {
            let mut target = self
                .world
                .transform_of(entity)
                .ok_or(crate::inspector::EditError::StaleEntity)?;
            match axis {
                0 => target.translation.x = value,
                1 => target.translation.y = value,
                2 => target.translation.z = value,
                _ => return Err(crate::inspector::EditError::InvalidAxis(axis)),
            }
            self.apply_local_keeping_children(entity, target)?
        } else {
            crate::inspector::set_position(&mut self.world, entity, axis, value)?
        };
        if changed {
            let affected = self.draws_in_texture(entity);
            self.refresh_after_transform_edit(affected);
        }
        Ok(changed)
    }

    /// Aplica un objetivo de posición global del gizmo de Mover (5c): la
    /// misma operación pura con refresco que las ediciones del Inspector.
    fn apply_global_position_edit(
        &mut self,
        entity: gn_scene::Entity,
        target: gn_math::Vec3,
    ) -> Result<bool, crate::inspector::EditError> {
        let changed = crate::inspector::set_global_position(&mut self.world, entity, target)?;
        if changed {
            let affected = self.draws_in_texture(entity);
            self.refresh_after_transform_edit(affected);
        }
        Ok(changed)
    }

    /// Aplica el objetivo del gizmo conservando la global de los hijos
    /// directos cuando el espacio es Local («solo él»): captura sus
    /// globales, mueve al padre y reescribe el local de los hijos.
    fn apply_gizmo_target(
        &mut self,
        entity: gn_scene::Entity,
        apply: impl FnOnce(&mut Self) -> Result<bool, crate::inspector::EditError>,
    ) -> Result<bool, crate::inspector::EditError> {
        let keep = self.transform_space == TransformSpace::Local
            && !self.world.children(entity).is_empty();
        if !keep {
            return apply(self);
        }
        // Ancla: la primera llamada del arrastre la fija con las globales de
        // ese momento; las siguientes reutilizan la misma para no acumular
        // el error de descomposición.
        if self.gizmo_children_global.is_empty() {
            self.gizmo_children_global = self
                .world
                .children(entity)
                .into_iter()
                .filter_map(|child| {
                    self.world
                        .global_transform_of(child)
                        .map(|global| (child, global))
                })
                .collect();
        }
        let changed = apply(self)?;
        let current = self
            .world
            .transform_of(entity)
            .ok_or(crate::inspector::EditError::StaleEntity)?;
        crate::inspector::set_local_transform_keeping_globals(
            &mut self.world,
            entity,
            current,
            &mut self.gizmo_children_global,
        )?;
        // La aplicación del gizmo ya refrescó con el estado intermedio
        // (padre movido, hijos aún no compensados): sin este segundo
        // refresco el hijo se dibujaría un frame desplazado y volvería
        // (el parpadeo reportado).
        self.refresh_after_transform_edit(true);
        Ok(changed)
    }

    /// Vista del gizmo para el rect actual del Viewport (5c).
    fn gizmo_view(&self, rect: egui::Rect) -> crate::gizmo::GizmoView {
        crate::gizmo::GizmoView::from_camera(
            &self.camera,
            gn_math::Vec2::new(rect.min.x, rect.min.y),
            gn_math::Vec2::new(rect.width(), rect.height()),
            gn_rhi::FOV_Y,
        )
    }

    /// Origen global del gizmo para la selección actual (5c, 5e): las
    /// entidades con algo visible en el mundo 3D —malla, luz direccional
    /// o cámara— y con posición en sus propiedades del Transform.
    /// La luz tiene gizmo de Mover y Rotar anclado en su posición
    /// global; el de Escalar lo descarta `gizmo_scale_segments` por sus
    /// propiedades (igual que la cámara). Una entidad vacía (sin malla,
    /// luz ni cámara) sigue sin gizmo.
    fn gizmo_origin(&self) -> Option<gn_scene::Entity> {
        // En Modo Play no hay gizmo de transformación: el Viewport es de
        // inspección de la copia efímera.
        if self.play.is_some() {
            return None;
        }
        let entity = self.selection.selected()?;
        if self.world.mesh_renderer_of(entity).is_none()
            && self.world.directional_light_of(entity).is_none()
            && self.world.camera_of(entity).is_none()
        {
            return None;
        }
        if !self.world.transform_properties(entity)?.position {
            return None;
        }
        crate::inspector::global_position_of(&self.world, entity)?;
        Some(entity)
    }

    /// ¿Puede usarse la herramienta Escalar con la selección actual
    /// (5e)? Sin selección, sí (queda preseleccionada para la próxima
    /// malla); con una entidad cuyas propiedades no incluyen escala
    /// (la luz), no: el botón se deshabilita y R no cambia nada. Al
    /// volver a seleccionar una malla, Escalar funciona como siempre.
    fn scale_tool_allowed(&self) -> bool {
        match self.selection.selected() {
            None => true,
            Some(entity) => self
                .world
                .transform_properties(entity)
                .is_none_or(|props| props.scale),
        }
    }

    /// Mundo que se está inspeccionando: la copia efímera del Modo Play si
    /// está activo, o el mundo del editor.
    fn inspected_world(&self) -> &gn_scene::World {
        self.play.as_ref().map_or(&self.world, |play| &play.world)
    }

    /// Marcadores en pantalla de las luces del mundo para esta vista
    /// (5e): uno por entidad con `DirectionalLight`, siguiendo su
    /// posición y dirección globales.
    fn light_markers(
        &self,
        view: &crate::gizmo::GizmoView,
    ) -> Vec<(gn_scene::Entity, crate::gizmo::LightMarker)> {
        crate::gizmo::light_markers(self.inspected_world(), view)
    }

    /// Segmentos del gizmo de Mover en pantalla para la selección actual.
    fn gizmo_segments(&self, view: &crate::gizmo::GizmoView) -> Vec<crate::gizmo::AxisSegment> {
        if self.tool != crate::gizmo::GizmoTool::Move {
            return Vec::new();
        }
        let Some(entity) = self.gizmo_origin() else {
            return Vec::new();
        };
        let Some(origin) = crate::inspector::global_position_of(&self.world, entity) else {
            return Vec::new();
        };
        view.segments(origin)
    }

    /// Anillos del gizmo de Rotar en pantalla para la selección actual (5c etapa 2).
    fn gizmo_rings(&self, view: &crate::gizmo::GizmoView) -> Vec<crate::gizmo::RingSegment> {
        if self.tool != crate::gizmo::GizmoTool::Rotate {
            return Vec::new();
        }
        let Some(entity) = self.gizmo_origin() else {
            return Vec::new();
        };
        let Some(origin) = crate::inspector::global_position_of(&self.world, entity) else {
            return Vec::new();
        };
        view.ring_segments(origin)
    }

    /// Aplica una orientación global del gizmo de Rotar (5c etapa 2): la
    /// misma operación pura con refresco que las ediciones del Inspector.
    fn apply_global_rotation_edit(
        &mut self,
        entity: gn_scene::Entity,
        global_rotation: gn_math::Quat,
    ) -> Result<bool, crate::inspector::EditError> {
        let changed =
            crate::inspector::set_global_rotation(&mut self.world, entity, global_rotation)?;
        if changed {
            let affected = self.rotation_affects_texture(entity);
            self.refresh_after_transform_edit(affected);
        }
        Ok(changed)
    }

    /// Segmentos de las manijas de Escalar (5c etapa 3): a lo largo de
    /// los ejes **locales** de la entidad embebidos en su global (la
    /// escala es una propiedad local; escalar un eje global de un objeto
    /// rotado sería cizalladura, no representable en su Transform, D99).
    fn gizmo_scale_segments(
        &self,
        view: &crate::gizmo::GizmoView,
    ) -> Vec<crate::gizmo::AxisSegment> {
        if self.tool != crate::gizmo::GizmoTool::Scale {
            return Vec::new();
        }
        let Some(entity) = self.gizmo_origin() else {
            return Vec::new();
        };
        // 5e: sin escala en sus propiedades (la luz) no hay manijas,
        // aunque la herramienta activa sea Escalar.
        if !self
            .world
            .transform_properties(entity)
            .is_some_and(|props| props.scale)
        {
            return Vec::new();
        }
        let Some(origin) = crate::inspector::global_position_of(&self.world, entity) else {
            return Vec::new();
        };
        let Some(axes) = crate::gizmo::local_axes_global(&self.world, entity) else {
            return Vec::new();
        };
        view.segments_along(origin, axes)
    }

    /// Aplica una escala completa del gizmo de Escalar (5c etapa 3): la
    /// operación pura atómica con el mismo refresco que el Inspector.
    fn apply_scale_components_edit(
        &mut self,
        entity: gn_scene::Entity,
        scales: [f32; 3],
    ) -> Result<bool, crate::inspector::EditError> {
        let changed = crate::inspector::set_scale_components(&mut self.world, entity, scales)?;
        if changed {
            let affected = self.draws_in_texture(entity);
            self.refresh_after_transform_edit(affected);
        }
        Ok(changed)
    }

    /// Aplica una edición de rotación (grados) del Inspector (5b).
    fn apply_rotation_edit(
        &mut self,
        entity: gn_scene::Entity,
        axis: usize,
        degrees: f32,
    ) -> Result<bool, crate::inspector::EditError> {
        let changed = if self.local_edit_keeps_children(entity) {
            if axis > 2 {
                return Err(crate::inspector::EditError::InvalidAxis(axis));
            }
            let mut target = self
                .world
                .transform_of(entity)
                .ok_or(crate::inspector::EditError::StaleEntity)?;
            let mut angles = crate::inspector::quat_to_degrees(target.rotation);
            angles[axis] = if axis == 0 {
                degrees.clamp(-90.0, 90.0)
            } else {
                degrees
            };
            target.rotation = crate::inspector::quat_from_degrees(angles);
            self.apply_local_keeping_children(entity, target)?
        } else {
            crate::inspector::set_rotation_degrees(&mut self.world, entity, axis, degrees)?
        };
        if changed {
            let affected = self.rotation_affects_texture(entity);
            self.refresh_after_transform_edit(affected);
        }
        Ok(changed)
    }

    /// Aplica una edición de escala del Inspector (5b).
    fn apply_scale_edit(
        &mut self,
        entity: gn_scene::Entity,
        axis: usize,
        value: f32,
    ) -> Result<bool, crate::inspector::EditError> {
        let changed = if self.local_edit_keeps_children(entity) {
            if !value.is_finite() || value <= 0.0 {
                return Err(crate::inspector::EditError::InvalidValue(value));
            }
            let mut target = self
                .world
                .transform_of(entity)
                .ok_or(crate::inspector::EditError::StaleEntity)?;
            match axis {
                0 => target.scale.x = value,
                1 => target.scale.y = value,
                2 => target.scale.z = value,
                _ => return Err(crate::inspector::EditError::InvalidAxis(axis)),
            }
            self.apply_local_keeping_children(entity, target)?
        } else {
            crate::inspector::set_scale(&mut self.world, entity, axis, value)?
        };
        if changed {
            let affected = self.draws_in_texture(entity);
            self.refresh_after_transform_edit(affected);
        }
        Ok(changed)
    }

    /// Aplica un Transform local completo (edición en el espacio
    /// Global del Inspector: el valor global pedido ya se convirtió).
    fn apply_transform_edit(
        &mut self,
        entity: gn_scene::Entity,
        transform: gn_scene::Transform,
    ) -> Result<bool, crate::inspector::EditError> {
        let changed = crate::inspector::set_local_transform(&mut self.world, entity, transform)?;
        if changed {
            let affected = self.draws_in_texture(entity);
            self.refresh_after_transform_edit(affected);
        }
        Ok(changed)
    }

    /// Limpia la matriz padre-inversa de `entity` dobándola en su local con
    /// la mejor aproximación TRS, como UN comando del historial.
    fn apply_clear_parent_inverse(
        &mut self,
        entity: gn_scene::Entity,
    ) -> Result<bool, crate::inspector::EditError> {
        let Some(before_inverse) = self.world.parent_inverse_of(entity) else {
            return Ok(false);
        };
        let before = self
            .world
            .transform_of(entity)
            .ok_or(crate::inspector::EditError::StaleEntity)?;
        let global = self
            .world
            .global_transform_of(entity)
            .ok_or(crate::inspector::EditError::StaleEntity)?;
        let parent_global = self
            .world
            .parent_of(entity)
            .and_then(|parent| self.world.global_transform_of(parent))
            .unwrap_or(gn_math::Mat4::IDENTITY);
        let (scale, rotation, translation) =
            (parent_global.inverse() * global).to_scale_rotation_translation();
        let after = gn_scene::Transform {
            translation,
            rotation,
            scale,
        };
        let id = self.registry.id_for(entity);
        let Some(command) = crate::history::Command::set_parent_inverse(
            id,
            Some(before_inverse),
            None,
            before,
            after,
        ) else {
            return Ok(false);
        };
        match self
            .history
            .execute(&mut self.world, &mut self.registry, command)
        {
            Ok(Some(_)) => {
                self.refresh_after_transform_edit(true);
                Ok(true)
            }
            Ok(None) => Ok(false),
            Err(err) => {
                error!("inspector: no se pudo limpiar la matriz inversa: {err}");
                Ok(false)
            }
        }
    }

    /// Edición de un campo del Transform en el espacio Global: convierte
    /// el valor global pedido al Transform local equivalente (la
    /// selección actual es la entidad editada).
    fn global_edit(&self, row: TextKey, axis: usize, value: f32) -> Option<InspectorEdit> {
        let entity = self.selection.selected()?;
        let result = match row {
            TextKey::Position => {
                crate::inspector::local_for_global_position(&self.world, entity, axis, value)
            }
            TextKey::Rotation => {
                crate::inspector::local_for_global_rotation(&self.world, entity, axis, value)
            }
            TextKey::Scale => {
                crate::inspector::local_for_global_scale(&self.world, entity, axis, value)
            }
            _ => return None,
        };
        match result {
            Ok(local) => Some(InspectorEdit::Transform(local)),
            Err(err) => {
                error!("inspector: no se pudo editar en Global: {err}");
                None
            }
        }
    }

    /// Restablece el Transform del Inspector (5b): solo lo mostrado
    /// (5e: en una luz no toca la escala, que ni se pinta).
    fn apply_reset_transform(
        &mut self,
        entity: gn_scene::Entity,
    ) -> Result<bool, crate::inspector::EditError> {
        let changed = crate::inspector::reset_transform_shown(&mut self.world, entity)?;
        if changed {
            let affected = self.rotation_affects_texture(entity);
            self.refresh_after_transform_edit(affected);
        }
        Ok(changed)
    }

    /// Ítems de picking cacheados (D87): se construyen una vez y se
    /// reutilizan en cada click y en cada composición del contorno.
    fn pick_items_cached<'a>(
        world: &World,
        cache: &'a mut Option<Vec<PickItem>>,
    ) -> &'a [PickItem] {
        if cache.is_none() {
            *cache = Some(pick_items(world));
        }
        cache.as_deref().unwrap_or(&[])
    }

    /// Resuelve un click en el Viewport con el pass de picking (D84) y
    /// actualiza la selección. Click en el fondo deselecciona.
    fn pick_at(&mut self, ctx: &egui::Context, rect: egui::Rect, pos: egui::Pos2) {
        // En Modo Play el Viewport es solo inspección: no se selecciona.
        if self.play.is_some() {
            return;
        }
        let (width, height) = self.viewport_size;
        if width == 0 || height == 0 {
            return;
        }
        let Some((px, py)) = click_pixel(
            (rect.min.x, rect.min.y),
            (rect.width(), rect.height()),
            ctx.pixels_per_point(),
            (pos.x, pos.y),
            (width, height),
        ) else {
            return;
        };
        let items: &[PickItem] = Self::pick_items_cached(&self.world, &mut self.pick_items_cache);
        if items.is_empty() {
            self.selection.select(None);
            self.viewport_dirty = true;
            return;
        }
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };
        match renderer.render_picking(width, height, &self.camera, items) {
            Ok(image) => {
                let index = ((py * image.width + px) * 4) as usize;
                let rgb = [
                    image.rgba[index],
                    image.rgba[index + 1],
                    image.rgba[index + 2],
                ];
                let entity = entity_at_color(rgb, &self.world.entities());
                self.selection.select(entity);
                // D86: la selección (y su contorno) debe verse en el acto:
                // se repinta el viewport en este mismo frame y vuelve a
                // reposar.
                self.viewport_dirty = true;
                match entity {
                    Some(entity) => {
                        info!(
                            "selección: {} en ({}, {})",
                            self.world.name_of(entity).unwrap_or_default(),
                            px,
                            py
                        );
                    }
                    None => info!("selección: ninguna en ({}, {})", px, py),
                }
            }
            Err(err) => {
                error!("viewport: el picking falló: {err}");
            }
        }
    }

    /// Re-renderiza el viewport a píxeles y actualiza la textura de egui.
    /// Sin cambios no se llama: el editor no repinta una imagen quieta.
    /// Sube la imagen renderizada a la textura de egui del área central
    /// (compartida por el Viewport y la vista de cámara).
    fn set_viewport_image(
        &mut self,
        ctx: &egui::Context,
        width: u32,
        height: u32,
        image: &gn_rhi::CapturedImage,
    ) {
        let color = egui::ColorImage::from_rgba_unmultiplied(
            [width as usize, height as usize],
            &image.rgba,
        );
        if texture_recreate_needed(self.texture_size, (width, height)) {
            self.viewport_texture =
                Some(ctx.load_texture("viewport", color, egui::TextureOptions::LINEAR));
            self.texture_size = (width, height);
            debug!("viewport: textura recreada {}x{}", width, height);
        } else if let Some(texture) = &mut self.viewport_texture {
            texture.set(color, egui::TextureOptions::LINEAR);
        }
        self.viewport_size = (width, height);
        self.viewport_renders += 1;
    }

    /// Vista previa de la cámara activa: escena limpia (sin rejilla, ejes
    /// ni contorno), con su Transform y su proyección. Sin cámara activa
    /// no se toca Vulkan.
    fn render_camera_preview(&mut self, ctx: &egui::Context, width: u32, height: u32) {
        let Some(entity) = self.world.active_camera() else {
            return;
        };
        let (Some(camera), Some(global)) = (
            self.world.camera_of(entity),
            self.world.global_transform_of(entity),
        ) else {
            return;
        };
        let aspect = width as f32 / height.max(1) as f32;
        let (view, projection) = camera.view_and_projection(&global, aspect);
        let eye = global.to_scale_rotation_translation().2;
        let lights = directional_lights_for_renderer(&self.world);
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };
        renderer.set_lights(&lights, 0.15);
        match renderer.render_offscreen_from_matrices(
            width,
            height,
            view,
            projection,
            eye,
            &self.draw_items,
        ) {
            Ok(image) => self.set_viewport_image(ctx, width, height, &image),
            Err(err) => error!("vista de cámara: no se pudo renderizar: {err}"),
        }
    }

    /// Pestaña Cámara: la textura de la vista previa o el aviso centrado
    /// si no hay cámara activa. Sin gizmos, herramientas ni navegación.
    fn camera_preview_panel(&mut self, ui: &mut egui::Ui) {
        let rect = ui.available_rect_before_wrap();
        if self.inspected_world().active_camera().is_none() {
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                self.i18n.t(TextKey::NoActiveCamera),
                egui::FontId::proportional(14.0),
                crate::theme::TEXT_MUTED,
            );
            return;
        }
        let pixels_per_point = ui.ctx().pixels_per_point();
        let width = ((rect.width() * pixels_per_point) as u32).clamp(1, 4096);
        let height = ((rect.height() * pixels_per_point) as u32).clamp(1, 4096);
        // Se re-renderiza en cada frame con actividad: así nunca se queda
        // una imagen vieja tras editar la cámara o la escena.
        if self.play.is_some() {
            self.render_play_view(ui.ctx(), width, height);
        } else {
            self.render_camera_preview(ui.ctx(), width, height);
        }
        if let Some(texture) = &self.viewport_texture {
            let uv = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::Pos2::new(1.0, 1.0));
            ui.painter()
                .image(texture.id(), rect, uv, crate::theme::TEXTURE_TINT);
        }
    }

    /// Render limpio del mundo efímero desde su cámara activa (sin
    /// rejilla, ejes, gizmos ni contornos). Comparte las cachés del editor,
    /// así que arrancar el Modo Play no duplica memoria de video.
    fn render_play_view(&mut self, ctx: &egui::Context, width: u32, height: u32) {
        let Some(play) = &self.play else {
            return;
        };
        let Some(entity) = play.world.active_camera() else {
            return;
        };
        let (Some(camera), Some(global)) = (
            play.world.camera_of(entity),
            play.world.global_transform_of(entity),
        ) else {
            return;
        };
        let aspect = width as f32 / height.max(1) as f32;
        let (view, projection) = camera.view_and_projection(&global, aspect);
        let eye = global.to_scale_rotation_translation().2;
        let lights = directional_lights_for_renderer(&play.world);
        let draw_items: Vec<DrawItem> = play
            .world
            .instances()
            .into_iter()
            .map(|(model, mesh, material)| DrawItem {
                mesh,
                material,
                model,
            })
            .collect();
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };
        renderer.set_lights(&lights, 0.15);
        match renderer.render_offscreen_from_matrices(
            width,
            height,
            view,
            projection,
            eye,
            &draw_items,
        ) {
            Ok(image) => self.set_viewport_image(ctx, width, height, &image),
            Err(err) => error!("play: no se pudo renderizar: {err}"),
        }
    }

    fn render_viewport(&mut self, ctx: &egui::Context, width: u32, height: u32) {
        // Con el Modo Play activo la pestaña Viewport inspecciona la COPIA
        // efímera desde la cámara libre (solo lectura): nunca el mundo del
        // editor, que está congelado.
        let playing = self.play.is_some();
        let lights = directional_lights_for_renderer(self.inspected_world());
        let snapshot_items: Vec<DrawItem>;
        let draw_items: &[DrawItem] = if let Some(play) = &self.play {
            snapshot_items = play
                .world
                .instances()
                .into_iter()
                .map(|(model, mesh, material)| DrawItem {
                    mesh,
                    material,
                    model,
                })
                .collect();
            &snapshot_items
        } else {
            &self.draw_items
        };
        let items: &[PickItem] = if playing {
            &[]
        } else {
            Self::pick_items_cached(&self.world, &mut self.pick_items_cache)
        };
        let outline = if playing {
            None
        } else {
            crate::outline::outline_spec(&self.world, self.selection, items)
        };
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };
        renderer.set_lights(&lights, 0.15);
        match renderer.render_offscreen_with_outline(
            width,
            height,
            &self.camera,
            draw_items,
            outline,
        ) {
            Ok(image) => {
                self.set_viewport_image(ctx, width, height, &image);
                self.viewport_dirty = false;
                debug!(
                    "viewport: render {} {}x{}",
                    self.viewport_renders, width, height
                );
            }
            Err(err) => {
                error!("viewport: no se pudo renderizar la escena: {err}");
            }
        }
    }
    /// Panel central del Viewport (5c): extraído de `ui()` para poder
    /// probarlo headless con eventos sintéticos por la ruta real de la UI
    /// (el gizmo se integra aquí: botones de herramienta, hover, arrastre).
    fn viewport_panel(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        // Pestañas del área central (estilo navegador): Viewport libre o
        // vista previa de la cámara de la escena. A la derecha, el
        // engranaje con los ajustes del área (popover modular).
        let mut persist_colliders = false;
        ui.horizontal(|ui| {
            for (tab, key) in [
                (CentralTab::Viewport, TextKey::Viewport),
                (CentralTab::Camera, TextKey::DemoCamera),
            ] {
                if central_tab(ui, self.i18n.t(key), self.central_tab == tab).clicked()
                    && self.central_tab != tab
                {
                    self.central_tab = tab;
                    // El contenido cambia: repintar la textura.
                    self.viewport_dirty = true;
                    ui.ctx().request_repaint();
                }
            }
            // Pestañas de código Lua abiertas: nombre, • si hay cambios sin
            // guardar y × para cerrarlas. Se pueden tener varias a la vez.
            let mut select: Option<String> = None;
            let mut close: Option<String> = None;
            for document in &self.lua_tabs {
                let selected = matches!(
                    &self.central_tab,
                    CentralTab::Lua(active) if *active == document.path
                );
                let (clicked, close_clicked) =
                    lua_tab(ui, &document.file_name(), document.is_modified(), selected);
                if clicked && !selected {
                    select = Some(document.path.clone());
                }
                if close_clicked {
                    close = Some(document.path.clone());
                }
            }
            if let Some(path) = select {
                self.central_tab = CentralTab::Lua(path);
                self.viewport_dirty = true;
                ui.ctx().request_repaint();
            }
            if let Some(path) = close {
                self.request_close_lua_tab(&path);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let i18n = self.i18n;
                let gear = gear_button(ui).on_hover_text(i18n.t(TextKey::ViewportSettings));
                let frame = egui::Frame::new()
                    .fill(crate::theme::SURFACE_BG)
                    .stroke(egui::Stroke::new(1.0, crate::theme::SURFACE_BORDER))
                    .corner_radius(egui::CornerRadius::same(6))
                    .inner_margin(egui::Margin::same(10));
                let mut show = self.show_colliders;
                let mut toggled = false;
                egui::Popup::menu(&gear).frame(frame).show(|ui| {
                    ui.set_width(200.0);
                    ui.label(
                        egui::RichText::new(i18n.t(TextKey::SectionSceneViewport).to_uppercase())
                            .small()
                            .color(crate::theme::TEXT_MUTED),
                    );
                    ui.add_space(6.0);
                    // Opciones del área: por ahora, el contorno de colisiones.
                    // Las siguientes se añaden aquí como filas del mismo menú.
                    toggled = settings_toggle_row(ui, &mut show, i18n.t(TextKey::ShowColliders))
                        .clicked();
                });
                if toggled {
                    self.show_colliders = show;
                    persist_colliders = true;
                }
            });
        });
        // Aviso al cerrar una pestaña de código con cambios sin guardar:
        // guardar y cerrar, descartar o cancelar el cierre.
        if let Some(path) = self.pending_lua_close.clone() {
            let i18n = self.i18n;
            let mut save_and_close = false;
            let mut discard = false;
            let mut cancel = false;
            egui::Window::new(i18n.t(TextKey::UnsavedChanges))
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .show(ui.ctx(), |ui| {
                    ui.label(format!("{}: {path}", i18n.t(TextKey::UnsavedChanges)));
                    ui.horizontal(|ui| {
                        if ui.button(i18n.t(TextKey::Save)).clicked() {
                            save_and_close = true;
                        }
                        if ui.button(i18n.t(TextKey::Discard)).clicked() {
                            discard = true;
                        }
                        if ui.button(i18n.t(TextKey::Cancel)).clicked() {
                            cancel = true;
                        }
                    });
                });
            if save_and_close || discard || cancel {
                self.pending_lua_close = None;
                let mut close = discard;
                if save_and_close {
                    let now = ui.ctx().input(|input| input.time);
                    if let Some(index) = self.lua_tabs.iter().position(|tab| tab.path == path) {
                        // Solo se cierra si el guardado salió bien: si falla,
                        // la pestaña sigue abierta con sus cambios.
                        close = self.save_lua_tab(index, now);
                    }
                }
                if close {
                    self.close_lua_tab(&path);
                }
            }
        }
        // La elección se guarda en el manifiesto del proyecto abierto (sin
        // proyecto vive solo en memoria, con el valor por defecto al arrancar).
        if persist_colliders {
            match &mut self.project {
                Some(project) => {
                    if let Err(err) = project.set_show_colliders(self.show_colliders) {
                        error!("proyecto: no se pudo guardar la opción de colisiones: {err}");
                    }
                }
                None => debug!("opción de colisiones sin proyecto: solo en memoria"),
            }
        }
        if self.central_tab == CentralTab::Camera {
            self.camera_preview_panel(ui);
            return;
        }
        if let CentralTab::Lua(path) = self.central_tab.clone() {
            self.lua_tab_panel(ui, &path);
            return;
        }
        // 5c: selector de herramienta del gizmo (también W/E/R si el
        // Viewport tiene el foco). Sus textos salen de gn-i18n. 5e:
        // con una luz seleccionada, Escalar se deshabilita (una luz no
        // tiene tamaño) con su aviso por gn-i18n; R hace lo mismo abajo.
        let scale_allowed = self.scale_tool_allowed();
        // Revisión de interfaz: los botones de herramienta viven DENTRO
        // del Viewport (esquina superior izquierda, en vertical) y se
        // pintan al final; el Viewport usa todo el alto de antes de la
        // fila de herramientas.
        let rect = ui.available_rect_before_wrap();
        self.viewport_rect = Some(rect);
        let tools_rect = egui::Rect::from_min_size(
            rect.min + egui::vec2(8.0, 8.0),
            egui::vec2(30.0, 3.0 * 26.0 + 2.0 * 4.0),
        );
        // Pestañas Global/Local justo debajo de las herramientas, asomando
        // 12 pt por el borde izquierdo del Viewport.
        let tabs_rect = egui::Rect::from_min_size(
            egui::pos2(rect.left() - 12.0, tools_rect.bottom() + 8.0),
            egui::vec2(56.0, 2.0 * 20.0 + 4.0),
        );

        let (
            keys,
            pressed_keys,
            pressed_history_keys,
            ctrl_down,
            right_down,
            right_pressed,
            delta,
            pointer_pos,
            primary_pressed,
            primary_released,
            dt,
        ) = ctx.input(|input| {
            let mut keys = Vec::new();
            let mut pressed_keys = Vec::new();
            // 5g: pulsaciones con sus modificadores, para decidir el
            // atajo de historial (la decisión pura es
            // `history::shortcut_for`).
            let mut pressed_history_keys = Vec::new();
            let mut mouse_moved = (0.0f32, 0.0f32);
            for event in &input.events {
                match event {
                    egui::Event::Key {
                        key,
                        physical_key,
                        pressed,
                        repeat,
                        modifiers,
                    } => {
                        let key = physical_key.unwrap_or(*key);
                        if *pressed && !*repeat {
                            pressed_keys.push(key);
                            pressed_history_keys.push((key, *modifiers));
                        }
                        if let Some(code) = winit_code(key) {
                            keys.push(KeyEvent {
                                code,
                                pressed: *pressed,
                                repeat: *repeat,
                                synthetic: false,
                            });
                        }
                    }
                    egui::Event::MouseMoved(delta) => {
                        mouse_moved.0 += delta.x;
                        mouse_moved.1 += delta.y;
                    }
                    _ => {}
                }
            }
            let pointer_delta = input.pointer.delta();
            let delta = choose_delta(mouse_moved, (pointer_delta.x, pointer_delta.y));
            (
                keys,
                pressed_keys,
                pressed_history_keys,
                input.modifiers.ctrl,
                input.pointer.secondary_down(),
                input.pointer.button_pressed(egui::PointerButton::Secondary),
                delta,
                input.pointer.latest_pos(),
                input.pointer.button_pressed(egui::PointerButton::Primary),
                input.pointer.button_released(egui::PointerButton::Primary),
                input.predicted_dt,
            )
        });
        let pointer_over_viewport = pointer_pos.is_some_and(|pos| rect.contains(pos));
        // El cluster de herramientas y las pestañas van DENTRO del
        // Viewport: su click es del botón, no del picking ni del gizmo
        // de debajo.
        let pointer_over_tools =
            pointer_pos.is_some_and(|pos| tools_rect.contains(pos) || tabs_rect.contains(pos));
        // Un popup o menú por encima del Viewport (p. ej. el selector de
        // color de la luz) se queda con el click: no se selecciona ni se
        // agarra el gizmo de lo que hay debajo, aunque el popup lo tape.
        let pointer_on_other_layer = pointer_pos
            .and_then(|pos| ctx.layer_id_at(pos))
            .is_some_and(|layer| layer != ui.layer_id());
        // 5c: W/E/R cambian la herramienta solo con el puntero sobre el
        // Viewport, sin captura de cámara ni arrastre del gizmo en curso,
        // y nunca mientras un campo de texto tiene el foco (p. ej. el
        // Inspector): teclear «e» en un número no debe cambiar de
        // herramienta. 5e: R con una luz seleccionada no cambia nada
        // (Escalar no aplica); la herramienta anterior se conserva y
        // Escalar vuelve a estar disponible al seleccionar una malla.
        if pointer_over_viewport
            && !pointer_on_other_layer
            && self.gizmo_drag.is_none()
            && !self.nav.is_captured()
            && !ctx.egui_wants_keyboard_input()
        {
            for key in &pressed_keys {
                if let Some(tool) = crate::gizmo::tool_for_key(*key) {
                    if tool == crate::gizmo::GizmoTool::Scale && !scale_allowed {
                        continue;
                    }
                    self.tool = tool;
                }
            }
        }
        // 5g (D104): Ctrl+Z / Ctrl+Y / Ctrl+Shift+Z deshacen y rehacen
        // un paso del historial, sin importar dónde esté el puntero
        // (es un atajo del editor, no del Viewport). Guardas: nunca
        // con un campo de texto con el foco (`egui_wants_keyboard_input`),
        // ni con una interacción del Inspector en curso (foto guardada:
        // teclear o arrastrar un campo es de egui, no del historial),
        // ni a mitad de un arrastre del gizmo o de la navegación con
        // la cámara capturada (una acción sostenida no se mezcla con
        // un paso de historial). Sin nada que deshacer/rehacer, el
        // atajo no hace nada. La decisión de qué tecla es qué atajo
        // es la función pura `history::shortcut_for`.
        if self.gizmo_drag.is_none()
            && self.inspector_before.is_none()
            && self.inspector_light_before.is_none()
            && !self.nav.is_captured()
            && !ctx.egui_wants_keyboard_input()
        {
            for (key, modifiers) in &pressed_history_keys {
                if let Some(shortcut) = crate::history::shortcut_for(*key, *modifiers, false)
                    && self.apply_history_shortcut(shortcut)
                {
                    // Aunque la textura no cambie (mover una luz), el
                    // overlay y el Inspector deben repintarse con el
                    // valor restaurado en el acto; en reposo no queda
                    // ningún repintado continuo pedido.
                    ctx.request_repaint();
                }
            }
        }
        // Ctrl+S dentro del editor de código: si el foco está en su
        // TextEdit, el atajo global de escena no debe dispararse; el
        // editor de código ya consume Ctrl+S por su cuenta (consume_key en
        // lua_editor). Con foco en cualquier otro campo, manda el atajo.
        let code_focused = ctx.egui_wants_keyboard_input() && self.code_tab_focused();
        if self.gizmo_drag.is_none()
            && self.inspector_before.is_none()
            && self.inspector_light_before.is_none()
            && !self.nav.is_captured()
            && (!ctx.egui_wants_keyboard_input() || !code_focused)
        {
            for (key, modifiers) in &pressed_history_keys {
                if !(modifiers.ctrl || modifiers.command) || modifiers.alt || modifiers.shift {
                    continue;
                }
                match key {
                    egui::Key::S => {
                        self.save_scene();
                    }
                    egui::Key::O => self.open_scene(),
                    _ => {}
                }
            }
        }
        // Ctrl+S dentro del editor de código: si el foco está en su
        // TextEdit se consume aquí antes de que nada más lo vea; fuera del
        // editor de código manda el atajo global de escena de arriba.
        if ctx.egui_wants_keyboard_input() && self.code_tab_focused() {
            // Solo el editor de código: el Ctrl+S ya lo consumió lua_editor
            // (consume_key); nada global debe dispararse con su foco.
        }
        // F2 renombra la entidad seleccionada (el doble click en la fila
        // es la otra vía). Mismas guardas que Supr.
        if self.gizmo_drag.is_none()
            && self.inspector_before.is_none()
            && self.inspector_light_before.is_none()
            && !self.nav.is_captured()
            && !self.color_picker.open
            && self.renaming.is_none()
            && !ctx.egui_wants_keyboard_input()
            && pressed_history_keys
                .iter()
                .any(|(key, _)| *key == egui::Key::F2)
            && let Some(entity) = self.selection.selected()
        {
            self.start_rename(entity);
            ctx.request_repaint();
        }
        // Supr borra la entidad seleccionada: la misma ruta que
        // «Eliminar» del menú contextual de la Jerarquía (en cascada y
        // deshacible). Nunca mientras se teclea en un campo, se edita el
        // Inspector, se arrastra el gizmo, se navega capturando la cámara
        // o el selector de color está abierto.
        if self.gizmo_drag.is_none()
            && self.inspector_before.is_none()
            && self.inspector_light_before.is_none()
            && !self.nav.is_captured()
            && !self.color_picker.open
            && !ctx.egui_wants_keyboard_input()
            && pressed_history_keys
                .iter()
                .any(|(key, _)| *key == egui::Key::Delete)
            && let Some(entity) = self.selection.selected()
        {
            self.execute_delete_entity(entity);
            ctx.request_repaint();
        }
        // Sin foco de ventana no se mantiene ninguna captura: al PERDERLO
        // (Alt+Tab, clic en otra app) se sueltan botón y teclas, porque sus
        // eventos de suelta no llegan a esta ventana. Es un flanco, no un
        // nivel: al arrancar puede que egui no haya visto aún ningún foco
        // (su `focused` es solo eventos y la ventana ya enfocada nunca los
        // emite) y no hay nada que soltar todavía; soltarlo por nivel rompía
        // la captura del primer click hasta cambiar de ventana una vez.
        // El foco real de la ventana viene de viewport().focused (la
        // integración lo consulta al sistema cada frame); input.focused
        // queda como respaldo. El cursor lo libera abajo el mismo bloque
        // que gestiona CursorGrab.
        let focused = ctx.input(|input| input.viewport().focused.unwrap_or(input.focused));
        if self.window_had_focus && !focused {
            self.nav.release_all();
        }
        // Recuperar el foco es el momento de rescanear el proyecto: si se
        // copiaron archivos desde el sistema operativo, el Explorador los
        // muestra sin reiniciar el editor.
        if focused && !self.window_had_focus {
            self.rescan_explorer();
        }
        self.window_had_focus = focused;
        // Con un arrastre del gizmo en curso la cámara no se alimenta: el
        // click derecho no debe interferir con el arrastre (5c).
        let changed = if self.gizmo_drag.is_some() {
            false
        } else {
            self.nav.apply(
                &mut self.camera,
                &crate::nav::NavEvent {
                    keys,
                    right_down,
                    right_pressed,
                    pointer_over_viewport,
                    pointer_delta: delta,
                },
                dt,
            )
        };
        if changed {
            self.viewport_dirty = true;
        }
        if self.nav.is_captured() {
            // Acción sostenida: mientras se navega se repinta cada frame.
            ctx.request_repaint();
        }
        // D81: capturar el cursor del sistema mientras dura la
        // navegación (Locked, como `gn-app`); soltar al terminar. Sin
        // esto el ratón salía del panel y el giro moría en los bordes.
        let want_grab = self.nav.is_captured();
        if want_grab != self.cursor_grabbed {
            debug!(
                "viewport: grab {} -> {} (derecho={right_down} pulsado={right_pressed} capturado={} sobre_viewport={pointer_over_viewport} foco_ventana={} pos={pointer_pos:?})",
                self.cursor_grabbed,
                want_grab,
                self.nav.is_captured(),
                focused
            );
            self.cursor_grabbed = want_grab;
            ctx.send_viewport_cmd(egui::ViewportCommand::CursorGrab(if want_grab {
                egui::CursorGrab::Locked
            } else {
                egui::CursorGrab::None
            }));
            // D83: ocultar el cursor mientras dura la captura, como en
            // `gn-app` (`set_cursor_visible(false)` tras el grab). El
            // grab por sí solo lo deja visible en el centro en Windows
            // y se percibe como «no capturado».
            ctx.send_viewport_cmd(egui::ViewportCommand::CursorVisible(!want_grab));
            info!(
                "viewport: cursor {} (grab del sistema)",
                if want_grab { "capturado" } else { "liberado" }
            );
        }

        // 5c: gizmo sobre la selección (Mover y Rotar). El hover resalta el eje
        // más cercano al cursor (repinta una vez al cambiar); pulsar
        // sobre un eje agarra el arrastre y consume el click (la
        // selección no cambia); arrastrar aplica el objetivo global de
        // cada frame como una sola operación por arrastre, con inicio y
        // fin registrados; desde 5g ese intervalo es un comando del
        // historial (D104).
        if let Some(drag) = self.gizmo_drag
            && self.selection.selected() != Some(drag.entity())
        {
            self.gizmo_drag = None;
            self.gizmo_drag_before = None;
        }
        let view = self.gizmo_view(rect);
        let segments = self.gizmo_segments(&view);
        let rings = self.gizmo_rings(&view);
        let scale_segments = self.gizmo_scale_segments(&view);
        if self.gizmo_drag.is_none() {
            let hover = if pointer_over_viewport && !pointer_over_tools {
                pointer_pos.and_then(|pos| {
                    let point = gn_math::Vec2::new(pos.x, pos.y);
                    match self.tool {
                        crate::gizmo::GizmoTool::Move => {
                            crate::gizmo::hit_test(&segments, point, crate::gizmo::HIT_TOLERANCE_PX)
                                .map(crate::gizmo::GizmoHover::Axis)
                        }
                        crate::gizmo::GizmoTool::Rotate => {
                            crate::gizmo::hit_ring(&rings, point, crate::gizmo::HIT_TOLERANCE_PX)
                                .map(crate::gizmo::GizmoHover::Axis)
                        }
                        crate::gizmo::GizmoTool::Scale => {
                            // La manija central manda sobre las de eje:
                            // todas nacen en el origen y sin prioridad
                            // cualquier agarre cerca del centro las
                            // confundiría (D99).
                            let center_hit = scale_segments.first().is_some_and(|first| {
                                (point.x - first.from.x).abs()
                                    <= crate::gizmo::CENTER_HANDLE_HALF_PX
                                    && (point.y - first.from.y).abs()
                                        <= crate::gizmo::CENTER_HANDLE_HALF_PX
                            });
                            if center_hit {
                                Some(crate::gizmo::GizmoHover::Uniform)
                            } else {
                                crate::gizmo::hit_test(
                                    &scale_segments,
                                    point,
                                    crate::gizmo::HIT_TOLERANCE_PX,
                                )
                                .map(crate::gizmo::GizmoHover::Axis)
                            }
                        }
                    }
                })
            } else {
                None
            };
            if hover != self.gizmo_hover {
                self.gizmo_hover = hover;
                ctx.request_repaint();
            }
        }
        let mut started_drag = false;
        if primary_pressed
            && self.gizmo_drag.is_none()
            && !self.nav.is_captured()
            && pointer_over_viewport
            && !pointer_over_tools
            && !pointer_on_other_layer
            && let (Some(hover), Some(pos), Some(entity)) =
                (self.gizmo_hover, pointer_pos, self.selection.selected())
            && let Some(origin) = crate::inspector::global_position_of(&self.world, entity)
            && let Some(drag) = (match self.tool {
                crate::gizmo::GizmoTool::Move => match hover {
                    crate::gizmo::GizmoHover::Axis(axis) => crate::gizmo::MoveDrag::begin(
                        entity,
                        axis,
                        origin,
                        &view,
                        gn_math::Vec2::new(pos.x, pos.y),
                    )
                    .map(crate::gizmo::GizmoDrag::Move),
                    crate::gizmo::GizmoHover::Uniform => None,
                },
                crate::gizmo::GizmoTool::Rotate => match hover {
                    crate::gizmo::GizmoHover::Axis(axis) => {
                        crate::inspector::global_rotation_of(&self.world, entity)
                            .and_then(|start_rotation| {
                                crate::gizmo::RotateDrag::begin(
                                    entity,
                                    axis,
                                    origin,
                                    start_rotation,
                                    &view,
                                    gn_math::Vec2::new(pos.x, pos.y),
                                )
                            })
                            .map(crate::gizmo::GizmoDrag::Rotate)
                    }
                    crate::gizmo::GizmoHover::Uniform => None,
                },
                crate::gizmo::GizmoTool::Scale => {
                    let handle = match hover {
                        crate::gizmo::GizmoHover::Axis(axis) => {
                            Some(crate::gizmo::ScaleHandle::Axis(axis))
                        }
                        crate::gizmo::GizmoHover::Uniform => {
                            Some(crate::gizmo::ScaleHandle::Uniform)
                        }
                    };
                    handle
                        .and_then(|handle| {
                            crate::inspector::scale_of(&self.world, entity).and_then(
                                |start_scale| {
                                    crate::gizmo::local_axes_global(&self.world, entity).and_then(
                                        |axes| {
                                            crate::gizmo::ScaleDrag::begin(
                                                entity,
                                                handle,
                                                origin,
                                                axes,
                                                start_scale,
                                                &view,
                                                gn_math::Vec2::new(pos.x, pos.y),
                                            )
                                        },
                                    )
                                },
                            )
                        })
                        .map(crate::gizmo::GizmoDrag::Scale)
                }
            })
        {
            info!(
                "gizmo: inicio arrastre {} eje {:?}",
                self.world.name_of(entity).unwrap_or_default(),
                drag.active_axis()
            );
            self.gizmo_drag = Some(drag);
            // 5g: la foto exacta al agarrar; al soltar, este arrastre
            // entero será un comando (o ninguno si vuelve al origen).
            // Con hijos, también sus locales (en Local se compensan).
            let children = self
                .world
                .children(entity)
                .into_iter()
                .filter_map(|child| {
                    self.world
                        .transform_of(child)
                        .map(|local| (child, local, self.world.parent_inverse_of(child)))
                })
                .collect();
            // Ancla de la compensación en Local: las globales de los hijos
            // tal como están AHORA (antes de mover nada este arrastre).
            self.gizmo_children_global = self
                .world
                .children(entity)
                .into_iter()
                .filter_map(|child| {
                    self.world
                        .global_transform_of(child)
                        .map(|global| (child, global))
                })
                .collect();
            self.gizmo_drag_before = self
                .world
                .transform_of(entity)
                .map(|before| (before, children));
            started_drag = true;
            ctx.request_repaint();
        }
        if let Some(drag) = self.gizmo_drag {
            if let Some(pos) = pointer_pos {
                let point = gn_math::Vec2::new(pos.x, pos.y);
                let result = match drag {
                    crate::gizmo::GizmoDrag::Move(move_drag) => {
                        move_drag.target(&view, point, ctrl_down).map(|target| {
                            self.apply_gizmo_target(move_drag.entity, |app| {
                                app.apply_global_position_edit(move_drag.entity, target)
                            })
                        })
                    }
                    crate::gizmo::GizmoDrag::Rotate(rotate_drag) => rotate_drag
                        .target_quat(&view, point, ctrl_down)
                        .map(|quat| {
                            self.apply_gizmo_target(rotate_drag.entity, |app| {
                                app.apply_global_rotation_edit(rotate_drag.entity, quat)
                            })
                        }),
                    crate::gizmo::GizmoDrag::Scale(scale_drag) => scale_drag
                        .target_scales(&view, point, ctrl_down)
                        .map(|scales| {
                            self.apply_gizmo_target(scale_drag.entity, |app| {
                                app.apply_scale_components_edit(scale_drag.entity, scales)
                            })
                        }),
                };
                match result {
                    Some(Ok(changed)) if changed => ctx.request_repaint(),
                    Some(Ok(_)) | None => {}
                    Some(Err(err)) => error!("gizmo: no se pudo aplicar el arrastre: {err}"),
                }
            }
            if primary_released {
                self.gizmo_drag = None;
                match drag {
                    crate::gizmo::GizmoDrag::Move(move_drag) => {
                        let end =
                            crate::inspector::global_position_of(&self.world, move_drag.entity);
                        info!(
                            "gizmo: fin arrastre {} eje {} de {:?} a {:?}",
                            self.world.name_of(move_drag.entity).unwrap_or_default(),
                            move_drag.axis,
                            move_drag.start_global,
                            end
                        );
                    }
                    crate::gizmo::GizmoDrag::Rotate(rotate_drag) => {
                        let end =
                            crate::inspector::global_rotation_of(&self.world, rotate_drag.entity);
                        info!(
                            "gizmo: fin rotacion {} eje {} de {:?} a {:?}",
                            self.world.name_of(rotate_drag.entity).unwrap_or_default(),
                            rotate_drag.axis,
                            rotate_drag.start_global_rotation,
                            end
                        );
                    }
                    crate::gizmo::GizmoDrag::Scale(scale_drag) => {
                        let end = crate::inspector::scale_of(&self.world, scale_drag.entity);
                        info!(
                            "gizmo: fin escala {} manija {:?} de {:?} a {:?}",
                            self.world.name_of(scale_drag.entity).unwrap_or_default(),
                            scale_drag.handle,
                            scale_drag.start_scale,
                            end
                        );
                    }
                }
                // 5g: el arrastre completo es UNA operación (D104).
                if let Some((before, children_before)) = self.gizmo_drag_before.take() {
                    self.record_transform_change_with_children(
                        drag.entity(),
                        before,
                        children_before,
                    );
                }
                self.gizmo_children_global.clear();
            }
        }

        // Etapa 2 (D84): click izquierdo sin arrastrar sobre el
        // Viewport = seleccionar lo que hay bajo el cursor (o nada si
        // es el fondo). Si el gizmo agarró la pulsación, el click queda
        // consumido y la selección no cambia (5c); el botón derecho sigue
        // siendo solo cámara.
        let click_pos = if primary_pressed {
            self.click_press = if started_drag || pointer_on_other_layer || pointer_over_tools {
                None
            } else {
                pointer_pos
            };
            None
        } else if primary_released {
            let start = self.click_press.take();
            match (start, pointer_pos) {
                (Some(a), Some(b))
                    if rect.contains(a) && rect.contains(b) && a.distance(b) <= 6.0 =>
                {
                    Some(b)
                }
                _ => None,
            }
        } else {
            None
        };
        if let Some(pos) = click_pos {
            // 5e: prioridad del click (decidida): 1) el gizmo agarrado
            // arriba (consume la pulsación y aquí no se llega), 2) el
            // marcador de una luz (es lo que se ve encima de todo en el
            // overlay y se agarra tal cual está pintado), 3) el picking
            // GPU de mallas de siempre. Click en vacío deselecciona.
            let point = gn_math::Vec2::new(pos.x, pos.y);
            let marker_hit = self
                .light_markers(&view)
                .into_iter()
                .find(|(_, marker)| crate::gizmo::hit_light_marker(marker, point))
                .map(|(entity, _)| entity);
            if let Some(light_entity) = marker_hit {
                if self.selection.select(Some(light_entity)) {
                    self.viewport_dirty = true;
                }
                info!(
                    "selección: {} (Viewport, marcador de luz)",
                    self.world.name_of(light_entity).unwrap_or_default()
                );
            } else {
                self.pick_at(&ctx, rect, pos);
            }
        }

        let pixels_per_point = ctx.pixels_per_point();
        let width = ((rect.width() * pixels_per_point) as u32).clamp(1, 4096);
        let height = ((rect.height() * pixels_per_point) as u32).clamp(1, 4096);
        if (width, height) != self.viewport_size {
            self.viewport_dirty = true;
        }
        if self.viewport_dirty {
            self.render_viewport(&ctx, width, height);
        }
        if let Some(texture) = &self.viewport_texture {
            let uv = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::Pos2::new(1.0, 1.0));
            ui.painter()
                .image(texture.id(), rect, uv, crate::theme::TEXTURE_TINT);
        }
        // 5c/5e: marcadores de luz y gizmo se pintan tras la textura,
        // recortados al rect del Viewport: siempre encima de la escena
        // (sin test de profundidad posible en este overlay) y con la
        // geometría del estado actual del mundo, para que coincida
        // siempre con el Inspector. El marcador va debajo del gizmo:
        // con la luz seleccionada, los ejes nacen de su disco.
        let draw_segments = self.gizmo_segments(&view);
        let rings_to_draw = self.gizmo_rings(&view);
        let scale_to_draw = self.gizmo_scale_segments(&view);
        let markers_to_draw = self.light_markers(&view);
        // Frustum wireframe de las cámaras: la seleccionada con su
        // volumen real (near→far); las demás, corto para no saturar.
        let aspect = rect.width() / rect.height().max(1.0);
        let editor_view = self.camera.view();
        let mut frustum_segments: Vec<(egui::Pos2, egui::Pos2, bool)> = Vec::new();
        let inspected = self.inspected_world();
        for entity in inspected.entities() {
            let (Some(camera), Some(global)) = (
                inspected.camera_of(entity),
                inspected.global_transform_of(entity),
            ) else {
                continue;
            };
            let selected = self.selection.selected() == Some(entity);
            let (near_depth, far_depth) = if selected {
                let near = camera.near.max(0.01);
                (near, camera.far.min(MAX_FRUSTUM_DISTANCE).max(near + 0.01))
            } else {
                (0.4, 2.0)
            };
            let corners = camera_frustum_corners(&camera, &global, aspect, near_depth, far_depth);
            let edges = [
                (0, 1),
                (1, 2),
                (2, 3),
                (3, 0),
                (4, 5),
                (5, 6),
                (6, 7),
                (7, 4),
                (0, 4),
                (1, 5),
                (2, 6),
                (3, 7),
            ];
            let mut world_segments: Vec<(gn_math::Vec3, gn_math::Vec3)> = edges
                .iter()
                .map(|(a, b)| (corners[*a], corners[*b]))
                .collect();
            // Triángulo de «arriba»: la dirección se deriva del propio
            // frustum (centro de la arista superior menos el de la inferior).
            let up = ((corners[2] + corners[3]) * 0.5 - (corners[0] + corners[1]) * 0.5)
                .normalize_or_zero();
            let base_mid = (corners[2] + corners[3]) * 0.5;
            let half_height = (corners[3] - corners[0]).length() * 0.5;
            let apex = base_mid + up * half_height * 0.35;
            world_segments.push((corners[3], apex));
            world_segments.push((apex, corners[2]));
            for (a, b) in world_segments {
                // Recorte contra el plano cercano de la cámara del editor:
                // lo que queda detrás no se proyecta (se invertiría).
                let Some((a, b)) = clip_segment_to_view(&editor_view, VIEW_CLIP_NEAR, a, b) else {
                    continue;
                };
                if let (Some(from), Some(to)) = (view.project(a), view.project(b)) {
                    frustum_segments.push((
                        egui::pos2(from.x, from.y),
                        egui::pos2(to.x, to.y),
                        selected,
                    ));
                }
            }
        }
        // Contorno de las formas de colisión (opción del engranaje):
        // verde suave y con el mismo recorte seguro contra el plano
        // cercano que el frustum. Primero se apunta qué dibujar mientras el
        // mundo está prestado; después se resuelven las mallas (forma Malla)
        // con las cachés del editor.
        let mut colliders_to_draw: Vec<(
            gn_scene::ColliderShape,
            gn_math::Mat4,
            Option<gn_scene::MeshSource>,
        )> = Vec::new();
        if self.show_colliders {
            for entity in inspected.entities() {
                let Some(collider) = inspected.collider_of(entity) else {
                    continue;
                };
                let Some(global) = inspected.global_transform_of(entity) else {
                    continue;
                };
                let source = (collider.shape == gn_scene::ColliderShape::Mesh)
                    .then(|| inspected.mesh_source_of(entity))
                    .flatten();
                // El contorno se dibuja con la transformación combinada:
                // rotación/traslación de la entidad, offset en metros rotado
                // por ella y escala métrica del collider (sin la escala de la
                // entidad salvo en Malla), así se mueve y estira con el
                // Inspector.
                colliders_to_draw.push((collider.shape, collider.wireframe_matrix(global), source));
            }
        }
        let mut collider_segments: Vec<(egui::Pos2, egui::Pos2)> = Vec::new();
        for (shape, global, source) in colliders_to_draw {
            let wireframe: Vec<(gn_math::Vec3, gn_math::Vec3)> = match (shape, &source) {
                // Malla: sus aristas reales, escaladas por la global.
                (gn_scene::ColliderShape::Mesh, Some(source)) => self
                    .collision_edges_for(source)
                    .into_iter()
                    .map(|(a, b)| (global.transform_point3(a), global.transform_point3(b)))
                    .collect(),
                // Caja, esfera, cápsula (y malla sin datos): geometría
                // analítica de la forma unitaria.
                (shape, _) => collider_wireframe(shape, global),
            };
            for (a, b) in wireframe {
                let Some((a, b)) = clip_segment_to_view(&editor_view, VIEW_CLIP_NEAR, a, b) else {
                    continue;
                };
                if let (Some(from), Some(to)) = (view.project(a), view.project(b)) {
                    collider_segments.push((egui::pos2(from.x, from.y), egui::pos2(to.x, to.y)));
                }
            }
        }
        let selected_entity = self.selection.selected();
        if !markers_to_draw.is_empty()
            || !draw_segments.is_empty()
            || !rings_to_draw.is_empty()
            || !scale_to_draw.is_empty()
            || !frustum_segments.is_empty()
            || !collider_segments.is_empty()
        {
            let mut painter = ui.painter().clone();
            painter.set_clip_rect(rect);
            for (entity, marker) in &markers_to_draw {
                let hovered = pointer_pos.is_some_and(|pos| {
                    crate::gizmo::hit_light_marker(marker, gn_math::Vec2::new(pos.x, pos.y))
                });
                draw_light_marker(&painter, marker, selected_entity == Some(*entity), hovered);
            }
            for (from, to, selected) in &frustum_segments {
                let (color, width) = if *selected {
                    (crate::theme::CAMERA_FRUSTUM, 1.5)
                } else {
                    (crate::theme::ACCENT_TEXT, 1.0)
                };
                painter.line_segment([*from, *to], egui::Stroke::new(width, color));
            }
            // Colisiones debajo del gizmo: el gizmo manda si se solapan.
            for (from, to) in &collider_segments {
                painter.line_segment(
                    [*from, *to],
                    egui::Stroke::new(1.0, crate::theme::COLLIDER_GREEN),
                );
            }
            let active_axis =
                self.gizmo_drag
                    .and_then(|drag| drag.active_axis())
                    .or(match self.gizmo_hover {
                        Some(crate::gizmo::GizmoHover::Axis(axis)) => Some(axis),
                        _ => None,
                    });
            draw_gizmo(&painter, &draw_segments, active_axis);
            draw_rings(&painter, &rings_to_draw, active_axis);
            let center = scale_to_draw
                .first()
                .map(|first| egui::pos2(first.from.x, first.from.y));
            draw_scale_handles(
                &painter,
                &scale_to_draw,
                center,
                self.gizmo_hover,
                active_axis,
            );
        }

        // Gizmo de orientación XYZ (esquina superior derecha): los ejes del
        // mundo vistos desde la cámara libre actual, girando con ella.
        let origin = egui::pos2(rect.right() - 46.0, rect.top() + 46.0);
        let axes = axis_screen_dirs(&self.camera);
        // De lejos a cerca: los ejes que apuntan al espectador quedan encima.
        let mut order = [0usize, 1, 2];
        order.sort_by(|a, b| {
            axes[*a]
                .1
                .partial_cmp(&axes[*b].1)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        for index in order {
            let (direction, depth) = axes[index];
            let color = match index {
                0 => crate::theme::AXIS_X,
                1 => crate::theme::AXIS_Y,
                _ => crate::theme::AXIS_Z,
            };
            // Atenuado respecto a los ejes puros (el gizmo de orientación
            // es referencia, no interacción) y más si apunta hacia atrás.
            let color = if depth < 0.0 {
                color.gamma_multiply(0.35)
            } else {
                color.gamma_multiply(0.65)
            };
            let end = origin + egui::vec2(direction.x, direction.y) * 16.0;
            ui.painter()
                .line_segment([origin, end], egui::Stroke::new(1.5, color));
            ui.painter().text(
                end,
                egui::Align2::CENTER_CENTER,
                ["X", "Y", "Z"][index],
                egui::FontId::proportional(10.0),
                color,
            );
        }
        ui.painter()
            .circle_filled(origin, 2.0, crate::theme::TEXT_MUTED);

        // Marco semirredondeado sin huecos (solo esta pestaña: la vista de
        // cámara no lo lleva): trazo redondeado (radio 2) sobre el rect
        // desplazado a la izquierda, más un píxel en cada esquina para
        // cerrar el hueco que deja el arco.
        let frame_width = 2.0;
        let border = crate::theme::VIEWPORT_BORDER;
        // El lado izquierdo va 1 px más afuera (el derecho se queda donde está).
        let frame = egui::Rect::from_min_max(egui::pos2(rect.min.x - 1.0, rect.min.y), rect.max);
        ui.painter().rect_stroke(
            frame,
            egui::CornerRadius::same(4),
            egui::Stroke::new(frame_width, border),
            egui::StrokeKind::Inside,
        );
        // Cierre de esquina de 2x2: tapa el hueco del arco sin comerse el
        // redondeado (que ahora sí se nota).
        for (corner, offset) in [
            (frame.left_top(), egui::vec2(0.0, 0.0)),
            (frame.right_top(), egui::vec2(-2.0, 0.0)),
            (frame.left_bottom(), egui::vec2(0.0, -2.0)),
            (frame.right_bottom(), egui::vec2(-2.0, -2.0)),
        ] {
            ui.painter().rect_filled(
                egui::Rect::from_min_size(corner + offset, egui::vec2(2.0, 2.0)),
                egui::CornerRadius::ZERO,
                border,
            );
        }

        // Botones de herramienta dentro del Viewport (esquina superior
        // izquierda, en vertical): al final, por encima de la imagen y del
        // overlay del gizmo. W/E/R siguen cambiando la herramienta.
        let mut tool_rects: Vec<(crate::gizmo::GizmoTool, egui::Rect, bool)> = Vec::new();
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(tools_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
            |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                for (tool, key, shortcut) in [
                    (crate::gizmo::GizmoTool::Move, TextKey::ToolMove, "W"),
                    (crate::gizmo::GizmoTool::Rotate, TextKey::ToolRotate, "E"),
                    (crate::gizmo::GizmoTool::Scale, TextKey::ToolScale, "R"),
                ] {
                    let enabled = tool != crate::gizmo::GizmoTool::Scale || scale_allowed;
                    let active = self.tool == tool;
                    let (rect, response) =
                        ui.allocate_exact_size(egui::vec2(30.0, 26.0), egui::Sense::click());
                    let bg = if !enabled {
                        crate::theme::FIELD_BG
                    } else if active {
                        crate::theme::ACCENT
                    } else if response.hovered() {
                        crate::theme::HOVER_BG
                    } else {
                        crate::theme::FIELD_BG
                    };
                    ui.painter()
                        .rect_filled(rect, egui::CornerRadius::same(5), bg);
                    ui.painter().rect_stroke(
                        rect,
                        egui::CornerRadius::same(5),
                        egui::Stroke::new(
                            1.0,
                            if active {
                                crate::theme::ACCENT
                            } else {
                                crate::theme::BORDER
                            },
                        ),
                        egui::StrokeKind::Inside,
                    );
                    let icon_color = if !enabled {
                        crate::theme::BORDER
                    } else if active {
                        crate::theme::SELECTION_TEXT
                    } else if response.hovered() {
                        crate::theme::TEXT_NORMAL
                    } else {
                        crate::theme::TEXT_MUTED
                    };
                    draw_tool_icon(ui.painter(), rect, tool, icon_color);
                    if enabled {
                        response.clone().on_hover_text(format!(
                            "{} ({})",
                            self.i18n.t(key),
                            shortcut
                        ));
                        response
                            .clone()
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                    } else {
                        response
                            .clone()
                            .on_hover_text(self.i18n.t(TextKey::ToolScaleUnavailable));
                    }
                    tool_rects.push((tool, rect, enabled));
                    if enabled && response.clicked() {
                        // Sin quedarse el foco: si no, egui bloquearía
                        // W/E/R en el Viewport (misma guarda que en 5d).
                        response.surrender_focus();
                        self.tool = tool;
                    }
                }
            },
        );
        self.tool_button_rects = tool_rects;

        // Pestañas Global/Local del gizmo, solo con un padre seleccionado
        // (una carpeta no: no tiene Transform que editar en un espacio u
        // otro): debajo de las herramientas y asomando por el borde
        // izquierdo, como pestañas del Viewport. S cambia a Global y D a
        // Local; nunca durante la captura de cámara (ahí S/D mueven la
        // cámara) ni con un campo de texto con el foco.
        let has_children = self.selection.selected().is_some_and(|entity| {
            !self.world.is_folder(entity) && !self.world.children(entity).is_empty()
        });
        self.space_tabs_rects.clear();
        if has_children {
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(tabs_rect)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
                |ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    for (space, key) in [
                        (TransformSpace::Global, TextKey::TransformSpaceGlobal),
                        (TransformSpace::Local, TextKey::TransformSpaceLocal),
                    ] {
                        let (rect, response) =
                            ui.allocate_exact_size(egui::vec2(56.0, 20.0), egui::Sense::click());
                        let active = self.transform_space == space;
                        let bg = if active {
                            crate::theme::ACCENT
                        } else if response.hovered() {
                            crate::theme::HOVER_BG
                        } else {
                            crate::theme::FIELD_BG
                        };
                        ui.painter()
                            .rect_filled(rect, egui::CornerRadius::same(4), bg);
                        ui.painter().rect_stroke(
                            rect,
                            egui::CornerRadius::same(4),
                            egui::Stroke::new(
                                1.0,
                                if active {
                                    crate::theme::ACCENT
                                } else {
                                    crate::theme::BORDER
                                },
                            ),
                            egui::StrokeKind::Inside,
                        );
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            self.i18n.t(key),
                            egui::FontId::proportional(12.0),
                            if active {
                                crate::theme::SELECTION_TEXT
                            } else {
                                crate::theme::TEXT_NORMAL
                            },
                        );
                        self.space_tabs_rects.push((space, rect));
                        if response.clicked() {
                            self.transform_space = space;
                        }
                    }
                },
            );
            if pointer_over_viewport && !self.nav.is_captured() && !ctx.egui_wants_keyboard_input()
            {
                for key in &pressed_keys {
                    match key {
                        egui::Key::S => self.transform_space = TransformSpace::Global,
                        egui::Key::D => self.transform_space = TransformSpace::Local,
                        _ => {}
                    }
                }
            }
        }
    }
}

impl EditorApp {
    /// Paneles de la ventana con la distribución fija de 5f etapa 2
    /// (`layout::panel_layout`): barra de menú arriba, Jerarquía a 13/80
    /// del ancho a la izquierda, Componentes a 3/16 a la derecha,
    /// Explorador a 11/40 del alto solo bajo el Viewport y este en el
    /// resto. Ningún borde se arrastra. Asignación manual por scopes sobre los rectángulos
    /// de la función pura, sin `egui::Panel`: el PanelState de egui
    /// 0.38 realimentaba la asignación del panel derecho y su borde
    /// oscilaba unos puntos durante los arrastres continuos con la
    /// pantalla estable (medido: Componentes entre 1248 y 1260 pt y
    /// renders de 1180 a 1195 px). Con scopes sobre rects fijos la
    /// geometría es exactamente la función pura, sin estado que
    /// retroalimente. Los rectángulos asignados quedan en
    /// `shown_panels` para el test de UI. Extraído de `ui()` para
    /// poder ejecutar la disposición real sin ventana.
    fn editor_panels(&mut self, ui: &mut egui::Ui) {
        // Fondo de la ventana pintado explícito: no se depende del color de
        // limpieza del backend (que puede pasar por otra conversión de color
        // y salir más oscuro).
        ui.painter().rect_filled(
            ui.max_rect(),
            egui::CornerRadius::ZERO,
            crate::theme::CONTROL_BAR_BG,
        );
        // F5 arranca o detiene el Modo Play desde cualquier punto (también
        // con la ventana de juego abierta en P2, cuando se implemente).
        if ui.ctx().input(|input| input.key_pressed(egui::Key::F5)) {
            self.toggle_play(ui.ctx());
        }
        // Esc detiene el Modo Play igual que F5 y el botón Stop (también en
        // la pestaña Cámara, donde vive la vista de juego). Con un campo de
        // texto activo, Esc es del campo: cancela su edición, no el Play.
        if self.play.is_some()
            && !ui.ctx().egui_wants_keyboard_input()
            && ui.ctx().input(|input| input.key_pressed(egui::Key::Escape))
        {
            self.toggle_play(ui.ctx());
        }
        // F6 alterna la pausa del Modo Play (sin pisar F5 ni Esc).
        if ui.ctx().input(|input| input.key_pressed(egui::Key::F6))
            && let Some(play) = &mut self.play
        {
            play.paused = !play.paused;
        }
        if self.selection.validate(&self.world) {
            debug!("selección: limpiada (entidad ya no existe)");
        }
        self.hierarchy_state.prune(&self.world);
        // Explorador al día: chequeo ligero periódico con la ventana enfocada.
        self.poll_explorer(ui.ctx());

        // El tamaño sale del rect de pantalla del input actual, no del
        // disponible antes del wrap: con la ventana recortada por el
        // sistema operativo al pedir un tamaño mayor que la pantalla,
        // el disponible de la primera pasada puede quedarse con el
        // tamaño pedido y los paneles exactos se salen por la derecha
        // (visto en captura a 1600x900 pedidas en una pantalla menor).
        let window_size = ui
            .ctx()
            .input(|input| input.raw.screen_rect.map(|rect| rect.size()))
            .unwrap_or_else(|| ui.available_rect_before_wrap().size());
        let layout = crate::layout::panel_layout(window_size);

        // Fondos y bordes por región: cada panel es una tarjeta
        // redondeada con su marco (#EDEDED, revisión de interfaz).
        let corner = egui::CornerRadius::same(crate::theme::PANEL_RADIUS);
        // La barra de menú no lleva tarjeta: vive sobre el fondo de la ventana.
        let cards = [
            (layout.hierarchy, crate::theme::PANEL_BG),
            (layout.components, crate::theme::PANEL_BG),
            (layout.explorer, crate::theme::PANEL_BG),
            (layout.viewport, crate::theme::VIEWPORT_FRAME_BG),
        ];
        // Sombra proyectada con la primitiva nativa de egui (luz desde
        // arriba-izquierda: se proyecta abajo-derecha). Se pintan TODAS las
        // sombras antes que las tarjetas para que ninguna tape la de otra.
        // Sobre un fondo casi negro la sombra necesita mucha opacidad para
        // verse: negro al ~78 % con blur amplio.
        let shadow = egui::epaint::Shadow {
            offset: [5, 7],
            blur: 18,
            spread: 0,
            color: egui::Color32::from_black_alpha(200),
        };
        for (rect, _) in cards {
            ui.painter().add(shadow.as_shape(rect, corner));
        }
        for (rect, color) in cards {
            ui.painter().rect(
                rect,
                corner,
                color,
                egui::Stroke::new(1.0, crate::theme::PANEL_BORDER),
                egui::StrokeKind::Inside,
            );
        }
        // Barra de menú: «Archivo» con Guardar/Abrir de escenas,
        // centrado en vertical en la barra (30 pt al mínimo).
        let menu_rect = egui::Rect::from_min_max(
            egui::pos2(layout.menu.left() + 10.0, layout.menu.top() + 2.0),
            egui::pos2(layout.menu.right() - 10.0, layout.menu.bottom() - 2.0),
        );
        let mut file_action: Option<FileAction> = None;
        let mut toggle_play = false;
        let mut toggle_pause = false;
        let mut step_once = false;
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(menu_rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
            |ui| {
                flat_menu_button(ui, self.i18n.t(TextKey::FileMenu), |ui| {
                    if ui.button(self.i18n.t(TextKey::NewProject)).clicked() {
                        file_action = Some(FileAction::NewProject);
                        ui.close();
                    }
                    if ui.button(self.i18n.t(TextKey::OpenProject)).clicked() {
                        file_action = Some(FileAction::OpenProject);
                        ui.close();
                    }
                    if ui.button(self.i18n.t(TextKey::SaveScene)).clicked() {
                        file_action = Some(FileAction::Save);
                        ui.close();
                    }
                    if ui.button(self.i18n.t(TextKey::OpenScene)).clicked() {
                        file_action = Some(FileAction::Open);
                        ui.close();
                    }
                });
            },
        );
        // Grupo de controles de simulación centrado (como en Prowl):
        // ejecutar/parar, pausa y avanzar un paso.
        let playing = self.play.is_some();
        let paused = self.play.as_ref().is_some_and(|play| play.paused);
        let group_rect = egui::Rect::from_center_size(
            menu_rect.center(),
            egui::vec2(3.0 * 26.0 + 2.0 * 8.0 + 16.0, 24.0),
        );
        // Cápsula compartida detrás de los tres controles de simulación,
        // con esquinas semirredondeadas (no una píldora completa).
        ui.painter().rect(
            group_rect,
            egui::CornerRadius::same(6),
            crate::theme::CONTROL_BAR_BG,
            egui::Stroke::new(2.0, crate::theme::CONTROL_BAR_BORDER),
            egui::StrokeKind::Inside,
        );
        let mut play_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(group_rect.shrink2(egui::vec2(8.0, 2.0)))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        play_ui.spacing_mut().item_spacing.x = 8.0;
        if play_button(&mut play_ui, playing, self.i18n).clicked() {
            toggle_play = true;
        }
        if pause_button(&mut play_ui, playing, paused, self.i18n).clicked() && playing {
            toggle_pause = true;
        }
        if step_button(&mut play_ui, playing, self.i18n).clicked() && playing {
            step_once = true;
        }
        // La acción se aplica fuera del menú: el diálogo nativo bloquea
        // la pasada mientras está abierto.
        match file_action {
            Some(FileAction::Save) => {
                self.save_scene();
            }
            Some(FileAction::Open) => self.open_scene(),
            Some(FileAction::OpenProject) => self.open_project(),
            Some(FileAction::NewProject) => self.new_project(),
            None => {}
        }
        if toggle_play {
            self.toggle_play(ui.ctx());
        }
        if toggle_pause && let Some(play) = &mut self.play {
            play.paused = !play.paused;
        }
        if step_once && let Some(play) = &mut self.play {
            play.step();
        }
        // Avance de la simulación del Modo Play (una vez por frame): el
        // mundo efímero se actualiza con dt real y pasos fijos.
        self.apply_play_input(ui.ctx());
        if let Some(play) = &mut self.play {
            let dt = ui.ctx().input(|input| input.stable_dt).min(0.1);
            play.update(dt);
        }
        // Aviso de cambios sin guardar: la acción que sustituye la escena
        // espera aquí a que el usuario decida.
        if let Some(action) = self.pending_switch.clone() {
            let mut choice: Option<bool> = None;
            let mut cancel = false;
            egui::Window::new(self.i18n.t(TextKey::UnsavedChanges))
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .show(ui.ctx(), |ui| {
                    ui.horizontal(|ui| {
                        if ui.button(self.i18n.t(TextKey::SaveScene)).clicked() {
                            choice = Some(true);
                        }
                        if ui.button(self.i18n.t(TextKey::Discard)).clicked() {
                            choice = Some(false);
                        }
                        if ui.button(self.i18n.t(TextKey::Cancel)).clicked() {
                            cancel = true;
                        }
                    });
                });
            if cancel {
                self.pending_switch = None;
            } else if let Some(save_first) = choice {
                // Si se elige guardar y el diálogo de guardado se cancela,
                // el aviso se queda para poder reintentar o descartar.
                // También se guardan los .lua con cambios del editor de
                // código: cambiar de proyecto descarta sus pestañas.
                let now = ui.ctx().input(|input| input.time);
                let saved = if save_first {
                    self.save_scene() && self.save_all_lua_tabs(now)
                } else {
                    true
                };
                if saved {
                    self.pending_switch = None;
                    self.apply_switch(action);
                }
            }
        }

        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(layout.hierarchy.shrink(6.0))
                .layout(egui::Layout::top_down(egui::Align::Min)),
            |ui| self.hierarchy_panel(ui),
        );

        // 5b: Inspector por secciones plegables estilo Unity (ver
        // inspector_panel): la edicion vuelve como peticion y se
        // aplica tras el panel con las operaciones puras de inspector.
        let edit_request = ui
            .scope_builder(
                egui::UiBuilder::new()
                    .max_rect(layout.components.shrink(6.0))
                    .layout(egui::Layout::top_down(egui::Align::Min)),
                |ui| self.inspector_panel(ui),
            )
            .inner;
        if let Some((entity, edit)) = edit_request {
            // 5g: por la ruta que registra (arrastre = un comando,
            // tecleo confirmado = otro, Restablecer = otro).
            if let Err(err) = self.apply_inspector_edit_recorded(entity, edit) {
                error!("inspector: no se pudo aplicar la edición: {err}");
            }
        }
        // Abrir un .lua pedido desde una tarjeta Script se hace aquí, ya
        // cerrada la pasada del panel (muta las pestañas del área central).
        if let Some(path) = self.pending_open_script.take() {
            self.open_lua_tab(&path);
        }
        // 5g: si la interacción con el campo terminó en esta pasada,
        // se cierra ahora que la edición del frame ya está aplicada.
        if self.inspector_end_pending {
            self.finish_inspector_interaction();
        }
        if self.inspector_light_end_pending {
            self.finish_light_interaction();
        }
        if self.inspector_collider_end_pending {
            self.finish_collider_interaction();
        }

        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(layout.explorer.shrink(6.0))
                .layout(egui::Layout::top_down(egui::Align::Min)),
            |ui| self.explorer_panel(ui),
        );

        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(layout.viewport.shrink(6.0))
                .layout(egui::Layout::top_down(egui::Align::Min)),
            |ui| self.viewport_panel(ui),
        );

        // Barra de estado inferior: mensaje/ruta a la izquierda y
        // telemetría (FPS, motor y backend) a la derecha.
        let status = layout.status;
        let font = egui::FontId::proportional(11.0);
        // Izquierda: último error de script (o el aviso del Modo Play).
        let script_error = self
            .play
            .as_ref()
            .and_then(|play| play.last_script_error.clone());
        // Aviso efímero (guardado de código, etc.): caduca solo y pide un
        // repintado justo al vencer para que desaparezca.
        let now = ui.ctx().input(|input| input.time);
        if let Some((_, expires)) = &self.status_notice {
            if now >= *expires {
                self.status_notice = None;
            } else {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_secs_f64(*expires - now));
            }
        }
        let notice = self.status_notice.as_ref().map(|(text, _)| text.clone());
        let left = script_error
            .clone()
            .or_else(|| self.play_notice.clone())
            .or(notice);
        if let Some(text) = left {
            ui.painter().text(
                egui::pos2(status.left() + 8.0, status.center().y),
                egui::Align2::LEFT_CENTER,
                text,
                font.clone(),
                if script_error.is_some() {
                    crate::theme::ERROR_TEXT
                } else {
                    crate::theme::TEXT_MUTED
                },
            );
        }
        let right = format!("Zenith Engine {}  ·  Vulkan", env!("CARGO_PKG_VERSION"));
        ui.painter().text(
            egui::pos2(status.right() - 8.0, status.center().y),
            egui::Align2::RIGHT_CENTER,
            right,
            font,
            crate::theme::TEXT_MUTED,
        );

        // El Modo Play pide 60 FPS con foco y 15 en segundo plano.
        if self.play.is_some() {
            let focused = ui
                .ctx()
                .input(|input| input.viewport().focused.unwrap_or(input.focused));
            if focused {
                ui.ctx().request_repaint();
            } else {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_secs_f32(1.0 / 15.0));
            }
        }
        self.shown_panels = Some(layout);
    }
}

impl eframe::App for EditorApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.frames += 1;
        let ctx = ui.ctx().clone();
        self.editor_panels(ui);

        if self
            .exit_after_frames
            .is_some_and(|limit| self.frames >= limit)
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if self.exit_after_frames.is_some() {
            // Modo humo (--exit-after-frames): sin eventos el bucle en
            // reposo no llamaría a `ui` lo suficiente para llegar al límite.
            ctx.request_repaint();
        }
    }
}

/// Arranca la ventana del editor. El título y los paneles salen de
/// `gn-i18n`; el backend gráfico de la UI es wgpu/Vulkan (D80).
pub fn run(flags: EditorFlags) -> Result<(), eframe::Error> {
    let i18n = I18n::spanish();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            // 5f etapa 2: distribución fija a 1/4 + 1/2 + 1/4 del ancho
            // y 1/3 del alto para el Explorador; el mínimo 1200x720
            // garantiza laterales de 300 pt o mas cuando se recalcula.
            // Arranca maximizado (revisión de interfaz); el tamaño
            // inicial queda como respaldo si el sistema no lo maximiza.
            .with_inner_size(INITIAL_WINDOW_SIZE)
            .with_maximized(true)
            .with_min_inner_size([1200.0, 720.0])
            .with_title(i18n.t(TextKey::AppTitle)),
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    eframe::run_native(
        i18n.t(TextKey::AppTitle),
        options,
        Box::new(move |cc| {
            // 5f etapa 1: tema global (fuentes Inter, paleta y
            // etiquetas no seleccionables) sobre el estilo real de
            // la app, antes de crear la ventana de contenido.
            crate::theme::apply(&cc.egui_ctx);
            match EditorApp::new_with_flags(i18n, flags) {
                Ok(app) => Ok(Box::new(app)),
                Err(err) => Err(Box::new(err)),
            }
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_scene_path(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("gng_{}_{name}.zen", std::process::id()))
    }

    /// Guardar escribe la cámara y el descriptor semántico de cada malla
    /// (los handles generacionales no se serializan).
    #[test]
    fn save_scene_writes_camera_and_mesh_sources() {
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        let path = temp_scene_path("save");
        let written = app.save_scene_to(&path).expect("guardar la escena");
        assert_eq!(written, path, "la ruta ya tenía extensión");
        let text = std::fs::read_to_string(&written).expect("leer la escena");
        let scene = gn_scene::SceneFile::from_json(&text).expect("parsear la escena");
        assert_eq!(scene.version, gn_scene::SCENE_VERSION);
        let camera = scene.camera.expect("la cámara se guarda con la escena");
        assert_eq!(camera.position, app.camera.position.to_array());
        assert_eq!(camera.yaw, app.camera.yaw);
        assert_eq!(camera.pitch, app.camera.pitch);
        let by_name = |name: &str| {
            scene
                .entities
                .iter()
                .find(|entity| entity.name == name)
                .unwrap_or_else(|| panic!("no está {name} en la escena"))
        };
        assert_eq!(
            by_name(app.i18n.t(TextKey::DemoPlane)).mesh,
            Some(gn_scene::MeshSource::Plane)
        );
        assert_eq!(
            by_name(app.i18n.t(TextKey::DemoCube)).mesh,
            Some(gn_scene::MeshSource::Cube)
        );
        let light = by_name(app.i18n.t(TextKey::DemoLight));
        assert_eq!(light.mesh, None, "una luz no tiene malla");
        assert!(light.light.is_some(), "la luz viaja con sus propiedades");
        let _ = std::fs::remove_file(&written);
    }

    /// Cargar sustituye el mundo y la cámara, y deja limpios selección,
    /// historial y registro (nada de la escena anterior sobrevive).
    #[test]
    fn load_scene_restores_camera_and_resets_history() {
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        let path = temp_scene_path("load");
        let json = r#"{"version":1,
            "camera":{"position":[1.0,2.0,3.0],"yaw":0.5,"pitch":-0.25},
            "entities":[{"id":0,"name":"Luz",
                "light":{"color":[1.0,1.0,1.0],"intensity":2.0,"casts_shadow":false}}]}"#;
        std::fs::write(&path, json).expect("escribir la escena de prueba");
        app.load_scene_from(&path).expect("cargar la escena");

        assert_eq!(app.world.entities().len(), 1, "el mundo se sustituye");
        let entity = app.world.entities()[0];
        assert!(app.world.directional_light_of(entity).is_some());
        assert_eq!(app.camera.position, gn_math::Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(app.camera.yaw, 0.5);
        assert_eq!(app.camera.pitch, -0.25);
        assert_eq!(app.history.undo_len(), 0);
        assert!(app.selection.selected().is_none());
        assert_eq!(app.scene_path, Some(path.clone()));
        let _ = std::fs::remove_file(&path);
    }

    /// Si la escena no es válida (versión desconocida), la carga falla y
    /// no toca nada: ni el mundo ni la ruta de guardado.
    #[test]
    fn load_scene_failure_keeps_the_world() {
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        let before = app.world.entities().len();
        let path = temp_scene_path("atomic");
        std::fs::write(&path, r#"{"version": 99, "entities": []}"#)
            .expect("escribir la escena de prueba");
        assert!(app.load_scene_from(&path).is_err());
        assert_eq!(app.world.entities().len(), before, "el mundo no cambia");
        assert_eq!(app.scene_path, None, "la ruta actual no cambia");
        let _ = std::fs::remove_file(&path);
    }

    /// Cargar una escena con mallas vuelve a pedir los handles vivos al
    /// renderer: la entidad queda con su `MeshRenderer` real y conserva
    /// el descriptor semántico para volver a guardarla.
    #[test]
    fn load_scene_resolves_mesh_sources_to_live_handles() {
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        let path = temp_scene_path("mesh");
        std::fs::write(
            &path,
            r#"{"version":1,"entities":[{"id":0,"name":"Cubo","mesh":"cube"}]}"#,
        )
        .expect("escribir la escena de prueba");
        app.load_scene_from(&path).expect("cargar la escena");
        assert_eq!(app.world.entities().len(), 1);
        let entity = app.world.entities()[0];
        assert!(app.world.mesh_renderer_of(entity).is_some());
        assert_eq!(
            app.world.mesh_source_of(entity),
            Some(gn_scene::MeshSource::Cube)
        );
        let _ = std::fs::remove_file(&path);
    }

    fn temp_project_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("gng_app_{}_{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// Un frame headless del panel Explorador sobre un `CentralPanel`
    /// de 300x600, sin ventana (mismo patrón que `hierarchy_frame`).
    fn explorer_frame(ctx: &egui::Context, app: &mut EditorApp, time: f64) -> egui::FullOutput {
        explorer_frame_with_events(ctx, app, Vec::new(), time)
    }

    /// Igual, con eventos de entrada (para simular clicks y arrastres).
    fn explorer_frame_with_events(
        ctx: &egui::Context,
        app: &mut EditorApp,
        events: Vec<egui::Event>,
        time: f64,
    ) -> egui::FullOutput {
        let input = egui::RawInput {
            events,
            time: Some(time),
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(300.0, 600.0),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| app.explorer_panel(ui));
        });
        output.textures_delta.clear();
        output
    }

    /// El Explorador pinta el proyecto en árbol de carpetas + cuadrícula
    /// de contenido, navega carpetas, filtra con el buscador y pliega el
    /// árbol.
    #[test]
    fn explorer_shows_project_tree_grid_and_folds() {
        let dir = temp_project_dir("explorer_tree");
        crate::project::Project::create(&dir, "Demo").expect("crear proyecto");
        std::fs::write(dir.join("escena.zen"), "{}").expect("escena");
        std::fs::create_dir_all(dir.join("assets/sub")).expect("carpetas");
        std::fs::write(dir.join("assets/tex.png"), "x").expect("imagen");
        std::fs::write(dir.join("assets/sub/hondo.zen"), "{}").expect("escena honda");

        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        app.open_project_from(&dir).expect("abrir proyecto");
        let ctx = egui::Context::default();
        for step in 0..3 {
            let _ = explorer_frame(&ctx, &mut app, step as f64 * 0.016);
        }
        let texts = output_texts(&explorer_frame(&ctx, &mut app, 0.064));
        let root_name = dir
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .expect("nombre de la carpeta del proyecto");
        assert!(
            texts.iter().any(|text| text == &root_name),
            "la raíz del árbol es la carpeta del proyecto («{root_name}»): {texts:?}"
        );
        assert!(texts.iter().any(|text| text == "escena.zen"), "{texts:?}");
        assert!(texts.iter().any(|text| text == "assets"), "{texts:?}");
        assert!(
            !texts.iter().any(|text| text == "tex.png"),
            "sin entrar en la carpeta no se ve su contenido: {texts:?}"
        );
        assert!(
            texts.iter().any(|text| text == "3 elementos"),
            "contador discreto de la carpeta actual: {texts:?}"
        );

        // Navegar a assets muestra su contenido en la cuadrícula.
        app.explorer
            .set_current_dir(std::path::PathBuf::from("assets"));
        let texts = output_texts(&explorer_frame(&ctx, &mut app, 0.08));
        assert!(texts.iter().any(|text| text == "tex.png"), "{texts:?}");
        assert!(texts.iter().any(|text| text == "sub"), "{texts:?}");

        // El buscador filtra el contenido de la carpeta actual.
        app.explorer
            .set_current_dir(std::path::PathBuf::from("assets/sub"));
        app.explorer.set_search("hon".into());
        let texts = output_texts(&explorer_frame(&ctx, &mut app, 0.096));
        assert!(texts.iter().any(|text| text == "hondo.zen"), "{texts:?}");

        // Plegar assets en el árbol oculta su subárbol de la izquierda
        // (vuelta a la raíz para que «sub» solo pueda salir del árbol).
        app.explorer.set_search(String::new());
        app.explorer.set_current_dir(std::path::PathBuf::new());
        app.explorer.toggle(std::path::Path::new("assets"));
        let texts = output_texts(&explorer_frame(&ctx, &mut app, 0.112));
        assert!(
            texts.iter().any(|text| text == "assets"),
            "la carpeta sigue"
        );
        assert!(
            !texts.iter().any(|text| text == "sub"),
            "la subcarpeta plegada no se pinta en el árbol: {texts:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// El contador del pie no pisa ningún texto del panel: con el árbol
    /// desbordando (muchas carpetas expandidas), va abajo a la derecha,
    /// a la derecha de la columna del árbol.
    #[test]
    fn explorer_counter_stays_out_of_the_tree() {
        let dir = temp_project_dir("explorer_footer");
        crate::project::Project::create(&dir, "Demo").expect("crear proyecto");
        for index in 0..40 {
            std::fs::create_dir_all(dir.join(format!("assets/sub{index}"))).expect("carpetas");
        }
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        app.open_project_from(&dir).expect("abrir proyecto");
        let ctx = egui::Context::default();
        for step in 0..3 {
            let _ = explorer_frame(&ctx, &mut app, step as f64 * 0.016);
        }
        let output = explorer_frame(&ctx, &mut app, 0.064);
        let mut counter: Option<egui::Rect> = None;
        let mut others: Vec<egui::Rect> = Vec::new();
        for clipped in &output.shapes {
            let egui::epaint::Shape::Text(text) = &clipped.shape else {
                continue;
            };
            let rect = egui::Rect::from_min_size(text.pos, text.galley.size());
            if text.galley.text().ends_with(" elementos") {
                counter = Some(rect);
            } else {
                others.push(rect);
            }
        }
        let counter = counter.expect("contador pintado");
        for rect in others {
            assert!(
                !counter.intersects(rect),
                "el contador {counter:?} pisa el texto {rect:?}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Crear escena desde el Explorador escribe el archivo, lo deja en
    /// renombrado y al confirmar renombra en disco.
    #[test]
    fn explorer_creates_a_scene_and_renames_it() {
        let dir = temp_project_dir("explorer_create");
        crate::project::Project::create(&dir, "Demo").expect("crear proyecto");
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        app.open_project_from(&dir).expect("abrir proyecto");
        app.create_scene_in(std::path::Path::new(""));
        let created = dir.join("Nueva escena.zen");
        assert!(created.is_file(), "la escena nueva existe en disco");
        assert!(app.explorer.renaming().is_some(), "se empieza a renombrar");
        if let Some(renaming) = app.explorer.renaming_mut() {
            renaming.buffer = "nivel".into();
        }
        app.finish_explorer_rename(true);
        assert!(dir.join("nivel.zen").is_file(), "renombrada en disco");
        assert!(!created.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Mover la escena abierta a otra carpeta actualiza su ruta activa.
    #[test]
    fn moving_the_open_scene_updates_its_path() {
        let dir = temp_project_dir("move_scene");
        crate::project::Project::create(&dir, "Demo").expect("crear proyecto");
        std::fs::create_dir_all(dir.join("scenes")).expect("carpeta");
        let scene = dir.join("scenes/nivel.zen");
        std::fs::write(&scene, r#"{"version":1,"entities":[]}"#).expect("escena");
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        app.open_project_from(&dir).expect("abrir proyecto");
        app.load_scene_from(&scene).expect("abrir la escena");
        app.move_entry_to(
            std::path::Path::new("scenes/nivel.zen"),
            std::path::Path::new(""),
        );
        assert!(dir.join("nivel.zen").is_file(), "movida a la raíz");
        assert!(!scene.exists());
        assert_eq!(
            app.scene_path,
            Some(dir.join("nivel.zen")),
            "la ruta activa sigue al archivo movido"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Mover una carpeta con la escena abierta dentro también la sigue.
    #[test]
    fn moving_a_folder_updates_the_open_scene_inside() {
        let dir = temp_project_dir("move_folder");
        crate::project::Project::create(&dir, "Demo").expect("crear proyecto");
        std::fs::create_dir_all(dir.join("scenes/sub")).expect("carpeta");
        let scene = dir.join("scenes/sub/nivel.zen");
        std::fs::write(&scene, r#"{"version":1,"entities":[]}"#).expect("escena");
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        app.open_project_from(&dir).expect("abrir proyecto");
        app.load_scene_from(&scene).expect("abrir la escena");
        app.move_entry_to(std::path::Path::new("scenes/sub"), std::path::Path::new(""));
        assert_eq!(
            app.scene_path,
            Some(dir.join("sub/nivel.zen")),
            "la ruta activa sigue dentro de la carpeta movida"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// No se mueve encima de un nombre que ya existe: nada cambia.
    #[test]
    fn moving_onto_an_existing_name_is_refused() {
        let dir = temp_project_dir("move_collision");
        crate::project::Project::create(&dir, "Demo").expect("crear proyecto");
        std::fs::create_dir_all(dir.join("scenes")).expect("carpeta");
        std::fs::write(dir.join("a.zen"), "uno").expect("en la raíz");
        std::fs::write(dir.join("scenes/a.zen"), "dos").expect("en scenes");
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        app.open_project_from(&dir).expect("abrir proyecto");
        app.move_entry_to(
            std::path::Path::new("scenes/a.zen"),
            std::path::Path::new(""),
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("a.zen")).expect("leer"),
            "uno",
            "el destino no se pisa"
        );
        assert!(dir.join("scenes/a.zen").is_file(), "el origen sigue ahí");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Rescanear tras recuperar el foco (o tras operaciones) recoge los
    /// archivos copiados desde el sistema operativo sin reiniciar.
    #[test]
    fn rescan_explorer_picks_up_new_files() {
        let dir = temp_project_dir("rescan");
        crate::project::Project::create(&dir, "Demo").expect("crear proyecto");
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        app.open_project_from(&dir).expect("abrir proyecto");
        std::fs::create_dir_all(dir.join("assets/models")).expect("carpeta");
        std::fs::write(dir.join("assets/models/avocado.glb"), "x").expect("modelo");
        app.rescan_explorer();
        let tree = app.explorer_tree.as_ref().expect("árbol escaneado");
        let model = tree
            .find(std::path::Path::new("assets/models/avocado.glb"))
            .expect("el modelo copiado aparece");
        assert_eq!(model.kind, ProjectFileKind::Model);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Modelo glTF mínimo (un triángulo) con el buffer incrustado: sirve
    /// para probar la carga real sin depender de binarios externos.
    const TRIANGLE_GLTF: &str = r#"{
        "asset": { "version": "2.0" },
        "buffers": [{ "byteLength": 42,
            "uri": "data:application/octet-stream;base64,AAAAAAAAAAAAAAAAAACAPwAAAAAAAAAAAAAAAAAAgD8AAAAAAAABAAIA" }],
        "bufferViews": [
            { "buffer": 0, "byteOffset": 0, "byteLength": 36, "target": 34962 },
            { "buffer": 0, "byteOffset": 36, "byteLength": 6, "target": 34963 }
        ],
        "accessors": [
            { "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
              "min": [0.0, 0.0, 0.0], "max": [1.0, 1.0, 0.0] },
            { "bufferView": 1, "componentType": 5123, "count": 3, "type": "SCALAR" }
        ],
        "meshes": [{ "primitives": [{ "attributes": { "POSITION": 0 }, "indices": 1 }] }],
        "nodes": [{ "mesh": 0 }],
        "scenes": [{ "nodes": [0] }],
        "scene": 0
    }"#;

    fn model_with_two_primitives() -> gn_assets::ModelData {
        let primitive = |offset: f32| gn_assets::PrimitiveData {
            positions: vec![
                [offset, 0.0, 0.0],
                [offset + 1.0, 0.0, 0.0],
                [offset, 1.0, 0.0],
            ],
            normals: vec![[0.0, 0.0, 1.0]; 3],
            uvs: vec![[0.0, 0.0]; 3],
            indices: vec![0, 1, 2],
            material: 0,
        };
        gn_assets::ModelData {
            primitives: vec![primitive(0.0), primitive(10.0)],
            materials: Vec::new(),
            images: Vec::new(),
            nodes: Vec::new(),
            aabb: (gn_math::Vec3::ZERO, gn_math::Vec3::ONE),
            image_decode_ms: 0.0,
            images_decoded: 0,
        }
    }

    #[test]
    fn merge_primitives_offsets_indices() {
        let (positions, normals, uvs, indices) = merge_primitives(&model_with_two_primitives());
        assert_eq!(positions.len(), 6, "no se pierde ningún vértice");
        assert_eq!(normals.len(), 6);
        assert_eq!(uvs.len(), 6);
        assert_eq!(
            indices,
            vec![0, 1, 2, 3, 4, 5],
            "los índices de la segunda primitiva se desplazan"
        );
    }

    #[test]
    fn dropping_a_model_creates_an_entity_with_mesh_and_source() {
        let dir = temp_project_dir("drop_model");
        crate::project::Project::create(&dir, "Demo").expect("crear proyecto");
        std::fs::create_dir_all(dir.join("assets/models")).expect("carpeta");
        std::fs::write(dir.join("assets/models/tri.gltf"), TRIANGLE_GLTF).expect("modelo");
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        app.open_project_from(&dir).expect("abrir proyecto");
        let before = app.world.entities().len();

        app.drop_model_into_hierarchy(std::path::Path::new("assets/models/tri.gltf"), None);
        assert_eq!(app.world.entities().len(), before + 1);
        let entity = *app.world.entities().last().expect("entidad nueva");
        assert_eq!(app.world.name_of(entity).as_deref(), Some("tri"));
        assert_eq!(
            app.world.mesh_source_of(entity),
            Some(gn_scene::MeshSource::Model("assets/models/tri.gltf".into()))
        );
        assert!(app.world.mesh_renderer_of(entity).is_some());
        assert_eq!(
            app.world.transform_of(entity),
            Some(gn_scene::Transform::default()),
            "la entidad nace en el origen"
        );
        assert_eq!(app.selection.selected(), Some(entity), "queda seleccionada");

        // La caché por ruta evita releer el archivo: la segunda entidad
        // comparte el mismo handle de malla.
        app.drop_model_into_hierarchy(std::path::Path::new("assets/models/tri.gltf"), None);
        assert_eq!(app.model_cache.len(), 1, "una sola entrada en caché");
        let second = *app.world.entities().last().expect("segunda entidad");
        assert_eq!(app.world.name_of(second).as_deref(), Some("tri 2"));
        assert_eq!(
            app.world.mesh_renderer_of(second).map(|mesh| mesh.mesh),
            app.world.mesh_renderer_of(entity).map(|mesh| mesh.mesh),
            "el mismo modelo comparte la malla subida"
        );

        app.history
            .undo(&mut app.world, &mut app.registry)
            .expect("deshacer la última creación");
        assert_eq!(app.world.entities().len(), before + 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dropping_a_model_on_an_entity_creates_a_child() {
        let dir = temp_project_dir("drop_child");
        crate::project::Project::create(&dir, "Demo").expect("crear proyecto");
        std::fs::create_dir_all(dir.join("assets/models")).expect("carpeta");
        std::fs::write(dir.join("assets/models/tri.gltf"), TRIANGLE_GLTF).expect("modelo");
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        app.open_project_from(&dir).expect("abrir proyecto");
        let parent = find_demo(&app, app.i18n.t(TextKey::DemoCube));

        app.drop_model_into_hierarchy(std::path::Path::new("assets/models/tri.gltf"), Some(parent));
        let entity = *app.world.entities().last().expect("entidad nueva");
        assert_eq!(app.world.parent_of(entity), Some(parent));
        assert!(app.world.children(parent).contains(&entity));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Guardar y recargar una escena con un modelo conserva la referencia
    /// relativa (sin vértices incrustados) y resuelve la malla por ruta.
    #[test]
    fn scene_with_a_model_roundtrips_by_relative_reference() {
        let dir = temp_project_dir("model_roundtrip");
        crate::project::Project::create(&dir, "Demo").expect("crear proyecto");
        std::fs::create_dir_all(dir.join("assets/models")).expect("carpeta");
        std::fs::write(dir.join("assets/models/tri.gltf"), TRIANGLE_GLTF).expect("modelo");
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        app.open_project_from(&dir).expect("abrir proyecto");
        app.drop_model_into_hierarchy(std::path::Path::new("assets/models/tri.gltf"), None);
        let saved = dir.join("scenes/modelo.zen");
        app.save_scene_to(&saved).expect("guardar");

        // El JSON guarda la ruta relativa como texto, sin datos del modelo.
        let text = std::fs::read_to_string(&saved).expect("leer");
        assert!(
            text.contains(r#""mesh": "assets/models/tri.gltf""#),
            "{text}"
        );

        let before = app.world.entities().len();
        app.load_scene_from(&saved).expect("recargar");
        assert_eq!(app.world.entities().len(), before);
        let loaded = app
            .world
            .entities()
            .into_iter()
            .find(|entity| app.world.name_of(*entity).as_deref() == Some("tri"))
            .expect("modelo recargado");
        assert_eq!(
            app.world.mesh_source_of(loaded),
            Some(gn_scene::MeshSource::Model("assets/models/tri.gltf".into()))
        );
        assert!(app.world.mesh_renderer_of(loaded).is_some());
        assert_eq!(app.model_cache.len(), 1, "la caché por ruta se mantiene");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Un arrastre real sobre una tarjeta del Explorador deja payload de
    /// DnD (el bug: la tarjeta no tenía sentido de arrastre y nunca
    /// empezaba el drag).
    #[test]
    fn dragging_an_explorer_card_sets_a_dnd_payload() {
        let dir = temp_project_dir("drag_payload");
        crate::project::Project::create(&dir, "Demo").expect("crear proyecto");
        std::fs::write(dir.join("modelo.gltf"), TRIANGLE_GLTF).expect("modelo");
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        app.open_project_from(&dir).expect("abrir proyecto");
        let ctx = egui::Context::default();
        for step in 0..3 {
            let _ = explorer_frame(&ctx, &mut app, step as f64 * 0.016);
        }
        let rect = app
            .explorer_layout
            .iter()
            .find(|(path, _)| path == std::path::Path::new("modelo.gltf"))
            .map(|(_, rect)| *rect)
            .expect("tarjeta del modelo en la cuadrícula");
        let center = rect.center();
        let modifiers = egui::Modifiers::default();
        let _ = explorer_frame_with_events(
            &ctx,
            &mut app,
            vec![egui::Event::PointerMoved(center)],
            0.064,
        );
        let _ = explorer_frame_with_events(
            &ctx,
            &mut app,
            vec![egui::Event::PointerButton {
                pos: center,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers,
            }],
            0.08,
        );
        let _ = explorer_frame_with_events(
            &ctx,
            &mut app,
            vec![egui::Event::PointerMoved(center + egui::vec2(24.0, 0.0))],
            0.096,
        );
        assert!(
            egui::DragAndDrop::has_payload_of_type::<std::path::PathBuf>(&ctx),
            "arrastrar una entrada debe dejar payload para poder soltarla"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Click real (mover, pulsar, soltar) en frames headless del Explorador.
    fn explorer_click(ctx: &egui::Context, app: &mut EditorApp, pos: egui::Pos2, time: f64) {
        let modifiers = egui::Modifiers::default();
        let _ = explorer_frame_with_events(ctx, app, vec![egui::Event::PointerMoved(pos)], time);
        let _ = explorer_frame_with_events(
            ctx,
            app,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers,
            }],
            time + 0.016,
        );
        let _ = explorer_frame_with_events(
            ctx,
            app,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers,
            }],
            time + 0.032,
        );
    }

    /// Navegar no deja nada azul: un click en una carpeta la abre sin
    /// seleccionarla, y el azul aparece solo al elegir un archivo (bug:
    /// la carpeta se quedaba seleccionada para siempre).
    #[test]
    fn tree_folder_click_navigates_without_selecting() {
        let dir = temp_project_dir("tree_select");
        crate::project::Project::create(&dir, "Demo").expect("crear proyecto");
        std::fs::create_dir_all(dir.join("scenes")).expect("carpeta");
        std::fs::write(dir.join("scenes/escena.zen"), "{}").expect("escena");
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        app.open_project_from(&dir).expect("abrir proyecto");
        let ctx = egui::Context::default();
        for step in 0..3 {
            let _ = explorer_frame(&ctx, &mut app, step as f64 * 0.016);
        }
        let rect_of = |app: &EditorApp, path: &str| {
            app.explorer_layout
                .iter()
                .find(|(entry, _)| entry == std::path::Path::new(path))
                .map(|(_, rect)| *rect)
                .unwrap_or_else(|| panic!("fila {path} dibujada"))
        };
        let scenes = rect_of(&app, "scenes").center();
        explorer_click(&ctx, &mut app, scenes, 0.064);
        assert_eq!(app.explorer.current_dir(), std::path::Path::new("scenes"));
        assert_eq!(app.explorer.selected(), None, "navegar no selecciona");
        // Un frame más para que el contenido ya pinte la carpeta nueva.
        let _ = explorer_frame(&ctx, &mut app, 0.112);

        // El archivo de dentro: al seleccionarlo, la carpeta deja de ser la
        // seleccionada aunque siga siendo la carpeta abierta.
        let file = rect_of(&app, "scenes/escena.zen").center();
        explorer_click(&ctx, &mut app, file, 0.128);
        assert_eq!(
            app.explorer.selected(),
            Some(std::path::Path::new("scenes/escena.zen"))
        );
        assert_eq!(app.explorer.current_dir(), std::path::Path::new("scenes"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Archivo soltado desde el sistema operativo (lo que entrega
    /// winit/eframe): se copia en la carpeta abierta, sin pisar, y queda
    /// seleccionado.
    #[test]
    fn dropping_os_files_imports_into_the_open_folder() {
        #[derive(Debug)]
        struct TestDroppedFile(std::path::PathBuf);

        impl egui::DroppedFile for TestDroppedFile {
            fn path(&self) -> &std::path::Path {
                &self.0
            }
            fn bytes(&self) -> Result<Vec<u8>, String> {
                Ok(Vec::new())
            }
        }

        let dir = temp_project_dir("os_drop");
        crate::project::Project::create(&dir, "Demo").expect("crear proyecto");
        let external_dir = std::env::temp_dir().join(format!("gng_ext_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&external_dir);
        std::fs::create_dir_all(&external_dir).expect("carpeta externa");
        let source = external_dir.join("externo.gltf");
        std::fs::write(&source, TRIANGLE_GLTF).expect("modelo externo");

        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        app.open_project_from(&dir).expect("abrir proyecto");
        app.explorer
            .set_current_dir(std::path::PathBuf::from("assets/models"));
        let ctx = egui::Context::default();
        for step in 0..3 {
            let _ = explorer_frame(&ctx, &mut app, step as f64 * 0.016);
        }
        let drop =
            |ctx: &egui::Context, app: &mut EditorApp, sources: &[&std::path::Path], time: f64| {
                let input = egui::RawInput {
                    time: Some(time),
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(300.0, 600.0),
                    )),
                    dropped_files: sources
                        .iter()
                        .map(|source| {
                            std::sync::Arc::new(TestDroppedFile(source.to_path_buf()))
                                as std::sync::Arc<dyn egui::DroppedFile + Send + Sync>
                        })
                        .collect(),
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| app.explorer_panel(ui));
                });
                output.textures_delta.clear();
            };
        drop(&ctx, &mut app, &[&source], 0.064);

        let imported = dir.join("assets/models/externo.gltf");
        assert!(imported.is_file(), "se copia a la carpeta abierta");
        assert_eq!(
            std::fs::read_to_string(&imported).expect("leer"),
            TRIANGLE_GLTF
        );
        assert!(source.exists(), "el original no se mueve");
        assert_eq!(
            app.explorer.selected(),
            Some(std::path::Path::new("assets/models/externo.gltf")),
            "lo importado queda seleccionado"
        );

        // Varios archivos a la vez y sin pisar: sufijo numérico.
        let segundo = external_dir.join("otro.gltf");
        std::fs::write(&segundo, TRIANGLE_GLTF).expect("segundo modelo");
        drop(&ctx, &mut app, &[&source, &segundo], 0.08);
        assert!(
            dir.join("assets/models/externo (1).gltf").is_file(),
            "el duplicado se renombra"
        );
        assert!(
            dir.join("assets/models/otro.gltf").is_file(),
            "el segundo archivo del mismo drop también se importa"
        );
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&external_dir);
    }

    /// La «Entidad vacía» nace sin componentes y su creación es
    /// deshacible: deshacer la borra y rehacer la recrea SIN Transform.
    #[test]
    fn empty_entity_has_no_components_and_is_undoable() {
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        let before = app.world.entities().len();
        let entity = app
            .execute_create_kind(CreateKind::Empty)
            .expect("crear entidad vacía");
        assert_eq!(app.world.entities().len(), before + 1);
        assert_eq!(app.world.transform_of(entity), None, "sin Transform");
        assert_eq!(app.world.mesh_renderer_of(entity), None, "sin malla");
        assert_eq!(app.world.directional_light_of(entity), None, "sin luz");
        assert!(
            app.world
                .name_of(entity)
                .unwrap_or_default()
                .contains("Entidad vacía")
        );

        app.history
            .undo(&mut app.world, &mut app.registry)
            .expect("deshacer");
        assert!(!app.world.contains(entity), "deshacer la borra");

        app.history
            .redo(&mut app.world, &mut app.registry)
            .expect("rehacer");
        let recreated = app
            .world
            .entities()
            .into_iter()
            .find(|candidate| {
                app.world
                    .name_of(*candidate)
                    .unwrap_or_default()
                    .contains("Entidad vacía")
            })
            .expect("recreada");
        assert_eq!(
            app.world.transform_of(recreated),
            None,
            "rehacer no le inventa un Transform"
        );
    }

    /// Añadir/quitar componentes desde el Inspector queda en el historial.
    #[test]
    fn component_changes_from_the_inspector_are_undoable() {
        use crate::inspector::ComponentKind;
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        let empty = app
            .execute_create_kind(CreateKind::Empty)
            .expect("crear vacía");
        assert_eq!(app.world.transform_of(empty), None);

        assert!(
            app.apply_component_change(empty, ComponentKind::Transform, true)
                .expect("añadir Transform")
        );
        assert!(app.world.transform_of(empty).is_some(), "Transform añadido");
        assert!(
            app.world.global_transform_of(empty).is_some(),
            "con su GlobalTransform"
        );

        assert!(
            app.apply_component_change(empty, ComponentKind::Mesh, true)
                .expect("añadir Mesh")
        );
        assert_eq!(
            app.world.mesh_source_of(empty),
            Some(gn_scene::MeshSource::Unassigned)
        );
        assert!(
            app.world.mesh_renderer_of(empty).is_none(),
            "malla vacía: no dibuja"
        );

        app.history
            .undo(&mut app.world, &mut app.registry)
            .expect("deshacer Mesh");
        assert_eq!(app.world.mesh_source_of(empty), None);
        app.history
            .undo(&mut app.world, &mut app.registry)
            .expect("deshacer Transform");
        assert_eq!(app.world.transform_of(empty), None);
        app.history
            .redo(&mut app.world, &mut app.registry)
            .expect("rehacer Transform");
        assert!(app.world.transform_of(empty).is_some());

        // Collider y Physics: se añaden, se editan y se deshacen igual.
        assert!(
            app.apply_component_change(empty, ComponentKind::Collider, true)
                .expect("añadir Collider")
        );
        assert!(app.world.collider_of(empty).is_some(), "Collider añadido");
        assert!(
            app.apply_component_change(empty, ComponentKind::Physics, true)
                .expect("añadir Physics")
        );
        assert!(app.world.physics_of(empty).is_some(), "Physics añadido");
        let collider = app.world.collider_of(empty).expect("collider");
        assert!(
            app.apply_inspector_edit_recorded(
                empty,
                InspectorEdit::SetCollider(gn_scene::Collider {
                    friction: 0.9,
                    ..collider
                })
            )
            .expect("editar fricción")
        );
        assert_eq!(
            app.world
                .collider_of(empty)
                .map(|collider| collider.friction),
            Some(0.9)
        );
        app.history
            .undo(&mut app.world, &mut app.registry)
            .expect("deshacer la edición");
        assert_eq!(app.world.collider_of(empty), Some(collider));
        app.history
            .undo(&mut app.world, &mut app.registry)
            .expect("deshacer Physics");
        assert!(app.world.physics_of(empty).is_none());
        app.history
            .undo(&mut app.world, &mut app.registry)
            .expect("deshacer Collider");
        assert!(app.world.collider_of(empty).is_none());
        app.history
            .redo(&mut app.world, &mut app.registry)
            .expect("rehacer Collider");
        assert!(app.world.collider_of(empty).is_some());
    }

    /// Modo Play: el Cubo 2 elevado en la escena por defecto cae por la
    /// gravedad y se apoya en el suelo del plano, sin atravesarlo.
    #[test]
    fn play_physics_makes_the_elevated_cube_fall() {
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        assert!(app.start_play(), "la escena por defecto arranca");
        let cube2 = app
            .play
            .as_ref()
            .expect("modo play")
            .world
            .entities()
            .into_iter()
            .find(|entity| {
                app.play
                    .as_ref()
                    .expect("modo play")
                    .world
                    .name_of(*entity)
                    .as_deref()
                    == Some(app.i18n.t(TextKey::DemoCubeSecond))
            })
            .expect("Cubo 2 en el snapshot");
        let before = app
            .play
            .as_ref()
            .expect("modo play")
            .world
            .transform_of(cube2)
            .expect("transform del Cubo 2")
            .translation
            .y;
        assert!((before - 3.0).abs() < 1e-3, "arranca elevado: {before}");
        // Dos segundos de simulación a paso fijo.
        for _ in 0..120 {
            app.play.as_mut().expect("modo play").fixed_update();
        }
        let after = app
            .play
            .as_ref()
            .expect("modo play")
            .world
            .transform_of(cube2)
            .expect("transform tras caer")
            .translation
            .y;
        assert!(after < 1.0, "el cubo elevado cae: {before} -> {after}");
        assert!(
            after > 0.4,
            "y se apoya en el suelo del plano sin atravesarlo: {after}"
        );
        // El mundo del editor no se ha tocado.
        let editor_cube2 = app
            .world
            .entities()
            .into_iter()
            .find(|entity| {
                app.world.name_of(*entity).as_deref() == Some(app.i18n.t(TextKey::DemoCubeSecond))
            })
            .expect("Cubo 2 del editor");
        assert!(
            (app.world
                .transform_of(editor_cube2)
                .expect("transform del editor")
                .translation
                .y
                - 3.0)
                .abs()
                < 1e-3,
            "el snapshot es una copia: el editor no cae"
        );
        app.stop_play();
        assert!(app.play.is_none());
    }

    /// El componente Mesh vacío sobrevive a guardar/cargar como "none".
    #[test]
    fn unassigned_mesh_serializes_as_none() {
        use crate::inspector::ComponentKind;
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        let empty = app
            .execute_create_kind(CreateKind::Empty)
            .expect("crear vacía");
        app.apply_component_change(empty, ComponentKind::Mesh, true)
            .expect("añadir Mesh");
        let path = temp_scene_path("mesh_none");
        app.save_scene_to(&path).expect("guardar");
        let text = std::fs::read_to_string(&path).expect("leer");
        assert!(text.contains(r#""mesh": "none""#), "{text}");

        app.load_scene_from(&path).expect("recargar");
        let loaded = app
            .world
            .entities()
            .into_iter()
            .find(|entity| {
                app.world.mesh_source_of(*entity) == Some(gn_scene::MeshSource::Unassigned)
            })
            .expect("la malla vacía se recarga");
        assert!(app.world.mesh_renderer_of(loaded).is_none());
        let _ = std::fs::remove_file(&path);
    }

    /// Asignar un modelo desde el componente Mesh usa la caché por ruta y
    /// queda en el historial.
    #[test]
    fn assigning_a_model_in_the_mesh_component_uses_the_cache() {
        let dir = temp_project_dir("mesh_assign");
        crate::project::Project::create(&dir, "Demo").expect("crear proyecto");
        std::fs::create_dir_all(dir.join("assets/models")).expect("carpeta");
        std::fs::write(dir.join("assets/models/tri.gltf"), TRIANGLE_GLTF).expect("modelo");
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        app.open_project_from(&dir).expect("abrir proyecto");
        let entity = app.execute_create_kind(CreateKind::Empty).expect("entidad");
        app.apply_component_change(entity, crate::inspector::ComponentKind::Mesh, true)
            .expect("añadir Mesh");
        assert_eq!(
            app.world.mesh_source_of(entity),
            Some(gn_scene::MeshSource::Unassigned)
        );

        let model = gn_scene::MeshSource::Model("assets/models/tri.gltf".into());
        assert!(
            app.apply_mesh_source_change(entity, model.clone())
                .expect("asignar")
        );
        assert_eq!(app.model_cache.len(), 1);
        let mesh = app.world.mesh_renderer_of(entity).expect("malla resuelta");
        assert_eq!(app.world.mesh_source_of(entity), Some(model.clone()));

        // Otra entidad con el mismo modelo reutiliza la caché.
        let other = app.execute_create_kind(CreateKind::Empty).expect("otra");
        assert!(
            app.apply_mesh_source_change(other, model)
                .expect("asignar a otra")
        );
        assert_eq!(app.model_cache.len(), 1, "una sola entrada en caché");
        assert_eq!(
            app.world
                .mesh_renderer_of(other)
                .map(|renderer| renderer.mesh),
            Some(mesh.mesh)
        );

        // Deshacer devuelve la segunda entidad a su estado anterior.
        app.history
            .undo(&mut app.world, &mut app.registry)
            .expect("deshacer");
        assert_eq!(app.world.mesh_source_of(other), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Asignar una primitiva desde el componente Mesh resuelve su handle y
    /// se deshace completa (fuente y malla).
    #[test]
    fn assigning_a_primitive_in_the_mesh_component_is_undoable() {
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        let entity = app.execute_create_kind(CreateKind::Empty).expect("entidad");
        assert!(
            app.apply_mesh_source_change(entity, gn_scene::MeshSource::Cube)
                .expect("asignar cubo")
        );
        assert_eq!(
            app.world.mesh_source_of(entity),
            Some(gn_scene::MeshSource::Cube)
        );
        assert!(app.world.mesh_renderer_of(entity).is_some());

        app.history
            .undo(&mut app.world, &mut app.registry)
            .expect("deshacer");
        assert_eq!(app.world.mesh_source_of(entity), None);
        assert!(app.world.mesh_renderer_of(entity).is_none());
    }

    /// El componente Mesh muestra la fuente asignada y ya no pinta los
    /// textos muertos de handles («Material: …»).
    #[test]
    fn mesh_component_shows_the_assigned_source() {
        gn_log::init();
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        let cube = find_demo(&app, app.i18n.t(TextKey::DemoCube));
        app.selection.select(Some(cube));
        let ctx = egui::Context::default();
        let mut seen: Vec<String> = Vec::new();
        for step in 0..3 {
            let (_, texts) = inspector_frame(&ctx, &mut app, Vec::new(), step as f64 * 0.016);
            seen = texts.into_iter().map(|(label, _)| label).collect();
        }
        assert!(seen.iter().any(|text| text == "Cubo 1"), "{seen:?}");
        assert!(
            !seen.iter().any(|text| text.contains("Material")),
            "sin textos muertos: {seen:?}"
        );
    }

    /// Mientras se arrastran archivos externos sobre el panel, se pinta el
    /// aviso de zona válida (texto desde i18n).
    #[test]
    fn hovering_external_files_highlights_the_explorer() {
        let dir = temp_project_dir("os_hover");
        crate::project::Project::create(&dir, "Demo").expect("crear proyecto");
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        app.open_project_from(&dir).expect("abrir proyecto");
        let ctx = egui::Context::default();
        for step in 0..3 {
            let _ = explorer_frame(&ctx, &mut app, step as f64 * 0.016);
        }
        let input = egui::RawInput {
            time: Some(0.064),
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(300.0, 600.0),
            )),
            events: vec![egui::Event::PointerMoved(egui::pos2(150.0, 300.0))],
            hovered_files: vec![egui::HoveredFile {
                path: None,
                mime: String::new(),
            }],
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| app.explorer_panel(ui));
        });
        output.textures_delta.clear();
        let texts = output_texts(&output);
        assert!(
            texts.iter().any(|text| text == "Soltar para importar aquí"),
            "{texts:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Abrir una carpeta que no es proyecto falla y no deja estado a medias.
    #[test]
    fn opening_a_non_project_folder_fails_and_keeps_state() {
        let dir = temp_project_dir("explorer_bad");
        std::fs::create_dir_all(&dir).expect("carpeta");
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        assert!(app.open_project_from(&dir).is_err());
        assert!(app.project.is_none());
        assert!(app.explorer_tree.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// El aviso de cambios sigue las ediciones del mundo, no la cámara, y
    /// guardar lo limpia.
    #[test]
    fn unsaved_changes_follow_world_edits_and_saving() {
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        assert!(
            !app.has_unsaved_changes(),
            "recién arrancado no hay cambios"
        );
        app.camera.position.x += 1.0;
        assert!(
            !app.has_unsaved_changes(),
            "mover la cámara no es una edición"
        );
        let cube = find_demo(&app, app.i18n.t(TextKey::DemoCube));
        let transform = app.world.transform_of(cube).expect("transform del cubo");
        app.world
            .insert(
                cube,
                gn_scene::Transform {
                    translation: transform.translation + gn_math::Vec3::X,
                    ..transform
                },
            )
            .expect("mover el cubo");
        assert!(app.has_unsaved_changes(), "mover una entidad sí es edición");
        let path = temp_scene_path("dirty");
        app.save_scene_to(&path).expect("guardar");
        assert!(!app.has_unsaved_changes(), "guardar limpia el aviso");
        let _ = std::fs::remove_file(&path);
    }

    /// Cambiar de escena con cambios sin guardar queda pendiente del aviso
    /// (no se aplica) hasta que se elige; descartar aplica la acción.
    #[test]
    fn switching_scene_with_unsaved_changes_waits_for_the_choice() {
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        let cube = find_demo(&app, app.i18n.t(TextKey::DemoCube));
        let transform = app.world.transform_of(cube).expect("transform del cubo");
        app.world
            .insert(
                cube,
                gn_scene::Transform {
                    translation: transform.translation + gn_math::Vec3::Y,
                    ..transform
                },
            )
            .expect("mover el cubo");
        let target = temp_scene_path("switch_target");
        std::fs::write(
            &target,
            r#"{"version":1,"entities":[{"id":0,"name":"Luz","light":{"color":[1.0,1.0,1.0],"intensity":1.0,"casts_shadow":true}}]}"#,
        )
        .expect("escribir la escena destino");
        let before = app.world.entities().len();

        app.request_switch(PendingFileAction::OpenScene(target.clone()));
        assert!(app.pending_switch.is_some(), "con cambios se espera");
        assert_eq!(
            app.world.entities().len(),
            before,
            "todavía no se ha cargado nada"
        );

        // Descartar = aplicar sin guardar.
        let action = app.pending_switch.take().expect("acción pendiente");
        app.apply_switch(action);
        assert_eq!(app.world.entities().len(), 1, "la escena destino se cargó");
        assert_eq!(app.scene_path, Some(target.clone()));
        assert!(
            !app.has_unsaved_changes(),
            "lo cargado es el nuevo punto de partida"
        );
        let _ = std::fs::remove_file(&target);
    }

    /// Sin cambios pendientes, cambiar de escena se aplica en el acto.
    #[test]
    fn switching_scene_without_changes_applies_immediately() {
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        let target = temp_scene_path("switch_clean");
        std::fs::write(
            &target,
            r#"{"version":1,"entities":[{"id":0,"name":"Luz","light":{"color":[1.0,1.0,1.0],"intensity":1.0,"casts_shadow":true}}]}"#,
        )
        .expect("escribir la escena destino");
        app.request_switch(PendingFileAction::OpenScene(target.clone()));
        assert!(app.pending_switch.is_none());
        assert_eq!(app.world.entities().len(), 1);
        let _ = std::fs::remove_file(&target);
    }

    /// Abrir un proyecto carga su escena principal (`scenes/principal.zen`)
    /// y aplica las opciones guardadas en su manifiesto.
    #[test]
    fn opening_a_project_loads_its_main_scene() {
        let dir = temp_project_dir("main_scene");
        let mut project = crate::project::Project::create(&dir, "Demo").expect("crear proyecto");
        project.set_show_colliders(true).expect("guardar opción");
        std::fs::write(
            dir.join("scenes/principal.zen"),
            r#"{"version":1,"entities":[{"id":0,"name":"Luz","light":{"color":[1.0,1.0,1.0],"intensity":1.0,"casts_shadow":true}}]}"#,
        )
        .expect("escena principal");
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        assert!(!app.show_colliders, "por defecto, desactivado");
        app.apply_switch(PendingFileAction::OpenProject(dir.clone()));
        assert_eq!(app.project.as_ref().map(|p| p.name()), Some("Demo"));
        assert!(
            app.show_colliders,
            "la opción guardada en el proyecto se aplica al abrirlo"
        );
        assert_eq!(
            app.world.entities().len(),
            1,
            "la escena principal se cargó"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Crear un proyecto deja manifiesto, `scenes/principal.zen` y lo abre.
    #[test]
    fn creating_a_project_makes_manifest_and_main_scene() {
        let dir = temp_project_dir("new_project");
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        app.apply_switch(PendingFileAction::NewProject(dir.clone()));
        assert!(dir.join("project.zenproj").is_file());
        assert!(dir.join("scenes/principal.zen").is_file());
        assert!(
            dir.join("assets/models").is_dir(),
            "la estructura de assets se crea con el proyecto"
        );
        assert!(app.project.is_some(), "el proyecto queda abierto");
        assert_eq!(
            app.scene_path.as_deref(),
            Some(dir.join("scenes/principal.zen").as_path()),
            "la escena principal queda abierta"
        );
        // La escena principal nace con la escena por defecto del editor
        // (cinco entidades, cámara principal incluida), no vacía.
        assert_eq!(
            app.world.entities().len(),
            5,
            "la escena principal es la escena por defecto"
        );
        let main_camera = app.world.active_camera().expect("cámara principal");
        assert!(
            app.world
                .camera_of(main_camera)
                .is_some_and(|camera| camera.is_main),
            "la cámara de la escena por defecto está marcada como principal"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Una pasada completa de paneles no puede pintar avisos de choque de
    /// IDs de egui: la Jerarquía y el Explorador compartían el id
    /// automático de su ScrollArea y egui los marcaba en rojo.
    #[test]
    fn full_panel_pass_has_no_id_clashes() {
        let dir = temp_project_dir("id_clash");
        crate::project::Project::create(&dir, "Demo").expect("crear proyecto");
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        app.open_project_from(&dir).expect("abrir proyecto");
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            time: Some(0.0),
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 720.0),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| app.editor_panels(ui));
        });
        output.textures_delta.clear();
        let texts = output_texts(&output);
        assert!(
            !texts
                .iter()
                .any(|text| text.contains("use of ScrollArea") || text.contains("ID clashes")),
            "egui pinta un choque de IDs: {texts:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_exit_after_frames_cases() {
        assert_eq!(parse_exit_after_frames(&[]), Ok(None));
        assert_eq!(
            parse_exit_after_frames(&["--exit-after-frames".into(), "5".into()]),
            Ok(Some(5))
        );
        assert!(
            parse_exit_after_frames(&["--exit-after-frames".into()])
                .err()
                .is_some_and(|err| err.contains("necesita un valor"))
        );
        assert!(
            parse_exit_after_frames(&["--exit-after-frames".into(), "0".into()])
                .err()
                .is_some_and(|err| err.contains(">= 1"))
        );
        assert!(
            parse_exit_after_frames(&["--exit-after-frames".into(), "abc".into()])
                .err()
                .is_some_and(|err| err.contains("entero"))
        );
        assert!(
            parse_exit_after_frames(&["--nope".into()])
                .err()
                .is_some_and(|err| err.contains("no reconocido"))
        );
    }

    #[test]
    fn winit_code_covers_movement_keys() {
        use egui::Key as E;
        let cases = [
            (E::W, KeyCode::KeyW),
            (E::A, KeyCode::KeyA),
            (E::S, KeyCode::KeyS),
            (E::D, KeyCode::KeyD),
            (E::Space, KeyCode::Space),
            (E::E, KeyCode::KeyE),
            (E::ControlLeft, KeyCode::ControlLeft),
            (E::C, KeyCode::KeyC),
            (E::Q, KeyCode::KeyQ),
            (E::ShiftLeft, KeyCode::ShiftLeft),
        ];
        for (egui_key, expected) in cases {
            assert_eq!(winit_code(egui_key), Some(expected), "{egui_key:?}");
            assert!(
                gn_platform::MOVEMENT_KEYS.contains(&expected),
                "{expected:?} debe estar en MOVEMENT_KEYS"
            );
        }
        assert_eq!(winit_code(E::F1), None);
        assert_eq!(winit_code(E::ShiftRight), None);
    }

    #[test]
    fn texture_recreate_only_on_size_change() {
        assert!(texture_recreate_needed((0, 0), (980, 673)));
        assert!(texture_recreate_needed((980, 673), (980, 780)));
        assert!(texture_recreate_needed((980, 780), (800, 780)));
        assert!(!texture_recreate_needed((980, 780), (980, 780)));
    }

    #[test]
    fn choose_delta_prefers_relative_motion() {
        assert_eq!(choose_delta((3.0, -2.0), (9.0, 9.0)), (3.0, -2.0));
        assert_eq!(choose_delta((0.0, 0.0), (9.0, 9.0)), (9.0, 9.0));
        assert_eq!(choose_delta((0.0, 0.0), (0.0, 0.0)), (0.0, 0.0));
    }

    /// La escena demo dibuja algo en el centro y el fondo en la esquina,
    /// sin ventana: el mismo camino offscreen que usa el Viewport.
    #[test]
    fn demo_scene_renders_offscreen() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let renderer = app.renderer.as_mut().expect("renderer creado");
        let lights = directional_lights_for_renderer(&app.world);
        renderer.set_lights(&lights, 0.15);
        let image = renderer
            .render_offscreen(64, 64, &app.camera, &app.draw_items)
            .expect("render offscreen de la escena demo");
        let pixel = |x: u32, y: u32| {
            let index = ((y * image.width + x) * 4) as usize;
            [
                image.rgba[index],
                image.rgba[index + 1],
                image.rgba[index + 2],
            ]
        };
        let corner = pixel(2, 2);
        let center = pixel(32, 32);
        assert_ne!(center, corner, "el centro debe diferir del fondo");
        gn_log::assert_clean("test demo_scene_renders_offscreen");
    }

    /// 5c.1 (regresión): el editor tal como se construye en la app real
    /// (`EditorApp::new`, sin tocar el flag) proyecta la sombra de los cubos
    /// sobre el plano en el render del Viewport. Comprueba píxeles
    /// oscurecidos en la huella esperada (franja junto a las bases, hacia la
    /// izquierda y el frente; medido con la escena por defecto actual a
    /// 800x600: bbox (298,235)-(463,371)) frente al mismo render con las
    /// sombras apagadas a propósito, y ninguno aclarado. Con el flag apagado
    /// en la construcción (el arreglo provisional de D81) no hay ningún
    /// píxel oscurecido y este test falla. Los tiempos por render se
    /// imprimen para la medición de coste debug/release (mismo tamaño
    /// en las dos pasadas).
    #[test]
    fn demo_scene_viewport_shows_cube_shadow() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let light = app.world.directional_light();
        let renderer = app.renderer.as_mut().expect("renderer creado");
        // Misma llamada que `render_viewport`: luz del mundo y ruta
        // offscreen con contorno (sin selección en esta prueba).
        let render =
            |renderer: &mut Renderer, camera: &gn_core::Camera, draw_items: &[DrawItem]| {
                if let Some(light) = light {
                    renderer.set_lights(
                        &[gn_rhi::DirectionalLightData {
                            direction: light.direction,
                            color: light.color,
                            intensity: light.intensity,
                            casts_shadow: light.casts_shadow,
                        }],
                        0.15,
                    );
                }
                let started = std::time::Instant::now();
                let image = renderer
                    .render_offscreen_with_outline(800, 600, camera, draw_items, None)
                    .expect("render offscreen de la escena demo");
                (image, started.elapsed().as_secs_f64() * 1000.0)
            };
        let _ = render(renderer, &app.camera, &app.draw_items);
        let (as_constructed, ms_as_constructed) = render(renderer, &app.camera, &app.draw_items);
        renderer.set_shadows_enabled(false);
        let _ = render(renderer, &app.camera, &app.draw_items);
        let (shadows_off, ms_shadows_off) = render(renderer, &app.camera, &app.draw_items);
        eprintln!(
            "shadow_timing_ms: as_constructed={ms_as_constructed:.2} shadows_off={ms_shadows_off:.2}"
        );

        let mut darkened = 0usize;
        let mut brightened = 0usize;
        let (mut min_x, mut min_y) = (u32::MAX, u32::MAX);
        let (mut max_x, mut max_y) = (0u32, 0u32);
        for y in 0..as_constructed.height {
            for x in 0..as_constructed.width {
                let index = ((y * as_constructed.width + x) * 4) as usize;
                let mut darken = 0i32;
                let mut lighten = 0i32;
                for channel in 0..3 {
                    let off = shadows_off.rgba[index + channel] as i32;
                    let on = as_constructed.rgba[index + channel] as i32;
                    darken = darken.max(off - on);
                    lighten = lighten.max(on - off);
                }
                if darken > 10 {
                    darkened += 1;
                    min_x = min_x.min(x);
                    max_x = max_x.max(x);
                    min_y = min_y.min(y);
                    max_y = max_y.max(y);
                }
                if lighten > 10 {
                    brightened += 1;
                }
            }
        }
        assert!(
            darkened >= 1000,
            "el Viewport debe mostrar la sombra del cubo: pixeles oscurecidos={darkened} (esperados >= 1000 en la huella), aclarados={brightened}, bbox=({min_x},{min_y})-({max_x},{max_y})"
        );
        assert_eq!(
            brightened, 0,
            "activar las sombras solo oscurece: aclarados={brightened}"
        );
        assert!(
            min_x >= 270 && max_x <= 490 && min_y >= 210 && max_y <= 395,
            "las sombras deben caer junto a las bases de los cubos, hacia la izquierda y el frente: bbox=({min_x},{min_y})-({max_x},{max_y})"
        );
        gn_log::assert_clean("test demo_scene_viewport_shows_cube_shadow");
    }

    /// D85: con el cubo seleccionado, la composición pinta el anillo blanco
    /// alrededor de su silueta y no toca ningún otro píxel.
    #[test]
    fn selection_outline_paints_white_ring_around_cube() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let cube = app
            .world
            .entities()
            .into_iter()
            .find(|entity| {
                app.world.name_of(*entity).as_deref() == Some(app.i18n.t(TextKey::DemoCube))
            })
            .expect("la escena demo tiene un Cubo");
        app.selection.select(Some(cube));

        let renderer = app.renderer.as_mut().expect("renderer creado");
        let lights = directional_lights_for_renderer(&app.world);
        renderer.set_lights(&lights, 0.15);
        let plain = renderer
            .render_offscreen(320, 240, &app.camera, &app.draw_items)
            .expect("render offscreen de la escena demo");
        let before = plain.rgba.clone();
        let items = crate::selection::pick_items(&app.world);
        let spec = crate::outline::outline_spec(&app.world, app.selection, &items)
            .expect("hay contorno para el cubo");
        let image = renderer
            .render_offscreen_with_outline(320, 240, &app.camera, &app.draw_items, Some(spec))
            .expect("render con contorno");

        // Todo píxel del anillo es blanco puro; el resto solo puede diferir
        // en ±1 por el muestreo sRGB del pass de composición (D87).
        let mut changed = 0usize;
        for (before_pixel, after_pixel) in before.chunks(4).zip(image.rgba.chunks(4)) {
            if before_pixel != after_pixel {
                changed += 1;
                if after_pixel != crate::outline::OUTLINE_RGBA {
                    let diff = before_pixel
                        .iter()
                        .zip(after_pixel.iter())
                        .map(|(a, b)| a.abs_diff(*b))
                        .max()
                        .unwrap_or(0);
                    assert!(
                        diff <= 1,
                        "píxel no contorno difiere en {diff} (antes {before_pixel:?}, después {after_pixel:?})"
                    );
                }
            }
        }
        assert!(
            changed > 0,
            "el contorno debe pintar el anillo de la silueta"
        );
        gn_log::assert_clean("test selection_outline_paints_white_ring_around_cube");
    }

    /// D86: el picking devuelve cada entidad por su color — el cubo en el
    /// centro, el plano en su zona, la luz nunca (sin malla) y el cielo,
    /// ninguna.
    #[test]
    fn picking_resolves_cube_plane_and_empty() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let find_by_name = |app: &EditorApp, name: &str| {
            app.world
                .entities()
                .into_iter()
                .find(|entity| app.world.name_of(*entity).as_deref() == Some(name))
                .unwrap_or_else(|| panic!("la escena demo tiene {name}"))
        };
        let cube = find_by_name(&app, app.i18n.t(TextKey::DemoCube));
        let plane = find_by_name(&app, "Plano");
        let light = find_by_name(&app, "Luz direccional");

        let items = crate::selection::pick_items(&app.world);
        let renderer = app.renderer.as_mut().expect("renderer creado");
        let mask = renderer
            .render_picking(320, 240, &app.camera, &items)
            .expect("render de picking de la escena demo");
        let entities = app.world.entities();
        let rgb_at = |x: u32, y: u32| {
            let index = ((y * mask.width + x) * 4) as usize;
            [mask.rgba[index], mask.rgba[index + 1], mask.rgba[index + 2]]
        };

        // Centro del encuadre demo: el cubo.
        assert_eq!(
            entity_at_color(rgb_at(160, 106), &entities),
            Some(cube),
            "el píxel central debe ser el cubo"
        );

        // Algún píxel del color del plano decodifica al plano, y el color
        // asignado a la luz no aparece en ninguna parte (no tiene malla).
        let plane_color =
            crate::selection::pick_color_for(&app.world, plane).expect("color del plano");
        let light_color =
            crate::selection::pick_color_for(&app.world, light).expect("color de la luz");
        let mut found_plane = false;
        for y in 0..mask.height {
            for x in 0..mask.width {
                let rgb = rgb_at(x, y);
                assert_ne!(rgb, light_color, "la luz no debe recogerse nunca");
                if rgb == plane_color {
                    found_plane = true;
                }
            }
        }
        assert!(found_plane, "el plano debe aparecer en la máscara");
        assert_eq!(entity_at_color(plane_color, &entities), Some(plane));

        // Cielo: ninguna entidad.
        assert_eq!(entity_at_color(rgb_at(2, 2), &entities), None);
        gn_log::assert_clean("test picking_resolves_cube_plane_and_empty");
    }

    /// D86: el anillo mide exactamente 2 px sobre el borde superior de la
    /// silueta (a 1 y 2 px hay blanco; a 3 px la imagen no cambia).
    #[test]
    fn selection_outline_is_exactly_two_pixels_thick() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let cube = app
            .world
            .entities()
            .into_iter()
            .find(|entity| {
                app.world.name_of(*entity).as_deref() == Some(app.i18n.t(TextKey::DemoCube))
            })
            .expect("la escena demo tiene un Cubo");
        app.selection.select(Some(cube));
        let cube_color =
            crate::selection::pick_color_for(&app.world, cube).expect("color del cubo");

        let renderer = app.renderer.as_mut().expect("renderer creado");
        let plain = renderer
            .render_offscreen(320, 240, &app.camera, &app.draw_items)
            .expect("render offscreen de la escena demo");
        let before = plain.rgba.clone();
        let items = crate::selection::pick_items(&app.world);
        let spec = crate::outline::outline_spec(&app.world, app.selection, &items)
            .expect("hay contorno para el cubo");
        let image = renderer
            .render_offscreen_with_outline(320, 240, &app.camera, &app.draw_items, Some(spec))
            .expect("render con contorno");

        // Borde superior de la silueta según la máscara de picking.
        let mask = renderer
            .render_picking(320, 240, &app.camera, &items)
            .expect("render de picking");
        let (mut top_x, mut top_y) = (0u32, u32::MAX);
        for y in 0..mask.height {
            for x in 0..mask.width {
                let index = ((y * mask.width + x) * 4) as usize;
                if [mask.rgba[index], mask.rgba[index + 1], mask.rgba[index + 2]] == cube_color
                    && y < top_y
                {
                    top_y = y;
                    top_x = x;
                }
            }
        }
        assert!(
            top_y >= 3,
            "el cubo debe dejar margen sobre su borde superior"
        );
        let pixel = |rgba: &[u8], x: u32, y: u32| {
            let index = ((y * 320 + x) * 4) as usize;
            [
                rgba[index],
                rgba[index + 1],
                rgba[index + 2],
                rgba[index + 3],
            ]
        };
        assert_eq!(
            pixel(&image.rgba, top_x, top_y - 1),
            crate::outline::OUTLINE_RGBA
        );
        assert_eq!(
            pixel(&image.rgba, top_x, top_y - 2),
            crate::outline::OUTLINE_RGBA
        );
        let at_three = pixel(&image.rgba, top_x, top_y - 3);
        let before_three = pixel(&before, top_x, top_y - 3);
        let diff = at_three
            .iter()
            .zip(before_three.iter())
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap_or(0);
        assert!(
            diff <= 1,
            "a 3 px del borde la imagen no cambia (salvo ±1 por el muestreo sRGB): difiere {diff}"
        );
        gn_log::assert_clean("test selection_outline_is_exactly_two_pixels_thick");
    }

    /// D92: de lejos el anillo del cubo sigue ahí (comparar contra el alfa
    /// cuantizado de la máscara lo apagaba: a 8x la profundidad del cubo y
    /// la del plano tras él caen en el mismo byte).
    #[test]
    fn outline_stays_visible_from_far() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let cube = app
            .world
            .entities()
            .into_iter()
            .find(|entity| {
                app.world.name_of(*entity).as_deref() == Some(app.i18n.t(TextKey::DemoCube))
            })
            .expect("la escena demo tiene un Cubo");
        app.selection.select(Some(cube));
        app.camera.position *= 8.0;

        let renderer = app.renderer.as_mut().expect("renderer creado");
        let items = crate::selection::pick_items(&app.world);
        let spec = crate::outline::outline_spec(&app.world, app.selection, &items)
            .expect("hay contorno para el cubo");
        let image = renderer
            .render_offscreen_with_outline(320, 240, &app.camera, &app.draw_items, Some(spec))
            .expect("render con contorno de lejos");
        let white = image
            .rgba
            .chunks(4)
            .filter(|pixel| *pixel == crate::outline::OUTLINE_RGBA)
            .count();
        assert!(
            white > 0,
            "el anillo del cubo debe seguir visible alejando la cámara"
        );
        gn_log::assert_clean("test outline_stays_visible_from_far");
    }

    /// D86: sin selección no hay contorno: la imagen queda idéntica.
    #[test]
    fn no_selection_leaves_image_identical() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        assert_eq!(app.selection.selected(), None);
        let renderer = app.renderer.as_mut().expect("renderer creado");
        let plain = renderer
            .render_offscreen(160, 120, &app.camera, &app.draw_items)
            .expect("render offscreen de la escena demo");
        let with_none = renderer
            .render_offscreen_with_outline(160, 120, &app.camera, &app.draw_items, None)
            .expect("render sin contorno");
        assert_eq!(
            with_none.rgba, plain.rgba,
            "sin selección recogible no se toca ningún píxel"
        );
        gn_log::assert_clean("test no_selection_leaves_image_identical");
    }

    /// D94: perpetuo — la silueta completa de la seleccionada se dibuja
    /// encima de todo, también sobre la entidad que la tapa: hay píxeles
    /// blancos del anillo sobre la máscara del cubo al seleccionar el
    /// plano, y sobre la máscara del plano al seleccionar el cubo.
    #[test]
    fn perpetual_outline_draws_over_occluders() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let find_by_name = |app: &EditorApp, name: &str| {
            app.world
                .entities()
                .into_iter()
                .find(|entity| app.world.name_of(*entity).as_deref() == Some(name))
                .expect("entidad de la demo")
        };
        let cube = find_by_name(&app, app.i18n.t(TextKey::DemoCube));
        let plane = find_by_name(&app, "Plano");
        let cube_color =
            crate::selection::pick_color_for(&app.world, cube).expect("color del cubo");
        let plane_color =
            crate::selection::pick_color_for(&app.world, plane).expect("color del plano");

        let renderer = app.renderer.as_mut().expect("renderer creado");
        let items = crate::selection::pick_items(&app.world);
        let mask = renderer
            .render_picking(320, 240, &app.camera, &items)
            .expect("render de picking");
        let mask_rgb = |x: u32, y: u32| {
            let index = ((y * mask.width + x) * 4) as usize;
            [mask.rgba[index], mask.rgba[index + 1], mask.rgba[index + 2]]
        };
        let is_white = |rgba: &[u8], x: u32, y: u32| {
            let index = ((y * 320 + x) * 4) as usize;
            [
                rgba[index],
                rgba[index + 1],
                rgba[index + 2],
                rgba[index + 3],
            ] == crate::outline::OUTLINE_RGBA
        };

        // Plano seleccionado: su silueta completa cruza el cubo.
        app.selection.select(Some(plane));
        let spec_plane = crate::outline::outline_spec(&app.world, app.selection, &items)
            .expect("hay contorno para el plano");
        let outlined_plane = renderer
            .render_offscreen_with_outline(320, 240, &app.camera, &app.draw_items, Some(spec_plane))
            .expect("render con contorno del plano");
        let mut white_on_cube = 0usize;
        for y in 0..mask.height {
            for x in 0..mask.width {
                if mask_rgb(x, y) == cube_color && is_white(&outlined_plane.rgba, x, y) {
                    white_on_cube += 1;
                }
            }
        }
        assert!(
            white_on_cube > 0,
            "la silueta perpetua del plano debe verse sobre el cubo"
        );

        // Cubo seleccionado: su silueta completa cruza el plano.
        app.selection.select(Some(cube));
        let spec_cube = crate::outline::outline_spec(&app.world, app.selection, &items)
            .expect("hay contorno para el cubo");
        let outlined_cube = renderer
            .render_offscreen_with_outline(320, 240, &app.camera, &app.draw_items, Some(spec_cube))
            .expect("render con contorno del cubo");
        let mut white_on_plane = 0usize;
        for y in 0..mask.height {
            for x in 0..mask.width {
                if mask_rgb(x, y) == plane_color && is_white(&outlined_cube.rgba, x, y) {
                    white_on_plane += 1;
                }
            }
        }
        assert!(
            white_on_plane > 0,
            "la silueta perpetua del cubo debe verse sobre el plano"
        );
        gn_log::assert_clean("test perpetual_outline_draws_over_occluders");
    }

    /// Etapa 3: editar la posición mueve el cubo en el render, el picking
    /// lo encuentra en la posición nueva (y no en la vieja) y el contorno
    /// lo sigue; un valor inválido no cambia nada.
    #[test]
    fn moving_cube_updates_render_picking_and_outline() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let cube = app
            .world
            .entities()
            .into_iter()
            .find(|entity| {
                app.world.name_of(*entity).as_deref() == Some(app.i18n.t(TextKey::DemoCube))
            })
            .expect("la escena demo tiene un Cubo");
        let plane = app
            .world
            .entities()
            .into_iter()
            .find(|entity| app.world.name_of(*entity).as_deref() == Some("Plano"))
            .expect("la escena demo tiene un Plano");
        app.selection.select(Some(cube));

        let plain_before = app
            .renderer
            .as_mut()
            .expect("renderer creado")
            .render_offscreen(320, 240, &app.camera, &app.draw_items)
            .expect("render antes de mover");
        let old_center = (160u32, 106u32);
        let mask_at = |mask: &gn_rhi::CapturedImage, x: u32, y: u32| {
            let index = ((y * mask.width + x) * 4) as usize;
            [mask.rgba[index], mask.rgba[index + 1], mask.rgba[index + 2]]
        };
        let items_before = crate::selection::pick_items(&app.world);
        let mask_before = app
            .renderer
            .as_mut()
            .expect("renderer creado")
            .render_picking(320, 240, &app.camera, &items_before)
            .expect("picking antes de mover");
        let entities = app.world.entities();
        let cube_color =
            crate::selection::pick_color_for(&app.world, cube).expect("color del cubo");
        assert_eq!(
            entity_at_color(mask_at(&mask_before, old_center.0, old_center.1), &entities),
            Some(cube),
            "antes de mover, el centro debe ser el cubo"
        );

        // Mover -2 en X por la misma operación que usa el Inspector (al
        // lado contrario del Cubo 2, que si no tapa el punto nuevo).
        assert!(app.apply_position_edit(cube, 0, -2.0).unwrap());
        assert_eq!(
            crate::inspector::position_of(&app.world, cube),
            Some([-2.0, 0.5, 0.0])
        );
        assert_eq!(
            app.selection.selected(),
            Some(cube),
            "la selección se mantiene"
        );

        // La imagen cambia.
        let plain_after = app
            .renderer
            .as_mut()
            .expect("renderer creado")
            .render_offscreen(320, 240, &app.camera, &app.draw_items)
            .expect("render después de mover");
        assert_ne!(
            plain_after.rgba, plain_before.rgba,
            "mover el cubo debe cambiar la imagen"
        );

        // Picking: en la posición vieja ya no está el cubo; en la nueva sí.
        let items_after = crate::selection::pick_items(&app.world);
        let mask_after = app
            .renderer
            .as_mut()
            .expect("renderer creado")
            .render_picking(320, 240, &app.camera, &items_after)
            .expect("picking después de mover");
        assert_eq!(
            entity_at_color(mask_at(&mask_after, old_center.0, old_center.1), &entities),
            Some(plane),
            "en la posición vieja ahora se recoge el plano"
        );
        let (mut sum_x, mut sum_y, mut count) = (0u64, 0u64, 0u64);
        for y in 0..mask_after.height {
            for x in 0..mask_after.width {
                if mask_at(&mask_after, x, y) == cube_color {
                    sum_x += u64::from(x);
                    sum_y += u64::from(y);
                    count += 1;
                }
            }
        }
        assert!(count > 0, "el cubo debe seguir en la máscara tras moverlo");
        let (new_x, new_y) = ((sum_x / count) as u32, (sum_y / count) as u32);
        assert_eq!(
            entity_at_color(mask_at(&mask_after, new_x, new_y), &entities),
            Some(cube),
            "en la posición nueva se recoge el cubo"
        );
        assert!(
            new_x < old_center.0,
            "el cubo debe haberse desplazado a la izquierda: {new_x} vs {}",
            old_center.0
        );

        // El contorno sigue al cubo en su posición nueva.
        let spec = crate::outline::outline_spec(&app.world, app.selection, &items_after)
            .expect("hay contorno para el cubo movido");
        let outlined = app
            .renderer
            .as_mut()
            .expect("renderer creado")
            .render_offscreen_with_outline(320, 240, &app.camera, &app.draw_items, Some(spec))
            .expect("render con contorno tras mover");
        let white = outlined
            .rgba
            .chunks(4)
            .filter(|pixel| *pixel == crate::outline::OUTLINE_RGBA)
            .count();
        assert!(white > 0, "el contorno debe seguir al cubo movido");

        // Valor inválido: error y la posición no se toca.
        assert!(app.apply_position_edit(cube, 0, f32::NAN).is_err());
        assert_eq!(
            crate::inspector::position_of(&app.world, cube),
            Some([-2.0, 0.5, 0.0])
        );
        gn_log::assert_clean("test moving_cube_updates_render_picking_and_outline");
    }

    /// 5b: rotar y escalar el cubo cambia el render, el picking acierta
    /// sobre la silueta nueva y el contorno lo sigue.
    #[test]
    fn rotating_and_scaling_cube_updates_render_picking_and_outline() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let cube = app
            .world
            .entities()
            .into_iter()
            .find(|entity| {
                app.world.name_of(*entity).as_deref() == Some(app.i18n.t(TextKey::DemoCube))
            })
            .expect("la escena demo tiene un Cubo");
        app.selection.select(Some(cube));
        let cube_color =
            crate::selection::pick_color_for(&app.world, cube).expect("color del cubo");

        let plain_before = app
            .renderer
            .as_mut()
            .expect("renderer creado")
            .render_offscreen(320, 240, &app.camera, &app.draw_items)
            .expect("render antes de rotar y escalar");
        let items_before = crate::selection::pick_items(&app.world);
        let mask_before = app
            .renderer
            .as_mut()
            .expect("renderer creado")
            .render_picking(320, 240, &app.camera, &items_before)
            .expect("picking antes");
        let cube_pixels_before = mask_before
            .rgba
            .chunks(4)
            .filter(|pixel| pixel[..3] == cube_color)
            .count();

        // Rotar 45 grados en yaw y escalar x2 por las operaciones puras
        // del Inspector, con su refresco de ítems/caché.
        assert!(app.apply_rotation_edit(cube, 1, 45.0).unwrap());
        assert!(app.apply_scale_edit(cube, 0, 2.0).unwrap());
        assert!(app.apply_scale_edit(cube, 1, 2.0).unwrap());
        assert!(app.apply_scale_edit(cube, 2, 2.0).unwrap());
        assert_eq!(app.selection.selected(), Some(cube));

        let plain_after = app
            .renderer
            .as_mut()
            .expect("renderer creado")
            .render_offscreen(320, 240, &app.camera, &app.draw_items)
            .expect("render después de rotar y escalar");
        assert_ne!(
            plain_after.rgba, plain_before.rgba,
            "rotar y escalar deben cambiar la imagen"
        );

        // Picking sobre la silueta nueva: más píxeles del cubo (escala x2)
        // y su centroide decodifica al cubo.
        let items_after = crate::selection::pick_items(&app.world);
        let mask_after = app
            .renderer
            .as_mut()
            .expect("renderer creado")
            .render_picking(320, 240, &app.camera, &items_after)
            .expect("picking después");
        let mut count = 0u64;
        let (mut sum_x, mut sum_y) = (0u64, 0u64);
        for y in 0..mask_after.height {
            for x in 0..mask_after.width {
                let index = ((y * mask_after.width + x) * 4) as usize;
                if mask_after.rgba[index..index + 3] == cube_color {
                    sum_x += u64::from(x);
                    sum_y += u64::from(y);
                    count += 1;
                }
            }
        }
        assert!(
            (count as usize) > cube_pixels_before,
            "escalar x2 debe agrandar la silueta recogida: {count} vs {cube_pixels_before}"
        );
        let (cx, cy) = ((sum_x / count) as u32, (sum_y / count) as u32);
        let entities = app.world.entities();
        let index = ((cy * mask_after.width + cx) * 4) as usize;
        let rgb = [
            mask_after.rgba[index],
            mask_after.rgba[index + 1],
            mask_after.rgba[index + 2],
        ];
        assert_eq!(
            entity_at_color(rgb, &entities),
            Some(cube),
            "el centroide de la silueta nueva debe recoger el cubo"
        );

        // El contorno sigue a la silueta rotada y escalada.
        let spec = crate::outline::outline_spec(&app.world, app.selection, &items_after)
            .expect("hay contorno para el cubo rotado y escalado");
        let outlined = app
            .renderer
            .as_mut()
            .expect("renderer creado")
            .render_offscreen_with_outline(320, 240, &app.camera, &app.draw_items, Some(spec))
            .expect("render con contorno tras rotar y escalar");
        let white = outlined
            .rgba
            .chunks(4)
            .filter(|pixel| *pixel == crate::outline::OUTLINE_RGBA)
            .count();
        assert!(
            white > 0,
            "el contorno debe seguir al cubo rotado y escalado"
        );
        gn_log::assert_clean("test rotating_and_scaling_cube_updates_render_picking_and_outline");
    }

    /// Un frame headless del Inspector con eventos dados; devuelve la
    /// petición de edición del panel y la salida completa de egui.
    type InspectorFrameResult = (
        Option<(gn_scene::Entity, InspectorEdit)>,
        Vec<(String, egui::Pos2)>,
    );

    fn inspector_frame(
        ctx: &egui::Context,
        app: &mut EditorApp,
        events: Vec<egui::Event>,
        time: f64,
    ) -> InspectorFrameResult {
        let mut edit = None;
        let input = egui::RawInput {
            events,
            time: Some(time),
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(300.0, 600.0),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ctx| {
            edit = egui::CentralPanel::default()
                .show(ctx, |ui| app.inspector_panel(ui))
                .inner;
        });
        let texts: Vec<(String, egui::Pos2)> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::epaint::Shape::Text(text) => Some((
                    text.galley.text().to_string(),
                    text.pos + text.galley.size() / 2.0,
                )),
                _ => None,
            })
            .collect();
        // Soltar un FullOutput con deltas sin aplicar entra en pánico:
        // este harness no sube texturas, así que se limpian a mano.
        output.textures_delta.clear();
        (edit, texts)
    }

    fn apply_inspector_edit(app: &mut EditorApp, edit: Option<(gn_scene::Entity, InspectorEdit)>) {
        if let Some((entity, edit)) = edit {
            let result = match edit {
                InspectorEdit::Position(axis, value) => {
                    app.apply_position_edit(entity, axis, value)
                }
                InspectorEdit::Rotation(axis, value) => {
                    app.apply_rotation_edit(entity, axis, value)
                }
                InspectorEdit::Scale(axis, value) => app.apply_scale_edit(entity, axis, value),
                InspectorEdit::Transform(transform) => app.apply_transform_edit(entity, transform),
                InspectorEdit::Reset => app.apply_reset_transform(entity),
                InspectorEdit::LightColorAll(color) => {
                    app.apply_light_color_all_edit(entity, color)
                }
                InspectorEdit::LightIntensity(value) => {
                    app.apply_light_intensity_edit(entity, value)
                }
                InspectorEdit::LightShadow(casts) => app.apply_light_shadow_edit(entity, casts),
                InspectorEdit::ClearParentInverse => app.apply_clear_parent_inverse(entity),
                InspectorEdit::AddComponent(kind) => app.apply_component_change(entity, kind, true),
                InspectorEdit::RemoveComponent(kind) => {
                    app.apply_component_change(entity, kind, false)
                }
                InspectorEdit::SetMeshSource(source) => {
                    app.apply_mesh_source_change(entity, source)
                }
                InspectorEdit::SetTextureSource(texture) => {
                    app.apply_texture_source_change(entity, texture)
                }
                InspectorEdit::SetCamera(camera) => app.apply_camera_change(entity, camera),
                InspectorEdit::SetCollider(collider) => app.apply_collider_live(entity, collider),
                InspectorEdit::SetPhysics(physics) => app.apply_physics_change(entity, physics),
                InspectorEdit::SetScripts(scripts) => app.apply_scripts_change(entity, scripts),
            };
            assert!(
                result.is_ok(),
                "la edicion simulada debe aplicarse: {result:?}"
            );
        }
    }

    /// 5b-bis (regresión): arrastrar el campo X de Posición en el panel
    /// real (eventos de puntero egui, sin ventana) mueve la entidad en
    /// el mundo. La lectura de `.response` del scope en vez de
    /// `.inner` perdía toda edición: el valor saltaba atrás al soltar.
    #[test]
    fn dragging_the_position_x_field_changes_the_world() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let cube = app
            .world
            .entities()
            .into_iter()
            .find(|entity| {
                app.world.name_of(*entity).as_deref() == Some(app.i18n.t(TextKey::DemoCube))
            })
            .expect("la escena demo tiene un Cubo");
        app.selection.select(Some(cube));
        let before = crate::inspector::position_of(&app.world, cube).expect("posición del cubo");

        let ctx = egui::Context::default();
        // Frames de asentamiento: la animación de apertura de las
        // secciones y el primer layout (el primer frame sin eventos
        // no pinta todo el cuerpo desplegado).
        for step in 0..3 {
            let _ = inspector_frame(&ctx, &mut app, Vec::new(), step as f64 * 0.016);
        }
        // Localizar el campo X de Posición: el texto numérico con
        // valor 0.0 más arriba y a la izquierda de la primera fila.
        let (_, texts) = inspector_frame(&ctx, &mut app, Vec::new(), 0.064);
        let seen: Vec<String> = texts.iter().map(|(label, _)| label.clone()).collect();
        let mut candidates: Vec<egui::Pos2> = texts
            .iter()
            .filter(|(label, _)| label.trim().parse::<f32>().ok() == Some(0.0))
            .map(|(_, center)| *center)
            .collect();
        candidates.sort_by(|a, b| {
            a.y.partial_cmp(&b.y)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal))
        });
        let no_field_message =
            format!("el campo X debe pintarse con un 0; textos vistos: {seen:?}");
        let center = candidates.first().copied().expect(&no_field_message);
        let modifiers = egui::Modifiers::default();

        // Hover, pulsar el campo y arrastrar a la derecha en 10 frames.
        let (edit, _) = inspector_frame(
            &ctx,
            &mut app,
            vec![egui::Event::PointerMoved(center)],
            0.08,
        );
        apply_inspector_edit(&mut app, edit);
        let (edit, _) = inspector_frame(
            &ctx,
            &mut app,
            vec![egui::Event::PointerButton {
                pos: center,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers,
            }],
            0.096,
        );
        apply_inspector_edit(&mut app, edit);
        for step in 1..=10 {
            let pos = center + egui::vec2(8.0 * step as f32, 0.0);
            let (edit, _) = inspector_frame(
                &ctx,
                &mut app,
                vec![egui::Event::PointerMoved(pos)],
                0.096 + step as f64 * 0.016,
            );
            apply_inspector_edit(&mut app, edit);
        }
        let (edit, _) = inspector_frame(
            &ctx,
            &mut app,
            vec![egui::Event::PointerButton {
                pos: center + egui::vec2(80.0, 0.0),
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers,
            }],
            0.3,
        );
        apply_inspector_edit(&mut app, edit);

        let after =
            crate::inspector::position_of(&app.world, cube).expect("posición tras arrastrar");
        assert!(
            after[0] > before[0] + 0.5,
            "arrastrar el campo X debe mover el cubo en el mundo: antes {before:?}, después {after:?}"
        );
        gn_log::assert_clean("test dragging_the_position_x_field_changes_the_world");
    }

    /// Como `ui()` ante una edición: un error de las operaciones puras
    /// se registra y se sigue (no entra en pánico). Para el test de
    /// tecleo, donde un valor intermedio puede ser rechazado.
    fn apply_inspector_edit_lenient(
        app: &mut EditorApp,
        edit: Option<(gn_scene::Entity, InspectorEdit)>,
    ) {
        if let Some((entity, edit)) = edit {
            let result = match edit {
                InspectorEdit::Position(axis, value) => {
                    app.apply_position_edit(entity, axis, value)
                }
                InspectorEdit::Rotation(axis, value) => {
                    app.apply_rotation_edit(entity, axis, value)
                }
                InspectorEdit::Scale(axis, value) => app.apply_scale_edit(entity, axis, value),
                InspectorEdit::Transform(transform) => app.apply_transform_edit(entity, transform),
                InspectorEdit::Reset => app.apply_reset_transform(entity),
                InspectorEdit::LightColorAll(color) => {
                    app.apply_light_color_all_edit(entity, color)
                }
                InspectorEdit::LightIntensity(value) => {
                    app.apply_light_intensity_edit(entity, value)
                }
                InspectorEdit::LightShadow(casts) => app.apply_light_shadow_edit(entity, casts),
                InspectorEdit::ClearParentInverse => app.apply_clear_parent_inverse(entity),
                InspectorEdit::AddComponent(kind) => app.apply_component_change(entity, kind, true),
                InspectorEdit::RemoveComponent(kind) => {
                    app.apply_component_change(entity, kind, false)
                }
                InspectorEdit::SetMeshSource(source) => {
                    app.apply_mesh_source_change(entity, source)
                }
                InspectorEdit::SetTextureSource(texture) => {
                    app.apply_texture_source_change(entity, texture)
                }
                InspectorEdit::SetCamera(camera) => app.apply_camera_change(entity, camera),
                InspectorEdit::SetCollider(collider) => app.apply_collider_live(entity, collider),
                InspectorEdit::SetPhysics(physics) => app.apply_physics_change(entity, physics),
                InspectorEdit::SetScripts(scripts) => app.apply_scripts_change(entity, scripts),
            };
            let _ = result;
        }
    }

    /// 5b-bis (regresión de tecleo): click en el campo X de Escala
    /// (entra en modo edición con todo el texto seleccionado) y
    /// teclear `0.5` debe acabar en escala X = 0.5 en el mundo. Con
    /// `update_while_editing(true)` (el defecto) el `0` intermedio se
    /// aplicaba en vivo, `set_scale` lo rechazaba conservando el 1.0,
    /// y egui descartaba el texto en curso por obsoleto: el campo
    /// recuperaba el valor anterior y no dejaba escribir el `.5`.
    #[test]
    fn typing_zero_point_five_into_the_scale_x_field_changes_the_world() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let cube = app
            .world
            .entities()
            .into_iter()
            .find(|entity| {
                app.world.name_of(*entity).as_deref() == Some(app.i18n.t(TextKey::DemoCube))
            })
            .expect("la escena demo tiene un Cubo");
        app.selection.select(Some(cube));

        let ctx = egui::Context::default();
        for step in 0..3 {
            let _ = inspector_frame(&ctx, &mut app, Vec::new(), step as f64 * 0.016);
        }
        // Localizar el campo X de Escala: el primer texto numérico con
        // valor 1.0 por posición (las filas de arriba son 0.0/0.5).
        let (_, texts) = inspector_frame(&ctx, &mut app, Vec::new(), 0.048);
        let seen: Vec<String> = texts.iter().map(|(label, _)| label.clone()).collect();
        let mut candidates: Vec<egui::Pos2> = texts
            .iter()
            .filter(|(label, _)| label.trim().parse::<f32>().ok() == Some(1.0))
            .map(|(_, center)| *center)
            .collect();
        candidates.sort_by(|a, b| {
            a.y.partial_cmp(&b.y)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal))
        });
        let no_field_message =
            format!("el campo X de Escala debe pintarse con un 1; textos vistos: {seen:?}");
        let center = candidates.first().copied().expect(&no_field_message);
        let modifiers = egui::Modifiers::default();

        // Hover, click (sin arrastrar) para entrar en edición y un
        // frame para que la edición gane el foco y seleccione todo.
        let frame = |events: Vec<egui::Event>, time: f64, app: &mut EditorApp| {
            let (edit, _) = inspector_frame(&ctx, app, events, time);
            apply_inspector_edit_lenient(app, edit);
        };
        frame(vec![egui::Event::PointerMoved(center)], 0.064, &mut app);
        frame(
            vec![egui::Event::PointerButton {
                pos: center,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers,
            }],
            0.08,
            &mut app,
        );
        frame(
            vec![egui::Event::PointerButton {
                pos: center,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers,
            }],
            0.096,
            &mut app,
        );
        frame(Vec::new(), 0.112, &mut app);

        // Teclear 0.5 carácter a carácter y confirmar con Enter; el
        // commit de la edición llega en el frame siguiente a Enter.
        for (index, ch) in ["0", ".", "5"].iter().enumerate() {
            frame(
                vec![egui::Event::Text((*ch).to_string())],
                0.128 + index as f64 * 0.016,
                &mut app,
            );
        }
        frame(
            vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }],
            0.176,
            &mut app,
        );
        frame(Vec::new(), 0.192, &mut app);
        frame(Vec::new(), 0.208, &mut app);

        let after = crate::inspector::scale_of(&app.world, cube).expect("escala tras teclear");
        assert_eq!(
            after,
            [0.5, 1.0, 1.0],
            "teclear 0.5 en la Escala X debe llegar al mundo: {after:?}"
        );
        gn_log::assert_clean(
            "test typing_zero_point_five_into_the_scale_x_field_changes_the_world",
        );
    }

    /// Un frame headless del panel del Viewport con eventos dados (5c):
    /// la ruta real de la UI — botones, cámara, selección y gizmo —
    /// sobre un `CentralPanel` de 800x600, sin ventana.
    fn viewport_frame(
        ctx: &egui::Context,
        app: &mut EditorApp,
        events: Vec<egui::Event>,
        time: f64,
    ) -> egui::FullOutput {
        let input = egui::RawInput {
            events,
            time: Some(time),
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| app.viewport_panel(ui));
        });
        output.textures_delta.clear();
        output
    }

    fn find_cube(app: &EditorApp) -> gn_scene::Entity {
        app.world
            .entities()
            .into_iter()
            .find(|entity| {
                app.world.name_of(*entity).as_deref() == Some(app.i18n.t(TextKey::DemoCube))
            })
            .expect("la escena demo tiene un Cubo")
    }

    fn axis_line_colors(output: &egui::FullOutput) -> Vec<egui::Color32> {
        output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::LineSegment { stroke, .. } => Some(stroke.color),
                _ => None,
            })
            .filter(|color| (0..3).any(|axis| *color == axis_color(axis)))
            .collect()
    }

    /// 5c (GPU/pintado): sin selección no hay gizmo en la salida; con el
    /// cubo seleccionado aparecen los tres ejes en sus colores, pintados
    /// tras la imagen del Viewport (encima de la escena por construcción,
    /// también con el plano seleccionado y el cubo delante).
    #[test]
    fn gizmo_shapes_appear_only_with_a_mesh_selected() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let ctx = egui::Context::default();
        for step in 0..3 {
            let _ = viewport_frame(&ctx, &mut app, Vec::new(), step as f64 * 0.016);
        }
        let output = viewport_frame(&ctx, &mut app, Vec::new(), 0.048);
        assert!(
            axis_line_colors(&output).is_empty(),
            "sin selección no debe haber gizmo: {:?}",
            axis_line_colors(&output)
        );

        let cube = find_cube(&app);
        app.selection.select(Some(cube));
        let output = viewport_frame(&ctx, &mut app, Vec::new(), 0.064);
        let colors = axis_line_colors(&output);
        for axis in 0..3 {
            assert!(
                colors.contains(&axis_color(axis)),
                "con el cubo seleccionado debe aparecer el eje {axis}: {colors:?}"
            );
        }
        // (El orden «tras la imagen» lo garantiza el código: el overlay
        // se pinta después de la textura en el mismo painter. En la
        // salida de egui 0.38 la imagen no es una variante distinguible,
        // así que aquí se exige la presencia de las líneas.)

        // También con el plano seleccionado (su origen queda bajo el cubo):
        // el overlay no tiene profundidad, así que sigue visible encima.
        let plane = app
            .world
            .entities()
            .into_iter()
            .find(|entity| app.world.name_of(*entity).as_deref() == Some("Plano"))
            .expect("la escena demo tiene un Plano");
        app.selection.select(Some(plane));
        let output = viewport_frame(&ctx, &mut app, Vec::new(), 0.08);
        assert!(
            !axis_line_colors(&output).is_empty(),
            "con el plano seleccionado el gizmo sigue encima del cubo"
        );
        gn_log::assert_clean("test gizmo_shapes_appear_only_with_a_mesh_selected");
    }

    /// 5c (ruta real de UI): hover sobre el eje X, pulsar, arrastrar y
    /// soltar mueve solo la X en el mundo, conserva la selección y el
    /// click derecho posterior no mueve nada (solo gira la cámara).
    #[test]
    fn dragging_the_move_gizmo_x_axis_moves_only_x_and_keeps_selection() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let cube = find_cube(&app);
        app.selection.select(Some(cube));
        let before =
            crate::inspector::position_of(&app.world, cube).expect("posición antes de arrastrar");

        let ctx = egui::Context::default();
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>, app: &mut EditorApp| {
            time += 0.016;
            viewport_frame(&ctx, app, events, time)
        };
        for _ in 0..4 {
            frame(Vec::new(), &mut app);
        }
        let rect = app.viewport_rect.expect("rect del Viewport tras el layout");
        let view = app.gizmo_view(rect);
        let origin =
            crate::inspector::global_position_of(&app.world, cube).expect("origen del gizmo");
        let segments = view.segments(origin);
        let x_segment = segments
            .iter()
            .find(|segment| segment.axis == 0)
            .expect("segmento X");
        let grab = egui::pos2(
            x_segment.from.x + (x_segment.to.x - x_segment.from.x) * 0.55,
            x_segment.from.y + (x_segment.to.y - x_segment.from.y) * 0.55,
        );
        let modifiers = egui::Modifiers::default();

        // Hover: el eje X queda resaltado (registrado en el estado).
        frame(vec![egui::Event::PointerMoved(grab)], &mut app);
        assert_eq!(
            app.gizmo_hover,
            Some(crate::gizmo::GizmoHover::Axis(0)),
            "el hover debe marcar el eje X"
        );

        // Pulsar sobre el eje, arrastrar a la derecha y soltar.
        frame(
            vec![egui::Event::PointerButton {
                pos: grab,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers,
            }],
            &mut app,
        );
        assert!(app.gizmo_drag.is_some(), "la pulsación agarra el gizmo");
        for step in 1..=4 {
            frame(
                vec![egui::Event::PointerMoved(
                    grab + egui::vec2(10.0 * step as f32, 0.0),
                )],
                &mut app,
            );
        }
        frame(
            vec![egui::Event::PointerButton {
                pos: grab + egui::vec2(40.0, 0.0),
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers,
            }],
            &mut app,
        );
        assert!(app.gizmo_drag.is_none(), "al soltar el arrastre termina");

        let after =
            crate::inspector::position_of(&app.world, cube).expect("posición tras arrastrar");
        assert!(
            after[0] > before[0] + 0.3,
            "arrastrar el eje X debe mover X: antes {before:?}, después {after:?}"
        );
        assert!(
            (after[1] - before[1]).abs() < 1e-4,
            "Y no se toca: {after:?}"
        );
        assert!(
            (after[2] - before[2]).abs() < 1e-4,
            "Z no se toca: {after:?}"
        );
        assert_eq!(
            app.selection.selected(),
            Some(cube),
            "la selección se conserva"
        );

        // Click derecho + arrastre: solo cámara, el mundo no se mueve.
        let center = rect.center();
        frame(
            vec![
                egui::Event::PointerMoved(center),
                egui::Event::PointerButton {
                    pos: center,
                    button: egui::PointerButton::Secondary,
                    pressed: true,
                    modifiers,
                },
            ],
            &mut app,
        );
        frame(
            vec![egui::Event::PointerMoved(center + egui::vec2(30.0, 0.0))],
            &mut app,
        );
        frame(
            vec![egui::Event::PointerButton {
                pos: center + egui::vec2(30.0, 0.0),
                button: egui::PointerButton::Secondary,
                pressed: false,
                modifiers,
            }],
            &mut app,
        );
        let after_right =
            crate::inspector::position_of(&app.world, cube).expect("posición tras click derecho");
        assert_eq!(after_right, after, "el click derecho no mueve la entidad");
        assert!(
            app.gizmo_drag.is_none(),
            "el click derecho no agarra el gizmo"
        );
        gn_log::assert_clean(
            "test dragging_the_move_gizmo_x_axis_moves_only_x_and_keeps_selection",
        );
    }

    /// 5c (ruta real de UI): W/E/R cambian la herramienta solo con el
    /// puntero sobre el Viewport.
    #[test]
    fn gizmo_tool_keys_switch_only_with_the_pointer_over_the_viewport() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        app.selection.select(Some(find_cube(&app)));
        let ctx = egui::Context::default();
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>, app: &mut EditorApp| {
            time += 0.016;
            viewport_frame(&ctx, app, events, time)
        };
        for _ in 0..3 {
            frame(Vec::new(), &mut app);
        }
        let rect = app.viewport_rect.expect("rect del Viewport tras el layout");
        let key = |key: egui::Key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::default(),
        };

        frame(
            vec![egui::Event::PointerMoved(rect.center()), key(egui::Key::E)],
            &mut app,
        );
        assert_eq!(app.tool, crate::gizmo::GizmoTool::Rotate);

        let outside = egui::pos2(rect.min.x, rect.min.y - 20.0);
        frame(
            vec![egui::Event::PointerMoved(outside), key(egui::Key::R)],
            &mut app,
        );
        assert_eq!(
            app.tool,
            crate::gizmo::GizmoTool::Rotate,
            "fuera del Viewport la tecla no cambia la herramienta"
        );

        frame(
            vec![egui::Event::PointerMoved(rect.center()), key(egui::Key::W)],
            &mut app,
        );
        assert_eq!(app.tool, crate::gizmo::GizmoTool::Move);
        gn_log::assert_clean("test gizmo_tool_keys_switch_only_with_the_pointer_over_the_viewport");
    }

    /// 5c/5f (ruta real de UI): hacer click en cada botón de la fila de
    /// herramientas del Viewport (Mover, Rotar, Escalar) cambia la
    /// herramienta activa. Desde 5f los botones son iconos dibujados
    /// sin texto: los centros se toman de los rects registrados de la
    /// última pasada (`tool_button_rects`), no de textos pintados.
    #[test]
    fn gizmo_tool_buttons_switch_the_active_tool_on_click() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let ctx = egui::Context::default();
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>, app: &mut EditorApp| {
            time += 0.016;
            viewport_frame(&ctx, app, events, time)
        };
        for _ in 0..4 {
            frame(Vec::new(), &mut app);
        }
        let rects = app.tool_button_rects.clone();
        assert_eq!(rects.len(), 3, "los tres botones de herramienta se pintan");
        // Revisión de interfaz: viven DENTRO del Viewport, apilados en
        // vertical en la esquina superior izquierda.
        let viewport = app.viewport_rect.expect("rect del Viewport");
        for (tool, rect, _) in &rects {
            assert!(
                viewport.contains(rect.center()),
                "{tool:?} debe estar dentro del Viewport: {rect:?} vs {viewport:?}"
            );
        }
        for pair in rects.windows(2) {
            assert!(
                (pair[0].1.min.x - pair[1].1.min.x).abs() <= 1.0
                    && pair[1].1.min.y > pair[0].1.max.y,
                "los botones van en vertical: {:?} y {:?}",
                pair[0].1,
                pair[1].1
            );
        }
        let click = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        assert_eq!(app.tool, crate::gizmo::GizmoTool::Move);
        for (tool, rect, enabled) in &rects {
            assert!(*enabled, "sin selección, {tool:?} está habilitado");
            let center = rect.center();
            frame(vec![egui::Event::PointerMoved(center)], &mut app);
            frame(vec![click(center, true)], &mut app);
            frame(vec![click(center, false)], &mut app);
            assert_eq!(
                app.tool, *tool,
                "el click en el botón de {tool:?} debe activarlo"
            );
            assert!(
                app.gizmo_drag.is_none(),
                "el click en el botón de {tool:?} no arranca un arrastre del gizmo"
            );
        }
        gn_log::assert_clean("test gizmo_tool_buttons_switch_the_active_tool_on_click");
    }

    fn axis_closed_line_colors(output: &egui::FullOutput) -> Vec<egui::Color32> {
        output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Path(path) if path.closed => match &path.stroke.color {
                    egui::epaint::ColorMode::Solid(color) => Some(*color),
                    egui::epaint::ColorMode::UV(_) => None,
                },
                _ => None,
            })
            .filter(|color| (0..3).any(|axis| *color == axis_color(axis)))
            .collect()
    }

    /// 5c etapa 2 (salida de UI): con Rotar aparecen los tres anillos en
    /// sus colores; con Mover no hay ninguno (las flechas son segmentos,
    /// no líneas cerradas).
    #[test]
    fn rotate_rings_appear_only_with_the_rotate_tool() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        app.selection.select(Some(find_cube(&app)));
        let ctx = egui::Context::default();
        for step in 0..3 {
            let _ = viewport_frame(&ctx, &mut app, Vec::new(), step as f64 * 0.016);
        }
        let output = viewport_frame(&ctx, &mut app, Vec::new(), 0.048);
        assert!(
            axis_closed_line_colors(&output).is_empty(),
            "con Mover no debe haber anillos: {:?}",
            axis_closed_line_colors(&output)
        );

        app.tool = crate::gizmo::GizmoTool::Rotate;
        let output = viewport_frame(&ctx, &mut app, Vec::new(), 0.064);
        let colors = axis_closed_line_colors(&output);
        for axis in 0..3 {
            assert!(
                colors.contains(&axis_color(axis)),
                "con Rotar debe aparecer el anillo del eje {axis}: {colors:?}"
            );
        }
        gn_log::assert_clean("test rotate_rings_appear_only_with_the_rotate_tool");
    }

    /// 5c etapa 2 (ruta real de UI): hover sobre el anillo X, pulsar,
    /// arrastrar siguiendo el anillo y soltar gira la entidad
    /// (cuaternión distinto), sin tocar posición ni escala y conservando
    /// la selección; el click derecho posterior no gira nada.
    #[test]
    fn dragging_the_rotate_ring_x_rotates_only_and_keeps_selection() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let cube = find_cube(&app);
        app.selection.select(Some(cube));
        app.tool = crate::gizmo::GizmoTool::Rotate;
        let before = app.world.transform_of(cube).expect("transform antes");

        let ctx = egui::Context::default();
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>, app: &mut EditorApp| {
            time += 0.016;
            viewport_frame(&ctx, app, events, time)
        };
        for _ in 0..4 {
            frame(Vec::new(), &mut app);
        }
        let rect = app.viewport_rect.expect("rect del Viewport tras el layout");
        let view = app.gizmo_view(rect);
        let origin =
            crate::inspector::global_position_of(&app.world, cube).expect("origen del gizmo");
        let rings = view.ring_segments(origin);
        let x_ring = rings.iter().find(|ring| ring.axis == 0).expect("anillo X");
        let (grab_index, _) = x_ring
            .points
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| a.y.partial_cmp(&b.y).expect("y finita"))
            .expect("punto inferior del anillo X");
        let to_pos = |point: gn_math::Vec2| egui::pos2(point.x, point.y);
        let grab = to_pos(x_ring.points[grab_index]);
        let modifiers = egui::Modifiers::default();

        frame(vec![egui::Event::PointerMoved(grab)], &mut app);
        assert_eq!(
            app.gizmo_hover,
            Some(crate::gizmo::GizmoHover::Axis(0)),
            "el hover debe marcar el anillo X"
        );

        frame(
            vec![egui::Event::PointerButton {
                pos: grab,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers,
            }],
            &mut app,
        );
        assert!(
            matches!(app.gizmo_drag, Some(crate::gizmo::GizmoDrag::Rotate(_))),
            "la pulsación agarra el anillo: {:?}",
            app.gizmo_drag
        );
        let mut last = grab;
        for step in 1..=6 {
            let index = (grab_index + step * 2) % x_ring.points.len();
            last = to_pos(x_ring.points[index]);
            frame(vec![egui::Event::PointerMoved(last)], &mut app);
        }
        frame(
            vec![egui::Event::PointerButton {
                pos: last,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers,
            }],
            &mut app,
        );
        assert!(app.gizmo_drag.is_none(), "al soltar el arrastre termina");

        let after = app.world.transform_of(cube).expect("transform tras rotar");
        let dot = (before.rotation.dot(after.rotation).abs()).clamp(0.0, 1.0);
        let angle_degrees = 2.0 * dot.acos().to_degrees();
        assert!(
            angle_degrees > 20.0 && angle_degrees < 170.0,
            "arrastrar el anillo debe girar el cubo: {angle_degrees}°"
        );
        assert_eq!(
            after.translation, before.translation,
            "la posición no cambia"
        );
        assert_eq!(after.scale, before.scale, "la escala no cambia");
        assert_eq!(
            app.selection.selected(),
            Some(cube),
            "la selección se conserva"
        );

        // Click derecho + arrastre: solo cámara, la rotación no se toca.
        let center = rect.center();
        frame(
            vec![
                egui::Event::PointerMoved(center),
                egui::Event::PointerButton {
                    pos: center,
                    button: egui::PointerButton::Secondary,
                    pressed: true,
                    modifiers,
                },
            ],
            &mut app,
        );
        frame(
            vec![egui::Event::PointerMoved(center + egui::vec2(30.0, 0.0))],
            &mut app,
        );
        frame(
            vec![egui::Event::PointerButton {
                pos: center + egui::vec2(30.0, 0.0),
                button: egui::PointerButton::Secondary,
                pressed: false,
                modifiers,
            }],
            &mut app,
        );
        let after_right = app
            .world
            .transform_of(cube)
            .expect("transform tras click derecho");
        assert_eq!(
            after_right.rotation, after.rotation,
            "el click derecho no gira"
        );
        assert!(
            app.gizmo_drag.is_none(),
            "el click derecho no agarra el anillo"
        );
        gn_log::assert_clean("test dragging_the_rotate_ring_x_rotates_only_and_keeps_selection");
    }

    /// 5c etapa 3 (ruta real de UI): arrastrar la manija X cambia solo la
    /// escala X; la central cambia los tres componentes por igual; la
    /// posición y la rotación no se tocan, la selección se conserva y el
    /// click derecho no escala nada.
    #[test]
    fn dragging_the_scale_handles_changes_only_scale_and_keeps_selection() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let cube = find_cube(&app);
        app.selection.select(Some(cube));
        app.tool = crate::gizmo::GizmoTool::Scale;
        let before = app.world.transform_of(cube).expect("transform antes");

        let ctx = egui::Context::default();
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>, app: &mut EditorApp| {
            time += 0.016;
            viewport_frame(&ctx, app, events, time)
        };
        for _ in 0..4 {
            frame(Vec::new(), &mut app);
        }
        let rect = app.viewport_rect.expect("rect del Viewport tras el layout");
        let view = app.gizmo_view(rect);
        let origin =
            crate::inspector::global_position_of(&app.world, cube).expect("origen del gizmo");
        let axes =
            crate::gizmo::local_axes_global(&app.world, cube).expect("ejes locales globales");
        let segments = view.segments_along(origin, axes);
        let x_segment = segments
            .iter()
            .find(|segment| segment.axis == 0)
            .expect("manija X");
        let to_pos = |point: gn_math::Vec2| egui::pos2(point.x, point.y);
        let tip = to_pos(gn_math::Vec2::new(
            x_segment.from.x + (x_segment.to.x - x_segment.from.x) * 0.85,
            x_segment.from.y + (x_segment.to.y - x_segment.from.y) * 0.85,
        ));
        let center = to_pos(x_segment.from);
        let modifiers = egui::Modifiers::default();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };

        // Manija de eje X: hover, agarre y arrastre alejando del objeto.
        frame(vec![egui::Event::PointerMoved(tip)], &mut app);
        assert_eq!(
            app.gizmo_hover,
            Some(crate::gizmo::GizmoHover::Axis(0)),
            "el hover debe marcar la manija X"
        );
        frame(vec![press(tip, true)], &mut app);
        assert!(
            matches!(app.gizmo_drag, Some(crate::gizmo::GizmoDrag::Scale(_))),
            "la pulsación agarra una manija de escala: {:?}",
            app.gizmo_drag
        );
        for step in 1..=4 {
            frame(
                vec![egui::Event::PointerMoved(
                    tip + egui::vec2(10.0 * step as f32, 0.0),
                )],
                &mut app,
            );
        }
        frame(vec![press(tip + egui::vec2(40.0, 0.0), false)], &mut app);
        assert!(app.gizmo_drag.is_none(), "al soltar el arrastre termina");

        let after_axis = app
            .world
            .transform_of(cube)
            .expect("transform tras escalar X");
        assert!(
            after_axis.scale.x > 1.25,
            "arrastrar la manija X alejando debe agrandar X: {:?}",
            after_axis.scale
        );
        assert_eq!(after_axis.scale.y, before.scale.y, "Y no cambia");
        assert_eq!(after_axis.scale.z, before.scale.z, "Z no cambia");
        assert_eq!(
            after_axis.translation, before.translation,
            "la posición no cambia"
        );
        assert_eq!(
            after_axis.rotation, before.rotation,
            "la rotación no cambia"
        );
        assert_eq!(
            app.selection.selected(),
            Some(cube),
            "la selección se conserva"
        );

        // Manija central: el hover en el centro manda sobre los ejes y
        // alejando del centro escala los tres por igual.
        frame(vec![egui::Event::PointerMoved(center)], &mut app);
        assert_eq!(
            app.gizmo_hover,
            Some(crate::gizmo::GizmoHover::Uniform),
            "el centro debe marcar la manija uniforme, no un eje"
        );
        let before_center = app
            .world
            .transform_of(cube)
            .expect("transform antes del centro");
        frame(vec![press(center, true)], &mut app);
        assert!(
            matches!(
                app.gizmo_drag,
                Some(crate::gizmo::GizmoDrag::Scale(drag))
                    if matches!(drag.handle, crate::gizmo::ScaleHandle::Uniform)
            ),
            "la pulsación en el centro agarra la manija uniforme: {:?}",
            app.gizmo_drag
        );
        for step in 1..=4 {
            frame(
                vec![egui::Event::PointerMoved(
                    center + egui::vec2(15.0 * step as f32, 0.0),
                )],
                &mut app,
            );
        }
        frame(vec![press(center + egui::vec2(60.0, 0.0), false)], &mut app);

        let after_center = app
            .world
            .transform_of(cube)
            .expect("transform tras escalar uniforme");
        let factors = [
            after_center.scale.x / before_center.scale.x,
            after_center.scale.y / before_center.scale.y,
            after_center.scale.z / before_center.scale.z,
        ];
        assert!(
            factors.iter().all(|factor| *factor > 1.4),
            "la manija central debe agrandar los tres ejes: {factors:?}"
        );
        assert!(
            (factors[0] - factors[1]).abs() < 1e-4 && (factors[1] - factors[2]).abs() < 1e-4,
            "factor uniforme en los tres ejes: {factors:?}"
        );
        assert_eq!(after_center.translation, before.translation);
        assert_eq!(after_center.rotation, before.rotation);
        assert_eq!(app.selection.selected(), Some(cube));

        // Click derecho + arrastre: solo cámara, la escala no se toca.
        frame(
            vec![
                egui::Event::PointerMoved(center),
                egui::Event::PointerButton {
                    pos: center,
                    button: egui::PointerButton::Secondary,
                    pressed: true,
                    modifiers,
                },
            ],
            &mut app,
        );
        frame(
            vec![egui::Event::PointerMoved(center + egui::vec2(30.0, 0.0))],
            &mut app,
        );
        frame(
            vec![egui::Event::PointerButton {
                pos: center + egui::vec2(30.0, 0.0),
                button: egui::PointerButton::Secondary,
                pressed: false,
                modifiers,
            }],
            &mut app,
        );
        let after_right = app
            .world
            .transform_of(cube)
            .expect("transform tras click derecho");
        assert_eq!(
            after_right.scale, after_center.scale,
            "el click derecho no escala"
        );
        assert!(
            app.gizmo_drag.is_none(),
            "el click derecho no agarra manijas"
        );
        gn_log::assert_clean(
            "test dragging_the_scale_handles_changes_only_scale_and_keeps_selection",
        );
    }

    /// Un frame headless del panel Jerarquía con eventos dados (5d):
    /// la ruta real de la UI — filas, flechas y scroll — sobre un
    /// `CentralPanel` de 300x600, sin ventana.
    fn hierarchy_frame(
        ctx: &egui::Context,
        app: &mut EditorApp,
        events: Vec<egui::Event>,
        time: f64,
    ) -> egui::FullOutput {
        let input = egui::RawInput {
            events,
            time: Some(time),
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(300.0, 600.0),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| app.hierarchy_panel(ui));
        });
        output.textures_delta.clear();
        output
    }

    fn output_texts(output: &egui::FullOutput) -> Vec<String> {
        output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Text(text) => Some(text.galley.text().to_string()),
                _ => None,
            })
            .collect()
    }

    fn find_demo(app: &EditorApp, name: &str) -> gn_scene::Entity {
        app.world
            .entities()
            .into_iter()
            .find(|entity| app.world.name_of(*entity).as_deref() == Some(name))
            .unwrap_or_else(|| panic!("la escena demo tiene {name}"))
    }

    fn layout_row(app: &EditorApp, entity: gn_scene::Entity) -> HierarchyLayoutRow {
        app.hierarchy_layout
            .iter()
            .find(|row| row.entity == entity)
            .copied()
            .unwrap_or_else(|| {
                panic!(
                    "la entidad debe tener fila visible; filas: {:?}",
                    app.hierarchy_layout
                        .iter()
                        .map(|row| row.entity)
                        .collect::<Vec<_>>()
                )
            })
    }

    fn render_with_world_light(
        app: &mut EditorApp,
        width: u32,
        height: u32,
    ) -> gn_rhi::CapturedImage {
        let renderer = app.renderer.as_mut().expect("renderer creado");
        let lights = directional_lights_for_renderer(&app.world);
        renderer.set_lights(&lights, 0.15);
        renderer
            .render_offscreen_with_outline(width, height, &app.camera, &app.draw_items, None)
            .expect("render por la ruta del Viewport")
    }

    fn shadow_bbox(
        with_shadows: &gn_rhi::CapturedImage,
        shadows_off: &gn_rhi::CapturedImage,
    ) -> (usize, u32, u32, u32, u32) {
        let (mut count, mut min_x, mut min_y) = (0usize, u32::MAX, u32::MAX);
        let (mut max_x, mut max_y) = (0u32, 0u32);
        for y in 0..with_shadows.height {
            for x in 0..with_shadows.width {
                let index = ((y * with_shadows.width + x) * 4) as usize;
                let mut darken = 0i32;
                for channel in 0..3 {
                    let off = shadows_off.rgba[index + channel] as i32;
                    let on = with_shadows.rgba[index + channel] as i32;
                    darken = darken.max(off - on);
                }
                if darken > 10 {
                    count += 1;
                    min_x = min_x.min(x);
                    max_x = max_x.max(x);
                    min_y = min_y.min(y);
                    max_y = max_y.max(y);
                }
            }
        }
        (count, min_x, min_y, max_x, max_y)
    }

    /// 5d (ruta real de UI): pasar el cursor por la fila del Cubo no
    /// selecciona ni ensucia el Viewport; el click selecciona en la
    /// selección única, ensucia el Viewport una vez y no mueve nada.
    #[test]
    fn clicking_the_cube_hierarchy_row_selects_it_and_dirties_the_viewport() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let cube = find_demo(&app, app.i18n.t(TextKey::DemoCube));
        let plane = find_demo(&app, "Plano");
        let light = find_demo(&app, "Luz direccional");
        let cube_before = app.world.transform_of(cube).expect("transform del cubo");
        let light_before = app.world.transform_of(light).expect("transform de la luz");

        let ctx = egui::Context::default();
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>, app: &mut EditorApp| {
            time += 0.016;
            hierarchy_frame(&ctx, app, events, time)
        };
        for _ in 0..4 {
            frame(Vec::new(), &mut app);
        }
        let row = layout_row(&app, cube);
        assert!(!row.selected, "sin selección al empezar");
        app.viewport_dirty = false;
        app.viewport_renders = 0;

        // Hover: ni selección ni repintado del Viewport.
        frame(vec![egui::Event::PointerMoved(row.rect.center())], &mut app);
        assert_eq!(app.selection.selected(), None, "el hover no selecciona");
        assert!(
            !app.viewport_dirty && app.viewport_renders == 0,
            "el hover no debe re-renderizar el Viewport"
        );

        let modifiers = egui::Modifiers::default();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };
        frame(vec![press(row.rect.center(), true)], &mut app);
        frame(vec![press(row.rect.center(), false)], &mut app);
        assert_eq!(
            app.selection.selected(),
            Some(cube),
            "el click en la fila del Cubo lo selecciona"
        );
        assert!(
            app.viewport_dirty,
            "seleccionar desde la Jerarquía pide repintar el Viewport (contorno y gizmo)"
        );
        assert_eq!(
            app.world.transform_of(cube),
            Some(cube_before),
            "el click no mueve al cubo"
        );
        assert_eq!(
            app.world.transform_of(light),
            Some(light_before),
            "el click no toca a la luz"
        );

        frame(Vec::new(), &mut app);
        assert!(
            layout_row(&app, cube).selected,
            "la fila del Cubo queda marcada"
        );
        assert!(!layout_row(&app, plane).selected);
        assert!(!layout_row(&app, light).selected);
        gn_log::assert_clean(
            "test clicking_the_cube_hierarchy_row_selects_it_and_dirties_the_viewport",
        );
    }

    /// 5d/5e (ruta real de UI): el click en la fila de la luz la selecciona
    /// (antes inalcanzable), el Inspector muestra Transform y Luz sin
    /// contorno, con gizmo de Mover y Rotar (5e) pero nunca de Escalar,
    /// W/E/R siguen cambiando la herramienta con el
    /// puntero en el Viewport, y las teclas sobre la Jerarquía no hacen
    /// nada (sin campos de texto ahí: nada que disparar).
    #[test]
    fn clicking_the_light_hierarchy_row_selects_it_with_move_and_rotate_but_no_scale() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let light = find_demo(&app, "Luz direccional");
        let cube = find_demo(&app, app.i18n.t(TextKey::DemoCube));
        let light_before = app.world.transform_of(light).expect("transform de la luz");

        let ctx = egui::Context::default();
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>, app: &mut EditorApp| {
            time += 0.016;
            hierarchy_frame(&ctx, app, events, time)
        };
        for _ in 0..4 {
            frame(Vec::new(), &mut app);
        }
        let row = layout_row(&app, light);
        let modifiers = egui::Modifiers::default();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };
        frame(vec![press(row.rect.center(), true)], &mut app);
        frame(vec![press(row.rect.center(), false)], &mut app);
        assert_eq!(
            app.selection.selected(),
            Some(light),
            "el click en la fila de la luz la selecciona"
        );
        assert!(app.viewport_dirty, "la selección pide repintar el Viewport");
        assert_eq!(
            app.world.transform_of(light),
            Some(light_before),
            "el click no mueve ni gira la luz"
        );

        // Teclas W/E/R con el puntero sobre la Jerarquía: sin efecto.
        let key = |key: egui::Key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        frame(
            vec![
                egui::Event::PointerMoved(row.rect.center()),
                key(egui::Key::E),
            ],
            &mut app,
        );
        assert_eq!(
            app.tool,
            crate::gizmo::GizmoTool::Move,
            "la Jerarquía no consume atajos de herramienta"
        );
        assert_eq!(app.selection.selected(), Some(light));
        // Soltar la E: si quedara pulsada, egui marcaría repetida la
        // siguiente pulsación en el Viewport y no cambiaría de herramienta.
        frame(
            vec![egui::Event::Key {
                key: egui::Key::E,
                physical_key: None,
                pressed: false,
                repeat: false,
                modifiers,
            }],
            &mut app,
        );

        // Sin malla: sin contorno, pero con origen de gizmo (5e).
        let items = crate::selection::pick_items(&app.world);
        assert!(
            crate::outline::outline_spec(&app.world, app.selection, &items).is_none(),
            "la luz no tiene contorno"
        );
        assert_eq!(
            app.gizmo_origin(),
            Some(light),
            "la luz seleccionada ancla el gizmo de Mover y Rotar (5e)"
        );

        // El Inspector muestra su nombre, su Transform y su Luz.
        for step in 0..3 {
            let _ = inspector_frame(&ctx, &mut app, Vec::new(), 10.0 + step as f64 * 0.016);
        }
        let (_, texts) = inspector_frame(&ctx, &mut app, Vec::new(), 10.064);
        assert!(
            texts
                .iter()
                .any(|(text, _)| text.trim() == "Luz direccional"),
            "el Inspector debe encabezar con el nombre de la luz: {texts:?}"
        );
        assert!(
            texts.iter().any(|(text, _)| text.trim() == "Posición"),
            "el Inspector debe mostrar el Transform de la luz: {texts:?}"
        );
        assert!(
            texts.iter().any(|(text, _)| text.trim() == "Rotación"),
            "el Inspector debe mostrar la Rotación de la luz: {texts:?}"
        );
        assert!(
            !texts.iter().any(|(text, _)| text.trim() == "Escala"),
            "el Inspector de la luz no debe pintar la fila de Escala (5e): {texts:?}"
        );
        // 4e etapa 2 / revisión de interfaz: color e intensidad son
        // editables: se ven sus etiquetas y la casilla de sombra (el
        // color se elige en el selector flotante, sin textos de canal).
        assert!(
            texts.iter().any(|(text, _)| text.trim() == "Color"),
            "el Inspector debe mostrar la fila de color de la luz: {texts:?}"
        );
        assert!(
            texts.iter().any(|(text, _)| text.trim() == "Intensidad")
                && texts.iter().any(|(text, _)| text.trim() == "0.85"),
            "el Inspector debe mostrar la intensidad editable de la luz: {texts:?}"
        );
        assert!(
            texts
                .iter()
                .any(|(text, _)| text.trim() == "Proyecta sombra"),
            "el Inspector debe mostrar la casilla de sombra de la luz: {texts:?}"
        );

        // W/E/R con el puntero sobre el Viewport siguen cambiando la
        // herramienta, y con la luz seleccionada se dibuja el gizmo de
        // Mover y de Rotar, pero nunca el de Escalar (5e).
        for step in 0..3 {
            let _ = viewport_frame(&ctx, &mut app, Vec::new(), 20.0 + step as f64 * 0.016);
        }
        let rect = app.viewport_rect.expect("rect del Viewport");
        for (step, (key_code, expected)) in [
            (egui::Key::E, crate::gizmo::GizmoTool::Rotate),
            // 5e: R con la luz seleccionada no cambia la herramienta.
            (egui::Key::R, crate::gizmo::GizmoTool::Rotate),
            (egui::Key::W, crate::gizmo::GizmoTool::Move),
        ]
        .into_iter()
        .enumerate()
        {
            let output = viewport_frame(
                &ctx,
                &mut app,
                vec![
                    egui::Event::PointerMoved(rect.center()),
                    egui::Event::Key {
                        key: key_code,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers,
                    },
                ],
                20.064 + step as f64 * 0.016,
            );
            assert_eq!(app.tool, expected, "W/E/R sigue cambiando la herramienta");
            match expected {
                crate::gizmo::GizmoTool::Move => {
                    let colors = axis_line_colors(&output);
                    for axis in 0..3 {
                        assert!(
                            colors.contains(&axis_color(axis)),
                            "con la luz, Mover dibuja el eje {axis}: {colors:?}"
                        );
                    }
                }
                crate::gizmo::GizmoTool::Rotate => {
                    let colors = axis_closed_line_colors(&output);
                    for axis in 0..3 {
                        assert!(
                            colors.contains(&axis_color(axis)),
                            "con la luz, Rotar dibuja el anillo del eje {axis}: {colors:?}"
                        );
                    }
                }
                crate::gizmo::GizmoTool::Scale => {
                    assert!(
                        axis_line_colors(&output).is_empty()
                            && axis_closed_line_colors(&output).is_empty(),
                        "con la luz no se dibuja gizmo de Escalar: {:?}",
                        axis_line_colors(&output)
                    );
                }
            }
            assert!(app.gizmo_drag.is_none(), "sin pulsación no hay arrastre");
        }

        // Con la luz seleccionada (herramienta en Mover tras la W), el
        // botón Escalar está deshabilitado: clickarlo no cambia nada.
        // Desde 5f es un icono sin texto: su rect es el registrado.
        let _ = viewport_frame(&ctx, &mut app, Vec::new(), 21.0);
        let scale_button = app
            .tool_button_rects
            .iter()
            .find(|(tool, _, _)| *tool == crate::gizmo::GizmoTool::Scale)
            .map(|(_, rect, _)| rect.center())
            .expect("el botón Escalar (icono) debe pintarse");
        let press_at = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };
        viewport_frame(
            &ctx,
            &mut app,
            vec![egui::Event::PointerMoved(scale_button)],
            21.016,
        );
        viewport_frame(&ctx, &mut app, vec![press_at(scale_button, true)], 21.032);
        viewport_frame(&ctx, &mut app, vec![press_at(scale_button, false)], 21.048);
        assert_eq!(
            app.tool,
            crate::gizmo::GizmoTool::Move,
            "el botón Escalar deshabilitado no cambia la herramienta"
        );

        // Soltar E/R/W: si quedaran pulsadas, egui marcaría repetida
        // la siguiente pulsación de R y no cambiaría de herramienta.
        for (step, key_code) in [egui::Key::E, egui::Key::R, egui::Key::W]
            .into_iter()
            .enumerate()
        {
            viewport_frame(
                &ctx,
                &mut app,
                vec![
                    egui::Event::PointerMoved(rect.center()),
                    egui::Event::Key {
                        key: key_code,
                        physical_key: None,
                        pressed: false,
                        repeat: false,
                        modifiers,
                    },
                ],
                22.0 + step as f64 * 0.016,
            );
        }

        // Ni forzando la herramienta por código hay gizmo de escala.
        app.tool = crate::gizmo::GizmoTool::Scale;
        let output = viewport_frame(&ctx, &mut app, Vec::new(), 23.0);
        assert!(
            axis_line_colors(&output).is_empty() && axis_closed_line_colors(&output).is_empty(),
            "con la luz tampoco hay gizmo de escala forzando la herramienta"
        );

        // Al volver a seleccionar una malla, R funciona como siempre.
        app.selection.select(Some(cube));
        viewport_frame(
            &ctx,
            &mut app,
            vec![
                egui::Event::PointerMoved(rect.center()),
                egui::Event::Key {
                    key: egui::Key::R,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers,
                },
            ],
            23.016,
        );
        assert_eq!(
            app.tool,
            crate::gizmo::GizmoTool::Scale,
            "con una malla seleccionada, R vuelve a activar Escalar"
        );

        // Y el Inspector de una malla sí pinta la fila de Escala.
        for step in 0..3 {
            let _ = inspector_frame(&ctx, &mut app, Vec::new(), 30.0 + step as f64 * 0.016);
        }
        let (_, cube_texts) = inspector_frame(&ctx, &mut app, Vec::new(), 30.064);
        assert!(
            cube_texts.iter().any(|(text, _)| text.trim() == "Escala"),
            "el Inspector de una malla debe pintar la fila de Escala: {cube_texts:?}"
        );

        assert_eq!(
            app.world.transform_of(light),
            Some(light_before),
            "los atajos no tocan la luz"
        );
        gn_log::assert_clean(
            "test clicking_the_light_hierarchy_row_selects_it_with_move_and_rotate_but_no_scale",
        );
    }

    /// 5d (ruta real de UI): click en el Cubo del Viewport marca su fila
    /// de la Jerarquía (misma selección), y click en vacío la desmarca.
    #[test]
    fn viewport_clicks_mark_and_clear_the_hierarchy_row() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let cube = find_demo(&app, app.i18n.t(TextKey::DemoCube));
        let plane = find_demo(&app, "Plano");
        let light = find_demo(&app, "Luz direccional");

        let ctx = egui::Context::default();
        let mut time = 0.0;
        // Un solo reloj para los dos paneles: egui no acepta tiempos
        // que retrocedan al alternar Viewport y Jerarquía en el mismo ctx.
        let mut frame = |events: Vec<egui::Event>, app: &mut EditorApp, viewport: bool| {
            time += 0.016;
            if viewport {
                viewport_frame(&ctx, app, events, time)
            } else {
                hierarchy_frame(&ctx, app, events, time)
            }
        };
        for _ in 0..4 {
            frame(Vec::new(), &mut app, true);
        }
        let rect = app.viewport_rect.expect("rect del Viewport");
        let view = app.gizmo_view(rect);
        let origin =
            crate::inspector::global_position_of(&app.world, cube).expect("origen del cubo");
        let projected = view.project(origin).expect("el cubo delante de la cámara");
        let cube_px = egui::pos2(projected.x, projected.y);
        let modifiers = egui::Modifiers::default();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };

        frame(vec![egui::Event::PointerMoved(cube_px)], &mut app, true);
        frame(vec![press(cube_px, true)], &mut app, true);
        frame(vec![press(cube_px, false)], &mut app, true);
        assert_eq!(
            app.selection.selected(),
            Some(cube),
            "el click en el Cubo del Viewport lo selecciona"
        );

        frame(Vec::new(), &mut app, false);
        assert!(
            layout_row(&app, cube).selected,
            "la fila del Cubo queda marcada tras el click en el Viewport"
        );
        assert!(!layout_row(&app, plane).selected);
        assert!(!layout_row(&app, light).selected);

        // El click en vacío va a la esquina superior derecha: la izquierda
        // es ahora el cluster de herramientas dentro del Viewport.
        let corner = egui::pos2(rect.max.x - 8.0, rect.min.y + 8.0);
        frame(vec![egui::Event::PointerMoved(corner)], &mut app, true);
        frame(vec![press(corner, true)], &mut app, true);
        frame(vec![press(corner, false)], &mut app, true);
        assert_eq!(
            app.selection.selected(),
            None,
            "el click en vacío del Viewport deselecciona"
        );

        frame(Vec::new(), &mut app, false);
        assert!(
            app.hierarchy_layout.iter().all(|row| !row.selected),
            "ninguna fila queda marcada tras deseleccionar"
        );
        gn_log::assert_clean("test viewport_clicks_mark_and_clear_the_hierarchy_row");
    }

    /// 5d (ruta real de UI): un árbol de dos niveles se pliega y se
    /// despliega desde la flecha sin cambiar la selección; la fila del
    /// ancestro plegado marca que contiene a la seleccionada oculta;
    /// un hijo se selecciona por su fila, todo sin mover nada, y una
    /// entidad sin nombre se muestra con el texto por defecto de i18n.
    #[test]
    fn hierarchy_tree_collapses_without_changing_the_selection() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let parent = app.world.spawn();
        app.world
            .insert(parent, gn_scene::Name("Padre".into()))
            .unwrap();
        let child = app.world.spawn();
        app.world
            .insert(child, gn_scene::Name("Hija".into()))
            .unwrap();
        let grandchild = app.world.spawn();
        app.world
            .insert(grandchild, gn_scene::Name("Nieta".into()))
            .unwrap();
        let unnamed = app.world.spawn();
        app.world.set_parent(child, parent).unwrap();
        app.world.set_parent(grandchild, child).unwrap();
        app.world.propagate();
        let child_before = app.world.transform_of(child).expect("transform de la hija");

        let ctx = egui::Context::default();
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>, app: &mut EditorApp| {
            time += 0.016;
            hierarchy_frame(&ctx, app, events, time)
        };
        let mut output = hierarchy_frame(&ctx, &mut app, Vec::new(), 0.0);
        for _ in 0..3 {
            output = frame(Vec::new(), &mut app);
        }
        assert!(
            output_texts(&output)
                .iter()
                .any(|text| text.trim() == I18n::spanish().t(TextKey::UnnamedEntity)),
            "la entidad sin nombre debe mostrar el texto por defecto: {:?}",
            output_texts(&output)
        );
        let _ = unnamed;
        let parent_row = layout_row(&app, parent);
        let child_row = layout_row(&app, child);
        let grandchild_row = layout_row(&app, grandchild);
        assert!(
            parent_row.icon_rect.min.x < child_row.icon_rect.min.x
                && child_row.icon_rect.min.x < grandchild_row.icon_rect.min.x,
            "la indentación crece con la profundidad: {} < {} < {}",
            parent_row.icon_rect.min.x,
            child_row.icon_rect.min.x,
            grandchild_row.icon_rect.min.x
        );
        assert!(parent_row.arrow_rect.is_some() && child_row.arrow_rect.is_some());
        assert!(
            grandchild_row.arrow_rect.is_none(),
            "la hoja no lleva flecha"
        );

        let modifiers = egui::Modifiers::default();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };
        let click =
            |pos: egui::Pos2,
             frame: &mut dyn FnMut(Vec<egui::Event>, &mut EditorApp) -> egui::FullOutput,
             app: &mut EditorApp| {
                frame(vec![egui::Event::PointerMoved(pos)], app);
                frame(vec![press(pos, true)], app);
                frame(vec![press(pos, false)], app);
            };

        // Seleccionar a la nieta por su fila.
        click(grandchild_row.rect.center(), &mut frame, &mut app);
        assert_eq!(app.selection.selected(), Some(grandchild));
        assert_eq!(
            app.world.transform_of(child),
            Some(child_before),
            "el click en la Jerarquía no mueve a nadie"
        );

        // Plegar el Padre: la nieta queda oculta y sigue seleccionada.
        app.viewport_dirty = false;
        let arrow = layout_row(&app, parent)
            .arrow_rect
            .expect("flecha del Padre");
        click(arrow.center(), &mut frame, &mut app);
        assert_eq!(
            app.selection.selected(),
            Some(grandchild),
            "plegar no cambia la selección"
        );
        assert!(
            !app.viewport_dirty,
            "plegar no cambia contorno ni gizmo: el Viewport no se repinta"
        );
        frame(Vec::new(), &mut app);
        assert!(
            layout_row(&app, parent).selected_hidden,
            "la fila plegada que contiene a la seleccionada lo indica"
        );
        assert!(
            !layout_row(&app, parent).selected,
            "el Padre no es el seleccionado"
        );
        assert!(
            app.hierarchy_layout.iter().all(|row| row.entity != child),
            "la hija queda oculta tras plegar"
        );
        assert!(
            app.hierarchy_layout
                .iter()
                .all(|row| row.entity != grandchild),
            "la nieta queda oculta tras plegar"
        );

        // Desplegar el Padre, seleccionar a la hija por su fila y plegar
        // la hija: la selección (la propia hija, visible) no cambia.
        let arrow = layout_row(&app, parent)
            .arrow_rect
            .expect("flecha del Padre");
        click(arrow.center(), &mut frame, &mut app);
        frame(Vec::new(), &mut app);
        let child_row = layout_row(&app, child);
        click(child_row.rect.center(), &mut frame, &mut app);
        assert_eq!(app.selection.selected(), Some(child));
        let arrow = layout_row(&app, child)
            .arrow_rect
            .expect("flecha de la Hija");
        click(arrow.center(), &mut frame, &mut app);
        assert_eq!(
            app.selection.selected(),
            Some(child),
            "plegar la hija no la deselecciona"
        );
        frame(Vec::new(), &mut app);
        assert!(layout_row(&app, child).selected, "su fila sigue marcada");
        assert!(
            app.hierarchy_layout
                .iter()
                .all(|row| row.entity != grandchild),
            "la nieta queda oculta bajo la hija plegada"
        );
        gn_log::assert_clean("test hierarchy_tree_collapses_without_changing_the_selection");
    }

    /// 5d (luz, GPU): editar la Rotación de la luz en el Inspector
    /// (la misma operación pura que llama `ui()`) cambia la dirección
    /// que lee `render_viewport` de `World::directional_light` y, con
    /// ella, la sombra del cubo en el Viewport.
    #[test]
    fn editing_the_light_rotation_changes_the_viewport_light_and_its_shadow() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let light = find_demo(&app, "Luz direccional");
        app.selection.select(Some(light));
        let before_direction = app
            .world
            .directional_light()
            .expect("luz del mundo")
            .direction;
        let before_rotation = app.world.transform_of(light).expect("transform de la luz");

        let _ = render_with_world_light(&mut app, 800, 600);
        let image_before = render_with_world_light(&mut app, 800, 600);
        app.renderer
            .as_mut()
            .expect("renderer creado")
            .set_shadows_enabled(false);
        let _ = render_with_world_light(&mut app, 800, 600);
        let off_before = render_with_world_light(&mut app, 800, 600);
        let shadow_before = shadow_bbox(&image_before, &off_before);

        // Yaw +90 por el mismo camino que el campo Rotación del Inspector.
        app.viewport_dirty = false;
        assert!(app.apply_rotation_edit(light, 1, 90.0).unwrap());
        assert!(
            app.viewport_dirty,
            "la edición ensucia el Viewport como en el Inspector"
        );
        let after_direction = app
            .world
            .directional_light()
            .expect("luz del mundo")
            .direction;
        let dot = gn_math::Vec3::from(before_direction)
            .dot(gn_math::Vec3::from(after_direction))
            .clamp(-1.0, 1.0);
        assert!(
            dot < 0.9,
            "la dirección debe girar de verdad: antes {before_direction:?}, después {after_direction:?} (cos {dot})"
        );

        app.renderer
            .as_mut()
            .expect("renderer creado")
            .set_shadows_enabled(true);
        let _ = render_with_world_light(&mut app, 800, 600);
        let image_after = render_with_world_light(&mut app, 800, 600);
        app.renderer
            .as_mut()
            .expect("renderer creado")
            .set_shadows_enabled(false);
        let _ = render_with_world_light(&mut app, 800, 600);
        let off_after = render_with_world_light(&mut app, 800, 600);
        let shadow_after = shadow_bbox(&image_after, &off_after);

        let mut differing = 0usize;
        for (before_pixel, after_pixel) in
            image_before.rgba.chunks(4).zip(image_after.rgba.chunks(4))
        {
            if (0..3).any(|channel| before_pixel[channel].abs_diff(after_pixel[channel]) > 10) {
                differing += 1;
            }
        }
        assert!(
            differing > 500,
            "girar la luz debe cambiar la imagen del Viewport: {differing} píxeles"
        );
        assert!(
            shadow_after.0 >= 500,
            "la sombra sigue ahí tras girar la luz: {shadow_after:?}"
        );
        let moved = (shadow_before.1.abs_diff(shadow_after.1) >= 5)
            || (shadow_before.2.abs_diff(shadow_after.2) >= 5)
            || (shadow_before.3.abs_diff(shadow_after.3) >= 5)
            || (shadow_before.4.abs_diff(shadow_after.4) >= 5);
        assert!(
            moved,
            "la sombra debe desplazarse al girar la luz: antes {shadow_before:?}, después {shadow_after:?}"
        );
        let after_rotation = app.world.transform_of(light).expect("transform de la luz");
        assert_eq!(
            after_rotation.translation, before_rotation.translation,
            "la rotación no toca la posición"
        );
        assert_eq!(after_rotation.scale, before_rotation.scale, "ni la escala");
        gn_log::assert_clean(
            "test editing_the_light_rotation_changes_the_viewport_light_and_its_shadow",
        );
    }

    /// 5e (ruta real de UI): click en el marcador de la luz del
    /// Viewport la selecciona y marca su fila; el marcador tiene
    /// prioridad sobre la malla que haya debajo (es lo pintado encima
    /// en el overlay), pero el click en la malla sigue seleccionándola
    /// cuando no hay marcador encima.
    #[test]
    fn clicking_the_light_marker_in_the_viewport_selects_the_light() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let light = find_demo(&app, "Luz direccional");
        let cube = find_demo(&app, app.i18n.t(TextKey::DemoCube));
        let cube_origin =
            crate::inspector::global_position_of(&app.world, cube).expect("origen del cubo");
        let light_before = app.world.transform_of(light).expect("transform de la luz");

        let ctx = egui::Context::default();
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>, app: &mut EditorApp, viewport: bool| {
            time += 0.016;
            if viewport {
                viewport_frame(&ctx, app, events, time)
            } else {
                hierarchy_frame(&ctx, app, events, time)
            }
        };
        for _ in 0..4 {
            frame(Vec::new(), &mut app, true);
        }
        let rect = app.viewport_rect.expect("rect del Viewport");
        let modifiers = egui::Modifiers::default();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };
        let click =
            |pos: egui::Pos2,
             frame: &mut dyn FnMut(Vec<egui::Event>, &mut EditorApp, bool) -> egui::FullOutput,
             app: &mut EditorApp| {
                frame(vec![egui::Event::PointerMoved(pos)], app, true);
                frame(vec![press(pos, true)], app, true);
                frame(vec![press(pos, false)], app, true);
            };
        let marker_center = |app: &EditorApp| {
            let view = app.gizmo_view(rect);
            let markers = app.light_markers(&view);
            let (_, marker) = markers
                .iter()
                .find(|(entity, _)| *entity == light)
                .expect("la luz tiene marcador");
            egui::pos2(marker.center.x, marker.center.y)
        };

        // Click en el disco solar: selecciona la luz y marca su fila.
        click(marker_center(&app), &mut frame, &mut app);
        assert_eq!(
            app.selection.selected(),
            Some(light),
            "el click en el marcador selecciona la luz"
        );
        assert_eq!(
            app.world.transform_of(light),
            Some(light_before),
            "el click no mueve la luz"
        );
        frame(Vec::new(), &mut app, false);
        assert!(
            layout_row(&app, light).selected,
            "la fila de la luz queda marcada"
        );
        assert!(!layout_row(&app, cube).selected);

        // Prioridad: con la luz justo sobre el centro del cubo, el
        // click ahí selecciona la luz (el marcador se pinta encima),
        // no el cubo que el picking recogería.
        assert!(app.apply_global_position_edit(light, cube_origin).unwrap());
        // El click en vacío va a la esquina superior derecha: la izquierda
        // es ahora el cluster de herramientas dentro del Viewport.
        let corner = egui::pos2(rect.max.x - 8.0, rect.min.y + 8.0);
        click(corner, &mut frame, &mut app);
        assert_eq!(
            app.selection.selected(),
            None,
            "click en vacío deselecciona"
        );
        frame(Vec::new(), &mut app, true);
        let projected_cube = {
            let view = app.gizmo_view(rect);
            let point = view.project(cube_origin).expect("cubo delante");
            egui::pos2(point.x, point.y)
        };
        click(projected_cube, &mut frame, &mut app);
        assert_eq!(
            app.selection.selected(),
            Some(light),
            "sobre el cubo y el marcador a la vez manda el marcador"
        );

        // Sin marcador encima (luz apartada), el click en la malla
        // sigue seleccionando la malla como siempre.
        assert!(
            app.apply_global_position_edit(light, gn_math::Vec3::new(3.0, 2.0, 0.0))
                .unwrap()
        );
        app.selection.select(None);
        frame(Vec::new(), &mut app, true);
        click(projected_cube, &mut frame, &mut app);
        assert_eq!(
            app.selection.selected(),
            Some(cube),
            "sin marcador encima, el click selecciona el cubo"
        );
        frame(Vec::new(), &mut app, false);
        assert!(
            layout_row(&app, cube).selected,
            "la fila del cubo queda marcada"
        );
        gn_log::assert_clean("test clicking_the_light_marker_in_the_viewport_selects_the_light");
    }

    /// 5e (ruta real de UI): arrastrar el eje X de Mover sobre la luz
    /// cambia solo su posición global; la textura del Viewport no se
    /// re-renderiza (la imagen queda idéntica: mover una luz
    /// direccional no cambia su iluminación) y el click derecho no
    /// mueve nada.
    #[test]
    fn dragging_the_move_gizmo_on_the_light_moves_only_position_and_keeps_the_texture() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let light = find_demo(&app, "Luz direccional");
        app.selection.select(Some(light));
        let before = app.world.transform_of(light).expect("transform antes");
        let direction_before = app.world.directional_light().expect("luz del mundo");

        let _ = render_with_world_light(&mut app, 800, 600);
        let image_before = render_with_world_light(&mut app, 800, 600);

        let ctx = egui::Context::default();
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>, app: &mut EditorApp| {
            time += 0.016;
            viewport_frame(&ctx, app, events, time)
        };
        for _ in 0..4 {
            frame(Vec::new(), &mut app);
        }
        app.viewport_dirty = false;
        app.viewport_renders = 0;
        let rect = app.viewport_rect.expect("rect del Viewport");
        let view = app.gizmo_view(rect);
        let origin =
            crate::inspector::global_position_of(&app.world, light).expect("origen de la luz");
        let segments = view.segments(origin);
        let x_segment = segments
            .iter()
            .find(|segment| segment.axis == 0)
            .expect("segmento X");
        let grab = egui::pos2(
            x_segment.from.x + (x_segment.to.x - x_segment.from.x) * 0.55,
            x_segment.from.y + (x_segment.to.y - x_segment.from.y) * 0.55,
        );
        let modifiers = egui::Modifiers::default();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };

        frame(vec![egui::Event::PointerMoved(grab)], &mut app);
        assert_eq!(
            app.gizmo_hover,
            Some(crate::gizmo::GizmoHover::Axis(0)),
            "el hover marca el eje X de la luz"
        );
        frame(vec![press(grab, true)], &mut app);
        assert!(
            app.gizmo_drag.is_some(),
            "la pulsación agarra el eje de la luz"
        );
        for step in 1..=4 {
            frame(
                vec![egui::Event::PointerMoved(
                    grab + egui::vec2(10.0 * step as f32, 0.0),
                )],
                &mut app,
            );
        }
        frame(vec![press(grab + egui::vec2(40.0, 0.0), false)], &mut app);
        assert!(app.gizmo_drag.is_none(), "al soltar el arrastre termina");

        let after = app.world.transform_of(light).expect("transform tras mover");
        assert!(
            after.translation.x > before.translation.x + 0.3,
            "arrastrar la X de la luz debe moverla en X: {before:?} -> {after:?}"
        );
        assert!(
            (after.translation.y - before.translation.y).abs() < 1e-4
                && (after.translation.z - before.translation.z).abs() < 1e-4,
            "solo cambia X: {before:?} -> {after:?}"
        );
        assert_eq!(after.rotation, before.rotation, "la rotación no cambia");
        assert_eq!(after.scale, before.scale, "la escala no cambia");
        assert_eq!(
            app.selection.selected(),
            Some(light),
            "la selección se conserva"
        );
        assert!(
            !app.viewport_dirty && app.viewport_renders == 0,
            "mover la luz solo cambia el overlay: sin re-render de la textura"
        );

        let image_after = render_with_world_light(&mut app, 800, 600);
        assert_eq!(
            image_after.rgba, image_before.rgba,
            "mover la luz no cambia la iluminación: la imagen queda idéntica"
        );
        let direction_after = app.world.directional_light().expect("luz del mundo");
        assert_eq!(
            direction_after.direction, direction_before.direction,
            "la dirección no cambia al mover"
        );

        // Click derecho + arrastre: solo cámara, la luz no se mueve.
        let center = rect.center();
        frame(
            vec![
                egui::Event::PointerMoved(center),
                egui::Event::PointerButton {
                    pos: center,
                    button: egui::PointerButton::Secondary,
                    pressed: true,
                    modifiers,
                },
            ],
            &mut app,
        );
        frame(
            vec![egui::Event::PointerMoved(center + egui::vec2(30.0, 0.0))],
            &mut app,
        );
        frame(
            vec![egui::Event::PointerButton {
                pos: center + egui::vec2(30.0, 0.0),
                button: egui::PointerButton::Secondary,
                pressed: false,
                modifiers,
            }],
            &mut app,
        );
        assert_eq!(
            app.world.transform_of(light),
            Some(after),
            "el click derecho no mueve la luz"
        );
        gn_log::assert_clean(
            "test dragging_the_move_gizmo_on_the_light_moves_only_position_and_keeps_the_texture",
        );
    }

    /// 5e (ruta real de UI): arrastrar el anillo Y de Rotar sobre la
    /// luz cambia su cuaternión y con él la dirección y la sombra en
    /// vivo, sin tocar posición ni escala; el click derecho no gira.
    #[test]
    fn dragging_the_rotate_ring_on_the_light_rotates_it_and_moves_the_shadow() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let light = find_demo(&app, "Luz direccional");
        app.selection.select(Some(light));
        app.tool = crate::gizmo::GizmoTool::Rotate;
        let before = app.world.transform_of(light).expect("transform antes");
        let direction_before = gn_math::Vec3::from(
            app.world
                .directional_light()
                .expect("luz del mundo")
                .direction,
        );

        let _ = render_with_world_light(&mut app, 800, 600);
        let image_before = render_with_world_light(&mut app, 800, 600);
        app.renderer
            .as_mut()
            .expect("renderer creado")
            .set_shadows_enabled(false);
        let _ = render_with_world_light(&mut app, 800, 600);
        let off_before = render_with_world_light(&mut app, 800, 600);
        let shadow_before = shadow_bbox(&image_before, &off_before);

        let ctx = egui::Context::default();
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>, app: &mut EditorApp| {
            time += 0.016;
            viewport_frame(&ctx, app, events, time)
        };
        for _ in 0..4 {
            frame(Vec::new(), &mut app);
        }
        let rect = app.viewport_rect.expect("rect del Viewport");
        let view = app.gizmo_view(rect);
        let origin =
            crate::inspector::global_position_of(&app.world, light).expect("origen de la luz");
        // Anillo Y (yaw): se agarra el punto del anillo Y más alejado
        // en pantalla de los otros dos anillos, para que el hover no
        // sea ambiguo con la orientación actual de la luz (el punto
        // inferior, que servía con la orientación anterior, ahora cae
        // sobre el anillo X). El Y gira en horizontal: la componente
        // hacia abajo se conserva y la sombra se desplaza sobre el
        // plano, que es lo que este test exige.
        let rings = view.ring_segments(origin);
        let y_ring = rings.iter().find(|ring| ring.axis == 1).expect("anillo Y");
        let others: Vec<gn_math::Vec2> = rings
            .iter()
            .filter(|ring| ring.axis != 1)
            .flat_map(|ring| ring.points.iter().copied())
            .collect();
        let (grab_index, _) = y_ring
            .points
            .iter()
            .enumerate()
            .map(|(index, point)| {
                let nearest = others
                    .iter()
                    .map(|other| (*point - *other).length())
                    .fold(f32::INFINITY, f32::min);
                (index, nearest)
            })
            .max_by(|(_, a), (_, b)| a.partial_cmp(b).expect("distancias finitas"))
            .expect("punto despejado del anillo Y");
        let to_pos = |point: gn_math::Vec2| egui::pos2(point.x, point.y);
        let grab = to_pos(y_ring.points[grab_index]);
        let modifiers = egui::Modifiers::default();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };

        frame(vec![egui::Event::PointerMoved(grab)], &mut app);
        assert_eq!(
            app.gizmo_hover,
            Some(crate::gizmo::GizmoHover::Axis(1)),
            "el hover marca el anillo Y de la luz"
        );
        frame(vec![press(grab, true)], &mut app);
        assert!(
            matches!(app.gizmo_drag, Some(crate::gizmo::GizmoDrag::Rotate(_))),
            "la pulsación agarra el anillo de la luz: {:?}",
            app.gizmo_drag
        );
        let mut last = grab;
        for step in 1..=6 {
            let index = (grab_index + step * 2) % y_ring.points.len();
            last = to_pos(y_ring.points[index]);
            frame(vec![egui::Event::PointerMoved(last)], &mut app);
        }
        frame(vec![press(last, false)], &mut app);
        assert!(app.gizmo_drag.is_none(), "al soltar el arrastre termina");

        let after = app.world.transform_of(light).expect("transform tras rotar");
        let dot = (before.rotation.dot(after.rotation).abs()).clamp(0.0, 1.0);
        let angle_degrees = 2.0 * dot.acos().to_degrees();
        assert!(
            angle_degrees > 20.0 && angle_degrees < 170.0,
            "arrastrar el anillo debe girar la luz: {angle_degrees} grados"
        );
        assert_eq!(
            after.translation, before.translation,
            "la posición no cambia"
        );
        assert_eq!(after.scale, before.scale, "la escala no cambia");
        assert_eq!(
            app.selection.selected(),
            Some(light),
            "la selección se conserva"
        );

        let direction_after = gn_math::Vec3::from(
            app.world
                .directional_light()
                .expect("luz del mundo")
                .direction,
        );
        let direction_dot = direction_before.dot(direction_after).clamp(-1.0, 1.0);
        // Yaw puro: la componente Y de la dirección no cambia, así que
        // el coseno no baja de 0.8 aunque el giro sea de 45 grados; el
        // ángulo del cuaternión de arriba ya exigió más de 20 grados.
        assert!(
            direction_dot < 0.97,
            "la dirección de la luz gira con el gizmo: {direction_before:?} -> {direction_after:?} (cos {direction_dot})"
        );

        app.renderer
            .as_mut()
            .expect("renderer creado")
            .set_shadows_enabled(true);
        let _ = render_with_world_light(&mut app, 800, 600);
        let image_after = render_with_world_light(&mut app, 800, 600);
        app.renderer
            .as_mut()
            .expect("renderer creado")
            .set_shadows_enabled(false);
        let _ = render_with_world_light(&mut app, 800, 600);
        let off_after = render_with_world_light(&mut app, 800, 600);
        let shadow_after = shadow_bbox(&image_after, &off_after);
        assert!(
            shadow_after.0 >= 500,
            "la sombra sigue ahí tras girar la luz: {shadow_after:?}"
        );
        let moved = (shadow_before.1.abs_diff(shadow_after.1) >= 5)
            || (shadow_before.2.abs_diff(shadow_after.2) >= 5)
            || (shadow_before.3.abs_diff(shadow_after.3) >= 5)
            || (shadow_before.4.abs_diff(shadow_after.4) >= 5);
        assert!(
            moved,
            "la sombra se desplaza al rotar la luz: antes {shadow_before:?}, después {shadow_after:?}"
        );

        // Click derecho + arrastre: solo cámara, la luz no gira.
        let center = rect.center();
        frame(
            vec![
                egui::Event::PointerMoved(center),
                egui::Event::PointerButton {
                    pos: center,
                    button: egui::PointerButton::Secondary,
                    pressed: true,
                    modifiers,
                },
            ],
            &mut app,
        );
        frame(
            vec![egui::Event::PointerMoved(center + egui::vec2(30.0, 0.0))],
            &mut app,
        );
        frame(
            vec![egui::Event::PointerButton {
                pos: center + egui::vec2(30.0, 0.0),
                button: egui::PointerButton::Secondary,
                pressed: false,
                modifiers,
            }],
            &mut app,
        );
        assert_eq!(
            app.world.transform_of(light),
            Some(after),
            "el click derecho no gira la luz"
        );
        gn_log::assert_clean(
            "test dragging_the_rotate_ring_on_the_light_rotates_it_and_moves_the_shadow",
        );
    }

    /// 5e cierre (ruta real de UI, casos límite): con la luz detrás
    /// de la cámara no hay marcador que pintar ni que clickar (la
    /// lista de marcadores sale vacía y un click en el Viewport no la
    /// selecciona); al volver delante, el marcador reaparece. Sin
    /// NaN ni pánico en ningún paso.
    #[test]
    fn light_behind_the_camera_has_no_marker_and_cannot_be_clicked() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let light = find_demo(&app, "Luz direccional");
        assert_eq!(app.selection.selected(), None);

        let ctx = egui::Context::default();
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>, app: &mut EditorApp| {
            time += 0.016;
            viewport_frame(&ctx, app, events, time)
        };
        for _ in 0..4 {
            frame(Vec::new(), &mut app);
        }
        let rect = app.viewport_rect.expect("rect del Viewport");
        let view = app.gizmo_view(rect);
        assert_eq!(
            app.light_markers(&view).len(),
            1,
            "con la luz delante hay exactamente su marcador"
        );

        // Luz detrás de la cámara (la cámara demo mira hacia -Z desde
        // z=6; z=20 queda a su espalda).
        assert!(
            app.apply_global_position_edit(light, gn_math::Vec3::new(0.0, 2.0, 20.0))
                .unwrap()
        );
        let output = frame(Vec::new(), &mut app);
        let view = app.gizmo_view(rect);
        assert!(
            app.light_markers(&view).is_empty(),
            "detrás de la cámara la lista de marcadores sale vacía (nada que pintar)"
        );

        // Click en una esquina de cielo: no selecciona la luz (el
        // picking de mallas tampoco recoge nada ahí).
        let corner = egui::pos2(rect.min.x + 8.0, rect.min.y + 8.0);
        let modifiers = egui::Modifiers::default();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };
        frame(vec![egui::Event::PointerMoved(corner)], &mut app);
        frame(vec![press(corner, true)], &mut app);
        frame(vec![press(corner, false)], &mut app);
        assert_eq!(
            app.selection.selected(),
            None,
            "sin marcador visible, el click no selecciona la luz escondida"
        );
        let _ = output;

        // Al volver delante de la cámara el marcador reaparece.
        assert!(
            app.apply_global_position_edit(light, gn_math::Vec3::new(2.2, 1.6, 0.0))
                .unwrap()
        );
        frame(Vec::new(), &mut app);
        let view = app.gizmo_view(rect);
        let markers = app.light_markers(&view);
        assert_eq!(markers.len(), 1, "la luz vuelve a tener marcador");
        assert_eq!(markers[0].0, light);
        assert!(
            markers[0].1.center.x.is_finite() && markers[0].1.center.y.is_finite(),
            "centro finito al volver: {:?}",
            markers[0].1
        );
        gn_log::assert_clean("test light_behind_the_camera_has_no_marker_and_cannot_be_clicked");
    }

    /// 5f etapa 2 (ruta real de UI): los paneles reales que asigna
    /// egui a 1200x720, 1280x800 y 1920x1080 coinciden con los rectángulos de
    /// la función pura de distribución (tolerancia de 1 pt por el
    /// redondeo de egui al asignar paneles exactos).
    #[test]
    fn panels_fill_the_window_at_fixed_proportions() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut time = 0.0;
        for (w, h) in [(1200.0, 720.0), (1280.0, 800.0), (1920.0, 1080.0)] {
            let mut output = None;
            for _ in 0..2 {
                time += 0.016;
                let input = egui::RawInput {
                    events: Vec::new(),
                    time: Some(time),
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(w, h),
                    )),
                    ..Default::default()
                };
                let mut frame = ctx.run_ui(input, |ui| app.editor_panels(ui));
                frame.textures_delta.clear();
                output = Some(frame);
            }
            let output = output.expect("alguna pasada de paneles");
            // Los cuatro paneles de contenido (sin menú ni barra de
            // estado, que van sin cápsula) llevan su marco redondeado en
            // el color del tema.
            let bordered = output
                .shapes
                .iter()
                .filter(|clipped| {
                    matches!(
                        &clipped.shape,
                        egui::epaint::Shape::Rect(rect)
                            if rect.stroke.color == crate::theme::PANEL_BORDER
                    )
                })
                .count();
            assert!(
                bordered >= 4,
                "{w}x{h}: los 4 paneles deben llevar su marco: {bordered} bordes"
            );
            let expected = crate::layout::panel_layout(egui::vec2(w, h));
            let actual = app
                .shown_panels
                .expect("la pasada de paneles guarda sus rects");
            eprintln!(
                "paneles {w}x{h}: menu={:?} jerarquia={:?} componentes={:?} explorador={:?} viewport={:?}",
                actual.menu, actual.hierarchy, actual.components, actual.explorer, actual.viewport
            );
            // Tolerancia de 1 pt (redondeo de egui al asignar paneles
            // exactos). El desplazamiento de 2 pt que se midió en el
            // primer intento de este ajuste venía del ScrollArea
            // dentro del Explorador a 120 pt de alto (medido:
            // Explorador real 602..722 frente a 600..720 a 1200x720,
            // y 600..720 exacto sin él); retirado por innecesario hoy
            // que el contenido cabe en el panel.
            let close = |name: &str, a: egui::Rect, e: egui::Rect| {
                for (label, av, ev) in [
                    ("left", a.left(), e.left()),
                    ("top", a.top(), e.top()),
                    ("right", a.right(), e.right()),
                    ("bottom", a.bottom(), e.bottom()),
                ] {
                    assert!(
                        (av - ev).abs() <= 1.0,
                        "{w}x{h} panel {name} borde {label}: real {av} vs esperado {ev} (real {a:?}, esperado {e:?})"
                    );
                }
            };
            close("menu", actual.menu, expected.menu);
            close("jerarquia", actual.hierarchy, expected.hierarchy);
            close("componentes", actual.components, expected.components);
            close("explorador", actual.explorer, expected.explorer);
            close("viewport", actual.viewport, expected.viewport);
        }
        gn_log::assert_clean("test panels_fill_the_window_at_fixed_proportions");
    }

    /// 5f etapa 2 (ruta real de UI): en la ventana mínima (1200x720,
    /// panel Componentes de 300 pt), las nueve filas de campos del
    /// Inspector (Posición, Rotación y Escala del Cubo) tienen el
    /// mismo alto y el mismo ancho, las columnas quedan alineadas
    /// entre filas y ningún campo sale del área útil del panel.
    #[test]
    fn inspector_fields_align_in_equal_columns_at_minimum_width() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let cube = find_cube(&app);
        app.selection.select(Some(cube));
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut time = 0.0;
        for _ in 0..4 {
            time += 0.016;
            let input = egui::RawInput {
                events: Vec::new(),
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200.0, 720.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| app.editor_panels(ui));
            output.textures_delta.clear();
        }
        let rects = &app.inspector_field_rects;
        assert_eq!(
            rects.len(),
            9,
            "el Cubo muestra sus 9 campos (3 filas x 3 ejes): {rects:?}"
        );
        let width0 = rects[0].width();
        let height0 = rects[0].height();
        for (index, rect) in rects.iter().enumerate() {
            assert!(
                (rect.width() - width0).abs() <= 1.0,
                "campo {index} ancho {} distinto del primero ({width0})",
                rect.width()
            );
            assert!(
                (rect.height() - height0).abs() <= 1.0,
                "campo {index} alto {} distinto del primero ({height0})",
                rect.height()
            );
        }
        for column in 0..3 {
            let left0 = rects[column].left();
            for row in 0..3 {
                let rect = &rects[row * 3 + column];
                assert!(
                    (rect.left() - left0).abs() <= 1.0,
                    "columna {column} fila {row}: izquierda {} vs {left0}",
                    rect.left()
                );
            }
        }
        let components = app.shown_panels.expect("paneles mostrados").components;
        for rect in rects {
            assert!(
                rect.max.x <= components.right() - 9.0,
                "el campo {rect:?} debe caber en el panel (derecha {})",
                components.right()
            );
            assert!(
                rect.min.x >= components.left() + 9.0,
                "el campo {rect:?} debe caber en el panel (izquierda {})",
                components.left()
            );
        }
        // Lo mismo con la luz seleccionada (solo Posición y Rotación:
        // 6 campos dentro del panel de 150 pt). La disposición es
        // compartida y depende solo del ancho (no de los valores): las
        // filas de un grupo usan el mismo modo y el mismo ancho de campo.
        let light = find_demo(&app, "Luz direccional");
        app.selection.select(Some(light));
        for _ in 0..3 {
            time += 0.016;
            let input = egui::RawInput {
                events: Vec::new(),
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200.0, 720.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| app.editor_panels(ui));
            output.textures_delta.clear();
        }
        let light_rects = &app.inspector_field_rects;
        assert_eq!(
            light_rects.len(),
            6,
            "la luz muestra 6 campos (2 filas x 3 ejes): {light_rects:?}"
        );
        let light_height0 = light_rects[0].height();
        for row in 0..2 {
            let row_width = light_rects[row * 3].width();
            for (column, rect) in light_rects[row * 3..row * 3 + 3].iter().enumerate() {
                assert!(
                    (rect.width() - row_width).abs() <= 1.0,
                    "luz fila {row} campo {column} ancho {} distinto del primero de su fila ({row_width}): {light_rects:?}",
                    rect.width()
                );
            }
        }
        for (index, rect) in light_rects.iter().enumerate() {
            assert!(
                (rect.height() - light_height0).abs() <= 1.0,
                "luz campo {index} alto {} distinto del primero ({light_height0})",
                rect.height()
            );
            assert!(
                rect.max.x <= components.right() - 9.0 && rect.min.x >= components.left() + 9.0,
                "luz campo {index} {rect:?} debe caber en el panel"
            );
        }
        // Y a 1600 de ancho (panel de 300 pt) las filas vuelven a la
        // disposición en línea: mismo top por fila, anchos iguales y
        // dentro del panel.
        app.selection.select(Some(cube));
        for _ in 0..3 {
            time += 0.016;
            let input = egui::RawInput {
                events: Vec::new(),
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1600.0, 900.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| app.editor_panels(ui));
            output.textures_delta.clear();
        }
        let wide_rects = &app.inspector_field_rects;
        assert_eq!(wide_rects.len(), 9, "a 300 pt hay 9 campos: {wide_rects:?}");
        let wide_components = app.shown_panels.expect("paneles mostrados").components;
        let expected_wide = 300.0 - crate::layout::PANEL_GAP;
        assert!(
            (wide_components.width() - expected_wide).abs() <= 1.0,
            "a 1600 el panel Componentes mide {expected_wide} pt (300 menos el hueco): {}",
            wide_components.width()
        );
        for row in 0..3 {
            let top0 = wide_rects[row * 3].top();
            for column in 0..3 {
                let rect = &wide_rects[row * 3 + column];
                assert!(
                    (rect.top() - top0).abs() <= 1.0,
                    "a 300 pt la fila {row} va en línea: campo {column} top {} vs {top0}",
                    rect.top()
                );
                assert!(
                    rect.max.x <= wide_components.right() - 9.0,
                    "a 300 pt el campo {rect:?} debe caber en el panel"
                );
            }
        }
        gn_log::assert_clean("test inspector_fields_align_in_equal_columns_at_minimum_width");
    }

    /// 5f ajuste (ruta real de UI): una fila de la Jerarquía con un
    /// nombre muy largo en un panel de 150 pt se recorta con elipsis
    /// dentro del panel (ningún texto pintado sale por la derecha).
    #[test]
    fn hierarchy_row_with_long_name_is_truncated_inside_the_panel() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let parent = app.world.spawn();
        app.world
            .insert(parent, gn_scene::Name("Padre".into()))
            .unwrap();
        let child = app.world.spawn();
        app.world
            .insert(child, gn_scene::Name("Hija".into()))
            .unwrap();
        let long = app.world.spawn();
        app.world
            .insert(
                long,
                gn_scene::Name("EntidadConUnNombreExtremadamenteLargoParaDesbordarElPanel".into()),
            )
            .unwrap();
        app.world.set_parent(child, parent).unwrap();
        app.world.set_parent(long, child).unwrap();
        app.world.propagate();

        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut time = 0.0;
        let mut output = None;
        for _ in 0..4 {
            time += 0.016;
            let input = egui::RawInput {
                events: Vec::new(),
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(150.0, 400.0),
                )),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                app.hierarchy_panel(ui);
            });
            out.textures_delta.clear();
            output = Some(out);
        }
        let output = output.expect("frames ejecutados");
        let row = layout_row(&app, long);
        assert!(
            row.rect.max.x <= 150.0,
            "la fila debe caber en el panel de 150 pt: {row:?}"
        );
        let truncated: Vec<String> = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Text(shape_text) => {
                    let inside = shape_text.pos.x + shape_text.galley.size().x <= 150.0;
                    inside.then(|| shape_text.galley.text().to_string())
                }
                _ => None,
            })
            .filter(|text| text.starts_with("Entid") && text.ends_with('…'))
            .collect();
        assert_eq!(
            truncated.len(),
            1,
            "el nombre largo debe pintarse una vez, recortado: {truncated:?}"
        );
        assert!(
            truncated[0].chars().count() > 1 && truncated[0].ends_with('…'),
            "recortado con elipsis dentro del panel: {:?}",
            truncated[0]
        );
        // Y a 225 pt (el lateral mínimo real ahora) también recorta
        // dentro: el nombre largo cabe truncado y nada sale del panel.
        let mut output225 = None;
        for _ in 0..3 {
            time += 0.016;
            let input = egui::RawInput {
                events: Vec::new(),
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(225.0, 400.0),
                )),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| app.hierarchy_panel(ui));
            out.textures_delta.clear();
            output225 = Some(out);
        }
        let output225 = output225.expect("frames a 225");
        let row225 = layout_row(&app, long);
        assert!(
            row225.rect.max.x <= 225.0,
            "a 225 la fila debe caber en el panel: {row225:?}"
        );
        let truncated225: Vec<String> = output225
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Text(shape_text) => {
                    let inside = shape_text.pos.x + shape_text.galley.size().x <= 225.0;
                    inside.then(|| shape_text.galley.text().to_string())
                }
                _ => None,
            })
            .filter(|text| text.starts_with("Entid") && text.ends_with('…'))
            .collect();
        assert_eq!(
            truncated225.len(),
            1,
            "a 225 el nombre largo se pinta una vez, recortado dentro: {truncated225:?}"
        );
        assert!(
            truncated225[0].ends_with('…'),
            "a 225 lleva elipsis: {:?}",
            truncated225[0]
        );
        gn_log::assert_clean("test hierarchy_row_with_long_name_is_truncated_inside_the_panel");
    }

    /// 5f etapa 2 (ruta real de UI): el botón «Archivo» de la barra de
    /// menú existe en la ventana mínima y clickarlo no cambia nada
    /// (todavía sin funciones).
    #[test]
    fn file_menu_button_exists_and_does_nothing() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let cube = find_cube(&app);
        let cube_before = app.world.transform_of(cube).expect("transform del cubo");
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>, app: &mut EditorApp| {
            time += 0.016;
            let input = egui::RawInput {
                events,
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200.0, 720.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| app.editor_panels(ui));
            output.textures_delta.clear();
            output
        };
        let mut output = frame(Vec::new(), &mut app);
        for _ in 0..3 {
            output = frame(Vec::new(), &mut app);
        }
        let center = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Text(text) if text.galley.text() == "Archivo" => {
                    Some(text.pos + text.galley.size() / 2.0)
                }
                _ => None,
            })
            .next()
            .expect("el botón Archivo debe pintarse en la barra de menú");
        let menu_rect = app.shown_panels.expect("paneles mostrados").menu;
        assert!(
            (center.y - menu_rect.center().y).abs() <= 3.0,
            "Archivo debe quedar centrado en la barra: centro {} vs barra {:?}",
            center.y,
            menu_rect.center()
        );
        let modifiers = egui::Modifiers::default();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };
        frame(vec![egui::Event::PointerMoved(center)], &mut app);
        frame(vec![press(center, true)], &mut app);
        frame(vec![press(center, false)], &mut app);
        assert_eq!(app.selection.selected(), None, "Archivo no selecciona nada");
        assert_eq!(
            app.tool,
            crate::gizmo::GizmoTool::Move,
            "Archivo no cambia la herramienta"
        );
        assert_eq!(
            app.world.transform_of(cube),
            Some(cube_before),
            "Archivo no toca el mundo"
        );
        gn_log::assert_clean("test file_menu_button_exists_and_does_nothing");
    }

    // ── 5g (D104): deshacer/rehacer por la ruta real de UI ──────────

    /// Un frame de los paneles completos a 1200x720 (la ruta de
    /// `editor_panels`, con Inspector aplicando y Viewport a la vez).
    fn panels_frame(
        ctx: &egui::Context,
        app: &mut EditorApp,
        events: Vec<egui::Event>,
        time: &mut f64,
    ) -> egui::FullOutput {
        *time += 0.016;
        let input = egui::RawInput {
            events,
            time: Some(*time),
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 720.0),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| app.editor_panels(ui));
        output.textures_delta.clear();
        output
    }

    /// Eventos de atajo de historial (Ctrl+Z/Y, con Shift opcional):
    /// pulsación y suelta en el mismo frame. La suelta importa: sin
    /// ella egui marca la siguiente pulsación de la misma tecla como
    /// repetición (y el editor no deshace dos veces con un atajo
    /// mantenido, por diseño), así que cada atajo de estos tests debe
    /// llegar como un gesto completo, como con un teclado real.
    fn history_key_events(key: egui::Key, shift: bool) -> Vec<egui::Event> {
        let modifiers = egui::Modifiers {
            ctrl: true,
            shift,
            ..Default::default()
        };
        vec![
            egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            },
            egui::Event::Key {
                key,
                physical_key: None,
                pressed: false,
                repeat: false,
                modifiers,
            },
        ]
    }

    /// 5g (ruta real de UI): un arrastre de Mover es UNA operación:
    /// Ctrl+Z lo deshace exacto, Ctrl+Y lo rehace exacto, un segundo
    /// Ctrl+Z sin nada más no toca nada, y una acción nueva tras
    /// deshacer descarta el rehacer. A mitad del arrastre, Ctrl+Z no
    /// deshace nada ni rompe el arrastre. Tras deshacer el Viewport
    /// renderiza en ese frame y en reposo no vuelve a renderizar.
    #[test]
    fn undoing_a_move_gizmo_drag_restores_the_exact_transform() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let cube = find_cube(&app);
        app.selection.select(Some(cube));
        let before = app.world.transform_of(cube).expect("transform antes");

        let ctx = egui::Context::default();
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>, app: &mut EditorApp| {
            time += 0.016;
            viewport_frame(&ctx, app, events, time)
        };
        for _ in 0..4 {
            frame(Vec::new(), &mut app);
        }
        let rect = app.viewport_rect.expect("rect del Viewport tras el layout");
        let view = app.gizmo_view(rect);
        let origin =
            crate::inspector::global_position_of(&app.world, cube).expect("origen del gizmo");
        let segments = view.segments(origin);
        let x_segment = segments
            .iter()
            .find(|segment| segment.axis == 0)
            .expect("segmento X");
        let grab = egui::pos2(
            x_segment.from.x + (x_segment.to.x - x_segment.from.x) * 0.55,
            x_segment.from.y + (x_segment.to.y - x_segment.from.y) * 0.55,
        );
        let modifiers = egui::Modifiers::default();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };

        frame(vec![egui::Event::PointerMoved(grab)], &mut app);
        frame(vec![press(grab, true)], &mut app);
        assert!(app.gizmo_drag.is_some(), "la pulsación agarra el gizmo");
        for step in 1..=4 {
            frame(
                vec![egui::Event::PointerMoved(
                    grab + egui::vec2(10.0 * step as f32, 0.0),
                )],
                &mut app,
            );
        }
        // Ctrl+Z a mitad del arrastre: no deshace, no registra y el
        // arrastre sigue vivo (el Ctrl solo activa el ajuste a rejilla
        // de este frame, como siempre).
        frame(history_key_events(egui::Key::Z, false), &mut app);
        assert!(app.gizmo_drag.is_some(), "el arrastre sigue en curso");
        assert_eq!(app.history.undo_len(), 0, "aún no se ha registrado nada");
        let mid = app.world.transform_of(cube).expect("transform a mitad");
        assert!(
            mid.translation.x > before.translation.x + 0.3,
            "mitad del arrastre: sigue movido, no deshecho: {mid:?}"
        );
        frame(vec![press(grab + egui::vec2(40.0, 0.0), false)], &mut app);
        assert!(app.gizmo_drag.is_none(), "al soltar el arrastre termina");

        let after = app
            .world
            .transform_of(cube)
            .expect("transform tras arrastrar");
        assert!(after.translation.x > before.translation.x + 0.3);
        assert_eq!(app.history.undo_len(), 1, "todo el arrastre es un comando");

        // Ctrl+Z: vuelve exacto y renderiza en ese mismo frame; en
        // reposo no vuelve a renderizar.
        let renders_before_undo = app.viewport_renders;
        frame(history_key_events(egui::Key::Z, false), &mut app);
        assert_eq!(
            app.world.transform_of(cube),
            Some(before),
            "deshacer restaura el transform exacto"
        );
        assert_eq!(
            app.selection.selected(),
            Some(cube),
            "la selección no se deshace"
        );
        assert!(
            app.viewport_renders > renders_before_undo,
            "el Viewport se actualiza al momento"
        );
        let renders_after_undo = app.viewport_renders;
        frame(Vec::new(), &mut app);
        frame(Vec::new(), &mut app);
        assert_eq!(
            app.viewport_renders, renders_after_undo,
            "sin repintado continuo en reposo"
        );

        // Otro Ctrl+Z sin nada más: no hace nada ni da error.
        frame(history_key_events(egui::Key::Z, false), &mut app);
        assert_eq!(app.world.transform_of(cube), Some(before));

        // Ctrl+Y rehace exacto; Ctrl+Z + Ctrl+Shift+Z también.
        frame(history_key_events(egui::Key::Y, false), &mut app);
        assert_eq!(
            app.world.transform_of(cube),
            Some(after),
            "Ctrl+Y rehace exacto"
        );
        frame(history_key_events(egui::Key::Z, false), &mut app);
        frame(history_key_events(egui::Key::Z, true), &mut app);
        assert_eq!(
            app.world.transform_of(cube),
            Some(after),
            "Ctrl+Shift+Z también rehace"
        );

        // Acción nueva después de deshacer: lo que había para rehacer
        // se descarta y Ctrl+Y ya no hace nada.
        frame(history_key_events(egui::Key::Z, false), &mut app);
        assert_eq!(app.world.transform_of(cube), Some(before));
        frame(vec![egui::Event::PointerMoved(grab)], &mut app);
        frame(vec![press(grab, true)], &mut app);
        for step in 1..=2 {
            frame(
                vec![egui::Event::PointerMoved(
                    grab + egui::vec2(10.0 * step as f32, 0.0),
                )],
                &mut app,
            );
        }
        frame(vec![press(grab + egui::vec2(20.0, 0.0), false)], &mut app);
        let after_new = app
            .world
            .transform_of(cube)
            .expect("transform del segundo arrastre");
        assert!(
            !app.history.can_redo(),
            "la acción nueva descarta el rehacer"
        );
        frame(history_key_events(egui::Key::Y, false), &mut app);
        assert_eq!(
            app.world.transform_of(cube),
            Some(after_new),
            "sin rehacer pendiente, Ctrl+Y no toca nada"
        );
        gn_log::assert_clean("test undoing_a_move_gizmo_drag_restores_the_exact_transform");
    }

    /// 5g (ruta real de UI): un arrastre de Rotar se deshace y se
    /// rehace con el cuaternión **exacto** en cada ciclo (sin pasar
    /// por grados), y tras 20 ciclos la rotación sigue siendo la
    /// original bit a bit.
    #[test]
    fn undoing_a_rotate_gizmo_drag_restores_the_exact_quaternion_over_many_cycles() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let cube = find_cube(&app);
        app.selection.select(Some(cube));
        app.tool = crate::gizmo::GizmoTool::Rotate;
        let before = app.world.transform_of(cube).expect("transform antes");

        let ctx = egui::Context::default();
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>, app: &mut EditorApp| {
            time += 0.016;
            viewport_frame(&ctx, app, events, time)
        };
        for _ in 0..4 {
            frame(Vec::new(), &mut app);
        }
        let rect = app.viewport_rect.expect("rect del Viewport tras el layout");
        let view = app.gizmo_view(rect);
        let origin =
            crate::inspector::global_position_of(&app.world, cube).expect("origen del gizmo");
        let rings = view.ring_segments(origin);
        let x_ring = rings.iter().find(|ring| ring.axis == 0).expect("anillo X");
        let (grab_index, _) = x_ring
            .points
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| a.y.partial_cmp(&b.y).expect("y finita"))
            .expect("punto inferior del anillo X");
        let to_pos = |point: gn_math::Vec2| egui::pos2(point.x, point.y);
        let grab = to_pos(x_ring.points[grab_index]);
        let modifiers = egui::Modifiers::default();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };

        frame(vec![egui::Event::PointerMoved(grab)], &mut app);
        frame(vec![press(grab, true)], &mut app);
        assert!(
            matches!(app.gizmo_drag, Some(crate::gizmo::GizmoDrag::Rotate(_))),
            "la pulsación agarra el anillo"
        );
        let mut last = grab;
        for step in 1..=6 {
            let index = (grab_index + step * 2) % x_ring.points.len();
            last = to_pos(x_ring.points[index]);
            frame(vec![egui::Event::PointerMoved(last)], &mut app);
        }
        frame(vec![press(last, false)], &mut app);
        let after = app.world.transform_of(cube).expect("transform tras rotar");
        assert_ne!(after.rotation, before.rotation, "el arrastre gira el cubo");
        assert_eq!(app.history.undo_len(), 1, "todo el arrastre es un comando");

        for cycle in 0..20 {
            frame(history_key_events(egui::Key::Z, false), &mut app);
            assert_eq!(
                app.world.transform_of(cube),
                Some(before),
                "ciclo {cycle}: deshacer devuelve el transform exacto"
            );
            frame(history_key_events(egui::Key::Y, false), &mut app);
            assert_eq!(
                app.world.transform_of(cube),
                Some(after),
                "ciclo {cycle}: rehacer devuelve el transform exacto"
            );
        }
        gn_log::assert_clean(
            "test undoing_a_rotate_gizmo_drag_restores_the_exact_quaternion_over_many_cycles",
        );
    }

    /// 5g (ruta real de UI): un arrastre de Escalar es un comando y
    /// se deshace/rehace con la escala exacta.
    #[test]
    fn undoing_a_scale_gizmo_drag_restores_the_exact_transform() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let cube = find_cube(&app);
        app.selection.select(Some(cube));
        app.tool = crate::gizmo::GizmoTool::Scale;
        let before = app.world.transform_of(cube).expect("transform antes");

        let ctx = egui::Context::default();
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>, app: &mut EditorApp| {
            time += 0.016;
            viewport_frame(&ctx, app, events, time)
        };
        for _ in 0..4 {
            frame(Vec::new(), &mut app);
        }
        let rect = app.viewport_rect.expect("rect del Viewport tras el layout");
        let view = app.gizmo_view(rect);
        let origin =
            crate::inspector::global_position_of(&app.world, cube).expect("origen del gizmo");
        let axes =
            crate::gizmo::local_axes_global(&app.world, cube).expect("ejes locales globales");
        let segments = view.segments_along(origin, axes);
        let x_segment = segments
            .iter()
            .find(|segment| segment.axis == 0)
            .expect("manija X");
        let tip = egui::pos2(
            x_segment.from.x + (x_segment.to.x - x_segment.from.x) * 0.85,
            x_segment.from.y + (x_segment.to.y - x_segment.from.y) * 0.85,
        );
        let modifiers = egui::Modifiers::default();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };

        frame(vec![egui::Event::PointerMoved(tip)], &mut app);
        frame(vec![press(tip, true)], &mut app);
        assert!(app.gizmo_drag.is_some(), "la pulsación agarra la manija");
        for step in 1..=4 {
            frame(
                vec![egui::Event::PointerMoved(
                    tip + egui::vec2(10.0 * step as f32, 0.0),
                )],
                &mut app,
            );
        }
        frame(vec![press(tip + egui::vec2(40.0, 0.0), false)], &mut app);
        let after = app
            .world
            .transform_of(cube)
            .expect("transform tras escalar");
        assert!(
            after.scale.x > 1.25,
            "el arrastre agranda X: {:?}",
            after.scale
        );
        assert_eq!(app.history.undo_len(), 1, "todo el arrastre es un comando");

        frame(history_key_events(egui::Key::Z, false), &mut app);
        assert_eq!(
            app.world.transform_of(cube),
            Some(before),
            "deshacer exacto"
        );
        frame(history_key_events(egui::Key::Y, false), &mut app);
        assert_eq!(app.world.transform_of(cube), Some(after), "rehacer exacto");
        gn_log::assert_clean("test undoing_a_scale_gizmo_drag_restores_the_exact_transform");
    }

    /// 5g (ruta real de UI): rotar la luz con el gizmo es un comando;
    /// deshacer devuelve su cuaternión exacto y con él la dirección
    /// (iluminación y sombra) original; rehacer, la girada.
    #[test]
    fn undoing_a_light_rotation_restores_the_exact_direction() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let light = find_demo(&app, "Luz direccional");
        app.selection.select(Some(light));
        app.tool = crate::gizmo::GizmoTool::Rotate;
        let before = app.world.transform_of(light).expect("transform antes");
        let direction_before = gn_math::Vec3::from(
            app.world
                .directional_light()
                .expect("luz del mundo")
                .direction,
        );

        let ctx = egui::Context::default();
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>, app: &mut EditorApp| {
            time += 0.016;
            viewport_frame(&ctx, app, events, time)
        };
        for _ in 0..4 {
            frame(Vec::new(), &mut app);
        }
        let rect = app.viewport_rect.expect("rect del Viewport tras el layout");
        let view = app.gizmo_view(rect);
        let origin =
            crate::inspector::global_position_of(&app.world, light).expect("origen de la luz");
        let rings = view.ring_segments(origin);
        let y_ring = rings.iter().find(|ring| ring.axis == 1).expect("anillo Y");
        let (grab_index, _) = y_ring
            .points
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| a.y.partial_cmp(&b.y).expect("y finita"))
            .expect("punto inferior del anillo Y");
        let to_pos = |point: gn_math::Vec2| egui::pos2(point.x, point.y);
        let grab = to_pos(y_ring.points[grab_index]);
        let modifiers = egui::Modifiers::default();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };

        frame(vec![egui::Event::PointerMoved(grab)], &mut app);
        frame(vec![press(grab, true)], &mut app);
        assert!(
            matches!(app.gizmo_drag, Some(crate::gizmo::GizmoDrag::Rotate(_))),
            "la pulsación agarra el anillo de la luz"
        );
        let mut last = grab;
        for step in 1..=6 {
            let index = (grab_index + step * 2) % y_ring.points.len();
            last = to_pos(y_ring.points[index]);
            frame(vec![egui::Event::PointerMoved(last)], &mut app);
        }
        frame(vec![press(last, false)], &mut app);
        let after = app.world.transform_of(light).expect("transform tras rotar");
        let direction_after = gn_math::Vec3::from(
            app.world
                .directional_light()
                .expect("luz del mundo")
                .direction,
        );
        assert!(
            direction_before.dot(direction_after) < 0.97,
            "la dirección gira con el arrastre: {direction_before:?} -> {direction_after:?}"
        );
        assert_eq!(app.history.undo_len(), 1, "todo el arrastre es un comando");

        frame(history_key_events(egui::Key::Z, false), &mut app);
        assert_eq!(
            app.world.transform_of(light),
            Some(before),
            "deshacer devuelve el cuaternión exacto de la luz"
        );
        assert_eq!(
            gn_math::Vec3::from(
                app.world
                    .directional_light()
                    .expect("luz del mundo")
                    .direction
            ),
            direction_before,
            "y con él su dirección original"
        );

        frame(history_key_events(egui::Key::Y, false), &mut app);
        assert_eq!(app.world.transform_of(light), Some(after), "rehacer exacto");
        assert_eq!(
            gn_math::Vec3::from(
                app.world
                    .directional_light()
                    .expect("luz del mundo")
                    .direction
            ),
            direction_after,
            "y la dirección girada vuelve exacta"
        );
        gn_log::assert_clean("test undoing_a_light_rotation_restores_the_exact_direction");
    }

    /// 5g (ruta real de UI): arrastrar sobre la hija restaura con
    /// Ctrl+Z su transform **local** exacto y, por tanto, su posición
    /// en el mundo con el padre intacto.
    #[test]
    fn undoing_a_gizmo_drag_on_a_child_restores_its_local_transform() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let cube = find_cube(&app);
        // Padre con posición y rotación propias.
        app.world
            .insert(
                cube,
                gn_scene::Transform {
                    translation: gn_math::Vec3::new(1.0, 0.0, 0.0),
                    rotation: gn_math::Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
                    scale: gn_math::Vec3::ONE,
                },
            )
            .unwrap();
        let cube_mesh = app
            .world
            .mesh_renderer_of(cube)
            .expect("el cubo tiene malla");
        let child = app.world.spawn();
        let child_before = gn_scene::Transform {
            translation: gn_math::Vec3::new(1.0, 0.5, 0.0),
            rotation: gn_math::Quat::from_euler(gn_math::EulerRot::YXZ, 0.4, 0.2, -0.3),
            scale: gn_math::Vec3::new(1.0, 2.0, 1.0),
        };
        app.world.insert(child, child_before).unwrap();
        app.world.insert(child, cube_mesh).unwrap();
        app.world.set_parent(child, cube).unwrap();
        app.world.propagate();
        let global_before =
            crate::inspector::global_position_of(&app.world, child).expect("global de la hija");
        app.selection.select(Some(child));

        let ctx = egui::Context::default();
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>, app: &mut EditorApp| {
            time += 0.016;
            viewport_frame(&ctx, app, events, time)
        };
        for _ in 0..4 {
            frame(Vec::new(), &mut app);
        }
        let rect = app.viewport_rect.expect("rect del Viewport tras el layout");
        let view = app.gizmo_view(rect);
        let segments = view.segments(global_before);
        let x_segment = segments
            .iter()
            .find(|segment| segment.axis == 0)
            .expect("segmento X");
        let grab = egui::pos2(
            x_segment.from.x + (x_segment.to.x - x_segment.from.x) * 0.55,
            x_segment.from.y + (x_segment.to.y - x_segment.from.y) * 0.55,
        );
        let modifiers = egui::Modifiers::default();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };

        frame(vec![egui::Event::PointerMoved(grab)], &mut app);
        frame(vec![press(grab, true)], &mut app);
        assert!(
            app.gizmo_drag.is_some(),
            "la pulsación agarra el gizmo de la hija"
        );
        for step in 1..=4 {
            frame(
                vec![egui::Event::PointerMoved(
                    grab + egui::vec2(10.0 * step as f32, 0.0),
                )],
                &mut app,
            );
        }
        frame(vec![press(grab + egui::vec2(40.0, 0.0), false)], &mut app);
        let child_after = app.world.transform_of(child).expect("local tras arrastrar");
        assert_ne!(child_after, child_before, "el arrastre mueve a la hija");
        assert_eq!(app.history.undo_len(), 1, "un comando");

        frame(history_key_events(egui::Key::Z, false), &mut app);
        assert_eq!(
            app.world.transform_of(child),
            Some(child_before),
            "deshacer devuelve la local exacta de la hija"
        );
        assert_eq!(
            crate::inspector::global_position_of(&app.world, child),
            Some(global_before),
            "y su posición en el mundo con el padre intacto"
        );
        frame(history_key_events(egui::Key::Y, false), &mut app);
        assert_eq!(
            app.world.transform_of(child),
            Some(child_after),
            "rehacer exacto"
        );
        gn_log::assert_clean("test undoing_a_gizmo_drag_on_a_child_restores_its_local_transform");
    }

    /// 5g (ruta real de UI, paneles completos): arrastrar un campo
    /// del Inspector durante varios frames es UN comando, y
    /// deshacer/rehacer restaura el transform exacto.
    #[test]
    fn dragging_an_inspector_field_is_one_undo_step() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let cube = find_cube(&app);
        app.selection.select(Some(cube));
        let before = app.world.transform_of(cube).expect("transform antes");

        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut time = 0.0;
        for _ in 0..4 {
            panels_frame(&ctx, &mut app, Vec::new(), &mut time);
        }
        assert_eq!(app.inspector_field_rects.len(), 9, "los 9 campos del Cubo");
        let center = app.inspector_field_rects[0].center();
        let modifiers = egui::Modifiers::default();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };

        panels_frame(
            &ctx,
            &mut app,
            vec![egui::Event::PointerMoved(center)],
            &mut time,
        );
        panels_frame(&ctx, &mut app, vec![press(center, true)], &mut time);
        for step in 1..=8 {
            panels_frame(
                &ctx,
                &mut app,
                vec![egui::Event::PointerMoved(
                    center + egui::vec2(10.0 * step as f32, 0.0),
                )],
                &mut time,
            );
        }
        panels_frame(
            &ctx,
            &mut app,
            vec![press(center + egui::vec2(80.0, 0.0), false)],
            &mut time,
        );
        panels_frame(&ctx, &mut app, Vec::new(), &mut time);
        panels_frame(&ctx, &mut app, Vec::new(), &mut time);

        let after = app
            .world
            .transform_of(cube)
            .expect("transform tras arrastrar el campo");
        assert!(
            after.translation.x > before.translation.x + 0.5,
            "arrastrar el campo X mueve en el mundo: {before:?} -> {after:?}"
        );
        assert_eq!(
            app.history.undo_len(),
            1,
            "el arrastre entero del campo es un solo comando, no uno por frame"
        );

        panels_frame(
            &ctx,
            &mut app,
            history_key_events(egui::Key::Z, false),
            &mut time,
        );
        assert_eq!(
            app.world.transform_of(cube),
            Some(before),
            "deshacer exacto"
        );
        panels_frame(
            &ctx,
            &mut app,
            history_key_events(egui::Key::Y, false),
            &mut time,
        );
        assert_eq!(app.world.transform_of(cube), Some(after), "rehacer exacto");
        assert_eq!(
            app.selection.selected(),
            Some(cube),
            "la selección no se deshace"
        );
        gn_log::assert_clean("test dragging_an_inspector_field_is_one_undo_step");
    }

    /// 5g (ruta real de UI, paneles completos): teclear un valor y
    /// confirmar con Enter es UN comando deshacible hasta el valor
    /// exacto anterior.
    #[test]
    fn typing_in_an_inspector_field_is_one_undo_step() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let cube = find_cube(&app);
        app.selection.select(Some(cube));
        let before = app.world.transform_of(cube).expect("transform antes");

        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut time = 0.0;
        for _ in 0..4 {
            panels_frame(&ctx, &mut app, Vec::new(), &mut time);
        }
        assert_eq!(app.inspector_field_rects.len(), 9, "los 9 campos del Cubo");
        // Primer campo de Escala (X): orden Posición, Rotación, Escala.
        let center = app.inspector_field_rects[6].center();
        let modifiers = egui::Modifiers::default();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };

        panels_frame(
            &ctx,
            &mut app,
            vec![egui::Event::PointerMoved(center)],
            &mut time,
        );
        panels_frame(&ctx, &mut app, vec![press(center, true)], &mut time);
        panels_frame(&ctx, &mut app, vec![press(center, false)], &mut time);
        panels_frame(&ctx, &mut app, Vec::new(), &mut time);
        for ch in ["2", ".", "5"] {
            panels_frame(
                &ctx,
                &mut app,
                vec![egui::Event::Text(ch.to_string())],
                &mut time,
            );
        }
        panels_frame(
            &ctx,
            &mut app,
            vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }],
            &mut time,
        );
        for _ in 0..3 {
            panels_frame(&ctx, &mut app, Vec::new(), &mut time);
        }

        let after = app
            .world
            .transform_of(cube)
            .expect("transform tras teclear");
        assert_eq!(
            after.scale,
            gn_math::Vec3::new(2.5, 1.0, 1.0),
            "teclear 2.5 llega"
        );
        assert_eq!(
            app.history.undo_len(),
            1,
            "el tecleo confirmado es un comando"
        );

        panels_frame(
            &ctx,
            &mut app,
            history_key_events(egui::Key::Z, false),
            &mut time,
        );
        assert_eq!(
            app.world.transform_of(cube),
            Some(before),
            "deshacer exacto"
        );
        panels_frame(
            &ctx,
            &mut app,
            history_key_events(egui::Key::Y, false),
            &mut time,
        );
        assert_eq!(app.world.transform_of(cube), Some(after), "rehacer exacto");
        gn_log::assert_clean("test typing_in_an_inspector_field_is_one_undo_step");
    }

    /// 5g (ruta real de UI, paneles completos): el botón Restablecer
    /// es un comando; deshacer devuelve el transform exacto previo.
    #[test]
    fn reset_in_the_inspector_is_undoable() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let cube = find_cube(&app);
        app.selection.select(Some(cube));
        // Preparación por la ruta directa (sin historial): posición y
        // escala alejadas de los valores de restablecimiento.
        assert!(app.apply_position_edit(cube, 2, 3.0).unwrap());
        assert!(app.apply_scale_edit(cube, 0, 2.0).unwrap());
        let pre_reset = app
            .world
            .transform_of(cube)
            .expect("transform antes de restablecer");
        assert_eq!(app.history.undo_len(), 0, "la preparación no registra");

        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut time = 0.0;
        for _ in 0..4 {
            panels_frame(&ctx, &mut app, Vec::new(), &mut time);
        }
        let center = app
            .reset_button_rect
            .expect("el icono de restablecer debe pintarse")
            .center();
        let modifiers = egui::Modifiers::default();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };
        panels_frame(
            &ctx,
            &mut app,
            vec![egui::Event::PointerMoved(center)],
            &mut time,
        );
        panels_frame(&ctx, &mut app, vec![press(center, true)], &mut time);
        panels_frame(&ctx, &mut app, vec![press(center, false)], &mut time);
        panels_frame(&ctx, &mut app, Vec::new(), &mut time);

        let reset = app
            .world
            .transform_of(cube)
            .expect("transform tras restablecer");
        assert_eq!(
            reset,
            gn_scene::Transform::default(),
            "restablecer deja el defecto"
        );
        assert_eq!(app.history.undo_len(), 1, "Restablecer es un comando");

        panels_frame(
            &ctx,
            &mut app,
            history_key_events(egui::Key::Z, false),
            &mut time,
        );
        assert_eq!(
            app.world.transform_of(cube),
            Some(pre_reset),
            "deshacer devuelve el transform exacto previo a restablecer"
        );
        panels_frame(
            &ctx,
            &mut app,
            history_key_events(egui::Key::Y, false),
            &mut time,
        );
        assert_eq!(
            app.world.transform_of(cube),
            Some(reset),
            "rehacer restablece otra vez"
        );
        gn_log::assert_clean("test reset_in_the_inspector_is_undoable");
    }

    /// 5g (ruta real de UI, paneles completos): con un campo del
    /// Inspector en edición de texto, Ctrl+Z es del campo (egui), no
    /// del historial del editor: no deshace, no consume el comando
    /// pendiente y el mundo no cambia. Al salir del campo, el mismo
    /// Ctrl+Z sí deshace.
    #[test]
    fn ctrl_z_while_editing_a_text_field_does_not_touch_the_history() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let cube = find_cube(&app);
        app.selection.select(Some(cube));
        let original = app.world.transform_of(cube).expect("transform inicial");

        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut time = 0.0;
        for _ in 0..4 {
            panels_frame(&ctx, &mut app, Vec::new(), &mut time);
        }
        let modifiers = egui::Modifiers::default();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };

        // Primero un cambio registrado (teclear 2.5 en Escala X).
        let scale_center = app.inspector_field_rects[6].center();
        panels_frame(
            &ctx,
            &mut app,
            vec![egui::Event::PointerMoved(scale_center)],
            &mut time,
        );
        panels_frame(&ctx, &mut app, vec![press(scale_center, true)], &mut time);
        panels_frame(&ctx, &mut app, vec![press(scale_center, false)], &mut time);
        panels_frame(&ctx, &mut app, Vec::new(), &mut time);
        for ch in ["2", ".", "5"] {
            panels_frame(
                &ctx,
                &mut app,
                vec![egui::Event::Text(ch.to_string())],
                &mut time,
            );
        }
        panels_frame(
            &ctx,
            &mut app,
            vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }],
            &mut time,
        );
        for _ in 0..3 {
            panels_frame(&ctx, &mut app, Vec::new(), &mut time);
        }
        let typed = app
            .world
            .transform_of(cube)
            .expect("transform tras teclear");
        assert_eq!(typed.scale, gn_math::Vec3::new(2.5, 1.0, 1.0));
        assert_eq!(app.history.undo_len(), 1, "hay un paso que deshacer");

        // Entrar en edición en otro campo (Posición X) y teclear sin
        // confirmar: el campo está en edición de texto.
        let position_center = app.inspector_field_rects[0].center();
        panels_frame(
            &ctx,
            &mut app,
            vec![egui::Event::PointerMoved(position_center)],
            &mut time,
        );
        panels_frame(
            &ctx,
            &mut app,
            vec![press(position_center, true)],
            &mut time,
        );
        panels_frame(
            &ctx,
            &mut app,
            vec![press(position_center, false)],
            &mut time,
        );
        panels_frame(&ctx, &mut app, Vec::new(), &mut time);
        panels_frame(
            &ctx,
            &mut app,
            vec![egui::Event::Text("9".to_string())],
            &mut time,
        );
        assert!(
            app.inspector_before.is_some(),
            "el campo está en edición (interacción en curso)"
        );

        // Ctrl+Z dentro del campo: del campo, no del historial.
        panels_frame(
            &ctx,
            &mut app,
            history_key_events(egui::Key::Z, false),
            &mut time,
        );
        assert_eq!(
            app.world.transform_of(cube),
            Some(typed),
            "el mundo no se deshace desde dentro del campo"
        );
        assert_eq!(
            app.history.undo_len(),
            1,
            "el comando sigue ahí, sin consumir"
        );
        assert!(!app.history.can_redo());

        // Salir del campo con Escape (cancela el texto sin confirmar;
        // un click fuera lo confirmaría) y ahora el mismo Ctrl+Z sí
        // deshace el editor.
        panels_frame(
            &ctx,
            &mut app,
            vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }],
            &mut time,
        );
        for _ in 0..2 {
            panels_frame(&ctx, &mut app, Vec::new(), &mut time);
        }
        assert!(
            app.inspector_before.is_none(),
            "la interacción terminó y no dejó comando fantasma"
        );
        assert_eq!(
            app.world.transform_of(cube),
            Some(typed),
            "el 9 sin confirmar no llegó"
        );
        assert_eq!(app.history.undo_len(), 1, "sigue habiendo un solo paso");

        panels_frame(
            &ctx,
            &mut app,
            history_key_events(egui::Key::Z, false),
            &mut time,
        );
        assert_eq!(
            app.world.transform_of(cube),
            Some(original),
            "fuera del campo, Ctrl+Z deshace el tecleo anterior"
        );
        gn_log::assert_clean("test ctrl_z_while_editing_a_text_field_does_not_touch_the_history");
    }

    // ── 4e etapa 2: varias luces en el editor ───────────────────────

    /// 4e etapa 2: `--second-light` se parsea junto al flag de humo y
    /// lo desconocido sigue siendo error.
    #[test]
    fn parse_editor_flags_accepts_second_light() {
        assert_eq!(
            parse_editor_flags(&["--second-light".into()]),
            Ok(EditorFlags {
                exit_after_frames: None,
                second_light: true,
                demo_hierarchy: false,
            })
        );
        assert_eq!(
            parse_editor_flags(&[
                "--exit-after-frames".into(),
                "5".into(),
                "--second-light".into()
            ]),
            Ok(EditorFlags {
                exit_after_frames: Some(5),
                second_light: true,
                demo_hierarchy: false,
            })
        );
        assert_eq!(
            parse_editor_flags(&[]),
            Ok(EditorFlags {
                exit_after_frames: None,
                second_light: false,
                demo_hierarchy: false,
            })
        );
        assert_eq!(
            parse_editor_flags(&["--demo-hierarchy".into()]),
            Ok(EditorFlags {
                exit_after_frames: None,
                second_light: false,
                demo_hierarchy: true,
            })
        );
        assert!(
            parse_editor_flags(&["--nope".into()])
                .err()
                .is_some_and(|err| err.contains("no reconocido"))
        );
    }

    /// 4e etapa 2: con el flag la escena demo trae dos luces (la
    /// contraluz también proyecta sombra); sin él, la de siempre.
    #[test]
    fn second_light_flag_adds_a_casting_contraluz() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let app = EditorApp::new_with_options(I18n::spanish(), None, true)
            .expect("editor con segunda luz");
        let lights = app.world.directional_lights();
        assert_eq!(lights.len(), 2, "dos luces con el flag: {lights:?}");
        assert!(
            lights.iter().all(|luz| luz.casts_shadow),
            "las dos proyectan"
        );
        let contraluz = app
            .world
            .entities()
            .into_iter()
            .find(|entity| {
                app.world.name_of(*entity).as_deref()
                    == Some(I18n::spanish().t(TextKey::DemoLightSecondary))
            })
            .expect("la contraluz tiene su entidad");
        assert_eq!(
            app.world
                .directional_light_of(contraluz)
                .expect("luz")
                .intensity,
            0.7
        );

        let app = EditorApp::new(I18n::spanish(), None).expect("editor por defecto");
        assert_eq!(
            app.world.directional_lights().len(),
            1,
            "sin flag la escena por defecto no cambia"
        );
        gn_log::assert_clean("test second_light_flag_adds_a_casting_contraluz");
    }

    /// 4e etapa 2 (ruta real de UI): teclear la intensidad y
    /// confirmar es un comando; deshacer/rehacer devuelve el valor
    /// exacto.
    #[test]
    fn typing_light_intensity_is_undoable() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let light = find_demo(&app, "Luz direccional");
        app.selection.select(Some(light));
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut time = 0.0;
        for _ in 0..4 {
            panels_frame(&ctx, &mut app, Vec::new(), &mut time);
        }
        assert_eq!(
            app.light_field_rects.len(),
            1,
            "solo la intensidad es campo numérico: {:?}",
            app.light_field_rects
        );
        let center = app.light_field_rects[0].center();
        let modifiers = egui::Modifiers::default();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };
        panels_frame(
            &ctx,
            &mut app,
            vec![egui::Event::PointerMoved(center)],
            &mut time,
        );
        panels_frame(&ctx, &mut app, vec![press(center, true)], &mut time);
        panels_frame(&ctx, &mut app, vec![press(center, false)], &mut time);
        panels_frame(&ctx, &mut app, Vec::new(), &mut time);
        for ch in ["0", ".", "5"] {
            panels_frame(
                &ctx,
                &mut app,
                vec![egui::Event::Text(ch.to_string())],
                &mut time,
            );
        }
        panels_frame(
            &ctx,
            &mut app,
            vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }],
            &mut time,
        );
        for _ in 0..3 {
            panels_frame(&ctx, &mut app, Vec::new(), &mut time);
        }
        let props = crate::inspector::light_properties_of(&app.world, light).expect("luz");
        assert_eq!(
            props.intensity, 0.5,
            "teclear 0.5 llega a la luz: {props:?}"
        );
        assert_eq!(
            app.history.undo_len(),
            1,
            "el tecleo confirmado es un comando"
        );

        panels_frame(
            &ctx,
            &mut app,
            history_key_events(egui::Key::Z, false),
            &mut time,
        );
        assert_eq!(
            crate::inspector::light_properties_of(&app.world, light)
                .expect("luz")
                .intensity,
            0.85,
            "deshacer devuelve la intensidad exacta"
        );
        panels_frame(
            &ctx,
            &mut app,
            history_key_events(egui::Key::Y, false),
            &mut time,
        );
        assert_eq!(
            crate::inspector::light_properties_of(&app.world, light)
                .expect("luz")
                .intensity,
            0.5,
            "rehacer devuelve 0.5 exacto"
        );
        gn_log::assert_clean("test typing_light_intensity_is_undoable");
    }

    /// 4e etapa 2 (ruta real de UI): una intensidad inválida tecleada
    /// se rechaza sin tocar la luz y sin registrar nada.
    #[test]
    fn invalid_light_intensity_is_rejected_without_recording() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let light = find_demo(&app, "Luz direccional");
        app.selection.select(Some(light));
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut time = 0.0;
        for _ in 0..4 {
            panels_frame(&ctx, &mut app, Vec::new(), &mut time);
        }
        let center = app.light_field_rects[0].center();
        let modifiers = egui::Modifiers::default();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };
        panels_frame(
            &ctx,
            &mut app,
            vec![egui::Event::PointerMoved(center)],
            &mut time,
        );
        panels_frame(&ctx, &mut app, vec![press(center, true)], &mut time);
        panels_frame(&ctx, &mut app, vec![press(center, false)], &mut time);
        panels_frame(&ctx, &mut app, Vec::new(), &mut time);
        for ch in ["-", "1"] {
            panels_frame(
                &ctx,
                &mut app,
                vec![egui::Event::Text(ch.to_string())],
                &mut time,
            );
        }
        panels_frame(
            &ctx,
            &mut app,
            vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }],
            &mut time,
        );
        for _ in 0..3 {
            panels_frame(&ctx, &mut app, Vec::new(), &mut time);
        }
        let props = crate::inspector::light_properties_of(&app.world, light).expect("luz");
        assert_eq!(props.intensity, 0.85, "el -1 no toca la luz: {props:?}");
        assert_eq!(app.history.undo_len(), 0, "y no registra comando");
        gn_log::assert_clean("test invalid_light_intensity_is_rejected_without_recording");
    }

    /// Revisión de interfaz (ruta real de UI): elegir color en el
    /// selector flotante (abrir el popup con el swatch, click en un
    /// preset y cerrarlo) es UN comando de historial; deshacer y
    /// rehacer restauran el color exacto.
    #[test]
    fn picking_light_color_in_the_popup_is_one_undo_step() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let light = find_demo(&app, "Luz direccional");
        app.selection.select(Some(light));
        let before = crate::inspector::light_properties_of(&app.world, light).expect("luz");
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut time = 0.0;
        for _ in 0..4 {
            panels_frame(&ctx, &mut app, Vec::new(), &mut time);
        }
        let modifiers = egui::Modifiers::default();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };
        let click = |app: &mut EditorApp, time: &mut f64, pos: egui::Pos2| {
            panels_frame(&ctx, app, vec![egui::Event::PointerMoved(pos)], time);
            panels_frame(&ctx, app, vec![press(pos, true)], time);
            panels_frame(&ctx, app, vec![press(pos, false)], time);
            panels_frame(&ctx, app, Vec::new(), time);
        };

        // Abrir el selector con el swatch.
        let swatch = app
            .color_picker
            .swatch_rect
            .expect("swatch del color")
            .center();
        click(&mut app, &mut time, swatch);
        assert!(app.color_picker.open, "el popup del color debe abrirse");

        // El cuadrado saturación/valor también edita: click a un cuarto
        // desde la izquierda y arriba del centro da un color distinto.
        let sv_rect = app.color_picker.sv_rect.expect("cuadrado SV");
        let sv_point =
            sv_rect.left_top() + egui::vec2(sv_rect.width() * 0.25, sv_rect.height() * 0.25);
        click(&mut app, &mut time, sv_point);
        let after_sv = crate::inspector::light_properties_of(&app.world, light).expect("luz");
        assert_ne!(
            after_sv.color, before.color,
            "el cuadrado SV debe cambiar el color: {before:?} -> {after_sv:?}"
        );

        // Un preset (el rojo, índice 4) tiñe la luz del mundo.
        let preset = app.color_picker.preset_rects[4].center();
        click(&mut app, &mut time, preset);
        let after = crate::inspector::light_properties_of(&app.world, light).expect("luz");
        assert!(
            after.color[0] > 0.5 && after.color[1] < 0.1 && after.color[2] < 0.1,
            "el preset rojo tiñe la luz: {before:?} -> {after:?}"
        );

        // Cerrar con la ✕ del popup: ahí se registra el comando único.
        let close = app
            .color_picker
            .close_rect
            .expect("la ✕ del selector se pinta")
            .center();
        click(&mut app, &mut time, close);
        assert!(!app.color_picker.open, "la ✕ cierra el selector");
        assert_eq!(
            app.selection.selected(),
            Some(light),
            "cerrar el popup no cambia la selección"
        );
        assert_eq!(app.history.undo_len(), 1, "la sesión entera es un comando");
        assert!(!app.color_picker.open, "la ✕ cierra el selector");
        assert_eq!(app.history.undo_len(), 1, "la sesión entera es un comando");

        panels_frame(
            &ctx,
            &mut app,
            history_key_events(egui::Key::Z, false),
            &mut time,
        );
        assert_eq!(
            crate::inspector::light_properties_of(&app.world, light),
            Some(before),
            "deshacer devuelve el color exacto"
        );
        panels_frame(
            &ctx,
            &mut app,
            history_key_events(egui::Key::Y, false),
            &mut time,
        );
        assert_eq!(
            crate::inspector::light_properties_of(&app.world, light),
            Some(after),
            "rehacer devuelve el color elegido exacto"
        );
        gn_log::assert_clean("test picking_light_color_in_the_popup_is_one_undo_step");
    }

    /// Supr borra la entidad seleccionada por la misma ruta que el menú
    /// contextual (en cascada y deshacible); con un campo de texto con
    /// foco, Supr edita el texto y no borra nada.
    #[test]
    fn delete_key_removes_the_selection_and_respects_text_focus() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let cube = find_cube(&app);
        app.selection.select(Some(cube));
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut time = 0.0;
        let modifiers = egui::Modifiers::default();
        let delete_key = |pressed: bool| egui::Event::Key {
            key: egui::Key::Delete,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        };
        for _ in 0..3 {
            panels_frame(&ctx, &mut app, Vec::new(), &mut time);
        }
        panels_frame(
            &ctx,
            &mut app,
            vec![delete_key(true), delete_key(false)],
            &mut time,
        );
        assert!(
            app.world.name_of(cube).is_none(),
            "Supr borra el Cubo seleccionado"
        );
        assert_eq!(app.selection.selected(), None, "la selección queda vacía");
        assert_eq!(app.history.undo_len(), 1, "el borrado es un comando");
        // Ctrl+Z lo restaura (la entidad se recrea con el mismo nombre).
        panels_frame(
            &ctx,
            &mut app,
            history_key_events(egui::Key::Z, false),
            &mut time,
        );
        assert!(
            app.world
                .entities()
                .into_iter()
                .any(|entity| app.world.name_of(entity).as_deref()
                    == Some(app.i18n.t(TextKey::DemoCube))),
            "deshacer devuelve el Cubo"
        );

        // Con un campo de texto con foco, Supr no borra la luz.
        let light = find_demo(&app, "Luz direccional");
        app.selection.select(Some(light));
        for _ in 0..4 {
            panels_frame(&ctx, &mut app, Vec::new(), &mut time);
        }
        let center = app.light_field_rects[0].center();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };
        panels_frame(
            &ctx,
            &mut app,
            vec![egui::Event::PointerMoved(center)],
            &mut time,
        );
        panels_frame(&ctx, &mut app, vec![press(center, true)], &mut time);
        panels_frame(&ctx, &mut app, vec![press(center, false)], &mut time);
        panels_frame(&ctx, &mut app, Vec::new(), &mut time);
        panels_frame(
            &ctx,
            &mut app,
            vec![delete_key(true), delete_key(false)],
            &mut time,
        );
        assert!(
            app.world.directional_light_of(light).is_some(),
            "con el campo en edición, Supr no borra la luz"
        );
        gn_log::assert_clean("test delete_key_removes_the_selection_and_respects_text_focus");
    }

    /// 5i (ruta real de UI): arrastrar una fila sobre otra la emparenta y
    /// conserva su posición global; es UN comando y Ctrl+Z lo deshace.
    /// Soltar un ancestro dentro de su descendiente no hace nada, y
    /// soltar en el tercio superior de una fila reordena entre hermanos.
    #[test]
    fn dragging_a_hierarchy_row_reparents_reorders_and_undo_restores() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app = EditorApp::new_with_flags(
            I18n::spanish(),
            EditorFlags {
                demo_hierarchy: true,
                ..Default::default()
            },
        )
        .expect("no se pudo crear el editor sin ventana");
        let padre = find_demo(&app, "Padre");
        let hijo = find_demo(&app, "Hijo");
        let hijo2 = find_demo(&app, "Hijo 2");
        let cubo = find_cube(&app);
        assert_eq!(app.world.parent_of(hijo), Some(padre));
        let global_before = crate::inspector::global_position_of(&app.world, hijo).expect("global");

        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>, app: &mut EditorApp| {
            time += 0.016;
            let _ = panels_frame(&ctx, app, events, &mut time);
        };
        for _ in 0..4 {
            frame(Vec::new(), &mut app);
        }
        let modifiers = egui::Modifiers::default();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };
        fn drag(
            frame: &mut impl FnMut(Vec<egui::Event>, &mut EditorApp),
            press: &impl Fn(egui::Pos2, bool) -> egui::Event,
            app: &mut EditorApp,
            from: egui::Rect,
            to: egui::Pos2,
        ) {
            let start = from.center();
            frame(vec![egui::Event::PointerMoved(start)], app);
            frame(vec![press(start, true)], app);
            for step in 1..=6 {
                let pos = start + (to - start) * (step as f32 / 6.0);
                frame(vec![egui::Event::PointerMoved(pos)], app);
            }
            frame(vec![egui::Event::PointerMoved(to)], app);
            frame(vec![press(to, false)], app);
            frame(Vec::new(), app);
        }

        // Reordenar primero: Hijo 2 al tercio superior de Hijo
        // ([Hijo, Hijo 2] -> [Hijo 2, Hijo]).
        let hijo2_rect = layout_row(&app, hijo2).rect;
        let hijo_rect = layout_row(&app, hijo).rect;
        let top_third = egui::pos2(hijo_rect.center().x, hijo_rect.top() + 2.0);
        drag(&mut frame, &press, &mut app, hijo2_rect, top_third);
        assert_eq!(
            app.world.children(padre),
            vec![hijo2, hijo],
            "Hijo 2 pasa delante de Hijo"
        );
        assert_eq!(app.history.undo_len(), 1, "reordenar también es un comando");
        frame(history_key_events(egui::Key::Z, false), &mut app);
        // Un frame más: la Jerarquía se pinta antes de que el undo se
        // aplique al final del frame, así que sus rects van un frame por detrás.
        frame(Vec::new(), &mut app);
        assert_eq!(
            app.world.children(padre),
            vec![hijo, hijo2],
            "Ctrl+Z restaura el orden"
        );

        // Hijo dentro de Cubo: cambia de padre y no salta en el mundo.
        let cubo_rect = layout_row(&app, cubo).rect;
        let hijo_rect = layout_row(&app, hijo).rect;
        drag(&mut frame, &press, &mut app, hijo_rect, cubo_rect.center());
        assert_eq!(
            app.world.parent_of(hijo),
            Some(cubo),
            "Hijo pasa a colgar de Cubo"
        );
        let global_after = crate::inspector::global_position_of(&app.world, hijo).expect("global");
        assert!(
            (global_after - global_before).length() < 0.01,
            "la posición global no cambia: {global_before:?} -> {global_after:?}"
        );
        assert_eq!(app.history.undo_len(), 1, "el arrastre es un comando");
        frame(history_key_events(egui::Key::Z, false), &mut app);
        frame(Vec::new(), &mut app);
        assert_eq!(app.world.parent_of(hijo), Some(padre), "Ctrl+Z lo devuelve");

        // Ciclo: Padre dentro de Hijo no hace nada (Hijo es su descendiente).
        let padre_rect = layout_row(&app, padre).rect;
        let hijo_target = layout_row(&app, hijo).rect.center();
        drag(&mut frame, &press, &mut app, padre_rect, hijo_target);
        assert_eq!(
            app.world.parent_of(padre),
            None,
            "un ancestro no puede meterse en su descendiente"
        );
        assert_eq!(app.history.undo_len(), 0, "y no registra comando");
        gn_log::assert_clean("test dragging_a_hierarchy_row_reparents_reorders_and_undo_restores");
    }

    /// 5i: mientras se arrastra una fila, se pinta una copia flotante de
    /// ella siguiendo al cursor, y el hueco original no se mueve (los
    /// destinos no cambian bajo el puntero).
    #[test]
    fn dragging_a_row_paints_a_floating_copy_at_the_cursor() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app = EditorApp::new_with_flags(
            I18n::spanish(),
            EditorFlags {
                demo_hierarchy: true,
                ..Default::default()
            },
        )
        .expect("no se pudo crear el editor sin ventana");
        let hijo = find_demo(&app, "Hijo");
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut time = 0.0;
        let mut step = |events: Vec<egui::Event>, app: &mut EditorApp| {
            time += 0.016;
            panels_frame(&ctx, app, events, &mut time)
        };
        for _ in 0..4 {
            let _ = step(Vec::new(), &mut app);
        }
        let hijo_rect = layout_row(&app, hijo).rect;
        let start = hijo_rect.center();
        let target = start + egui::vec2(0.0, 40.0);
        let modifiers = egui::Modifiers::default();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };
        let _ = step(vec![egui::Event::PointerMoved(start)], &mut app);
        let _ = step(vec![press(start, true)], &mut app);
        let _ = step(vec![egui::Event::PointerMoved(target)], &mut app);
        let output = step(vec![egui::Event::PointerMoved(target)], &mut app);
        assert_eq!(
            layout_row(&app, hijo).rect,
            hijo_rect,
            "el hueco original no se mueve mientras se arrastra"
        );
        let positions: Vec<egui::Pos2> = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Text(text) if text.galley.text().trim() == "Hijo" => {
                    Some(text.pos + text.galley.size() / 2.0)
                }
                _ => None,
            })
            .collect();
        assert!(
            positions.len() >= 2,
            "deben pintarse la fila y su copia flotante: {positions:?}"
        );
        let ghost_rect = egui::Rect::from_center_size(target, hijo_rect.size());
        assert!(
            positions
                .iter()
                .any(|pos| ghost_rect.contains(*pos) && (*pos - target).length() < 120.0),
            "la copia flotante sigue al cursor: {positions:?} (fantasma {ghost_rect:?})"
        );
        let _ = step(vec![press(target, false)], &mut app);
        gn_log::assert_clean("test dragging_a_row_paints_a_floating_copy_at_the_cursor");
    }

    /// Doble click y F2 entran a renombrar; Enter confirma como UN comando
    /// deshacible y Escape cancela sin tocar nada.
    #[test]
    fn renaming_a_hierarchy_row_works_by_double_click_and_f2_and_is_undoable() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let cube = find_cube(&app);
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>, app: &mut EditorApp| {
            time += 0.016;
            let _ = panels_frame(&ctx, app, events, &mut time);
        };
        for _ in 0..4 {
            frame(Vec::new(), &mut app);
        }
        let center = layout_row(&app, cube).rect.center();
        let modifiers = egui::Modifiers::default();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };
        let key = |key: egui::Key, pressed: bool| egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        };
        // Doble click: dos pulsaciones seguidas en el mismo punto.
        frame(vec![egui::Event::PointerMoved(center)], &mut app);
        for _ in 0..2 {
            frame(vec![press(center, true)], &mut app);
            frame(vec![press(center, false)], &mut app);
        }
        assert!(
            app.renaming.as_ref().is_some_and(|r| r.entity == cube),
            "el doble click entra a renombrar"
        );
        // Un frame para que el campo reciba el foco: teclear reemplaza la selección.
        frame(Vec::new(), &mut app);
        frame(vec![egui::Event::Text("Renombrado".into())], &mut app);
        frame(vec![key(egui::Key::Enter, true)], &mut app);
        assert_eq!(app.world.name_of(cube).as_deref(), Some("Renombrado"));
        assert!(app.renaming.is_none(), "Enter cierra el modo");
        assert_eq!(app.history.undo_len(), 1, "renombrar es un comando");
        frame(history_key_events(egui::Key::Z, false), &mut app);
        assert_eq!(
            app.world.name_of(cube).as_deref(),
            Some(app.i18n.t(TextKey::DemoCube)),
            "deshacer devuelve el nombre"
        );

        // F2 con selección entra a renombrar; Escape cancela sin comando.
        app.selection.select(Some(cube));
        frame(Vec::new(), &mut app);
        frame(vec![key(egui::Key::F2, true)], &mut app);
        assert!(app.renaming.is_some(), "F2 entra a renombrar");
        frame(Vec::new(), &mut app);
        frame(vec![egui::Event::Text("Otra".into())], &mut app);
        frame(vec![key(egui::Key::Escape, true)], &mut app);
        assert!(app.renaming.is_none(), "Escape cierra el modo");
        assert_eq!(
            app.world.name_of(cube).as_deref(),
            Some(app.i18n.t(TextKey::DemoCube))
        );
        assert_eq!(app.history.undo_len(), 0, "cancelar no registra comando");
        gn_log::assert_clean(
            "test renaming_a_hierarchy_row_works_by_double_click_and_f2_and_is_undoable",
        );
    }

    /// Conmutador Local/Global: en Global los campos muestran la
    /// transformación del mundo y editarlos reescribe el local para
    /// llegar al global pedido, como UN comando deshacible.
    #[test]
    fn editing_in_global_space_reaches_the_global_value() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app = EditorApp::new_with_flags(
            I18n::spanish(),
            EditorFlags {
                demo_hierarchy: true,
                ..Default::default()
            },
        )
        .expect("no se pudo crear el editor sin ventana");
        let child = find_demo(&app, "Hijo");
        let parent = find_demo(&app, "Padre");
        // «Hijo» necesita un hijo para que se ofrezca el conmutador.
        let grandchild = find_demo(&app, "Hijo 2");
        app.world.set_parent(grandchild, child).unwrap();
        app.world.propagate();
        let local_before = app.world.transform_of(child).expect("local del hijo");
        let parent_before = app.world.transform_of(parent).expect("transform del padre");
        let global_before =
            crate::inspector::global_components_of(&app.world, child).expect("global");
        assert!(
            (global_before.translation - local_before.translation).length() > 0.5,
            "el padre desplaza al hijo: local {local_before:?} vs global {global_before:?}"
        );
        app.selection.select(Some(child));

        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>, app: &mut EditorApp| {
            time += 0.016;
            let _ = panels_frame(&ctx, app, events, &mut time);
        };
        for _ in 0..4 {
            frame(Vec::new(), &mut app);
        }
        let modifiers = egui::Modifiers::default();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };
        fn click(
            frame: &mut impl FnMut(Vec<egui::Event>, &mut EditorApp),
            press: &impl Fn(egui::Pos2, bool) -> egui::Event,
            app: &mut EditorApp,
            pos: egui::Pos2,
        ) {
            frame(vec![egui::Event::PointerMoved(pos)], app);
            frame(vec![press(pos, true)], app);
            frame(vec![press(pos, false)], app);
            frame(Vec::new(), app);
        }
        // Global por defecto, como el gizmo.
        assert_eq!(app.transform_space, TransformSpace::Global);

        // Editar la X de Posición (ya global) a 9.
        let field = app.inspector_field_rects[0].center();
        click(&mut frame, &press, &mut app, field);
        frame(vec![egui::Event::Text("9".into())], &mut app);
        frame(
            vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }],
            &mut app,
        );
        for _ in 0..3 {
            frame(Vec::new(), &mut app);
        }
        let global_after =
            crate::inspector::global_components_of(&app.world, child).expect("global");
        assert!(
            (global_after.translation.x - 9.0).abs() < 1e-3,
            "el campo global llega a 9: {global_after:?}"
        );
        assert_ne!(
            app.world.transform_of(child),
            Some(local_before),
            "el local se reescribió para llegar al global"
        );
        assert_eq!(
            app.world.transform_of(parent),
            Some(parent_before),
            "el padre no se toca"
        );
        assert_eq!(app.history.undo_len(), 1, "la edición es un comando");
        frame(history_key_events(egui::Key::Z, false), &mut app);
        assert_eq!(
            app.world.transform_of(child),
            Some(local_before),
            "deshacer devuelve el local exacto"
        );
        gn_log::assert_clean("test editing_in_global_space_reaches_the_global_value");
    }

    /// El espacio Local mueve SOLO la entidad (los hijos conservan su
    /// global) y el Global la mueve con sus hijos; sin hijos no hay
    /// conmutador. Todo en UN comando deshacible.
    #[test]
    fn local_space_moves_only_the_entity_and_global_moves_children() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app = EditorApp::new_with_flags(
            I18n::spanish(),
            EditorFlags {
                demo_hierarchy: true,
                ..Default::default()
            },
        )
        .expect("no se pudo crear el editor sin ventana");
        let parent = find_demo(&app, "Padre");
        let child = find_demo(&app, "Hijo");
        let cube = find_cube(&app);
        app.selection.select(Some(parent));
        let parent_before = app.world.transform_of(parent).expect("padre");
        let child_local_before = app.world.transform_of(child).expect("hijo");
        let child_global_before =
            crate::inspector::global_position_of(&app.world, child).expect("global del hijo");

        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>, app: &mut EditorApp| {
            time += 0.016;
            let _ = panels_frame(&ctx, app, events, &mut time);
        };
        for _ in 0..4 {
            frame(Vec::new(), &mut app);
        }
        let modifiers = egui::Modifiers::default();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };
        fn click(
            frame: &mut impl FnMut(Vec<egui::Event>, &mut EditorApp),
            press: &impl Fn(egui::Pos2, bool) -> egui::Event,
            app: &mut EditorApp,
            pos: egui::Pos2,
        ) {
            frame(vec![egui::Event::PointerMoved(pos)], app);
            frame(vec![press(pos, true)], app);
            frame(vec![press(pos, false)], app);
            frame(Vec::new(), app);
        }
        let type_value = |frame: &mut dyn FnMut(Vec<egui::Event>, &mut EditorApp),
                          app: &mut EditorApp,
                          text: &str| {
            frame(vec![egui::Event::Text(text.to_string())], app);
            frame(
                vec![egui::Event::Key {
                    key: egui::Key::Enter,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers,
                }],
                app,
            );
            for _ in 0..3 {
                frame(Vec::new(), app);
            }
        };

        // Local: editar la Y del padre no mueve al hijo (el espacio
        // arranca en Global, como el gizmo).
        let local_toggle = app
            .space_toggle_rects
            .iter()
            .find(|(space, _)| *space == TransformSpace::Local)
            .expect("conmutador Local")
            .1
            .center();
        click(&mut frame, &press, &mut app, local_toggle);
        assert_eq!(app.transform_space, TransformSpace::Local);
        let field = app.inspector_field_rects[1].center();
        click(&mut frame, &press, &mut app, field);
        type_value(&mut frame, &mut app, "7");

        let parent_after = app.world.transform_of(parent).expect("padre");
        assert!(
            (parent_after.translation.y - 7.0).abs() < 1e-3,
            "el padre llega a 7: {parent_after:?}"
        );
        let child_global_after =
            crate::inspector::global_position_of(&app.world, child).expect("global del hijo");
        assert!(
            (child_global_after - child_global_before).length() < 1e-3,
            "en Local el hijo no se mueve: {child_global_before:?} -> {child_global_after:?}"
        );
        assert_ne!(
            app.world.transform_of(child),
            Some(child_local_before),
            "su local se compensó para quedarse quieto"
        );
        assert_eq!(app.history.undo_len(), 1, "un solo comando");
        frame(history_key_events(egui::Key::Z, false), &mut app);
        assert_eq!(app.world.transform_of(parent), Some(parent_before));
        assert_eq!(
            app.world.transform_of(child),
            Some(child_local_before),
            "Ctrl+Z devuelve padre e hijo exactos"
        );

        // Global: el hijo acompaña al padre.
        let global_toggle = app
            .space_toggle_rects
            .iter()
            .find(|(space, _)| *space == TransformSpace::Global)
            .expect("conmutador Global")
            .1
            .center();
        click(&mut frame, &press, &mut app, global_toggle);
        assert_eq!(app.transform_space, TransformSpace::Global);
        let field = app.inspector_field_rects[1].center();
        click(&mut frame, &press, &mut app, field);
        type_value(&mut frame, &mut app, "3");
        let child_global_moved =
            crate::inspector::global_position_of(&app.world, child).expect("global del hijo");
        assert!(
            (child_global_moved.y - (child_global_before.y + 2.5)).abs() < 1e-3,
            "en Global el hijo acompaña: {child_global_before:?} -> {child_global_moved:?}"
        );
        assert_eq!(
            app.world.transform_of(child),
            Some(child_local_before),
            "su local no cambia: se mueve con el padre"
        );

        // Sin hijos no se ofrece el conmutador.
        app.selection.select(Some(cube));
        frame(Vec::new(), &mut app);
        assert!(
            app.space_toggle_rects.is_empty(),
            "sin hijos no hay Local/Global: {:?}",
            app.space_toggle_rects
        );
        gn_log::assert_clean("test local_space_moves_only_the_entity_and_global_moves_children");
    }

    /// Una hoja, aunque tenga padre, se edita en Global y no muestra el
    /// conmutador: el Local es una opción de un padre.
    #[test]
    fn childless_entities_edit_in_global_space() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app = EditorApp::new_with_flags(
            I18n::spanish(),
            EditorFlags {
                demo_hierarchy: true,
                ..Default::default()
            },
        )
        .expect("no se pudo crear el editor sin ventana");
        let parent = find_demo(&app, "Padre");
        let child = find_demo(&app, "Hijo");
        assert!(app.world.children(child).is_empty(), "Hijo es hoja");
        let parent_global =
            crate::inspector::global_position_of(&app.world, parent).expect("global del padre");
        app.selection.select(Some(child));
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>, app: &mut EditorApp| {
            time += 0.016;
            let _ = panels_frame(&ctx, app, events, &mut time);
        };
        for _ in 0..4 {
            frame(Vec::new(), &mut app);
        }
        assert!(
            app.space_toggle_rects.is_empty(),
            "una hoja no muestra Local/Global: {:?}",
            app.space_toggle_rects
        );
        let center = app.inspector_field_rects[0].center();
        let modifiers = egui::Modifiers::default();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };
        frame(vec![egui::Event::PointerMoved(center)], &mut app);
        frame(vec![press(center, true)], &mut app);
        frame(vec![press(center, false)], &mut app);
        frame(Vec::new(), &mut app);
        frame(vec![egui::Event::Text("5".into())], &mut app);
        frame(
            vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }],
            &mut app,
        );
        for _ in 0..3 {
            frame(Vec::new(), &mut app);
        }
        let global =
            crate::inspector::global_position_of(&app.world, child).expect("global del hijo");
        assert!(
            (global.x - 5.0).abs() < 1e-3,
            "la X editada es la GLOBAL del hijo: {global:?} (el padre está en {parent_global:?})"
        );
        gn_log::assert_clean("test childless_entities_edit_in_global_space");
    }

    /// En Local el objetivo del gizmo mueve al padre y conserva la global
    /// de los hijos; en Global los hijos le siguen.
    #[test]
    fn gizmo_target_in_local_space_keeps_children_in_place() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app = EditorApp::new_with_flags(
            I18n::spanish(),
            EditorFlags {
                demo_hierarchy: true,
                ..Default::default()
            },
        )
        .expect("no se pudo crear el editor sin ventana");
        let parent = find_demo(&app, "Padre");
        let child = find_demo(&app, "Hijo");
        let child_global =
            crate::inspector::global_position_of(&app.world, child).expect("global del hijo");
        let child_local = app.world.transform_of(child).expect("local del hijo");

        app.transform_space = TransformSpace::Local;
        let target = crate::inspector::global_position_of(&app.world, parent).expect("padre")
            + gn_math::Vec3::Y * 2.0;
        app.apply_gizmo_target(parent, |app| app.apply_global_position_edit(parent, target))
            .expect("se aplica");
        let moved = crate::inspector::global_position_of(&app.world, child).expect("global");
        assert!(
            (moved - child_global).length() < 1e-3,
            "en Local el hijo no se mueve: {child_global:?} -> {moved:?}"
        );
        assert_ne!(
            app.world.transform_of(child),
            Some(child_local),
            "su local se compensa"
        );

        app.transform_space = TransformSpace::Global;
        let child_local = app.world.transform_of(child).expect("local del hijo");
        let target = crate::inspector::global_position_of(&app.world, parent).expect("padre")
            + gn_math::Vec3::Y * 2.0;
        app.apply_gizmo_target(parent, |app| app.apply_global_position_edit(parent, target))
            .expect("se aplica");
        let moved = crate::inspector::global_position_of(&app.world, child).expect("global");
        assert!(
            (moved.y - (child_global.y + 2.0)).abs() < 1e-3,
            "en Global el hijo acompaña: {child_global:?} -> {moved:?}"
        );
        assert_eq!(
            app.world.transform_of(child),
            Some(child_local),
            "su local no cambia: se mueve con el padre"
        );
        gn_log::assert_clean("test gizmo_target_in_local_space_keeps_children_in_place");
    }

    /// En Local, muchos pasos pequeños del padre no deben acumular desvío
    /// en el hijo: se queda siempre en su posición. Vale para mover,
    /// rotar y escalar.
    #[test]
    fn local_gizmo_moves_do_not_drift_children() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app = EditorApp::new_with_flags(
            I18n::spanish(),
            EditorFlags {
                demo_hierarchy: true,
                ..Default::default()
            },
        )
        .expect("no se pudo crear el editor sin ventana");
        let parent = find_demo(&app, "Padre");
        let child = find_demo(&app, "Hijo");
        let start = crate::inspector::global_position_of(&app.world, child).expect("global");
        app.transform_space = TransformSpace::Local;
        for step in 1..=20 {
            let target = crate::inspector::global_position_of(&app.world, parent).expect("padre")
                + gn_math::Vec3::new(0.05, 0.0, 0.0);
            app.apply_gizmo_target(parent, |app| app.apply_global_position_edit(parent, target))
                .expect("se aplica");
            let now = crate::inspector::global_position_of(&app.world, child).expect("global");
            assert!(
                (now - start).length() < 1e-3,
                "paso {step}: el hijo se desvía {:?} (ahora {now:?}, inicio {start:?})",
                now - start
            );
            let child_global = app.world.global_transform_of(child).expect("global");
            assert!(
                app.draw_items
                    .iter()
                    .any(|item| item.model.abs_diff_eq(child_global, 1e-4)),
                "paso {step}: el dibujo del hijo debe usar su global compensada, no la del padre movido"
            );
        }
        gn_log::assert_clean("test local_gizmo_moves_do_not_drift_children");
    }

    /// Cuando conservar el global no es representable (hijo girado bajo un
    /// padre que se escala de forma no uniforme), no se compensa: el hijo
    /// acompaña rígidamente sin retorcerse y su local no se toca.
    #[test]
    fn unrepresentable_local_compensation_leaves_the_child_untouched() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app = EditorApp::new_with_flags(
            I18n::spanish(),
            EditorFlags {
                demo_hierarchy: true,
                ..Default::default()
            },
        )
        .expect("no se pudo crear el editor sin ventana");
        let parent = find_demo(&app, "Padre");
        let child = find_demo(&app, "Hijo");
        // Un hijo girado: con el padre escalado de forma no uniforme, el
        // local compensado pediría cizalladura.
        let mut rotated = app.world.transform_of(child).expect("hijo");
        rotated.rotation = gn_math::Quat::from_rotation_y(0.7);
        app.world.insert(child, rotated).unwrap();
        app.world.propagate();
        let child_local = app.world.transform_of(child).expect("hijo");
        let global_before = app.world.global_transform_of(child).expect("global");
        app.transform_space = TransformSpace::Local;
        for _ in 0..10 {
            let scale = crate::inspector::scale_of(&app.world, parent).expect("escala");
            let target = gn_math::Vec3::new(scale[0] * 1.1, scale[1], scale[2]);
            app.apply_gizmo_target(parent, |app| {
                app.apply_scale_components_edit(parent, target.to_array())
            })
            .expect("se aplica");
            assert_eq!(
                app.world.transform_of(child),
                Some(child_local),
                "el hijo no se retuerce: su local no se toca"
            );
            let now = app.world.global_transform_of(child).expect("global");
            assert!(
                now.abs_diff_eq(global_before, 1e-4),
                "el hijo conserva su matriz global exacta: {now:?} vs {global_before:?}"
            );
        }
        // Reemparentar retira la corrección (regla del motor): el local se
        // recalcula doblándola y el hijo no salta.
        let cube = find_cube(&app);
        let global_before = app.world.global_transform_of(child).expect("global");
        app.execute_reparent(child, Some(cube), 0);
        assert!(
            app.world.parent_inverse_of(child).is_none(),
            "reemparentar limpia la matriz padre-inversa"
        );
        let now = app.world.global_transform_of(child).expect("global");
        assert!(
            now.abs_diff_eq(global_before, 5e-2),
            "el hijo no salta al reemparentar: {now:?} vs {global_before:?}"
        );
        gn_log::assert_clean("test unrepresentable_local_compensation_leaves_the_child_untouched");
    }

    /// Escalar al padre en Local por la ruta del Inspector no cambia el
    /// global del hijo de la demo (sin girar).
    #[test]
    fn scaling_a_parent_in_local_keeps_the_demo_child_global() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app = EditorApp::new_with_flags(
            I18n::spanish(),
            EditorFlags {
                demo_hierarchy: true,
                ..Default::default()
            },
        )
        .expect("no se pudo crear el editor sin ventana");
        let parent = find_demo(&app, "Padre");
        let child = find_demo(&app, "Hijo");
        app.transform_space = TransformSpace::Local;
        let before = app.world.global_transform_of(child).expect("global");
        for step in 1..=5 {
            let scale = crate::inspector::scale_of(&app.world, parent).expect("escala");
            app.apply_scale_edit(parent, 0, scale[0] * 1.2)
                .expect("se aplica");
            let now = app.world.global_transform_of(child).expect("global");
            assert!(
                now.abs_diff_eq(before, 1e-3),
                "paso {step}: el hijo no debe escalar: {now:?} vs {before:?}"
            );
        }
        gn_log::assert_clean("test scaling_a_parent_in_local_keeps_the_demo_child_global");
    }

    /// Lo mismo por la ruta del Inspector: muchos pasos de la Y no acumulan
    /// desvío en el hijo.
    #[test]
    fn local_inspector_moves_do_not_drift_children() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app = EditorApp::new_with_flags(
            I18n::spanish(),
            EditorFlags {
                demo_hierarchy: true,
                ..Default::default()
            },
        )
        .expect("no se pudo crear el editor sin ventana");
        let parent = find_demo(&app, "Padre");
        let child = find_demo(&app, "Hijo");
        let start = crate::inspector::global_position_of(&app.world, child).expect("global");
        app.transform_space = TransformSpace::Local;
        for step in 1..=20 {
            let y = app.world.transform_of(parent).expect("padre").translation.y + 0.05;
            app.apply_position_edit(parent, 1, y).expect("se aplica");
            let now = crate::inspector::global_position_of(&app.world, child).expect("global");
            assert!(
                (now - start).length() < 1e-3,
                "paso {step}: el hijo se desvía {:?} (ahora {now:?}, inicio {start:?})",
                now - start
            );
        }
        gn_log::assert_clean("test local_inspector_moves_do_not_drift_children");
    }

    /// Las pestañas Global/Local del Viewport solo salen con un padre
    /// seleccionado; S pasa a Global y D a Local, y con la cámara capturada
    /// no cambian nada.
    #[test]
    fn space_tabs_appear_for_parents_and_switch_with_s_and_d() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app = EditorApp::new_with_flags(
            I18n::spanish(),
            EditorFlags {
                demo_hierarchy: true,
                ..Default::default()
            },
        )
        .expect("no se pudo crear el editor sin ventana");
        let parent = find_demo(&app, "Padre");
        let cube = find_cube(&app);
        app.selection.select(Some(parent));
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>, app: &mut EditorApp| {
            time += 0.016;
            let _ = panels_frame(&ctx, app, events, &mut time);
        };
        for _ in 0..4 {
            frame(Vec::new(), &mut app);
        }
        assert_eq!(app.space_tabs_rects.len(), 2, "dos pestañas con un padre");
        // A la izquierda, debajo de las herramientas y asomando del borde.
        let viewport = app.viewport_rect.expect("rect del Viewport");
        let tools_bottom = app
            .tool_button_rects
            .iter()
            .map(|(_, rect, _)| rect.bottom())
            .fold(0.0, f32::max);
        for (space, tab) in &app.space_tabs_rects {
            assert!(
                tab.top() >= tools_bottom,
                "{space:?} va debajo de las herramientas: {tab:?} (hasta {tools_bottom})"
            );
            assert!(
                tab.left() < viewport.left(),
                "{space:?} asoma por el borde izquierdo: {tab:?} vs {viewport:?}"
            );
        }
        assert_eq!(
            app.transform_space,
            TransformSpace::Global,
            "Global por defecto"
        );
        let modifiers = egui::Modifiers::default();
        let key = |key: egui::Key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        let rect = app.viewport_rect.expect("rect del Viewport");
        let center = rect.center();
        frame(vec![egui::Event::PointerMoved(center)], &mut app);
        frame(vec![key(egui::Key::D)], &mut app);
        assert_eq!(app.transform_space, TransformSpace::Local, "D pasa a Local");
        frame(vec![key(egui::Key::S)], &mut app);
        assert_eq!(
            app.transform_space,
            TransformSpace::Global,
            "S pasa a Global"
        );

        // Con la cámara capturada (botón derecho) S/D no cambian el espacio.
        let press_right = |pressed: bool| egui::Event::PointerButton {
            pos: center,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers,
        };
        frame(vec![press_right(true)], &mut app);
        assert!(app.nav.is_captured(), "el derecho captura en el Viewport");
        frame(vec![key(egui::Key::D)], &mut app);
        assert_eq!(
            app.transform_space,
            TransformSpace::Global,
            "durante la captura D no cambia el espacio"
        );
        frame(vec![press_right(false)], &mut app);

        // Sin hijos (el Cubo) no hay pestañas.
        app.selection.select(Some(cube));
        frame(Vec::new(), &mut app);
        assert!(
            app.space_tabs_rects.is_empty(),
            "sin hijos no hay pestañas: {:?}",
            app.space_tabs_rects
        );

        // Una carpeta con hijos tampoco: no tiene Transform que editar en
        // un espacio u otro.
        let folder = app
            .execute_create_kind(CreateKind::Folder)
            .expect("carpeta");
        let inner = app
            .execute_create_kind(CreateKind::Cube)
            .expect("cubo interno");
        app.execute_reparent(inner, Some(folder), 0);
        app.selection.select(Some(folder));
        frame(Vec::new(), &mut app);
        assert!(
            app.space_tabs_rects.is_empty(),
            "una carpeta no muestra Global/Local: {:?}",
            app.space_tabs_rects
        );
        gn_log::assert_clean("test space_tabs_appear_for_parents_and_switch_with_s_and_d");
    }

    /// La Jerarquía cuelga de una raíz virtual «Mundo» (texto de
    /// gn-i18n): las entidades van un nivel más adentro, plegarla las
    /// oculta y soltar sobre ella devuelve la entidad a la raíz.
    #[test]
    fn the_hierarchy_hangs_from_a_virtual_world_root() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app = EditorApp::new_with_flags(
            I18n::spanish(),
            EditorFlags {
                demo_hierarchy: true,
                ..Default::default()
            },
        )
        .expect("no se pudo crear el editor sin ventana");
        let cube = find_cube(&app);
        let child = find_demo(&app, "Hijo");
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>, app: &mut EditorApp| {
            time += 0.016;
            let _ = panels_frame(&ctx, app, events, &mut time);
        };
        for _ in 0..4 {
            frame(Vec::new(), &mut app);
        }
        let world_rect = app.world_row_rect.expect("fila Mundo");
        let cube_row = layout_row(&app, cube);
        assert!(
            world_rect.bottom() <= cube_row.rect.top() + 0.5,
            "Mundo va encima de todas las filas: {world_rect:?} vs {cube_row:?}"
        );
        assert!(
            (cube_row.icon_rect.left() - (world_rect.left() + HIERARCHY_INDENT + 14.0)).abs()
                <= 1.0,
            "las entidades cuelgan de Mundo (un nivel de sangría): {:?} vs {world_rect:?}",
            cube_row.icon_rect
        );
        let modifiers = egui::Modifiers::default();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };
        let click = |frame: &mut dyn FnMut(Vec<egui::Event>, &mut EditorApp),
                     app: &mut EditorApp,
                     pos: egui::Pos2| {
            frame(vec![egui::Event::PointerMoved(pos)], app);
            frame(vec![press(pos, true)], app);
            frame(vec![press(pos, false)], app);
            frame(Vec::new(), app);
        };
        // Plegar Mundo: no queda ninguna fila de escena.
        let world_center = world_rect.center();
        click(&mut frame, &mut app, world_center);
        assert!(
            app.hierarchy_layout.is_empty(),
            "Mundo plegado oculta la escena: {:?}",
            app.hierarchy_layout
        );
        // Desplegar otra vez.
        click(&mut frame, &mut app, world_center);
        assert!(!app.hierarchy_layout.is_empty(), "Mundo desplegado");

        // Soltar Hijo sobre Mundo lo devuelve a la raíz.
        let from = layout_row(&app, child).rect.center();
        let to = app.world_row_rect.expect("fila Mundo").center();
        frame(vec![egui::Event::PointerMoved(from)], &mut app);
        frame(vec![press(from, true)], &mut app);
        for step in 1..=6 {
            let pos = from + (to - from) * (step as f32 / 6.0);
            frame(vec![egui::Event::PointerMoved(pos)], &mut app);
        }
        frame(vec![egui::Event::PointerMoved(to)], &mut app);
        frame(vec![press(to, false)], &mut app);
        frame(Vec::new(), &mut app);
        assert_eq!(
            app.world.parent_of(child),
            None,
            "soltar sobre Mundo deja la entidad en la raíz"
        );
        gn_log::assert_clean("test the_hierarchy_hangs_from_a_virtual_world_root");
    }

    /// Perder el foco de la ventana suelta la captura del cursor: no se
    /// queda pegado tras Alt+Tab y no se recaptura hasta soltar el botón.
    #[test]
    fn losing_window_focus_releases_the_cursor_capture() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>, focused: bool, app: &mut EditorApp| {
            time += 0.016;
            let input = egui::RawInput {
                events,
                time: Some(time),
                focused,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200.0, 720.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| app.editor_panels(ui));
            output.textures_delta.clear();
        };
        for _ in 0..3 {
            frame(Vec::new(), true, &mut app);
        }
        let center = app.viewport_rect.expect("rect del Viewport").center();
        let modifiers = egui::Modifiers::default();
        let right = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers,
        };
        frame(vec![egui::Event::PointerMoved(center)], true, &mut app);
        frame(vec![right(center, true)], true, &mut app);
        assert!(app.nav.is_captured(), "el botón derecho captura");
        assert!(app.cursor_grabbed, "y se pide el cursor capturado");

        // Alt+Tab: la ventana pierde el foco sin evento de suelta del botón.
        frame(Vec::new(), false, &mut app);
        assert!(!app.nav.is_captured(), "sin foco se suelta la captura");
        assert!(!app.cursor_grabbed, "y se libera el cursor");

        // Al volver, egui aún cree el botón apretado: no se recaptura.
        frame(Vec::new(), true, &mut app);
        assert!(
            !app.nav.is_captured(),
            "no se recaptura con el estado viejo"
        );

        // Vista la suelta y con una nueva pulsación, vuelve a capturar.
        frame(vec![right(center, false)], true, &mut app);
        frame(vec![right(center, true)], true, &mut app);
        assert!(app.nav.is_captured());
        // Suelta final: la app queda en reposo.
        frame(vec![right(center, false)], true, &mut app);
        gn_log::assert_clean("test losing_window_focus_releases_the_cursor_capture");
    }

    /// Al arrancar, egui-winit aún puede creer que no hay foco (su `focused`
    /// es solo un evento y la ventana ya enfocada nunca lo emite) mientras la
    /// ventana SÍ está enfocada: el foco real está en `viewport().focused`.
    /// Y si la ventana aún no tiene el foco (p. ej. el terminal se lo queda),
    /// tampoco hay nada que soltar: la captura del primer click debe durar
    /// en ambos casos hasta que el foco se PIERDA de verdad.
    #[test]
    fn startup_focus_edge_cases_keep_the_cursor_capture() {
        gn_log::init();
        gn_log::reset_validation_errors();

        // (input.focused, viewport().focused) tal como llegan al arrancar.
        for (input_focused, viewport_focused) in [
            (false, Some(true)),  // ventana enfocada, egui sin evento aún
            (false, Some(false)), // ventana sin foco (el terminal lo tiene)
            (false, None),        // sin información del viewport
        ] {
            let ctx = egui::Context::default();
            crate::theme::apply(&ctx);
            let mut app = EditorApp::new(I18n::spanish(), None)
                .expect("no se pudo crear el editor sin ventana");
            let mut time = 0.0;
            let mut frame = |events: Vec<egui::Event>, app: &mut EditorApp| {
                time += 0.016;
                let mut viewports = egui::ViewportIdMap::default();
                viewports.insert(
                    egui::ViewportId::ROOT,
                    egui::ViewportInfo {
                        focused: viewport_focused,
                        ..Default::default()
                    },
                );
                let input = egui::RawInput {
                    events,
                    time: Some(time),
                    focused: input_focused,
                    viewports,
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1200.0, 720.0),
                    )),
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |ui| app.editor_panels(ui));
                output.textures_delta.clear();
            };
            for _ in 0..3 {
                frame(Vec::new(), &mut app);
            }
            let center = app.viewport_rect.expect("rect del Viewport").center();
            let modifiers = egui::Modifiers::default();
            let right = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Secondary,
                pressed,
                modifiers,
            };
            frame(vec![egui::Event::PointerMoved(center)], &mut app);
            frame(vec![right(center, true)], &mut app);
            assert!(app.nav.is_captured(), "el botón derecho captura");
            // Varios frames con el botón aún apretado: la captura debe durar.
            for _ in 0..3 {
                frame(Vec::new(), &mut app);
                assert!(
                    app.nav.is_captured(),
                    "la captura no puede soltarse frame a frame al arrancar \
                     (input_focused={input_focused}, viewport_focused={viewport_focused:?})"
                );
            }
            frame(vec![right(center, false)], &mut app);
            assert!(!app.nav.is_captured());
        }
        gn_log::assert_clean("test startup_focus_edge_cases_keep_the_cursor_capture");
    }

    /// 4e etapa 2 (ruta real de UI): desmarcar «Proyecta sombra»
    /// quita la sombra de la imagen y es deshacible; rehacer la
    /// quita otra vez. La imagen se mide por la ruta del Viewport.
    #[test]
    fn toggling_shadow_casting_is_undoable_and_updates_the_image() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let light = find_demo(&app, "Luz direccional");
        app.selection.select(Some(light));
        let with_shadow = render_with_world_light(&mut app, 800, 600);
        let _ = render_with_world_light(&mut app, 800, 600);

        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut time = 0.0;
        for _ in 0..4 {
            panels_frame(&ctx, &mut app, Vec::new(), &mut time);
        }
        let center = app
            .light_shadow_rect
            .expect("la casilla de sombra se pinta")
            .center();
        let modifiers = egui::Modifiers::default();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };
        panels_frame(
            &ctx,
            &mut app,
            vec![egui::Event::PointerMoved(center)],
            &mut time,
        );
        panels_frame(&ctx, &mut app, vec![press(center, true)], &mut time);
        panels_frame(&ctx, &mut app, vec![press(center, false)], &mut time);
        for _ in 0..2 {
            panels_frame(&ctx, &mut app, Vec::new(), &mut time);
        }
        let props = crate::inspector::light_properties_of(&app.world, light).expect("luz");
        assert!(!props.casts_shadow, "la casilla desmarcada llega al mundo");
        assert_eq!(app.history.undo_len(), 1, "desmarcar es un comando");

        let without_shadow = render_with_world_light(&mut app, 800, 600);
        let differing = with_shadow
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .zip(without_shadow.rgba.as_chunks::<4>().0.iter())
            .filter(|(a, b)| a != b)
            .count();
        assert!(
            differing > 50,
            "sin sombra la imagen cambia en la zona de la sombra ({differing} píxeles)"
        );

        panels_frame(
            &ctx,
            &mut app,
            history_key_events(egui::Key::Z, false),
            &mut time,
        );
        let props = crate::inspector::light_properties_of(&app.world, light).expect("luz");
        assert!(props.casts_shadow, "deshacer devuelve la marca de sombra");
        let restored = render_with_world_light(&mut app, 800, 600);
        let differing_back = with_shadow
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .zip(restored.rgba.as_chunks::<4>().0.iter())
            .filter(|(a, b)| a != b)
            .count();
        assert_eq!(
            differing_back, 0,
            "rehacer la sombra devuelve la imagen exacta"
        );

        panels_frame(
            &ctx,
            &mut app,
            history_key_events(egui::Key::Y, false),
            &mut time,
        );
        let props = crate::inspector::light_properties_of(&app.world, light).expect("luz");
        assert!(!props.casts_shadow, "rehacer quita la sombra otra vez");
        gn_log::assert_clean("test toggling_shadow_casting_is_undoable_and_updates_the_image");
    }

    /// 4e etapa 2 (ruta real de UI): la segunda luz se selecciona por
    /// su marcador como la primera, y Escalar sigue deshabilitado
    /// con ella (botón y tecla R).
    #[test]
    fn selecting_the_second_light_by_its_marker_disables_scale() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app = EditorApp::new_with_options(I18n::spanish(), None, true)
            .expect("editor con segunda luz");
        let contraluz = app
            .world
            .entities()
            .into_iter()
            .find(|entity| {
                app.world.name_of(*entity).as_deref()
                    == Some(I18n::spanish().t(TextKey::DemoLightSecondary))
            })
            .expect("la contraluz existe");
        let ctx = egui::Context::default();
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>, app: &mut EditorApp| {
            time += 0.016;
            viewport_frame(&ctx, app, events, time)
        };
        for _ in 0..4 {
            frame(Vec::new(), &mut app);
        }
        let rect = app.viewport_rect.expect("rect del Viewport");
        let view = app.gizmo_view(rect);
        let markers = app.light_markers(&view);
        assert_eq!(
            markers.len(),
            2,
            "las dos luces tienen marcador: {markers:?}"
        );
        let center = markers
            .iter()
            .find(|(entity, _)| *entity == contraluz)
            .map(|(_, marker)| egui::pos2(marker.center.x, marker.center.y))
            .expect("marcador de la contraluz");
        let modifiers = egui::Modifiers::default();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };
        frame(vec![egui::Event::PointerMoved(center)], &mut app);
        frame(vec![press(center, true)], &mut app);
        frame(vec![press(center, false)], &mut app);
        assert_eq!(
            app.selection.selected(),
            Some(contraluz),
            "el click en su marcador selecciona la segunda luz"
        );
        // Un frame más: los rects de herramientas se pintan con la
        // selección del principio del frame.
        frame(Vec::new(), &mut app);
        let scale_button = app
            .tool_button_rects
            .iter()
            .find(|(tool, _, _)| *tool == crate::gizmo::GizmoTool::Scale)
            .expect("botón Escalar pintado");
        assert!(
            !scale_button.2,
            "Escalar sigue deshabilitado con cualquier luz"
        );
        frame(
            vec![
                egui::Event::PointerMoved(rect.center()),
                egui::Event::Key {
                    key: egui::Key::R,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers,
                },
            ],
            &mut app,
        );
        assert_eq!(
            app.tool,
            crate::gizmo::GizmoTool::Move,
            "R no cambia a Escalar con la contraluz seleccionada"
        );
        gn_log::assert_clean("test selecting_the_second_light_by_its_marker_disables_scale");
    }

    /// 4e revisión (ruta real de UI): en cualquier tamaño de ventana
    /// permitido, los tres campos de Posición, Rotación, Escala y
    /// Color quedan COMPLETOS dentro del panel Componentes, incluso
    /// con valores largos (los DragValue no desbordan por el ancho
    /// que pide su texto). También fija que las cabeceras de sección
    /// (Transform, Luz direccional) se pintan con su palabra dentro
    /// del panel en todos los tamaños.
    #[test]
    fn inspector_fields_fit_inside_the_panel_at_any_window_size() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let cube = find_cube(&app);
        let light = find_demo(&app, "Luz direccional");
        // Valores largos válidos en las tres filas del Transform.
        assert!(app.apply_position_edit(cube, 0, 12345.678).unwrap());
        assert!(app.apply_position_edit(cube, 1, -0.001).unwrap());
        assert!(app.apply_position_edit(cube, 2, 1000.0).unwrap());
        assert!(app.apply_rotation_edit(cube, 0, -32.221).unwrap());
        assert!(app.apply_rotation_edit(cube, 2, -157.426).unwrap());
        assert!(app.apply_scale_edit(cube, 0, 12345.678).unwrap());
        assert!(app.apply_scale_edit(cube, 1, 1000.0).unwrap());
        assert!(app.apply_scale_edit(cube, 2, 0.001).unwrap());
        // Y en la luz: posición larga y color/intensidad largos.
        assert!(app.apply_position_edit(light, 0, -157.426).unwrap());
        assert!(
            crate::inspector::set_light_properties(
                &mut app.world,
                light,
                crate::inspector::LightProperties {
                    color: [12345.678, 0.001, 1000.0],
                    intensity: 12345.678,
                    casts_shadow: true,
                },
            )
            .unwrap()
        );

        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        for (w, h) in [
            (1200.0, 720.0),
            (1600.0, 900.0),
            (1920.0, 1080.0),
            (2560.0, 1440.0),
        ] {
            let frame = |events: Vec<egui::Event>, app: &mut EditorApp| {
                let input = egui::RawInput {
                    events,
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(w, h),
                    )),
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |ui| app.editor_panels(ui));
                output.textures_delta.clear();
                output
            };
            let inside_panel = |app: &EditorApp, rect: egui::Rect| {
                let panel = app.shown_panels.expect("paneles mostrados").components;
                rect.min.x >= panel.min.x + 2.0
                    && rect.max.x <= panel.max.x - 2.0
                    && rect.min.y >= panel.min.y
                    && rect.max.y <= panel.max.y
            };

            app.selection.select(Some(cube));
            let mut output = frame(Vec::new(), &mut app);
            for _ in 0..4 {
                output = frame(Vec::new(), &mut app);
            }
            assert_eq!(
                app.inspector_field_rects.len(),
                9,
                "{w}x{h}: 9 campos del Cubo"
            );
            for (index, rect) in app.inspector_field_rects.iter().enumerate() {
                assert!(
                    inside_panel(&app, *rect),
                    "{w}x{h} campo {index} fuera del panel: {rect:?} (panel {:?})",
                    app.shown_panels.expect("paneles").components
                );
            }
            let texts: Vec<String> = output
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::epaint::Shape::Text(text) => Some(text.galley.text().to_string()),
                    _ => None,
                })
                .collect();
            assert!(
                texts.iter().any(|t| t.trim() == "Transform"),
                "{w}x{h}: la cabecera Transform debe verse: {texts:?}"
            );
            // Y su palabra debe caer dentro del panel (no solo existir
            // en la salida de pintado): el cuadrado de color sin
            // palabra dentro del rect sería el fallo de la captura.
            let panel = app.shown_panels.expect("paneles mostrados").components;
            let center = output
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::epaint::Shape::Text(text) if text.galley.text().trim() == "Transform" => {
                        Some(text.pos + text.galley.size() / 2.0)
                    }
                    _ => None,
                });
            assert!(
                center.into_iter().any(|c| panel.contains(c)),
                "{w}x{h}: la palabra «Transform» debe caer dentro del panel {panel:?}"
            );

            app.selection.select(Some(light));
            let mut output = frame(Vec::new(), &mut app);
            for _ in 0..4 {
                output = frame(Vec::new(), &mut app);
            }
            assert_eq!(
                app.light_field_rects.len(),
                1,
                "{w}x{h}: solo la intensidad es campo numérico de la luz: {:?}",
                app.light_field_rects
            );
            for (index, rect) in app.light_field_rects.iter().enumerate() {
                assert!(
                    inside_panel(&app, *rect),
                    "{w}x{h} campo de luz {index} fuera del panel: {rect:?} (panel {:?})",
                    app.shown_panels.expect("paneles").components
                );
            }
            let texts: Vec<String> = output
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::epaint::Shape::Text(text) => Some(text.galley.text().to_string()),
                    _ => None,
                })
                .collect();
            for title in [
                "Transform",
                "Luz",
                "Luz direccional",
                "Color",
                "Intensidad",
                "Proyecta sombra",
            ] {
                assert!(
                    texts.iter().any(|t| t.trim() == title),
                    "{w}x{h}: debe verse «{title}»: {texts:?}"
                );
            }
            let panel = app.shown_panels.expect("paneles mostrados").components;
            for title in ["Transform", "Luz direccional"] {
                let center = output
                    .shapes
                    .iter()
                    .filter_map(|clipped| match &clipped.shape {
                        egui::epaint::Shape::Text(text) if text.galley.text().trim() == title => {
                            Some(text.pos + text.galley.size() / 2.0)
                        }
                        _ => None,
                    });
                assert!(
                    center.into_iter().any(|c| panel.contains(c)),
                    "{w}x{h}: la palabra «{title}» debe caer dentro del panel {panel:?}"
                );
            }
            // El color se elige en el selector flotante: su swatch debe
            // quedar dentro del panel.
            let swatch = app
                .color_picker
                .swatch_rect
                .expect("el swatch del color se pinta");
            assert!(
                inside_panel(&app, swatch),
                "{w}x{h}: el swatch del color fuera del panel: {swatch:?} (panel {:?})",
                app.shown_panels.expect("paneles").components
            );
        }
        gn_log::assert_clean("test inspector_fields_fit_inside_the_panel_at_any_window_size");
    }

    /// 4e revisión punto 2: las palabras de las cabeceras de sección
    /// deben VENDERSE contra el fondo del panel (contraste >= 4.5
    /// como el resto del tema), no solo existir como formas de
    /// egui. El color que egui aplica a un texto se resuelve como en
    /// su Label: el del formato si lo trae, o el color fuerte de los
    /// visuales en caso contrario. Con el tema de 5f, el color
    /// fuerte salía del widget activo (texto oscuro de selección
    /// sobre el acento) y quedaba idéntico al fondo del panel.
    #[test]
    fn section_header_titles_are_painted_with_visible_contrast() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let cube = find_cube(&app);
        app.selection.select(Some(cube));
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut time = 0.0;
        let mut output = panels_frame(&ctx, &mut app, Vec::new(), &mut time);
        for _ in 0..4 {
            output = panels_frame(&ctx, &mut app, Vec::new(), &mut time);
        }
        let visuals = ctx.style_of(egui::Theme::Dark).visuals.clone();
        let mut checked = 0;
        for clipped in &output.shapes {
            if let egui::epaint::Shape::Text(text) = &clipped.shape {
                let title = text.galley.text().trim();
                if !matches!(title, "Transform" | "Malla" | "Luz direccional") {
                    continue;
                }
                let section_color = text
                    .galley
                    .job
                    .sections
                    .first()
                    .map(|section| section.format.color)
                    .unwrap_or(egui::Color32::TRANSPARENT);
                // Translúcido en el formato = egui resuelve al color
                // fuerte de los visuales al pintar la etiqueta.
                let resolved = if section_color == egui::Color32::TRANSPARENT {
                    visuals.strong_text_color()
                } else {
                    section_color
                };
                let ratio = crate::theme::contrast_ratio(resolved, crate::theme::PANEL_BG);
                assert!(
                    ratio >= 4.5,
                    "la cabecera «{title}» se pinta con contraste {ratio:.2} (< 4.5): color {resolved:?} sobre el fondo"
                );
                checked += 1;
            }
        }
        assert!(
            checked >= 2,
            "deben verse Transform y Malla del Cubo (revisadas {checked})"
        );
        gn_log::assert_clean("test section_header_titles_are_painted_with_visible_contrast");
    }

    /// 4e revisión punto 1 (ruta real de UI): con valores normales,
    /// las filas del Transform y la de Color van con sus tres campos
    /// en UNA sola línea (misma min.y) a 1200x720 y en grande, y la
    /// disposición no salta mientras se arrastra un campo aunque el
    /// valor crezca mucho. Con las filas siempre apiladas de antes,
    /// las tres min.y de cada fila serían distintas.
    #[test]
    fn inspector_rows_are_inline_with_normal_values_and_do_not_flip_while_dragging() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let cube = find_cube(&app);
        let light = find_demo(&app, "Luz direccional");
        app.selection.select(Some(cube));

        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let frame_at = |events: Vec<egui::Event>, app: &mut EditorApp, w: f32, h: f32| {
            let input = egui::RawInput {
                events,
                time: Some(app.frames as f64 * 0.016 + 1.0),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(w, h),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| app.editor_panels(ui));
            output.textures_delta.clear();
            output
        };
        let same_line = |rects: &[egui::Rect]| -> bool {
            rects.len() >= 3
                && (rects[1].min.y - rects[0].min.y).abs() <= 1.0
                && (rects[2].min.y - rects[0].min.y).abs() <= 1.0
        };

        for (w, h) in [(1200.0, 720.0), (1920.0, 1080.0)] {
            for _ in 0..4 {
                frame_at(Vec::new(), &mut app, w, h);
            }
            assert_eq!(app.inspector_field_rects.len(), 9, "{w}x{h}: 9 campos");
            let inline = app.transform_row_layout == Some(RowLayout::Inline);
            for row in 0..3 {
                let row_rects = &app.inspector_field_rects[row * 3..row * 3 + 3];
                if inline {
                    assert!(
                        same_line(row_rects),
                        "{w}x{h}: la fila {row} en modo en línea debe ir en una línea: {row_rects:?}"
                    );
                }
                for axis in 0..3 {
                    let first = app.inspector_field_rects[axis];
                    assert!(
                        (row_rects[axis].min.x - first.min.x).abs() <= 1.0
                            && (row_rects[axis].width() - first.width()).abs() <= 1.0,
                        "{w}x{h}: la fila {row} del eje {axis} no comparte columna: {:?} vs {first:?}",
                        row_rects[axis]
                    );
                }
            }
        }

        // Arrastrar el X de Posición hasta que el valor sea grande:
        // la fila no cambia de disposición en ningún frame del arrastre.
        frame_at(Vec::new(), &mut app, 1200.0, 720.0);
        for _ in 0..3 {
            frame_at(Vec::new(), &mut app, 1200.0, 720.0);
        }
        let center = app.inspector_field_rects[0].center();
        let drag_mode = app.transform_row_layout;
        let modifiers = egui::Modifiers::default();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };
        frame_at(
            vec![egui::Event::PointerMoved(center)],
            &mut app,
            1200.0,
            720.0,
        );
        frame_at(vec![press(center, true)], &mut app, 1200.0, 720.0);
        for step in 1..=20 {
            frame_at(
                vec![egui::Event::PointerMoved(
                    center + egui::vec2(100.0 * step as f32, 0.0),
                )],
                &mut app,
                1200.0,
                720.0,
            );
            for axis in 0..3 {
                let first = app.inspector_field_rects[axis];
                for row in 1..3 {
                    let rect = app.inspector_field_rects[row * 3 + axis];
                    assert!(
                        (rect.min.x - first.min.x).abs() <= 1.0
                            && (rect.width() - first.width()).abs() <= 1.0,
                        "durante el arrastre (paso {step}) la columna {axis} se desalineó: {rect:?} vs {first:?}"
                    );
                }
            }
            assert_eq!(
                app.transform_row_layout, drag_mode,
                "durante el arrastre (paso {step}) el modo compartido del Transform no debe cambiar"
            );
        }
        frame_at(
            vec![press(center + egui::vec2(2000.0, 0.0), false)],
            &mut app,
            1200.0,
            720.0,
        );
        frame_at(Vec::new(), &mut app, 1200.0, 720.0);
        let panel = app.shown_panels.expect("paneles mostrados").components;
        for rect in &app.inspector_field_rects {
            assert!(
                rect.min.x >= panel.min.x + 2.0 && rect.max.x <= panel.max.x - 2.0,
                "tras soltar, el campo sigue dentro del panel: {rect:?}"
            );
        }

        // La fila de Color de la luz: el swatch y el campo de intensidad
        // comparten la primera columna (en línea a 1920x1080).
        app.selection.select(Some(light));
        for _ in 0..4 {
            frame_at(Vec::new(), &mut app, 1920.0, 1080.0);
        }
        let swatch = app
            .color_picker
            .swatch_rect
            .expect("el swatch del color se pinta");
        assert!(
            (swatch.min.x - app.light_field_rects[0].min.x).abs() <= 1.0,
            "swatch e intensidad deben compartir columna a 1920x1080: {swatch:?} vs {:?}",
            app.light_field_rects
        );
        gn_log::assert_clean(
            "test inspector_rows_are_inline_with_normal_values_and_do_not_flip_while_dragging",
        );
    }

    /// Revisión de interfaz: la disposición depende solo del ancho
    /// disponible (y de la etiqueta), nunca de los valores: un número
    /// largo no cambia el modo de la sección. Durante la interacción el
    /// modo se congela.
    #[test]
    fn decide_row_layout_ignores_values_and_is_sticky() {
        // Con etiqueta de 60 pt, MIN_FIELD_WIDTH = 44 y MAX_FIELD_WIDTH = 64
        // (la letra del eje va dentro de la caja, así que solo cuentan los
        // huecos entre campos, INSPECTOR_ROW_GAP = 4 pt):
        //   300 disponibles -> en línea: (300-60-12)/3 = 76, topado a 64
        //   200 disponibles -> etiqueta arriba: en línea 42.7 < 44,
        //                       etiqueta arriba (200-8)/3 = 64
        //   140 disponibles -> etiqueta arriba: (140-8)/3 = 44 >= 44
        //   120 disponibles -> apilado: etiqueta arriba 37.3 < 44
        let inline_width = 64.0;
        let label_above_width = (200.0 - 8.0) / 3.0;
        let (mode, field) = decide_row_layout(300.0, 60.0, None);
        assert_eq!(mode, RowLayout::Inline);
        assert!(
            (field - inline_width).abs() < 1e-4,
            "{field} vs {inline_width}"
        );
        let (mode, field) = decide_row_layout(200.0, 60.0, None);
        assert_eq!(mode, RowLayout::LabelAbove);
        assert!(
            (field - label_above_width).abs() < 1e-4,
            "{field} vs {label_above_width}"
        );
        let (mode, _field) = decide_row_layout(140.0, 60.0, None);
        assert_eq!(mode, RowLayout::LabelAbove);
        let (mode, field) = decide_row_layout(120.0, 60.0, None);
        assert_eq!(mode, RowLayout::Stacked);
        assert!((field - 120.0).abs() < 1e-4);
        // Congelado: aunque el ancho pida apilar, se mantiene el modo
        // que había al empezar la interacción.
        let (mode, field) = decide_row_layout(140.0, 60.0, Some(RowLayout::Inline));
        assert_eq!(mode, RowLayout::Inline);
        assert!((field - (140.0 - 60.0 - 12.0) / 3.0).abs() < 1e-4);
    }

    /// Revisión de interfaz: las filas X/Y/Z del Transform comparten una
    /// sola disposición y columnas (la X de Posición, Rotación y Escala en
    /// la misma x y con el mismo ancho, ídem Y y Z) a cualquier ancho de
    /// ventana; y el Transform de una luz, que solo omite Escala, cae en
    /// los MISMOS rectángulos que el de una malla al mismo tamaño, sin
    /// depender de sus valores.
    #[test]
    fn transform_rows_share_columns_at_any_width() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let cube = find_cube(&app);
        let light = find_demo(&app, "Luz direccional");
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let frame_at = |app: &mut EditorApp, w: f32, h: f32| {
            let input = egui::RawInput {
                time: Some(app.frames as f64 * 0.016 + 1.0),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(w, h),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| app.editor_panels(ui));
            output.textures_delta.clear();
        };
        for (w, h) in [(1200.0, 720.0), (1920.0, 1080.0)] {
            app.selection.select(Some(cube));
            for _ in 0..6 {
                frame_at(&mut app, w, h);
            }
            let cube_rects = app.inspector_field_rects.clone();
            assert_eq!(cube_rects.len(), 9, "{w}x{h}: 9 campos del Cubo");
            for axis in 0..3 {
                let first = cube_rects[axis];
                for row in 1..3 {
                    let rect = cube_rects[row * 3 + axis];
                    assert!(
                        (rect.min.x - first.min.x).abs() <= 1.0,
                        "{w}x{h}: el eje {axis} de la fila {row} no comparte x con la fila 0: {rect:?} vs {first:?}"
                    );
                    assert!(
                        (rect.width() - first.width()).abs() <= 1.0,
                        "{w}x{h}: el eje {axis} de la fila {row} no comparte ancho con la fila 0: {rect:?} vs {first:?}"
                    );
                }
            }
            let mode = app.transform_row_layout.expect("modo compartido guardado");
            if w >= 1920.0 {
                assert_eq!(mode, RowLayout::Inline, "{w}x{h}: cabe en línea");
            } else {
                // Estrecho: etiqueta arriba o apilado, pero nunca en línea
                // (y siempre el mismo modo para las tres filas, que es lo
                // que comprueban las alineaciones de arriba).
                assert_ne!(mode, RowLayout::Inline, "{w}x{h}: no cabe en línea");
            }
            if mode == RowLayout::Inline {
                // Las filas van una tras otra: la separación vertical
                // entre filas es el alto del campo más el espaciado, no
                // la mitad. Un campo centrado en el alto restante del
                // panel se dibuja lejos de su fila (pasó y se vio en la
                // captura).
                let row_gap = cube_rects[3].min.y - cube_rects[0].min.y;
                let expected_gap = cube_rects[0].height() + INSPECTOR_ROW_SPACING_Y;
                assert!(
                    (row_gap - expected_gap).abs() <= 1.0,
                    "{w}x{h}: las filas deben ir seguidas: hueco {row_gap} vs {expected_gap}"
                );
            }

            // La luz: mismo Transform sin la fila Escala, en los mismos
            // rectángulos que el Cubo (tamaños y posiciones idénticos).
            app.selection.select(Some(light));
            for _ in 0..6 {
                frame_at(&mut app, w, h);
            }
            let light_rects = app.inspector_field_rects.clone();
            assert_eq!(
                light_rects.len(),
                6,
                "{w}x{h}: Posición y Rotación de la luz, sin Escala"
            );
            // La sección de Luz: el swatch del color y el campo de
            // intensidad comparten la primera columna.
            let swatch = app
                .color_picker
                .swatch_rect
                .expect("el swatch del color se pinta");
            let intensity_rect = app.light_field_rects[0];
            assert!(
                (swatch.min.x - intensity_rect.min.x).abs() <= 1.0,
                "{w}x{h}: el swatch y la intensidad no comparten columna: {swatch:?} vs {intensity_rect:?}"
            );
            for axis in 0..3 {
                for (row, cube_rect, light_rect) in [
                    (0, cube_rects[axis], light_rects[axis]),
                    (1, cube_rects[3 + axis], light_rects[3 + axis]),
                ] {
                    for (what, cube_value, light_value) in [
                        ("x", cube_rect.min.x, light_rect.min.x),
                        ("y", cube_rect.min.y, light_rect.min.y),
                        ("ancho", cube_rect.width(), light_rect.width()),
                        ("alto", cube_rect.height(), light_rect.height()),
                    ] {
                        assert!(
                            (cube_value - light_value).abs() <= 1.0,
                            "{w}x{h}: la fila {row} del eje {axis} de la luz no comparte {what} con la malla: {cube_value} vs {light_value}"
                        );
                    }
                }
            }
        }
        gn_log::assert_clean("test transform_rows_share_columns_at_any_width");
    }

    // ── 5h: crear y eliminar desde la Jerarquía ─────────────────────

    /// Centro en pantalla de un texto pintado en la salida de egui.
    /// La ÚLTIMA coincidencia: el popup del menú se pinta tras las
    /// filas, y nombres como «Cubo» también aparecen como etiqueta
    /// de fila.
    fn text_center(output: &egui::FullOutput, text: &str) -> Option<egui::Pos2> {
        output
            .shapes
            .iter()
            .rev()
            .filter_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Text(shape) if shape.galley.text().trim() == text => {
                    Some(shape.pos + shape.galley.size() / 2.0)
                }
                _ => None,
            })
            .next()
    }

    /// Click derecho completo en `pos` sobre los paneles y un frame
    /// de asentamiento: devuelve la salida con el menú ya pintado.
    fn open_context_menu(
        ctx: &egui::Context,
        app: &mut EditorApp,
        time: &mut f64,
        pos: egui::Pos2,
    ) -> egui::FullOutput {
        let modifiers = egui::Modifiers::default();
        panels_frame(ctx, app, vec![egui::Event::PointerMoved(pos)], time);
        panels_frame(
            ctx,
            app,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Secondary,
                pressed: true,
                modifiers,
            }],
            time,
        );
        panels_frame(
            ctx,
            app,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Secondary,
                pressed: false,
                modifiers,
            }],
            time,
        );
        panels_frame(ctx, app, Vec::new(), time)
    }

    /// Pulsa y suelta sobre el ítem de menú con ese texto.
    fn click_menu_item(
        ctx: &egui::Context,
        app: &mut EditorApp,
        time: &mut f64,
        menu_output: &egui::FullOutput,
        text: &str,
    ) {
        let center = text_center(menu_output, text)
            .unwrap_or_else(|| panic!("el menú debe mostrar «{text}»"));
        let modifiers = egui::Modifiers::default();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };
        panels_frame(ctx, app, vec![egui::Event::PointerMoved(center)], time);
        panels_frame(ctx, app, vec![press(center, true)], time);
        panels_frame(ctx, app, vec![press(center, false)], time);
        panels_frame(ctx, app, Vec::new(), time);
    }

    /// Punto del espacio vacío de la Jerarquía (bajo las filas).
    fn hierarchy_empty_point(app: &EditorApp) -> egui::Pos2 {
        let rect = app.shown_panels.expect("paneles mostrados").hierarchy;
        egui::pos2(rect.center().x, rect.bottom() - 24.0)
    }

    /// 5h (ruta real de UI): cada tipo creable desde el menú aparece
    /// en (0, 0.5, 0) sin rotación ni escala, seleccionado con
    /// Mover y con su fila en la Jerarquía; deshacer lo quita y
    /// rehacer lo devuelve con la foto exacta.
    #[test]
    fn creating_each_kind_from_the_hierarchy_menu() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut time = 0.0;
        for _ in 0..4 {
            panels_frame(&ctx, &mut app, Vec::new(), &mut time);
        }
        for (text, expected_name) in [
            ("Cubo", "Cubo"),
            ("Esfera", "Esfera"),
            ("Cápsula", "Cápsula"),
            ("Plano", "Plano 2"),
        ] {
            let empty_point = hierarchy_empty_point(&app);
            let out = open_context_menu(&ctx, &mut app, &mut time, empty_point);
            click_menu_item(&ctx, &mut app, &mut time, &out, text);
            let entity = app
                .world
                .entities()
                .into_iter()
                .find(|entity| app.world.name_of(*entity).as_deref() == Some(expected_name))
                .unwrap_or_else(|| panic!("debe existir «{expected_name}»"));
            let transform = app.world.transform_of(entity).expect("transform");
            assert_eq!(
                transform.translation,
                gn_math::Vec3::new(0.0, 0.5, 0.0),
                "{text}: nace en (0, 0.5, 0)"
            );
            assert_eq!(transform.rotation, gn_math::Quat::IDENTITY);
            let expected_scale = if text == "Plano" {
                gn_math::Vec3::new(10.0, 0.2, 10.0)
            } else {
                gn_math::Vec3::ONE
            };
            assert_eq!(transform.scale, expected_scale, "{text}: escala");
            assert!(
                app.world.mesh_renderer_of(entity).is_some(),
                "{text}: con malla"
            );
            assert_eq!(
                app.selection.selected(),
                Some(entity),
                "{text}: queda seleccionado"
            );
            assert_eq!(app.tool, crate::gizmo::GizmoTool::Move, "{text}: con Mover");
            assert!(
                app.hierarchy_layout.iter().any(|row| row.entity == entity),
                "{text}: su fila aparece en la Jerarquía"
            );
            panels_frame(
                &ctx,
                &mut app,
                history_key_events(egui::Key::Z, false),
                &mut time,
            );
            assert!(
                !app.world.contains(entity),
                "{text}: deshacer la creación lo quita"
            );
            panels_frame(
                &ctx,
                &mut app,
                history_key_events(egui::Key::Y, false),
                &mut time,
            );
            assert!(
                app.world
                    .entities()
                    .iter()
                    .any(|e| app.world.name_of(*e).as_deref() == Some(expected_name)),
                "{text}: rehacer lo devuelve"
            );
            panels_frame(
                &ctx,
                &mut app,
                history_key_events(egui::Key::Z, false),
                &mut time,
            );
        }
        gn_log::assert_clean("test creating_each_kind_from_the_hierarchy_menu");
    }

    /// 5h (ruta real de UI): con 8 luces el ítem «Luz direccional»
    /// del menú está deshabilitado (click sin efecto); al borrar una
    /// vuelve a crear; sin ninguna luz la imagen va sin iluminar.
    #[test]
    fn light_menu_item_disables_at_eight_lights_and_scene_goes_unlit_without_any() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut time = 0.0;
        for _ in 0..4 {
            panels_frame(&ctx, &mut app, Vec::new(), &mut time);
        }
        for _ in 0..7 {
            let empty_point = hierarchy_empty_point(&app);
            let out = open_context_menu(&ctx, &mut app, &mut time, empty_point);
            click_menu_item(&ctx, &mut app, &mut time, &out, "Luz direccional");
        }
        assert_eq!(
            app.world.directional_lights().len(),
            8,
            "ocho luces creadas"
        );
        let empty_point = hierarchy_empty_point(&app);
        let out = open_context_menu(&ctx, &mut app, &mut time, empty_point);
        click_menu_item(&ctx, &mut app, &mut time, &out, "Luz direccional");
        assert_eq!(
            app.world.directional_lights().len(),
            8,
            "con 8 el ítem está deshabilitado: no crea la novena"
        );

        let lit = render_with_world_light(&mut app, 800, 600);
        for entity in app.world.entities() {
            if app.world.directional_light_of(entity).is_some() {
                let copied = entity;
                app.execute_delete_entity(copied);
            }
        }
        assert!(app.world.directional_lights().is_empty(), "sin ninguna luz");
        let unlit = render_with_world_light(&mut app, 800, 600);
        let differing = lit
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .zip(unlit.rgba.as_chunks::<4>().0.iter())
            .filter(|(a, b)| a != b)
            .count();
        assert!(
            differing > 1000,
            "sin luces la escena se ve sin iluminar ({differing} píxeles distintos)"
        );
        gn_log::assert_clean(
            "test light_menu_item_disables_at_eight_lights_and_scene_goes_unlit_without_any",
        );
    }

    /// 5h (ruta real de UI): secuencia mover → eliminar el padre →
    /// deshacer el borrado → deshacer el movimiento, con la hija
    /// recreada bajo su misma clave estable y su transform exacto.
    #[test]
    fn move_delete_undo_delete_undo_move_sequence() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app = EditorApp::new_with_flags(
            I18n::spanish(),
            EditorFlags {
                demo_hierarchy: true,
                ..Default::default()
            },
        )
        .expect("editor con demo jerárquica");
        let find_named = |app: &EditorApp, name: &str| {
            app.world
                .entities()
                .into_iter()
                .find(|entity| app.world.name_of(*entity).as_deref() == Some(name))
        };
        let padre = find_named(&app, "Padre").expect("padre demo");
        let hijo = find_named(&app, "Hijo").expect("hijo demo");
        let hijo_id = app.stable_id_for(hijo);
        let hijo_original = app.world.transform_of(hijo).expect("local del hijo");
        app.selection.select(Some(hijo));

        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut time = 0.0;
        for _ in 0..4 {
            panels_frame(&ctx, &mut app, Vec::new(), &mut time);
        }
        // Mover: arrastrar el campo X de Posición del hijo.
        let center = app.inspector_field_rects[0].center();
        let modifiers = egui::Modifiers::default();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };
        panels_frame(
            &ctx,
            &mut app,
            vec![egui::Event::PointerMoved(center)],
            &mut time,
        );
        panels_frame(&ctx, &mut app, vec![press(center, true)], &mut time);
        for step in 1..=4 {
            panels_frame(
                &ctx,
                &mut app,
                vec![egui::Event::PointerMoved(
                    center + egui::vec2(10.0 * step as f32, 0.0),
                )],
                &mut time,
            );
        }
        panels_frame(
            &ctx,
            &mut app,
            vec![press(center + egui::vec2(40.0, 0.0), false)],
            &mut time,
        );
        panels_frame(&ctx, &mut app, Vec::new(), &mut time);
        let hijo_moved = app.world.transform_of(hijo).expect("hijo movido");
        assert_ne!(hijo_moved, hijo_original, "el arrastre movió al hijo");

        // Eliminar el padre desde su fila (menú contextual).
        let padre_row = app
            .hierarchy_layout
            .iter()
            .find(|row| row.entity == padre)
            .expect("fila del padre")
            .rect
            .center();
        let out = open_context_menu(&ctx, &mut app, &mut time, padre_row);
        click_menu_item(&ctx, &mut app, &mut time, &out, "Eliminar");
        assert!(find_named(&app, "Padre").is_none(), "el padre ya no está");
        assert!(
            find_named(&app, "Hijo").is_none(),
            "el hijo cayó con el padre"
        );
        assert_eq!(
            app.selection.selected(),
            None,
            "la selección no queda en el vacío"
        );
        assert_eq!(
            app.registry.resolve(hijo_id),
            None,
            "su clave está retirada"
        );

        // Deshacer el borrado: la hija vuelve movida y bajo el padre,
        // respondiendo a su clave estable de antes del borrado.
        panels_frame(
            &ctx,
            &mut app,
            history_key_events(egui::Key::Z, false),
            &mut time,
        );
        let padre2 = find_named(&app, "Padre").expect("padre recreado");
        let hijo2 = find_named(&app, "Hijo").expect("hijo recreado");
        assert_eq!(
            app.registry.resolve(hijo_id),
            Some(hijo2),
            "misma clave estable"
        );
        assert_eq!(
            app.world.transform_of(hijo2),
            Some(hijo_moved),
            "vuelve movida"
        );
        assert_eq!(app.world.parent_of(hijo2), Some(padre2), "mismo padre");
        assert_eq!(app.world.children(padre2).len(), 2, "los dos hijos");

        // Deshacer el movimiento: la local vuelve exacta a la original.
        panels_frame(
            &ctx,
            &mut app,
            history_key_events(egui::Key::Z, false),
            &mut time,
        );
        assert_eq!(
            app.world.transform_of(hijo2),
            Some(hijo_original),
            "deshacer el movimiento funciona sobre la recreada"
        );
        gn_log::assert_clean("test move_delete_undo_delete_undo_move_sequence");
    }

    /// 5h (ruta real de UI): la imagen del Viewport cambia al crear
    /// y vuelve a ser la misma, píxel a píxel, al deshacer.
    #[test]
    fn viewport_image_changes_on_create_and_returns_on_undo() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let before = render_with_world_light(&mut app, 800, 600);
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut time = 0.0;
        for _ in 0..3 {
            panels_frame(&ctx, &mut app, Vec::new(), &mut time);
        }
        let empty_point = hierarchy_empty_point(&app);
        let out = open_context_menu(&ctx, &mut app, &mut time, empty_point);
        // El Plano (2x2 a media altura del cubo) sí se ve: la esfera
        // nace inscrita en el cubo demo y quedaría oculta dentro.
        click_menu_item(&ctx, &mut app, &mut time, &out, "Plano");
        let created = render_with_world_light(&mut app, 800, 600);
        let differing = before
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .zip(created.rgba.as_chunks::<4>().0.iter())
            .filter(|(a, b)| a != b)
            .count();
        assert!(
            differing > 50,
            "crear cambia la imagen ({differing} píxeles)"
        );

        panels_frame(
            &ctx,
            &mut app,
            history_key_events(egui::Key::Z, false),
            &mut time,
        );
        let restored = render_with_world_light(&mut app, 800, 600);
        assert_eq!(
            restored.rgba, before.rgba,
            "deshacer la creación devuelve la imagen exacta"
        );
        gn_log::assert_clean("test viewport_image_changes_on_create_and_returns_on_undo");
    }

    /// 5h: 100 ciclos crear/eliminar vuelven a la línea base de
    /// entidades, registro, ítems de dibujo y bytes del allocator
    /// (la malla de esfera se sube una vez y se comparte; borrar no
    /// la libera mientras el editor la guarda).
    #[test]
    fn create_delete_cycles_return_memory_to_baseline() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        // Calentamiento: sube la esfera una vez (la línea base ya la
        // incluye, igual que las recargas de gn-app miden tras cargar).
        let warmup = app
            .execute_create_kind(CreateKind::Sphere)
            .expect("esfera de calentamiento");
        app.execute_delete_entity(warmup);
        let sphere_key = app.sphere_mesh_handle.as_ref().map(|handle| handle.key());
        let baseline = (
            app.world.len(),
            app.registry.len(),
            app.draw_items.len(),
            app.renderer.as_ref().expect("renderer").allocated_bytes(),
            app.renderer
                .as_ref()
                .expect("renderer")
                .allocated_shadow_maps(),
        );
        for _ in 0..100 {
            let entity = app
                .execute_create_kind(CreateKind::Sphere)
                .expect("cada ciclo crea");
            app.execute_delete_entity(entity);
        }
        assert_eq!(app.world.len(), baseline.0, "entidades a la línea base");
        assert_eq!(app.registry.len(), baseline.1, "registro a la línea base");
        assert_eq!(app.draw_items.len(), baseline.2, "ítems a la línea base");
        assert_eq!(
            app.renderer.as_ref().expect("renderer").allocated_bytes(),
            baseline.3,
            "bytes del allocator a la línea base"
        );
        assert_eq!(
            app.renderer
                .as_ref()
                .expect("renderer")
                .allocated_shadow_maps(),
            baseline.4,
            "mapas de sombra a la línea base"
        );
        assert_eq!(
            app.sphere_mesh_handle.as_ref().map(|handle| handle.key()),
            sphere_key,
            "la misma malla de esfera compartida tras 100 ciclos"
        );
        gn_log::assert_clean("test create_delete_cycles_return_memory_to_baseline");
    }

    /// 5h: `--demo-hierarchy` añade Padre con dos hijos; sin el flag
    /// la demo no los trae (la escena por defecto no cambia).
    #[test]
    fn demo_hierarchy_flag_adds_a_parent_with_two_children() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let app = EditorApp::new_with_flags(
            I18n::spanish(),
            EditorFlags {
                demo_hierarchy: true,
                ..Default::default()
            },
        )
        .expect("editor con demo jerárquica");
        let padre = app
            .world
            .entities()
            .into_iter()
            .find(|entity| app.world.name_of(*entity).as_deref() == Some("Padre"))
            .expect("el padre demo");
        let children = app.world.children(padre);
        assert_eq!(children.len(), 2, "dos hijos: {children:?}");
        let names: Vec<String> = children
            .iter()
            .map(|child| app.world.name_of(*child).unwrap_or_default())
            .collect();
        assert_eq!(names, vec!["Hijo".to_string(), "Hijo 2".to_string()]);

        let app = EditorApp::new(I18n::spanish(), None).expect("editor por defecto");
        assert!(
            app.world
                .entities()
                .iter()
                .all(|entity| app.world.name_of(*entity).as_deref() != Some("Padre")),
            "sin flag no hay padre demo"
        );
        gn_log::assert_clean("test demo_hierarchy_flag_adds_a_parent_with_two_children");
    }

    /// 5h cobertura (ruta real de UI): una entidad creada desde el
    /// menú se selecciona clicando sobre ella en el Viewport y su
    /// contorno se pinta; tras eliminarla el mismo click ya no la
    /// selecciona (cae al Plano) y no queda contorno suyo; tras
    /// deshacer vuelve a ser clicable con contorno, y tras rehacer
    /// desaparece otra vez.
    #[test]
    fn created_entity_is_pickable_and_its_outline_follows_delete_and_undo() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let cube = find_cube(&app);
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut time = 0.0;
        for _ in 0..4 {
            panels_frame(&ctx, &mut app, Vec::new(), &mut time);
        }
        // Crear la esfera desde el menú y moverla fuera del cubo con
        // el campo X del Inspector (arrastres hasta verla a x >= 2.5).
        let empty_point = hierarchy_empty_point(&app);
        let out = open_context_menu(&ctx, &mut app, &mut time, empty_point);
        click_menu_item(&ctx, &mut app, &mut time, &out, "Esfera");
        let sphere = app
            .world
            .entities()
            .into_iter()
            .find(|entity| app.world.name_of(*entity).as_deref() == Some("Esfera"))
            .expect("la esfera creada");
        let modifiers = egui::Modifiers::default();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };
        for _ in 0..6 {
            let x = crate::inspector::position_of(&app.world, sphere).expect("posición")[0];
            if x >= 2.5 {
                break;
            }
            let center = app.inspector_field_rects[0].center();
            panels_frame(
                &ctx,
                &mut app,
                vec![egui::Event::PointerMoved(center)],
                &mut time,
            );
            panels_frame(&ctx, &mut app, vec![press(center, true)], &mut time);
            for step in 1..=4 {
                panels_frame(
                    &ctx,
                    &mut app,
                    vec![egui::Event::PointerMoved(
                        center + egui::vec2(10.0 * step as f32, 0.0),
                    )],
                    &mut time,
                );
            }
            panels_frame(
                &ctx,
                &mut app,
                vec![press(center + egui::vec2(40.0, 0.0), false)],
                &mut time,
            );
            panels_frame(&ctx, &mut app, Vec::new(), &mut time);
        }
        let sphere_x = crate::inspector::position_of(&app.world, sphere).expect("posición")[0];
        assert!(
            sphere_x >= 2.5,
            "la esfera quedó fuera del cubo: x={sphere_x}"
        );

        // Contexto propio para el Viewport: compartir el de los
        // paneles mezclaría dos relojes y egui aborta al retroceder.
        let ctx_viewport = egui::Context::default();
        let mut vtime = 0.0;
        let mut vframe = |events: Vec<egui::Event>, app: &mut EditorApp| {
            vtime += 0.016;
            viewport_frame(&ctx_viewport, app, events, vtime)
        };
        for _ in 0..4 {
            vframe(Vec::new(), &mut app);
        }
        let click_point = |app: &EditorApp, entity: gn_scene::Entity| {
            let rect = app.viewport_rect.expect("rect del Viewport");
            let view = app.gizmo_view(rect);
            let origin =
                crate::inspector::global_position_of(&app.world, entity).expect("origen visible");
            let point = view.project(origin).expect("delante de la cámara");
            egui::pos2(point.x, point.y)
        };
        // Píxeles blancos de contorno en un render con la selección actual.
        let outline_pixels = |app: &mut EditorApp| -> usize {
            let renderer = app.renderer.as_mut().expect("renderer creado");
            let lights = directional_lights_for_renderer(&app.world);
            renderer.set_lights(&lights, 0.15);
            let items = crate::selection::pick_items(&app.world);
            let Some(spec) = crate::outline::outline_spec(&app.world, app.selection, &items) else {
                return 0;
            };
            let image = renderer
                .render_offscreen_with_outline(320, 240, &app.camera, &app.draw_items, Some(spec))
                .expect("render con contorno");
            image
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|pixel| **pixel == crate::outline::OUTLINE_RGBA)
                .count()
        };

        // Click sobre la esfera: se selecciona a ella (no al cubo ni al plano).
        app.selection.select(Some(cube));
        let pos = click_point(&app, sphere);
        vframe(vec![egui::Event::PointerMoved(pos)], &mut app);
        vframe(vec![press(pos, true)], &mut app);
        vframe(vec![press(pos, false)], &mut app);
        assert_eq!(
            app.selection.selected(),
            Some(sphere),
            "la creada se selecciona clicando en ella"
        );
        assert!(
            outline_pixels(&mut app) > 20,
            "su contorno se pinta con ella seleccionada"
        );

        // Eliminarla desde su fila: sin selección y sin contorno; el
        // click donde estaba cae al Plano, no a ella.
        for _ in 0..3 {
            panels_frame(&ctx, &mut app, Vec::new(), &mut time);
        }
        let row = app
            .hierarchy_layout
            .iter()
            .find(|row| row.entity == sphere)
            .expect("fila de la esfera")
            .rect
            .center();
        let out = open_context_menu(&ctx, &mut app, &mut time, row);
        click_menu_item(&ctx, &mut app, &mut time, &out, "Eliminar");
        assert!(!app.world.contains(sphere), "la esfera ya no existe");
        assert_eq!(app.selection.selected(), None, "sin selección fantasma");
        assert_eq!(outline_pixels(&mut app), 0, "sin contorno tras borrar");
        for _ in 0..3 {
            vframe(Vec::new(), &mut app);
        }
        vframe(vec![egui::Event::PointerMoved(pos)], &mut app);
        vframe(vec![press(pos, true)], &mut app);
        vframe(vec![press(pos, false)], &mut app);
        // El rayo donde estaba la esfera sale del plano (x > 5): no
        // recoge nada, y desde luego no a ella.
        assert_eq!(
            app.selection.selected(),
            None,
            "tras borrar, el click donde estaba no la selecciona a ella"
        );

        // Deshacer: vuelve clicable y con contorno. Rehacer: fuera otra vez.
        panels_frame(
            &ctx,
            &mut app,
            history_key_events(egui::Key::Z, false),
            &mut time,
        );
        let sphere2 = app
            .world
            .entities()
            .into_iter()
            .find(|entity| app.world.name_of(*entity).as_deref() == Some("Esfera"))
            .expect("la esfera recreada");
        for _ in 0..3 {
            vframe(Vec::new(), &mut app);
        }
        let pos2 = click_point(&app, sphere2);
        vframe(vec![egui::Event::PointerMoved(pos2)], &mut app);
        vframe(vec![press(pos2, true)], &mut app);
        vframe(vec![press(pos2, false)], &mut app);
        assert_eq!(
            app.selection.selected(),
            Some(sphere2),
            "tras deshacer el borrado vuelve a ser clicable"
        );
        assert!(outline_pixels(&mut app) > 20, "y su contorno vuelve");

        panels_frame(
            &ctx,
            &mut app,
            history_key_events(egui::Key::Y, false),
            &mut time,
        );
        assert!(
            !app.world.contains(sphere2),
            "rehacer el borrado la quita otra vez"
        );
        for _ in 0..3 {
            vframe(Vec::new(), &mut app);
        }
        vframe(vec![egui::Event::PointerMoved(pos2)], &mut app);
        vframe(vec![press(pos2, true)], &mut app);
        vframe(vec![press(pos2, false)], &mut app);
        assert_eq!(
            app.selection.selected(),
            None,
            "tras rehacer, el click donde estaba vuelve a no encontrarla"
        );
        gn_log::assert_clean(
            "test created_entity_is_pickable_and_its_outline_follows_delete_and_undo",
        );
    }

    /// 5h cobertura (ruta real de UI): con dos luces con sombra, la
    /// esfera creada y apoyada sobre el Plano deja su sombra en la
    /// imagen del Viewport; al eliminarla la imagen vuelve EXACTA a
    /// la anterior a crearla (sin sombra vieja de la caché), al
    /// deshacer la sombra vuelve igual y al rehacer desaparece.
    #[test]
    fn created_sphere_shadow_follows_create_delete_undo_and_redo() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app = EditorApp::new_with_flags(
            I18n::spanish(),
            EditorFlags {
                second_light: true,
                ..Default::default()
            },
        )
        .expect("editor con dos luces");
        assert_eq!(app.world.directional_lights().len(), 2);
        let before = render_with_world_light(&mut app, 800, 600);
        let _ = render_with_world_light(&mut app, 800, 600);

        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut time = 0.0;
        for _ in 0..3 {
            panels_frame(&ctx, &mut app, Vec::new(), &mut time);
        }
        let empty_point = hierarchy_empty_point(&app);
        let out = open_context_menu(&ctx, &mut app, &mut time, empty_point);
        click_menu_item(&ctx, &mut app, &mut time, &out, "Esfera");
        let sphere = app
            .world
            .entities()
            .into_iter()
            .find(|entity| app.world.name_of(*entity).as_deref() == Some("Esfera"))
            .expect("la esfera creada");
        // Apoyarla sobre el plano y apartarla del cubo a x >= 2.5
        // arrastrando el campo X (la crea en (0, 0.5, 0): ya apoyada).
        let modifiers = egui::Modifiers::default();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };
        for _ in 0..6 {
            let x = crate::inspector::position_of(&app.world, sphere).expect("posición")[0];
            if x >= 2.5 {
                break;
            }
            let center = app.inspector_field_rects[0].center();
            panels_frame(
                &ctx,
                &mut app,
                vec![egui::Event::PointerMoved(center)],
                &mut time,
            );
            panels_frame(&ctx, &mut app, vec![press(center, true)], &mut time);
            for step in 1..=4 {
                panels_frame(
                    &ctx,
                    &mut app,
                    vec![egui::Event::PointerMoved(
                        center + egui::vec2(10.0 * step as f32, 0.0),
                    )],
                    &mut time,
                );
            }
            panels_frame(
                &ctx,
                &mut app,
                vec![press(center + egui::vec2(40.0, 0.0), false)],
                &mut time,
            );
            panels_frame(&ctx, &mut app, Vec::new(), &mut time);
        }
        let with_sphere = render_with_world_light(&mut app, 800, 600);
        let _ = render_with_world_light(&mut app, 800, 600);
        let differing = before
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .zip(with_sphere.rgba.as_chunks::<4>().0.iter())
            .filter(|(a, b)| a != b)
            .count();
        assert!(
            differing > 100,
            "la esfera y su sombra cambian la imagen ({differing} píxeles)"
        );

        // Eliminar (desde su fila): ni rastro de ella ni de su sombra.
        let row = app
            .hierarchy_layout
            .iter()
            .find(|row| row.entity == sphere)
            .expect("fila de la esfera")
            .rect
            .center();
        let out = open_context_menu(&ctx, &mut app, &mut time, row);
        click_menu_item(&ctx, &mut app, &mut time, &out, "Eliminar");
        let deleted = render_with_world_light(&mut app, 800, 600);
        assert_eq!(
            deleted.rgba, before.rgba,
            "tras borrar, la imagen es la anterior exacta (sin sombra vieja)"
        );

        // Deshacer: la esfera y su sombra vuelven iguales.
        panels_frame(
            &ctx,
            &mut app,
            history_key_events(egui::Key::Z, false),
            &mut time,
        );
        let restored = render_with_world_light(&mut app, 800, 600);
        assert_eq!(
            restored.rgba, with_sphere.rgba,
            "deshacer el borrado devuelve la sombra exacta de las dos luces"
        );

        // Rehacer: desaparece también la sombra.
        panels_frame(
            &ctx,
            &mut app,
            history_key_events(egui::Key::Y, false),
            &mut time,
        );
        let gone = render_with_world_light(&mut app, 800, 600);
        assert_eq!(
            gone.rgba, before.rgba,
            "rehacer el borrado quita esfera y sombra otra vez"
        );
        gn_log::assert_clean("test created_sphere_shadow_follows_create_delete_undo_and_redo");
    }
    /// PNG de 1x1 blanco válido (sin dependencias en el test).
    const MINI_PNG: [u8; 70] = [
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f,
        0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0xda, 0x63, 0x64,
        0xf8, 0xcf, 0x50, 0x0f, 0x00, 0x03, 0x86, 0x01, 0x80, 0x5a, 0x34, 0x7d, 0x6b, 0x00, 0x00,
        0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];

    /// Asignar una imagen al componente Texture sube el material una vez,
    /// la caché lo comparte y se deshace completo.
    #[test]
    fn assigning_an_image_texture_uses_the_cache_and_is_undoable() {
        let dir = temp_project_dir("texture_assign");
        crate::project::Project::create(&dir, "Demo").expect("crear proyecto");
        std::fs::create_dir_all(dir.join("assets/textures")).expect("carpeta");
        std::fs::write(dir.join("assets/textures/madera.png"), MINI_PNG).expect("imagen");
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        app.open_project_from(&dir).expect("abrir proyecto");
        let cube = find_demo(&app, app.i18n.t(TextKey::DemoCube));
        app.apply_component_change(cube, crate::inspector::ComponentKind::Texture, true)
            .expect("añadir Texture");
        assert_eq!(
            app.world.texture_source_of(cube),
            Some(gn_scene::TextureSource::Unassigned)
        );

        let source = gn_scene::TextureSource::Image("assets/textures/madera.png".into());
        assert!(
            app.apply_texture_source_change(cube, source.clone())
                .expect("asignar textura")
        );
        assert_eq!(app.world.texture_source_of(cube), Some(source));
        assert_eq!(app.texture_cache.len(), 1, "una sola entrada en la caché");

        // Cambiar la malla conserva la textura y su material.
        let textured = app
            .world
            .mesh_renderer_of(cube)
            .expect("malla del cubo")
            .material;
        assert!(
            app.apply_mesh_source_change(cube, gn_scene::MeshSource::Plane)
                .expect("cambiar malla")
        );
        assert_eq!(
            app.world.texture_source_of(cube),
            Some(gn_scene::TextureSource::Image(
                "assets/textures/madera.png".into()
            ))
        );
        assert_eq!(
            app.world.mesh_renderer_of(cube).map(|mesh| mesh.material),
            Some(textured),
            "el material de la textura se conserva"
        );

        // Otra entidad con la misma imagen comparte el material de VRAM.
        let sphere = app.execute_create_kind(CreateKind::Sphere).expect("esfera");
        app.apply_component_change(sphere, crate::inspector::ComponentKind::Texture, true)
            .expect("añadir Texture a la esfera");
        assert!(
            app.apply_texture_source_change(
                sphere,
                gn_scene::TextureSource::Image("assets/textures/madera.png".into())
            )
            .expect("asignar la misma textura")
        );
        assert_eq!(app.texture_cache.len(), 1, "la segunda usa la caché");
        assert_eq!(
            app.world.mesh_renderer_of(sphere).map(|mesh| mesh.material),
            app.world.mesh_renderer_of(cube).map(|mesh| mesh.material),
            "mismo material en VRAM"
        );

        // Deshacer: la textura de la esfera y el alta de su componente.
        app.history
            .undo(&mut app.world, &mut app.registry)
            .expect("deshacer textura");
        app.history
            .undo(&mut app.world, &mut app.registry)
            .expect("deshacer alta");
        assert_eq!(app.world.texture_source_of(sphere), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Un modelo sin textura embebida deja el aviso i18n y no cambia nada.
    #[test]
    fn assigning_a_model_without_texture_shows_a_notice_and_changes_nothing() {
        let dir = temp_project_dir("texture_model_none");
        crate::project::Project::create(&dir, "Demo").expect("crear proyecto");
        std::fs::create_dir_all(dir.join("assets/models")).expect("carpeta");
        std::fs::write(dir.join("assets/models/tri.gltf"), TRIANGLE_GLTF).expect("modelo");
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        app.open_project_from(&dir).expect("abrir proyecto");
        let cube = find_demo(&app, app.i18n.t(TextKey::DemoCube));
        app.apply_component_change(cube, crate::inspector::ComponentKind::Texture, true)
            .expect("añadir Texture");
        let before = app.world.texture_source_of(cube);

        assert!(
            !app.apply_texture_source_change(
                cube,
                gn_scene::TextureSource::Model("assets/models/tri.gltf".into())
            )
            .expect("no rompe")
        );
        assert_eq!(
            app.world.texture_source_of(cube),
            before,
            "la fuente no cambia"
        );
        let notice = app.texture_notice.clone().expect("hay aviso en la UI");
        assert!(
            notice.contains("El modelo no tiene textura embebida"),
            "{notice}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Quitar el componente Mesh se lleva consigo la Texture.
    #[test]
    fn removing_mesh_removes_texture_too() {
        let dir = temp_project_dir("texture_with_mesh");
        crate::project::Project::create(&dir, "Demo").expect("crear proyecto");
        std::fs::create_dir_all(dir.join("assets/textures")).expect("carpeta");
        std::fs::write(dir.join("assets/textures/madera.png"), MINI_PNG).expect("imagen");
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        app.open_project_from(&dir).expect("abrir proyecto");
        let cube = find_demo(&app, app.i18n.t(TextKey::DemoCube));
        app.apply_component_change(cube, crate::inspector::ComponentKind::Texture, true)
            .expect("añadir Texture");
        app.apply_texture_source_change(
            cube,
            gn_scene::TextureSource::Image("assets/textures/madera.png".into()),
        )
        .expect("asignar");
        app.apply_component_change(cube, crate::inspector::ComponentKind::Mesh, false)
            .expect("quitar Mesh");
        assert_eq!(
            app.world.texture_source_of(cube),
            None,
            "la textura cae con la malla"
        );
        assert_eq!(app.world.mesh_renderer_of(cube), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
    /// Crear una Cámara desde la Jerarquía nace con Transform y Camera,
    /// sin malla ni luz, y es deshacible.
    #[test]
    fn creating_a_camera_adds_transform_and_camera_component() {
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        let entity = app
            .execute_create_kind(CreateKind::Camera)
            .expect("crear cámara");
        assert!(app.world.transform_of(entity).is_some(), "con Transform");
        assert!(app.world.camera_of(entity).is_some(), "con Camera");
        assert_eq!(app.world.mesh_renderer_of(entity), None);
        assert_eq!(app.world.directional_light_of(entity), None);
        app.history
            .undo(&mut app.world, &mut app.registry)
            .expect("deshacer");
        assert!(!app.world.contains(entity));
        app.history
            .redo(&mut app.world, &mut app.registry)
            .expect("rehacer");
    }

    /// Añadir y quitar el componente Camera desde el Inspector es un
    /// comando deshacible.
    #[test]
    fn camera_component_add_and_remove_are_undoable() {
        use crate::inspector::ComponentKind;
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        let empty = app.execute_create_kind(CreateKind::Empty).expect("vacía");
        assert!(
            app.apply_component_change(empty, ComponentKind::Camera, true)
                .expect("añadir cámara")
        );
        assert!(app.world.camera_of(empty).is_some());
        assert!(
            app.apply_component_change(empty, ComponentKind::Camera, false)
                .expect("quitar cámara")
        );
        assert!(app.world.camera_of(empty).is_none());
        app.history
            .undo(&mut app.world, &mut app.registry)
            .expect("deshacer quitar");
        assert!(app.world.camera_of(empty).is_some());
        app.history
            .undo(&mut app.world, &mut app.registry)
            .expect("deshacer añadir");
        assert!(app.world.camera_of(empty).is_none());
    }

    /// Editar una propiedad de la cámara pasa por el historial.
    #[test]
    fn camera_property_edits_go_through_history() {
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        let entity = app.execute_create_kind(CreateKind::Camera).expect("cámara");
        let before = app.world.camera_of(entity).expect("cámara");
        let after = gn_scene::CameraComponent {
            projection: gn_scene::CameraProjection::Orthographic { size: 25.0 },
            is_main: true,
            ..before
        };
        assert!(app.apply_camera_change(entity, after).expect("editar"));
        assert_eq!(app.world.camera_of(entity), Some(after));
        app.history
            .undo(&mut app.world, &mut app.registry)
            .expect("deshacer");
        assert_eq!(app.world.camera_of(entity), Some(before));
    }
    /// La pestaña Cámara renderiza con la cámara principal de la escena
    /// por defecto y muestra el aviso cuando la escena no tiene ninguna.
    #[test]
    fn camera_tab_shows_the_message_or_renders_the_active_camera() {
        gn_log::init();
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        let ctx = egui::Context::default();
        let mut time = 0.0f64;
        let mut frame = |app: &mut EditorApp| {
            time += 0.016;
            let input = egui::RawInput {
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200.0, 720.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| app.editor_panels(ui));
            output.textures_delta.clear();
            output_texts(&output)
        };
        app.central_tab = CentralTab::Camera;
        let renders = app.viewport_renders;
        let _ = frame(&mut app);
        assert!(
            app.viewport_renders > renders,
            "la cámara principal por defecto renderiza su vista"
        );

        // Sin cámara en la escena vuelve el aviso.
        let camera = app.world.active_camera().expect("cámara por defecto");
        app.execute_delete_entity(camera);
        let texts = frame(&mut app);
        assert!(
            texts
                .iter()
                .any(|text| text == "No hay ninguna cámara activa en la escena"),
            "{texts:?}"
        );
    }
    /// El contorno de colisiones sigue la escala global: caja unitaria = 12
    /// aristas dentro de ±0.5; escalada x2, dentro de ±1. Esfera = 3
    /// círculos, cápsula = 2 ecuadores + 4 arcos + 4 generatrices con las
    /// medidas de la primitiva visual, malla = caja.
    #[test]
    fn collider_wireframe_follows_the_shape_and_scale() {
        use gn_scene::ColliderShape;
        let within = |segments: &[(gn_math::Vec3, gn_math::Vec3)], half: f32| {
            segments.iter().all(|(a, b)| {
                a.abs().max_element() <= half + 1e-4 && b.abs().max_element() <= half + 1e-4
            })
        };
        let boxed = collider_wireframe(ColliderShape::Box, gn_math::Mat4::IDENTITY);
        assert_eq!(boxed.len(), 12, "una caja tiene 12 aristas");
        assert!(within(&boxed, 0.5));
        let scaled = collider_wireframe(
            ColliderShape::Box,
            gn_math::Mat4::from_scale(gn_math::Vec3::splat(2.0)),
        );
        assert!(within(&scaled, 1.0), "la escala global agranda el contorno");

        let sphere = collider_wireframe(ColliderShape::Sphere, gn_math::Mat4::IDENTITY);
        assert_eq!(sphere.len(), 3 * 24, "tres círculos de 24 tramos");
        assert!(within(&sphere, 0.5));

        let capsule = collider_wireframe(ColliderShape::Capsule, gn_math::Mat4::IDENTITY);
        assert_eq!(
            capsule.len(),
            2 * 24 + 4 * 12 + 4,
            "dos ecuadores, cuatro arcos de semiesfera y cuatro generatrices"
        );
        // Las mismas medidas que la primitiva visual: 0.25 de radio y
        // ±0.5 de alto (0.5 de ancho total, 1.0 de alto).
        let max_side = capsule
            .iter()
            .flat_map(|(a, b)| [a.x.abs(), a.z.abs(), b.x.abs(), b.z.abs()])
            .fold(0.0f32, f32::max);
        let max_y = capsule
            .iter()
            .flat_map(|(a, b)| [a.y.abs(), b.y.abs()])
            .fold(0.0f32, f32::max);
        assert!(
            (max_side - gn_scene::Collider::CAPSULE_RADIUS).abs() < 1e-4,
            "el ancho es el diámetro de la primitiva: {max_side}"
        );
        assert!(
            (max_y
                - (gn_scene::Collider::CAPSULE_RADIUS + gn_scene::Collider::CAPSULE_HALF_HEIGHT))
                .abs()
                < 1e-4,
            "la semialtura es radio + semialtura del cilindro: {max_y}"
        );

        let mesh = collider_wireframe(ColliderShape::Mesh, gn_math::Mat4::IDENTITY);
        assert_eq!(mesh, boxed, "la malla se dibuja como su caja envolvente");

        // Plano: rejilla en Y=0 y flecha de la normal hacia +Y local.
        let plane = collider_wireframe(ColliderShape::Plane, gn_math::Mat4::IDENTITY);
        assert_eq!(plane.len(), 2 * 5 + 3, "rejilla 5x5 más la flecha");
        assert!(
            plane.iter().all(|(a, b)| a.y >= -1e-5 && b.y >= -1e-5),
            "todo el contorno del plano queda en o sobre Y=0"
        );
        assert!(
            plane.iter().any(|(_, b)| b.y > 0.9),
            "la flecha de la normal llega a +Y: {plane:?}"
        );
    }

    /// El engranaje pinta el contorno de colisiones en el Viewport: con la
    /// opción activada salen líneas verdes y con ella desactivada ninguna.
    #[test]
    fn collider_wireframe_toggle_paints_green_lines() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut time = 0.0;
        let mut frame = |app: &mut EditorApp| {
            time += 0.016;
            viewport_frame(&ctx, app, Vec::new(), time)
        };
        for _ in 0..3 {
            frame(&mut app);
        }
        let green_lines = |output: &egui::FullOutput| {
            output
                .shapes
                .iter()
                .filter(|clipped| {
                    matches!(
                        &clipped.shape,
                        egui::epaint::Shape::LineSegment { stroke, .. }
                            if stroke.color == crate::theme::COLLIDER_GREEN
                    )
                })
                .count()
        };
        app.show_colliders = true;
        let with = frame(&mut app);
        assert!(
            green_lines(&with) > 0,
            "la escena por defecto tiene colliders que dibujar"
        );
        app.show_colliders = false;
        let without = frame(&mut app);
        assert_eq!(green_lines(&without), 0, "desactivada no se pinta nada");
    }

    /// Las aristas del contorno de una malla se deduplican: una arista
    /// compartida por dos triángulos se dibuja una sola vez.
    #[test]
    fn collision_mesh_edges_are_unique() {
        let cube = gn_physics::CollisionMesh {
            vertices: vec![
                [-0.5, -0.5, -0.5],
                [0.5, -0.5, -0.5],
                [0.5, 0.5, -0.5],
                [-0.5, 0.5, -0.5],
                [-0.5, -0.5, 0.5],
                [0.5, -0.5, 0.5],
                [0.5, 0.5, 0.5],
                [-0.5, 0.5, 0.5],
            ],
            indices: vec![
                [0, 2, 1],
                [0, 3, 2],
                [4, 5, 6],
                [4, 6, 7],
                [0, 1, 5],
                [0, 5, 4],
                [3, 7, 6],
                [3, 6, 2],
                [0, 4, 7],
                [0, 7, 3],
                [1, 2, 6],
                [1, 6, 5],
            ],
        };
        let edges = collision_mesh_edges(&cube);
        // 12 aristas del cubo + 6 diagonales de cara (una por cara).
        assert_eq!(edges.len(), 18);
        let diagonal = edges
            .iter()
            .filter(|(a, b)| {
                let corner = gn_math::Vec3::new(-0.5, -0.5, -0.5);
                let opposite = gn_math::Vec3::new(0.5, 0.5, -0.5);
                (*a == corner && *b == opposite) || (*a == opposite && *b == corner)
            })
            .count();
        assert_eq!(diagonal, 1, "la diagonal compartida no se repite");
    }

    /// La transformación local del Collider se pinta con las columnas
    /// X/Y/Z alineadas entre sus tres filas y todas las cajas dentro del
    /// panel: la etiqueta larga «Desplazamiento» no empuja la Z fuera.
    #[test]
    fn collider_local_transform_rows_align_and_fit_in_the_panel() {
        gn_log::init();
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        let cube = find_cube(&app);
        app.selection.select(Some(cube));
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut time = 0.0;
        // Ventana alta: la tarjeta del Collider queda visible entera.
        let mut frame =
            |app: &mut EditorApp, events: Vec<egui::Event>| -> Vec<(String, egui::Rect)> {
                time += 0.016;
                let input = egui::RawInput {
                    events,
                    time: Some(time),
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(300.0, 1200.0),
                    )),
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| app.inspector_panel(ui));
                });
                output.textures_delta.clear();
                output
                    .shapes
                    .iter()
                    .filter_map(|shape| match &shape.shape {
                        egui::epaint::Shape::Text(text) => Some((
                            text.galley.text().to_string(),
                            egui::Rect::from_min_size(text.pos, text.galley.size()),
                        )),
                        _ => None,
                    })
                    .collect()
            };
        for _ in 0..3 {
            frame(&mut app, Vec::new());
        }
        let texts = frame(&mut app, Vec::new());
        let header = texts
            .iter()
            .find(|(text, _)| text == "Transformación local")
            .map(|(_, rect)| rect.center())
            .expect("cabecera de la subsección en el Inspector");
        let modifiers = egui::Modifiers::default();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };
        frame(&mut app, vec![egui::Event::PointerMoved(header)]);
        frame(&mut app, vec![press(header, true)]);
        frame(&mut app, vec![press(header, false)]);
        for _ in 0..2 {
            frame(&mut app, Vec::new());
        }
        // Último frame: etiquetas pintadas y rects de la pasada.
        let texts = frame(&mut app, Vec::new());
        let rects = app.collider_field_rects.clone();
        assert_eq!(rects.len(), 9, "tres filas de tres campos: {rects:?}");
        for column in 0..3 {
            let first = rects[column];
            for row in 1..3 {
                let rect = rects[row * 3 + column];
                assert!(
                    (rect.left() - first.left()).abs() <= 1.0,
                    "columna {column} fila {row} desalineada en x: {rect:?} vs {first:?}"
                );
                assert!(
                    (rect.width() - first.width()).abs() <= 1.0,
                    "columna {column} fila {row} con otro ancho: {rect:?} vs {first:?}"
                );
            }
        }
        for rect in &rects {
            assert!(
                rect.min.x >= 2.0 && rect.max.x <= 300.0 - 2.0,
                "la caja {rect:?} debe caber completa en el panel de 300 pt"
            );
        }
        // Etiquetas alineadas a la izquierda de su columna (no centradas):
        // las tres empiezan en la misma x. Se toma la ÚLTIMA aparición de
        // cada texto porque el Transform de arriba repite «Rotación» y
        // «Escala».
        let label_left = |text: &str| {
            texts
                .iter()
                .rev()
                .find(|(painted, _)| painted == text)
                .map(|(_, rect)| rect.left())
                .unwrap_or_else(|| panic!("etiqueta {text} pintada"))
        };
        let left = label_left("Desplazamiento");
        for text in ["Rotación", "Escala"] {
            assert!(
                (label_left(text) - left).abs() <= 1.0,
                "la etiqueta {text} debe alinearse a la izquierda con las demás ({left})"
            );
        }
        // El botón Restablecer, pegado bajo la fila Escala (4-6 pt) y
        // dentro del panel.
        let reset = app.collider_reset_rect.expect("botón Restablecer");
        let scale_bottom = rects[6..9]
            .iter()
            .map(|rect| rect.max.y)
            .fold(0.0f32, f32::max);
        assert!(
            reset.top() >= scale_bottom - 1.0,
            "el botón va debajo de la fila Escala: {reset:?} vs {scale_bottom}"
        );
        assert!(
            reset.top() - scale_bottom <= 12.0,
            "el botón queda pegado a la última fila: hueco {}",
            reset.top() - scale_bottom
        );
        assert!(reset.right() <= 300.0 - 2.0, "el botón cabe: {reset:?}");
    }

    /// Arrastrar el campo X de la Rotación local del Collider en el
    /// Inspector llega al mundo (antes los grados no se aplicaban a la
    /// forma ni al contorno).
    #[test]
    fn dragging_the_collider_rotation_field_changes_the_world() {
        gn_log::init();
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        let cube = find_cube(&app);
        app.selection.select(Some(cube));
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut time = 0.0;
        // Ventana alta: la tarjeta del Collider queda visible entera.
        let mut frame = |app: &mut EditorApp,
                         events: Vec<egui::Event>|
         -> (
            Option<(gn_scene::Entity, InspectorEdit)>,
            Vec<(String, egui::Rect)>,
        ) {
            time += 0.016;
            let input = egui::RawInput {
                events,
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(300.0, 1200.0),
                )),
                ..Default::default()
            };
            let mut edit = None;
            let mut output = ctx.run_ui(input, |ctx| {
                edit = egui::CentralPanel::default()
                    .show(ctx, |ui| app.inspector_panel(ui))
                    .inner;
            });
            output.textures_delta.clear();
            let texts = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::epaint::Shape::Text(text) => Some((
                        text.galley.text().to_string(),
                        egui::Rect::from_min_size(text.pos, text.galley.size()),
                    )),
                    _ => None,
                })
                .collect();
            (edit, texts)
        };
        for _ in 0..3 {
            frame(&mut app, Vec::new());
        }
        let (_, texts) = frame(&mut app, Vec::new());
        let header = texts
            .iter()
            .find(|(text, _)| text == "Transformación local")
            .map(|(_, rect)| rect.center())
            .expect("cabecera de la subsección");
        let modifiers = egui::Modifiers::default();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };
        frame(&mut app, vec![egui::Event::PointerMoved(header)]);
        frame(&mut app, vec![press(header, true)]);
        frame(&mut app, vec![press(header, false)]);
        for _ in 0..2 {
            frame(&mut app, Vec::new());
        }
        // Campo X de Rotación: segunda fila de la subsección. Las ediciones
        // van por la ruta real del anfitrión (en vivo + un comando al final).
        let center = app.collider_field_rects[3].center();
        let apply = |app: &mut EditorApp, edit: Option<(gn_scene::Entity, InspectorEdit)>| {
            if let Some((entity, edit)) = edit {
                app.apply_inspector_edit_recorded(entity, edit)
                    .expect("la edición del collider se aplica");
            }
        };
        let (edit, _) = frame(&mut app, vec![egui::Event::PointerMoved(center)]);
        apply(&mut app, edit);
        let (edit, _) = frame(&mut app, vec![press(center, true)]);
        apply(&mut app, edit);
        for step in 1..=10 {
            let pos = center + egui::vec2(6.0 * step as f32, 0.0);
            let (edit, _) = frame(&mut app, vec![egui::Event::PointerMoved(pos)]);
            apply(&mut app, edit);
            if step == 5 {
                // A mitad del arrastre ya se ve en el mundo (en vivo).
                let live = app
                    .world
                    .collider_of(cube)
                    .expect("collider del cubo")
                    .rotation;
                assert!(
                    live[0].abs() > 0.1,
                    "el arrastre se aplica en vivo: {live:?}"
                );
            }
        }
        let (edit, _) = frame(&mut app, vec![press(center + egui::vec2(60.0, 0.0), false)]);
        apply(&mut app, edit);
        // La pasada siguiente cierra la interacción y registra el comando.
        frame(&mut app, Vec::new());
        let rotation = app
            .world
            .collider_of(cube)
            .expect("collider del cubo")
            .rotation;
        assert!(
            rotation[0].abs() > 0.1,
            "arrastrar Rotación X debe llegar al mundo: {rotation:?}"
        );
        assert_eq!(app.history.undo_len(), 1, "un solo comando por arrastre");
        app.history
            .undo(&mut app.world, &mut app.registry)
            .expect("deshacer");
        assert_eq!(
            app.world.collider_of(cube).expect("collider").rotation,
            [0.0; 3],
            "deshacer devuelve la rotación inicial"
        );
    }

    /// El recorte contra el plano cercano de la cámara del editor deja
    /// pasar lo que está delante y corta justo en el plano lo que cruza.
    #[test]
    fn clip_segment_to_view_cuts_behind_the_camera() {
        let view = gn_math::Mat4::IDENTITY;
        let a = gn_math::Vec3::new(0.0, 0.0, -2.0);
        let b = gn_math::Vec3::new(0.0, 0.0, -1.0);
        assert_eq!(clip_segment_to_view(&view, 0.05, a, b), Some((a, b)));
        assert_eq!(
            clip_segment_to_view(
                &view,
                0.05,
                gn_math::Vec3::new(0.0, 0.0, 1.0),
                gn_math::Vec3::new(0.0, 0.0, 2.0)
            ),
            None,
            "detrás de la cámara no queda nada"
        );
        let (from, to) = clip_segment_to_view(
            &view,
            0.05,
            gn_math::Vec3::new(0.0, 0.0, -1.0),
            gn_math::Vec3::new(0.0, 0.0, 1.0),
        )
        .expect("queda tramo visible");
        assert!(
            from.z <= -0.05 + 1e-5 && to.z <= -0.05 + 1e-5,
            "todo delante: {from:?}..{to:?}"
        );
        assert!(
            (to.z + 0.05).abs() < 1e-5,
            "el corte cae en el plano: {to:?}"
        );
    }
    /// El frustum derivado de view_projection crece con la profundidad en
    /// perspectiva y mantiene el tamaño en ortográfica.
    #[test]
    fn camera_frustum_shape_follows_projection() {
        use gn_scene::{CameraComponent, CameraProjection};
        let width = |corners: &[gn_math::Vec3; 8], offset: usize| {
            (corners[offset + 1].x - corners[offset].x).abs()
        };
        let perspective = CameraComponent::default();
        let corners = camera_frustum_corners(&perspective, &gn_math::Mat4::IDENTITY, 2.0, 0.4, 2.0);
        assert!(
            width(&corners, 4) > width(&corners, 0),
            "en perspectiva el plano lejano es más ancho"
        );
        assert!(corners[0].z < 0.0, "la cámara mira hacia -Z");

        let orthographic = CameraComponent {
            projection: CameraProjection::Orthographic { size: 10.0 },
            ..CameraComponent::default()
        };
        let corners =
            camera_frustum_corners(&orthographic, &gn_math::Mat4::IDENTITY, 1.0, 0.4, 2.0);
        assert!(
            (width(&corners, 4) - width(&corners, 0)).abs() < 1e-4,
            "ortográfica: mismo ancho a las dos profundidades"
        );
        assert!(
            (corners[2].y - corners[0].y - 10.0).abs() < 1e-4,
            "el tamaño es la altura visible"
        );
    }

    /// Las 8 esquinas (y el centro) del frustum calculado proyectan dentro
    /// del NDC válido al multiplicarlas por la misma view_projection: el
    /// dibujo coincide con lo que renderiza la pestaña Cámara.
    #[test]
    fn frustum_corners_project_inside_the_ndc_range() {
        use gn_scene::{CameraComponent, CameraProjection};
        for projection in [
            CameraProjection::Perspective { fov_degrees: 60.0 },
            CameraProjection::Orthographic { size: 10.0 },
        ] {
            let camera = CameraComponent {
                projection,
                near: 0.1,
                far: 100.0,
                is_main: false,
            };
            let global = gn_math::Mat4::from_rotation_translation(
                gn_math::Quat::from_rotation_y(0.7),
                gn_math::Vec3::new(1.0, 2.0, -3.0),
            );
            let aspect = 16.0 / 9.0;
            let corners = camera_frustum_corners(&camera, &global, aspect, camera.near, camera.far);
            let vp = camera.view_projection(&global, aspect);
            let mut points: Vec<gn_math::Vec3> = corners.to_vec();
            points.push(
                corners
                    .iter()
                    .fold(gn_math::Vec3::ZERO, |sum, corner| sum + *corner)
                    / 8.0,
            );
            for point in points {
                let clip = vp * gn_math::Vec4::new(point.x, point.y, point.z, 1.0);
                let ndc = clip.truncate() / clip.w;
                assert!((-1.0 - 1e-4..=1.0 + 1e-4).contains(&ndc.x), "{ndc:?}");
                assert!((-1.0 - 1e-4..=1.0 + 1e-4).contains(&ndc.y), "{ndc:?}");
                assert!(
                    (-1e-4..=1.0 + 1e-4).contains(&ndc.z),
                    "reverse-Z: z entre 0 (lejos) y 1 (cerca): {ndc:?}"
                );
            }
        }
    }
    /// Una cámara seleccionada tiene gizmo de Mover en el Viewport (como
    /// la malla o la luz), pero no manijas de Escalar.
    #[test]
    fn camera_entity_has_a_move_gizmo_but_no_scale_handles() {
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        let camera = app.execute_create_kind(CreateKind::Camera).expect("cámara");
        app.selection.select(Some(camera));
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let view = app.gizmo_view(rect);

        app.tool = crate::gizmo::GizmoTool::Move;
        assert!(
            !app.gizmo_segments(&view).is_empty(),
            "la cámara seleccionada tiene gizmo de mover"
        );
        app.tool = crate::gizmo::GizmoTool::Scale;
        assert!(
            app.gizmo_scale_segments(&view).is_empty(),
            "una cámara no tiene tamaño que escalar"
        );
    }
    /// La escena por defecto ya trae cámara principal; sin ninguna no
    /// arranca el Modo Play y deja el aviso.
    #[test]
    fn play_requires_an_active_camera() {
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        assert!(
            app.start_play(),
            "la escena por defecto trae cámara principal"
        );
        app.stop_play();
        let camera = app.world.active_camera().expect("cámara por defecto");
        app.execute_delete_entity(camera);
        assert!(!app.start_play(), "sin cámara no arranca");
        assert!(app.play.is_none());
        assert_eq!(
            app.play_notice.as_deref(),
            Some("Necesitas una cámara activa con Transform para iniciar el Modo Play")
        );
    }

    /// El snapshot del Modo Play es una copia: mutarlo no toca el mundo del
    /// editor, y al parar se descarta.
    #[test]
    fn play_snapshot_is_isolated_from_the_editor_world() {
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        app.execute_create_kind(CreateKind::Camera).expect("cámara");
        let cube = find_demo(&app, app.i18n.t(TextKey::DemoCube));
        let before = app.world.transform_of(cube).expect("transform del cubo");
        assert!(app.start_play(), "arranca con cámara");

        let play_cube = {
            let play = app.play.as_ref().expect("modo play");
            play.world
                .entities()
                .into_iter()
                .find(|entity| {
                    play.world.name_of(*entity).as_deref() == Some(app.i18n.t(TextKey::DemoCube))
                })
                .expect("cubo en el snapshot")
        };
        {
            let play = app.play.as_mut().expect("modo play");
            let transform = play.world.transform_of(play_cube).expect("transform");
            play.world
                .insert(
                    play_cube,
                    gn_scene::Transform {
                        translation: transform.translation + gn_math::Vec3::X,
                        ..transform
                    },
                )
                .expect("mutar el snapshot");
        }
        app.stop_play();
        assert!(app.play.is_none(), "el mundo efímero se descarta");
        assert_eq!(
            app.world.transform_of(cube),
            Some(before),
            "el editor queda exactamente como estaba"
        );
    }

    /// Bucle de simulación: paso fijo con acumulador, determinista y con
    /// el exceso acotado.
    #[test]
    fn play_loop_advances_fixed_steps_deterministically() {
        let mut a = PlayMode::new(gn_scene::World::new());
        let mut b = PlayMode::new(gn_scene::World::new());
        for dt in [0.016, 0.02, 0.033, 0.1] {
            a.update(dt);
            b.update(dt);
        }
        assert_eq!(a.fixed_steps, b.fixed_steps, "misma entrada, mismo paso");
        assert!(a.fixed_steps > 0, "avanza con el tiempo");

        // Un frame gigante no acumula pasos atrasados sin fin.
        let mut c = PlayMode::new(gn_scene::World::new());
        c.update(5.0);
        assert_eq!(c.fixed_steps, 8, "se acota a 8 pasos");
        assert_eq!(c.accumulator, 0.0, "el exceso se descarta");
    }

    /// F5 arranca el Modo Play y otra pulsación lo detiene.
    #[test]
    fn f5_starts_and_stops_play_mode() {
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        app.execute_create_kind(CreateKind::Camera).expect("cámara");
        let ctx = egui::Context::default();
        let press_f5 = |app: &mut EditorApp, time: f64| {
            let input = egui::RawInput {
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200.0, 720.0),
                )),
                events: vec![egui::Event::Key {
                    key: egui::Key::F5,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::default(),
                }],
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| app.editor_panels(ui));
            output.textures_delta.clear();
        };
        press_f5(&mut app, 0.0);
        assert!(app.play.is_some(), "F5 arranca el modo play");
        press_f5(&mut app, 0.1);
        assert!(app.play.is_none(), "F5 lo detiene");
    }
    /// En Modo Play los paneles siguen visibles: la simulación se ve en la
    /// pestaña Cámara del área central.
    #[test]
    fn play_keeps_the_panels_and_switches_to_the_camera_tab() {
        gn_log::init();
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        app.execute_create_kind(CreateKind::Camera).expect("cámara");
        app.central_tab = CentralTab::Viewport;
        assert!(app.start_play());
        assert_eq!(
            app.central_tab,
            CentralTab::Camera,
            "se cambia a la pestaña Cámara"
        );
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            time: Some(0.0),
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 720.0),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| app.editor_panels(ui));
        output.textures_delta.clear();
        let texts = output_texts(&output);

        assert!(
            texts.iter().any(|text| text == "Jerarquía"),
            "los paneles siguen: {texts:?}"
        );
        assert!(
            texts.iter().any(|text| text == "Explorador"),
            "los paneles siguen: {texts:?}"
        );
    }
    /// Al parar (botón o Esc) el editor recupera sus paneles y la escena
    /// queda igual.
    #[test]
    fn stopping_play_brings_the_editor_back() {
        gn_log::init();
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        app.execute_create_kind(CreateKind::Camera).expect("cámara");
        assert!(app.start_play());
        let ctx = egui::Context::default();
        let frame = |app: &mut EditorApp, time: f64| {
            let input = egui::RawInput {
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200.0, 720.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| app.editor_panels(ui));
            output.textures_delta.clear();
            output_texts(&output)
        };
        let _ = frame(&mut app, 0.0);
        app.viewport_dirty = false;
        app.stop_play();
        assert!(
            app.viewport_dirty,
            "al parar se repinta el Viewport desde la cámara del editor"
        );
        assert_eq!(
            app.central_tab,
            CentralTab::Viewport,
            "se restaura la pestaña previa"
        );
        let texts = frame(&mut app, 0.1);
        assert!(
            texts.iter().any(|text| text == "Jerarquía"),
            "los paneles vuelven: {texts:?}"
        );
        assert!(
            !texts.iter().any(|text| text == "En ejecución"),
            "ya no se juega: {texts:?}"
        );
    }
    /// La barra de estado muestra la telemetría: FPS, motor y backend,
    /// y a la izquierda el mensaje/ruta por defecto.
    #[test]
    fn status_bar_shows_telemetry() {
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            time: Some(0.0),
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 720.0),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| app.editor_panels(ui));
        output.textures_delta.clear();
        let texts = output_texts(&output);
        assert!(
            texts
                .iter()
                .any(|text| text.contains("Vulkan") && text.contains("Zenith Engine")),
            "{texts:?}"
        );
    }
    /// El gizmo de orientación proyecta los ejes del mundo según la
    /// cámara: mirando a -Z, X va a la derecha, Y arriba y Z al espectador.
    #[test]
    fn orientation_axes_follow_the_camera() {
        let camera = gn_core::Camera::new(gn_math::Vec3::ZERO, 0.0, 0.0);
        let axes = axis_screen_dirs(&camera);
        assert!(
            (axes[0].0 - gn_math::Vec2::new(1.0, 0.0)).length() < 1e-5,
            "X a la derecha: {:?}",
            axes[0]
        );
        assert!(
            (axes[1].0 - gn_math::Vec2::new(0.0, -1.0)).length() < 1e-5,
            "Y arriba en pantalla: {:?}",
            axes[1]
        );
        assert!(
            axes[2].0.length() < 1e-5 && axes[2].1 > 0.9,
            "Z hacia el espectador: {:?}",
            axes[2]
        );

        // Girando 90° de yaw, X pasa a apuntar al fondo (sin longitud en pantalla).
        let camera = gn_core::Camera::new(gn_math::Vec3::ZERO, std::f32::consts::FRAC_PI_2, 0.0);
        let axes = axis_screen_dirs(&camera);
        assert!(
            axes[0].0.length() < 1e-3,
            "X al fondo tras girar: {:?}",
            axes[0]
        );
    }
    /// En pausa el bucle no avanza; step da exactamente un paso fijo y
    /// mantiene la pausa.
    #[test]
    fn play_pause_freezes_the_loop_and_step_advances_one() {
        let mut play = PlayMode::new(gn_scene::World::new());
        play.paused = true;
        play.update(1.0);
        assert_eq!(play.fixed_steps, 0, "en pausa no hay pasos");
        assert_eq!(play.accumulator, 0.0, "ni se acumula tiempo");
        play.step();
        assert_eq!(play.fixed_steps, 1, "step da un paso exacto");
        assert!(play.paused, "step mantiene la pausa");
        play.update(1.0);
        assert_eq!(play.fixed_steps, 1, "sigue en pausa tras step");
        play.paused = false;
        play.update(0.1);
        assert!(play.fixed_steps > 1, "al reanudar vuelve a avanzar");
    }

    /// Una carpeta se crea sin componentes, no admite componentes ni por
    /// código, y borrarla/deshacerla la devuelve con su marca.
    #[test]
    fn creating_a_folder_makes_a_component_free_entity_undoable() {
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        let folder = app
            .execute_create_kind(CreateKind::Folder)
            .expect("carpeta");
        assert!(app.world.is_folder(folder));
        assert!(app.world.transform_of(folder).is_none(), "sin Transform");
        assert!(app.world.mesh_source_of(folder).is_none(), "sin malla");
        assert!(app.world.directional_light_of(folder).is_none());
        assert!(app.world.camera_of(folder).is_none());
        assert_eq!(app.world.name_of(folder).as_deref(), Some("Carpeta"));
        assert_eq!(
            crate::hierarchy::icon_kind(&app.world, folder),
            crate::hierarchy::HierarchyIconKind::Folder
        );

        // Bloqueo de componentes también por código.
        assert!(
            !app.apply_component_change(folder, crate::inspector::ComponentKind::Mesh, true)
                .expect("no falla, no hace nada"),
            "la carpeta no admite componentes"
        );
        assert!(app.world.mesh_source_of(folder).is_none());
        assert!(app.world.collider_of(folder).is_none());

        // Borrar y deshacer la recrea como carpeta.
        app.execute_delete_entity(folder);
        assert!(!app.world.contains(folder));
        app.history
            .undo(&mut app.world, &mut app.registry)
            .expect("deshacer el borrado");
        let restored = app
            .world
            .entities()
            .into_iter()
            .find(|entity| app.world.is_folder(*entity))
            .expect("la carpeta vuelve");
        assert_eq!(app.world.name_of(restored).as_deref(), Some("Carpeta"));
        assert!(app.world.transform_of(restored).is_none());
    }

    /// Duplicar una carpeta copia su subárbol como hermanas detrás, con
    /// nombres únicos, y es UN comando: deshacer quita la copia entera.
    #[test]
    fn duplicating_a_folder_copies_its_subtree_as_one_command() {
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        let folder = app
            .execute_create_kind(CreateKind::Folder)
            .expect("carpeta");
        app.execute_folder_color_change(folder, "#3777DF".into());
        let cube = app.execute_create_kind(CreateKind::Cube).expect("cubo");
        app.execute_reparent(cube, Some(folder), 0);
        let before = app.world.entities().len();

        app.duplicate_entity(folder);
        assert_eq!(
            app.world.entities().len(),
            before + 2,
            "carpeta y cubo copiados"
        );
        let folders: Vec<_> = app
            .world
            .entities()
            .into_iter()
            .filter(|entity| app.world.is_folder(*entity))
            .collect();
        assert_eq!(folders.len(), 2, "dos carpetas");
        let copy = folders
            .into_iter()
            .find(|candidate| *candidate != folder)
            .expect("la copia");
        assert_eq!(app.world.name_of(copy).as_deref(), Some("Carpeta 2"));
        assert_eq!(
            app.world.folder_color_of(copy).as_deref(),
            Some("#3777DF"),
            "la copia conserva el color de la carpeta"
        );
        let copied_children = app.world.children(copy);
        assert_eq!(copied_children.len(), 1, "el hijo se copia dentro");
        assert_ne!(
            app.world.name_of(copied_children[0]),
            app.world.name_of(cube),
            "nombre único para la copia"
        );

        app.history
            .undo(&mut app.world, &mut app.registry)
            .expect("deshacer");
        assert_eq!(
            app.world.entities().len(),
            before,
            "deshacer quita la copia entera"
        );
        app.history
            .redo(&mut app.world, &mut app.registry)
            .expect("rehacer");
        assert_eq!(app.world.entities().len(), before + 2);
    }

    /// Cambiar el color de una carpeta es deshacible y la fila de la
    /// Jerarquía lleva el color resuelto (el icono se tiñe).
    #[test]
    fn folder_color_change_is_undoable_and_tints_the_row() {
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        let folder = app
            .execute_create_kind(CreateKind::Folder)
            .expect("carpeta");
        app.execute_folder_color_change(folder, "blue".into());
        assert_eq!(app.world.folder_color_of(folder).as_deref(), Some("blue"));
        let row = crate::hierarchy::visible_rows(&app.world, &app.hierarchy_state)
            .into_iter()
            .find(|row| row.entity == folder)
            .expect("fila de la carpeta");
        assert_eq!(
            row.folder_color,
            Some([90, 150, 245]),
            "el icono se tiñe de azul"
        );
        app.history
            .undo(&mut app.world, &mut app.registry)
            .expect("deshacer");
        assert_eq!(
            app.world.folder_color_of(folder).as_deref(),
            Some(""),
            "vuelve al color estándar"
        );
        app.history
            .redo(&mut app.world, &mut app.registry)
            .expect("rehacer");
        assert_eq!(app.world.folder_color_of(folder).as_deref(), Some("blue"));
    }

    /// El valor guardado de un RGB: "" para el estándar, nombre de paleta si
    /// coincide y hex en mayúsculas si no; el HEX se lee con o sin «#».
    #[test]
    fn folder_color_values_roundtrip() {
        assert_eq!(
            folder_color_value([230, 190, 120]),
            "",
            "el estándar va vacío"
        );
        assert_eq!(
            folder_color_value([90, 150, 245]),
            "blue",
            "paleta por nombre"
        );
        assert_eq!(folder_color_value([1, 2, 3]), "#010203", "el resto, hex");
        assert_eq!(parse_hex("#3777df"), Some([0x37, 0x77, 0xDF]));
        assert_eq!(parse_hex("3777DF"), Some([0x37, 0x77, 0xDF]));
        assert_eq!(parse_hex("#nope"), None);
        assert_eq!(hex_of([0x37, 0x77, 0xDF]), "#3777DF");
    }

    /// El popup de color se dibuja completo (paleta 5x2, SV, matiz, RGB y
    /// HEX) con las medidas pedidas y no se cierra solo: sigue abierto tras
    /// varios frames.
    #[test]
    fn folder_color_popup_paints_all_controls() {
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        let folder = app
            .execute_create_kind(CreateKind::Folder)
            .expect("carpeta");
        app.open_folder_color_editor(folder, egui::Pos2::ZERO);
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut time = 0.0;
        let mut texts = Vec::new();
        let mut rect_shapes: Vec<egui::Rect> = Vec::new();
        for _ in 0..3 {
            time += 0.016;
            let input = egui::RawInput {
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 800.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| app.editor_panels(ui));
            output.textures_delta.clear();
            texts = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::epaint::Shape::Text(text) => Some(text.galley.text().to_string()),
                    _ => None,
                })
                .collect();
            rect_shapes = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::epaint::Shape::Rect(rect) => Some(rect.rect),
                    _ => None,
                })
                .collect();
            assert!(
                app.folder_color_editor.is_some(),
                "el popup no se cierra solo mientras no haya clic fuera ni Esc"
            );
        }
        for expected in ["R", "G", "B", "HEX"] {
            assert!(
                texts.iter().any(|text| text == expected),
                "falta el control {expected}: {texts:?}"
            );
        }
        // El cuadrado SV y la barra de matiz con las medidas pedidas.
        let has_size = |width: f32, height: f32| {
            rect_shapes.iter().any(|rect| {
                (rect.width() - width).abs() < 0.5 && (rect.height() - height).abs() < 0.5
            })
        };
        assert!(has_size(194.0, 210.0), "SV de 194x210: {rect_shapes:?}");
        assert!(has_size(194.0, 14.0), "matiz de 194x14");
        // Las 10 muestras van en 2 filas de 5 (34x22 cada una).
        let mut rows: Vec<f32> = rect_shapes
            .iter()
            .filter(|rect| (rect.width() - 34.0).abs() < 0.5 && (rect.height() - 22.0).abs() < 0.5)
            .map(|rect| rect.top())
            .collect();
        rows.sort_by(f32::total_cmp);
        rows.dedup_by(|a, b| (*a - *b).abs() < 1.0);
        assert_eq!(rows.len(), 2, "muestras en 2 filas: {rows:?}");
    }

    /// El popup de color: abrir, cambiar (vista previa en vivo) y cerrar deja
    /// UN comando; deshacer vuelve al color inicial.
    #[test]
    fn folder_color_popup_previews_live_and_commits_one_command() {
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        let folder = app
            .execute_create_kind(CreateKind::Folder)
            .expect("carpeta");
        let undo_before = app.history.undo_len();
        app.open_folder_color_editor(folder, egui::Pos2::ZERO);
        let mut editor = app.folder_color_editor.take().expect("popup abierto");
        assert_eq!(editor.hex, "#E6BE78", "hex inicial del color estándar");
        editor.rgb = [0x37, 0x77, 0xDF];
        editor.hex = hex_of(editor.rgb);
        app.preview_folder_color(&editor);
        assert_eq!(
            app.world.folder_color_of(folder).as_deref(),
            Some("#3777DF"),
            "la vista previa se aplica en vivo"
        );
        app.close_folder_color_editor(editor);
        assert_eq!(app.history.undo_len(), undo_before + 1, "un solo comando");
        app.history
            .undo(&mut app.world, &mut app.registry)
            .expect("deshacer");
        assert_eq!(
            app.world.folder_color_of(folder).as_deref(),
            Some(""),
            "deshacer vuelve al estándar"
        );
    }

    /// Arrastrar en el cuadrado SV hacia una zona negra no mueve el matiz:
    /// el HSV del popup se conserva aunque el RGB pierda el hue.
    #[test]
    fn dragging_sv_to_gray_keeps_the_hue() {
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        let folder = app
            .execute_create_kind(CreateKind::Folder)
            .expect("carpeta");
        app.execute_folder_color_change(folder, "blue".into());
        app.open_folder_color_editor(folder, egui::Pos2::ZERO);
        let hue_before = app.folder_color_editor.as_ref().expect("popup abierto").hsv[0];
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut time = 0.0;
        let mut frame = |app: &mut EditorApp, events: Vec<egui::Event>| -> Option<egui::Rect> {
            time += 0.016;
            let input = egui::RawInput {
                events,
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 800.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| app.editor_panels(ui));
            output.textures_delta.clear();
            output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::epaint::Shape::Rect(rect)
                    if (rect.rect.width() - 194.0).abs() < 0.5
                        && (rect.rect.height() - 210.0).abs() < 0.5 =>
                {
                    Some(rect.rect)
                }
                _ => None,
            })
        };
        let mut rect = None;
        for _ in 0..3 {
            rect = frame(&mut app, Vec::new());
        }
        let rect = rect.expect("cuadrado SV");
        let modifiers = egui::Modifiers::default();
        let press = |pos: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };
        // Esquina inferior izquierda: negro (saturación 0, valor 0).
        let target = egui::pos2(rect.left() + 1.0, rect.bottom() - 1.0);
        frame(&mut app, vec![egui::Event::PointerMoved(target)]);
        frame(&mut app, vec![press(target, true)]);
        frame(&mut app, vec![egui::Event::PointerMoved(target)]);
        frame(&mut app, vec![press(target, false)]);
        let editor = app
            .folder_color_editor
            .as_ref()
            .expect("el popup sigue abierto");
        assert!(
            editor.rgb[0] == editor.rgb[1] && editor.rgb[1] == editor.rgb[2] && editor.rgb[0] < 20,
            "la esquina es gris/negra (donde RGB pierde el matiz): {:?}",
            editor.rgb
        );
        assert!(
            (editor.hsv[0] - hue_before).abs() < 1e-4,
            "el matiz no salta al cruzar el negro: {} vs {hue_before}",
            editor.hsv[0]
        );
    }

    /// Con una carpeta seleccionada el Inspector no ofrece componentes: ni
    /// botón + ni tarjetas, solo el nombre y el aviso.
    #[test]
    fn folder_inspector_has_no_components() {
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        let folder = app
            .execute_create_kind(CreateKind::Folder)
            .expect("carpeta");
        app.selection.select(Some(folder));
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut texts = Vec::new();
        for step in 0..3 {
            let (_, seen) = inspector_frame(&ctx, &mut app, Vec::new(), step as f64 * 0.016);
            texts = seen.into_iter().map(|(text, _)| text).collect();
        }
        assert!(
            texts
                .iter()
                .any(|text| text == "Carpeta de organización: no admite componentes"),
            "{texts:?}"
        );
        assert!(
            !texts.iter().any(|text| text == "Transform"),
            "sin tarjetas de componentes: {texts:?}"
        );
        assert!(
            !texts.iter().any(|text| text == "+"),
            "sin botón +: {texts:?}"
        );
    }

    /// Seleccionar una carpeta no dibuja gizmos ni contornos 3D: no tiene
    /// Transform ni malla que manipular.
    #[test]
    fn selecting_a_folder_draws_no_gizmo_or_outline() {
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        let pick_items_before = crate::selection::pick_items(&app.world).len();
        let folder = app
            .execute_create_kind(CreateKind::Folder)
            .expect("carpeta");
        app.selection.select(Some(folder));
        assert_eq!(
            crate::selection::pick_items(&app.world).len(),
            pick_items_before,
            "la carpeta no añade nada dibujable (sin contorno)"
        );
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let view = app.gizmo_view(rect);
        assert!(app.gizmo_segments(&view).is_empty());
        assert!(app.gizmo_rings(&view).is_empty());
        assert!(app.gizmo_scale_segments(&view).is_empty());
        // Los marcadores de luz son de las luces de la escena, no de la
        // selección: la carpeta no aporta ninguno.
        assert!(
            !app.light_markers(&view)
                .iter()
                .any(|(entity, _)| *entity == folder),
            "la carpeta no tiene marcador de luz"
        );
    }

    /// El componente Script se añade vacío desde el botón +, se edita y se
    /// quita, y cada cambio es un comando deshacible.
    #[test]
    fn script_component_add_edit_and_remove_are_undoable() {
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        let entity = app.execute_create_kind(CreateKind::Empty).expect("vacía");
        assert!(
            app.apply_component_change(entity, crate::inspector::ComponentKind::Script, true)
                .expect("añadir Script")
        );
        assert_eq!(app.world.scripts_of(entity).len(), 1);
        let assigned = vec![gn_scene::ScriptEntry {
            path: "assets/scripts/jugador.lua".into(),
            vars: Default::default(),
        }];
        assert!(
            app.apply_scripts_change(entity, assigned.clone())
                .expect("asignar el archivo")
        );
        assert_eq!(app.world.scripts_of(entity), assigned);

        app.history
            .undo(&mut app.world, &mut app.registry)
            .expect("deshacer la asignación");
        assert_eq!(app.world.scripts_of(entity).len(), 1);
        assert!(app.world.scripts_of(entity)[0].path.is_empty());
        app.history
            .undo(&mut app.world, &mut app.registry)
            .expect("deshacer la creación");
        assert!(app.world.scripts_of(entity).is_empty());
        app.history
            .redo(&mut app.world, &mut app.registry)
            .expect("rehacer");
        assert_eq!(app.world.scripts_of(entity).len(), 1);
    }

    /// La entrada del Play llega a los scripts solo en la pestaña Cámara,
    /// con la ventana enfocada y sin pausa; en Viewport (inspeccionar) se
    /// vacía para que WASD/Espacio muevan la cámara libre y no al jugador.
    #[test]
    fn play_input_is_captured_only_in_the_camera_tab_when_focused() {
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        assert!(app.start_play(), "la escena demo tiene cámara");
        let ctx = egui::Context::default();
        let press_w = || egui::RawInput {
            focused: true,
            events: vec![egui::Event::Key {
                key: egui::Key::W,
                physical_key: Some(egui::Key::W),
                pressed: true,
                repeat: false,
                modifiers: Default::default(),
            }],
            ..Default::default()
        };
        app.central_tab = CentralTab::Camera;
        let mut output = ctx.run_ui(press_w(), |ctx| app.apply_play_input(ctx));
        output.textures_delta.clear();
        assert!(
            app.play
                .as_ref()
                .expect("play")
                .input
                .keys_down
                .contains("W"),
            "la vista de juego captura la tecla"
        );
        // Cambiar a Viewport para inspeccionar vacía la entrada.
        app.central_tab = CentralTab::Viewport;
        let mut output = ctx.run_ui(
            egui::RawInput {
                focused: true,
                ..Default::default()
            },
            |ctx| app.apply_play_input(ctx),
        );
        output.textures_delta.clear();
        let input = &app.play.as_ref().expect("play").input;
        assert!(
            input.keys_down.is_empty(),
            "sin entrada con la pestaña Viewport: {:?}",
            input.keys_down
        );
        assert_eq!(input.horizontal, 0.0);
        assert_eq!(input.vertical, 0.0);
        // En pausa tampoco.
        app.central_tab = CentralTab::Camera;
        app.play.as_mut().expect("play").paused = true;
        let mut output = ctx.run_ui(press_w(), |ctx| app.apply_play_input(ctx));
        output.textures_delta.clear();
        assert!(app.play.as_ref().expect("play").input.keys_down.is_empty());
        // Sin foco tampoco.
        app.play.as_mut().expect("play").paused = false;
        let unfocused = egui::RawInput {
            focused: false,
            events: press_w().events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(unfocused, |ctx| app.apply_play_input(ctx));
        output.textures_delta.clear();
        assert!(app.play.as_ref().expect("play").input.keys_down.is_empty());
    }

    /// Un script de `update` mueve la entidad del mundo efímero del Play.
    #[test]
    fn scripts_run_in_play_mode_and_move_the_ephemeral_world() {
        let mut world = gn_scene::World::new();
        let entity = world.spawn();
        world
            .insert(entity, gn_scene::Transform::default())
            .unwrap();
        world
            .insert(entity, gn_scene::Name("Actor".into()))
            .unwrap();
        world.propagate();
        let mut play = PlayMode::new(world);
        play.scripts.add(gn_script::ScriptSpec {
            entity: u64::from(entity.index()),
            path: "actor.lua".into(),
            source: "function update(dt) entity:translate(1, 0, 0) end".into(),
            vars: Default::default(),
        });
        play.start_scripts();
        play.update(0.1);
        let x = play
            .world
            .transform_of(entity)
            .expect("transform")
            .translation
            .x;
        assert!((x - 1.0).abs() < 1e-4, "el script movió la entidad: {x}");
    }

    /// Un error de script se apunta para la barra de estado y desactiva solo
    /// esa instancia: el resto sigue ejecutándose.
    #[test]
    fn a_script_error_sets_the_notice_and_keeps_the_other_scripts_running() {
        let mut world = gn_scene::World::new();
        let entity = world.spawn();
        world
            .insert(entity, gn_scene::Transform::default())
            .unwrap();
        world.propagate();
        let mut play = PlayMode::new(world);
        play.scripts.add(gn_script::ScriptSpec {
            entity: u64::from(entity.index()),
            path: "roto.lua".into(),
            source: "function update(dt) error('boom') end".into(),
            vars: Default::default(),
        });
        play.scripts.add(gn_script::ScriptSpec {
            entity: u64::from(entity.index()),
            path: "bueno.lua".into(),
            source: "function update(dt) entity:translate(0, 1, 0) end".into(),
            vars: Default::default(),
        });
        play.start_scripts();
        play.update(0.1);
        assert!(
            play.last_script_error
                .as_deref()
                .is_some_and(|message| message.contains("roto.lua")),
            "el error lleva la ruta: {:?}",
            play.last_script_error
        );
        let y = play
            .world
            .transform_of(entity)
            .expect("transform")
            .translation
            .y;
        assert!((y - 1.0).abs() < 1e-4, "el otro script siguió: {y}");
    }

    /// Las variables públicas se detectan del archivo y se cachean por ruta;
    /// borrar la caché (↻) fuerza a releer el fuente.
    #[test]
    fn public_script_vars_are_detected_and_cached_per_path() {
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        let path = std::env::temp_dir().join(format!("gng_script_vars_{}.lua", std::process::id()));
        std::fs::write(
            &path,
            "velocidad = 5.0\nactivo = true\nfunction update(dt) end\n",
        )
        .expect("escribir el script");
        let key = path.to_string_lossy().to_string();
        let vars = app.script_vars_for(&key).expect("detecta");
        assert_eq!(vars.len(), 2);
        assert!(app.script_vars_cache.contains_key(&key));
        std::fs::write(&path, "otra = 1\n").expect("reescribir el script");
        assert_eq!(app.script_vars_for(&key).expect("cacheado").len(), 2);
        app.script_vars_cache.remove(&key);
        assert_eq!(app.script_vars_for(&key).expect("releído").len(), 1);
        let _ = std::fs::remove_file(&path);
    }

    /// Crear script escribe la plantilla en `assets/scripts/` del proyecto y
    /// no pisa un archivo existente.
    #[test]
    fn creating_a_script_writes_the_template_into_the_project() {
        let dir = temp_project_dir("create_script");
        crate::project::Project::create(&dir, "Demo").expect("crear proyecto");
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        app.open_project_from(&dir).expect("abrir proyecto");
        let relative = app.create_script_file("jugador").expect("script creado");
        assert_eq!(relative, "assets/scripts/jugador.lua");
        let content = std::fs::read_to_string(dir.join(&relative)).expect("leer el script");
        assert_eq!(content, crate::scripting::SCRIPT_TEMPLATE);
        // Con extensión ya puesta no se duplica.
        let with_extension = app
            .create_script_file("enemigo.lua")
            .expect("script creado");
        assert_eq!(with_extension, "assets/scripts/enemigo.lua");
        assert!(
            app.create_script_file("jugador").is_none(),
            "un nombre existente no se pisa"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
    /// Caso real del usuario con el bucle completo (`gn-script` +
    /// `gn-physics`): el jugador cápsula, movido cada `fixed_update` por un
    /// script con `set_velocity(6, vy, 0)`, choca contra un cubo no
    /// empujable sin salir lanzado. En 300 frames: pos.y en [0.0, 1.1] y
    /// vel.y <= 0.2 m/s.
    #[test]
    fn a_script_driven_capsule_pressing_a_non_pushable_cube_is_never_launched() {
        let mut world = gn_scene::World::new();
        let floor = world.spawn();
        world.insert(floor, gn_scene::Transform::default()).unwrap();
        world
            .insert(
                floor,
                gn_scene::Collider {
                    shape: gn_scene::ColliderShape::Plane,
                    scale: gn_math::Vec3::new(10.0, 1.0, 10.0),
                    ..Default::default()
                },
            )
            .unwrap();
        let obstacle = world.spawn();
        world
            .insert(
                obstacle,
                gn_scene::Transform {
                    translation: gn_math::Vec3::new(2.0, 0.5, 0.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world
            .insert(obstacle, gn_scene::Collider::default())
            .unwrap();
        world
            .insert(
                obstacle,
                gn_scene::Physics {
                    pushable: false,
                    ..Default::default()
                },
            )
            .unwrap();
        let player = world.spawn();
        world
            .insert(player, gn_scene::Name("Jugador".into()))
            .unwrap();
        world
            .insert(
                player,
                gn_scene::Transform {
                    translation: gn_math::Vec3::new(0.0, 1.0, 0.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world
            .insert(
                player,
                gn_scene::Collider {
                    shape: gn_scene::ColliderShape::Capsule,
                    ..Default::default()
                },
            )
            .unwrap();
        world
            .insert(
                player,
                gn_scene::Physics {
                    pushable: true,
                    ..Default::default()
                },
            )
            .unwrap();
        world.propagate();
        let mut play = PlayMode::new(world);
        play.physics = Some(gn_physics::PhysicsSimulation::from_world(
            &play.world,
            &std::collections::HashMap::new(),
        ));
        play.scripts.add(gn_script::ScriptSpec {
            entity: u64::from(player.index()),
            path: "assets/scripts/jugador.lua".into(),
            source: "function fixed_update(dt)\n  local v = physics.get_velocity()\n  physics.set_velocity(6.0, v and v.y or 0.0, 0.0)\nend".into(),
            vars: Default::default(),
        });
        play.start_scripts();
        let mut max_pos_y = f32::MIN;
        let mut min_pos_y = f32::MAX;
        let mut max_vel_y = f32::MIN;
        for frame in 0..300 {
            play.update(1.0 / 60.0);
            let position = play.world.transform_of(player).unwrap().translation;
            let velocity = play
                .physics
                .as_ref()
                .unwrap()
                .body_velocity(player)
                .unwrap();
            if frame % 10 == 0 {
                eprintln!(
                    "frame {frame}: pos.y = {}, vel.y = {}",
                    position.y, velocity.y
                );
            }
            max_pos_y = max_pos_y.max(position.y);
            min_pos_y = min_pos_y.min(position.y);
            max_vel_y = max_vel_y.max(velocity.y);
        }
        eprintln!("máximos: pos.y = {max_pos_y}, vel.y = {max_vel_y}; mínimo pos.y = {min_pos_y}");
        assert!(max_pos_y <= 1.1, "pos.y nunca supera 1.1: {max_pos_y}");
        assert!(min_pos_y >= 0.0, "pos.y nunca baja de 0.0: {min_pos_y}");
        assert!(max_vel_y <= 0.2, "vel.y nunca supera 0.2 m/s: {max_vel_y}");
    }

    /// Proyecto temporal con un script Lua de `lines` líneas.
    fn project_with_lua_script(name: &str, lines: usize) -> (std::path::PathBuf, String) {
        let dir = temp_project_dir(name);
        crate::project::Project::create(&dir, "Demo").expect("crear proyecto");
        let scripts = dir.join("assets/scripts");
        std::fs::create_dir_all(&scripts).expect("carpeta de scripts");
        let mut source = String::from("velocidad = 5.0\n");
        for index in 0..lines {
            source.push_str(&format!("-- línea {index}\n"));
        }
        source.push_str("function update(dt)\nend\n");
        std::fs::write(scripts.join("jugador.lua"), &source).expect("escribir el script");
        (dir, source)
    }

    /// Abrir el mismo .lua dos veces enfoca la pestaña existente (no se
    /// duplica) y otro archivo sí abre una pestaña hermana.
    #[test]
    fn opening_the_same_lua_file_twice_focuses_its_tab() {
        let (dir, _source) = project_with_lua_script("lua_tab_focus", 1);
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        app.open_project_from(&dir).expect("abrir proyecto");
        app.open_lua_tab("assets/scripts/jugador.lua");
        app.open_lua_tab("assets/scripts/jugador.lua");
        assert_eq!(app.lua_tabs.len(), 1, "la pestaña no se duplica");
        assert_eq!(
            app.central_tab,
            CentralTab::Lua("assets/scripts/jugador.lua".into())
        );
        std::fs::write(
            dir.join("assets/scripts/enemigo.lua"),
            "function update(dt)\nend\n",
        )
        .expect("escribir el otro script");
        app.open_lua_tab("assets/scripts/enemigo.lua");
        assert_eq!(app.lua_tabs.len(), 2, "varias pestañas a la vez");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Ruta real de UI: con una pestaña Lua activa, el click da foco al
    /// editor, lo tecleado queda en memoria (•) y Ctrl+S lo escribe en
    /// disco y quita el indicador.
    #[test]
    fn typing_and_ctrl_s_in_the_lua_tab_saves_to_disk() {
        let (dir, _source) = project_with_lua_script("lua_tab_save", 40);
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        app.open_project_from(&dir).expect("abrir proyecto");
        app.open_lua_tab("assets/scripts/jugador.lua");
        let ctx = egui::Context::default();
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>, app: &mut EditorApp| {
            time += 0.016;
            viewport_frame(&ctx, app, events, time)
        };
        for _ in 0..3 {
            frame(Vec::new(), &mut app);
        }
        // Click dentro del área de edición (bajo la barra de herramientas):
        // mover, pulsar y soltar en frames separados, como en egui real.
        let position = egui::pos2(400.0, 300.0);
        frame(vec![egui::Event::PointerMoved(position)], &mut app);
        frame(
            vec![egui::Event::PointerButton {
                pos: position,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
            &mut app,
        );
        frame(
            vec![egui::Event::PointerButton {
                pos: position,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            &mut app,
        );
        frame(vec![egui::Event::Text("-- hola".into())], &mut app);
        assert!(
            app.lua_tabs[0].is_modified(),
            "el texto en memoria difiere del disco: indicador •"
        );
        frame(
            vec![egui::Event::Key {
                key: egui::Key::S,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            }],
            &mut app,
        );
        let saved = std::fs::read_to_string(dir.join("assets/scripts/jugador.lua"))
            .expect("leer el script guardado");
        assert!(
            saved.contains("-- hola"),
            "Ctrl+S escribe el texto: {saved:?}"
        );
        assert!(!app.lua_tabs[0].is_modified(), "guardar quita el •");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Guardar desde el editor re-detecta las variables públicas y conserva
    /// los valores personalizados que el usuario ya había editado.
    #[test]
    fn saving_a_lua_tab_reloads_public_vars_and_keeps_custom_values() {
        let (dir, _source) = project_with_lua_script("lua_tab_vars", 1);
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        app.open_project_from(&dir).expect("abrir proyecto");
        let entity = app.world.spawn();
        let mut vars = std::collections::BTreeMap::new();
        vars.insert(
            "velocidad".to_string(),
            gn_scene::ScriptVarValue::Number(9.0),
        );
        app.world
            .set_scripts(
                entity,
                vec![gn_scene::ScriptEntry {
                    path: "assets/scripts/jugador.lua".into(),
                    vars,
                }],
            )
            .expect("componente Script");
        app.open_lua_tab("assets/scripts/jugador.lua");
        let detected = app
            .script_vars_for("assets/scripts/jugador.lua")
            .expect("detectar variables");
        assert_eq!(detected.len(), 1, "solo velocidad: {detected:?}");
        // Se edita el fuente (variable nueva) y se guarda.
        app.lua_tabs[0].text = "velocidad = 5.0\nactivo = true\nfunction update(dt)\nend\n".into();
        app.save_lua_tab(0, 0.0);
        let on_disk = std::fs::read_to_string(dir.join("assets/scripts/jugador.lua"))
            .expect("leer el guardado");
        assert!(
            on_disk.contains("activo = true"),
            "el disco tiene lo editado"
        );
        let detected = app
            .script_vars_for("assets/scripts/jugador.lua")
            .expect("re-detectar variables");
        assert!(
            detected.iter().any(|var| var.name == "activo"),
            "la caché del Inspector ya trae la variable nueva: {detected:?}"
        );
        let entry = &app.world.scripts_of(entity)[0];
        assert_eq!(
            entry.vars.get("velocidad"),
            Some(&gn_scene::ScriptVarValue::Number(9.0)),
            "el valor personalizado se conserva"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Cerrar una pestaña con cambios pide confirmación y no la cierra
    /// hasta decidir; descartar cierra y devuelve el área al Viewport.
    #[test]
    fn closing_a_modified_lua_tab_waits_for_confirmation() {
        let (dir, _source) = project_with_lua_script("lua_tab_close", 1);
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        app.open_project_from(&dir).expect("abrir proyecto");
        app.open_lua_tab("assets/scripts/jugador.lua");
        app.lua_tabs[0].text.push_str("-- cambio sin guardar");
        app.request_close_lua_tab("assets/scripts/jugador.lua");
        assert_eq!(
            app.pending_lua_close.as_deref(),
            Some("assets/scripts/jugador.lua"),
            "hay cambios: se pregunta antes de cerrar"
        );
        assert_eq!(app.lua_tabs.len(), 1, "la pestaña sigue abierta");
        // Descartar (lo que hace el botón del aviso): se cierra.
        app.pending_lua_close = None;
        app.close_lua_tab("assets/scripts/jugador.lua");
        assert!(app.lua_tabs.is_empty());
        assert_eq!(app.central_tab, CentralTab::Viewport);
        // Una pestaña sin cambios se cierra sin preguntar.
        app.open_lua_tab("assets/scripts/jugador.lua");
        app.request_close_lua_tab("assets/scripts/jugador.lua");
        assert!(app.pending_lua_close.is_none());
        assert!(app.lua_tabs.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Ruta real de UI: el doble click sobre un .lua del Explorador abre su
    /// pestaña de código en el área central.
    #[test]
    fn double_clicking_a_lua_file_in_the_explorer_opens_its_code_tab() {
        let dir = temp_project_dir("explorer_open_lua");
        crate::project::Project::create(&dir, "Demo").expect("crear proyecto");
        std::fs::create_dir_all(dir.join("assets/scripts")).expect("carpeta de scripts");
        std::fs::write(
            dir.join("assets/scripts/jugador.lua"),
            "function update(dt)\nend\n",
        )
        .expect("escribir el script");
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        app.open_project_from(&dir).expect("abrir proyecto");
        app.explorer
            .set_current_dir(std::path::PathBuf::from("assets/scripts"));
        let ctx = egui::Context::default();
        for step in 0..3 {
            let _ = explorer_frame(&ctx, &mut app, step as f64 * 0.016);
        }
        let position = app
            .explorer_layout
            .iter()
            .find(|(path, _)| path == std::path::Path::new("assets/scripts/jugador.lua"))
            .map(|(_, rect)| rect.center())
            .expect("la entrada del script está visible");
        explorer_click(&ctx, &mut app, position, 0.1);
        explorer_click(&ctx, &mut app, position, 0.2);
        assert_eq!(app.lua_tabs.len(), 1, "el doble click abre la pestaña");
        assert_eq!(
            app.central_tab,
            CentralTab::Lua("assets/scripts/jugador.lua".into())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// WAV PCM de silencio para los tests de audio (sin hardware).
    fn silent_wav_bytes() -> Vec<u8> {
        let data_size = 4410u32 * 2;
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data_size).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&44100u32.to_le_bytes());
        bytes.extend_from_slice(&(44100u32 * 2).to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data_size.to_le_bytes());
        bytes.extend(std::iter::repeat_n(0u8, data_size as usize));
        bytes
    }

    /// Carpeta temporal con `assets/audio/blip.wav`.
    fn temp_audio_dir(name: &str) -> std::path::PathBuf {
        let dir = temp_project_dir(name);
        std::fs::create_dir_all(dir.join("assets/audio")).expect("carpeta de audio");
        std::fs::write(dir.join("assets/audio/blip.wav"), silent_wav_bytes())
            .expect("escribir el wav");
        dir
    }

    /// Bucle completo gn-script + gn-audio: el script pide un sonido y el
    /// canal se monta en el motor del Play (en silencio, sin hardware). Las
    /// pestañas y el reloj no intervienen.
    #[test]
    fn a_script_plays_a_sound_through_the_play_audio_engine() {
        let dir = temp_audio_dir("play_audio");
        let mut world = gn_scene::World::new();
        let entity = world.spawn();
        world
            .insert(entity, gn_scene::Transform::default())
            .unwrap();
        world.propagate();
        let mut play = PlayMode::new(world);
        play.asset_root = dir.clone();
        play.audio = gn_audio::AudioEngine::silent();
        play.scripts.add(gn_script::ScriptSpec {
            entity: u64::from(entity.index()),
            path: "assets/scripts/blip.lua".into(),
            source: "local played = false\nfunction fixed_update(dt)\n  if played then return end\n  played = true\n  handle = audio.play(\"assets/audio/blip.wav\", 0.7)\nend".into(),
            vars: Default::default(),
        });
        play.start_scripts();
        play.update(1.0 / 60.0);
        assert_eq!(
            play.audio.active_count(),
            1,
            "el canal del script está activo en el motor"
        );
        assert_eq!(play.audio_handles.len(), 1, "handle de Lua mapeado");
        let engine_handle = *play.audio_handles.values().next().unwrap();
        assert_eq!(
            play.audio.kind_of(engine_handle),
            Some(gn_audio::SoundKind::Flat)
        );
        play.audio.stop_all();
        assert_eq!(play.audio.active_count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Cada orden de audio de los scripts se monta en el motor con sus
    /// argumentos: canal 2D, 3D puntual, 3D de entidad, volumen y stop.
    #[test]
    fn audio_commands_are_mounted_on_the_play_audio_engine() {
        let dir = temp_audio_dir("play_audio_commands");
        let mut world = gn_scene::World::new();
        let entity = world.spawn();
        world
            .insert(
                entity,
                gn_scene::Transform {
                    translation: gn_math::Vec3::new(2.0, 0.0, 0.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world.propagate();
        let entity_id = u64::from(entity.index());
        let mut play = PlayMode::new(world);
        play.asset_root = dir.clone();
        play.audio = gn_audio::AudioEngine::silent();
        play.apply_script_commands(vec![
            gn_script::HostCommand::AudioPlay {
                handle: 1,
                path: "assets/audio/blip.wav".into(),
                volume: 0.5,
                looping: false,
            },
            gn_script::HostCommand::AudioPlayAt {
                handle: 2,
                path: "assets/audio/blip.wav".into(),
                position: [1.0, 0.0, 0.0],
                volume: 1.0,
                max_dist: Some(5.0),
                looping: false,
            },
            gn_script::HostCommand::AudioPlayOn {
                handle: 3,
                path: "assets/audio/blip.wav".into(),
                entity: entity_id,
                volume: 1.0,
                max_dist: None,
                looping: true,
            },
            gn_script::HostCommand::AudioSetVolume {
                handle: 1,
                volume: 0.25,
            },
            gn_script::HostCommand::AudioPause { handle: 1 },
            gn_script::HostCommand::AudioResume { handle: 3 },
            gn_script::HostCommand::AudioStop { handle: 2 },
        ]);
        assert_eq!(play.audio.active_count(), 2, "quedan los canales 1 y 3");
        let engine_one = play.audio_handles[&1];
        let engine_three = play.audio_handles[&3];
        assert_eq!(
            play.audio.kind_of(engine_one),
            Some(gn_audio::SoundKind::Flat)
        );
        assert_eq!(
            play.audio.kind_of(engine_three),
            Some(gn_audio::SoundKind::Spatial),
            "play_on crea un canal espacial"
        );
        assert_eq!(play.audio.volume_of(engine_one), Some(0.25));
        assert_eq!(
            play.audio.is_paused(engine_one),
            Some(true),
            "pause por handle"
        );
        assert_eq!(
            play.audio.is_paused(engine_three),
            Some(false),
            "resume por handle"
        );
        assert!(!play.audio_handles.contains_key(&2), "stop retira el mapeo");
        play.apply_script_commands(vec![gn_script::HostCommand::AudioStopAll]);
        assert_eq!(play.audio.active_count(), 0);
        assert!(play.audio_handles.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Un script que escribe en entity.collider / entity.light /
    /// entity.physics actualiza el mundo del Play y la simulación de Rapier
    /// en el mismo paso (no solo la foto que ve Lua).
    #[test]
    fn script_component_writes_update_the_play_world_and_physics() {
        let mut world = gn_scene::World::new();
        let cube = world.spawn();
        world.insert(cube, gn_scene::Name("Cubo".into())).unwrap();
        world
            .insert(
                cube,
                gn_scene::Transform {
                    translation: gn_math::Vec3::new(0.0, 3.0, 0.0),
                    ..Default::default()
                },
            )
            .unwrap();
        world.insert(cube, gn_scene::Collider::default()).unwrap();
        world
            .insert(
                cube,
                gn_scene::Physics {
                    pushable: true,
                    ..Default::default()
                },
            )
            .unwrap();
        world
            .insert(cube, gn_scene::DirectionalLight::default())
            .unwrap();
        world.propagate();
        let mut play = PlayMode::new(world);
        play.physics = Some(gn_physics::PhysicsSimulation::from_world(
            &play.world,
            &std::collections::HashMap::new(),
        ));
        play.scripts.add(gn_script::ScriptSpec {
            entity: u64::from(cube.index()),
            path: "assets/scripts/cubo.lua".into(),
            source: r#"
                function update(dt)
                    entity.collider.scale = { x = 2, y = 2, z = 2 }
                    entity.collider.is_trigger = true
                    entity.light.intensity = 3.5
                    entity.physics.use_gravity = false
                end
            "#
            .into(),
            vars: Default::default(),
        });
        play.start_scripts();
        play.update(1.0 / 60.0);
        // El mundo del Play refleja lo escrito por el script.
        let collider = play.world.collider_of(cube).expect("Collider");
        assert_eq!(collider.scale, gn_math::Vec3::splat(2.0));
        assert!(collider.is_trigger);
        assert_eq!(
            play.world
                .directional_light_of(cube)
                .expect("luz")
                .intensity,
            3.5
        );
        assert!(!play.world.physics_of(cube).expect("Physics").use_gravity);
        // Y el collider de Rapier se reconstruyó con la forma nueva.
        let (min, max) = play
            .physics
            .as_ref()
            .expect("simulación")
            .collider_aabb(cube)
            .expect("collider de Rapier");
        assert!(
            (max - min).x > 1.5,
            "la escala del script llega a Rapier: {:?}",
            max - min
        );
    }

    /// El oyente 3D sigue a la cámara principal activa del Play: posición y
    /// oídos a los lados de su eje derecho global.
    #[test]
    fn the_audio_listener_follows_the_main_camera() {
        let mut world = gn_scene::World::new();
        let camera = world.spawn();
        world
            .insert(
                camera,
                gn_scene::Transform {
                    translation: gn_math::Vec3::new(1.0, 2.0, 3.0),
                    rotation: gn_math::Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
                    ..Default::default()
                },
            )
            .unwrap();
        world
            .insert(
                camera,
                gn_scene::CameraComponent {
                    is_main: true,
                    ..Default::default()
                },
            )
            .unwrap();
        world.propagate();
        let mut play = PlayMode::new(world);
        play.audio = gn_audio::AudioEngine::silent();
        play.update(1.0 / 60.0);
        let listener = play.audio.listener();
        assert!(
            (listener.position - gn_math::Vec3::new(1.0, 2.0, 3.0)).length() < 1e-4,
            "el oyente está en la cámara: {:?}",
            listener.position
        );
        // Girada 90° en Y, el eje derecho de la cámara es -Z.
        assert!(
            (listener.right_ear - gn_math::Vec3::new(1.0, 2.0, 3.0 - 0.09)).length() < 1e-4,
            "el oído derecho sigue el vector right: {:?}",
            listener.right_ear
        );
        assert!((listener.left_ear - gn_math::Vec3::new(1.0, 2.0, 3.0 + 0.09)).length() < 1e-4);
    }
}

#[cfg(test)]
mod play_light_tests {
    use super::*;

    fn frame(ctx: &egui::Context, app: &mut EditorApp, events: Vec<egui::Event>, time: &mut f64) {
        *time += 0.016;
        let input = egui::RawInput {
            events,
            time: Some(*time),
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 720.0),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| app.editor_panels(ui));
        output.textures_delta.clear();
    }

    fn press_f5() -> Vec<egui::Event> {
        let modifiers = egui::Modifiers::NONE;
        vec![
            egui::Event::Key {
                key: egui::Key::F5,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            },
            egui::Event::Key {
                key: egui::Key::F5,
                physical_key: None,
                pressed: false,
                repeat: false,
                modifiers,
            },
        ]
    }

    fn demo_light(world: &gn_scene::World, i18n: I18n) -> gn_scene::Entity {
        world
            .entities()
            .into_iter()
            .find(|entity| world.name_of(*entity).as_deref() == Some(i18n.t(TextKey::DemoLight)))
            .expect("la escena demo tiene una luz")
    }

    /// D119: la luz es estática durante el Play aunque en el editor lleve
    /// Collider y Physics (el Play los descarta en su copia). Antes el cuerpo
    /// la volcaba y su Transform giraba en cada frame.
    #[test]
    fn a_light_with_a_body_keeps_its_transform_during_play() {
        let mut app = EditorApp::new(I18n::spanish(), None).expect("editor sin ventana");
        let light = demo_light(&app.world, app.i18n);
        app.world
            .insert(light, gn_scene::Collider::default())
            .unwrap();
        app.world
            .insert(
                light,
                gn_scene::Physics {
                    pushable: true,
                    ..Default::default()
                },
            )
            .unwrap();
        app.world.propagate();
        let before = app.world.transform_of(light).expect("transform de la luz");
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut time = 0.0;
        for _ in 0..4 {
            frame(&ctx, &mut app, Vec::new(), &mut time);
        }
        frame(&ctx, &mut app, press_f5(), &mut time);
        assert!(app.play.is_some(), "Play arrancado: {:?}", app.play_notice);
        for _ in 0..180 {
            frame(&ctx, &mut app, Vec::new(), &mut time);
        }
        let play = app.play.as_ref().expect("play vivo");
        let play_light = demo_light(&play.world, app.i18n);
        assert!(
            play.world.collider_of(play_light).is_none()
                && play.world.physics_of(play_light).is_none(),
            "la luz del Play no tiene cuerpo físico"
        );
        let after = play
            .world
            .transform_of(play_light)
            .expect("transform en el Play");
        assert!(
            (after.translation - before.translation).length() < 1e-5,
            "la luz no se mueve: {:?} -> {:?}",
            before.translation,
            after.translation
        );
        assert!(
            after.rotation.dot(before.rotation).abs() > 0.99999,
            "la luz no gira: {:?} -> {:?}",
            before.rotation,
            after.rotation
        );
    }

    /// D119: la excepción explícita - un script adjunto SÍ puede mover la
    /// luz en el Play con sus comandos de Transform.
    #[test]
    fn a_script_can_still_move_a_light_during_play() {
        let mut world = gn_scene::World::new();
        let light = world.spawn();
        world
            .insert(
                light,
                gn_scene::Transform {
                    rotation: gn_math::Quat::from_rotation_y(0.3),
                    ..Default::default()
                },
            )
            .unwrap();
        world
            .insert(light, gn_scene::DirectionalLight::default())
            .unwrap();
        world.propagate();
        let before = world.transform_of(light).unwrap().rotation;
        let mut play = PlayMode::new(world);
        play.scripts.add(gn_script::ScriptSpec {
            entity: u64::from(light.index()),
            path: "assets/scripts/luz.lua".into(),
            source:
                "function fixed_update(dt)\n  entity.rotation = { y = entity.rotation.y + 10 }\nend"
                    .into(),
            vars: Default::default(),
        });
        play.start_scripts();
        play.update(1.0 / 60.0);
        let after = play.world.transform_of(light).unwrap().rotation;
        assert!(
            after.dot(before).abs() < 0.9999,
            "el script sí gira la luz: {before:?} -> {after:?}"
        );
    }
}
