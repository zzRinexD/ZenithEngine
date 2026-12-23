<p align="center">
  <img src="docs/logo.png" width="104" alt="Zenith Engine">
</p>

<h1 align="center">Zenith Engine <code>0.9-beta</code></h1>

<p align="center">
  Lightweight, high-performance 3D game engine written from scratch in <b>Rust + Vulkan</b>.
</p>

<p align="center">
  <code>GameDitor</code> · <code>GameNgine / gn-runtime</code> · <code>Embedded Lua 5.4</code>
</p>

---

```text
┌─ GameDitor ───────────────────────────────────── 0.9-beta ─┐
│  File  Edit  View  Scene  Help     ▸M  ⟳  ⤢          │
├────────────────┬───────────────────────┬───────────────────┤
│ ▾ HIERARCHY    │ VIEWPORT              │ ▾ INSPECTOR       │
│   ◆ Camera     │            Y          │ Entity  Engine    │
│   ◆ Light      │            │          │ Version  0.9-beta │
│   ◆ Cube       │            ●──── X    │ Rust     ed. 2024 │
│   ◆ UI Panel   │           ╱           │ Vulkan   1.3      │
│                │          Z            │ Scripts  Lua 5.4  │
│                │                       │ Physics  Rapier   │
├────────────────┴───────────────────────┴───────────────────┤
│ ▸ main · 0 validation errors          FPS 60           │
└────────────────────────────────────────────────────────────┘
```

## ◈ Viewport

Zenith Engine is the set of engine, tools and repository:

| Element | What it is | Where it lives |
|---|---|---|
| **GameDitor** | Visual scene, component and script editor | `gn-editor` |
| **GameNgine** | Lightweight runner for exported games | `gn-runtime` |
| **Scripting** | Embedded Lua 5.4 with engine API and isolation | `gn-script` |

## ▸ What 0.9-beta includes

| Property | Value |
|---|---|
| **Rendering** | Pure Vulkan 1.3 (`gn-rhi`), dynamic multi-light shadows, glTF/GLB and VRAM texture cache with no duplicates |
| **Editor** | GameDitor with Hierarchy, real-time Explorer, Inspector with undo/redo, 3D and 2D gizmos, instant Play Mode and Lua code editor with syntax highlighting |
| **Physics** | Rapier 3D (`gn-physics`) with transformable colliders and `on_collision`, `on_collision_exit`, `on_trigger`, `on_trigger_exit` |
| **Audio** | On-demand 2D and 3D (`gn-audio` + rodio): `play`, `play_loop`, `play_at`, `loop_on`, `pause`, `resume`, `stop` |
| **Scripts** | Communication with explicit permissions (`isolation(0..4)`, `reach(0..2)`) and reactive components (`entity.collider`, `entity.light`, `entity.physics`) |
| **UI** | Own Vulkan 2D pass with SDF, text atlas and mouse events; no prefabricated widgets: composed in Lua |
| **Export** | File → Export… → standalone executable for PC (`gn-runtime`) |

## 🗂 Explorer

```text
ZenithEngine/
├─ assets/shaders/        WGSL compiled to SPIR-V in build.rs
├─ crates/
│  ├─ gn-rhi/             Vulkan rendering (only crate with unsafe)
│  ├─ gn-scene/           ECS and scene on top of hecs (not exposed)
│  ├─ gn-assets/          glTF/GLB loading on CPU
│  ├─ gn-physics/         Rapier 3D behind its own facade
│  ├─ gn-script/          Embedded Lua 5.4 + API
│  ├─ gn-audio/           2D/3D audio with rodio
│  ├─ gn-project/         .zenproj manifest
│  ├─ gn-i18n/            visible texts by key
│  ├─ gn-editor/          GameDitor
│  ├─ gn-runtime/         runner for exported games
│  ├─ gn-platform/        window, events and input (winit)
│  ├─ gn-core/            time, camera, FPS, handles
│  ├─ gn-math/            glam re-exported
│  ├─ gn-log/             logging + validation errors
│  └─ gn-app/             development entry point and demos
└─ docs/                  DECISIONES · ARCHITECTURE · EDITOR_DESIGN · ROADMAP · UI_DESIGN
```

`unsafe` is confined to `gn-rhi`. No external crate (hecs, rapier3d, mlua, gltf) leaks its types into the engine API.

## ⌨ Console

Requirements: Rust with edition 2024 (Windows: `x86_64-pc-windows-msvc` + Visual Studio), Vulkan SDK with validation layers in debug and a GPU with Vulkan 1.3.

```console
# Open the editor
$ cargo run --release -p gn-editor

# Run an exported game
$ gn-runtime --game <path>

# ...or from the workspace
$ cargo run --release -p gn-runtime -- --game <path>

# Validate a package without opening a window
$ cargo run --release -p gn-runtime -- --game <path> --validate

# Test suite
$ cargo test --workspace
```

> `gn-app` tests open a real Vulkan window: `cargo test -p gn-app -- --test-threads=1`.

## 📜 Scripting

Each Script component runs in its own Lua 5.4 machine and environment.

**Lifecycle**

| Function | When it is called |
|---|---|
| `start()` | Once when Play Mode starts |
| `update(dt)` | Once per frame |
| `fixed_update(dt)` | Per fixed physics step (1/60 s) |
| `on_collision(other)` / `on_collision_exit(other)` | When a contact starts / ends |
| `on_trigger(other)` / `on_trigger_exit(other)` | When entering / leaving a trigger |
| `on_message(message, data)` | On receiving `entity:send(message, data)` |
| `on_hover_enter/exit`, `on_pressed/released`, `on_click` | Mouse events over UI |

**Permissions**

| Function | Meaning |
|---|---|
| `isolation(0..4)` | Input: 0 hermetic (default) … 4 open |
| `reach(0..2)` | Output: 0 does not interact, 1 respects the destination's isolation, 2 ignores it |

**Namespaces**

| Namespace | Calls |
|---|---|
| `entity` | `name`, `id`, `position`, `rotation`, `scale`, `translate`, `rotate`, `collider`, `light`, `physics`, `ui`, `transform2d`, `get_script(path)`, `send(message, data)` |
| `physics` | `set_velocity`, `get_velocity`, `apply_impulse`, `apply_force` |
| `audio` | `play`, `play_loop`, `play_at`, `play_on`, `loop_on`, `pause`, `resume`, `stop`, `set_volume`, `stop_all` |
| `input` | `is_key_down`, `is_key_just_pressed`, `get_axis`, `mouse_delta`, `is_mouse_button_down`, `set_cursor_locked`, `is_cursor_locked`, `set_cursor_visible`, `is_cursor_visible` |
| `world` | `find(name)` |
| `time` | `delta`, `elapsed` |
| `log` | `info`, `warn`, `error` |
| `game` | `quit()` |

```lua
function start()
    isolation(2) -- allows reading other scripts
    reach(1)     -- respects the destination's isolation
end

function update(dt)
    if input.is_key_down("space") then
        entity.position.y = entity.position.y + 5.0 * dt
    end
end
```

## ⌖ Gizmo

| Axis | Color | Tool |
|---|---|---|
| **X** | red | Move · right |
| **Y** | green | Move · up |
| **Z** | blue | Move · depth |

`W` Move · `E` Rotate · `R` Scale. 2D UI click is resolved before 3D picking, by layer (`layer`) and hierarchical order.

## ▤ Documentation

| File | Contents |
|---|---|
| `docs/DECISIONES.md` | technical decisions and their rationale |
| `docs/ARCHITECTURE.md` | engine map and frame flow |
| `docs/EDITOR_DESIGN.md` | editor design |
| `docs/UI_DESIGN.md` | UI system |
| `docs/ROADMAP.md` | pending work towards 1.0 |
| `AGENTS.md` | working conventions |

```text
▸ main · Zenith Engine 0.9-beta · Rust + Vulkan · 0 validation errors
```

## License

Zenith Engine is free software distributed under the [MIT License](LICENSE).
