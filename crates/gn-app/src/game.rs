//! Runtime standalone: carga un proyecto exportado y ejecuta su juego sin el
//! editor.
//!
//! Un juego exportado es una carpeta con el ejecutable, `game.zenproj` (el
//! manifiesto con la configuración de ventana) y las carpetas `scenes/` y
//! `assets/`. [`load_project`] localiza el manifiesto y la escena inicial;
//! [`GameSession`] lleva el bucle del juego (scripts, física y audio) sobre la
//! copia cargada del mundo.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use gn_log::{info, warn};
use gn_math::{EulerRot, Quat, Vec3};
use gn_project::{GameConfig, PROJECT_MANIFEST, ProjectManifest};

/// Proyecto de juego localizado: raíz, manifiesto y escena inicial.
#[derive(Debug, Clone)]
pub struct GameProject {
    pub root: PathBuf,
    pub manifest: ProjectManifest,
    pub scene: PathBuf,
}

impl GameProject {
    /// Configuración de ventana (la del manifiesto o la de por defecto).
    pub fn window_config(&self) -> GameConfig {
        self.manifest.game.clone().unwrap_or_default()
    }
}

/// Busca el manifiesto de un juego en `dir`: `game.zenproj`, luego
/// `project.zenproj`, luego el único `*.zenproj` que haya.
pub fn find_project_file(dir: &Path) -> Option<PathBuf> {
    for name in ["game.zenproj", PROJECT_MANIFEST] {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            (path.extension()? == "zenproj").then_some(path)
        })
        .collect();
    found.sort();
    if found.len() == 1 { found.pop() } else { None }
}

/// Carga un proyecto de juego desde una carpeta o desde su `.zenproj`.
pub fn load_project(path: &Path) -> Result<GameProject, String> {
    let manifest_path = if path.is_dir() {
        find_project_file(path).ok_or_else(|| {
            format!(
                "no hay ningún .zenproj en {} (¿exportaste el juego?)",
                path.display()
            )
        })?
    } else {
        path.to_path_buf()
    };
    let root = manifest_path
        .parent()
        .ok_or_else(|| format!("{} no tiene carpeta padre", manifest_path.display()))?
        .to_path_buf();
    let text = std::fs::read_to_string(&manifest_path)
        .map_err(|error| format!("no se pudo leer {}: {error}", manifest_path.display()))?;
    let manifest = ProjectManifest::from_json(&text)?;
    let scene = match manifest.game.as_ref().and_then(|game| game.scene.clone()) {
        Some(relative) => root.join(relative),
        None => first_scene(&root.join("scenes"))?,
    };
    if !scene.is_file() {
        return Err(format!(
            "la escena inicial {} no existe (¿se copió scenes/?)",
            scene.display()
        ));
    }
    Ok(GameProject {
        root,
        manifest,
        scene,
    })
}

/// Primera escena `.zen` de una carpeta (ordenada por nombre).
fn first_scene(dir: &Path) -> Result<PathBuf, String> {
    let mut scenes: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|error| format!("no se pudo leer {}: {error}", dir.display()))?
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            (path.extension()? == "zen").then_some(path)
        })
        .collect();
    scenes.sort();
    scenes
        .into_iter()
        .next()
        .ok_or_else(|| format!("no hay ninguna escena .zen en {}", dir.display()))
}

/// Resumen de una validación headless del paquete (tests y `--game --validate`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Validation {
    /// Nombre del proyecto.
    pub name: String,
    /// Escena inicial cargada.
    pub scene: PathBuf,
    /// Entidades de la escena.
    pub entities: usize,
    /// Componentes Script de la escena.
    pub scripts: usize,
}

/// Carga el manifiesto y la escena inicial y comprueba que es un juego
/// válido, sin abrir ventana.
pub fn validate(project: &GameProject) -> Result<Validation, String> {
    let text = std::fs::read_to_string(&project.scene)
        .map_err(|error| format!("no se pudo leer {}: {error}", project.scene.display()))?;
    let scene = gn_scene::SceneFile::from_json(&text).map_err(|error| error.to_string())?;
    let world = gn_scene::World::from_scene(&scene).map_err(|error| error.to_string())?;
    let scripts = world
        .entities()
        .into_iter()
        .map(|entity| world.scripts_of(entity).len())
        .sum();
    Ok(Validation {
        name: project.manifest.name.clone(),
        scene: project.scene.clone(),
        entities: world.entities().len(),
        scripts,
    })
}

/// Grados por eje `[X, Y, Z]` (orden YXZ) de un cuaternión.
pub fn quat_to_degrees(rotation: Quat) -> [f32; 3] {
    let (yaw, pitch, roll) = rotation.to_euler(EulerRot::YXZ);
    [pitch.to_degrees(), yaw.to_degrees(), roll.to_degrees()]
}

/// Cuaternión (orden YXZ) de unos ángulos en grados `[X, Y, Z]`.
pub fn quat_from_degrees(angles: [f32; 3]) -> Quat {
    Quat::from_euler(
        EulerRot::YXZ,
        angles[1].to_radians(),
        angles[0].to_radians(),
        angles[2].to_radians(),
    )
}

/// Nombre canónico de una tecla para la API Lua (subconjunto del que usa el
/// editor: letras, dígitos, Space, Shift, Control, flechas y edición).
pub fn key_name(key: winit::keyboard::KeyCode) -> Option<&'static str> {
    use winit::keyboard::KeyCode as K;
    Some(match key {
        K::KeyA => "A",
        K::KeyB => "B",
        K::KeyC => "C",
        K::KeyD => "D",
        K::KeyE => "E",
        K::KeyF => "F",
        K::KeyG => "G",
        K::KeyH => "H",
        K::KeyI => "I",
        K::KeyJ => "J",
        K::KeyK => "K",
        K::KeyL => "L",
        K::KeyM => "M",
        K::KeyN => "N",
        K::KeyO => "O",
        K::KeyP => "P",
        K::KeyQ => "Q",
        K::KeyR => "R",
        K::KeyS => "S",
        K::KeyT => "T",
        K::KeyU => "U",
        K::KeyV => "V",
        K::KeyW => "W",
        K::KeyX => "X",
        K::KeyY => "Y",
        K::KeyZ => "Z",
        K::Digit0 => "0",
        K::Digit1 => "1",
        K::Digit2 => "2",
        K::Digit3 => "3",
        K::Digit4 => "4",
        K::Digit5 => "5",
        K::Digit6 => "6",
        K::Digit7 => "7",
        K::Digit8 => "8",
        K::Digit9 => "9",
        K::Space => "Space",
        K::ShiftLeft | K::ShiftRight => "Shift",
        K::ControlLeft | K::ControlRight => "Control",
        K::ArrowUp => "Up",
        K::ArrowDown => "Down",
        K::ArrowLeft => "Left",
        K::ArrowRight => "Right",
        K::Enter => "Enter",
        K::Escape => "Escape",
        K::Tab => "Tab",
        K::Backspace => "Backspace",
        _ => return None,
    })
}

/// Foto de entrada para los scripts desde el estado de la ventana: teclas
/// mantenidas y recién pulsadas, ejes de movimiento y delta del ratón.
pub fn input_snapshot(
    keys: &std::collections::HashSet<winit::keyboard::KeyCode>,
    previous: &std::collections::HashSet<winit::keyboard::KeyCode>,
    mouse_delta: (f32, f32),
) -> gn_script::InputSnapshot {
    let mut snapshot = gn_script::InputSnapshot::default();
    for key in keys {
        if let Some(name) = key_name(*key) {
            snapshot.keys_down.insert(name.to_string());
            if !previous.contains(key) {
                snapshot.keys_just_pressed.insert(name.to_string());
            }
        }
    }
    let down = |name: &str| snapshot.keys_down.contains(name);
    let axis = |positive: bool, negative: bool| match (positive, negative) {
        (true, false) => 1.0,
        (false, true) => -1.0,
        _ => 0.0,
    };
    snapshot.horizontal = axis(down("D") || down("Right"), down("A") || down("Left"));
    snapshot.vertical = axis(down("W") || down("Up"), down("S") || down("Down"));
    snapshot.mouse_delta = [mouse_delta.0, mouse_delta.1];
    snapshot
}

/// Sesión de juego del runtime: mundo cargado, scripts, física y audio.
pub struct GameSession {
    pub world: gn_scene::World,
    pub physics: Option<gn_physics::PhysicsSimulation>,
    pub scripts: gn_script::ScriptManager,
    pub audio: gn_audio::AudioEngine,
    /// Raíz del proyecto (rutas relativas de audio y scripts).
    pub asset_root: PathBuf,
    /// Tiempo de juego acumulado.
    pub elapsed: f64,
    /// Entrada del frame (el runtime la rellena desde la ventana).
    pub input: gn_script::InputSnapshot,
    /// ¿Sigue el juego en marcha? `game.quit()` lo pone a `false`.
    pub running: bool,
    /// Último error de script (se muestra en la consola).
    pub last_script_error: Option<String>,
    accumulator: f32,
    fixed_steps: u64,
    audio_handles: HashMap<u64, u64>,
    /// Mallas de colisión de los Collider de forma Malla.
    collision_meshes: HashMap<gn_scene::Entity, gn_physics::CollisionMesh>,
}

impl GameSession {
    /// Prepara la sesión sobre un mundo ya cargado y resuelto: crea la
    /// simulación, las máquinas de Lua de cada componente Script y el motor
    /// de audio.
    pub fn new(root: PathBuf, world: gn_scene::World) -> Self {
        Self::with_collision_meshes(root, world, HashMap::new())
    }

    /// Igual que [`Self::new`] con las mallas de colisión del anfitrión.
    pub fn with_collision_meshes(
        root: PathBuf,
        world: gn_scene::World,
        collision_meshes: HashMap<gn_scene::Entity, gn_physics::CollisionMesh>,
    ) -> Self {
        let physics = Some(gn_physics::PhysicsSimulation::from_world(
            &world,
            &collision_meshes,
        ));
        let mut scripts = gn_script::ScriptManager::new();
        for entity in world.entities() {
            for entry in world.scripts_of(entity) {
                if entry.path.trim().is_empty() {
                    continue;
                }
                let absolute = root.join(&entry.path);
                let source = match std::fs::read_to_string(&absolute) {
                    Ok(source) => source,
                    Err(error) => {
                        warn!(
                            "runtime: no se pudo leer el script {}: {error}",
                            absolute.display()
                        );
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
                scripts.add(gn_script::ScriptSpec {
                    entity: u64::from(entity.index()),
                    path: entry.path.clone(),
                    source,
                    vars,
                });
            }
        }
        Self {
            world,
            physics,
            scripts,
            audio: gn_audio::AudioEngine::new(),
            asset_root: root,
            elapsed: 0.0,
            input: gn_script::InputSnapshot::default(),
            running: true,
            last_script_error: None,
            accumulator: 0.0,
            fixed_steps: 0,
            audio_handles: HashMap::new(),
            collision_meshes,
        }
    }

    /// Fija la entrada del frame que verán los scripts.
    pub fn set_input(&mut self, input: gn_script::InputSnapshot) {
        self.input = input;
    }

    /// Llama `start()` en todos los scripts (al arrancar el juego).
    pub fn start(&mut self) {
        let context = self.context(0.0);
        let reports = self.scripts.start(&context);
        self.handle_reports(reports);
    }

    /// Avanza un frame: `update(dt)` y los pasos fijos que toquen.
    pub fn update(&mut self, dt: f32) {
        if !self.running {
            return;
        }
        self.elapsed += f64::from(dt);
        let context = self.context(dt);
        let reports = self.scripts.update(&context);
        self.handle_reports(reports);
        self.accumulator += dt;
        let mut steps = 0;
        while self.accumulator >= gn_physics::FIXED_STEP && steps < 8 {
            self.fixed_update();
            self.accumulator -= gn_physics::FIXED_STEP;
            steps += 1;
        }
        if steps == 8 {
            self.accumulator = 0.0;
        }
    }

    /// Un paso fijo: `fixed_update(dt)`, física y eventos de colisión.
    pub fn fixed_update(&mut self) {
        let context = self.context(gn_physics::FIXED_STEP);
        let reports = self.scripts.fixed_update(&context);
        self.handle_reports(reports);
        let (enters, contact_exits, trigger_exits) = match &mut self.physics {
            Some(physics) => {
                physics.step(&mut self.world, gn_physics::FIXED_STEP);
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

    /// Foto del mundo que ven los scripts en esta llamada.
    fn context(&self, delta: f32) -> gn_script::FrameContext {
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
                        .unwrap_or(Vec3::ONE);
                    gn_script::EntityState {
                        id: u64::from(entity.index()),
                        name: self.world.name_of(entity).unwrap_or_default(),
                        position: translation.to_array(),
                        rotation: quat_to_degrees(rotation),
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

    /// Logs, errores y órdenes de una tanda de informes de script.
    fn handle_reports(&mut self, reports: Vec<gn_script::CallReport>) {
        let mut commands = Vec::new();
        for report in reports {
            for log in report.logs {
                match log.level {
                    gn_script::LogLevel::Info => info!("[script] {}", log.message),
                    gn_script::LogLevel::Warn => warn!("[script] {}", log.message),
                    gn_script::LogLevel::Error => {
                        gn_log::error!("[script] {}", log.message)
                    }
                }
            }
            if let Some(error) = report.error {
                gn_log::error!("script: {error}");
                self.last_script_error = Some(error);
            }
            commands.extend(report.commands);
        }
        self.apply_commands(commands);
    }

    /// Aplica las órdenes de los scripts al mundo, la física y el audio.
    /// Los refrescos de collider/cuerpo se difieren al final para ver la
    /// escala y la pose ya aplicadas en este mismo paso.
    fn apply_commands(&mut self, commands: Vec<gn_script::HostCommand>) {
        let mut colliders_to_refresh: std::collections::HashSet<gn_scene::Entity> =
            std::collections::HashSet::new();
        let mut bodies_to_refresh: std::collections::HashSet<gn_scene::Entity> =
            std::collections::HashSet::new();
        let mut poses_to_sync: std::collections::HashSet<gn_scene::Entity> =
            std::collections::HashSet::new();
        for command in commands {
            match command {
                gn_script::HostCommand::Quit => self.running = false,
                gn_script::HostCommand::SetName { entity, name } => {
                    if let Some(target) = self.entity_by_id(entity) {
                        let _ = self.world.insert(target, gn_scene::Name(name));
                    }
                }
                gn_script::HostCommand::SetPosition { entity, position } => {
                    if let Some(target) = self.entity_by_id(entity) {
                        set_global_position(&mut self.world, target, Vec3::from_array(position));
                        poses_to_sync.insert(target);
                    }
                }
                gn_script::HostCommand::SetRotation { entity, rotation } => {
                    if let Some(target) = self.entity_by_id(entity) {
                        set_global_rotation(&mut self.world, target, quat_from_degrees(rotation));
                        poses_to_sync.insert(target);
                    }
                }
                gn_script::HostCommand::SetScale { entity, scale } => {
                    if let Some(target) = self.entity_by_id(entity)
                        && let Some(mut transform) = self.world.transform_of(target)
                    {
                        transform.scale = Vec3::from_array(scale);
                        let _ = self.world.insert(target, transform);
                    }
                }
                gn_script::HostCommand::Translate { entity, delta } => {
                    if let Some(target) = self.entity_by_id(entity)
                        && let Some(global) = self.world.global_transform_of(target)
                    {
                        let position =
                            global.transform_point3(Vec3::ZERO) + Vec3::from_array(delta);
                        set_global_position(&mut self.world, target, position);
                        poses_to_sync.insert(target);
                    }
                }
                gn_script::HostCommand::Rotate { entity, delta } => {
                    if let Some(target) = self.entity_by_id(entity)
                        && let Some(global) = self.world.global_transform_of(target)
                    {
                        let (_, rotation, _) = global.to_scale_rotation_translation();
                        set_global_rotation(
                            &mut self.world,
                            target,
                            rotation * quat_from_degrees(delta),
                        );
                        poses_to_sync.insert(target);
                    }
                }
                gn_script::HostCommand::SetVelocity { entity, velocity } => {
                    if let Some(target) = self.entity_by_id(entity)
                        && let Some(physics) = &mut self.physics
                    {
                        physics.set_body_velocity(target, Vec3::from_array(velocity));
                    }
                }
                gn_script::HostCommand::ApplyImpulse { entity, impulse } => {
                    if let Some(target) = self.entity_by_id(entity)
                        && let Some(physics) = &mut self.physics
                    {
                        physics.apply_impulse(target, Vec3::from_array(impulse));
                    }
                }
                gn_script::HostCommand::ApplyForce { entity, force } => {
                    if let Some(target) = self.entity_by_id(entity)
                        && let Some(physics) = &mut self.physics
                    {
                        physics.apply_force(target, Vec3::from_array(force));
                    }
                }
                gn_script::HostCommand::SetColliderOffset { entity, offset } => {
                    if let Some(target) = self.entity_by_id(entity)
                        && let Some(mut collider) = self.world.collider_of(target)
                    {
                        collider.offset = Vec3::from_array(offset);
                        let _ = self.world.insert(target, collider);
                        colliders_to_refresh.insert(target);
                    }
                }
                gn_script::HostCommand::SetColliderScale { entity, scale } => {
                    if let Some(target) = self.entity_by_id(entity)
                        && let Some(mut collider) = self.world.collider_of(target)
                    {
                        collider.scale = Vec3::from_array(scale);
                        let _ = self.world.insert(target, collider);
                        colliders_to_refresh.insert(target);
                    }
                }
                gn_script::HostCommand::SetColliderTrigger { entity, is_trigger } => {
                    if let Some(target) = self.entity_by_id(entity)
                        && let Some(mut collider) = self.world.collider_of(target)
                    {
                        collider.is_trigger = is_trigger;
                        let _ = self.world.insert(target, collider);
                        colliders_to_refresh.insert(target);
                    }
                }
                gn_script::HostCommand::SetLightColor { entity, color } => {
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
                        bodies_to_refresh.insert(target);
                    }
                }
                gn_script::HostCommand::SetPhysicsMass { entity, mass } => {
                    if let Some(target) = self.entity_by_id(entity)
                        && let Some(mut body) = self.world.physics_of(target)
                    {
                        body.mass = mass;
                        let _ = self.world.insert(target, body);
                        bodies_to_refresh.insert(target);
                    }
                }
                gn_script::HostCommand::SetPhysicsPushable { entity, pushable } => {
                    if let Some(target) = self.entity_by_id(entity)
                        && let Some(mut body) = self.world.physics_of(target)
                    {
                        body.pushable = pushable;
                        let _ = self.world.insert(target, body);
                        bodies_to_refresh.insert(target);
                    }
                }
                gn_script::HostCommand::AudioPlay {
                    handle,
                    path,
                    volume,
                    looping,
                } => {
                    let absolute = self.asset_root.join(&path);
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
                    let absolute = self.asset_root.join(&path);
                    let options = gn_audio::SoundOptions::new(
                        volume,
                        max_dist.unwrap_or(gn_audio::DEFAULT_MAX_DISTANCE),
                    );
                    if let Some(engine) =
                        self.audio
                            .play_at(&absolute, Vec3::from_array(position), options)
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
                    let absolute = self.asset_root.join(&path);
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
        for entity in poses_to_sync {
            for target in self.subtree(entity) {
                self.sync_body_pose(target);
            }
        }
        for entity in colliders_to_refresh {
            if let Some(physics) = &mut self.physics {
                physics.refresh_collider(&self.world, entity, &self.collision_meshes);
            }
        }
        for entity in bodies_to_refresh {
            if let Some(physics) = &mut self.physics {
                physics.refresh_body(&self.world, entity);
            }
        }
    }

    /// La entidad y sus descendientes (al mover un padre cambian sus globales).
    fn subtree(&self, entity: gn_scene::Entity) -> Vec<gn_scene::Entity> {
        let mut subtree = vec![entity];
        let mut index = 0;
        while index < subtree.len() {
            for child in self.world.children(subtree[index]) {
                subtree.push(child);
            }
            index += 1;
        }
        subtree
    }

    /// Handle vivo del índice con el que los scripts identifican la entidad.
    fn entity_by_id(&self, id: u64) -> Option<gn_scene::Entity> {
        self.world
            .entities()
            .into_iter()
            .find(|entity| u64::from(entity.index()) == id)
    }

    /// Posición global de una entidad por el id de los scripts.
    fn entity_position(&self, id: u64) -> Option<Vec3> {
        let entity = self.entity_by_id(id)?;
        let global = self.world.global_transform_of(entity)?;
        Some(global.to_scale_rotation_translation().2)
    }

    /// Lleva la pose del Transform (ya propagada) al cuerpo de Rapier.
    fn sync_body_pose(&mut self, entity: gn_scene::Entity) {
        let Some(global) = self.world.global_transform_of(entity) else {
            return;
        };
        let (_, rotation, translation) = global.to_scale_rotation_translation();
        if let Some(physics) = &mut self.physics {
            physics.set_body_pose(entity, translation, rotation);
        }
    }

    /// Reparte las entradas de contacto/disparador a los scripts de las dos
    /// entidades implicadas.
    fn dispatch_collision_events(&mut self, events: Vec<gn_physics::CollisionEvent>) {
        for event in events {
            let name_a = self.world.name_of(event.a).unwrap_or_default();
            let name_b = self.world.name_of(event.b).unwrap_or_default();
            let event_for = |other: String| match event.kind {
                gn_physics::CollisionKind::Contact => gn_script::ScriptEvent::Collision { other },
                gn_physics::CollisionKind::Trigger => gn_script::ScriptEvent::Trigger { other },
            };
            let context = self.context(gn_physics::FIXED_STEP);
            let reports =
                self.scripts
                    .event(u64::from(event.a.index()), &event_for(name_b), &context);
            self.handle_reports(reports);
            let context = self.context(gn_physics::FIXED_STEP);
            let reports =
                self.scripts
                    .event(u64::from(event.b.index()), &event_for(name_a), &context);
            self.handle_reports(reports);
        }
    }

    /// Reparte las salidas de contacto o de disparador.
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
            let context = self.context(gn_physics::FIXED_STEP);
            let reports =
                self.scripts
                    .event(u64::from(event.a.index()), &event_for(name_b), &context);
            self.handle_reports(reports);
            let context = self.context(gn_physics::FIXED_STEP);
            let reports =
                self.scripts
                    .event(u64::from(event.b.index()), &event_for(name_a), &context);
            self.handle_reports(reports);
        }
    }
}

/// Pone la posición GLOBAL de `entity` reescribiendo su traslación local.
fn set_global_position(world: &mut gn_scene::World, entity: gn_scene::Entity, target: Vec3) {
    let parent_global = match world.parent_of(entity) {
        Some(parent) => world
            .global_transform_of(parent)
            .unwrap_or(gn_math::Mat4::IDENTITY),
        None => gn_math::Mat4::IDENTITY,
    };
    let local = parent_global.inverse().transform_point3(target);
    if let Some(mut transform) = world.transform_of(entity) {
        transform.translation = local;
        let _ = world.insert(entity, transform);
    }
}

/// Pone la rotación GLOBAL de `entity` reescribiendo su rotación local.
fn set_global_rotation(world: &mut gn_scene::World, entity: gn_scene::Entity, target: Quat) {
    let parent_rotation = match world.parent_of(entity) {
        Some(parent) => world
            .global_transform_of(parent)
            .map(|global| global.to_scale_rotation_translation().1)
            .unwrap_or(Quat::IDENTITY),
        None => Quat::IDENTITY,
    };
    let local = (parent_rotation.inverse() * target.normalize()).normalize();
    if let Some(mut transform) = world.transform_of(entity) {
        transform.rotation = local;
        let _ = world.insert(entity, transform);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_project(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gng_runtime_{}_{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("scenes")).unwrap();
        std::fs::create_dir_all(dir.join("assets/scripts")).unwrap();
        std::fs::write(
            dir.join("game.zenproj"),
            ProjectManifest::new("Demo").to_json().unwrap(),
        )
        .unwrap();
        let world = gn_scene::World::new();
        let json = world.to_scene(None).to_json().unwrap();
        std::fs::write(dir.join("scenes/inicio.zen"), json).unwrap();
        dir
    }

    #[test]
    fn a_project_is_found_and_validated_headless() {
        let dir = temp_project("valida");
        let project = load_project(&dir).expect("carga");
        assert_eq!(project.manifest.name, "Demo");
        assert!(project.scene.ends_with("scenes/inicio.zen"));
        let validation = validate(&project).expect("válido");
        assert_eq!(validation.name, "Demo");
        assert_eq!(validation.entities, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_script_can_quit_the_game() {
        let dir = temp_project("quit");
        let mut world = gn_scene::World::new();
        let entity = world.spawn();
        world
            .insert(
                entity,
                gn_scene::Scripts(vec![gn_scene::ScriptEntry {
                    path: "assets/scripts/salir.lua".into(),
                    vars: Default::default(),
                }]),
            )
            .unwrap();
        std::fs::write(
            dir.join("assets/scripts/salir.lua"),
            "function update(dt) game.quit() end",
        )
        .unwrap();
        world.propagate();
        let mut session = GameSession::new(dir.clone(), world);
        session.start();
        session.update(1.0 / 60.0);
        assert!(!session.running, "game.quit cierra la sesión del runtime");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_without_project_fails_clearly() {
        let dir = std::env::temp_dir().join(format!("gng_runtime_vacio_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let error = load_project(&dir).expect_err("sin manifiesto");
        assert!(error.contains(".zenproj"), "{error}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
