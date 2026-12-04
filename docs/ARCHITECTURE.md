# Arquitectura

Mapa del motor a día de hoy (hito 2a). Cada crate tiene una responsabilidad
única y `unsafe` se confina a `gn-rhi`.

## Diagrama de dependencias

```
gn-app  ──► gn-platform ──► (winit)
   │  ──► gn-rhi ──► gn-log, gn-math(glam), ash, naga, gpu-allocator
   │  ──► gn-core (tiempo)
   └──► gn-log, gn-math
```

## Crates

### `gn-log`
Logging (`tracing`) a consola y archivo, y contador de errores de validación.
`assert_clean` marca fallo (código de salida 1) si hubo errores de validación.

### `gn-math`
Reexporta `glam`. Todo el motor usa `gn-math`, no matemáticas propias.

### `gn-core`
Tiempo: `Time` con `delta()` y `elapsed()`. Sin ECS.

### `gn-platform`
Ventana, eventos e input (`winit`). Trait `App` (`on_start`, `on_event`,
`on_update`, `on_render`, `on_resize`, `on_occlusion`, `should_exit`,
`on_exit`). `ControlFlow::Wait`.

### `gn-rhi`
Interfaz de hardware de render sobre Vulkan. Todo el `unsafe` vive aquí.

| Módulo | Responsabilidad |
|---|---|
| `context` | Loader, instancia, validation layers + messenger, superficie, selección de GPU, dispositivo lógico y cola. `Drop`: superficie → device → messenger → instancia. |
| `allocator` | Envoltorio de `gpu-allocator`: `create_buffer`, `create_readback_buffer`, `destroy_buffer`, `read_bytes`, `write_bytes`. Se libera antes que el device. |
| `shader_compile` | WGSL → SPIR-V (naga). Usada por `build.rs` y por los tests. |
| `pipeline` | Pipeline gráfico del cubo: dynamic rendering, push constants (modelo), descriptor set layout 0 (UBO cámara) y 1 (textura+sampler), depth, culling, viewport/scissor dinámicos. |
| `texture` | Textura 2D `R8G8B8A8_SRGB`, subida por staging, mipmaps por blit, sampler y textura procedural. |
| `uniform` | `CameraUniform` (std140, 208 B) + test de offsets. |
| `renderer` | Swapchain, frames en vuelo, depth, vertex/index/UBO buffers, descriptor pool/sets, textura, push constants, dibujo y captura PNG. |
| `error` | `RhiError` y `Result`. |

Orden de destrucción global (de dentro hacia fuera):
`sampler → textura → depth → buffers (index/vertex/UBO) → descriptor pool →
pipeline → layout → descriptor set layouts → allocator → device → messenger →
surface → instance`.

### `gn-app`
Punto de entrada y demo. `cli` (argumentos), `pixel` (conversión lineal→sRGB),
`main` (bucle `App`, captura y verificación). Tests en `tests/capture.rs`.

## Flujo de un frame

1. `acquire_next_image` (semáforo de acquire por frame en vuelo).
2. Barrera `UNDEFINED → DEPTH_ATTACHMENT_OPTIMAL` (depth) y
   `UNDEFINED → COLOR_ATTACHMENT_OPTIMAL` (color).
3. `cmd_begin_rendering` (color + depth), push constants, draw indexado.
4. Barrera `COLOR_ATTACHMENT_OPTIMAL → TRANSFER_SRC_OPTIMAL` (si hay captura) y
   copia a readback.
5. Barrera a `PRESENT_SRC_KHR`, submit, present (semáforo por imagen).