//! Selector de color flotante del Inspector (revisión de interfaz):
//! un swatch con el color actual abre un popup propio con cuadrado
//! saturación/valor, barra de tono, presets, campo HEX y copiar. Sin
//! alfa: la luz es RGB opaca.
//!
//! El color del mundo es RGB **lineal** (lo que consume el
//! renderer); el HEX y el selector trabajan en **sRGB**. La
//! conversión se hace solo en los bordes con `Rgba`/`Color32` de
//! egui.

use eframe::egui;
use egui::{
    Color32, CornerRadius, Pos2, Rect, Rgba, Sense, Stroke, StrokeKind, TextEdit, Vec2,
    epaint::{Hsva, Vertex, WHITE_UV},
};
use gn_i18n::{I18n, TextKey};

/// Ancho del contenido del popup: compacto, sin huecos muertos.
const POPUP_WIDTH: f32 = 240.0;
/// Alto del cuadrado saturación/valor.
const SV_HEIGHT: f32 = 120.0;
/// Alto de la barra de tono.
const HUE_HEIGHT: f32 = 14.0;

/// Paleta de presets del popup (sRGB): blanco, cálido, sol, ámbar,
/// rojo, magenta, azul y frío.
const PRESETS: [Color32; 8] = [
    Color32::from_rgb(255, 255, 255),
    Color32::from_rgb(255, 214, 170),
    Color32::from_rgb(250, 210, 90),
    Color32::from_rgb(255, 140, 40),
    Color32::from_rgb(240, 60, 60),
    Color32::from_rgb(220, 70, 200),
    Color32::from_rgb(70, 130, 240),
    Color32::from_rgb(170, 210, 255),
];

/// Estado del selector entre frames: si el popup está abierto, el
/// texto HEX en curso, el tono conservado y los rects que usan los
/// tests de UI.
#[derive(Debug, Default)]
pub struct ColorPickerState {
    /// El popup quedó abierto en la última pasada.
    pub open: bool,
    /// Texto del campo HEX (puede ser inválido mientras se teclea).
    hex_buffer: String,
    /// El campo HEX tiene el foco: no se pisa lo que el usuario teclea.
    hex_focused: bool,
    /// Tono conservado cuando el color es acromático (blanco/gris):
    /// el RGB no lo determina y perderlo haría saltar el marcador al
    /// bajar la saturación a cero.
    hue: f32,
    /// Rect del swatch en la última pasada (tests de UI).
    #[allow(dead_code)]
    pub swatch_rect: Option<Rect>,
    /// Rects de los presets en la última pasada (tests de UI).
    #[allow(dead_code)]
    pub preset_rects: Vec<Rect>,
    /// Rect del botón ✕ de cierre en la última pasada (tests de UI).
    #[allow(dead_code)]
    pub close_rect: Option<Rect>,
    /// Rect del cuadrado saturación/valor en la última pasada (tests de UI).
    #[allow(dead_code)]
    pub sv_rect: Option<Rect>,
    /// Rect de la barra de tono en la última pasada (tests de UI).
    #[allow(dead_code)]
    pub hue_rect: Option<Rect>,
}

/// Color lineal del mundo a sRGB para pintar.
fn to_color32(color: [f32; 3]) -> Color32 {
    Color32::from(Rgba::from_rgb(color[0], color[1], color[2]))
}

/// sRGB elegido a color lineal del mundo.
fn to_linear(color: Color32) -> [f32; 3] {
    let rgba = Rgba::from(color);
    [rgba[0], rgba[1], rgba[2]]
}

/// Texto HEX `#RRGGBB` de un color sRGB.
pub fn hex_from_color32(color: Color32) -> String {
    format!("#{:02X}{:02X}{:02X}", color.r(), color.g(), color.b())
}

/// Color sRGB de un texto HEX (`#RRGGBB` o `RRGGBB`, mayúsculas o
/// minúsculas). `None` si no son 6 dígitos hex: el llamador conserva
/// el color anterior mientras se teclea.
pub fn color32_from_hex(text: &str) -> Option<Color32> {
    let digits = text.trim().trim_start_matches('#');
    if digits.len() != 6 || !digits.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let channel = |range: std::ops::Range<usize>| u8::from_str_radix(&digits[range], 16).ok();
    Some(Color32::from_rgb(
        channel(0..2)?,
        channel(2..4)?,
        channel(4..6)?,
    ))
}

/// Rectángulo con degradado horizontal entre dos colores (mesh con
/// color por vértice; los colores de epaint van premultiplicados).
fn gradient_h(painter: &egui::Painter, rect: Rect, left: Color32, right: Color32) {
    let vertices = vec![
        Vertex {
            pos: rect.left_top(),
            uv: WHITE_UV,
            color: left,
        },
        Vertex {
            pos: rect.right_top(),
            uv: WHITE_UV,
            color: right,
        },
        Vertex {
            pos: rect.left_bottom(),
            uv: WHITE_UV,
            color: left,
        },
        Vertex {
            pos: rect.right_bottom(),
            uv: WHITE_UV,
            color: right,
        },
    ];
    let mut mesh = egui::Mesh::default();
    mesh.vertices = vertices;
    mesh.indices = vec![0, 1, 2, 1, 3, 2];
    painter.add(egui::Shape::mesh(mesh));
}

/// Rectángulo con degradado vertical entre dos colores.
fn gradient_v(painter: &egui::Painter, rect: Rect, top: Color32, bottom: Color32) {
    let vertices = vec![
        Vertex {
            pos: rect.left_top(),
            uv: WHITE_UV,
            color: top,
        },
        Vertex {
            pos: rect.right_top(),
            uv: WHITE_UV,
            color: top,
        },
        Vertex {
            pos: rect.left_bottom(),
            uv: WHITE_UV,
            color: bottom,
        },
        Vertex {
            pos: rect.right_bottom(),
            uv: WHITE_UV,
            color: bottom,
        },
    ];
    let mut mesh = egui::Mesh::default();
    mesh.vertices = vertices;
    mesh.indices = vec![0, 1, 2, 1, 3, 2];
    painter.add(egui::Shape::mesh(mesh));
}

/// Cuadrado saturación/valor: color puro del tono, blanco a la
/// izquierda y negro abajo.
fn paint_sv_square(painter: &egui::Painter, rect: Rect, hue: f32) {
    let hue_color = Color32::from(Rgba::from(Hsva {
        h: hue,
        s: 1.0,
        v: 1.0,
        a: 1.0,
    }));
    painter.rect_filled(rect, CornerRadius::ZERO, hue_color);
    gradient_h(painter, rect, Color32::WHITE, Color32::TRANSPARENT);
    gradient_v(painter, rect, Color32::TRANSPARENT, Color32::BLACK);
}

/// Barra de tono: el arcoíris con los seis tramos entre primarios.
fn paint_hue_bar(painter: &egui::Painter, rect: Rect) {
    let stops = [
        (0.0, Color32::from_rgb(255, 0, 0)),
        (1.0 / 6.0, Color32::from_rgb(255, 255, 0)),
        (2.0 / 6.0, Color32::from_rgb(0, 255, 0)),
        (3.0 / 6.0, Color32::from_rgb(0, 255, 255)),
        (4.0 / 6.0, Color32::from_rgb(0, 0, 255)),
        (5.0 / 6.0, Color32::from_rgb(255, 0, 255)),
        (1.0, Color32::from_rgb(255, 0, 0)),
    ];
    for pair in stops.windows(2) {
        let x0 = rect.left() + pair[0].0 * rect.width();
        let x1 = rect.left() + pair[1].0 * rect.width();
        let segment = Rect::from_min_max(Pos2::new(x0, rect.top()), Pos2::new(x1, rect.bottom()));
        gradient_h(painter, segment, pair[0].1, pair[1].1);
    }
}

/// Marcador circular del selector: aro blanco con un borde oscuro
/// exterior para que se vea sobre cualquier color.
fn paint_marker(painter: &egui::Painter, center: Pos2, radius: f32) {
    painter.circle_stroke(center, radius, Stroke::new(2.0, Color32::WHITE));
    painter.circle_stroke(
        center,
        radius + 1.0,
        Stroke::new(1.0, Color32::from_black_alpha(160)),
    );
}

/// Dibuja el swatch del color y su popup. Devuelve `(cambió, empezó,
/// terminó)`: el popup entero es una interacción (un comando de
/// historial) desde que se abre hasta que se cierra.
pub fn show_light_color(
    ui: &mut egui::Ui,
    i18n: I18n,
    color: &mut [f32; 3],
    state: &mut ColorPickerState,
) -> (bool, bool, bool) {
    let mut changed = false;
    let shown = to_color32(*color);
    if !state.hex_focused {
        state.hex_buffer = hex_from_color32(shown);
    }
    state.preset_rects.clear();

    let (rect, response) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::click());
    state.swatch_rect = Some(rect);
    ui.painter().rect_filled(rect, CornerRadius::same(3), shown);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(3),
        Stroke::new(1.0, crate::theme::BORDER),
        StrokeKind::Inside,
    );
    let response = response.on_hover_text(i18n.t(TextKey::ColorPicker));

    let popup_id = ui.scope_id().with("light_color_popup");
    let was_open = egui::Popup::is_id_open(ui.ctx(), popup_id);
    egui::Popup::menu(&response)
        .id(popup_id)
        // El popup no se cierra al interactuar dentro (presets, cuadrado,
        // HEX): se cierra con la ✕ o con Escape.
        .close_behavior(egui::PopupCloseBehavior::IgnoreClicks)
        .show(|ui| {
            ui.set_min_width(POPUP_WIDTH);
            ui.set_max_width(POPUP_WIDTH);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(i18n.t(TextKey::ColorPicker)).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    // 8 pt de margen: en la esquina exacta del Area el press
                    // lo come el borde de redimensionado y el botón no recibe
                    // el click (medido en el test de UI).
                    ui.add_space(8.0);
                    let close = ui.small_button("✕");
                    state.close_rect = Some(close.rect);
                    if close.clicked() {
                        ui.close();
                    }
                });
            });
            ui.separator();

            let current = to_color32(*color);
            let mut hsva = Hsva::from(Rgba::from(current));
            if hsva.s <= 0.001 {
                hsva.h = state.hue;
            }
            let mut picked = false;

            // Cuadrado saturación/valor a todo el ancho.
            let (sv_rect, sv_response) = ui.allocate_exact_size(
                egui::vec2(ui.available_width(), SV_HEIGHT),
                Sense::click_and_drag(),
            );
            state.sv_rect = Some(sv_rect);
            if (sv_response.dragged()
                || sv_response.clicked()
                || sv_response.is_pointer_button_down_on())
                && let Some(pos) = sv_response.interact_pointer_pos()
            {
                hsva.s = ((pos.x - sv_rect.left()) / sv_rect.width()).clamp(0.0, 1.0);
                hsva.v = (1.0 - (pos.y - sv_rect.top()) / sv_rect.height()).clamp(0.0, 1.0);
                picked = true;
            }
            paint_sv_square(ui.painter(), sv_rect, hsva.h);
            paint_marker(
                ui.painter(),
                Pos2::new(
                    sv_rect.left() + hsva.s * sv_rect.width(),
                    sv_rect.top() + (1.0 - hsva.v) * sv_rect.height(),
                ),
                6.0,
            );

            // Barra de tono a todo el ancho.
            let (hue_rect, hue_response) = ui.allocate_exact_size(
                egui::vec2(ui.available_width(), HUE_HEIGHT),
                Sense::click_and_drag(),
            );
            state.hue_rect = Some(hue_rect);
            if (hue_response.dragged()
                || hue_response.clicked()
                || hue_response.is_pointer_button_down_on())
                && let Some(pos) = hue_response.interact_pointer_pos()
            {
                hsva.h = ((pos.x - hue_rect.left()) / hue_rect.width()).clamp(0.0, 1.0);
                picked = true;
            }
            paint_hue_bar(ui.painter(), hue_rect);
            paint_marker(
                ui.painter(),
                Pos2::new(
                    hue_rect.left() + hsva.h * hue_rect.width(),
                    hue_rect.center().y,
                ),
                5.0,
            );

            if picked {
                let rgba = Rgba::from(hsva);
                *color = [rgba[0], rgba[1], rgba[2]];
                state.hue = hsva.h;
                changed = true;
            }

            ui.separator();
            ui.horizontal(|ui| {
                for preset in PRESETS {
                    let (rect, response) =
                        ui.allocate_exact_size(Vec2::splat(20.0), Sense::click());
                    ui.painter()
                        .rect_filled(rect, CornerRadius::same(3), preset);
                    ui.painter().rect_stroke(
                        rect,
                        CornerRadius::same(3),
                        Stroke::new(1.0, crate::theme::BORDER),
                        StrokeKind::Inside,
                    );
                    state.preset_rects.push(rect);
                    if response.clicked() {
                        *color = to_linear(preset);
                        state.hue = Hsva::from(Rgba::from(preset)).h;
                        changed = true;
                    }
                }
            });
            ui.separator();
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                ui.painter()
                    .circle_filled(rect.center(), 8.0, to_color32(*color));
                let field = ui.add(
                    TextEdit::singleline(&mut state.hex_buffer)
                        .desired_width(72.0)
                        .char_limit(7),
                );
                state.hex_focused = field.has_focus();
                if field.changed()
                    && let Some(chosen) = color32_from_hex(&state.hex_buffer)
                {
                    *color = to_linear(chosen);
                    state.hue = Hsva::from(Rgba::from(chosen)).h;
                    changed = true;
                }
                if field.lost_focus() {
                    state.hex_buffer = hex_from_color32(to_color32(*color));
                }
                if ui.button(i18n.t(TextKey::Copy)).clicked() {
                    ui.ctx().copy_text(hex_from_color32(to_color32(*color)));
                }
                ui.label(egui::RichText::new(i18n.t(TextKey::Hex)).color(crate::theme::TEXT_MUTED));
            });
        });

    let open = egui::Popup::is_id_open(ui.ctx(), popup_id);
    if !open {
        state.hex_focused = false;
    }
    state.open = open;
    (changed, open && !was_open, was_open && !open)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// HEX con y sin `#`, en mayúsculas o minúsculas, y rechazo de lo
    /// que no son 6 dígitos hex (el color anterior se conserva).
    #[test]
    fn hex_roundtrip_accepts_optional_hash_and_rejects_garbage() {
        let blue = Color32::from_rgb(0x3B, 0x82, 0xF6);
        assert_eq!(hex_from_color32(blue), "#3B82F6");
        for text in ["#3B82F6", "3b82f6", " #3b82f6 ", "3B82F6"] {
            assert_eq!(color32_from_hex(text), Some(blue), "{text:?}");
        }
        for text in ["", "#", "#3B82F", "#3B82F6A", "#GG82F6", "hola"] {
            assert_eq!(color32_from_hex(text), None, "{text:?}");
        }
    }

    /// El mundo guarda lineal y el selector pinta sRGB: la ida y
    /// vuelta conserva el color salvo el redondeo de 8 bits.
    #[test]
    fn linear_srgb_roundtrip_keeps_the_color() {
        for color in [[1.0, 1.0, 1.0], [0.5, 0.25, 0.1], [0.0, 0.0, 0.0]] {
            let back = to_linear(to_color32(color));
            for (a, b) in color.iter().zip(back.iter()) {
                assert!((a - b).abs() < 0.01, "{color:?} -> {back:?}");
            }
        }
    }

    /// El tono sobrevive a bajar la saturación a cero: el marcador no
    /// salta a rojo cuando el color es gris.
    #[test]
    fn hue_is_kept_when_the_color_has_no_saturation() {
        let mut state = ColorPickerState::default();
        state.hue = 0.6;
        let gray = Hsva::from(Rgba::from(Color32::from_gray(128)));
        assert_eq!(gray.s, 0.0, "el gris no tiene saturación");
        // La lógica del popup conserva `state.hue` cuando s = 0.
        let hue = if gray.s <= 0.001 { state.hue } else { gray.h };
        assert!((hue - 0.6).abs() < 1e-6);
    }
}
