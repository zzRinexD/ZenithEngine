//! Scripting del motor con Lua 5.4 (`mlua`, Lua embebida con `vendored`).
//!
//! Este crate gestiona las máquinas de Lua del **Modo Play** y no expone
//! ningún tipo de `mlua`, igual que `gn-scene` no expone los de `hecs`
//! (D44) ni `gn-physics` los de `rapier3d`. Cada componente Script de la
//! escena tiene su propia instancia con su propia tabla de entorno
//! (`_ENV`) aislada: dos entidades con el mismo `enemigo.lua` no comparten
//! variables.
//!
//! El anfitrión (el editor) no comparte memoria con el script: por cada
//! llamada le entrega una foto del mundo ([`FrameContext`]) y el script
//! devuelve órdenes ([`HostCommand`]) y mensajes ([`LogMessage`]) que el
//! anfitrión aplica. Así este crate es puro respecto a la escena y la
//! física, y los errores de un script se capturan sin `panic`.

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, HashMap},
    fmt,
    rc::Rc,
};

use mlua::{Lua, Table};

mod api;
mod detect;
mod value;

pub use detect::detect_public_vars;
pub use value::{PublicVar, ScriptValue, VarKind};

/// Máximo de instrucciones Lua por llamada del ciclo de vida: una red de
/// seguridad para que un `while true do end` no congele el editor. Muy por
/// encima de un frame normal; al superarlo se trata como error del script.
const CALL_INSTRUCTION_LIMIT: u32 = 50_000_000;

/// Nombres que pertenecen a la API del motor: nunca se detectan como
/// variables públicas del usuario aunque sean globales.
pub const RESERVED_GLOBALS: [&str; 7] = [
    "entity", "input", "physics", "world", "time", "log", "audio",
];

/// Estado del mundo que ve un script en una llamada (foto inmutable).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FrameContext {
    /// Delta de la llamada en segundos (el del frame o el fijo).
    pub delta: f32,
    /// Tiempo acumulado desde que arrancó el Modo Play.
    pub elapsed: f64,
    /// Entrada de la ventana capturada para este frame.
    pub input: InputSnapshot,
    /// Entidades del mundo efímero, con su estado actual.
    pub entities: Vec<EntityState>,
}

/// Estado de una entidad tal como lo ve Lua.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EntityState {
    /// Identificador interno del anfitrión (índice de entidad).
    pub id: u64,
    /// Nombre visible.
    pub name: String,
    /// Posición global en el mundo.
    pub position: [f32; 3],
    /// Rotación global en grados Euler `[X, Y, Z]` (orden YXZ).
    pub rotation: [f32; 3],
    /// Escala local.
    pub scale: [f32; 3],
    /// Velocidad lineal actual, si la entidad tiene cuerpo físico.
    pub velocity: Option<[f32; 3]>,
}

/// Entrada de ventana congelada para un frame (nombres ya normalizados).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct InputSnapshot {
    /// Teclas mantenidas: "W", "0", "Space", "Shift", "Control", "Up"...
    pub keys_down: BTreeSet<String>,
    /// Teclas que se pulsaron en este frame (solo el primero).
    pub keys_just_pressed: BTreeSet<String>,
    /// Eje horizontal -1..=1 (A/D o flechas).
    pub horizontal: f32,
    /// Eje vertical -1..=1 (W/S o flechas).
    pub vertical: f32,
    /// Delta del ratón en puntos.
    pub mouse_delta: [f32; 2],
    /// Botones del ratón mantenidos: "Left", "Right", "Middle".
    pub mouse_buttons_down: BTreeSet<String>,
}

/// Orden que un script pide al anfitrión que aplique al mundo o a la física.
#[derive(Debug, Clone, PartialEq)]
pub enum HostCommand {
    /// Cambiar el nombre de la entidad.
    SetName { entity: u64, name: String },
    /// Fijar la posición global.
    SetPosition { entity: u64, position: [f32; 3] },
    /// Fijar la rotación global en grados Euler.
    SetRotation { entity: u64, rotation: [f32; 3] },
    /// Fijar la escala local.
    SetScale { entity: u64, scale: [f32; 3] },
    /// Sumar un desplazamiento a la posición global.
    Translate { entity: u64, delta: [f32; 3] },
    /// Sumar una rotación global en grados Euler.
    Rotate { entity: u64, delta: [f32; 3] },
    /// Fijar la velocidad lineal del cuerpo físico.
    SetVelocity { entity: u64, velocity: [f32; 3] },
    /// Aplicar un impulso al cuerpo físico.
    ApplyImpulse { entity: u64, impulse: [f32; 3] },
    /// Aplicar una fuerza al cuerpo físico.
    ApplyForce { entity: u64, force: [f32; 3] },
    /// Reproducir un sonido plano 2D (una vez o en bucle) en el canal
    /// `handle` (el id opaco que devuelve `audio.play`).
    AudioPlay {
        handle: u64,
        path: String,
        volume: f32,
        looping: bool,
    },
    /// Reproducir un sonido espacial 3D en una posición del mundo.
    AudioPlayAt {
        handle: u64,
        path: String,
        position: [f32; 3],
        volume: f32,
        /// Distancia máxima de atenuación (la del motor si no se indica).
        max_dist: Option<f32>,
        looping: bool,
    },
    /// Reproducir un sonido espacial 3D ligado a una entidad: sigue su
    /// posición en cada frame mientras se mueva.
    AudioPlayOn {
        handle: u64,
        path: String,
        entity: u64,
        volume: f32,
        max_dist: Option<f32>,
        looping: bool,
    },
    /// Detener un canal de audio por su handle.
    AudioStop { handle: u64 },
    /// Ajustar el volumen (0..1) de un canal de audio.
    AudioSetVolume { handle: u64, volume: f32 },
    /// Detener todos los canales de audio en curso.
    AudioStopAll,
}

/// Gravedad de un mensaje de `log`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    /// Informativo.
    Info,
    /// Aviso.
    Warn,
    /// Error (el editor lo muestra en la barra de estado).
    Error,
}

impl LogLevel {
    /// Nombre corto para la consola.
    pub fn as_str(self) -> &'static str {
        match self {
            LogLevel::Info => "INFO",
            LogLevel::Warn => "WARN",
            LogLevel::Error => "ERROR",
        }
    }
}

/// Mensaje emitido por `log.info/warn/error` de un script.
#[derive(Debug, Clone, PartialEq)]
pub struct LogMessage {
    /// Gravedad.
    pub level: LogLevel,
    /// Ruta del script que lo emitió.
    pub script: String,
    /// Entidad dueña de la instancia.
    pub entity: u64,
    /// Texto del mensaje.
    pub message: String,
}

/// Resultado de una llamada del ciclo de vida a una instancia.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CallReport {
    /// Órdenes pedidas por el script, en orden.
    pub commands: Vec<HostCommand>,
    /// Mensajes de `log`.
    pub logs: Vec<LogMessage>,
    /// Error de la llamada (mensaje legible con la ruta del script).
    pub error: Option<String>,
    /// La instancia quedó desactivada hasta parar el Modo Play.
    pub disabled: bool,
}

/// Aviso del ciclo de vida que se entrega a un script.
#[derive(Debug, Clone, PartialEq)]
pub enum ScriptEvent {
    /// Contacto sólido con otra entidad (su nombre).
    Collision { other: String },
    /// Solapamiento de un disparador con otra entidad (su nombre).
    Trigger { other: String },
}

/// Lo que el anfitrión da para crear una instancia: ruta relativa,
/// código fuente y overrides de variables públicas.
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptSpec {
    /// Índice de entidad dueña (identidad del anfitrión).
    pub entity: u64,
    /// Ruta relativa del `.lua` (para logs y errores).
    pub path: String,
    /// Código fuente completo.
    pub source: String,
    /// Valores personalizados de variables públicas.
    pub vars: BTreeMap<String, ScriptValue>,
}

/// Error de carga o de sintaxis de un script.
#[derive(Debug, Clone, PartialEq)]
pub enum ScriptError {
    /// Error de Lua (sintaxis, ejecución del nivel superior...).
    Lua(String),
}

impl fmt::Display for ScriptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ScriptError::Lua(message) => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for ScriptError {}

/// Estado compartido de una llamada: lo leen y escriben las funciones de la
/// API que se instalaron en la tabla de entorno del script.
pub(crate) struct CallState {
    /// Entidad dueña del componente Script.
    pub self_entity: u64,
    /// Entidades visibles en esta llamada, por id.
    pub entities: HashMap<u64, EntityState>,
    /// Órdenes acumuladas.
    pub commands: Vec<HostCommand>,
    /// Mensajes acumulados.
    pub logs: Vec<LogMessage>,
    /// Ruta del script (para los mensajes).
    pub script: String,
    /// Delta de la llamada.
    pub delta: f32,
    /// Tiempo acumulado.
    pub elapsed: f64,
    /// Entrada congelada.
    pub input: InputSnapshot,
    /// Sal de esta instancia de script: prefijo de sus handles de audio
    /// (dos instancias no reparten el mismo handle).
    pub audio_salt: u64,
    /// Contador de handles de audio repartidos por esta instancia.
    pub next_audio: u64,
}

impl Default for CallState {
    fn default() -> Self {
        Self {
            self_entity: 0,
            entities: HashMap::new(),
            commands: Vec::new(),
            logs: Vec::new(),
            script: String::new(),
            delta: 0.0,
            elapsed: 0.0,
            input: InputSnapshot::default(),
            audio_salt: 0,
            next_audio: 0,
        }
    }
}

impl CallState {
    /// Estado de la entidad `id`, si está en la foto.
    pub fn entity(&self, id: u64) -> Option<&EntityState> {
        self.entities.get(&id)
    }

    /// Estado mutable de la entidad `id`: las escrituras de un script se
    /// reflejan al leer en la misma llamada.
    pub fn entity_mut(&mut self, id: u64) -> Option<&mut EntityState> {
        self.entities.get_mut(&id)
    }

    /// Entidad por nombre (la primera en orden de id).
    pub fn entity_by_name(&self, name: &str) -> Option<u64> {
        let mut entities: Vec<&EntityState> = self.entities.values().collect();
        entities.sort_by_key(|entity| entity.id);
        entities
            .iter()
            .find(|entity| entity.name == name)
            .map(|entity| entity.id)
    }

    /// Acumula un mensaje de log del script.
    pub fn log(&mut self, level: LogLevel, message: String) {
        self.logs.push(LogMessage {
            level,
            script: self.script.clone(),
            entity: self.self_entity,
            message,
        });
    }

    /// Handle opaco y único de un canal de audio pedido desde este script:
    /// la sal de la instancia en la parte alta y un contador propio en la
    /// baja, así dos scripts distintos nunca chocan.
    pub fn next_audio_handle(&mut self) -> u64 {
        let handle = (self.audio_salt << 32) | self.next_audio;
        self.next_audio += 1;
        handle
    }
}

/// Instancia de un componente Script: su propia máquina de Lua, su tabla de
/// entorno aislada y su estado de error.
struct ScriptInstance {
    entity: u64,
    path: String,
    lua: Lua,
    env: Table,
    state: Rc<RefCell<CallState>>,
    /// Error que desactivó la instancia (hasta parar el Modo Play).
    failed: Option<String>,
    /// El error ya se entregó al anfitrión una vez.
    failure_reported: bool,
}

impl ScriptInstance {
    /// Carga el script en una máquina nueva: sintaxis, nivel superior y
    /// overrides de variables. Un error deja la instancia desactivada, sin
    /// romper a las demás. `salt` identifica a la instancia en los handles
    /// de audio que reparta.
    fn new(spec: ScriptSpec, salt: u64) -> Self {
        let lua = Lua::new();
        api::sandbox(&lua);
        let state = Rc::new(RefCell::new(CallState::default()));
        state.borrow_mut().audio_salt = salt;
        let env = lua
            .create_table()
            .expect("Lua nueva sin memoria no puede crear una tabla");
        let mut instance = Self {
            entity: spec.entity,
            path: spec.path.clone(),
            lua,
            env,
            state: state.clone(),
            failed: None,
            failure_reported: false,
        };
        if let Err(err) = api::install(
            &instance.lua,
            &instance.env,
            &state,
            spec.entity,
            &spec.path,
        ) {
            instance.fail(format!("{}: no se pudo preparar la API: {err}", spec.path));
            return instance;
        }
        if let Err(err) = instance
            .lua
            .load(&spec.source)
            .set_name(&spec.path)
            .set_environment(instance.env.clone())
            .exec()
        {
            instance.fail(format!("{}: {err}", spec.path));
            return instance;
        }
        // Overrides del Inspector después de ejecutar el nivel superior:
        // el script ya definió sus valores por defecto y este es el último.
        for (name, value) in &spec.vars {
            let lua_value = match api::value_to_lua(&instance.lua, value) {
                Ok(lua_value) => lua_value,
                Err(err) => {
                    instance.fail(format!("{}: no se pudo convertir {name}: {err}", spec.path));
                    return instance;
                }
            };
            if let Err(err) = instance.env.set(name.as_str(), lua_value) {
                instance.fail(format!("{}: no se pudo aplicar {name}: {err}", spec.path));
                return instance;
            }
        }
        instance
    }

    /// Marca la instancia como desactivada con un mensaje legible.
    fn fail(&mut self, message: String) {
        self.failed = Some(message);
    }

    /// El script ya está desactivado por un error.
    fn is_failed(&self) -> bool {
        self.failed.is_some()
    }

    /// Prepara el estado de una llamada con la foto del anfitrión.
    fn begin_call(&self, context: &FrameContext) {
        let mut state = self.state.borrow_mut();
        state.self_entity = self.entity;
        state.entities = context
            .entities
            .iter()
            .map(|entity| (entity.id, entity.clone()))
            .collect();
        state.commands.clear();
        state.logs.clear();
        state.script = self.path.clone();
        state.delta = context.delta;
        state.elapsed = context.elapsed;
        state.input = context.input.clone();
    }

    /// Recoge las órdenes y mensajes de la llamada.
    fn end_call(&self) -> CallReport {
        let mut state = self.state.borrow_mut();
        CallReport {
            commands: std::mem::take(&mut state.commands),
            logs: std::mem::take(&mut state.logs),
            error: None,
            disabled: false,
        }
    }

    /// Llama `function` (si el script la define) con `args` y recoge lo que
    /// pidió. Un error la desactiva y solo afecta a esta instancia.
    fn call(&mut self, function: &str, context: &FrameContext, args: LuaArgs<'_>) -> CallReport {
        if let Some(reason) = &self.failed {
            if self.failure_reported {
                return CallReport::default();
            }
            self.failure_reported = true;
            return CallReport {
                error: Some(reason.clone()),
                disabled: true,
                ..CallReport::default()
            };
        }
        self.begin_call(context);
        match self.invoke(function, args) {
            Ok(()) => self.end_call(),
            Err(err) => {
                let message = format!("{}: {err}", self.path);
                self.fail(message.clone());
                self.failure_reported = true;
                CallReport {
                    error: Some(message),
                    disabled: true,
                    ..CallReport::default()
                }
            }
        }
    }

    fn invoke(&self, function: &str, args: LuaArgs<'_>) -> mlua::Result<()> {
        let function: Option<mlua::Function> = self.env.get(function)?;
        let Some(function) = function else {
            return Ok(());
        };
        // El tope es una red de seguridad: si el hook no se pudiera
        // instalar, el script sigue funcionando sin límite.
        let _ = self.lua.set_hook(
            mlua::HookTriggers::new().every_nth_instruction(CALL_INSTRUCTION_LIMIT),
            |_lua, _debug| {
                Err(mlua::Error::runtime(
                    "límite de instrucciones excedido (¿bucle infinito?)",
                ))
            },
        );
        let result = match args {
            LuaArgs::None => function.call(()),
            LuaArgs::Delta(delta) => function.call(delta),
            LuaArgs::Name(name) => function.call(name),
        };
        self.lua.remove_hook();
        result
    }
}

/// Argumentos de una llamada del ciclo de vida.
#[derive(Debug, Clone, Copy)]
enum LuaArgs<'a> {
    /// Sin argumentos (`start`).
    None,
    /// Delta en segundos (`update`/`fixed_update`).
    Delta(f32),
    /// Nombre de la otra entidad (`on_collision`/`on_trigger`).
    Name(&'a str),
}

/// Las máquinas de Lua del Modo Play: una instancia por componente Script.
/// Se crea al arrancar el Play y se destruye entera al pararlo.
pub struct ScriptManager {
    instances: Vec<ScriptInstance>,
    /// Siguiente sal de instancia (handles de audio únicos).
    next_instance: u64,
}

impl Default for ScriptManager {
    fn default() -> Self {
        Self::new()
    }
}

impl ScriptManager {
    /// Gestor vacío (editor en modo edición).
    pub fn new() -> Self {
        Self {
            instances: Vec::new(),
            next_instance: 0,
        }
    }

    /// Añade una instancia cargando su script. Los errores de sintaxis no
    /// descartan la instancia: quedan dentro, desactivada, y se informan en
    /// la primera llamada.
    pub fn add(&mut self, spec: ScriptSpec) {
        let salt = self.next_instance;
        self.next_instance += 1;
        self.instances.push(ScriptInstance::new(spec, salt));
    }

    /// ¿No hay ninguna instancia?
    pub fn is_empty(&self) -> bool {
        self.instances.is_empty()
    }

    /// Número de instancias (incluidas las desactivadas por error).
    pub fn len(&self) -> usize {
        self.instances.len()
    }

    /// Rutas de los scripts con error, para el estado del editor.
    pub fn failed_scripts(&self) -> Vec<String> {
        self.instances
            .iter()
            .filter(|instance| instance.is_failed())
            .map(|instance| instance.path.clone())
            .collect()
    }

    /// Llama `start()` una vez en cada instancia.
    pub fn start(&mut self, context: &FrameContext) -> Vec<CallReport> {
        self.call_all("start", context)
    }

    /// Llama `update(dt)` en cada instancia.
    pub fn update(&mut self, context: &FrameContext) -> Vec<CallReport> {
        self.call_all("update", context)
    }

    /// Llama `fixed_update(dt)` en cada instancia.
    pub fn fixed_update(&mut self, context: &FrameContext) -> Vec<CallReport> {
        self.call_all("fixed_update", context)
    }

    /// Entrega un evento (`on_collision`/`on_trigger`) a las instancias de
    /// una entidad concreta.
    pub fn event(
        &mut self,
        entity: u64,
        event: &ScriptEvent,
        context: &FrameContext,
    ) -> Vec<CallReport> {
        let (function, other) = match event {
            ScriptEvent::Collision { other } => ("on_collision", other),
            ScriptEvent::Trigger { other } => ("on_trigger", other),
        };
        let mut reports = Vec::new();
        for instance in self
            .instances
            .iter_mut()
            .filter(|instance| instance.entity == entity)
        {
            reports.push(instance.call(function, context, LuaArgs::Name(other)));
        }
        reports
    }

    fn call_all(&mut self, function: &str, context: &FrameContext) -> Vec<CallReport> {
        let mut reports = Vec::new();
        for instance in &mut self.instances {
            let args = if function == "start" {
                LuaArgs::None
            } else {
                LuaArgs::Delta(context.delta)
            };
            reports.push(instance.call(function, context, args));
        }
        reports
    }

    /// Destruye todas las instancias y sus máquinas de Lua (parar el Play).
    pub fn clear(&mut self) {
        self.instances.clear();
    }
}

impl fmt::Debug for ScriptManager {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScriptManager")
            .field("instances", &self.instances.len())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(entity: u64, source: &str) -> ScriptSpec {
        ScriptSpec {
            entity,
            path: format!("assets/scripts/script_{entity}.lua"),
            source: source.to_string(),
            vars: BTreeMap::new(),
        }
    }

    fn context() -> FrameContext {
        FrameContext {
            delta: 0.5,
            elapsed: 2.0,
            input: InputSnapshot {
                keys_down: BTreeSet::from(["W".to_string()]),
                keys_just_pressed: BTreeSet::from(["Space".to_string()]),
                horizontal: 0.5,
                vertical: 1.0,
                mouse_delta: [3.0, -4.0],
                mouse_buttons_down: BTreeSet::from(["Left".to_string()]),
            },
            entities: vec![
                EntityState {
                    id: 1,
                    name: "Jugador".into(),
                    position: [1.0, 2.0, 3.0],
                    rotation: [0.0, 90.0, 0.0],
                    scale: [1.0, 1.0, 1.0],
                    velocity: Some([0.5, 0.0, -0.5]),
                },
                EntityState {
                    id: 2,
                    name: "Enemigo".into(),
                    position: [-1.0, 0.0, 0.0],
                    rotation: [0.0, 0.0, 0.0],
                    scale: [2.0, 2.0, 2.0],
                    velocity: None,
                },
            ],
        }
    }

    fn messages(report: &CallReport) -> Vec<String> {
        report.logs.iter().map(|log| log.message.clone()).collect()
    }

    #[test]
    fn two_instances_of_the_same_script_do_not_share_variables() {
        let source = r#"
            contador = 0
            function start()
                contador = contador + 1
                log.info(contador)
            end
            function update(dt)
                contador = contador + 1
                log.info(contador)
            end
        "#;
        let mut manager = ScriptManager::new();
        manager.add(spec(1, source));
        manager.add(spec(2, source));
        let start = manager.start(&context());
        assert_eq!(messages(&start[0]), ["1"]);
        assert_eq!(
            messages(&start[1]),
            ["1"],
            "cada instancia su propio entorno"
        );
        let update = manager.update(&context());
        assert_eq!(messages(&update[0]), ["2"]);
        assert_eq!(messages(&update[1]), ["2"]);
    }

    #[test]
    fn commands_are_queued_from_the_entity_api() {
        let source = r#"
            function update(dt)
                entity:translate(1, 2, 3)
                entity.position = { x = 10 }
                entity.name = "Nuevo"
                physics.set_velocity(0, 1, 0)
            end
        "#;
        let mut manager = ScriptManager::new();
        manager.add(spec(1, source));
        let reports = manager.update(&context());
        assert_eq!(
            reports[0].commands,
            vec![
                HostCommand::Translate {
                    entity: 1,
                    delta: [1.0, 2.0, 3.0]
                },
                HostCommand::SetPosition {
                    entity: 1,
                    position: [10.0, 4.0, 6.0]
                },
                HostCommand::SetName {
                    entity: 1,
                    name: "Nuevo".into()
                },
                HostCommand::SetVelocity {
                    entity: 1,
                    velocity: [0.0, 1.0, 0.0]
                },
            ]
        );
    }

    #[test]
    fn reading_the_world_and_the_input_from_lua() {
        let source = r#"
            function update(dt)
                local other = world.find("Enemigo")
                log.info(other.position.x .. "," .. other.scale.y)
                log.info(tostring(input.is_key_down("w")) .. "," .. tostring(input.is_key_just_pressed("Space")))
                log.info(input.get_axis("Horizontal") .. "," .. input.get_axis("Vertical"))
                log.info(input.mouse_delta().x .. "," .. input.mouse_delta().y)
                log.info(tostring(input.is_mouse_button_down("left")))
                log.info(physics.get_velocity().x)
                log.info(time.delta .. "," .. time.elapsed)
            end
        "#;
        let mut manager = ScriptManager::new();
        manager.add(spec(1, source));
        let reports = manager.update(&context());
        assert_eq!(
            messages(&reports[0]),
            [
                "-1.0,2.0",
                "true,true",
                "0.5,1.0",
                "3.0,-4.0",
                "true",
                "0.5",
                "0.5,2.0"
            ]
        );
    }

    /// La tabla `audio` existe en todos los scripts y cada función apila su
    /// orden con un handle propio; `entity` y `world.find(...).id` valen
    /// como entidad en `play_on`/`loop_on`.
    #[test]
    fn the_audio_api_queues_its_commands_with_handles() {
        let source = r#"
            function update(dt)
                local music = audio.play("assets/audio/music.ogg", 0.5)
                local steps = audio.play_loop("assets/audio/steps.wav")
                local bang = audio.play_at("assets/audio/bang.wav", { x = 1, y = 2, z = 3 }, { volume = 0.3, max_dist = 10 })
                local hum = audio.play_on("assets/audio/hum.ogg", entity, { volume = 0.9 })
                local wind = audio.loop_on("assets/audio/wind.ogg", world.find("Enemigo").id)
                audio.set_volume(music, 0.2)
                audio.stop(steps)
                audio.stop_all()
            end
        "#;
        let mut manager = ScriptManager::new();
        manager.add(spec(1, source));
        let reports = manager.update(&context());
        assert_eq!(
            reports[0].commands,
            vec![
                HostCommand::AudioPlay {
                    handle: 0,
                    path: "assets/audio/music.ogg".into(),
                    volume: 0.5,
                    looping: false,
                },
                HostCommand::AudioPlay {
                    handle: 1,
                    path: "assets/audio/steps.wav".into(),
                    volume: 1.0,
                    looping: true,
                },
                HostCommand::AudioPlayAt {
                    handle: 2,
                    path: "assets/audio/bang.wav".into(),
                    position: [1.0, 2.0, 3.0],
                    volume: 0.3,
                    max_dist: Some(10.0),
                    looping: false,
                },
                HostCommand::AudioPlayOn {
                    handle: 3,
                    path: "assets/audio/hum.ogg".into(),
                    entity: 1,
                    volume: 0.9,
                    max_dist: None,
                    looping: false,
                },
                HostCommand::AudioPlayOn {
                    handle: 4,
                    path: "assets/audio/wind.ogg".into(),
                    entity: 2,
                    volume: 1.0,
                    max_dist: None,
                    looping: true,
                },
                HostCommand::AudioSetVolume {
                    handle: 0,
                    volume: 0.2,
                },
                HostCommand::AudioStop { handle: 1 },
                HostCommand::AudioStopAll,
            ]
        );
    }

    /// Dos instancias del mismo script no comparten el espacio de handles de
    /// audio: el de la segunda lleva su sal en la parte alta.
    #[test]
    fn audio_handles_are_unique_per_script_instance() {
        let source = "function update(dt) audio.play('x.wav') end";
        let mut manager = ScriptManager::new();
        manager.add(spec(1, source));
        manager.add(spec(2, source));
        let reports = manager.update(&context());
        let handle = |report: &CallReport| match &report.commands[0] {
            HostCommand::AudioPlay { handle, .. } => *handle,
            other => panic!("se esperaba AudioPlay: {other:?}"),
        };
        let first = handle(&reports[0]);
        let second = handle(&reports[1]);
        assert_ne!(first, second, "handles distintos entre instancias");
        assert_eq!(second >> 32, 1, "la segunda instancia usa sal 1");
    }

    #[test]
    fn a_script_without_physics_gets_a_nil_velocity() {
        let source = r#"
            function update(dt)
                log.info(tostring(physics.get_velocity()))
            end
        "#;
        let mut manager = ScriptManager::new();
        manager.add(spec(2, source));
        let reports = manager.update(&context());
        assert_eq!(messages(&reports[0]), ["nil"]);
    }

    #[test]
    fn writes_are_visible_to_later_reads_in_the_same_call() {
        let source = r#"
            function update(dt)
                entity.position = { x = 10 }
                entity:translate(1, 0, 0)
                entity.name = "Otro"
                log.info(entity.position.x .. "," .. entity.name)
            end
        "#;
        let mut manager = ScriptManager::new();
        manager.add(spec(1, source));
        let reports = manager.update(&context());
        assert_eq!(messages(&reports[0]), ["11.0,Otro"]);
    }

    #[test]
    fn a_runtime_error_disables_only_that_script() {
        let mut manager = ScriptManager::new();
        manager.add(spec(1, "function update(dt) error('boom') end"));
        manager.add(spec(2, "function update(dt) log.info('sigue') end"));
        let first = manager.update(&context());
        assert!(first[0].error.is_some(), "el roto informa del error");
        assert!(first[0].disabled);
        assert_eq!(messages(&first[1]), ["sigue"]);
        let second = manager.update(&context());
        assert!(second[0].error.is_none(), "el error ya se informó");
        assert_eq!(messages(&second[1]), ["sigue"]);
        assert_eq!(manager.failed_scripts().len(), 1);
    }

    #[test]
    fn a_syntax_error_is_captured_at_load_time() {
        let mut manager = ScriptManager::new();
        manager.add(spec(1, "function broken("));
        let reports = manager.start(&context());
        let error = reports[0].error.as_deref().expect("error de sintaxis");
        assert!(error.contains("script_1.lua"), "lleva la ruta: {error}");
        assert!(reports[0].disabled);
    }

    #[test]
    fn lifecycle_functions_receive_their_arguments() {
        let source = r#"
            function start() log.info("inicio") end
            function update(dt) log.info("update " .. dt) end
            function fixed_update(dt) log.info("fixed " .. dt) end
            function on_collision(other) log.info("golpe " .. other) end
            function on_trigger(other) log.info("trigger " .. other) end
        "#;
        let mut manager = ScriptManager::new();
        manager.add(spec(1, source));
        assert_eq!(messages(&manager.start(&context())[0]), ["inicio"]);
        assert_eq!(messages(&manager.update(&context())[0]), ["update 0.5"]);
        assert_eq!(
            messages(&manager.fixed_update(&context())[0]),
            ["fixed 0.5"]
        );
        let collision = manager.event(
            1,
            &ScriptEvent::Collision {
                other: "Suelo".into(),
            },
            &context(),
        );
        assert_eq!(messages(&collision[0]), ["golpe Suelo"]);
        let trigger = manager.event(
            1,
            &ScriptEvent::Trigger {
                other: "Zona".into(),
            },
            &context(),
        );
        assert_eq!(messages(&trigger[0]), ["trigger Zona"]);
    }

    #[test]
    fn serialized_vars_override_the_script_defaults() {
        let mut script = spec(
            1,
            "velocidad = 5.0\nfunction start() log.info(velocidad) end",
        );
        script
            .vars
            .insert("velocidad".into(), ScriptValue::Number(8.0));
        let mut manager = ScriptManager::new();
        manager.add(script);
        assert_eq!(messages(&manager.start(&context())[0]), ["8.0"]);
    }

    #[test]
    fn the_script_cannot_open_files_or_processes() {
        let source = r#"
            function update(dt)
                log.info(tostring(io) .. "," .. tostring(os) .. "," .. tostring(require))
            end
        "#;
        let mut manager = ScriptManager::new();
        manager.add(spec(1, source));
        assert_eq!(messages(&manager.update(&context())[0]), ["nil,nil,nil"]);
    }

    #[test]
    fn an_infinite_loop_is_cut_and_disables_the_script() {
        let mut manager = ScriptManager::new();
        manager.add(spec(1, "function update(dt) while true do end end"));
        let reports = manager.update(&context());
        assert!(reports[0].disabled);
        assert!(
            reports[0]
                .error
                .as_deref()
                .unwrap_or_default()
                .contains("límite"),
            "el error explica el corte: {:?}",
            reports[0].error
        );
    }

    #[test]
    fn clearing_the_manager_destroys_the_instances() {
        let mut manager = ScriptManager::new();
        manager.add(spec(1, "function update(dt) end"));
        assert_eq!(manager.len(), 1);
        manager.clear();
        assert!(manager.is_empty());
    }
}
