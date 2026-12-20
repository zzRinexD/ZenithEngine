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
- **Crear y eliminar (5h, D106)**: click derecho sobre una fila o
  sobre el espacio vacío abre un menú contextual con Cubo, Esfera,
  Cápsula, Plano y Luz direccional (esta deshabilitada con 8
  luces); sobre una fila suma «Eliminar». Todo lo creado nace en
  la raíz en (0, 0.5, 0) sin rotación ni escala, con nombre único
  («Cubo 2» si hace falta), queda seleccionado con Mover, y tanto
  crear como eliminar (con toda la descendencia) son comandos del
  historial que se deshacen/rehacen exactos por instantánea e id
  estable. El flag de arranque `--demo-hierarchy` añade un Padre
  con dos hijos solo para esa sesión (para probar el borrado en
  cascada sin esperar al 5i).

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
- **Varias luces en el motor y en el editor (4e, D105)**: el
  renderer suma hasta 8 luces direccionales (`World::directional_lights`
  en `gn-scene`, `Renderer::set_lights` en `gn-rhi`) y cada luz
  marcada proyecta su propia sombra (tope 4; si ninguna, ninguna),
  con el ambiente sumado una sola vez. El Viewport del editor pasa
  TODAS las luces del mundo a cada render (con su marca de sombra),
  así que con dos luces con sombra se ven las dos sombras; cada luz
  se selecciona por su marcador y con Mover/Rotar como la primera
  (Escalar deshabilitado con cualquiera). En el Inspector, la
  sección de luz tiene el color (R/G/B), la intensidad y la casilla
  «Proyecta sombra» editables, con el mismo agrupamiento por
  interacción y undo (comando `SetLightProperties` con foto antes/
  después) que el Transform; los valores inválidos se rechazan sin
  registrar. Para ver dos luces sin tocar la escena por defecto,
  el arranque admite `--second-light` (contraluz con sombra a
  `(-2.2, 1.6, 0)`); sin el flag la demo es la de siempre. Con la
  caché de mapas (4c.6 parcial), mover una luz (su posición no
  entra en la huella ni cambia la iluminación direccional) no
  regraba mapas ni textura; rotarla, mover un caster, cambiar su
  color/intensidad visibles o marcar/desmarcar su sombra sí
  actualizan imagen y sombras en el acto, sin repintado continuo.
- **Bajo demanda**: mover la luz solo cambia el overlay (sin
  re-renderizar la textura); rotarla sí cambia la textura (dirección,
  iluminación y sombra).

## Distribución y tema (5f, hecho)

Estado real tras D103:

- **Distribución fija** (`gn-editor/src/layout.rs`, función pura
  `panel_layout(tamaño) -> PanelLayout`): barra de menú a todo el
  ancho con alto `max(alto/24, 30 pt)`, Jerarquía y Componentes a
  3/16 del ancho cada uno, Explorador a 1/4 del alto solo bajo el
  Viewport y el Viewport en el resto, sin huecos ni solapes ni bordes
  arrastrables. Las fracciones son constantes con nombre
  (`SIDE_WIDTH_FRACTION`, `EXPLORER_HEIGHT_FRACTION`,
  `MENU_HEIGHT_FRACTION`, `MENU_MIN_HEIGHT`): cambiar la distribución
  es tocar un número. Ventana inicial 1280x800 y mínima 1200x720
  (a ese mínimo, laterales de 225 pt). La asignación a rectángulos es
  manual con scopes sobre los rects de la función, sin `egui::Panel`:
  el PanelState de egui 0.38 realimentaba el borde derecho del
  Viewport durante los arrastres continuos (medido), y con scopes la
  geometría es exactamente la función pura.
- **Tema** (`gn-editor/src/theme.rs`, único sitio con colores de
  interfaz): base `#121212`, texto `#EDEDED` (atenuado `#9A9A9A`),
  un solo acento `#3B82F6` para selección y activo (con texto oscuro
  encima, 5.09:1 medido por `contrast_ratio`; el blanco daría ≈3.1:1
  y el umbral de 4.5 no baja), capas de fondos derivadas (campos,
  hover, marco del Viewport, barra de menú) y los colores de eje
  X/Y/Z de siempre centralizados. Estilo global con
  `interaction.selectable_labels = false`: ninguna etiqueta ni título
  se selecciona con el ratón, y los campos de edición siguen igual.
- **Tipografía**: Inter Regular y SemiBold incrustadas
  (`crates/gn-editor/assets/fonts/` con su licencia OFL, excepción
  deliberada a no versionar binarios); test de cobertura de glifos
  sobre todas las claves de gn-i18n en ambas familias.
- **Inspector responsivo**: cada fila (Posición, Rotación, Escala y
  Color) decide su disposición con el texto real de sus valores en
  ese momento: en línea con la etiqueta si cabe todo, etiqueta
  arriba con los tres campos en línea si solo cabe así, o apilada
  a todo el ancho útil; la decisión se mantiene mientras dura la
  interacción con la fila (sin saltos al arrastrar) y ningún campo
  desborda el panel a ningún tamaño permitido ni con valores largos
  (test de rects a 1200x720, 1600x900, 1920x1080 y 2560x1440). Sin
  «-0.0» nunca (`format_editor_value`). Los canales del color se
  llaman R/G/B. Las cabeceras de sección (flecha + cuadradito de
  color + palabra) llevan color de texto explícito `TEXT_NORMAL`:
  el `strong` sin color resolvía al fg del widget activo (oscuro
  de selección, `#121212`) y la palabra salía invisible sobre el
  fondo (medido por contraste, D105). Jerarquía con truncado por
  elipsis medido con las fuentes reales. Barra superior con el
  botón «Archivo» (sin funciones todavía) y herramientas con iconos
  dibujados y tooltip de atajo.

## Deshacer/rehacer (5g, hecho)

Estado real tras D104, validado por el usuario en ventana:

- **Ctrl+Z** para deshacer y **Ctrl+Y** o **Ctrl+Shift+Z** para
  rehacer, sin menús nuevos (la barra sigue solo con «Archivo»).
  Las repeticiones de tecla mantenida no cuentan: un gesto es un
  paso. Sin nada que deshacer o rehacer, el atajo no hace nada.
- **Un comando por interacción**: cada arrastre del gizmo (Mover,
  Rotar o Escalar, también sobre la luz), cada arrastre de un campo
  numérico del Inspector, cada valor tecleado y confirmado y cada
  pulsación de «Restablecer» son una sola operación; si el valor
  final es igual al inicial no se registra nada. La selección nunca
  se deshace. Los campos de la luz (color, intensidad) siguen de
  solo lectura, sin comandos todavía.
- **Fotos exactas**: el comando guarda el `Transform` local antes y
  después y reaplica la foto tal cual (cuaternión incluido, sin
  pasar por grados): deshacer no degrada la orientación en ciclos
  de deshacer/rehacer, y con padre restaura la local exacta y con
  ella la posición en el mundo.
- **Identidad estable**: los comandos guardan un id lógico estable
  por entidad, no el handle generacional; el editor lo resuelve al
  aplicar. Cuando en 5h deshacer un borrado recree una entidad con
  un handle nuevo, su misma clave se remapeará al handle nuevo y
  los comandos anteriores la seguirán encontrando (diseño en D104).
  Límite: 100 comandos (`HISTORY_LIMIT` en
  `gn-editor/src/history.rs`).
- **Enganche de lo estructural (5h/5i, diseñado, sin implementar)**:
  crear, eliminar y reparentar/reordenar serán variantes nuevas de
  `history::Command` (`CreateEntity`, `DeleteEntities`,
  `ReparentEntity`/`ReorderEntity`), no un sistema aparte: guardarán
  ids estables (nunca handles) para la entidad, el padre y los
  hijos, más la instantánea de componentes necesaria para recrear.
  Al crear o al deshacer un borrado, el editor spawnea y registra
  la clave estable contra el handle nuevo antes de enlazar padre e
  hijos (resueltos también por clave); al borrar retira el registro.
  El historial lineal garantiza que, al llegar a cada comando, su
  entidad ya está recreada y registrada.
- **Guardas**: dentro de un campo de texto en edición, Ctrl+Z es
  del campo y no toca el historial del editor; a mitad de un
  arrastre del gizmo o navegando con la cámara capturada, el atajo
  no hace nada raro. Tras deshacer/rehacer el Viewport se actualiza
  en el acto (imagen, contorno, gizmo y sombras si gira la luz) con
  el render bajo demanda intacto: en reposo no se repinta nada.

## Regla futura (NO vigente todavía)

Solo se activa al crear `gn-editor`: "ningún literal visible al usuario en
`gn-editor`; todo pasa por `gn-i18n`" (D66). Mientras no exista ese crate, la
regla no se añade a `AGENTS.md`.

## Componente Script (hecho, D108)

- **Múltiple por entidad**: a diferencia de Transform, Malla o Luz, una
  entidad puede llevar varias tarjetas Script apiladas (p. ej.
  `movimiento.lua` + `camara.lua`), también en entidades vacías,
  luces y cámaras; solo las carpetas organizativas quedan fuera.
- **Por tarjeta**: selector de los `.lua` del proyecto, soltar un
  `.lua` del Explorador sobre la tarjeta o sobre la fila de la
  Jerarquía, botón «Crear script» (pide nombre y escribe la plantilla
  en `assets/scripts/`), ↻ para redetectar variables públicas y menú
  ⋮ con duplicar, subir, bajar y eliminar.
- **Variables públicas**: las globales simples (number, boolean,
  string) del nivel superior del script aparecen con su control
  nativo (DragValue, interruptor, TextEdit) y un restablecer al
  valor por defecto; lo editado se guarda por entidad en `.zen`
  (`"vars"`) sin tocar el `.lua`.
- **Historial**: todas las acciones son comandos de la 5g
  (`SetComponents`), así que Ctrl+Z/Ctrl+Y deshacen desde asignar un
  archivo hasta reordenar tarjetas o editar una variable.
- **Ejecución**: solo en Modo Play, con una máquina de Lua aislada
  por tarjeta; al parar (F5, Esc o Stop) se destruyen todas.
