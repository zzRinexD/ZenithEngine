# Hoja de ruta (ROADMAP)

Deuda técnica y trabajo futuro **planificado, no implementado**. Cada punto
describe la forma objetivo y cómo se verificaría; no cambia el motor todavía.

## 1. Política de ventana sin foco (función pura testeable)

Cuando la ventana pierde el foco, decidir qué hacer con el bucle de render. Se
modela como una **función pura** (sin winit ni GPU) para poder testearla:

```rust
// gn-platform (futuro)
pub enum FocusPolicy { Always, Throttle(u32), Pause }

/// Decide si se renderiza el frame `n` con la ventana sin foco.
pub fn should_render(policy: FocusPolicy, frame: u32) -> bool;
```

- `Always` → `true` (render libre; útil para capturas/offscreen).
- `Throttle(n)` → `frame % n == 0` (limita el ritmo sin pausar del todo).
- `Pause` → `false` (0 % CPU, como D19 al minimizar).

Tests: tabla de verdad de `should_render` para cada política y varios `frame`.
El `Host` consultaría la función en `RedrawRequested`/`about_to_wait`.

## 2. Física con Rapier detrás de `gn-physics`

Wrapper propio que **no expone tipos de Rapier** (igual que `gn-scene` con hecs,
D44). Contrato:

- **Paso fijo** (`fixed_step`, p. ej. 1/60 s) con acumulador; la lógica avanza a
  paso fijo y el render **interpola** entre el estado previo y el actual usando
  el alfa del acumulador (evita judder y determinismo).
- API: `Physics::step(dt)`, `spawn_body(...)`, `set_transform(...)`, y lectura de
  `GlobalTransform` para las entidades de `gn-scene`.
- Test: con `dt` variable, la simulación a paso fijo produce el mismo resultado
  que a `dt` fijo (determinismo); la interpolación es monótona entre estados.

No se añade Rapier como dependencia hasta que exista la fase de física.

## 3. Timestamp queries de GPU para el overlay

Medir el coste real de GPU (no solo CPU) con `VkQueryPool` de tipo `TIMESTAMP`:

- Escribir `vkCmdWriteTimestamp` al inicio/fin del render y resolver a CPU con
  `vkGetQueryPoolResults` (con el periodo de `limits.timestampPeriod`).
- Exponer por frame: ms de GPU y desglose (p. ej. opaco vs rejilla) para un
  overlay futuro.
- Verificación: sin errores de validación; los timestamps crecen de forma
  monótona y el delta es coherente con el frame time de CPU.

Tampoco se implementa ahora (el overlay y el profiling de GPU llegan con el
editor).