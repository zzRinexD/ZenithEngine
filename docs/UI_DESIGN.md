# Sistema de UI (diseño)

Interfaces de usuario de Zenith Engine: espacio 2D, jerarquía y eventos, sin
widgets prefabricados. Este documento es el diseño completo; la Fase 1 (D127)
implementa los cimientos espaciales y el resto está en `docs/ROADMAP.md`.

## Filosofía: sin widgets prefabricados

El motor **no** tiene tipos rígidos `Button`, `Slider`, `Label` o `Panel`. Una
UI se construye como cualquier otra parte de la escena:

- **Entidad única**: todo elemento es una `Entity` del `World`, con sus
  componentes (`Ui`, `Transform2D`, malla, texto, script...). No hay un árbol
  de UI paralelo al árbol de escena.
- **Composición jerárquica**: un botón es una entidad con un rectángulo, un
  texto hijo, un `Transform2D` y un script; un panel es un padre con hijos.
  Agrupar, mover o desactivar un panel mueve o desactiva su descendencia con
  las reglas normales de la jerarquía.
- **Cero widgets del motor**: el motor solo provee el espacio 2D (dónde se
  dibuja cada entidad), las primitivas visuales (rectángulos, texto, imágenes)
  y los eventos de entrada. Qué es un botón, qué hace un hover o cómo se pinta
  un slider lo decide el **script Lua** de la entidad.
- **El editor manda**: GameDitor muestra y edita la misma entidad que corre el
  juego; no hay un formato de UI aparte que exportar.

## UI Incidental vs Diegetic

El componente `Ui` decide cómo se sitúa la interfaz:

| Presencia | Qué es | Plano | Anclaje |
|---|---|---|---|
| `UiPresence::Incidental` (por defecto) | HUD, menús y herramientas de pantalla | Siempre `UiPlane::Xy`: el plano se fija automáticamente | Ninguno: vive en coordenadas de pantalla |
| `UiPresence::Diegetic` | Interfaz dentro del mundo 3D (paneles, carteles, etiquetas sobre objetos) | Libre: `Xy`, `Xz` o `Zy` | Si cuelga de una entidad 3D, hereda su posición mundial como punto de anclaje |

La presencia es una propiedad del componente UI, no un tipo de entidad
distinto: cambiar `presence` cambia el comportamiento de la misma entidad.

## Transform2D

Geometría local de una entidad 2D:

| Campo | Tipo | Por defecto | Regla |
|---|---|---|---|
| `position` | `Vec2` | `(0, 0)` | Posición local en el plano |
| `size` | `Vec2` | `(100, 40)` | Rectángulo del elemento en unidades 2D |
| `rotation` | `f32` | `0` | Grados sobre el eje normal al plano (un solo eje) |
| `plane` | `UiPlane` | `Xy` | `Xy`, `Xz` o `Zy`; con UI incidental se fuerza `Xy` |

Los planos eligen qué dos ejes del mundo forman el plano de dibujo:

- `Xy`: pantalla (X derecha, Y arriba). Es el plano del HUD.
- `Xz`: suelo (X derecha, Z hacia el fondo).
- `Zy`: pared lateral (Z derecha, Y arriba).

La rotación es siempre una sola: el eje que no pertenece al plano es la normal
y no se expone como ángulo separado.

Convenciones espaciales (D127/D128/D130): `position` es la **esquina
superior izquierda** del rectángulo y `size` su tamaño completo; el rect se
dibuja desde ahí hacia la derecha y abajo, y rota alrededor de su **centro**
(`GlobalTransform2D::rect_center`). La UI incidental usa el espacio de
píxeles de la vista del juego con origen en la esquina **superior
izquierda**, X a la derecha e Y hacia abajo (el mismo que entrega el cursor
la ventana). Los planos diegéticos usan la base del plano correspondiente.

## GlobalTransform2D y propagación

`GlobalTransform2D` es el estado derivado que se recalcula en
`World::propagate()` (igual que `GlobalTransform` para el 3D):

```
GlobalTransform2D { position: Vec2, rotation: f32, anchor: Vec3 }
```

Reglas de composición, en orden:

1. **Padre 2D** (el padre tiene `Transform2D`): el hijo hereda
   `position = padre.position + rotar(padre.rotation, local.position)` y
   `rotation = padre.rotation + local.rotation`. El anclaje del padre se
   hereda tal cual.
2. **Padre 3D con hijo diegético** (el hijo tiene `Ui` con presencia
   `Diegetic` y el padre tiene `GlobalTransform`): el hijo conserva su plano,
   su posición y su rotación 2D locales, y usa la **posición mundial** del
   padre como `anchor` (`GlobalTransform2D.anchor`). Así un panel puede
   seguir a un objeto 3D sin convertirse en 3D.
3. **Sin padre, o padre de otra familia con presencia incidental**: no se
   hereda nada; `anchor` queda en cero.

Una entidad UI puede ser hija de una entidad 3D, pero **una entidad no puede
tener a la vez componentes espaciales 2D y 3D** (siguiente sección): la
jerarquía mezcla familias, los componentes de una entidad no.

## Exclusión mutua 2D/3D (D127)

Una entidad pertenece a una sola familia espacial:

- **2D**: `Ui` y/o `Transform2D`.
- **3D**: `Transform`, `Mesh` (renderer/fuente/textura), `Collider`,
  `Physics`, `DirectionalLight` o `Camera`.

`World::insert` (y `insert_transform`) rechazan con
`SceneError::IncompatibleSpatial` cualquier mezcla, y la carga de `.zen`
rechaza el archivo entero si una entidad mezcla familias. El Inspector filtra
el menú `+ Añadir componente` para que la mezcla ni siquiera se pueda pedir.
Regla de oro: si una entidad deja de ser 2D (se le quita `Ui` y
`Transform2D`), puede recibir 3D; mientras conserve cualquiera de los dos,
no.

## Capas y orden de dibujo

`Ui.layer` es un `u32` con mínimo 1 (1 = base; mayor = más encima). Es el orden
**macro** entre entidades 2D:

1. Primero manda `layer` (mayor se dibuja después, encima).
2. **Desempate por orden jerárquico**: con la misma capa, se dibuja en el
   orden de aparición de la jerarquía (recorrido en profundidad desde las
   raíces, padres antes que hijos y hermanos en su orden real). La misma lista
   ordenada gobierna el dibujo y el input.

Esto permite que un HUD (capa alta) tape a un panel del mundo, y que dentro de
una capa los hijos de un panel se pinten sobre él sin capas manuales.

## Tubería inversa de input

El input recorre la UI **al revés** que el dibujo:

1. Se construye la lista de entidades 2D ordenada para dibujar
   (`layer` ascendente, jerarquía en profundidad).
2. El puntero se prueba contra esa lista de atrás hacia delante: primero la
   entidad dibujada encima del todo, luego la anterior.
3. La primera entidad cuyo rectángulo transformado contiene el puntero recibe
   el evento; si lo consume, el evento no sigue bajando. Si no lo consume,
   sigue la siguiente.
4. Los eventos de teclado van a la entidad con foco (la última que lo tomó);
   perder el foco o cambiar de escena lo libera.

El hit-test usa `size` y `GlobalTransform2D` (posición y rotación), no la
geometría de la malla. `gn_scene::hit_test_ui` decide el ganador (capa y orden)
y `gn_scene::UiInputState` mantiene el hover y la pulsación entre frames,
emitiendo `HoverEnter`, `HoverExit`, `Pressed`, `Released` y `Click`. En el
editor y en el runtime ya se reparten a los scripts; el dibujo 2D aún no
existe.

## Propiedades y eventos declarativos en Lua

La API de UI sigue el estilo de `entity.*`: se leen y escriben propiedades de
la entidad, y el script define callbacks con nombre fijo.

Propiedades previstas (lectura/escritura):

| Propiedad | Tipo |
|---|---|
| `entity.ui.presence` | `"incidental"` / `"diegetic"` |
| `entity.ui.layer` | número entero >= 1 |
| `entity.ui.visible` | booleano |
| `entity.transform2d.position` | `{ x, y }` |
| `entity.transform2d.size` | `{ x, y }` |
| `entity.transform2d.rotation` | grados |
| `entity.transform2d.plane` | `"xy"` / `"xz"` / `"zy"` (solo diegética) |

Eventos previstos (se llaman solo si el script los define):

```lua
function on_ui_pointer_enter(event) end
function on_ui_pointer_exit(event) end
function on_ui_pointer_down(event) end
function on_ui_pointer_up(event) end
function on_ui_click(event) end
```

`event` lleva posición local, botón y modificadores. Un botón se escribe en
Lua, no en el motor:

```lua
function on_ui_click(event)
    if event.button == "left" then
        audio.play("assets/sfx/click.ogg")
    end
end
```

## Integración con isolation(0..4) y reach(0..2)

La UI no abre un canal de comunicación nuevo: los eventos del motor llegan al
script dueño de la entidad (como `on_collision`), y cualquier comunicación
entre scripts usa el modelo ya existente (D121/D122):

- `isolation(0..4)` gobierna la **entrada**: qué puede otro script leer,
  invocar, escribir o mensajear de este.
- `reach(0..2)` gobierna la **salida**: a qué scripts puede llamar el que
  envía.
- Los eventos de UI de una entidad se entregan a sus propios scripts, sin
  pasar por isolation (es el anfitrión quien llama).
- Si un script quiere avisar a otro de un click (`boton:send("click", 1)`),
  se aplican isolation y reach como con cualquier mensaje.
- Un script no puede manipular la UI de otra entidad si su reach/isolation no
  se lo permiten (`get_script` con el proxy de siempre).

El entorno de eventos es el mismo enjaulado de D108: sin `io`/`os`/`debug` y
con tope de instrucciones.

## Datos y formato `.zen`

La serialización es aditiva y compatible con escenas anteriores (los campos
nuevos son opcionales):

```json
{
  "id": 3,
  "name": "Panel",
  "ui": { "presence": "diegetic", "layer": 2 },
  "transform2d": {
    "position": [10.0, 20.0],
    "size": [100.0, 40.0],
    "rotation": 0.0,
    "plane": "xz"
  }
}
```

Una entidad con `ui`/`transform2d` no escribe `Transform` 3D al cargar (aunque
el formato guarde los campos `translation`/`rotation`/`scale` por
compatibilidad). Una entidad sin esos campos carga exactamente como antes.

## Previsualización y visibilidad en el editor (D131)

En modo edición el Viewport dibuja las UI incidentales con el mismo pase 2D y
las mismas propiedades que en Play: evalúa el nivel superior de cada script
adjunto (con caché por fecha del archivo) y lee `background_color`,
`border_color`, `border_width`, `corner_radius`, `texture`, `tint_color`,
`text`, `text_key`, `font_size`, `color`, `alignment`, `visible` y `layer`.
Las entidades sin script, o sin relleno/textura/texto, se dibujan como marco
(gris; azul si están seleccionadas) para seguir siendo visibles y agarrables
con el gizmo 2D.

Dos filtros, independientes del Play:

- **«Mostrar UI»** (menú de ajustes del Viewport, activo por defecto): apaga
  toda la previsualización y los gizmos 2D de edición.
- **`Ui.show_in_viewport`** (casilla del Inspector, activa por defecto): apaga
  solo esa entidad en edición y su selección 2D por click; seleccionada desde
  la Jerarquía conserva su gizmo.

Ninguno de los dos altera la escena guardada ni lo que se ejecuta con F5 o en
`gn-runtime`.

## Sincronización bidireccional Transform2D ↔ Lua (D132)

Las entidades UI pueden declarar su transform espacial en el nivel superior del
script, junto a las propiedades visuales:

```lua
position = { 150, 90 }       -- también { x = 150, y = 90 }
size = { 300, 80 }           -- { w, h }, { width, height } o posicional
rotation = 30                -- grados
```

- **Opcionales**: si un global no existe, el `Transform2D` conserva ese campo
  tal cual; no se inyectan valores por defecto. Solo se aceptan números
  finitos.
- **Play / runtime**: al arrancar se aplican las declaraciones; después, en
  cada llamada (`update`, `fixed_update`, eventos), si el script cambia
  `position`/`size`/`rotation` en el ámbito global, se mezcla solo lo cambiado
  sobre el `Transform2D` actual y se emite `HostCommand::SetTransform2D` en el
  mismo frame. El plano se conserva y `world.propagate()` actualiza
  `GlobalTransform2D`, el dibujo y el hit-test.
- **Edición, código → `Transform2D`**: guardar el `.lua` (Ctrl+S), pulsar ↻ en
  la tarjeta Script o previsualizar la UI reevalúa el nivel superior y aplica
  `position`/`size`/`rotation` al `Transform2D` de las entidades UI que usan
  ese archivo. Durante un arrastre del gizmo 2D manda el mundo para no
  revertir el gesto.
- **Edición, `Transform2D` → código**: editar `Transform2D` en el Inspector o
  soltar un arrastre del gizmo 2D reescribe **solo** los literales numéricos
  ya declarados de `position`/`size`/`rotation` en asignaciones de nivel
  superior. El reescritor (`lua_transform`) ignora comentarios, cadenas,
  tablas anidadas, funciones, bloques y declaraciones `local`; no toca
  expresiones no literales y no inyecta líneas si el global no estaba
  declarado. Si no hay cambios reales, el archivo no se escribe.
- **Pestaña abierta**: si el `.lua` reescrito está abierto y limpio, el texto se
  recarga sin marcarlo sucio y el cursor se mapea por las ediciones para
  conservar su línea/columna (`TextEditState` de egui); si el archivo no
  declara transform, ni el archivo ni la pestaña se tocan.

Límite conocido: el literal reescrito se formatea con 3 decimales y un script
compartido por varias entidades UI aplica sus declaraciones a todas ellas.

## UI diegética en 3D (D134)

Las entidades con `Ui.presence == Diegetic` se dibujan dentro del espacio
3D del mundo con el mismo shader SDF (`background_color`, `border_color`,
`border_width`, `corner_radius`, atlas de texto/texturas), pero en un
pipeline propio (`ui3d.wgsl`) con test de profundidad activo: los muros y
objetos 3D ocluyen los carteles detrás de ellos, y la UI Incidental de
pantalla nunca se ve afectada.

Convención de conversión rectángulo 2D → vértice 3D (`Ui3dVertex::from_rect`):

- Se usan exactamente los mismos ejes que `UiPlane::axes()`: `Xy` →
  `A + (u, v, 0)`, `Xz` → `A + (u, 0, v)`, `Zy` → `A + (0, v, u)`,
  donde `A` es el ancla 3D (posición mundial del padre si existe).
- `position` (esquina superior izquierda) se proyecta al espacio del
  plano; `local` es el centro relativo a la esquina rotado por
  `-rotation` (misma convención que `UiHitRect::contains`), y
  `half_size = size / 2`.

## Fases

1. **Fase 1 (D127, hecha): cimientos espaciales.** Componentes `Ui` y
   `Transform2D`, exclusión 2D/3D, `GlobalTransform2D` con jerarquía 2D y
   anclaje diegético, serialización `.zen`, Inspector con añadir/quitar y
   undo/redo, y «Entidad UI» en la Jerarquía.
2. **Fase 2 (hecha): dibujo y eventos.** Propiedades declarativas y eventos
   de ratón en Lua, hit-test inverso con capas y jerarquía, reparto en editor
   (también en pausa) y runtime, y pase 2D en Vulkan: quads con SDF
   (relleno, borde y esquinas redondeadas), atlas RGBA compartido de glifos e
   imágenes, texto con alineación y fuente del sistema, y orden de dibujo por
   capa + jerarquía. El Viewport del editor y el runtime usan el mismo
   camino (`gn-rhi`).
3. **Fase 3 (hecha): herramientas del editor y validación.** Previsualización
   en el Viewport en edición, gizmo 2D interactivo (mover, escalar, rotar) con
   undo por arrastre, selección por click 2D con la tubería inversa y avisos de
   erratas en nombres reservados de UI. El foco de teclado fino y la captura
   avanzada quedan para la Fase 5.
4. **Fase 4: API Lua, layout responsivo y foco (D133).** `anchor` (string o
   `{x,y}` normalizado; presets top_left…bottom_right) y `dock`
   (none/top/bottom/left/right/fill) en `Ui`, con `GlobalTransform2D.size`
   resuelto y `World::set_ui_viewport`; foco de teclado con `tab_stop`/
   `tab_index`, `entity.ui.focused`, callbacks `on_focus`/`on_blur` y
   activación con Enter/Space → `on_click`; Tab/Shift+Tab ciclan los tab_stop
   visibles/habilitados.
5. **Fase 5: diegético y pulido.** Proyección de planos XZ/ZY, anclaje a
   objetos 3D con su orientación, input en espacio mundo, culling, editor de UI
   en GameDitor (mover/redimensionar en el Viewport) y pruebas de integración
   con el runtime exportado.
