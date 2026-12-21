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

## 2. Fase 6: Física con Rapier detrás de `gn-physics` + Audio con rodio (COMPLETADA)

Wrapper propio que **no expone tipos de Rapier** (igual que `gn-scene` con hecs,
D44): `crates/gn-physics` sobre `rapier3d` 0.36. Contrato:

- **HECHO**: paso fijo (1/60 s) con acumulador en el Modo Play del editor
  (`fixed_update`); la simulación se construye desde el snapshot efímero al
  arrancar y se destruye al parar. Componentes `Collider` y `Physics` en
  `gn-scene` (serializados en `.zen`, editables en el Inspector con historial)
  y escena por defecto lista para caer con F5.
- **PENDIENTE**: interpolación del render entre el estado previo y el actual con
  el alfa del acumulador (hoy se dibuja el último paso: con 60 Hz fijos y frames
  variables puede haber judder).
- **PENDIENTE**: eventos de colisión/trigger y scripts sobre el paso fijo.

Rapier ya está integrado como dependencia de `gn-physics` (Rust puro, sin
compilador C/C++).

### Audio (COMPLETADO): `gn-audio` con rodio

`crates/gn-audio` envuelve `rodio` 0.23 (decodificadores symphonia de wav, ogg
y mp3) sin exponer sus tipos, como el resto de fachadas del motor:

- **HECHO**: mezclador con varios canales a la vez (`Player` 2D y
  `SpatialPlayer` 3D), caché de muestras en RAM por ruta (`Arc<Vec<u8>>`, se
  reproduce desde memoria sin volver a leer disco), oyente 3D con oído
  izquierdo/derecho a ±0.09 m del eje derecho de la cámara, y atenuación
  lineal configurable por distancia (`max_dist`, 25 m por defecto).
- **HECHO**: API global `audio.*` en Lua (`play`, `play_loop`, `play_at`,
  `play_on`, `loop_on`, `stop`, `set_volume`, `stop_all`) con handles opacos
  únicos por instancia de script; los sonidos ligados a entidad siguen su
  posición cada frame.
- **HECHO**: ciclo de vida del Modo Play (se crea al arrancar, se destruye al
  parar; F6 pausa también los sonidos) y modo silencioso seguro sin
  dispositivo de salida (headless/CI), abriendo el dispositivo bajo demanda
  con el primer sonido.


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
- Buscar si ya existe otro proyecto llamado "Zenith Engine" (no verificado).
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
- Validacion en ventana real: el agente pierde el foco; las pruebas de reposo/plazos las valida el usuario.
- Prefabs del editor: Plano ya existe por codigo (`gn_rhi::plane_mesh`, 4a.5); Esfera y Capsula siguen pendientes.

## 7. Orden de trabajo previsto (docs.1, D65-D67)

1. Mini-hito de documentación (este `docs.1`): D65, D66, D67, README,
   ARCHITECTURE, EDITOR_DESIGN y ROADMAP.
2. ~~4a.6: arreglar `max_lod = 0.0` del sampler~~ **HECHO** (mips muestreados,
   `sampler_lod_range`, goldens revisados uno a uno; D68).
3. ~~3e.7: acciones sostenidas~~ **HECHO** (`HeldActions`, render continuo
   mientras se sostiene, margen de 250 ms al soltar y luego reposo; D67).
4. Pendientes menores:
   - Usar o borrar `exit_due` (el Host no la llama).
   - Unificar `script_at` (se calcula en dos sitios).
   - El contador `FPS:` marca valores falsos tras un reposo: reiniciar la
     ventana de medida al despertar.
   - Anotación del `[Loader Message]` (ver sección 5).
5. Fase 4: decidir Material como recurso, luego 4b PBR, 4c sombras
   direccionales (caché e invalidación; criterio principal S_B ≈ 0,15 y S_A
   solo parcial ≈ 0,55 esperado, por máscara de rayos) y 4d presets de calidad.
6. Antes de la Fase 5: `docs/EDITOR_DESIGN.md` revisado y el hito `gn-i18n`. **HECHO**
   con la 5a etapa 1 (`gn-i18n` creado junto al primer editor, D80/D86).
7. Fase 5a (primer editor): **HECHA** (etapas 1-3, D80-D95, tag `5a`).
8. Fase 5b (Inspector por secciones): **HECHA** (secciones plegables
   estilo Unity, Rotación en grados YXZ y Escala > 0 editables, D96 con
   la corrección 5b-bis, tag `5b`).
9. Fase 5c (gizmo del Viewport): **HECHA** (Mover por ejes globales,
   Rotar con elipses en pantalla en cuaterniones globales y Escalar
   sobre los ejes locales, overlay 2D de egui fuera del render de
   `gn-rhi`, D97-D99, tag `5c`).
10. Fase 5c.1 (sombras en el Viewport del editor): **HECHA** (el editor
   arranca con las sombras activadas, como gn-app y con la misma
   calidad de 4c.5, D100, tag `5c.1`).
   Pendientes anotados tras el cierre, sin fase nueva inventada todavía:
   pulido del Inspector
   para casos de tecleo intermedio (vacío, `-`, `.`, basura, Escape);
   extras de gizmo no hechos (manijas de plano en Mover, conmutador
   Global/Local, gizmo de luz); posible desbordamiento del panel
   Componentes con la ventana maximizada (visto en capturas de esta
   sesión, no verificado); entidades con padre en ventana real (cubiertas
   por tests unitarios, no verificadas en ventana); poder redimensionar
   el ancho del panel Componentes (hoy 300 pt por defecto y por mínimo);
   contraste dinámico del outline (hoy blanco fijo en `OUTLINE_RGBA`);
   undo/redo, guardar/cargar escenas, Explorador con archivos,
   añadir/quitar componentes, caché del mapa de sombras (4c.6), coste de
   las sombras de 4c.5 y `cargo fmt` de los 3 ficheros ajenos (`cli.rs`,
   `capture.rs`, `gn-rhi/src/shadow.rs`) en commit aparte.
11. Fase 5d (Jerarquía clicable y con buen aspecto): **HECHA** (árbol
    clicable con la selección compartida con el Viewport, también para
    la luz sin malla; plegado con aviso de selección oculta; iconos
    dibujados por tipo y nombre por defecto por gn-i18n, D101, tag
    `5d`). Pendiente anotado tras el cierre: los extras de Jerarquía no
    hechos (renombrar, crear, borrar, duplicar, reparentar arrastrando,
    multiselección, buscador, menú contextual).
12. Fase 5e (luz direccional en el mundo 3D): **HECHA** (marcador con
    flecha de dirección en overlay de egui, selección por click en el
    Viewport con prioridad sobre el picking de mallas, gizmos de Mover
    y Rotar reutilizando las operaciones globales de 5c, nunca Escalar,
    y `World::transform_properties` en `gn-scene` como fuente única de
    qué propiedades del Transform tienen sentido por entidad, D102,
    tag `5e`). Pendientes reales anotados tras el cierre, sin inventar
    fases: otros tipos de luz (puntual, foco), luz ambiental como
    componente propio (hoy es el parámetro `--ambient` del render),
    componente cámara (usará `transform_properties`) y gizmo para la
    intensidad y el color. El resto de pendientes anteriores sigue
    vigente.
13. Fase 5f (nuevo aspecto: tema visual y maquetación): **HECHA**
    (paleta centralizada en `theme.rs` con contraste verificado,
    fuente Inter incrustada con su OFL, etiquetas no seleccionables,
    distribución fija final 3/16, 3/16 y 1/4 con barra 1/24 mín.
    30 pt en `layout.rs`, Inspector responsivo con umbral de 44 pt,
    herramientas con iconos dibujados y asignación manual de paneles
    sin `egui::Panel` por el parpadeo medido al arrastrar maximizado,
    D103, tag `5f`). Pendientes reales anotados tras el cierre, sin
    inventar fases: el Explorador no tiene scroll (habrá que reponerlo
    cuando tenga archivos reales, midiendo antes que no desplaza el
    panel: medido que un ScrollArea interior desplazaba el panel
    inferior 2 pt a 720 de alto en egui 0.38); las capturas del agente
    salen recortadas por el escalado de pantalla de esta máquina (el
    panel derecho no se verifica en captura completa a 1600x900, sí
    por el test de UI de rectángulos); comprobar con un test si entrar
    en un campo del Inspector con más de 3 decimales y salir sin
    teclear cambia el valor por el redondeo del formateador al
    confirmar (hoy solo existe el test puro de formato); y el resto
    de pendientes anteriores sigue vigente.
14. Fase 5g (deshacer/rehacer): **HECHA** (Ctrl+Z deshace y Ctrl+Y /
    Ctrl+Shift+Z rehacen sin menús nuevos; un comando por arrastre
    del gizmo o del Inspector —arrastre de campo, tecleo confirmado
    o Restablecer— con fotos exactas del `Transform` local, rotación
    sin pasar por grados, identidad estable por entidad
    `StableEntityId` para que los comandos sobrevivan a recrear
    entidades al deshacer un borrado, límite `HISTORY_LIMIT = 100` y
    guardas de foco/arrastre, D104, tag `5g`). Validada por el usuario
    en ventana real (gizmos, luz, Inspector, foco, casos límite y
    reposo) sin ajustes pedidos. Pendientes reales anotados tras el
    cierre, sin inventar fases: mantener Ctrl+Z pulsado no repite
    (decisión deliberada de `shortcut_for`, ajustable si molesta);
    los campos de la luz no generan comandos porque son de solo
    lectura (cuando color e intensidad sean editables necesitarán su
    comando); revisar `HISTORY_LIMIT` cuando existan comandos de
    borrado, que guardan componentes y pesan más que una foto de
    `Transform`; el historial no se guarda al cerrar (vive solo en
    memoria de la sesión del editor); el test de entrar y salir de un
    campo sin teclear para el redondeo a 3 decimales sigue pendiente
    (apuntado ya tras la 5f); y el resto de pendientes anteriores
    sigue vigente.
15. Hito 4e (varias luces direccionales): **HECHO** (renderer y
    `gn-app`: hasta 8 luces que se suman con el ambiente una sola
    vez y una sombra propia por luz marcada, tope 4 con la misma
    calidad de 4096², mapas bajo demanda 128/256/512 MiB con 1/2/4
    luces y caché de sombras por huella (4c.6 parcial), sin
    tratamiento de sobreexposición, `--extra-light` repetible y
    golden `two_lights_900x600.png` con dos luces con sombra; editor
    multiluz: todas las luces en el Viewport, selección por
    marcador, Inspector de luz editable con undo y flag
    `--second-light`, filas del Inspector en línea o apiladas por
    fila con el texto real y cabeceras visibles; D105, tag `4e`;
    con una luz ningún golden existente cambió). Validado por el
    usuario a mano en ventana. Pendientes reales tras el cierre,
    sin inventar fases: cerrar la 4c.6 (liberar los mapas de slots
    al bajar el número de luces con sombra y medir el coste formal
    con timestamps de GPU); el muestreo PCF es la parte cara con
    varias luces (bajar taps o calidad es decisión del usuario, no
    se ha hecho); luces puntuales y focos aparte; flake de
    `hundred_mesh_reloads` en `gn-app` (una suite completa tardó
    1912 s y falló saliendo a los 150 frames; reejecutado suelto
    pasó 3 veces, causa no verificada); las 4 líneas ERROR de sync
    validation de D77 no verificadas en 4e; `cargo fmt` de
    `cli.rs`, `capture.rs` y `gn-rhi/src/shadow.rs` en commit
    aparte; el test de entrar/salir de un campo del Inspector sin
    teclear (redondeo a 3 decimales); mapeo de tonos si la
    sobreexposición molesta.
16. Fase 5h (crear y eliminar entidades): **HECHA** — menú
    contextual de la Jerarquía (Cubo, Esfera, Cápsula, Plano y Luz
    direccional, esta deshabilitada con 8) que crea en la raíz a
    (0, 0.5, 0) con nombre único, selección y Mover; «Eliminar»
    borra la entidad y toda su descendencia; todo
    deshacible/rehacible exacto por instantáneas e ids estables
    (`CreateEntity`/`DeleteEntities` sobre el historial de la 5g,
    registro único `StableRegistry`); Esfera y Cápsula generadas en
    `gn-rhi` con normales suaves y compartidas (crear/eliminar no
    duplica memoria GPU); flag `--demo-hierarchy` con un Padre de
    dos hijos solo para esa sesión. Validada por el usuario en
    ventana. D106, tag `5h`. Pendientes reales anotados tras el
    cierre: la 5i (reordenar y reparentar) y la 5j (carpetas
    visuales) de abajo; tecla Supr para borrar la selección (no
    incluida en 5h); cerrar la 4c.6 (liberar los slots de sombra
    al bajar el número de luces y medir con timestamps de GPU); el
    muestreo PCF como parte cara con varias luces (bajar taps o
    calidad es decisión del usuario, no se ha hecho); el flake de
    `hundred_mesh_reloads` (causa no verificada); las 4 líneas
    ERROR de sync validation de D77 no verificadas en 4e/5h;
    `cargo fmt` de `cli.rs`, `capture.rs` y `gn-rhi/src/shadow.rs`
    en commit aparte; el test de entrar/salir de un campo del
    Inspector sin teclear (redondeo a 3 decimales); mapeo de tonos
    si la sobreexposición molesta; y `HISTORY_LIMIT = 100` a
    revisar si el borrado de árboles grandes lo exige.
17. Fase 5i (reordenar y reparentar): **PENDIENTE (plan)** — cambiar el orden
    entre hermanos y el padre desde la Jerarquía (arrastrando o con
    acciones), como comando más del historial (D104) con la
    conversión local/global ya existente para el Transform.
18. Fase 5j (carpetas visuales sin Transform): **PENDIENTE (plan)** —
    carpetas en la Jerarquía que no son entidades espaciales (sin
    `Transform` que mover con el gizmo ni que pintar en el
    Inspector), solo para organizar; decidir si son entidades con
    un componente marcador o algo fuera del `World`.

### Observaciones del 3e.7 (2026-12-08)

- Bug D69: tras soltar una tecla apretada antes de la captura, la primera
  pulsación nueva no mueve (reporte del usuario en ventana real). No
  reproducido en simulación; pendiente traza real con `--debug-key-trace`.
- Click derecho con W apretada: a veces NO captura el cursor (reporte del
  usuario, 3e.7.2). En el log no aparece ninguna línea `captura:` ni `accion
  sostenida CameraNav adquirida` ni `no se pudo` durante ~2.4 s con W apretada
  (`KeyW Pressed +6403ms`, repeticiones cada ~30 ms, `KeyW Released +8777ms`,
  todo con `captura=false`). Sin causa verificada; `--debug-key-trace` ya traza
  también el ratón.
- 3e.7.5: el síntoma «soltar y volver a pulsar W con el click apretado no
  avanza» sigue **ABIERTO**. Hipótesis sin verificar: la suelta de W llega
  tarde o la nueva pulsación llega marcada como repetición o sintética. Hace
  falta traza completa sin filtrar (`--debug-key-trace`). Corregido en 3e.7.5
  el filtro por ignoradas en los ejes (D70).
- 3e.7.4: el bug del click derecho sigue **ABIERTO**. Hipótesis H2 (el click no
  llega a la ventana, p. ej. porque da el foco) sin verificar; el segundo
  síntoma (W soltada y vuelta a pulsar sin avanzar) sigue sin explicar con los
  datos. El modelo nuevo (D70: teclas de movimiento solo dentro de la captura)
  es un cambio de modelo, no un arreglo demostrado.
- 3e.7.3 (datos del usuario, ventana real): con W apretada ~5 s al arrancar,
  click derecho sobre la escena 3D: NINGÚN `MouseInput` de ningún botón antes
  de +15991ms; tampoco `captura omitida`, `set_cursor_grab` ni `no se pudo`. Los
  `KeyW` sí llegan (captura=false) y un click izquierdo posterior (+24378ms) sí
  se traza. Tras una pérdida y recuperación de foco (05:03:22 a 05:03:26) las 8
  capturas siguientes salieron al primer intento. No se sabe si el evento no
  llegó a winit, si winit lo descartó o si la traza lo omitió: `--debug-key-trace`
  ahora traza TODOS los eventos de ventana y los botones crudos del dispositivo.
  Causa NO verificada.

- Etiqueta del primer `activo`: sale de `RedrawState::last_reason` (último motivo
  solicitado), no del motivo de la activación. Medido: con la regla
  `activo (Some(Resize))` y sin ella `activo (Some(Input))`, con el contador
  `Resize` igual (3) en ambos. Pendiente decidir si se etiqueta con el motivo
  real de la transición.
- «A veces no entra» en la navegación con una tecla ya apretada: no reproducido
  en la máquina del agente (sin foco ni click real). Hipótesis NO verificada:
  fallo intermitente de `set_cursor_grab` que desde 3e.7 termina la captura
  (`release_all`). Si persiste en la ventana real, revisar ese camino.

- 3e.7.6 (D71): el log real de la última sesión mostró que los dos right-click
  que no capturaron tenían el cursor FUERA de la ventana (`CursorLeft` previo,
  `Focused(false)` inmediato); los que capturaron tenían `CursorEntered`. El
  click se perdió en otra ventana. Arreglado lo que dependía de la app: se
  reintenta la captura mientras el botón derecho siga físicamente apretado (p.
  ej. al recuperar el foco), un fallo de `set_cursor_grab` ya no olvida el botón
  y un watchdog libera la captura si el `Focused(false)` se pierde. **Pendiente
  validación del usuario en ventana real.**

- 3e.7.6 (D72): el usuario decidió quitar el bloqueo de D69/D70: una tecla de
  movimiento mantenida desde antes cuenta en cuanto empieza la captura (modelo
  de nivel de D57). Se eliminó la maquinaria de ignoradas. El síntoma «el
  cursor no se deja mover» se reproduce también en otro motor según el usuario:
  es del PC, no de GameNgine.

### Observaciones del 4a.5 (no estaban en ROADMAP)

- En la escena `shadows` NO se ve el gizmo de ejes aunque el flag lo mantiene.
  Hipótesis NO verificada: los ejes X/Z están en y=0 y quedan tapados por el
  plano, y el eje Y queda dentro del cubo A.
- Los cubos de esa escena mostraban ruido fino (~2 px por casilla) por el mismo
  `max_lod = 0.0`; **corregido en el 4a.6** (D68).

## 8. Pendientes tras el cierre 3e.7.6 (docs.2)

Estados reales; en docs.2 no se cambia código.

- **Clic extra para entrar en foco con una tecla (W) apretada**: observado por el
  usuario en ventana real y ocurre también en otros motores. Hipótesis NO
  verificada: comportamiento de Windows / del PC del usuario. Sin cambios de
  código.
- **Alt-Tab con click mantenido y cierre con la X con click mantenido**: no
  probados.
- **Rama real de fallo de `set_cursor_grab`**: no simulada en tests; solo se llama
  a `capture_failed` directamente.
- **`raw_right_down` con el botón derecho soltado fuera de la ventana**: no
  verificado. Dato del log real del usuario: tras `Focused(false)` los
  `DeviceEvent::Button` del botón IZQUIERDO siguieron llegando con `foco=false`;
  con el botón derecho no se ha medido.
- **Validación A/B/C del usuario en ventana real**. A y B confirmadas por el log;
  C solo por la palabra del usuario:
  - A) W apretada sin click derecho no mueve; al apretar el click derecho con W ya
    apretada, la cámara avanza de inmediato.
  - B) Soltar el click derecho con W apretada para la cámara.
  - C) Con click derecho y W suelta no se mueve; al pulsar W avanza y al soltarla
    para.
- **SYNC-HAZARD preexistentes** (synchronization validation, idénticos antes y
  después del shadow map): transición de layout tras `vkCmdBlitImage` /
  `vkCmdCopyBufferToImage` en la subida de texturas, y barrera del swapchain tras
  `vkAcquireNextImageKHR`. No son del pase de sombras; pendiente propia.

### Observaciones del 3f (D73)

- Cámara de vuelo implementada y testeada (función pura de la cámara, `movement_axes`,
  Host y e2e de traza con números). La sensación con teclado y ratón reales **solo la
  prueba el usuario en su ventana**.

## 9. Plan de sombras direccionales (4c)

Estado: **4c.1 HECHO** (D74): pase de profundidad 2048² D32 desde la luz, matriz
ortográfica ajustada a la escena, redibujado cada frame y volcado con
`--debug-dump-shadowmap`. **4c.2 HECHO** (D75): el shader principal lo muestrea
con sombra dura (sampler de comparación NEAREST), un mapa por frame en vuelo,
bias en unidades de mundo y `--no-shadows`.
**4c.3 HECHO** (D76): PCF de rejilla `(2r+1)²` con `--shadow-pcf 0..3` (por
defecto 2). **4c.4 HECHO** (D77): PCF ancho con `--shadow-spread` y sesgo de
plano receptor. **4c.5 HECHO** (D78): bordes suaves de verdad con disco
Vogel sobre mapa de 4096 y sampler lineal comprobado.

- ~~**4c.2**: muestrear el mapa en el shader principal (PCF básico)~~ **HECHO**
  sin PCF (sombra dura, D75); el PCF pasa a 4c.3.
- ~~**4c.3**: PCF y calidad del muestreo (radio y taps, filtrado de profundidad,
  ajuste de resolución del mapa)~~ **HECHO** (D76): PCF de rejilla `(2r+1)²` con
  `--shadow-pcf 0..3` (por defecto 2); pendiente el ajuste fino de resolución y
  penumbra variable, que no se han hecho.
- ~~**4c.4**: PCF ancho con taps separados y sesgo de plano receptor~~ **HECHO**
  (D77): `--shadow-spread` (por defecto 2.0) y sesgo de
  plano receptor analítico.
- ~~**4c.5**: bordes suaves de verdad~~ **HECHO** (D78): de cerca ya no se
  ven los texels; disco Vogel de 32 taps con sampler lineal comprobado
  sobre mapa de 4096, aprobado a ojo por el usuario en ventana real con el
  encuadre cercano repetible de D78.
- **Bug de captura tras Alt+Tab (D79)**: corregido; al volver con el botón ya
  suelto fuera no se recaptura, y con el botón aún apretado se reengancha
  como en D71.
- **4c.6**: caché/invalidación del mapa de sombras: **HECHA PARCIAL
  en 4e** (D105: huella por slot y frame en vuelo de dirección de luz,
  caja e ítems que proyectan; mover solo la cámara reutiliza los
  mapas y cualquier cambio de esos insumos regraba, nunca una sombra
  vieja). Falta para cerrarla del todo: liberar los mapas de slots ya
  no usados al bajar el número de luces con sombra (hoy se conservan
  hasta el cierre) y medir el coste formal con timestamps de GPU.
- **Material como recurso y 4b PBR siguen pospuestos** (decisión del usuario): no
  se tocan en 4c.
- **Coste de las sombras medido en FPS (D78)**: con el mapa de 4096² el FPS
  por defecto baja a 123.9/141.0 frente a 345.4/335.0 en 4c.4; el coste
  formal con timestamps de GPU sigue sin medir.
- **Flake de tests de ventana (4c.1)**: una ejecución completa de `capture` falló
  una vez y el nombre del test no se capturó en el informe. Repetida 10 veces:
  **10/10 en verde**, flake **no identificado**. Una ejecución tardó 590.5 s (carga
  de la máquina); el resto ~136 s.
- **Pendientes tras 4c.4 (D77)**: SYNC-HAZARD y ERROR de sync validation
  preexistentes (16 ERROR / 12 SYNC-HAZARD, idénticos en 4c.3 y 4c.4, ver D77);
  flake de un test de ventana de 4c.1 sin causa; coste GPU del pase de sombras
  sin medir formalmente; la medición de FPS sin sombras no es comparable con la
  del cierre 1.
- `--debug-dump-shadowmap` se omite con `--no-light` (línea de log clara, sin
  fichero): sin pase de sombras no hay nada que volcar.
## 10. Scripting Lua (D108): pendientes

Lo implementado está en D108; esto es lo que queda anotado, sin fase nueva inventada:

- **Eventos de fin de contacto**: solo se entregan los `Started` de Rapier
  (`on_collision`/`on_trigger`); un `on_collision_exit`/`on_trigger_exit` con los
  `Stopped` queda pendiente si un script real lo pide.
- **Recarga en caliente durante el Play**: hoy el `.lua` se lee al arrancar; el
  botón ↻ del Inspector redetecta variables en modo edición, pero editar el
  archivo con el Play en marcha no recrea las instancias.
- **Persistencia del estado de ejecución**: las variables de Lua viven solo en la
  sesión del Play; al parar se descartan las máquinas enteras (los `vars` del
  `.zen` son los valores de partida).
- **Una máquina de Lua por instancia**: el aislamiento es total a cambio de
  memoria por script (decenas de KB por VM); si un juego real tiene cientos de
  scripts, medir y valorar entornos aislados sobre una sola VM.
- **API más amplia**: no hay acceso a la cámara activa, a crear/destruir
  entidades, a clonar/prefab, ni a sonido; el orden `YXZ` de los ángulos y la
  semántica global de posición/rotación están documentados en D108.
- **Depuración**: sin pausa por script, sin stack trace en la barra de estado
  (el mensaje de mlua sí incluye la traza en consola para errores de ejecución).
- **Validación en ventana real** del usuario: escribir scripts, verlos correr en
  Play y usar los controles del Inspector.

## 11. Fase 7: Exportación de juegos (CERRADA PARA PC: Windows/Linux)

- **HECHO (D124)**:
  - `Archivo -> Exportar…`: modal con nombre del juego, carpeta de salida, modo
    de ventana (1280x720, 1920x1080, maximizada o pantalla completa) y estado en
    vivo; la compilación y el empaquetado corren en un hilo secundario sin
    congelar el editor.
  - Exportación: guarda la escena y el manifiesto, compila `gn-runtime` en
    release y copia el ejecutable renombrado, `game.zenproj` con la
    configuración de ventana, `scenes/` y `assets/` a la carpeta de salida.
  - Runtime standalone dedicado `gn-runtime` (D126): ejecutor limpio del
    juego exportado (sin rejilla, ejes, cámara libre, captura de cursor ni
    límite de FPS en segundo plano), con `--game`, `--validate` y
    auto-detección del `.zenproj` junto al ejecutable. `gn-app` conserva su
    modo juego como visor de pruebas.
  - La exportación compila `gn-runtime` en release y muestra el progreso real
    de cargo («Compiling <crate>…») con barra animada en el modal.
  - `game.quit()` en Lua: en el editor detiene el Modo Play (la ventana del
    editor sigue); en el runtime cierra la ventana y el proceso.
  - `gn-project`: manifiesto del proyecto compartido por editor y runtime.
  - Paridad visual y física del runtime (D125): texturas del componente
    Texture subidas a VRAM con caché por fuente, todas las primitivas de un
    modelo unidas en una sola malla y colliders de forma Malla con su
    geometría de triángulos.
- **CIERRE PC (D126)**: Fase 7 cerrada para PC (**Windows y Linux nativo**).
  El runtime es el mismo binario Rust en ambas plataformas y la exportación es
  de la plataforma anfitriona. Con esto, **Zenith Engine 1.0** para PC.
- **PENDIENTE**:
  - Empaquetado móvil (Android) y cross-compilación desde Windows.
  - Verificación en ventana real del camino con ventana (la validación
    headless sí está probada).
