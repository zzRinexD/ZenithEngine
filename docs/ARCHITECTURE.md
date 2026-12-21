# Arquitectura

Mapa del motor a día de hoy (hito 3d). Cada crate tiene una responsabilidad
única y `unsafe` se confina a `gn-rhi`.

Nombres (D65): Zenith Engine es el conjunto (motor, herramientas y repo);
GameNgine es el runtime (`gn-app`, `gn-player` en Fase 7); GameDitor es el
editor (`gn-editor`) y GameXplorer el gestor de proyectos. Los crates conservan
el prefijo `gn-`.

## Diagrama de dependencias

```
gn-app  ──► gn-platform ──► (winit)
   │  ──► gn-rhi ──► gn-log, gn-math(glam), ash, naga, gpu-allocator
   │  ──► gn-core (tiempo, cámara, handles)
   │  ──► gn-scene ──► gn-core, gn-math, hecs
   │  ──► gn-assets ──► gn-core, gn-math, gltf, image, base64
   └──► gn-log, gn-math

gn-editor ──► gn-rhi, gn-scene, gn-physics, gn-script, gn-platform,
              gn-core, gn-assets, gn-math, gn-i18n, eframe/egui, rfd
gn-physics ──► gn-scene, gn-math, rapier3d
gn-script  ──► gn-log, mlua (Lua 5.4 vendored)
```

## Crates

### `gn-log`
Logging (`tracing`) a consola y archivo, y contador de errores de validación.
`assert_clean` marca fallo (código de salida 1) si hubo errores de validación.

### `gn-math`
Reexporta `glam`. Todo el motor usa `gn-math`, no matemáticas propias.
Añade además `light_rotation_from_dir` (D63) y `light_view_proj` (matriz
ortográfica de la luz ajustada a una caja, D74).

### `gn-core`
Tiempo (`Time`), **cámara libre pura** (`camera::Camera`), **contador de FPS puro**
(`fps::FpsCounter`, reloj inyectado, fuente única consola/título, D52) y **almacén de
handles puro** (`store::{Handle,Store,Cache}`, generación + refcount + destrucción
diferida, D54; en 3c.6 `Cache` añade hits/revive y contadores). También define los
**marcadores** `MeshTag`/`MaterialTag` (handles tipados sin Vulkan) que usa `gn-scene`
(D55). Sin ECS.

### `gn-assets`
Carga manual de glTF en CPU (sin Vulkan, D53): `load_gltf` parsea GLB/JSON, resuelve
buffers propios (blob/data-URI/archivo externo relativo) y decodifica imágenes base color
bajo demanda (cabecera + límite 8192). `ModelData` con primitivas, materiales, imágenes,
nodos, AABB e `images_decoded`. `load_gltf_cached` reutiliza imágenes decodificadas por
hash del contenido codificado + sRGB (D56).

### `gn-platform`
Ventana, eventos e input (`winit`). Trait `App` (`on_start`, `on_event`,
`on_update`, `on_render`, `on_resize`, `on_occlusion`, `should_exit`,
`on_exit`). `ControlFlow::Wait`. `InputState` usa teclas **físicas** (`KeyCode`),
delta de ratón **raw** y rueda; al perder foco/minimizar se vacía el estado y se
libera el ratón. **Máquina de captura pura** `CaptureState` (D41): solo captura
con **botón derecho + foco**. `movement_axes(&keys, captured)` es la única fuente
de ejes de cámara (D57).

### `gn-rhi`
Interfaz de hardware de render sobre Vulkan. Todo el `unsafe` vive aquí.

| Módulo | Responsabilidad |
|---|---|
| `context` | Loader, instancia, validation layers + messenger, superficie, selección de GPU, dispositivo lógico y cola. `Drop`: superficie → device → messenger → instancia. |
| `allocator` | Envoltorio de `gpu-allocator`: `create_buffer`, `create_readback_buffer`, `destroy_buffer`, `read_bytes`, `write_bytes`, `allocated_bytes`. Se libera antes que el device. |
| `shader_compile` | WGSL → SPIR-V (naga). Usada por `build.rs` y por los tests. |
| `pipeline` | Pipeline gráfico del cubo: dynamic rendering, push constants (modelo), descriptor set layout 0 (UBO cámara) y 1 (textura+sampler), depth, culling, viewport/scissor dinámicos. `front_face` según la dirección de la proyección (D43). También genera mallas por código: `cube_vertices`/`cube_indices`, `plane_mesh` (plano XZ, CCW desde +Y, D64) y desde 5h `sphere_mesh`/`capsule_mesh` (normales suaves analíticas para los objetos creables del editor). |
| `grid_pipeline` | Rejilla por shader (D42/D107): triángulo de pantalla completa que corta el rayo de cada píxel con Y=0 (infinita, sin quad ni borde), `frag_depth` escrita para que la geometría la tape, alpha blending, depth test sin escritura, culling off y líneas multinivel con `fwidth`. |
| `line_pipeline` | Gizmo de ejes en el origen (LINE_LIST, longitud 2). |
| `shadow` | Mapa de sombras 4c.1: `Aabb` (caja envolvente), `ShadowPipeline` (solo profundidad, push constants de 128 B) y `ShadowDump` (lectura cruda). |
| `texture` | Textura 2D `R8G8B8A8_SRGB`, subida por staging, mipmaps por blit, sampler y textura procedural. |
| `uniform` | `CameraUniform` (std140, 816 B con el array de 8 luces y las matrices de sombra) + test de offsets. |
| `renderer` | Swapchain, frames en vuelo, depth, buffers de helpers/UBO, descriptor pool/sets, push constants, dibujo (mallas → rejilla → gizmo) y captura PNG. En 3c.6 **mallas, materiales y texturas** viven en `Cache<…>` sobre `Store` (D54/D55/D56): `upload_mesh`/`upload_material`/`upload_texture` dan handles fuertes, `DrawItem` los consume y `collect_resources` destruye diferidamente. Usa `gn_core::camera::Camera` para la vista. |
| `error` | `RhiError` y `Result`. |

Orden de destrucción global (de dentro hacia fuera):
`sampler → texturas → depth → buffers (index/vertex/UBO) → mallas recogidas en
cierre → descriptor sets de materiales → descriptor pool → pipeline → layout →
descriptor set layouts → allocator → device → messenger → surface → instance`.
Los recursos recogidos durante el frame se destruyen en cuanto `collect` los
devuelve (tras `device_wait_idle` y ≥ FIF+1 frames); los que quedan se recogen con
`collect_all()` en `Drop`. Tras destruir todo se emite `cierre_final` (0 bytes).

### `gn-scene`
ECS y escena (3a). `World` envuelve `hecs` y **no expone ningún tipo de `hecs`**
(D44): `Entity` es un newtype propio sobre `u32` con mapeo interno
`HashMap<u32, hecs::Entity>`. Componentes: `Transform` (local: traslación,
rotación, escala), `GlobalTransform` (Mat4), `Parent`/`Children`, `MeshRenderer`
(handles generacionales `Handle<MeshTag>`/`Handle<MaterialTag>`, D55) y `Name`.
Jerarquía con `set_parent`/`remove_parent` (rechaza ciclos y auto-parentesco),
`despawn` recursivo y `propagate()` (`GlobalTransform = padre * local`, iterativo
hasta estabilizar). `models()` devuelve las matrices globales de las entidades con
`MeshRenderer`; `instances()` devuelve `(Mat4, Handle<MeshTag>, Handle<MaterialTag>)`.

### `gn-assets`
Carga de glTF en CPU (sin Vulkan). `load_gltf(path) -> Result<ModelData, AssetError>`;
envuelve el crate `gltf` sin exponerlo (D49). Primitivas (pos+normal+uv, índices u32),
materiales (factor + textura base RGBA8), imágenes RGBA8, nodos (TRS local + jerarquía)
y AABB. Solo triángulos; `extensionsRequired` no soportado → error. Sin `unwrap`/`panic`.

### `gn-script`
Scripting del Modo Play sobre Lua 5.4 embebida (`mlua` con `vendored`), sin exponer
tipos de `mlua` (D108). `ScriptManager` guarda una instancia por componente Script,
cada una con su propia máquina de Lua y su tabla `_ENV` aislada; `start`, `update(dt)`,
`fixed_update(dt)` y los eventos `on_collision`/`on_trigger`/`on_collision_exit`/
`on_trigger_exit` se llaman si el script los define. Las llamadas no comparten memoria
con el anfitrión: reciben un `FrameContext` (delta, tiempo, entrada, entidades) y
devuelven `HostCommand`s (mover, rotar, escalar, renombrar, velocidad, impulso, fuerza)
y `LogMessage`s. La API Lua (`entity`, `physics`, `input`, `world`, `time`, `log`,
`audio`, `isolation`) se construye por instancia; el entorno está enjaulado (sin
`io`/`os`/`package`/`debug`) y con tope de instrucciones. Un error de sintaxis o
ejecución desactiva solo esa instancia hasta parar el Play. `detect_public_vars`
inspecciona el nivel superior en un entorno aislado y devuelve las globales
number/boolean/string (ignora funciones, tablas, la API del motor y lo que empieza
por `_`).

La comunicación entre instancias se gobierna con `isolation(0..4)` (D121): cada
script tiene su nivel (0 hermético por defecto, 4 abierto) en un registro
compartido. `world.find(...):get_script(ruta)` devuelve un proxy con metatabla que
comprueba el nivel en cada acceso (lectura >= 1, mensajes >= 2, llamadas >= 3,
escritura = 4), y `entidad:send(msg, dato)` encola mensajes para los scripts de esa
entidad con nivel >= 2 que definan `on_message`. Solo cruzan number/string/boolean;
las operaciones bloqueadas avisan por `log.warn` sin panic.

La salida se gobierna aparte con `reach(0..2)` (D122), también por instancia y con 0
por defecto: reach(0) bloquea toda interacción externa (`get_script`, `send` y
accesos por proxy), reach(1) respeta el isolation del destino y reach(2) lo ignora
(soberano, incluso sobre isolation(0)). El isolation del llamante no limita su
salida: un script en isolation(0) con reach(1) puede controlar a otro en
isolation(3), mientras el destino (reach 0) no puede tocarlo.

`entity` expone además sub-tablas de componentes (D123) con el mismo proxy
reactivo: `entity.collider` (`offset`, `scale`, `is_trigger`), `entity.light`
(`color`, `intensity`, `range`) y `entity.physics` (`use_gravity`, `mass`,
`pushable`), o nil si la entidad no tiene el componente. Las escrituras se
convierten en `HostCommand`s: el `PlayMode` actualiza el componente del mundo
efímero y reconstruye el collider/cuerpo de Rapier en el mismo paso, mientras el
renderer relee las luces cada frame.

### `gn-app`
Punto de entrada y demo. `cli` (argumentos), `pixel` (conversión lineal→sRGB),
`main` (bucle `App`, captura y verificación). Construye la lista de modelos por
frame (desde `gn-scene` en modo `--scene hierarchy`, o la demo de un/dos cubos).
`--debug-reload N` recarga el modelo COMPLETO (malla+material+textura) N veces.
Tests en `tests/capture.rs`.

## Flujo de un frame

1. `acquire_next_image` (semáforo de acquire por frame en vuelo).
2. Barrera `UNDEFINED → DEPTH_ATTACHMENT_OPTIMAL` (depth) y
   `UNDEFINED → COLOR_ATTACHMENT_OPTIMAL` (color).
3. `cmd_begin_rendering` (color + depth), push constants, draw indexado del cubo.
   Si hay helpers: draw de la rejilla (triángulo de pantalla completa) y del
   gizmo (líneas).
4. Barrera `COLOR_ATTACHMENT_OPTIMAL → TRANSFER_SRC_OPTIMAL` (si hay captura) y
   copia a readback.
5. Barrera a `PRESENT_SRC_KHR`, submit, present (semáforo por imagen).

## Mapa de sombras (4c.1 a 4c.5, D74 a D78)

- `Renderer::record_shadow_pass` (`gn-rhi`) graba el pase de profundidad desde
  la luz ANTES del pase principal, solo con luz direccional activa y sombras
  habilitadas: ciega el mapa **4096² D32_SFLOAT**, dibuja todas las mallas
  válidas con `ShadowPipeline` (push constants de 128 B: modelo +
  `light_view_proj`) y lo deja en `SHADER_READ_ONLY_OPTIMAL`.
- **Un mapa por frame en vuelo** (2): evita que el frame N+1 reescriba el mapa
  que la GPU aún lee para el frame N. Las imágenes se crean ya en
  `SHADER_READ_ONLY_OPTIMAL` con fondo 1.0.
- El shader principal (`triangle.wgsl`) muestrea el mapa con sampler de
  comparación LINEAR si el formato lo soporta y NEAREST con aviso si no
  (`LESS_OR_EQUAL`, borde blanco) y aplica `shadow` solo al término
  direccional; el ambiente no se sombrea. PCF con disco Vogel de 32 taps
  dentro de la huella `--shadow-pcf` por `--shadow-spread` (D78), duro con
  `--shadow-pcf 0`. Bias en unidades de mundo:
  `min(0.01 + 0.02·min(tanθ, 2) + r·texel·tanθ, 0.05)`.
- **4c.4 (D77):** `--shadow-spread` (por defecto 2.0) separa los taps del PCF
  en `triangle.wgsl`: `tap_uv = uv + (i,j)·texel·spread`. La regla, en
  `validate_shadow_filter` (`cli.rs`), es spread ∈ 1..=6 y, con PCF ≥ 1,
  `pcf·spread ≤ 6`. El UBO de sombras mide 352 B y lleva el spread en
  `shadow_pcf.w`. El sesgo pasa a ser de plano receptor analítico, con
  clamp de pendiente tanθ ≤ 5 y bias restante máximo 0.05.
  Detalles, mediciones y limitaciones: D77.
- **4c.5 (D78):** el mapa pasa a 4096² y los taps de rejilla de D76/D77 pasan a
  un disco Vogel fijo de 32 taps, con la huella `2·r·spread` en texels de
  4096 para conservar la anchura de penumbra en mundo; con `r=0` el tap se
  centra en su texel y la sombra sigue dura. El sampler lineal se comprueba
  al crearlo y cae a NEAREST con aviso si falta soporte. Detalles, causa,
  coste medido y limitaciones: D78.
- **4e (D105):** el shader suma hasta 8 luces direccionales
  (`MAX_DIRECTIONAL_LIGHTS` en `uniform.rs`, UBO de 816 B con los
  arrays `lights_dir`/`lights_color`; la intensidad viaja en el `w`
  del color y el slot de sombra de cada luz en el `w` de su dirección)
  y el ambiente se suma una sola vez. Cada luz marcada proyecta su
  propia sombra en su propio mapa de 4096² (tope
  `MAX_SHADOW_LIGHTS = 4`, con matriz luz y parámetros de bias por
  slot en el UBO; si ninguna está marcada no hay pases).
  `Renderer::set_lights` recorta a 8 luces y a 4 con sombra con un
  aviso único por racha en cada caso.
- La matriz de la luz se calcula por frame en CPU:
  `gn_math::light_view_proj(dir, (min,max))` sobre la unión de las cajas locales
  de las mallas transformadas por su matriz de modelo (`GpuMesh::bounds`).
- Los mapas nacen bajo demanda por slot de sombra (2 al arrancar,
  128 MiB; hasta 512 MiB con 4 slots) y se destruyen al cerrar. Su
  contenido se cachea por huella (dirección de la luz, caja de la
  escena e ítems que proyectan): sin cambios en la huella el pase
  no se repite, aunque la cámara se mueva; el volcado fuerza el
  pase del slot 0. Es la caché 4c.6 parcial (los mapas no se
  liberan al bajar el número de luces con sombra).
  `--debug-dump-shadowmap <ruta>` lo copia a un fichero f32 LE crudo
  (4096×4096, sin cabecera). `--no-shadows` apaga el pase y el muestreo.

## Escena y rejilla

- La cámara libre (`gn-core`) vive **fuera** del renderer; el renderer recibe la
  `Camera` y construye la vista/ubo de cámara por frame.
- La rejilla del mundo es infinita de verdad (D107, sustituye el quad finito
  de D42): un triángulo de pantalla completa reconstruye el rayo de cada píxel
  con `inv(view_proj)` y lo corta con Y=0, así que llega hasta el horizonte sin
  borde; escribe `frag_depth` para que los objetos la sigan tapando.
  `--no-helpers` desactiva rejilla y gizmo (regresión de goldens 2c con
  proyección Y-down, D43).
- La escena (`gn-scene`) vive fuera del renderer: `gn-app` construye la lista de
  matrices de modelo por frame y la pasa a `Renderer::render(..., draw_items)`. El
  renderer ya no tiene lista fija de objetos; dibuja una instancia por modelo con
  push constants. La cámara libre también queda fuera del ECS (D46).
- **Convención única (D47):** proyección Y-up + viewport positivo + front_face
  CCW. `--no-helpers` solo apaga rejilla/gizmo; `--no-grid` apaga solo la rejilla.
- **Present mode (D49):** `--no-vsync` usa MAILBOX/IMMEDIATE (con fallback FIFO y
  aviso). El render registra frame time medio y p99 en ventanas de 10 s.
- **Malla/material/textura (3c.5/3c.6):** `upload_mesh`/`upload_material`/
  `upload_texture` devuelven handles fuertes de `Cache`/`Store`. `DrawItem { mesh,
  material, model }` usa handles de malla y material; el material sostiene un
  handle fuerte a su textura. Un handle inválido se omite con un aviso por clave.
  La destrucción es diferida real para los tres almacenes: `collect_resources`
  por frame y `collect_all()` al cerrar; los materiales liberan su descriptor set.
- **Escenas de demostración:** `--scene hierarchy` (3a) crea la jerarquía padre/hijo/nieto;
  `--scene shadows` (4a.5) crea el plano 10x10 en y=0 (malla `plane_mesh`, material de
  damero) más un cubo apoyado (base y=0) y otro flotante (base y=2, en (-2,·,-1)). En
  `shadows` la rejilla del visor se apaga (z-fighting con el plano en y=0) y el gizmo se
  mantiene; cámara por defecto (0,12,6), yaw 0, pitch ≈ -1.107. Sin sombras todavía: el
  4c las añade. Golden `shadows_900x600.png` y bloques de medición en D64.
- **Modelo (3b/3c.5):** `--model <ruta>` carga vía `gn-assets`, sube
  mallas/materiales/texturas a GPU, crea la escena (`spawn_model`) y encuadra la
  cámara por AABB (near ∝ radio). `--debug-reload N` repite el ciclo completo.

## Mallas, materiales y texturas: destrucción diferida (3c.5/3c.6)

- `GpuMesh { vertex, index, index_count }`, `GpuMaterial { set, color, texture }`
  y `Texture` viven en `Cache<…>` sobre `Store` (FIF=2). El cubo, el material y la
  textura procedural son slots 0 con handles fuertes que nunca se sueltan.
- `gn-scene::MeshRenderer` guarda handles de **marcador** (`MeshTag`/`MaterialTag`)
  definidos en `gn-core`; `gn-rhi` los alias a `Mesh`/`Material` y resuelve con
  `Store::get_by_key`, sin castear ni tocar contadores.
- Cada `render()` incrementa `frame_counter`, marca retirados (`strong == 0`) y
  recoge con `collect(frame_actual)`. `can_destroy` exige retiro + FIF + 1 frames
  estrictos. Antes de liberar se hace `device_wait_idle()`; solo se destruye lo
  devuelto por `collect`. En `Drop`, `device_wait_idle()` + `collect_all()`.
- Los materiales recogidos liberan su descriptor set (`FREE_DESCRIPTOR_SET`) y
  sueltan su textura; la textura se retira en el siguiente `collect` si ya no hay
  materiales vivos. El pool no se agota tras 1000 cargas/descargas.
- Logs `mallas|materiales|texturas: evento=base|carga|soltar|cierre|cierre_final
  vivas=… en_cola=… destruidas=… bytes=… inserted=… collected=… reutilizados=…
  revividos=…` (bytes = suma de asignaciones vivas de `gpu-allocator`;
  `cierre_final` = 0). `--debug-stale-mesh` inyecta un handle obsoleto y comprueba
  el aviso único.

## Caché por contenido y unload_model (3c.6)

- `gn_core::Cache<K,T>` añade `hit`, `insert`, `collect`, `collect_all` y contadores
  `reused`/`revived` (hits de caché y recursos retirados revividos).
- Claves: textura = `(content_hash(RGBA), sRGB)`; material = `(clave textura,
  base_color_factor)`; malla = `content_hash(vértices + índices)`.
- `gn-assets::load_gltf_cached(path, &mut ImageCache)` reutiliza imágenes
  decodificadas por hash del contenido codificado + sRGB; si no está, decodifica;
  si está retirada, revive.
- `Renderer::upload_texture/upload_material/upload_mesh` consultan la caché antes
  de crear; un hit no sube nada y no decodifica.
- `DemoApp::unload_model` suelta escena y handles de material; la destrucción GPU
  sigue diferida (FIF+1). `--debug-double-load`, `--debug-reload-fast N` y
  `--debug-reload N` ejercen reuse/revive/recreate.
- Logs con `reutilizados`/`revividos`; `cierre_final` = 0 bytes.

## Input y captura (3d)

- `InputState.keys` se registra siempre (teclas físicas), para atajos futuros del
  editor.
- Modelo de nivel (D72, reemplaza D69/D70): la captura no borra ni ignora las
  teclas guardadas; una W mantenida desde antes mueve en cuanto hay captura,
  como en un motor normal.
- `gn_platform::movement_axes(&keys, captured)` es la única fuente de ejes de
  cámara: con `captured=false` devuelve cero; con `true` mapea W/S, A/D,
  Espacio/Ctrl/C y Shift.
- Cámara de vuelo (D73): W/S en la dirección de la mirada (incluye pitch), A/D
  laterales horizontales, Espacio/E sube y Control/C/Q baja en el eje Y del
  mundo; Shift acelera. Varias teclas de la misma dirección no se suman.
- La mirada con ratón solo acumula delta cuando `mouse_captured` (`device_event`),
  así que ya estaba condicionada.
- `release_all()` al perder foco/oclusión vacía `keys` y libera la captura; Esc
  conserva su semántica.
- Reintento y watchdog de captura (D71): si el botón derecho sigue físicamente
  apretado (`DeviceEvent::Button`) y la ventana recupera el foco, se reintenta la
  captura sin exigir soltarlo; un fallo de `set_cursor_grab` ya no olvida el
  botón. En `about_to_wait`, una captura activa sin foco real se libera (evento
  `Focused(false)` perdido). La escucha de eventos de dispositivo es dinámica
  (D79): sin foco solo sigue activa mientras el botón derecho sigue pulsado,
  para enterarse de la suelta fuera de la ventana y no recapturar al volver si
  ya se soltó.
- `gn-app` usa `movement_axes` y construye `CameraInput`; no lee teclas
  directamente.
## Redibujado bajo demanda (3e)

- `gn_core::redraw::RedrawState` acumula frames pendientes por motivo; `should_render` consume uno; `request_at` programa wakeup.
- `gn-platform::Host` usa OnDemand por defecto: FocusPolicy limita frecuencia; minimizada conserva pendientes; al volver pide OsRepaint; sin pendientes usa Wait.
- `App::redraw_request` permite al App pedir SceneChanged/Input; gn-app marca Input con captura y ejes no nulos o delta de raton.
- `camera_dt` limita dt a 1/60 s al salir de reposo (D58; `crates/gn-core/src/redraw.rs`, `camera_dt` clampea a `1.0 / 60.0`).
- Acción sostenida (D67, implementada en 3e.7): `HeldActions` es un conjunto de `HeldAction` con nombre (hoy `CameraNav`) en `gn-core`. Mientras haya alguna, `plan_from_host_state` devuelve `Poll` y `should_render_with` dibuja siempre; al soltar la última se registra un motivo Input, hay 250 ms de margen y luego reposo. El Host adquiere al empezar la captura y libera al terminar, y `release_all` cubre foco perdido, cierre, salida y fallo de captura. `--debug-no-hold` desactiva la regla para comparar.
## Iluminación (4a y 4e)

- `DirectionalLight` (gn-scene) + `lambert`/`normal_matrix` CPU de referencia. Desde 4e el componente lleva además `casts_shadow` y el mundo se recorre entero con `World::directional_lights()` (aditivo; `directional_light()` sigue devolviendo la primera).
- `CameraUniform` con luz y sombras; shader Lambert en lineal sumando hasta 8 luces (816 B desde 4e, con hasta 4 sombras simultáneas); texturas/materiales sin cambios. Sin tratamiento de sobreexposición: la suma es lineal y la saturación llega solo al codificar la salida (D105).
- `--no-light` deja el render como 3e; `--light-dir/--light-intensity/--ambient` configuran la primera luz. `--extra-light <dir;int;color;0|1>` (repetible, 4e) añade contraluces para generar escenas con varias luces y goldens.
- `--light-dir x,y,z`: dirección de propagación, vector no nulo y finito; se normaliza internamente; por defecto `(0.4,-1,0.3)`. `gn-math::light_rotation_from_dir` convierte la dirección a `Quat` (-Z local → `dir.normalize()`); el Host solo inserta el `Transform`. (D63.)
- El plano de `--scene shadows` recibe Lambert como cualquier malla (normal +Y): con la luz por defecto su factor es f = 0.15 + 0.85·(1/√1.25) ≈ 0.9103.

## Editor (5a-5g, hecho)

- Crate `gn-editor` (GameDitor, D80): ventana eframe/egui con backend wgpu
  (Vulkan vía wgpu-hal; el dispositivo de la UI es independiente del de
  `gn-rhi`). Tres paneles (Jerarquía, Explorador y Componentes) alrededor
  del Viewport central; el Explorador es un marcador. Todo texto visible pasa por
  `gn-i18n` (claves `TextKey`, español inicial).
- Tema y distribución (5f, D103): `gn-editor/src/theme.rs` centraliza
  la paleta (base `#121212`, texto `#EDEDED`, único acento `#3B82F6`
  con texto oscuro encima para superar 4.5:1, capas de fondos, colores
  de eje), la jerarquía tipográfica con la Inter incrustada (Regular y
  SemiBold en `assets/fonts/` con su OFL) y el estilo global
  (`interaction.selectable_labels = false`: las etiquetas no se
  seleccionan con el ratón). `gn-editor/src/layout.rs` calcula los
  rectángulos de los cinco paneles desde el tamaño de la ventana
  (menú `max(alto/24, 30 pt)`, laterales 3/16 del ancho, Explorador
  1/4 del alto solo bajo el Viewport, sin bordes arrastrables); la
  ventana se compone asignando scopes sobre esos rects, sin
  `egui::Panel` (su PanelState realimentaba el borde derecho del
  Viewport durante los arrastres, medido en logs de renders).
- Deshacer/rehacer (5g, D104): `gn-editor/src/history.rs` guarda el
  historial lineal de comandos (foto exacta antes/después del
  `Transform` local, `HISTORY_LIMIT = 100`, atajos puros
  Ctrl+Z/Ctrl+Y/Ctrl+Shift+Z). Los comandos referencian entidades por
  `StableEntityId` lógico, que el editor resuelve contra su registro
  al aplicar: al recrear una entidad (deshacer un borrado en 5h) la
  misma clave se remapea al handle nuevo y los comandos anteriores
  la siguen encontrando. Crear, eliminar y reparentar serán
  variantes más de `Command` sobre este mismo historial.
- Jerarquía (5d, D101): árbol clicable de las entidades del `World` con
  selección compartida con el Viewport, el Inspector, el contorno y el
  gizmo (una sola `Selection`, sin selección paralela). El módulo puro
  `gn-editor/src/hierarchy.rs` decide la lista visible
  (`visible_rows(world, estado)`: orden en profundidad, profundidad y
  plegados, con `rows(world)` como atajo sin plegar), el tipo de icono
  por entidad (`icon_kind`: malla, luz o vacía) y el nombre a mostrar
  (`display_label`, con «Sin nombre» por gn-i18n si no tiene nombre);
  el estado de plegado vive en `HierarchyState`. La flecha pliega y
  despliega sin cambiar la selección; si la selección queda oculta, la
  fila del ancestro plegado la marca (punto y flecha naranjas, tooltip
  «Contiene la selección»). Los iconos de malla, luz y vacía se dibujan
  con el painter de egui (cubo isométrico de tres caras, sol con rayos
  y círculo hueco), sin glifos de fuente. La luz, sin malla, ya se
  selecciona desde aquí; sigue sin contorno (con marcador y gizmo
  desde 5e). Pasar el cursor
  por las filas no ensucia el Viewport; seleccionar marca
  `viewport_dirty` y repinta una vez (bajo demanda, como el resto).
- El Viewport renderiza offscreen con `gn-rhi` (`Context::new_headless` +
  `Renderer::new_headless` + `render_offscreen_with_outline`): mismas pasadas que el
  runtime, imagen leída a CPU por frame pedido y subida como textura a
  egui. Bajo demanda: solo se repinta con la cámara en movimiento, resize
  o cambio de selección; navegando con click derecho se pide repintado
  continuo (equivalente a la acción sostenida de `gn-app`).
- Cámara del Viewport: click derecho + WASD reutilizando
  `movement_axes`/`InputState`/`Camera` puros; el cursor se captura con
  `CursorGrab::Locked` y se oculta mientras dura la navegación (D83).
- Selección por click en el Viewport (`gn-editor/src/selection.rs`): pass
  de picking en GPU (`render_picking`, color plano por entidad en destino
  UNORM) ejecutado solo al hacer click; el `Entity` generacional vive en
  `Selection` y se valida contra el `World` cada frame. Desde 5d la
  Jerarquía selecciona sobre esa misma `Selection` (incluidas las
  entidades sin malla, como la luz, que el picking nunca recoge).
- Contorno de la selección **perpetuo** (D94, vigente): se renderiza la
  silueta completa de la entidad seleccionada sin test de profundidad y
  un pass a pantalla completa en `gn-rhi` la dilata 2 px pintando el
  anillo **siempre encima de todo**, sin comparar profundidades. Las
  reglas anteriores por oclusión/contacto (D88-D93) quedan como histórico.
- Inspector (etapas 3 de 5a y 5b, D95/D96): Componentes muestra el nombre
  de la selección y una sección plegable por componente presente, al
  estilo Unity (Transform primero siempre; Malla y Luz direccional en
  solo lectura si la entidad los tiene). El Transform edita Posición,
  Rotación y Escala (X/Y/Z en una línea, letra de eje en color) por
  teclado y arrastre, con botón Restablecer en su cabecera. La rotación
  se muestra en grados (convención YXZ, pitch limitado a ±90 grados)
  aunque el motor guarda el cuaternión; la escala solo admite valores
  finitos mayores que cero (0 y negativos rechazados, ver D96). La
  edición son operaciones puras sobre el `Transform` local
  (`gn_editor::inspector::set_position`/`set_rotation_degrees`/
  `set_scale`/`reset_transform`; la global se deriva con `propagate()`),
  listas para envolverse en undo; al aplicar se reconstruyen los ítems
  de dibujo y se invalida la caché de picking. Valores no finitos se
  rechazan sin tocar el mundo.
- Gizmo del Viewport (5c, D97-D99): overlay 2D de egui pintado tras la
  textura del Viewport (`gn-editor/src/gizmo.rs`), fuera del render de
  `gn-rhi` (la textura offscreen no cambia). Tres herramientas con
  botones sobre el Viewport y atajos W/E/R (solo con el puntero sobre
  el Viewport): Mover por ejes globales, Rotar con elipses en pantalla
  y rotación global en cuaterniones (sin pasar por los ángulos del
  Inspector) y Escalar sobre los ejes locales de la entidad, con
  manija central. Las operaciones puras nuevas sobre el mundo son
  `gn_editor::inspector::set_global_position`,
  `set_global_rotation` y `set_scale_components`: reescriben el
  `Transform` local desde un objetivo global y propagan; al aplicar
  se reconstruyen los ítems de dibujo y se invalida la caché de
  picking, igual que las ediciones del Inspector. Cada arrastre es
  una sola operación lógica (foto inicial al agarrar y objetivo
  absoluto por frame), preparada para agruparse en undo cuando exista.
- Luz en el mundo 3D (5e, D102): cada `DirectionalLight` se dibuja en
  el mismo overlay 2D de egui como un disco solar con una flecha en su
  dirección global (tamaño constante en pantalla, siempre encima; la
  geometría es pura: `GizmoView::light_marker`, `hit_light_marker` y
  `light_markers` en `gn-editor/src/gizmo.rs`, con la posición y la
  dirección de la `GlobalTransform`, también con padre). Prioridad de
  click en el Viewport: gizmo agarrado, marcador de luz, picking GPU
  de mallas. La luz seleccionada tiene gizmo de Mover y Rotar (mismas
  operaciones globales de 5c) y nunca de Escalar: qué propiedades del
  `Transform` tienen sentido por entidad lo decide la función pura
  `World::transform_properties` de `gn-scene` (posición y rotación
  siempre; escala nunca con luz direccional), consumida por Inspector
  (sin fila de Escala para la luz; Restablecer solo toca lo mostrado,
  vía `reset_transform_shown`), gizmos (sin manijas de escala) y el
  botón/tecla de Escalar (deshabilitados con la luz). Mover una luz no
  re-renderiza la textura (solo cambia el overlay); rotarla sí
  (cambia dirección, iluminación y sombra). La luz de la demo vive en
  (2.2, 1.6, 0) con su dirección intacta de 5c.1.
- Varias luces en el editor (4e etapa 2, D105): el Viewport pasa
  TODAS las luces del mundo al renderer (con su marca de sombra)
  en cada render; cada luz se selecciona por su marcador con la
  prioridad de D102 y Escalar deshabilitado con cualquiera. El
  Inspector edita color, intensidad y la casilla «Proyecta sombra»
  de la luz con undo (`Command::SetLightProperties`), valida
  finitos e intensidad >= 0 y agrupa por interacción como el
  Transform. El flag de arranque `--second-light` añade una
  contraluz con sombra a la demo sin cambiarla por defecto. Con la
  caché de mapas, mover una luz no regraba sombras (su posición no
  entra en la huella) y editarla sí actualiza los slots afectados.
- Crear y eliminar (5h, D106): menú contextual de la Jerarquía
  (click derecho en fila o espacio vacío) para crear Cubo, Esfera,
  Cápsula, Plano y Luz direccional (deshabilitada con 8) en la raíz
  a (0, 0.5, 0), y «Eliminar» sobre una fila, que borra la entidad
  y toda su descendencia. Son comandos del historial con
  instantánea completa e ids estables (`CreateEntity`/
  `DeleteEntities`, registro único `StableRegistry`): deshacer un
  borrado recrea el árbol exacto con sus claves, y crear/eliminar
  muchas veces no deja memoria GPU sin liberar (mallas compartidas
  por contenido). El flag `--demo-hierarchy` añade un Padre con
  dos hijos solo a esa sesión.
  Las filas del Inspector deciden en línea o apilado por fila con
  el texto real de sus valores (sin saltos durante la interacción)
  y las cabeceras de sección llevan color explícito `TEXT_NORMAL`
  (el `strong` sin color resolvía al fg del widget activo, oscuro
  de selección, invisible sobre el panel; D105).
- Pendiente tras la 5e (ver `docs/ROADMAP.md`): otros tipos de luz
  (puntual, foco), luz ambiental como componente propio (hoy es el
  parámetro `--ambient`), componente cámara (usará
  `transform_properties`), gizmo para intensidad y color,
  redimensionar el ancho
  del panel Componentes, contraste dinámico del outline, extras del
  gizmo y de la Jerarquía (manijas de plano en Mover, conmutador
  Global/Local, renombrar, crear, borrar, duplicar, reparentar
  arrastrando, multiselección, buscador, menú contextual),
  undo/redo, guardar y cargar escenas, Explorador con
  archivos y añadir/quitar componentes.
## Scripting del Modo Play (`gn-script`, D108)

- Dos piezas separadas: el componente `Scripts(Vec<ScriptEntry>)` en `gn-scene`
  (ruta relativa del `.lua` + `vars` personalizadas, serializado en `.zen`) y la
  ejecución en `gn-script`.
- El editor crea el `ScriptManager` al arrancar el Play (una instancia por
  componente Script) y lo destruye al parar (F5, Esc o Stop). En modo edición no
  existe ninguna máquina de Lua.
- Cada llamada entrega un `FrameContext` (foto del mundo y de la entrada) y
  recoge órdenes y logs: `PlayMode` aplica las órdenes al mundo efímero y a
  Rapier (velocidad, impulso, fuerza) y reparte los eventos de colisión.
- `update(dt)` una vez por frame; `fixed_update(dt)` por paso fijo de 1/60 s
  antes de `physics.step`; tras el paso, los contactos/disparadores Started de
  Rapier se traducen a nombres de entidad y se entregan a las dos partes como
  `on_collision`/`on_trigger`. Los Stopped se reparten igual como
  `on_collision_exit`/`on_trigger_exit` desde `collision_exits`/`trigger_exits`.
- Aislamiento entre scripts (D121): `isolation(level)` fija el nivel 0..4 de la
  instancia (0 por defecto); `get_script` y `send` respetan ese nivel en tiempo
  real y avisan por log cuando bloquean una operación.
- Alcance de salida (D122): `reach(level)` fija 0..2 (0 por defecto). En 0 el
  script no interactúa con otros; en 1 se respeta el isolation del destino; en 2
  se ignora. isolation gobierna la entrada y reach la salida.
- Errores: se capturan, se registran y el último se muestra en la barra de
  estado; solo la instancia rota se desactiva hasta parar el Play.
- Variables públicas: el Inspector ejecuta el nivel superior en un entorno
  aislado (con la API inerte), lista las globales simples y cachea el resultado
  por ruta; el botón ↻ invalida la caché. Los valores personalizados se guardan
  en `ScriptEntry.vars` y se inyectan en la instancia antes de `start()`.
