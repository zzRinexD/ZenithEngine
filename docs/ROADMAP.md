🚀 Development Roadmap & Backlog — Zenith Engine
1. User Interface & Editing Experience (Editor UX)
Hierarchy:

Implement a "Rename" option in the entity context menu (right-click).

Fix Prefab creation: when created by right-clicking on a folder, they must be instantiated inside that folder.

Ctrl + D shortcut to duplicate entities while preserving relationship hierarchy (the duplicate must be a child of the same parent as the original).

Smart Naming Algorithm:

Restrict duplicate names at the same hierarchy level to avoid script collisions.

When duplicating generic elements (e.g., Plane 2), increment sequentially (Plane 3).

When duplicating named elements (e.g., Player), append a numeric suffix (Player (2)).

Viewport:

Decouple mandatory selection: selecting an object in the Viewport should not force focus/selection in the Hierarchy.

Force real-time Viewport updates during Play Mode (disable the editor's idle resource-saving mode while the game is running) — fixed (D139).

New Viewport Display Toggles:

Show/Hide UI.

Show/Hide Colliders (and persist this setting in configuration).

Show/Hide logical entity Gizmos (Cameras, Lights).

Show/Hide Scene Lighting.

Show/Hide Global Grid.

2. Console & Debugging Tools
Console System:

Integrate a console panel split into two tabs: Errors/Logs and Terminal.

Play Mode Behavior: Automatically replace the File Explorer with the Console (the explorer must not be accessible during execution).

Edit Mode Behavior: Allow switching between the Explorer and the Console via tabs.

Error Redirection: Route script failures directly to the console's Errors tab, removing floating notifications in the corners of the editor.

Command Console (Built-in CLI):

Implement internal commands (e.g., zenith create cube --position 1 2 3 --scale 1 1 3). — implementado (D142).

Component validation: transform operations must throw an error if the entity lacks a Transform component. — implementado (D142).

CLI zenith ejecutable independiente con parser en inglés, puente IPC TCP con el editor, validación estricta de Transform, Undo/Redo, terminal real del SO y UI profesional de terminal con i18n. — completado (D142).

3. Rendering & Graphics
Lighting & Shadow System:

Enable shadow casting/calculation for non-directional lights (Point lights, Spot lights, Area lights).

Update technical documentation: fix the outdated limitation stating support for only a single shadow source.

Texture Component:

Add Mapping Modes: support for Tiling / Repeat and Clamp modes.

Add Texture Transform: controls for Offset/UV Scroll, rotation, and scale of the texture relative to the object.

4. Project Settings & Export Pipeline
Configuration File Restructuring:

Keep game.zenproj exclusively for Editor environment variables (e.g., show_colliders, show_ui).

Create zen.config for Final Game metadata:

Executable name (.exe) and window title.

Icon path (.ico).

Initial display mode (Windowed, Maximized, Borderless, Fullscreen) and resolution.

Add access to edit zen.config via a gear icon button in the top-right bar of the editor.

Export Wizard Improvements:

Initial Scene selector: explicitly define which scene the game boots into.

Remove the redundant "Name" field from the modal (now managed by zen.config).

Add a target platform selector (initially with Windows enabled, preparing the UI for future ports).

Security & Packaging:

Implement a binary asset packaging/compilation system for commercial distribution (enabled by default), keeping raw file export as a secondary option for debugging.

**Estado: IMPLEMENTADO (D143, 2026-12-26)** — `zen.config` separado de `game.zenproj` con migración automática; panel flotante de configuración del juego (botón engranaje) e i18n; asistente de exportación sin campo "Nombre" redundante, selector de escenas .zen y plataforma (Windows activo, Linux/Android "Próximamente"); empaquetado binario `.zpak` por defecto con `.ico` incrustado y carpeta abierta opcional; `gn-runtime` lee `zen.config` y `game.zpak` (escenas, scripts, modelos, texturas en memoria) con fallback a `game.zenproj`.

5. Bugfixes
Physics: Fix the collision penetration bug that causes the player to get stuck in the floor and prevents jumping despite allowing horizontal movement — fixed (D139).

UI: Fix the alignment calculation (alignment = "center"): it currently positions the element at the bottom-center instead of the absolute geometric center — fixed (D139).

Persistence: Properly save the state of the show_ui variable in the project file, aligned with show_colliders — fixed (D139).

6. Long-Term Milestones
Engine Systems:

Implement a basic animation system.

Cross-Platform:

Linux exporter.

Android exporter.

Linux Editor port.

Localization & Languages (i18n):

Phase 1 (LTR Languages): Editor, web, and documentation support for Portuguese, French, Italian, German, Russian, Polish, Japanese, Simplified/Traditional Chinese, and Korean. **100% COMPLETADA (2026-12-27): 12 idiomas × 304 claves, traducciones nativas exhaustivas sin fallback (D150).**

Phase 2 (RTL Languages - Postponed): Arabic and right-to-left languages (require structural UI refactoring).
- D144: optimización de ejecución de múltiples scripts por frame y pulido de UI de Terminal (micro-fix icono, auto-scroll, atajo help).
- Bloque exportación (2026-12-27): selector de escenas efectivo en `package_game`, `zen.config` en carpeta abierta, `resolution`/`window_title` aplicados en runtime, caché materializada del `.zpak` para glTF/audio/UI y UX de `game_settings_dialog` corregida.
- D148 (2026-12-27): compresión de texturas BC1/BC3 en VRAM, formato `.ztex`, pre-compresión en export y carga directa en runtime.

- D149 (2026-12-27): transformadas Local/Global exactas en Inspector, Gizmos y reparenting (effective_parent_matrix, gizmos orientados, reparenting sin salto), gn-editor 372 tests OK.
- D150 (2026-12-27): Fase 1 (LTR) de i18n 100% COMPLETADA: 12 idiomas × 304 claves con traducciones nativas exhaustivas (sin wildcards ni fallback), fuentes CJK/cirílico, persistencia global del idioma en el editor.


## Captura de cursor unificada (D151)

- mouse_delta en pixeles fisicos en editor y runtime.
- Foco real (Alt+Tab): sin acumulacion de deltas ni grab sin foco; re-captura con clic.
- Fallback Confined con recentrado cuando Locked no esta soportado.
- input.mouse_position() expuesto a scripts (pixeles fisicos o nil).
- input.is_cursor_locked()/is_cursor_visible() reflejan el estado real.

- D152 implementado: unificacion de prioridad de layer/visible/enabled y logging de comandos UI.
- D153 implementado: posicion 3D (XYZ), rotacion 3D (XYZ) y gizmos 3D nativos para UI diegetica.
