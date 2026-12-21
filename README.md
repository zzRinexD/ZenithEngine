# Zenith Engine 0.9-beta

Motor de juegos 3D ligero y de alto rendimiento, escrito desde cero en **Rust + Vulkan**.

Zenith Engine es el conjunto de motor, herramientas y repositorio. Se compone de:

- **GameDitor** (`gn-editor`): el editor visual de escenas, componentes y scripts.
- **GameNgine** (`gn-runtime`): el ejecutor ligero de juegos exportados.
- **Scripting Lua 5.4** embebido (`gn-script`, con `mlua` vendored).

## Qué incluye 0.9-beta

- **Renderizado 3D puro en Vulkan** (`gn-rhi`) con sombras dinámicas multi-luz,
  carga de modelos **glTF/GLB** y caché de texturas en VRAM sin duplicados.
- **Editor visual (GameDitor)** con Jerarquía, Explorador en tiempo real,
  Inspector con deshacer/rehacer, gizmos 3D, **Modo Play instantáneo** y
  editor de código Lua integrado con resaltado de sintaxis.
- **Física 3D** (`rapier3d` detrás de `gn-physics`) con colliders transformables
  y eventos completos de contacto: `on_collision`, `on_collision_exit`,
  `on_trigger` y `on_trigger_exit`.
- **Audio 2D y direccional 3D** bajo demanda (`gn-audio` con `rodio`) con control
  por canal: `play`, `play_loop`, `play_at`, `loop_on`, `pause`, `resume`, `stop`.
- **Comunicación segura entre scripts** gobernada por permisos explícitos de
  entrada y salida (`isolation(0..4)` y `reach(0..2)`) y acceso reactivo a
  componentes (`entity.collider`, `entity.light`, `entity.physics`).
- **Exportación directa** desde **Archivo → Exportar…** hacia ejecutables
  independientes para PC (`gn-runtime`).

## Arquitectura del workspace

Workspace Cargo con crates prefijo `gn-`. El `unsafe` está confinado a `gn-rhi`.

| Crate | Responsabilidad |
|---|---|
| `gn-log` | Logging (`tracing`) a consola y archivo, y contador de errores de validación Vulkan |
| `gn-math` | Reexportación de `glam` y utilidades de luz (`light_rotation_from_dir`, `light_view_proj`) |
| `gn-core` | Tiempo, cámara libre pura, contador de FPS, redibujado bajo demanda y almacén de handles (`Store`/`Cache`) |
| `gn-platform` | Ventana, eventos e input sobre `winit`; captura de ratón y bucle de la aplicación |
| `gn-rhi` | Interfaz de render sobre Vulkan: contexto, swapchain, pipelines, sombras, texturas y renderer |
| `gn-scene` | ECS y escena sobre `hecs` (sin exponer sus tipos): `World`, `Transform`, componentes |
| `gn-assets` | Carga de glTF/GLB en CPU: mallas, materiales, imágenes, nodos y AABB |
| `gn-physics` | Física 3D sobre `rapier3d` detrás de una fachada propia |
| `gn-script` | Scripting Lua 5.4 del Modo Play (`mlua` embebido), API del motor y aislamiento entre scripts |
| `gn-audio` | Audio 2D/3D con mezclador, caché de muestras y oyente sobre `rodio` |
| `gn-project` | Manifiesto del proyecto (`.zenproj`) compartido por editor y runtime |
| `gn-i18n` | Textos visibles al usuario por clave (`TextKey`), español inicial |
| `gn-editor` | GameDitor: ventana del editor, paneles, Viewport, Inspector, gizmos e historial |
| `gn-runtime` | Runtime standalone que ejecuta un juego exportado (`--game <ruta>`) |
| `gn-app` | Punto de entrada del runtime en desarrollo, demos y visor de pruebas |

## Requisitos

- **Rust** con la toolchain actual (edition 2024). En Windows se usa
  `x86_64-pc-windows-msvc` con Visual Studio.
- **Vulkan SDK** con las validation layers instaladas (obligatorias en debug).
- GPU con soporte de **Vulkan 1.3** y driver actualizado.

El desarrollo está verificado en Windows; el runtime exportado está pensado para PC
(Windows/Linux).

## Compilar y ejecutar

Abrir el editor:

```powershell
cargo run --release -p gn-editor
```

Ejecutar un juego exportado (binario del paquete):

```powershell
gn-runtime --game <ruta>
```

También desde el workspace:

```powershell
cargo run --release -p gn-runtime -- --game <ruta>
```

Validar un paquete sin abrir ventana:

```powershell
cargo run --release -p gn-runtime -- --game <ruta> --validate
```

Correr la suite de tests:

```powershell
cargo test --workspace
```

> Los tests de `gn-app` abren una ventana Vulkan real y deben correr en serie:
> `cargo test -p gn-app -- --test-threads=1`.

## API de Lua: referencia rápida

Cada componente Script corre en su propia máquina de Lua 5.4 y su propio entorno.

### Ciclo de vida

| Función | Cuándo se llama |
|---|---|
| `start()` | Una vez al arrancar el Modo Play |
| `update(dt)` | Una vez por frame |
| `fixed_update(dt)` | Por paso fijo de física (1/60 s) |
| `on_collision(otra)` / `on_collision_exit(otra)` | Al empezar / terminar un contacto |
| `on_trigger(otra)` / `on_trigger_exit(otra)` | Al entrar / salir de un disparador |
| `on_message(mensaje, dato)` | Al recibir `entidad:send(mensaje, dato)` |

### Permisos entre scripts

| Función | Significado |
|---|---|
| `isolation(0..4)` | Nivel de **entrada**: 0 hermético (por defecto), 4 abierto |
| `reach(0..2)` | Nivel de **salida**: 0 no interactúa, 1 respeta el isolation del destino, 2 lo ignora |

### Namespaces

| Namespace | Llamadas |
|---|---|
| `entity` | `name`, `id`, `position`, `rotation`, `scale` (lectura y escritura), `translate(dx,dy,dz)`, `rotate(...)`, `collider`, `light`, `physics`, `get_script(ruta)`, `send(mensaje, dato)` |
| `physics` | `set_velocity(x,y,z)`, `get_velocity()`, `apply_impulse(x,y,z)`, `apply_force(x,y,z)` |
| `audio` | `play(ruta[,volumen])`, `play_loop(...)`, `play_at(ruta, posicion[, opciones])`, `play_on(ruta, entidad[, opciones])`, `loop_on(...)`, `pause(id)`, `resume(id)`, `stop(id)`, `set_volume(id, volumen)`, `stop_all()` |
| `input` | `is_key_down(tecla)`, `is_key_just_pressed(tecla)`, `get_axis("horizontal"\|"vertical")`, `mouse_delta()`, `is_mouse_button_down(boton)` |
| `world` | `find(nombre)` → entidad |
| `time` | `delta`, `elapsed` |
| `log` | `info(texto)`, `warn(texto)`, `error(texto)` |
| `game` | `quit()` |

Ejemplo mínimo:

```lua
function start()
    isolation(2) -- permite leer otros scripts
    reach(1)     -- respeta el aislamiento del destino
end

function update(dt)
    if input.is_key_down("space") then
        entity.position.y = entity.position.y + 5.0 * dt
    end
end
```

## Documentación

- `docs/DECISIONES.md`: decisiones técnicas y sus motivos.
- `docs/ARCHITECTURE.md`: mapa del motor y flujo de un frame.
- `docs/EDITOR_DESIGN.md`: diseño del editor.
- `docs/ROADMAP.md`: tablero de pendientes rumbo a la 1.0.
- `AGENTS.md`: convenciones de trabajo del proyecto.
