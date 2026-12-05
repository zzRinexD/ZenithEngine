# GameNgine

Motor de juegos 3D escrito desde cero en Rust, con Vulkan y editor visual.

> Estado: **subhito 3c.6 completado** - cache por contenido, unload_model y cierre del gestor.
> renderer sobre `Store`, con destruccion diferida y handles generacionales.
> con destrucción diferida; texturas y materiales siguen como hasta 3c.3.

## Filosofía

1. **Nuestro motor.** Las piezas estructurales (renderer, ECS, editor) se escriben aquí. Los crates externos son solo interoperabilidad estándar (winit, ash, naga, glam, egui).
2. **Cada subhito se ve y se reporta.** Un commit por subhito.
3. **`unsafe` confinado** a `gn-rhi`. El resto del motor es Rust seguro.
4. **Validación estricta.** En debug, cualquier error de las validation layers cuenta como fallo.
5. **Editor y runtime separados.** El editor corre en PC; el juego se empaqueta aparte.

## Stack

| Capa | Elección | Motivo |
|---|---|---|
| Lenguaje | Rust (edition 2024) | Elegido por el director |
| Matemáticas | `glam`, reexportado por `gn-math` | D03: no escribir matemáticas propias |
| Gráficos | Vulkan 1.3 vía `ash` (carga dinámica) | D05/D06: sin SDK en build |
| Ventana / input | `winit` 0.30 | Estándar multiplataforma |
| Shaders | WGSL → SPIR-V con `naga` | D08: Rust puro, sin toolchain C++ |
| UI del editor | `egui` + backend Vulkan propio | D10: sin C++ ni segunda API gráfica |
| Logging | `tracing` envuelto en `gn-log` | D11 |

Los motivos completos están en [`docs/DECISIONES.md`](docs/DECISIONES.md). Las reglas de trabajo en [`AGENTS.md`](AGENTS.md).

## Crates

| Crate | Responsabilidad |
|---|---|
| `gn-log` | Logging y contador de errores de validación |
| `gn-math` | Reexportación de `glam` |
| `gn-platform` | Ventana, eventos e input |
| `gn-rhi` | Interfaz de render sobre Vulkan |
| `gn-app` | Punto de entrada y demos |

## Hoja de ruta

### Hito 0 — Cimientos
- [x] **0a** — Workspace + logging + ventana.
- [x] **0b-1** — Instancia Vulkan, validation layers, messenger, selección de GPU y log de hardware. Sin swapchain.
  - [x] Validation layers activas en debug; cualquier error de validación = fallo.
  - [x] Selección de GPU: **dedicada > integrada**.
  - [x] Detectar memoria unificada (tipos `DEVICE_LOCAL | HOST_VISIBLE`).
  - [x] Comprobar las features antes de usarlas; fallo claro si falta alguna.
  - [x] Registrar en el log: nombre de la GPU, tipo, versión del driver y versión de la API.
  - [x] Bucle limitado con `ControlFlow::Wait` (D18).
- [x] **0b-2** — Superficie, swapchain, 2 frames en vuelo, dynamic rendering y clear a cornflower blue.
- [x] **0b-3** — Allocator `gpu-allocator`, captura PNG del último frame y verificación del píxel central.
- [x] **0c** — Triángulo: shaders WGSL→SPIR-V (build.rs), pipeline con dynamic rendering, vertex buffer con staging y `vkCmdDraw`.
- [x] **2a** — Cubo 3D: depth reverse-Z, index buffer, push constants.
- [x] **2b** — UBO de cámara, descriptor sets y cámara orbital.
- [x] **2c** — Textura procedural con mipmaps, sampler y UV en el cubo.
- [x] **2d** — Input, cámara libre, rejilla y gizmo, FPS en el título.
- [x] **2e** — Correcciones de usabilidad: cámara sobre la rejilla, Espacio sube, captura solo con botón derecho, rejilla por shader "infinita".
- [x] **3a** — ECS (`gn-scene` sobre `hecs` heredado) y escena de jerarquía.
- [x] **3b** — Carga de glTF (`gn-assets`).
- [x] **3c.1/3c.2** — Carga manual glTF + almacén de handles puro (`gn-core`).
- [x] **3c.3** — Deuda corta del cargador y del log (parcial, tag publicado).
- [x] **3c.4** - Mallas del renderer en `Store<Mesh>`, destruccion diferida y
  `--debug-reload`.
- [x] **3c.5** - Texturas/materiales en `Store`, `MeshRenderer` con handles
  generacionales y recarga completa.
  `--debug-reload`.
- [x] **3b.1** — Cierre 3b: política de foco (D50), encuadre por caja, mips no-potencia-de-2, robustez.
- [x] **2f** — Deuda técnica: convención de proyección única, `--no-grid`/`--no-vsync`, Entity con generación, test de 6 caras.

### Hitos posteriores
- [ ] **1** — Cámara + UBO + cubo 3D.
- [ ] **2** — glTF + materiales + iluminación básica.
- [ ] **3** — Recursos (handles, hot-reload) + render graph.
- [ ] **4** — Escena + ECS (diseño pendiente, D04) + scripting.
- [ ] **5** — Editor visual (jerarquía, inspector, viewport, assets).
- [ ] **6** — Física + audio.
- [ ] **7** — Exportación: Windows → Linux/macOS → móvil (D15).

## Ejecutar

```powershell
cargo run -p gn-app
```

Captura para revisión visual (a partir del subhito 0b):

```powershell
cargo run -p gn-app -- --screenshot out.png --frames 8
```

Filtro de logs:

```powershell
$env:RUST_LOG = "debug"
```

### Toolchain

Se usa `x86_64-pc-windows-msvc` con Visual Studio 2026 (D16). No hay binarios
de terceros en el repo. Ver `docs/DECISIONES.md`.

### Validation layers

Ya **instaladas** con el Vulkan SDK 1.4.363.1. Verificado en terminal nueva:
`vulkaninfo --summary` lista `VK_LAYER_KHRONOS_validation` 1.4.363. No hace
falta `VK_ADD_LAYER_PATH` (el instalador las registra en Windows).
