# Hoja de ruta (ROADMAP)

Tablero de trabajo hacia la 1.0. Solo se anota lo **pendiente**: lo completado
vive en `docs/DECISIONES.md` y en el historial de Git, y no se repite aquí.

## Deuda abierta

### Render (`gn-rhi`)

- [ ] Cerrar la caché de sombras (4c.6): liberar los mapas de slots sin uso al
      bajar el número de luces con sombra y medir el coste formal con timestamps
      de GPU (overlay de profiling incluido).
- [ ] Luces puntuales y focales; luz ambiental como componente propio (hoy es
      el parámetro `--ambient`).
- [ ] Pool de descriptores dinámico (hoy 258 sets fijos: 2 frames + 256 materiales).
- [ ] Revisar los SYNC-HAZARD preexistentes de sync validation (transición tras
      `vkCmdBlitImage`/`vkCmdCopyBufferToImage` y barrera del swapchain).
- [ ] Mapeo de tonos si la sobreexposición molesta; el muestreo PCF es la parte
      cara con varias luces (bajar taps o calidad es decisión del usuario).
- [ ] Material como recurso y PBR 4b (pospuestos por decisión del usuario).

### Escena y física (`gn-scene`, `gn-physics`)

- [ ] Interpolar el render entre pasos fijos de física con el alfa del
      acumulador (hoy se dibuja el último paso: judder con frames variables).
- [ ] Prefabs y duplicado de entidades.
- [ ] Componente cámara (usará `World::transform_properties`) y otros tipos de
      luz en el mundo.

### Editor (`gn-editor`)

- [ ] 5i: reordenar y reparentar desde la Jerarquía, como comando del historial.
- [ ] 5j: carpetas visuales sin Transform, solo organizativas.
- [ ] Supr para borrar la selección.
- [ ] Explorador de archivos real, con scroll.
- [ ] Redimensionar el ancho del panel Componentes.
- [ ] Contraste dinámico del contorno de selección (hoy blanco fijo).
- [ ] Gizmo: manijas de plano en Mover, conmutador Global/Local y gizmo de
      intensidad/color de luz.
- [ ] Jerarquía: renombrar, duplicar, multiselección y buscador.
- [ ] Inspector: añadir/quitar componentes; pulir el tecleo intermedio (vacío,
      `-`, `.`, basura, Escape) y el redondeo a 3 decimales al confirmar.
- [ ] Persistir el historial de deshacer al cerrar la sesión (hoy vive solo en
      memoria) y revisar `HISTORY_LIMIT = 100` con borrados de árboles grandes.
- [ ] Validar en ventana real los casos con padre y el desbordamiento del panel
      con la ventana maximizada.

### Scripting (`gn-script`)

- [ ] Recarga en caliente de `.lua` durante el Play.
- [ ] Persistencia del estado de ejecución entre Plays.
- [ ] API más amplia: cámara activa, crear/destruir entidades, clonar/prefab.
- [ ] Depuración: pausa por script y stack trace en la barra de estado.
- [ ] Si un juego real usa cientos de scripts, medir una VM por script frente a
      entornos aislados sobre una sola VM.

### Runtime, exportación y plataformas

- [ ] Empaquetado móvil (Android) y cross-compilación desde Windows.
- [ ] macOS.
- [ ] Verificación en ventana real del runtime exportado (la validación headless
      ya está probada).

### Calidad y deuda técnica

- [ ] CI automático (build + tests).
- [ ] Flake de `hundred_mesh_reloads` en `gn-app` (causa no verificada).
- [ ] `cargo fmt` de `cli.rs`, `capture.rs` y `gn-rhi/src/shadow.rs` en commit aparte.
- [ ] Reducir los ~30 `[Loader Message]` por arranque (solo al archivo de log o
      tras un flag).
- [ ] Micro salto de cámara y ráfaga de frames al despertar de OnDemand: medir y
      decidir.
- [ ] Validación del usuario en ventana real de los pendientes de foco/captura.

### Repositorio

- [ ] Elegir licencia (MIT o Apache-2.0), correo de los commits y comprobar que
      el nombre «Zenith Engine» esté libre antes de publicar el repo.

## Sistema de UI (D127, diseño en `docs/UI_DESIGN.md`)

- [x] **Fase 1: cimientos espaciales.** Componentes `Ui` (presencia
      incidental/diegética + capa) y `Transform2D` (posición, tamaño,
      rotación y plano XY/XZ/ZY), exclusión mutua 2D/3D, `GlobalTransform2D`
      con jerarquía 2D y anclaje diegético, serialización `.zen`, Inspector
      con añadir/quitar y undo/redo, y «Entidad UI» en la Jerarquía.
- [x] **Fase 2: dibujo y eventos.** Propiedades declarativas y callbacks de
      ratón en Lua (`entity.ui`, `entity.transform2d`,
      `on_hover_enter/exit`, `on_pressed`, `on_released`, `on_click`),
      hit-test inverso con capas y orden jerárquico en editor (también con el
      Play en pausa) y runtime, y pase 2D en Vulkan (`ui2d.wgsl`): quads con
      SDF (relleno, borde, esquinas redondeadas), atlas RGBA de glifos e
      imágenes, texto alineado con la fuente del sistema y orden de dibujo
      estricto (D128/D129).
- [x] **Fase 3: herramientas del editor y validación.** Previsualización de la
      UI incidental en el Viewport en modo edición (con marco por defecto y
      marco de selección), gizmo 2D interactivo en pantalla (Mover X/Y/centro,
      Escalar ancho/alto y Rotar con anillo) con un comando de historial por
      arrastre, selección por click 2D respetando capas y jerarquía, y avisos
      de erratas en propiedades/callbacks reservados de UI (D130). El foco de
      teclado fino y la captura avanzada quedan para la Fase 5.
- [x] **Unión UI-Viewport (D131).** Previsualización completa en edición desde
      los scripts, interruptor global «Mostrar UI» y casilla por entidad
      (`Ui.show_in_viewport`), con tests de filtrado y extracción.
- [x] **Transform2D ↔ Lua en vivo (D132).** Globales declarativos
      `position`/`size`/`rotation` aplicados al arrancar el Play y
      sincronizados en `update`; en edición el código actualiza el
      `Transform2D` al guardar/previsualizar y el Inspector/gizmo 2D
      reescriben solo los literales declarados del `.lua`, recargando la
      pestaña limpia sin perder el cursor ni tocar archivos sin
      declaraciones.
- [x] **Fase 4: layout responsivo y foco (D133).** `anchor` (string o
      `{x,y}` normalizado; presets top_left…bottom_right) y `dock`
      (none/top/bottom/left/right/fill) en `Ui`, con `GlobalTransform2D.size`
      resuelto y `set_ui_viewport` en `World`; foco de teclado con
      `tab_stop`/`tab_index`, `entity.ui.focused`, callbacks `on_focus`/
      `on_blur` y activación con Enter/Space → `on_click`; Tab/Shift+Tab
      ciclan los tab_stop visibles/habilitados. Tests en gn-scene, gn-script,
      gn-editor y gn-runtime. El foco fino y la captura avanzada quedan para
      la Fase 5.
- [ ] **Fase 5: diegético y pulido.** Proyección de planos XZ/ZY, anclaje a
      objetos 3D con su orientación, input en espacio mundo, culling, edición
      de UI en el Viewport de GameDitor y pruebas con el runtime exportado.

## Nuevas mejoras y micro-features (hacia la 1.0)

Tablero en blanco. Cada idea entra como una casilla con su verificación prevista:

```text
- [ ] <idea> — verificación: <test puro / ventana real / medida>
```
