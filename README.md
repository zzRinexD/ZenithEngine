<p align="center">
  <img src="docs/logo.png" width="104" alt="Zenith Engine">
</p>

<h1 align="center">Zenith Engine <code>0.9-beta</code></h1>

<p align="center">
  Motor de juegos 3D ligero y de alto rendimiento, escrito desde cero en <b>Rust + Vulkan</b>.
</p>

<p align="center">
  <code>GameDitor</code> · <code>GameNgine / gn-runtime</code> · <code>Lua 5.4 embebido</code>
</p>

---

```text
┌─ GameDitor ───────────────────────────────────── 0.9-beta ─┐
│  Archivo  Editar  Ver  Escena  Ayuda     ▸M  ⟳  ⤢          │
├────────────────┬───────────────────────┬───────────────────┤
│ ▾ JERARQUÍA    │ VIEWPORT              │ ▾ INSPECTOR       │
│   ◆ Cámara     │            Y          │ Entidad  Motor    │
│   ◆ Luz        │            │          │ Versión  0.9-beta │
│   ◆ Cubo       │            ●──── X    │ Rust     ed. 2024 │
│   ◆ Panel UI   │           ╱           │ Vulkan   1.3      │
│                │          Z            │ Scripts  Lua 5.4  │
│                │                       │ Física   Rapier   │
├────────────────┴───────────────────────┴───────────────────┤
│ ▸ main · 0 errores de validación          FPS 60           │
└────────────────────────────────────────────────────────────┘
```

## ◈ Viewport

Zenith Engine es el conjunto de motor, herramientas y repositorio:

| Elemento | Qué es | Dónde vive |
|---|---|---|
| **GameDitor** | El editor visual de escenas, componentes y scripts | `gn-editor` |
| **GameNgine** | El ejecutor ligero de juegos exportados | `gn-runtime` |
| **Scripting** | Lua 5.4 embebido con API del motor y aislamiento | `gn-script` |

## ▸ Qué incluye 0.9-beta

| Propiedad | Valor |
|---|---|
| **Render** | Vulkan 1.3 puro (`gn-rhi`), sombras dinámicas multi-luz, glTF/GLB y caché de texturas en VRAM sin duplicados |
| **Editor** | GameDitor con Jerarquía, Explorador en tiempo real, Inspector con deshacer/rehacer, gizmos 3D y 2D, Modo Play instantáneo y editor de código Lua con resaltado |
| **Física** | Rapier 3D (`gn-physics`) con colliders transformables y `on_collision`, `on_collision_exit`, `on_trigger`, `on_trigger_exit` |
| **Audio** | 2D y 3D bajo demanda (`gn-audio` + rodio): `play`, `play_loop`, `play_at`, `loop_on`, `pause`, `resume`, `stop` |
| **Scripts** | Comunicación con permisos explícitos (`isolation(0..4)`, `reach(0..2)`) y componentes reactivos (`entity.collider`, `entity.light`, `entity.physics`) |
| **UI** | Pase 2D propio en Vulkan con SDF, atlas de texto y eventos de ratón; sin widgets prefabricados: se componen en Lua |
| **Exportar** | Archivo → Exportar… → ejecutable independiente para PC (`gn-runtime`) |

## 🗂 Explorador

```text
ZenithEngine/
├─ assets/shaders/        WGSL compilado a SPIR-V en build.rs
├─ crates/
│  ├─ gn-rhi/             render Vulkan (único crate con unsafe)
│  ├─ gn-scene/           ECS y escena sobre hecs (sin exponerlo)
│  ├─ gn-assets/          carga glTF/GLB en CPU
│  ├─ gn-physics/         Rapier 3D tras fachada propia
│  ├─ gn-script/          Lua 5.4 embebido + API
│  ├─ gn-audio/           audio 2D/3D con rodio
│  ├─ gn-project/         manifiesto .zenproj
│  ├─ gn-i18n/            textos visibles por clave
│  ├─ gn-editor/          GameDitor
│  ├─ gn-runtime/         ejecutor de juegos exportados
│  ├─ gn-platform/        ventana, eventos e input (winit)
│  ├─ gn-core/            tiempo, cámara, FPS, handles
│  ├─ gn-math/            glam reexportado
│  ├─ gn-log/             logging + errores de validación
│  └─ gn-app/             entrada de desarrollo y demos
└─ docs/                  DECISIONES · ARCHITECTURE · EDITOR_DESIGN · ROADMAP · UI_DESIGN
```

`unsafe` está confinado a `gn-rhi`. Ningún crate externo (hecs, rapier3d, mlua, gltf) filtra sus tipos a la API del motor.

## ⌨ Consola

Requisitos: Rust con edition 2024 (Windows: `x86_64-pc-windows-msvc` + Visual Studio), Vulkan SDK con validation layers en debug y GPU con Vulkan 1.3.

```console
# Abrir el editor
$ cargo run --release -p gn-editor

# Ejecutar un juego exportado
$ gn-runtime --game <ruta>

# ...o desde el workspace
$ cargo run --release -p gn-runtime -- --game <ruta>

# Validar un paquete sin abrir ventana
$ cargo run --release -p gn-runtime -- --game <ruta> --validate

# Suite de tests
$ cargo test --workspace
```

> Los tests de `gn-app` abren una ventana Vulkan real: `cargo test -p gn-app -- --test-threads=1`.

## 📜 Scripting

Cada componente Script corre en su propia máquina de Lua 5.4 y su propio entorno.

**Ciclo de vida**

| Función | Cuándo se llama |
|---|---|
| `start()` | Una vez al arrancar el Modo Play |
| `update(dt)` | Una vez por frame |
| `fixed_update(dt)` | Por paso fijo de física (1/60 s) |
| `on_collision(otra)` / `on_collision_exit(otra)` | Al empezar / terminar un contacto |
| `on_trigger(otra)` / `on_trigger_exit(otra)` | Al entrar / salir de un disparador |
| `on_message(mensaje, dato)` | Al recibir `entidad:send(mensaje, dato)` |
| `on_hover_enter/exit`, `on_pressed/released`, `on_click` | Eventos de ratón sobre la UI |

**Permisos**

| Función | Significado |
|---|---|
| `isolation(0..4)` | Entrada: 0 hermético (por defecto) … 4 abierto |
| `reach(0..2)` | Salida: 0 no interactúa, 1 respeta el isolation del destino, 2 lo ignora |

**Namespaces**

| Namespace | Llamadas |
|---|---|
| `entity` | `name`, `id`, `position`, `rotation`, `scale`, `translate`, `rotate`, `collider`, `light`, `physics`, `ui`, `transform2d`, `get_script(ruta)`, `send(mensaje, dato)` |
| `physics` | `set_velocity`, `get_velocity`, `apply_impulse`, `apply_force` |
| `audio` | `play`, `play_loop`, `play_at`, `play_on`, `loop_on`, `pause`, `resume`, `stop`, `set_volume`, `stop_all` |
| `input` | `is_key_down`, `is_key_just_pressed`, `get_axis`, `mouse_delta`, `is_mouse_button_down` |
| `world` | `find(nombre)` |
| `time` | `delta`, `elapsed` |
| `log` | `info`, `warn`, `error` |
| `game` | `quit()` |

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

## ⌖ Gizmo

| Eje | Color | Herramienta |
|---|---|---|
| **X** | rojo | Mover · lado derecho |
| **Y** | verde | Mover · arriba |
| **Z** | azul | Mover · profundidad |

`W` Mover · `E` Rotar · `R` Escalar. El click de la UI 2D se resuelve antes que el picking 3D, por capa (`layer`) y orden jerárquico.

## ▤ Documentación

| Archivo | Contenido |
|---|---|
| `docs/DECISIONES.md` | decisiones técnicas y sus motivos |
| `docs/ARCHITECTURE.md` | mapa del motor y flujo de un frame |
| `docs/EDITOR_DESIGN.md` | diseño del editor |
| `docs/UI_DESIGN.md` | sistema de UI |
| `docs/ROADMAP.md` | tablero de pendientes rumbo a la 1.0 |
| `AGENTS.md` | convenciones de trabajo |

```text
▸ main · Zenith Engine 0.9-beta · Rust + Vulkan · 0 errores de validación
```

## Licencia

Zenith Engine es software libre distribuido bajo la [Licencia MIT](LICENSE).

