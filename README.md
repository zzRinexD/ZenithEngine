# GameNgine

Motor de juegos 3D escrito desde cero en Rust, con Vulkan y editor visual.

> Estado: **scripting Lua del Modo Play** (componente Script múltiple con variables
> públicas en el Inspector y `gn-script` con mlua/Lua 5.4 embebida; D108),
> **editor de código Lua integrado** en el área central junto a Viewport y
> Cámara (resaltado, números de línea, Tab/auto-indentación y Ctrl+S; D117),
> **audio 2D/3D** con `gn-audio` (rodio) y la API `audio.*` en Lua (D118) y
> **aislamiento entre scripts** (`isolation(0..4)`, `get_script`/`send` y
> eventos de salida; D121).
> 67 tags locales.

## Nombres (D65)

| Nombre | Qué es | Dónde vive |
|---|---|---|
| Zenith Engine | El conjunto: motor, herramientas y repositorio | Repo `ZenithEngine` (privado) |
| GameNgine | El runtime: ventana del mundo 3D y Modo Juego | `gn-app` hoy, `gn-player` en Fase 7 |
| GameDitor | El editor | `gn-editor`, Fase 5 |
| GameXplorer | El gestor de proyectos (crear y abrir) | Sin fecha, después del editor |

Regla: "Game" + una palabra que empieza por E, compartiendo la E. El prefijo de
crates `gn-` no cambia. El diseño del editor está en
[`docs/EDITOR_DESIGN.md`](docs/EDITOR_DESIGN.md).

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
| UI del editor | `egui` (eframe + wgpu/Vulkan) | D10/D80: sin C++ ni segunda API gráfica; el viewport es offscreen de `gn-rhi` con readback |
| Logging | `tracing` envuelto en `gn-log` | D11 |

Los motivos completos están en [`docs/DECISIONES.md`](docs/DECISIONES.md). Las reglas de trabajo en [`AGENTS.md`](AGENTS.md).

## Crates

| Crate | Responsabilidad |
|---|---|
| `gn-log` | Logging y contador de errores de validación |
| `gn-math` | Reexportación de `glam` |
| `gn-core` | Tiempo, cámara, FPS y almacén de handles |
| `gn-platform` | Ventana, eventos e input |
| `gn-rhi` | Interfaz de render sobre Vulkan |
| `gn-scene` | ECS y escena |
| `gn-assets` | Carga glTF en CPU |
| `gn-editor` | GameDitor: ventana del editor (paneles + viewport) | D80 |
| `gn-i18n` | Textos visibles al usuario por clave (`TextKey`), español inicial | D66/D80 |
| `gn-physics` | Física del motor (Rapier 3D detrás de una fachada propia) |
| `gn-script` | Scripting Lua 5.4 del Modo Play (`mlua` embebido, sin exponer sus tipos) | D108 |
| `gn-audio` | Audio 2D/3D del motor (mezclador, caché de muestras y oyente sobre `rodio`) | D118 |
| `gn-app` | Punto de entrada y demos |

## Hoja de ruta

### Hito 0 — Cimientos
- [x] **0a** — Workspace + logging + ventana.
- [x] **0b-1** — Instancia Vulkan, validation layers, messenger, selección de GPU y log de hardware. Sin swapchain.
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
- [x] **3b.1** — Cierre 3b: política de foco (D50), encuadre por caja, mips no-potencia-de-2, robustez.
- [x] **2f** — Deuda técnica: convención de proyección única, `--no-grid`/`--no-vsync`, Entity con generación, test de 6 caras.
- [x] **3c.3** — Deuda corta del cargador y del log (parcial, tag publicado).
- [x] **3c.4** — Mallas del renderer en `Store<Mesh>`, destrucción diferida y `--debug-reload`.
- [x] **3c.5** — Texturas/materiales en `Store`, `MeshRenderer` con handles generacionales y recarga completa.
- [x] **3c.6** — Caché por contenido, `unload_model` y cierre del gestor.
- [x] **3d** — Movimiento de cámara solo con captura (`movement_axes`, D57).

### Hito 5a — Primer editor (hecho, tag 5a)

- [x] **5a etapa 1** — Ventana del editor con Jerarquía, Explorador y Componentes (marcadores) alrededor del Viewport offscreen; `gn-i18n` en español desde el inicio (D80, correcciones D81-D83).
- [x] **5a etapa 2** — Selección por click en el Viewport con picking en GPU y contorno perpetuo blanco de la entidad seleccionada (D84-D94). La Jerarquía sigue de solo lectura a propósito hasta la pasada de interfaz.
- [x] **5a etapa 3** — Inspector que edita la posición de la entidad seleccionada y se ve el cambio en el Viewport (operación pura `inspector::set_position` sobre el Transform local, D95).
- [x] **5b** — Inspector por secciones plegables estilo Unity, con Posición, Rotación en grados (YXZ) y Escala editables (D96).
- [x] **5c** — Gizmo del Viewport: Mover, Rotar y Escalar sobre la selección, en overlay 2D de egui sin entrar en el render de gn-rhi (D97-D99).
- [x] **5c.1** — Sombras en el Viewport del editor, como en gn-app y con la misma calidad de 4c.5 (D100).
- [x] **5d** — Jerarquía clicable y con buen aspecto: árbol con selección compartida con el Viewport (también la luz, sin malla ni contorno), plegado con aviso de selección oculta e iconos dibujados por tipo (D101).
- [x] **5e** — La luz direccional existe en el mundo 3D del editor: marcador con flecha de dirección clicable, gizmos de Mover y Rotar (nunca Escalar) y propiedades del Transform por tipo de entidad en `gn-scene` (D102).
- [x] **5f** — Nuevo aspecto del editor: tema visual centralizado con fuente Inter incrustada, etiquetas no seleccionables, distribución fija de paneles (3/16, 3/16 y 1/4) e Inspector responsivo (D103).
- [x] **5g** — Deshacer y rehacer en el editor (Ctrl+Z / Ctrl+Y / Ctrl+Shift+Z): un comando por arrastre o edición, fotos exactas del Transform e identidad estable por entidad, listo para crear y eliminar (D104).
- [x] **4e** — Varias luces direccionales (hasta 8 que se suman, una sombra propia por luz marcada con tope 4, mapas bajo demanda y caché de sombras) y editor multiluz con Inspector de luz editable y undo (D105).
- [x] **5h** — Crear y eliminar entidades desde la Jerarquía (Cubo, Esfera, Cápsula, Plano y Luz direccional en la raíz a (0, 0.5, 0); borrado en cascada) con deshacer/rehacer exacto por instantáneas e ids estables (D106).
- [x] **Scripting Lua** — Componente Script múltiple por entidad con variables públicas editables en el Inspector, `.zen` con ruta y overrides, y ejecución en Modo Play (`gn-script`, mlua/Lua 5.4 embebida; D108).
- [x] **Aislamiento entre scripts** — `isolation(0..4)` por script (0 hermético por defecto), `entidad:get_script(ruta)` con proxy protegido, `entidad:send(msg, dato)` → `on_message` y eventos `on_collision_exit`/`on_trigger_exit` desde Rapier (D121).
- [x] **Editor de código Lua** — Pestaña hermana de Viewport y Cámara: se abre con doble click en el Explorador o desde la tarjeta Script del Inspector, varias pestañas a la vez con • de cambios sin guardar, resaltado de sintaxis, números de línea, Tab de 4 espacios, auto-indentación y Ctrl+S con recarga de variables públicas (D117).
- Pendientes anotados: contraste dinámico del outline (hoy blanco fijo, `OUTLINE_RGBA`).

### Hitos posteriores
- [ ] **1** — Cámara + UBO + cubo 3D.
- [ ] **2** — glTF + materiales + iluminación básica.
- [ ] **3** — Recursos (handles, hot-reload) + render graph.
- [ ] **4** — Escena + ECS (diseño pendiente, D04) + scripting.
- [ ] **5** — Editor visual (jerarquía, inspector, viewport, assets).
- [x] **6** — Física + audio.
- [ ] **7** — Exportación: Windows → Linux/macOS → móvil (D15).

## Ejecutar

```powershell
cargo run -p gn-app
```

Captura para revisión visual (a partir del subhito 0b):

```powershell
cargo run -p gn-app -- --screenshot out.png --frames 8
```

### Controles (cámara libre, D73)

La cámara solo se mueve con el **click derecho apretado**.

| Acción | Teclas |
|---|---|
| Adelante / atrás (por la mirada) | W / S |
| Lateral | A / D |
| Subir | Espacio o E |
| Bajar | Control izquierdo, C o Q |
| Acelerar | Shift izquierdo |
| Mirar | Ratón |
| Liberar captura / salir | Esc |

Filtro de logs:

```powershell
$env:RUST_LOG = "debug"
```

Flags de depuración (los principales):

```text
--debug-key-trace              Traza teclado, ratón y TODOS los eventos de ventana; colapsa repeticiones
--debug-fake-key <ms:tecla>     Inyecta una pulsación en <ms> (W/A/S/D/Space/C/Q/E)
--debug-fake-key <ms:tecla:up>  Inyecta la suelta (sufijo :up)
--debug-camera-trace[=N]        Traza N frames de cámara tras la primera tecla
--debug-dump-shadowmap <ruta>  Vuelca el mapa de sombras (f32 LE 2048x2048) en el frame de --frames; se omite con --no-light
--debug-no-hold                Desactiva la regla de acciones sostenidas (D67)
--debug-redraw-trace           Traza la decisión de despertar del Host
--debug-force-capture          Captura forzada, para pruebas sin click real
--debug-exit-after-ms <N>       Sale a los N ms
--no-shadows                   Desactiva el pase y el muestreo de sombras
--shadow-pcf <N>               Radio del PCF de sombras (0..3; 0 = sombra dura; por defecto 2)
--shadow-spread <f32>          Separación entre taps del PCF de sombras (1.0–6.0; por defecto 2.0; con pcf ≥ 1 se exige pcf·spread ≤ 6)
```

### Toolchain

Se usa `x86_64-pc-windows-msvc` con Visual Studio 2026 (D16). No hay binarios
de terceros en el repo. Ver `docs/DECISIONES.md`.

### Validation layers

Ya **instaladas** con el Vulkan SDK 1.4.363.1. Verificado en terminal nueva:
`vulkaninfo --summary` lista `VK_LAYER_KHRONOS_validation` 1.4.363. No hace
falta `VK_ADD_LAYER_PATH` (el instalador las registra en Windows).