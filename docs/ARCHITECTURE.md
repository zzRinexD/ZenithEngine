# Arquitectura

Mapa del motor a día de hoy (hito 2e). Cada crate tiene una responsabilidad
única y `unsafe` se confina a `gn-rhi`.

## Diagrama de dependencias

```
gn-app  ──► gn-platform ──► (winit)
   │  ──► gn-rhi ──► gn-log, gn-math(glam), ash, naga, gpu-allocator
   │  ──► gn-core (tiempo, cámara)
   │  ──► gn-scene ──► gn-math, hecs
   │  ──► gn-assets ──► gn-math, gltf, image, base64
   └──► gn-log, gn-math
```

## Crates

### `gn-log`
Logging (`tracing`) a consola y archivo, y contador de errores de validación.
`assert_clean` marca fallo (código de salida 1) si hubo errores de validación.

### `gn-math`
Reexporta `glam`. Todo el motor usa `gn-math`, no matemáticas propias.

### `gn-core`
Tiempo (`Time`), **cámara libre pura** (`camera::Camera`), **contador de FPS puro**
(`fps::FpsCounter`, reloj inyectado, fuente única consola/título, D52) y **almacén de
handles puro** (`store::{Handle,Store,Cache}`, generación + refcount + destrucción
diferida, D54). Sin ECS.

### `gn-assets`
Carga manual de glTF en CPU (sin Vulkan, D53): `load_gltf` parsea GLB/JSON, resuelve
buffers propios (blob/data-URI/archivo externo relativo) y decodifica imágenes base color
bajo demanda (cabecera + límite 8192). `ModelData` con primitivas, materiales, imágenes,
nodos, AABB e `images_decoded`.

### `gn-platform`
Ventana, eventos e input (`winit`). Trait `App` (`on_start`, `on_event`,
`on_update`, `on_render`, `on_resize`, `on_occlusion`, `should_exit`,
`on_exit`). `ControlFlow::Wait`. `InputState` usa teclas **físicas** (`KeyCode`),
delta de ratón **raw** y rueda; al perder foco/minimizar se vacía el estado y se
libera el ratón. **Máquina de captura pura** `CaptureState` (D41): solo captura
con **botón derecho + foco**.

### `gn-rhi`
Interfaz de hardware de render sobre Vulkan. Todo el `unsafe` vive aquí.

| Módulo | Responsabilidad |
|---|---|
| `context` | Loader, instancia, validation layers + messenger, superficie, selección de GPU, dispositivo lógico y cola. `Drop`: superficie → device → messenger → instancia. |
| `allocator` | Envoltorio de `gpu-allocator`: `create_buffer`, `create_readback_buffer`, `destroy_buffer`, `read_bytes`, `write_bytes`. Se libera antes que el device. |
| `shader_compile` | WGSL → SPIR-V (naga). Usada por `build.rs` y por los tests. |
| `pipeline` | Pipeline gráfico del cubo: dynamic rendering, push constants (modelo), descriptor set layout 0 (UBO cámara) y 1 (textura+sampler), depth, culling, viewport/scissor dinámicos. `front_face` según la dirección de la proyección (D43). |
| `grid_pipeline` | Rejilla por shader (D42): quad en Y=0 (snap 10, ±1000), alpha blending, depth sin escritura, culling off, líneas con `fwidth` y fade por distancia. |
| `line_pipeline` | Gizmo de ejes en el origen (LINE_LIST, longitud 2). |
| `texture` | Textura 2D `R8G8B8A8_SRGB`, subida por staging, mipmaps por blit, sampler y textura procedural. |
| `uniform` | `CameraUniform` (std140, 208 B) + test de offsets. |
| `renderer` | Swapchain, frames en vuelo, depth, vertex/index/UBO buffers, descriptor pool/sets, textura, push constants, dibujo (cubo → rejilla → gizmo) y captura PNG. Usa `gn_core::camera::Camera` para la vista. |
| `error` | `RhiError` y `Result`. |

Orden de destrucción global (de dentro hacia fuera):
`sampler → textura → depth → buffers (index/vertex/UBO) → descriptor pool →
pipeline → layout → descriptor set layouts → allocator → device → messenger →
surface → instance`.

### `gn-scene`
ECS y escena (3a). `World` envuelve `hecs` y **no expone ningún tipo de `hecs`**
(D44): `Entity` es un newtype propio sobre `u32` con mapeo interno
`HashMap<u32, hecs::Entity>`. Componentes: `Transform` (local: traslación,
rotación, escala), `GlobalTransform` (Mat4), `Parent`/`Children`, `MeshRenderer`
(índices de malla/material) y `Name`. Jerarquía con `set_parent`/`remove_parent`
(rechaza ciclos y auto-parentesco), `despawn` recursivo y `propagate()`
(`GlobalTransform = padre * local`, iterativo hasta estabilizar). `models()`
devuelve las matrices globales de las entidades con `MeshRenderer`.

### `gn-assets`
Carga de glTF en CPU (sin Vulkan). `load_gltf(path) -> Result<ModelData, AssetError>`;
envuelve el crate `gltf` sin exponerlo (D49). Primitivas (pos+normal+uv, índices u32),
materiales (factor + textura base RGBA8), imágenes RGBA8, nodos (TRS local + jerarquía)
y AABB. Solo triángulos; `extensionsRequired` no soportado → error. Sin `unwrap`/`panic`.

### `gn-app`
Punto de entrada y demo. `cli` (argumentos), `pixel` (conversión lineal→sRGB),
`main` (bucle `App`, captura y verificación). Construye la lista de modelos por
frame (desde `gn-scene` en modo `--scene hierarchy`, o la demo de un/dos cubos).
Tests en `tests/capture.rs`.

## Flujo de un frame

1. `acquire_next_image` (semáforo de acquire por frame en vuelo).
2. Barrera `UNDEFINED → DEPTH_ATTACHMENT_OPTIMAL` (depth) y
   `UNDEFINED → COLOR_ATTACHMENT_OPTIMAL` (color).
3. `cmd_begin_rendering` (color + depth), push constants, draw indexado del cubo.
   Si hay helpers: draw de la rejilla (quad) y del gizmo (líneas).
4. Barrera `COLOR_ATTACHMENT_OPTIMAL → TRANSFER_SRC_OPTIMAL` (si hay captura) y
   copia a readback.
5. Barrera a `PRESENT_SRC_KHR`, submit, present (semáforo por imagen).

## Escena y rejilla

- La cámara libre (`gn-core`) vive **fuera** del renderer; el renderer recibe la
  `Camera` y construye la vista/ubo de cámara por frame.
- La rejilla "infinita" es una ilusión por desvanecimiento (D42): un quad en
  Y=0 con snap a 10 y fade por distancia; `--no-helpers` desactiva rejilla y
  gizmo (regresión de goldens 2c con proyección Y-down, D43).
- La escena (`gn-scene`) vive fuera del renderer: `gn-app` construye la lista de
  matrices de modelo por frame y la pasa a `Renderer::render(..., models)`. El
  renderer ya no tiene lista fija de objetos; dibuja una instancia por modelo con
  push constants. La cámara libre también queda fuera del ECS (D46).
- **Convención única (D47):** proyección Y-up + viewport positivo + front_face
  CCW. `--no-helpers` solo apaga rejilla/gizmo; `--no-grid` apaga solo la rejilla.
- **Present mode (D49):** `--no-vsync` usa MAILBOX/IMMEDIATE (con fallback FIFO y
  aviso). El render registra frame time medio y p99 en ventanas de 10 s.
- **Malla/material (3b):** `Renderer::upload_mesh`/`upload_material` devuelven
  handles (índice+generación); `render` recibe `DrawItem { mesh, material, model }`
  y dibuja una instancia por ítem (push constants 80 B: modelo + color). Todo se
  libera al cerrar (sin fugas); el gestor diferido llega en 3c.
- **Modelo (3b):** `--model <ruta>` carga vía `gn-assets`, sube mallas/materiales a
  GPU, crea la escena (`spawn_model`) y encuadra la cámara por AABB (near ∝ radio).