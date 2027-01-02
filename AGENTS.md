# Instrucciones para agentes y colaboradores

Convenciones y reglas del proyecto GameNgine. Léelas antes de tocar código.

## Idioma

- Documentación, comentarios y respuestas: **español**.
- Nombres de variables, tipos, funciones y archivos de código: **inglés**.
- Mensajes de commit: `hito 0b: ...` / `fix(...): ...`, en español.

## Proceso

1. Trabajar **un subhito a la vez**. Al terminar, ejecutar `cargo check --workspace`,
   verificar el resultado y **detenerse a reportar** antes de continuar.
2. Hacer **un commit de git por subhito**. Nunca mezclar subhitos en un commit.
3. Todo cambio debe compilar en `debug` y en `release`.
4. Todo hito visual debe poder verificarse con:
   `cargo run -p gn-app -- --screenshot out.png --frames N`.
5. Si aparece un error de validación de Vulkan, el subhito **falla**. No se permite
   "seguir aunque avise".

## Arquitectura

- Workspace Cargo; crates con prefijo `gn-`.
- `unsafe` **solo** en `gn-rhi` (y, cuando exista, en el backend Vulkan del editor).
  El resto del motor es Rust seguro.
- Matemáticas: **usar `glam` a través de `gn-math`**. No escribir vectores,
  matrices ni cuaterniones propios (decisión D03).
- **No implementar ECS todavía**. Se decide en la fase de escena (D04).
- Vulkan 1.3 vía `ash` con carga dinámica; shaders WGSL compilados con `naga`.
- Editor y runtime separados. El editor corre en PC; la exportación empieza
  por Windows.
- No introducir dependencias que requieran un compilador C/C++ o CMake.
- La cámara solo mueve ejes con captura (`movement_axes`, D57); las teclas se
  registran para atajos.
- `gn-rhi` usa `Cache` por contenido para mallas/materiales/texturas (D56);
  `unload_model` suelta escena y handles.
- `gn-scene` usa handles generacionales de `gn-core` (`MeshTag`/`MaterialTag`);
  `gn-rhi` almacena mallas, materiales y texturas en `Cache`/`Store` (D55/D56).

## Estilo

- `cargo fmt` antes de cada commit.
- Sin `unwrap()` en código de producción; usar `Result` y `?`.
- Los `expect()` solo en inicialización irrecuperable, con mensaje explicativo.
- Registrar con `gn-log` (`info!`, `warn!`, `error!`, `debug!`), nunca `println!`.
- Los mensajes de error deben decir qué se intentó y, si aplica, cómo arreglarlo.

## Validación de Vulkan

En debug las validation layers son obligatorias. `gn-log::validation_error`
contabiliza los errores y `gn-log::assert_clean` falla si los hay. Si el driver
no tiene instaladas las layers, el motor debe **fallar con un mensaje claro**,
no desactivar la validación silenciosamente.

## Entorno Windows de esta máquina

La toolchain es `x86_64-pc-windows-msvc` con Visual Studio 2026 (D16). Para
compilar desde una terminal que no tenga el entorno de VS cargado, invocar
cargo desde `VsDevCmd.bat -arch=x64`. No hay binarios de terceros en el repo. Excepción deliberada (5f, D103): las fuentes Inter (TTF Regular y SemiBold) y su licencia OFL en `crates/gn-editor/assets/fonts/` sí se versionan, como recurso del editor.

## Repositorio remoto y política de git

- Remoto `origin = https://github.com/zzRinexD/ZenithEngine.git` (**privado**).
  El nombre del repo (ZenithEngine) y del proyecto (GameNgine) no coinciden: es
  intencionado por ahora; anotarlo, **no cambiarlo**.
- `main` sigue a `origin/main`. Los 19 tags publicados (0a, 0b-1, 0b-2, 0b-3,
  0c, 2a–2f, 3a, 3b, 3b.1, 3b.2, 3c.0, 3c.1, 3c.2, 3c.3) están en remoto.
- **No ejecutar `git push` ni `git push --tags` por iniciativa propia.** El
  usuario los sube después de aprobar cada hito; por defecto el agente solo hace
  `commit` y `tag` en local. **Excepción**: si el usuario pide explícitamente
  hacer push, el agente puede ejecutarlo (`git push origin main` y/o los tags
  indicados; nunca `--force`).
- **Prohibido reescribir historial ya subido**: nada de `rebase`,
  `reset --hard`, `commit --amend` sobre commits publicados, `push --force` ni
  `filter-branch`.
- **Prohibido mover, borrar o recrear tags ya subidos.** Los errores se corrigen
  con tags nuevos (p. ej. `3c.3` quedó como "parcial": se queda así). El tag
  `3c` está reservado para el cierre del gestor de assets (3c.6).
- Antes de cada commit, ejecutar `git status --short` y comprobar que no entran
  `target/`, `logs/`, `assets_local/` ni binarios (`.exe`, `.dll`, `.lib`, `.glb`
  de terceros).
- Autor de los commits: **zzRinexD**. Antes de hacer público el repo hay que
  decidir la licencia (MIT o Apache-2.0) y qué correo usar en los commits;
  queda como pendiente en `docs/ROADMAP.md`.

## Referencias

- `docs/DECISIONES.md`: decisiones técnicas y motivos.
- `README.md`: visión, estado y hoja de ruta.

## Tests

- Los tests de `gn-app` (`tests/capture.rs`) abren una ventana Vulkan real, así
  que **deben ejecutarse con `--test-threads=1`**:
  `cargo test -p gn-app -- --test-threads=1`. En paralelo, varias ventanas
  compiten por el foco/GPU y la comparación con el golden se vuelve inestable.
- El golden de referencia vive en `crates/gn-app/tests/golden/`:
  - `cube_900x600.png` es la regresión 2a (cámara fija, `--camera-fixed`).
  - `texture_900x600.png` es la vista orbital texturizada actual.
  - `faceon_900x600.png` es la vista frontal para revisar la "F" (`--face-on`).
  - `scene_900x600.png` es la escena con rejilla y gizmo (2d).
  Para regenerarlos tras un cambio legítimo del render:
  `cargo run -p gn-app -- --screenshot crates/gn-app/tests/golden/texture_900x600.png --frames 1 --size 900x600`
  (con `--camera-fixed` / `--face-on` para los otros). Revisar el diff antes de commitearlo.
- Redibujado: OnDemand por defecto; Continuous para captura/tests/debug (`--redraw`, D58).
- Iluminación: una luz direccional Lambert + ambiente (D59); `--no-light` para regresión.
- La decision vive en funcion pura que el Host solo llama; la integracion se demuestra en la ventana real o con un script que use la misma ruta; las fuentes de eventos de prueba viven en el Host, no en el callback de render.
- No basta con probar la funcion pura: el montaje de sus argumentos en el Host tiene que estar en una funcion probada con los tipos reales; la verificacion del usuario en ventana real es la que cuenta para reposo y plazos; las pruebas con ventana controlan el foco.
- Todo flag de CLI que alimenta la escena tiene un test de extremo a extremo con medicion de pixeles, no solo la funcion pura.
- Toda accion de usuario sostenida (arrastre, gizmo, orbitar, pintar) debe adquirir y liberar una `HeldAction`; sin ella OnDemand deja de renderizar en mitad de la accion.
- Para depurar la entrega de teclado y ratón: `--debug-key-trace` traza ambos y TODOS los eventos de ventana por nombre (`event-trace`, con contadores de CursorMoved/RedrawRequested), escucha los botones crudos del dispositivo (`DeviceEvent::Button`) y colapsa las repeticiones de tecla (se acumulan como `repeats_previos=N`); `--debug-fake-key "<ms>:<tecla>"` lo inyecta (sufijo `:up` para la suelta); los eventos simulados llevan `synthetic=false`.
