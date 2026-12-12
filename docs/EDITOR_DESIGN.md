# Diseño del editor (GameDitor)

Resumen del diseño acordado con el usuario. No es todavía un compromiso de
implementación: lo marcado como **DECIDIDO** viene del usuario y lo marcado como
**PROPUESTA POR CONFIRMAR** o **PENDIENTE** puede cambiar.

## Estructura

- GameDitor es **una ventana con paneles** alrededor de un **Viewport 3D**; el
  viewport es un panel dibujado en un render target offscreen (D65).
- Tres paneles: **Jerarquía**, **Explorador** y **Componentes**.
- Dos estados: **Editor** y **Modo Juego**.
- Navegación 3D **solo con click derecho** + WASD; W/S por la mirada, A/D
  lateral, Espacio/E sube, C/Control/Q baja, Shift acelera (D73). Q/E no chocan
  con futuras herramientas porque la cámara solo se mueve con click derecho
  apretado (intención de diseño, no verificado).
- Renderizado **bajo demanda** (3e): sin acciones sostenidas no se redibuja.
  Las acciones sostenidas (D67) están previstas, no implementadas.

## Jerarquía vs Explorador (DECIDIDO: no son lo mismo)

| Panel | Qué muestra | Origen | Equivalente en Unity |
|---|---|---|---|
| Jerarquía | Entidades de la escena abierta (hijos y sub-entidades Script) | El World en memoria (ECS) | Hierarchy |
| Explorador | Archivos del proyecto en disco: escenas, modelos, texturas, scripts `.lua`, prefabs | Carpeta del proyecto | Project |

Consecuencias de diseño de las notas (**PROPUESTA POR CONFIRMAR**, no decididas):

1. La escena es un archivo: aparece en el Explorador y su contenido abierto en
   la Jerarquía; guardar escribe el World en ese archivo.
2. Arrastrar del Explorador a la Jerarquía o al Viewport crea una entidad; la
   entidad guarda una referencia al archivo, no una copia.
3. Las referencias necesitan un identificador estable (UUID por asset con un
   `.meta` junto a cada recurso, o una base de assets) para que renombrar o
   mover un archivo no rompa las escenas.
4. Los prefabs primitivos (Cubo, Esfera, Cápsula, Plano) no son archivos: los
   genera el código y en el Explorador serían una carpeta virtual
   ("Primitivas"). Hoy Plano ya existe por código; Esfera y Cápsula siguen
   pendientes (ROADMAP).
5. El Explorador debe reaccionar a cambios externos del sistema de archivos;
   ese evento es un motivo más de repintado (`RedrawReason` nuevo).
6. Para evitar confusión con GameXplorer, el panel podría llamarse "Proyecto"
   o "Assets" en la interfaz. **Sin decidir.**
7. Si el Explorador oculta archivos internos (`.meta`, caché): **sin decidir**;
   propuesta: ocultarlos, como Unity.

## Decisiones abiertas

1. **Transform** — PENDIENTE. Propuesta: guardar solo Local; Global = Paterno ∘
   Local cacheado con marca sucia; Paterno solo lectura; editar Global reescribe
   Local.
2. **Scripts sin Transform** — PENDIENTE. Propuesta: heredan del ancestro
   espacial más cercano.
3. **Modo Juego** — PENDIENTE. Opción A: mismo proceso, segunda ventana y
   swapchain sobre el mismo dispositivo, copia del mundo. Opción B: proceso
   separado `gn-player`. B hará falta en la Fase 7.
4. **Material como recurso** que referencia texturas, en vez de un "componente
   Textura" — PENDIENTE; hay que decidirlo antes del 4b (PBR).
5. **Scripts** — PENDIENTE. Propuesta: fases fijas `start/update/fixed_update/late_update`;
   Lua 5.4 vía `mlua` (no verificado en esta máquina), con plan B Rhai.

## Shift para acelerar la cámara: estado real

Existe hoy: `crates/gn-platform/src/lib.rs:95` marca `axes.boost` con
`ShiftLeft`, y `crates/gn-core/src/camera.rs:77` multiplica la velocidad por
`BOOST`. Solo el Shift izquierdo; el derecho no acelera.

## Gizmo del Viewport (5c, hecho)

Estado real tras D97-D99, que sustituye a las ideas de gizmo abiertas
en las notas anteriores:

- **Técnica**: overlay 2D de egui tras la textura del Viewport,
  recortado al rect del panel. No entra en el render de `gn-rhi`: la
  imagen offscreen es la misma de antes de la 5c. Tamaño constante en
  pantalla y siempre encima por construcción; lo que se ve es lo que
  se agarra.
- **Herramientas**: Mover por ejes globales, Rotar con elipses en
  pantalla sobre ejes globales (rotación en cuaterniones de mundo,
  sin pasar por los ángulos del Inspector) y Escalar sobre los ejes
  locales de la entidad (la escala es local; un eje global en un
  objeto rotado sería cizalladura). Selector: botones sobre el
  Viewport y atajos W/E/R solo con el puntero sobre el Viewport.
  La Jerarquía es clicable desde 5d (D101): selecciona también a las
  entidades sin malla, que siguen sin gizmo por no tener origen.
- **Operaciones puras**: `inspector::set_global_position`,
  `inspector::set_global_rotation` y
  `inspector::set_scale_components`, con foto inicial al agarrar y
  objetivo absoluto por frame (una operación lógica por arrastre,
  lista para agrupar en undo). No hechos: manijas de plano y central
  en Mover, conmutador Global/Local. La luz direccional tiene marcador
  en el mundo 3D y gizmos de Mover y Rotar desde 5e (abajo), pero
  sigue sin contorno de silueta (no tiene malla) ni gizmo de Escalar.

## Jerarquía (5d, hecho)

Estado real tras D101:

- **Árbol clicable**: una fila por entidad visible del `World`, en
  profundidad, con indentación por nivel y flecha dibujada para
  plegar/desplegar donde hay hijos. Scroll vertical si no caben.
- **Selección compartida**: click en una fila selecciona esa entidad
  en la misma selección que usa el Viewport (contorno, gizmo e
  Inspector); click en el Viewport marca su fila y click en vacío la
  desmarca. Así se selecciona también la luz direccional, sin malla
  y sin contorno (con marcador y gizmo desde 5e, abajo). Seleccionar repinta el Viewport una
  vez (bajo demanda); pasar el cursor no lo re-renderiza.
- **Lógica pura** en `gn-editor/src/hierarchy.rs`: `visible_rows`
  (filas visibles según el estado de plegado `HierarchyState`),
  `icon_kind` (malla, luz o vacía) y `display_label` («Sin nombre»
  por gn-i18n cuando la entidad no tiene nombre).
- **Iconos dibujados** con el painter de egui, sin depender de glifos
  de la fuente de egui: cubo isométrico de tres caras (con malla),
  sol con rayos (luz) y círculo hueco (resto).
- **Plegado**: no cambia la selección. Si la selección queda oculta
  tras un ancestro plegado, se conserva y la fila visible de ese
  ancestro lo indica (flecha y punto naranjas, tooltip «Contiene la
  selección»); al desplegar, la fila aparece marcada.

## Luz en el mundo 3D (5e, hecho)

Estado real tras D102:

- **Representación**: cada luz direccional se dibuja como overlay 2D
  de egui (como el gizmo, D97): disco solar amarillo en su posición
  global y flecha en su dirección global, a tamaño constante en
  pantalla y siempre encima de la escena. Seleccionada lleva anillo
  blanco exterior. Sin marcador ni click si queda tras la cámara o en
  su plano; muy lejos sigue finita y de tamaño constante.
- **Click**: prioridad gizmo agarrado, marcador de luz, picking de
  mallas. Click en vacío deselecciona; el derecho solo mueve la cámara.
- **Gizmos**: Mover y Rotar funcionan como con una malla (operaciones
  globales de 5c, también con padre); Escalar no aplica nunca a una
  luz (botón deshabilitado y tecla R sin efecto con ella seleccionada).
- **Propiedades por tipo**: `World::transform_properties` (`gn-scene`)
  dice qué propiedades del Transform tienen sentido según los
  componentes (la luz no se escala). El Inspector no pinta la fila de
  Escala de una luz y Restablecer solo toca lo mostrado.
- **Bajo demanda**: mover la luz solo cambia el overlay (sin
  re-renderizar la textura); rotarla sí cambia la textura (dirección,
  iluminación y sombra).

## Regla futura (NO vigente todavía)

Solo se activa al crear `gn-editor`: "ningún literal visible al usuario en
`gn-editor`; todo pasa por `gn-i18n`" (D66). Mientras no exista ese crate, la
regla no se añade a `AGENTS.md`.
