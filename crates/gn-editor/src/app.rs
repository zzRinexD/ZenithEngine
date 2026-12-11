//! Aplicación del editor sobre eframe/egui (D80).
//!
//! La conversación con la ventana vive solo aquí: la lógica (escena,
//! jerarquía, navegación) está en módulos puros y el renderer Vulkan no
//! depende de la ventana porque dibuja offscreen y devuelve píxeles.
//! Repintado bajo demanda: el viewport solo se re-renderiza cuando la
//! cámara se mueve, cambia el tamaño del panel o es el primer frame;
//! mientras dura la navegación con el botón derecho se pide repintado
//! continuo (equivalente editor a `HeldAction::CameraNav`, D67).

use std::sync::Arc;

use eframe::egui;
use gn_core::store::{Handle, MaterialTag, MeshTag};
use gn_i18n::{I18n, TextKey};
use gn_log::{debug, error, info};
use gn_platform::KeyEvent;
use gn_rhi::{Context, DrawItem, PickItem, Renderer, plane_mesh};
use gn_scene::World;
use winit::keyboard::KeyCode;

use crate::{
    hierarchy,
    nav::ViewportNav,
    scene,
    selection::{Selection, click_pixel, entity_at_color, pick_items},
};

/// Argumentos de línea de comandos ya sin el nombre del programa.
pub fn parse_exit_after_frames(args: &[String]) -> Result<Option<u64>, String> {
    let mut exit_after_frames = None;
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if arg == "--exit-after-frames" {
            let value = args
                .get(index + 1)
                .ok_or_else(|| "--exit-after-frames necesita un valor (frames >= 1)".to_string())?;
            let frames: u64 = value.parse().map_err(|_| {
                format!("--exit-after-frames debe ser un entero >= 1 (recibido {value})")
            })?;
            if frames == 0 {
                return Err("--exit-after-frames debe ser un entero >= 1 (recibido 0)".to_string());
            }
            exit_after_frames = Some(frames);
            index += 2;
        } else {
            return Err(format!(
                "argumento no reconocido: {arg} (uso: gn-editor [--exit-after-frames N])"
            ));
        }
    }
    Ok(exit_after_frames)
}

/// Traduce una tecla de egui (física si está disponible) a `KeyCode` de
/// winit, solo para las teclas de movimiento de `MOVEMENT_KEYS` (D57/D73).
/// El resto devuelve `None`: la navegación es la única entrada de teclado
/// del viewport en esta etapa.
fn winit_code(key: egui::Key) -> Option<KeyCode> {
    use KeyCode as W;
    Some(match key {
        egui::Key::A => W::KeyA,
        egui::Key::S => W::KeyS,
        egui::Key::D => W::KeyD,
        egui::Key::W => W::KeyW,
        egui::Key::E => W::KeyE,
        egui::Key::Q => W::KeyQ,
        egui::Key::C => W::KeyC,
        egui::Key::Space => W::Space,
        egui::Key::ShiftLeft => W::ShiftLeft,
        egui::Key::ControlLeft => W::ControlLeft,
        _ => return None,
    })
}

/// ¿Hay que recrear la textura del viewport en vez de actualizarla con
/// `TextureHandle::set`? Sí cuando el tamaño cambia (D81).
fn texture_recreate_needed(current: (u32, u32), new: (u32, u32)) -> bool {
    current != new
}

/// Delta de ratón para la cámara: el movimiento relativo (`MouseMoved`)
/// manda cuando el cursor está capturado por grab (ahí la posición no se
/// mueve); si no hay eventos relativos, se usa el delta del puntero.
fn choose_delta(mouse_moved: (f32, f32), pointer_delta: (f32, f32)) -> (f32, f32) {
    if mouse_moved != (0.0, 0.0) {
        mouse_moved
    } else {
        pointer_delta
    }
}

pub struct EditorApp {
    i18n: I18n,
    // Orden de declaración = orden de destrucción: el renderer (con el
    // allocator GPU) cae antes que el contexto, como en `gn-app`.
    renderer: Option<Renderer>,
    /// Solo mantiene vivo el dispositivo Vulkan hasta soltar el renderer.
    #[allow(dead_code)]
    context: Option<Arc<Context>>,
    world: World,
    camera: gn_core::Camera,
    nav: ViewportNav,
    draw_items: Vec<DrawItem>,
    viewport_texture: Option<egui::TextureHandle>,
    /// Tamaño de la textura de egui actual (D81: `set` solo si no cambia).
    texture_size: (u32, u32),
    /// Último `CursorGrab` enviado a la ventana (D81).
    cursor_grabbed: bool,
    /// Selección por click en el Viewport (etapa 2, D84). La Jerarquía
    /// sigue de solo lectura hasta la pasada de interfaz.
    selection: Selection,
    /// Posición de la última pulsación izquierda (para distinguir click de
    /// arrastre): sin desplazamiento al soltar = selección.
    click_press: Option<egui::Pos2>,
    /// Ítems de picking cacheados (D87): la escena no cambia en la etapa 2;
    /// la etapa 3 lo invalidará al editar transformaciones.
    pick_items_cache: Option<Vec<PickItem>>,
    viewport_size: (u32, u32),
    viewport_dirty: bool,
    viewport_renders: u64,
    frames: u64,
    exit_after_frames: Option<u64>,
}

impl EditorApp {
    fn new(i18n: I18n, exit_after_frames: Option<u64>) -> Result<Self, gn_rhi::RhiError> {
        let context = Arc::new(Context::new_headless()?);
        let mut renderer = Renderer::new_headless(context.clone(), 64, 64, false, false, false)?;
        // D81: sin sombras en el editor por ahora. El pase de 4096² + PCF de
        // 32 taps en cada frame del viewport (más el readback síncrono) era
        // inusable en ventana real (lag); la caché de sombras es 4c.6. La
        // luz Lambert se mantiene; volverán cuando exista caché.
        renderer.set_shadows_enabled(false);

        let Some((vertices, indices)) = plane_mesh(10.0, 10.0, 1.0, 1.0) else {
            return Err(gn_rhi::RhiError::MissingRequirement(
                "plane_mesh: tamaño o teselado inválidos para el plano de la demo".into(),
            ));
        };
        let positions: Vec<[f32; 3]> = vertices.iter().map(|vertex| vertex.position).collect();
        let normals: Vec<[f32; 3]> = vertices.iter().map(|vertex| vertex.normal).collect();
        let uvs: Vec<[f32; 2]> = vertices.iter().map(|vertex| vertex.uv).collect();
        let indices: Vec<u32> = indices.into_iter().map(u32::from).collect();
        let plane = renderer.upload_mesh(&positions, &normals, &uvs, &indices)?;
        let cube_mesh: Handle<MeshTag> = renderer.cube_mesh();
        let material: Handle<MaterialTag> = renderer.default_material();

        let (world, _demo) = scene::build_demo_scene(i18n, plane, cube_mesh, material);
        let draw_items = world
            .instances()
            .into_iter()
            .map(|(model, mesh, material)| DrawItem {
                mesh,
                material,
                model,
            })
            .collect();

        Ok(Self {
            i18n,
            renderer: Some(renderer),
            context: Some(context),
            world,
            camera: scene::demo_camera(),
            nav: ViewportNav::new(),
            draw_items,
            viewport_texture: None,
            texture_size: (0, 0),
            cursor_grabbed: false,
            selection: Selection::new(),
            click_press: None,
            pick_items_cache: None,
            viewport_size: (0, 0),
            viewport_dirty: true,
            viewport_renders: 0,
            frames: 0,
            exit_after_frames,
        })
    }

    /// Ítems de picking cacheados (D87): se construyen una vez y se
    /// reutilizan en cada click y en cada composición del contorno.
    fn pick_items_cached<'a>(
        world: &World,
        cache: &'a mut Option<Vec<PickItem>>,
    ) -> &'a [PickItem] {
        if cache.is_none() {
            *cache = Some(pick_items(world));
        }
        cache.as_deref().unwrap_or(&[])
    }

    /// Resuelve un click en el Viewport con el pass de picking (D84) y
    /// actualiza la selección. Click en el fondo deselecciona.
    fn pick_at(&mut self, ctx: &egui::Context, rect: egui::Rect, pos: egui::Pos2) {
        let (width, height) = self.viewport_size;
        if width == 0 || height == 0 {
            return;
        }
        let Some((px, py)) = click_pixel(
            (rect.min.x, rect.min.y),
            (rect.width(), rect.height()),
            ctx.pixels_per_point(),
            (pos.x, pos.y),
            (width, height),
        ) else {
            return;
        };
        let items: &[PickItem] = Self::pick_items_cached(&self.world, &mut self.pick_items_cache);
        if items.is_empty() {
            self.selection.select(None);
            self.viewport_dirty = true;
            return;
        }
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };
        match renderer.render_picking(width, height, &self.camera, items) {
            Ok(image) => {
                let index = ((py * image.width + px) * 4) as usize;
                let rgb = [
                    image.rgba[index],
                    image.rgba[index + 1],
                    image.rgba[index + 2],
                ];
                let entity = entity_at_color(rgb, &self.world.entities());
                self.selection.select(entity);
                // D86: la selección (y su contorno) debe verse en el acto:
                // se repinta el viewport en este mismo frame y vuelve a
                // reposar.
                self.viewport_dirty = true;
                match entity {
                    Some(entity) => {
                        info!(
                            "selección: {} en ({}, {})",
                            self.world.name_of(entity).unwrap_or_default(),
                            px,
                            py
                        );
                    }
                    None => info!("selección: ninguna en ({}, {})", px, py),
                }
            }
            Err(err) => {
                error!("viewport: el picking falló: {err}");
            }
        }
    }

    /// Re-renderiza el viewport a píxeles y actualiza la textura de egui.
    /// Sin cambios no se llama: el editor no repinta una imagen quieta.
    fn render_viewport(&mut self, ctx: &egui::Context, width: u32, height: u32) {
        let items: &[PickItem] = Self::pick_items_cached(&self.world, &mut self.pick_items_cache);
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };
        if let Some(light) = self.world.directional_light() {
            renderer.set_light(light.direction, light.color, light.intensity, 0.15, true);
        }
        // D87: el contorno se compone en GPU dentro del render (escena +
        // picking + composición); sin selección recogible es el render
        // offscreen de siempre.
        let outline = crate::outline::outline_spec(&self.world, self.selection, items);
        match renderer.render_offscreen_with_outline(
            width,
            height,
            &self.camera,
            &self.draw_items,
            outline,
        ) {
            Ok(image) => {
                let color = egui::ColorImage::from_rgba_unmultiplied(
                    [width as usize, height as usize],
                    &image.rgba,
                );
                if texture_recreate_needed(self.texture_size, (width, height)) {
                    self.viewport_texture =
                        Some(ctx.load_texture("viewport", color, egui::TextureOptions::LINEAR));
                    self.texture_size = (width, height);
                    debug!("viewport: textura recreada {}x{}", width, height);
                } else if let Some(texture) = &mut self.viewport_texture {
                    texture.set(color, egui::TextureOptions::LINEAR);
                }
                self.viewport_size = (width, height);
                self.viewport_dirty = false;
                self.viewport_renders += 1;
                debug!(
                    "viewport: render {} {}x{}",
                    self.viewport_renders, width, height
                );
            }
            Err(err) => {
                error!("viewport: no se pudo renderizar la escena: {err}");
            }
        }
    }
}

impl eframe::App for EditorApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.frames += 1;
        let ctx = ui.ctx().clone();
        if self.selection.validate(&self.world) {
            debug!("selección: limpiada (entidad ya no existe)");
        }
        let rows = hierarchy::rows(&self.world);

        egui::Panel::left("jerarquia")
            .resizable(true)
            .default_size(220.0)
            .show(ui, |ui| {
                ui.heading(self.i18n.t(TextKey::Hierarchy));
                ui.separator();
                for row in &rows {
                    ui.label(format!("{}{}", "  ".repeat(row.depth), row.label));
                }
            });

        egui::Panel::right("componentes")
            .resizable(true)
            .default_size(260.0)
            .show(ui, |ui| {
                ui.heading(self.i18n.t(TextKey::Components));
                ui.separator();
                // Etapa 2: solo se muestra el nombre; editarlo llega en la 3.
                match self.selection.selected() {
                    Some(entity) => {
                        ui.label(self.world.name_of(entity).unwrap_or_default());
                    }
                    None => {
                        ui.label(self.i18n.t(TextKey::NoSelection));
                    }
                }
            });

        egui::Panel::bottom("explorador")
            .resizable(true)
            .default_size(140.0)
            .show(ui, |ui| {
                ui.heading(self.i18n.t(TextKey::Explorer));
                ui.separator();
                ui.add_space(4.0);
                // Marcador de la etapa 1: el Explorador se llena después.
                ui.label(self.i18n.t(TextKey::ExplorerPlaceholder));
                // Margen inferior: sin esto el texto quedaba pegado al
                // borde inferior de la ventana (D86).
                ui.add_space(12.0);
            });

        egui::CentralPanel::default().show(ui, |ui| {
            ui.heading(self.i18n.t(TextKey::Viewport));
            let rect = ui.available_rect_before_wrap();

            let (keys, right_down, delta, pointer_pos, primary_pressed, primary_released, dt) = ctx
                .input(|input| {
                    let mut keys = Vec::new();
                    let mut mouse_moved = (0.0f32, 0.0f32);
                    for event in &input.events {
                        match event {
                            egui::Event::Key {
                                key,
                                physical_key,
                                pressed,
                                repeat,
                                ..
                            } => {
                                let key = physical_key.unwrap_or(*key);
                                if let Some(code) = winit_code(key) {
                                    keys.push(KeyEvent {
                                        code,
                                        pressed: *pressed,
                                        repeat: *repeat,
                                        synthetic: false,
                                    });
                                }
                            }
                            egui::Event::MouseMoved(delta) => {
                                mouse_moved.0 += delta.x;
                                mouse_moved.1 += delta.y;
                            }
                            _ => {}
                        }
                    }
                    let pointer_delta = input.pointer.delta();
                    let delta = choose_delta(mouse_moved, (pointer_delta.x, pointer_delta.y));
                    (
                        keys,
                        input.pointer.secondary_down(),
                        delta,
                        input.pointer.latest_pos(),
                        input.pointer.button_pressed(egui::PointerButton::Primary),
                        input.pointer.button_released(egui::PointerButton::Primary),
                        input.predicted_dt,
                    )
                });
            let pointer_over_viewport = pointer_pos.is_some_and(|pos| rect.contains(pos));
            let changed = self.nav.apply(
                &mut self.camera,
                &crate::nav::NavEvent {
                    keys,
                    right_down,
                    pointer_over_viewport,
                    pointer_delta: delta,
                },
                dt,
            );
            if changed {
                self.viewport_dirty = true;
            }
            if self.nav.is_captured() {
                // Acción sostenida: mientras se navega se repinta cada frame.
                ctx.request_repaint();
            }
            // D81: capturar el cursor del sistema mientras dura la
            // navegación (Locked, como `gn-app`); soltar al terminar. Sin
            // esto el ratón salía del panel y el giro moría en los bordes.
            let want_grab = self.nav.is_captured();
            if want_grab != self.cursor_grabbed {
                self.cursor_grabbed = want_grab;
                ctx.send_viewport_cmd(egui::ViewportCommand::CursorGrab(if want_grab {
                    egui::CursorGrab::Locked
                } else {
                    egui::CursorGrab::None
                }));
                // D83: ocultar el cursor mientras dura la captura, como en
                // `gn-app` (`set_cursor_visible(false)` tras el grab). El
                // grab por sí solo lo deja visible en el centro en Windows
                // y se percibe como «no capturado».
                ctx.send_viewport_cmd(egui::ViewportCommand::CursorVisible(!want_grab));
                info!(
                    "viewport: cursor {} (grab del sistema)",
                    if want_grab { "capturado" } else { "liberado" }
                );
            }

            // Etapa 2 (D84): click izquierdo sin arrastrar sobre el
            // Viewport = seleccionar lo que hay bajo el cursor (o nada si
            // es el fondo). El arrastre queda libre para futuras
            // herramientas; el botón derecho sigue siendo solo cámara.
            let click_pos = if primary_pressed {
                self.click_press = pointer_pos;
                None
            } else if primary_released {
                let start = self.click_press.take();
                match (start, pointer_pos) {
                    (Some(a), Some(b))
                        if rect.contains(a) && rect.contains(b) && a.distance(b) <= 6.0 =>
                    {
                        Some(b)
                    }
                    _ => None,
                }
            } else {
                None
            };
            if let Some(pos) = click_pos {
                self.pick_at(&ctx, rect, pos);
            }

            let pixels_per_point = ctx.pixels_per_point();
            let width = ((rect.width() * pixels_per_point) as u32).clamp(1, 4096);
            let height = ((rect.height() * pixels_per_point) as u32).clamp(1, 4096);
            if (width, height) != self.viewport_size {
                self.viewport_dirty = true;
            }
            if self.viewport_dirty {
                self.render_viewport(&ctx, width, height);
            }
            if let Some(texture) = &self.viewport_texture {
                let uv = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::Pos2::new(1.0, 1.0));
                ui.painter()
                    .image(texture.id(), rect, uv, egui::Color32::WHITE);
            }
        });

        if self
            .exit_after_frames
            .is_some_and(|limit| self.frames >= limit)
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if self.exit_after_frames.is_some() {
            // Modo humo (--exit-after-frames): sin eventos el bucle en
            // reposo no llamaría a `ui` lo suficiente para llegar al límite.
            ctx.request_repaint();
        }
    }
}

/// Arranca la ventana del editor. El título y los paneles salen de
/// `gn-i18n`; el backend gráfico de la UI es wgpu/Vulkan (D80).
pub fn run(exit_after_frames: Option<u64>) -> Result<(), eframe::Error> {
    let i18n = I18n::spanish();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 720.0])
            .with_title(i18n.t(TextKey::AppTitle)),
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    eframe::run_native(
        i18n.t(TextKey::AppTitle),
        options,
        Box::new(move |_cc| match EditorApp::new(i18n, exit_after_frames) {
            Ok(app) => Ok(Box::new(app)),
            Err(err) => Err(Box::new(err)),
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_exit_after_frames_cases() {
        assert_eq!(parse_exit_after_frames(&[]), Ok(None));
        assert_eq!(
            parse_exit_after_frames(&["--exit-after-frames".into(), "5".into()]),
            Ok(Some(5))
        );
        assert!(
            parse_exit_after_frames(&["--exit-after-frames".into()])
                .err()
                .is_some_and(|err| err.contains("necesita un valor"))
        );
        assert!(
            parse_exit_after_frames(&["--exit-after-frames".into(), "0".into()])
                .err()
                .is_some_and(|err| err.contains(">= 1"))
        );
        assert!(
            parse_exit_after_frames(&["--exit-after-frames".into(), "abc".into()])
                .err()
                .is_some_and(|err| err.contains("entero"))
        );
        assert!(
            parse_exit_after_frames(&["--nope".into()])
                .err()
                .is_some_and(|err| err.contains("no reconocido"))
        );
    }

    #[test]
    fn winit_code_covers_movement_keys() {
        use egui::Key as E;
        let cases = [
            (E::W, KeyCode::KeyW),
            (E::A, KeyCode::KeyA),
            (E::S, KeyCode::KeyS),
            (E::D, KeyCode::KeyD),
            (E::Space, KeyCode::Space),
            (E::E, KeyCode::KeyE),
            (E::ControlLeft, KeyCode::ControlLeft),
            (E::C, KeyCode::KeyC),
            (E::Q, KeyCode::KeyQ),
            (E::ShiftLeft, KeyCode::ShiftLeft),
        ];
        for (egui_key, expected) in cases {
            assert_eq!(winit_code(egui_key), Some(expected), "{egui_key:?}");
            assert!(
                gn_platform::MOVEMENT_KEYS.contains(&expected),
                "{expected:?} debe estar en MOVEMENT_KEYS"
            );
        }
        assert_eq!(winit_code(E::F1), None);
        assert_eq!(winit_code(E::ShiftRight), None);
    }

    #[test]
    fn texture_recreate_only_on_size_change() {
        assert!(texture_recreate_needed((0, 0), (980, 673)));
        assert!(texture_recreate_needed((980, 673), (980, 780)));
        assert!(texture_recreate_needed((980, 780), (800, 780)));
        assert!(!texture_recreate_needed((980, 780), (980, 780)));
    }

    #[test]
    fn choose_delta_prefers_relative_motion() {
        assert_eq!(choose_delta((3.0, -2.0), (9.0, 9.0)), (3.0, -2.0));
        assert_eq!(choose_delta((0.0, 0.0), (9.0, 9.0)), (9.0, 9.0));
        assert_eq!(choose_delta((0.0, 0.0), (0.0, 0.0)), (0.0, 0.0));
    }

    /// La escena demo dibuja algo en el centro y el fondo en la esquina,
    /// sin ventana: el mismo camino offscreen que usa el Viewport.
    #[test]
    fn demo_scene_renders_offscreen() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let renderer = app.renderer.as_mut().expect("renderer creado");
        if let Some(light) = app.world.directional_light() {
            renderer.set_light(light.direction, light.color, light.intensity, 0.15, true);
        }
        let image = renderer
            .render_offscreen(64, 64, &app.camera, &app.draw_items)
            .expect("render offscreen de la escena demo");
        let pixel = |x: u32, y: u32| {
            let index = ((y * image.width + x) * 4) as usize;
            [
                image.rgba[index],
                image.rgba[index + 1],
                image.rgba[index + 2],
            ]
        };
        let corner = pixel(2, 2);
        let center = pixel(32, 32);
        assert_ne!(center, corner, "el centro debe diferir del fondo");
        gn_log::assert_clean("test demo_scene_renders_offscreen");
    }

    /// D85: con el cubo seleccionado, la composición pinta el anillo blanco
    /// alrededor de su silueta y no toca ningún otro píxel.
    #[test]
    fn selection_outline_paints_white_ring_around_cube() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let cube = app
            .world
            .entities()
            .into_iter()
            .find(|entity| app.world.name_of(*entity).as_deref() == Some("Cubo"))
            .expect("la escena demo tiene un Cubo");
        app.selection.select(Some(cube));

        let renderer = app.renderer.as_mut().expect("renderer creado");
        if let Some(light) = app.world.directional_light() {
            renderer.set_light(light.direction, light.color, light.intensity, 0.15, true);
        }
        let plain = renderer
            .render_offscreen(320, 240, &app.camera, &app.draw_items)
            .expect("render offscreen de la escena demo");
        let before = plain.rgba.clone();
        let items = crate::selection::pick_items(&app.world);
        let spec = crate::outline::outline_spec(&app.world, app.selection, &items)
            .expect("hay contorno para el cubo");
        let image = renderer
            .render_offscreen_with_outline(320, 240, &app.camera, &app.draw_items, Some(spec))
            .expect("render con contorno");

        // Todo píxel del anillo es blanco puro; el resto solo puede diferir
        // en ±1 por el muestreo sRGB del pass de composición (D87).
        let mut changed = 0usize;
        for (before_pixel, after_pixel) in before.chunks(4).zip(image.rgba.chunks(4)) {
            if before_pixel != after_pixel {
                changed += 1;
                if after_pixel != crate::outline::OUTLINE_RGBA {
                    let diff = before_pixel
                        .iter()
                        .zip(after_pixel.iter())
                        .map(|(a, b)| a.abs_diff(*b))
                        .max()
                        .unwrap_or(0);
                    assert!(
                        diff <= 1,
                        "píxel no contorno difiere en {diff} (antes {before_pixel:?}, después {after_pixel:?})"
                    );
                }
            }
        }
        assert!(
            changed > 0,
            "el contorno debe pintar el anillo de la silueta"
        );
        gn_log::assert_clean("test selection_outline_paints_white_ring_around_cube");
    }

    /// D86: el picking devuelve cada entidad por su color — el cubo en el
    /// centro, el plano en su zona, la luz nunca (sin malla) y el cielo,
    /// ninguna.
    #[test]
    fn picking_resolves_cube_plane_and_empty() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let find_by_name = |app: &EditorApp, name: &str| {
            app.world
                .entities()
                .into_iter()
                .find(|entity| app.world.name_of(*entity).as_deref() == Some(name))
                .unwrap_or_else(|| panic!("la escena demo tiene {name}"))
        };
        let cube = find_by_name(&app, "Cubo");
        let plane = find_by_name(&app, "Plano");
        let light = find_by_name(&app, "Luz direccional");

        let items = crate::selection::pick_items(&app.world);
        let renderer = app.renderer.as_mut().expect("renderer creado");
        let mask = renderer
            .render_picking(320, 240, &app.camera, &items)
            .expect("render de picking de la escena demo");
        let entities = app.world.entities();
        let rgb_at = |x: u32, y: u32| {
            let index = ((y * mask.width + x) * 4) as usize;
            [mask.rgba[index], mask.rgba[index + 1], mask.rgba[index + 2]]
        };

        // Centro del encuadre demo: el cubo.
        assert_eq!(
            entity_at_color(rgb_at(160, 106), &entities),
            Some(cube),
            "el píxel central debe ser el cubo"
        );

        // Algún píxel del color del plano decodifica al plano, y el color
        // asignado a la luz no aparece en ninguna parte (no tiene malla).
        let plane_color =
            crate::selection::pick_color_for(&app.world, plane).expect("color del plano");
        let light_color =
            crate::selection::pick_color_for(&app.world, light).expect("color de la luz");
        let mut found_plane = false;
        for y in 0..mask.height {
            for x in 0..mask.width {
                let rgb = rgb_at(x, y);
                assert_ne!(rgb, light_color, "la luz no debe recogerse nunca");
                if rgb == plane_color {
                    found_plane = true;
                }
            }
        }
        assert!(found_plane, "el plano debe aparecer en la máscara");
        assert_eq!(entity_at_color(plane_color, &entities), Some(plane));

        // Cielo: ninguna entidad.
        assert_eq!(entity_at_color(rgb_at(2, 2), &entities), None);
        gn_log::assert_clean("test picking_resolves_cube_plane_and_empty");
    }

    /// D86: el anillo mide exactamente 2 px sobre el borde superior de la
    /// silueta (a 1 y 2 px hay blanco; a 3 px la imagen no cambia).
    #[test]
    fn selection_outline_is_exactly_two_pixels_thick() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let cube = app
            .world
            .entities()
            .into_iter()
            .find(|entity| app.world.name_of(*entity).as_deref() == Some("Cubo"))
            .expect("la escena demo tiene un Cubo");
        app.selection.select(Some(cube));
        let cube_color =
            crate::selection::pick_color_for(&app.world, cube).expect("color del cubo");

        let renderer = app.renderer.as_mut().expect("renderer creado");
        let plain = renderer
            .render_offscreen(320, 240, &app.camera, &app.draw_items)
            .expect("render offscreen de la escena demo");
        let before = plain.rgba.clone();
        let items = crate::selection::pick_items(&app.world);
        let spec = crate::outline::outline_spec(&app.world, app.selection, &items)
            .expect("hay contorno para el cubo");
        let image = renderer
            .render_offscreen_with_outline(320, 240, &app.camera, &app.draw_items, Some(spec))
            .expect("render con contorno");

        // Borde superior de la silueta según la máscara de picking.
        let mask = renderer
            .render_picking(320, 240, &app.camera, &items)
            .expect("render de picking");
        let (mut top_x, mut top_y) = (0u32, u32::MAX);
        for y in 0..mask.height {
            for x in 0..mask.width {
                let index = ((y * mask.width + x) * 4) as usize;
                if [mask.rgba[index], mask.rgba[index + 1], mask.rgba[index + 2]] == cube_color
                    && y < top_y
                {
                    top_y = y;
                    top_x = x;
                }
            }
        }
        assert!(
            top_y >= 3,
            "el cubo debe dejar margen sobre su borde superior"
        );
        let pixel = |rgba: &[u8], x: u32, y: u32| {
            let index = ((y * 320 + x) * 4) as usize;
            [
                rgba[index],
                rgba[index + 1],
                rgba[index + 2],
                rgba[index + 3],
            ]
        };
        assert_eq!(
            pixel(&image.rgba, top_x, top_y - 1),
            crate::outline::OUTLINE_RGBA
        );
        assert_eq!(
            pixel(&image.rgba, top_x, top_y - 2),
            crate::outline::OUTLINE_RGBA
        );
        let at_three = pixel(&image.rgba, top_x, top_y - 3);
        let before_three = pixel(&before, top_x, top_y - 3);
        let diff = at_three
            .iter()
            .zip(before_three.iter())
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap_or(0);
        assert!(
            diff <= 1,
            "a 3 px del borde la imagen no cambia (salvo ±1 por el muestreo sRGB): difiere {diff}"
        );
        gn_log::assert_clean("test selection_outline_is_exactly_two_pixels_thick");
    }

    /// D92: de lejos el anillo del cubo sigue ahí (comparar contra el alfa
    /// cuantizado de la máscara lo apagaba: a 8x la profundidad del cubo y
    /// la del plano tras él caen en el mismo byte).
    #[test]
    fn outline_stays_visible_from_far() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let cube = app
            .world
            .entities()
            .into_iter()
            .find(|entity| app.world.name_of(*entity).as_deref() == Some("Cubo"))
            .expect("la escena demo tiene un Cubo");
        app.selection.select(Some(cube));
        app.camera.position *= 8.0;

        let renderer = app.renderer.as_mut().expect("renderer creado");
        let items = crate::selection::pick_items(&app.world);
        let spec = crate::outline::outline_spec(&app.world, app.selection, &items)
            .expect("hay contorno para el cubo");
        let image = renderer
            .render_offscreen_with_outline(320, 240, &app.camera, &app.draw_items, Some(spec))
            .expect("render con contorno de lejos");
        let white = image
            .rgba
            .chunks(4)
            .filter(|pixel| *pixel == crate::outline::OUTLINE_RGBA)
            .count();
        assert!(
            white > 0,
            "el anillo del cubo debe seguir visible alejando la cámara"
        );
        gn_log::assert_clean("test outline_stays_visible_from_far");
    }

    /// D86: sin selección no hay contorno: la imagen queda idéntica.
    #[test]
    fn no_selection_leaves_image_identical() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        assert_eq!(app.selection.selected(), None);
        let renderer = app.renderer.as_mut().expect("renderer creado");
        let plain = renderer
            .render_offscreen(160, 120, &app.camera, &app.draw_items)
            .expect("render offscreen de la escena demo");
        let with_none = renderer
            .render_offscreen_with_outline(160, 120, &app.camera, &app.draw_items, None)
            .expect("render sin contorno");
        assert_eq!(
            with_none.rgba, plain.rgba,
            "sin selección recogible no se toca ningún píxel"
        );
        gn_log::assert_clean("test no_selection_leaves_image_identical");
    }

    /// D88: con el plano seleccionado, el anillo no se pinta sobre el cubo
    /// (otra entidad): los píxeles del vecino que son del cubo quedan como
    /// en el render plano.
    #[test]
    fn outline_with_plane_selected_does_not_paint_over_cube() {
        gn_log::init();
        gn_log::reset_validation_errors();
        let mut app =
            EditorApp::new(I18n::spanish(), None).expect("no se pudo crear el editor sin ventana");
        let find_by_name = |app: &EditorApp, name: &str| {
            app.world
                .entities()
                .into_iter()
                .find(|entity| app.world.name_of(*entity).as_deref() == Some(name))
                .expect("entidad de la demo")
        };
        let cube = find_by_name(&app, "Cubo");
        let plane = find_by_name(&app, "Plano");
        app.selection.select(Some(plane));
        let cube_color =
            crate::selection::pick_color_for(&app.world, cube).expect("color del cubo");
        let plane_color =
            crate::selection::pick_color_for(&app.world, plane).expect("color del plano");

        let renderer = app.renderer.as_mut().expect("renderer creado");
        let plain = renderer
            .render_offscreen(320, 240, &app.camera, &app.draw_items)
            .expect("render plano");
        let items = crate::selection::pick_items(&app.world);
        let spec = crate::outline::outline_spec(&app.world, app.selection, &items)
            .expect("hay contorno para el plano");
        let outlined = renderer
            .render_offscreen_with_outline(320, 240, &app.camera, &app.draw_items, Some(spec))
            .expect("render con contorno");
        let mask = renderer
            .render_picking(320, 240, &app.camera, &items)
            .expect("render de picking");
        let mask_rgb = |x: u32, y: u32| {
            let index = ((y * mask.width + x) * 4) as usize;
            [mask.rgba[index], mask.rgba[index + 1], mask.rgba[index + 2]]
        };
        let pixel = |rgba: &[u8], x: u32, y: u32| {
            let index = ((y * 320 + x) * 4) as usize;
            [
                rgba[index],
                rgba[index + 1],
                rgba[index + 2],
                rgba[index + 3],
            ]
        };

        // Por cada adyacencia cubo-plano en la máscara se comprueban los
        // dos píxeles: con el plano seleccionado el cubo tapa al plano en
        // ese borde, así que no se pinta trabado: ni el cubo ni el plano
        // junto al cubo cambian (D91, bordes por superposición fuera).
        let mut checked_adjacency = false;
        for y in 1..mask.height - 1 {
            for x in 1..mask.width - 1 {
                let here = mask_rgb(x, y);
                let right = mask_rgb(x + 1, y);
                let (cube_xy, plane_xy) = if here == cube_color && right == plane_color {
                    ((x, y), (x + 1, y))
                } else if here == plane_color && right == cube_color {
                    ((x + 1, y), (x, y))
                } else {
                    continue;
                };
                checked_adjacency = true;

                let (cx, cy) = cube_xy;
                let out_cube = pixel(&outlined.rgba, cx, cy);
                let before_cube = pixel(&plain.rgba, cx, cy);
                let diff = out_cube
                    .iter()
                    .zip(before_cube.iter())
                    .map(|(a, b)| a.abs_diff(*b))
                    .max()
                    .unwrap_or(0);
                assert!(
                    diff <= 1,
                    "el contorno del plano no debe pintar sobre el cubo en ({cx}, {cy}): difiere {diff}"
                );
                assert_ne!(
                    out_cube,
                    crate::outline::OUTLINE_RGBA,
                    "sin anillo blanco sobre el cubo en ({cx}, {cy})"
                );

                let (px, py) = plane_xy;
                let out_plane = pixel(&outlined.rgba, px, py);
                let before_plane = pixel(&plain.rgba, px, py);
                let diff_plane = out_plane
                    .iter()
                    .zip(before_plane.iter())
                    .map(|(a, b)| a.abs_diff(*b))
                    .max()
                    .unwrap_or(0);
                assert!(
                    diff_plane <= 1,
                    "sin anillo donde el cubo tapa al plano en ({px}, {py}): difiere {diff_plane}"
                );
                assert_ne!(
                    out_plane,
                    crate::outline::OUTLINE_RGBA,
                    "sin blanco de contorno sobre el plano junto al cubo en ({px}, {py})"
                );
            }
        }
        assert!(
            checked_adjacency,
            "debe haber adyacencias cubo-plano en la máscara"
        );

        // Al revés (D91): con el cubo seleccionado, sus laterales contra el
        // plano (que queda detrás) se pintan por dentro, y ningún píxel
        // del plano se toca en ninguna adyacencia.
        let mut cube_selection = crate::selection::Selection::new();
        cube_selection.select(Some(cube));
        let cube_spec = crate::outline::outline_spec(&app.world, cube_selection, &items)
            .expect("hay contorno para el cubo");
        let outlined_cube = renderer
            .render_offscreen_with_outline(320, 240, &app.camera, &app.draw_items, Some(cube_spec))
            .expect("render con contorno del cubo");
        let mut checked_vertical = false;
        let mut checked_base_middle = false;
        let mut white_cube_side_pixels = 0usize;
        let (mut cube_min_x, mut cube_max_x) = (u32::MAX, 0u32);
        for y in 0..mask.height {
            for x in 0..mask.width {
                if mask_rgb(x, y) == cube_color {
                    cube_min_x = cube_min_x.min(x);
                    cube_max_x = cube_max_x.max(x);
                }
            }
        }
        let cube_span = cube_max_x - cube_min_x;
        for y in 1..mask.height - 1 {
            for x in 1..mask.width - 1 {
                // Vertical: cubo sobre plano (el suelo delantero tapa la
                // base: ese tramo no se pinta en ningún lado, D91). Las
                // esquinas sí pueden pintarse por el rayo lateral contra
                // el plano de detrás; el tramo central, no.
                if mask_rgb(x, y) == cube_color && mask_rgb(x, y + 1) == plane_color {
                    checked_vertical = true;
                    if (cube_min_x + cube_span / 3..=cube_max_x.saturating_sub(cube_span / 3))
                        .contains(&x)
                    {
                        checked_base_middle = true;
                        let above = pixel(&outlined_cube.rgba, x, y);
                        let before_above = pixel(&plain.rgba, x, y);
                        let diff = above
                            .iter()
                            .zip(before_above.iter())
                            .map(|(a, b)| a.abs_diff(*b))
                            .max()
                            .unwrap_or(0);
                        assert!(
                            diff <= 1,
                            "sin anillo en la base delantera del cubo en ({x}, {y}): difiere {diff}"
                        );
                    }
                    let below = pixel(&outlined_cube.rgba, x, y + 1);
                    let before_below = pixel(&plain.rgba, x, y + 1);
                    let diff = below
                        .iter()
                        .zip(before_below.iter())
                        .map(|(a, b)| a.abs_diff(*b))
                        .max()
                        .unwrap_or(0);
                    assert!(
                        diff <= 1,
                        "el contorno del cubo no debe pintar el plano debajo en ({}, {}): difiere {diff}",
                        x,
                        y + 1
                    );
                }
                // Horizontal: lateral del cubo contra el plano que queda
                // detrás: el píxel del cubo se pinta por dentro.
                let here = mask_rgb(x, y);
                let right = mask_rgb(x + 1, y);
                let cube_side = if here == cube_color && right == plane_color {
                    Some((x, y))
                } else if here == plane_color && right == cube_color {
                    Some((x + 1, y))
                } else {
                    None
                };
                if let Some((cx, cy)) = cube_side
                    && pixel(&outlined_cube.rgba, cx, cy) == crate::outline::OUTLINE_RGBA
                {
                    white_cube_side_pixels += 1;
                }
            }
        }
        assert!(
            white_cube_side_pixels > 0,
            "el lateral del cubo contra el plano de detrás debe contornearse por dentro"
        );
        assert!(
            checked_vertical,
            "debe haber adyacencias verticales cubo-sobre-plano en la máscara"
        );
        assert!(
            checked_base_middle,
            "debe haber adyacencias en el tramo central de la base del cubo"
        );
        gn_log::assert_clean("test outline_with_plane_selected_does_not_paint_over_cube");
    }
}
