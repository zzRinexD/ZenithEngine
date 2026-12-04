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
cargo desde `VsDevCmd.bat -arch=x64`. No hay binarios de terceros en el repo.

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
