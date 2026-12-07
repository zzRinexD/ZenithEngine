# Hoja de ruta (ROADMAP)

Deuda técnica y trabajo futuro **planificado, no implementado**. Cada punto
describe la forma objetivo y cómo se verificaría; no cambia el motor todavía.

## 0. Almacén de handles (3c.2, HECHO en gn-core)

`gn_core::store` ya existe (puro, sin GPU): `Handle<T>` (índice+generación, refcount
atómico), `Store<T>` (slots, `can_destroy` pura, `collect`, `collect_all`), `Cache<K,T>`
(mapa débil, revive). **HECHO en 3c.4 para mallas**: `Store<Mesh>` en el renderer,
`upload_mesh -> Handle<Mesh>`, `DrawItem.mesh` fuerte, destrucción diferida real con
`collect(frame_actual)` y aviso único por handle inválido. Texturas/materiales siguen
con su handle actual (se migrarán en 3c.6). La destrucción diferida evita destruir
recursos que la GPU aún lee.

## 1. Política de ventana sin foco (IMPLEMENTADA en 3b.1, D50)

`gn_platform::next_render_deadline(policy, last_render, now) -> Option<Instant>` con
`FocusPolicy { Always, Throttle(fps), Pause }`, basada en TIEMPO. Por defecto:
con foco = Always, sin foco = Throttle(15), minimizada = Pause (0 CPU). El bucle
usa `ControlFlow::WaitUntil`/`Wait`; los eventos del SO (resize, RedrawRequested)
se atienden siempre; al recuperar el foco se renderiza de inmediato. CLI
`--background-fps N|0|off`. `--screenshot`/`--frames`/tests fuerzan Always.

**Nota para física futura:** tras una pausa (Pause/Throttle largo), el `dt` del
siguiente frame puede ser enorme; con física (Rapier, paso fijo) debe limitarse
el dt (p. ej. máx 0.1 s) para no acumular pasos atrasados.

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

## 4. Licencia y publicación del repositorio (PENDIENTE)

El repo `zzRinexD/ZenithEngine` está **privado** y el nombre no coincide con el
proyecto (GameNgine): intencionado por ahora. Antes de hacerlo público hay que
decidir:

- Licencia: **MIT o Apache-2.0** (el workspace declara `MIT OR Apache-2.0` de
  forma provisional, pero no hay archivo `LICENSE`).
- Qué correo usar en los commits (autor: zzRinexD).
- Hasta entonces: **no** `git push` / `git push --tags`; el usuario sube cada
  hito tras aprobarlo. Tampoco reescribir historial ni mover tags publicados.
## 5. Limites conocidos (3e.1)

- Pool de descriptores: 258 sets (2 frame + 256 materiales). Agotarlo devuelve `RhiError` y `gn-app` sale con codigo 1; pendiente pool dinamico.
- Consola: ~30 `[Loader Message]` por arranque; pendiente moverlos solo al fichero de log o tras flag.
## 6. Pendientes 4a.1

- Micro salto de cámara tras reposo en OnDemand: sin verificar tras 3e.2 (candidato pendiente: frames en ráfaga con dt minúsculo tras despertar).
- Sombras: cache de shadow maps con invalidacion al mover luz o casters (4c); densidad constante por paginas y descarte de zonas sin receptores (Fase 8, tipo Virtual Shadow Maps).
- Luces puntuales y focales: hito posterior, UBO de N luces (nombre pendiente).
- Rafaga de frames a ~6,5 ms al despertar en OnDemand (cola de swapchain vacia): candidato a limitar intervalo minimo entre frames durante la actividad; pendiente de medir.
- Rafaga de frames a ~6,5 ms al despertar en OnDemand (cola de swapchain vacia): candidato a limitar intervalo minimo entre frames durante la actividad; pendiente de medir.
- Rafaga de frames a ~6,5 ms al despertar en OnDemand (cola de swapchain vacia): candidato a limitar intervalo minimo entre frames durante la actividad; pendiente de medir.
- Validacion en ventana real: el agente pierde el foco; las pruebas de reposo/plazos las valida el usuario.
- Validacion en ventana real: el agente pierde el foco; las pruebas de reposo/plazos las valida el usuario.