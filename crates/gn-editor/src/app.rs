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
use gn_log::{debug, error};
use gn_platform::KeyEvent;
use gn_rhi::{Context, DrawItem, Renderer, plane_mesh};
use gn_scene::World;
use winit::keyboard::KeyCode;

use crate::{hierarchy, nav::ViewportNav, scene};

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
            viewport_size: (0, 0),
            viewport_dirty: true,
            viewport_renders: 0,
            frames: 0,
            exit_after_frames,
        })
    }

    /// Re-renderiza el viewport a píxeles y actualiza la textura de egui.
    /// Sin cambios no se llama: el editor no repinta una imagen quieta.
    fn render_viewport(&mut self, ctx: &egui::Context, width: u32, height: u32) {
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };
        if let Some(light) = self.world.directional_light() {
            renderer.set_light(light.direction, light.color, light.intensity, 0.15, true);
        }
        match renderer.render_offscreen(width, height, &self.camera, &self.draw_items) {
            Ok(image) => {
                let color = egui::ColorImage::from_rgba_unmultiplied(
                    [width as usize, height as usize],
                    &image.rgba,
                );
                match &mut self.viewport_texture {
                    Some(texture) => texture.set(color, egui::TextureOptions::LINEAR),
                    None => {
                        self.viewport_texture =
                            Some(ctx.load_texture("viewport", color, egui::TextureOptions::LINEAR));
                    }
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
                // Etapa 1: sin selección todavía (llega en la etapa 2).
                ui.label(self.i18n.t(TextKey::NoSelection));
            });

        egui::Panel::bottom("explorador")
            .resizable(true)
            .default_size(140.0)
            .show(ui, |ui| {
                ui.heading(self.i18n.t(TextKey::Explorer));
                ui.separator();
                // Marcador de la etapa 1: el Explorador se llena después.
                ui.label(self.i18n.t(TextKey::ExplorerPlaceholder));
            });

        egui::CentralPanel::default().show(ui, |ui| {
            ui.heading(self.i18n.t(TextKey::Viewport));
            let rect = ui.available_rect_before_wrap();

            let (keys, right_down, delta, pointer_pos, dt) = ctx.input(|input| {
                let keys: Vec<KeyEvent> = input
                    .events
                    .iter()
                    .filter_map(|event| match event {
                        egui::Event::Key {
                            key,
                            physical_key,
                            pressed,
                            repeat,
                            ..
                        } => {
                            let key = physical_key.unwrap_or(*key);
                            winit_code(key).map(|code| KeyEvent {
                                code,
                                pressed: *pressed,
                                repeat: *repeat,
                                synthetic: false,
                            })
                        }
                        _ => None,
                    })
                    .collect();
                let delta = input.pointer.delta();
                (
                    keys,
                    input.pointer.secondary_down(),
                    (delta.x, delta.y),
                    input.pointer.latest_pos(),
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
}
